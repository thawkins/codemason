//! Tests for cross-file symbol resolution: which definition a name means at
//! the place that uses it, and when that is left open.

use codemason_codeindex::graph::resolve::{NameUse, Resolver};
use codemason_codeindex::types::{FileEntry, Symbol, SymbolKind, Visibility};

/// The definitions and files of a small repository.
#[derive(Default)]
struct Repo {
    files: Vec<(i64, FileEntry)>,
    symbols: Vec<Symbol>,
}

impl Repo {
    /// Add a file and return its ID.
    fn file(&mut self, path: &str, language: &str) -> i64 {
        let id = self.files.len() as i64 + 1;
        let entry = FileEntry {
            path: path.to_string(),
            content_hash: "h".to_string(),
            byte_size: 1,
            language: Some(language.to_string()),
            last_indexed: chrono::Utc::now(),
            mtime_ns: 1,
            line_count: 1,
        };
        self.files.push((id, entry));
        id
    }

    /// Add a definition named `thing` and return its ID.
    fn define(&mut self, file_id: i64, kind: SymbolKind, visibility: Visibility) -> i64 {
        let id = self.symbols.len() as i64 + 100;
        self.symbols.push(Symbol {
            id,
            file_id,
            name: "thing".to_string(),
            qualified_name: None,
            kind,
            visibility,
            start_line: 1,
            end_line: 1,
            start_col: 0,
            end_col: 0,
            parent_id: None,
            signature: None,
            doc_comment: None,
            body_hash: None,
        });
        id
    }

    /// Add a public function named `thing` and return its ID.
    fn function(&mut self, file_id: i64) -> i64 {
        self.define(file_id, SymbolKind::Function, Visibility::Public)
    }

    /// What `thing` means in `from`.
    fn resolve(&self, from: i64, name_use: NameUse) -> Option<i64> {
        let files = self.files.iter().map(|(id, file)| (*id, file));
        Resolver::new(&self.symbols, files)
            .resolve("thing", from, name_use)
            .map(|target| target.id)
    }
}

#[test]
fn test_resolve_unknown_name_is_none() {
    let mut repo = Repo::default();
    let file = repo.file("a.rs", "rust");
    assert_eq!(repo.resolve(file, NameUse::Call), None);
}

#[test]
fn test_resolve_prefers_the_nearest_definition() {
    let mut repo = Repo::default();
    repo.file("one/Cargo.toml", "toml");
    repo.file("two/Cargo.toml", "toml");
    let from = repo.file("one/src/app/main.rs", "rust");
    let sibling = repo.file("one/src/app/util.rs", "rust");
    let package = repo.file("one/src/other/util.rs", "rust");
    let elsewhere = repo.file("two/src/util.rs", "rust");

    // Added from far to near, so the order of the index cannot decide.
    let far = repo.function(elsewhere);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(far));
    let in_package = repo.function(package);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(in_package));
    let in_directory = repo.function(sibling);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(in_directory));
    let in_file = repo.function(from);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(in_file));
}

#[test]
fn test_resolve_leaves_equally_near_definitions_open() {
    let mut repo = Repo::default();
    let from = repo.file("src/app/main.rs", "rust");
    let first = repo.file("src/x/a.rs", "rust");
    let second = repo.file("src/y/b.rs", "rust");
    repo.function(first);
    repo.function(second);
    assert_eq!(repo.resolve(from, NameUse::Call), None);

    // A nearer definition settles it.
    let near = repo.function(from);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(near));
}

#[test]
fn test_resolve_checks_the_kind() {
    let mut repo = Repo::default();
    let file = repo.file("a.rs", "rust");
    let field = repo.define(file, SymbolKind::Field, Visibility::Public);
    assert_eq!(repo.resolve(file, NameUse::Call), None);
    let function = repo.function(file);
    let ty = repo.define(file, SymbolKind::Struct, Visibility::Public);
    let tr = repo.define(file, SymbolKind::Trait, Visibility::Public);

    assert_eq!(repo.resolve(file, NameUse::Field), Some(field));
    assert_eq!(repo.resolve(file, NameUse::Trait), Some(tr));
    // `struct` and `trait` are both types: open.
    assert_eq!(repo.resolve(file, NameUse::ImplType), None);
    // A tuple struct is callable, so it competes with the function.
    assert_eq!(repo.resolve(file, NameUse::Call), None);
    repo.symbols.retain(|s| s.id != ty);
    assert_eq!(repo.resolve(file, NameUse::Call), Some(function));
    assert_eq!(repo.resolve(file, NameUse::ImplType), Some(tr));
}

#[test]
fn test_resolve_calls_a_module_only_where_modules_are_callable() {
    for (language, callable) in [("openscad", true), ("cmake", true), ("rust", false)] {
        let mut repo = Repo::default();
        let file = repo.file("a", language);
        let module = repo.define(file, SymbolKind::Module, Visibility::Public);
        let expected = callable.then_some(module);
        assert_eq!(repo.resolve(file, NameUse::Call), expected, "{language}");
    }
}

#[test]
fn test_resolve_keeps_to_the_language_family() {
    let mut repo = Repo::default();
    let rust = repo.file("a.rs", "rust");
    let python = repo.file("b.py", "python");
    let header = repo.file("c.h", "c_header");
    let cpp = repo.file("d.cpp", "cpp");
    repo.function(python);
    assert_eq!(repo.resolve(rust, NameUse::Call), None);
    let declared = repo.function(header);
    assert_eq!(repo.resolve(cpp, NameUse::Call), Some(declared));
}

#[test]
fn test_resolve_offers_other_packages_only_public_items() {
    let mut repo = Repo::default();
    repo.file("one/Cargo.toml", "toml");
    repo.file("two/Cargo.toml", "toml");
    let from = repo.file("one/src/main.rs", "rust");
    let same = repo.file("one/src/x/util.rs", "rust");
    let other = repo.file("two/src/util.rs", "rust");

    repo.define(other, SymbolKind::Function, Visibility::PubCrate);
    assert_eq!(repo.resolve(from, NameUse::Call), None);
    // A variant is recorded as private whatever its enum is.
    let variant = repo.define(other, SymbolKind::EnumVariant, Visibility::Private);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(variant));
    let own = repo.define(same, SymbolKind::Function, Visibility::Private);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(own));
}

#[test]
fn test_resolve_takes_the_innermost_package() {
    let mut repo = Repo::default();
    // The root manifest does not make the whole repository one package.
    repo.file("Cargo.toml", "toml");
    repo.file("crates/one/Cargo.toml", "toml");
    let from = repo.file("crates/one/src/main.rs", "rust");
    let nested = repo.file("crates/one/src/x/util.rs", "rust");
    let root = repo.file("src/util.rs", "rust");
    repo.function(root);
    let own = repo.function(nested);
    assert_eq!(repo.resolve(from, NameUse::Call), Some(own));
}
