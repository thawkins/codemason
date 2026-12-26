//! Cross-file symbol resolution.
//!
//! When a reference, an import or an `impl` block names a symbol, the
//! [`Resolver`] decides which definition it means. The parsers record only the
//! name, so the decision rests on what a name can mean at that place:
//!
//! 1. **Kind** - a call needs something callable, a type use needs a type.
//! 2. **Language** - code calls code of its own language family.
//! 3. **Visibility** - another package offers only its public items.
//! 4. **Distance** - the same file is nearer than the same directory, then the
//!    same package, then the rest of the repository.
//!
//! The nearest definition is the answer, but only when it is the only one at
//! that distance. Otherwise there is no answer: agents act on the links of the
//! graph, so a wrong one costs more than a missing one, and linking a common
//! name such as `new` to every definition buries the right one.
//!
//! This is deterministic and uses no LLM or embeddings (FR-001).

use crate::types::{FileEntry, Symbol, SymbolKind, Visibility};
use std::collections::HashMap;

/// File names that mark the root directory of a package.
const PACKAGE_MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "go.mod",
    "pyproject.toml",
    "setup.py",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
];

/// The part a name plays at the place that uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NameUse {
    /// The name is called.
    Call,
    /// The name is used as a type. A Rust struct variant counts: the parser
    /// cannot tell `Shape::Circle { .. }` from a struct.
    Type,
    /// The name is read or written as a field.
    Field,
    /// The name is imported.
    Import,
    /// The name is the type an `impl` block belongs to.
    ImplType,
    /// The name is the trait an `impl` block implements.
    Trait,
}

impl NameUse {
    /// Whether a definition of `kind`, in `language`, can be meant by this use.
    fn accepts(self, kind: SymbolKind, language: &str) -> bool {
        use SymbolKind as K;
        let is_type = matches!(
            kind,
            K::Struct | K::Enum | K::Class | K::Trait | K::Interface | K::TypeAlias
        );
        match self {
            Self::Call => {
                matches!(
                    kind,
                    K::Function | K::Method | K::Struct | K::Class | K::EnumVariant | K::Macro
                ) || (kind == K::Module && matches!(language, "cmake" | "openscad"))
            }
            Self::Type => is_type || kind == K::EnumVariant,
            Self::Field => kind == K::Field,
            Self::Import => {
                is_type
                    || matches!(
                        kind,
                        K::Function | K::Macro | K::Constant | K::Static | K::Module
                    )
            }
            Self::ImplType => is_type,
            Self::Trait => matches!(kind, K::Trait | K::Interface),
        }
    }
}

/// How far a definition is from the place that names it, nearest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Distance {
    File,
    Directory,
    Package,
    Repository,
}

/// A definition a name can resolve to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// The symbol's database ID.
    pub id: i64,
    /// The file that defines the symbol.
    pub file_id: i64,
    kind: SymbolKind,
    visibility: Visibility,
}

/// Where a file sits in the repository.
#[derive(Debug)]
struct Place<'a> {
    directory: &'a str,
    package: &'a str,
    language: &'a str,
}

/// Resolves names to definitions over one snapshot of the index.
#[derive(Debug)]
pub struct Resolver<'a> {
    by_name: HashMap<&'a str, Vec<Target>>,
    places: HashMap<i64, Place<'a>>,
}

impl<'a> Resolver<'a> {
    /// Build a resolver from every indexed symbol and every indexed file (its
    /// database ID and entry). A symbol of a file that is not listed never
    /// resolves.
    pub fn new(
        symbols: &'a [Symbol],
        files: impl Iterator<Item = (i64, &'a FileEntry)> + Clone,
    ) -> Self {
        let mut packages: Vec<&str> = files
            .clone()
            .filter_map(|(_, file)| {
                let (directory, name) = split_path(&file.path);
                PACKAGE_MANIFESTS.contains(&name).then_some(directory)
            })
            .collect();
        packages.sort_unstable();
        packages.dedup();

        let places = files
            .map(|(id, file)| {
                let (directory, _) = split_path(&file.path);
                let place = Place {
                    directory,
                    package: package_of(directory, &packages),
                    language: language_family(file.language.as_deref().unwrap_or_default()),
                };
                (id, place)
            })
            .collect();

        let mut by_name: HashMap<&str, Vec<Target>> = HashMap::new();
        for symbol in symbols {
            by_name.entry(&symbol.name).or_default().push(Target {
                id: symbol.id,
                file_id: symbol.file_id,
                kind: symbol.kind,
                visibility: symbol.visibility,
            });
        }
        Self { by_name, places }
    }

    /// Find the definition that `name` means where file `from_file` uses it as
    /// `name_use`.
    ///
    /// Returns `None` when nothing fits, and when several definitions fit
    /// equally well.
    #[must_use]
    pub fn resolve(&self, name: &str, from_file: i64, name_use: NameUse) -> Option<Target> {
        let from = self.places.get(&from_file)?;
        let mut best: Option<(Distance, Target)> = None;
        let mut tied = false;
        for &target in self.by_name.get(name)? {
            if !name_use.accepts(target.kind, from.language) {
                continue;
            }
            let Some(place) = self.places.get(&target.file_id) else {
                continue;
            };
            if place.language != from.language {
                continue;
            }
            let distance = if target.file_id == from_file {
                Distance::File
            } else if place.directory == from.directory {
                Distance::Directory
            } else if place.package == from.package {
                Distance::Package
            } else {
                Distance::Repository
            };
            // A variant carries no visibility of its own.
            if distance == Distance::Repository
                && target.visibility != Visibility::Public
                && target.kind != SymbolKind::EnumVariant
            {
                continue;
            }
            match best {
                Some((nearest, _)) if distance > nearest => {}
                Some((nearest, _)) if distance == nearest => tied = true,
                _ => {
                    best = Some((distance, target));
                    tied = false;
                }
            }
        }
        best.filter(|_| !tied).map(|(_, target)| target)
    }
}

/// Split a path into its directory (empty for the root) and its file name.
fn split_path(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

/// The nearest directory of `packages` (sorted) that holds `directory`, or the
/// repository root.
fn package_of<'a>(directory: &'a str, packages: &[&'a str]) -> &'a str {
    let mut at = directory;
    loop {
        if packages.binary_search(&at).is_ok() {
            return at;
        }
        match at.rsplit_once('/') {
            Some((parent, _)) => at = parent,
            None => return "",
        }
    }
}

/// The name shared by languages whose code uses each other's symbols.
fn language_family(language: &str) -> &str {
    match language {
        "c" | "c_header" | "cpp" | "cpp_header" => "c",
        "typescript" | "tsx" | "javascript" | "jsx" => "javascript",
        "java" | "kotlin" | "gradle" => "java",
        other => other,
    }
}
