//! Java language parser using tree-sitter.
//!
//! Extracts classes, interfaces, methods, fields, enums, annotations,
//! import statements, and packages from Java source code.
//! Visibility from modifiers: public, protected, private, package-private.

use super::{LanguageParser, ParsedFile};
use crate::parser::ctx::symbol_at;
use crate::types::{ImportEntry, Symbol, SymbolKind, Visibility};
use anyhow::{Context, Result};
use tree_sitter::{Node, Parser};

/// Tree-sitter parser for the Java programming language.
pub struct JavaParser {
    _private: (),
}

impl JavaParser {
    /// Create a new Java parser.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }
}

impl LanguageParser for JavaParser {
    fn language_id(&self) -> &'static str {
        "java"
    }

    fn parse(&self, source: &[u8]) -> Result<ParsedFile> {
        let mut parser = Parser::new();
        let lang = tree_sitter_java::LANGUAGE;
        parser
            .set_language(&lang.into())
            .context("failed to load Java grammar")?;
        let tree = parser
            .parse(source, None)
            .context("tree-sitter parse returned None")?;

        let mut ctx = Ctx::new(source);

        walk(&mut ctx, tree.root_node(), None, &[]);

        Ok(ParsedFile {
            symbols: ctx.symbols,
            imports: ctx.imports,
            references: ctx.references,
            tree: Some(tree),
        })
    }
}

/// Parser-local alias of the shared extraction context.
type Ctx<'a> = super::ctx::Ctx<'a>;

// -- Walk --------------------------------------------------------------------

fn walk(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let Some(_depth_guard) = super::util::TreeDepthGuard::enter(node) else {
        return;
    };

    match node.kind() {
        "class_declaration" => extract_class(ctx, node, parent, scope),
        "interface_declaration" => extract_interface(ctx, node, parent, scope),
        "enum_declaration" => extract_enum(ctx, node, parent, scope),
        "method_declaration" | "constructor_declaration" => {
            extract_method(ctx, node, parent, scope);
        }
        "field_declaration" => extract_field(ctx, node, parent, scope),
        "import_declaration" => extract_import(ctx, node),
        "annotation_type_declaration" => extract_annotation_type(ctx, node, parent, scope),
        "constant_declaration" => extract_constant(ctx, node, parent, scope),
        _ => {
            let cursor = &mut node.walk();
            for child in node.children(cursor) {
                walk(ctx, child, parent, scope);
            }
        }
    }
}

// -- Class -------------------------------------------------------------------

fn extract_class(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let name = field_text(ctx, node, "name").unwrap_or_default();
    if name.is_empty() {
        return;
    }

    let visibility = extract_java_visibility(ctx, node);
    let doc = extract_javadoc(ctx, node);
    let qname = build_qname(scope, &name);
    let hash = hash_node(ctx, node);

    let superclass = field_text(ctx, node, "superclass");
    let sig = match superclass {
        Some(sc) => format!("class {name} extends {sc}"),
        None => format!("class {name}"),
    };

    let id = ctx.alloc_id();
    ctx.symbols.push(Symbol {
        qualified_name: Some(qname),
        parent_id: parent,
        signature: Some(sig),
        doc_comment: doc,
        body_hash: Some(hash),
        ..symbol_at(node, id, name.clone(), SymbolKind::Class, visibility)
    });

    let new_scope = ext_scope(scope, &name);
    if let Some(body) = node.child_by_field_name("body") {
        let cursor = &mut body.walk();
        for child in body.children(cursor) {
            walk(ctx, child, Some(id), &new_scope);
        }
    }
}

// -- Interface ---------------------------------------------------------------

fn extract_interface(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let name = field_text(ctx, node, "name").unwrap_or_default();
    if name.is_empty() {
        return;
    }

    let visibility = extract_java_visibility(ctx, node);
    let doc = extract_javadoc(ctx, node);
    let qname = build_qname(scope, &name);
    let hash = hash_node(ctx, node);

    let id = ctx.alloc_id();
    ctx.symbols.push(Symbol {
        qualified_name: Some(qname),
        parent_id: parent,
        signature: Some(format!("interface {name}")),
        doc_comment: doc,
        body_hash: Some(hash),
        ..symbol_at(node, id, name.clone(), SymbolKind::Interface, visibility)
    });

    let new_scope = ext_scope(scope, &name);
    if let Some(body) = node.child_by_field_name("body") {
        let cursor = &mut body.walk();
        for child in body.children(cursor) {
            walk(ctx, child, Some(id), &new_scope);
        }
    }
}

// -- Enum --------------------------------------------------------------------

fn extract_enum(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let name = field_text(ctx, node, "name").unwrap_or_default();
    if name.is_empty() {
        return;
    }

    let visibility = extract_java_visibility(ctx, node);
    let doc = extract_javadoc(ctx, node);
    let qname = build_qname(scope, &name);
    let hash = hash_node(ctx, node);

    let id = ctx.alloc_id();
    ctx.symbols.push(Symbol {
        qualified_name: Some(qname),
        parent_id: parent,
        signature: Some(format!("enum {name}")),
        doc_comment: doc,
        body_hash: Some(hash),
        ..symbol_at(node, id, name.clone(), SymbolKind::Enum, visibility)
    });

    // Extract enum constants.
    let new_scope = ext_scope(scope, &name);
    if let Some(body) = node.child_by_field_name("body") {
        let cursor = &mut body.walk();
        for child in body.children(cursor) {
            if child.kind() == "enum_constant" {
                let cname = field_text(ctx, child, "name").unwrap_or_default();
                if !cname.is_empty() {
                    let cid = ctx.alloc_id();
                    ctx.symbols.push(Symbol {
                        qualified_name: Some(build_qname(&new_scope, &cname)),
                        parent_id: Some(id),
                        ..symbol_at(
                            child,
                            cid,
                            cname.clone(),
                            SymbolKind::EnumVariant,
                            Visibility::Public,
                        )
                    });
                }
            }
            // Also recurse for methods inside enum body
            walk(ctx, child, Some(id), &new_scope);
        }
    }
}

// -- Method / Constructor ----------------------------------------------------

fn extract_method(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let name = field_text(ctx, node, "name").unwrap_or_default();
    if name.is_empty() {
        return;
    }

    let visibility = extract_java_visibility(ctx, node);
    let doc = extract_javadoc(ctx, node);
    let sig = extract_method_sig(ctx, node, &name);
    let qname = build_qname(scope, &name);
    let hash = hash_node(ctx, node);

    let id = ctx.alloc_id();
    ctx.symbols.push(Symbol {
        qualified_name: Some(qname),
        parent_id: parent,
        signature: Some(sig),
        doc_comment: doc,
        body_hash: Some(hash),
        ..symbol_at(node, id, name, SymbolKind::Method, visibility)
    });
}

// -- Field -------------------------------------------------------------------

fn extract_field(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let visibility = extract_java_visibility(ctx, node);
    let type_text = field_text(ctx, node, "type").unwrap_or_default();

    let cursor = &mut node.walk();
    for child in node.children(cursor) {
        if child.kind() == "variable_declarator" {
            let name = field_text(ctx, child, "name").unwrap_or_default();
            if !name.is_empty() {
                let qname = build_qname(scope, &name);
                let id = ctx.alloc_id();
                ctx.symbols.push(Symbol {
                    qualified_name: Some(qname),
                    parent_id: parent,
                    signature: Some(format!("{type_text} {name}")),
                    ..symbol_at(child, id, name.clone(), SymbolKind::Field, visibility)
                });
            }
        }
    }
}

// -- Constants (interface-level) ---------------------------------------------

fn extract_constant(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let type_text = field_text(ctx, node, "type").unwrap_or_default();
    let cursor = &mut node.walk();
    for child in node.children(cursor) {
        if child.kind() == "variable_declarator" {
            let name = field_text(ctx, child, "name").unwrap_or_default();
            if !name.is_empty() {
                let qname = build_qname(scope, &name);
                let id = ctx.alloc_id();
                ctx.symbols.push(Symbol {
                    qualified_name: Some(qname),
                    parent_id: parent,
                    signature: Some(format!("{type_text} {name}")),
                    ..symbol_at(
                        child,
                        id,
                        name.clone(),
                        SymbolKind::Constant,
                        Visibility::Public,
                    )
                });
            }
        }
    }
}

// -- Annotation type ---------------------------------------------------------

fn extract_annotation_type(ctx: &mut Ctx, node: Node, parent: Option<i64>, scope: &[String]) {
    let name = field_text(ctx, node, "name").unwrap_or_default();
    if name.is_empty() {
        return;
    }

    let visibility = extract_java_visibility(ctx, node);
    let doc = extract_javadoc(ctx, node);
    let qname = build_qname(scope, &name);

    let id = ctx.alloc_id();
    ctx.symbols.push(Symbol {
        qualified_name: Some(qname),
        parent_id: parent,
        signature: Some(format!("@interface {name}")),
        doc_comment: doc,
        ..symbol_at(node, id, name.clone(), SymbolKind::Interface, visibility)
    });
}

// -- Imports -----------------------------------------------------------------

fn extract_import(ctx: &mut Ctx, node: Node) {
    let line = node.start_position().row as u32 + 1;
    let text = ctx.text(node).trim().to_string();

    let path = text
        .strip_prefix("import ")
        .unwrap_or(&text)
        .strip_prefix("static ")
        .unwrap_or(text.strip_prefix("import ").unwrap_or(&text))
        .trim_end_matches(';')
        .trim()
        .to_string();

    let (source_module, imported_name) = if let Some(idx) = path.rfind('.') {
        (path[..idx].to_string(), path[idx + 1..].to_string())
    } else {
        (String::new(), path)
    };

    let is_static = text.contains("static ");

    ctx.imports.push(ImportEntry {
        file_id: 0,
        imported_name,
        source_module,
        alias: None,
        line,
        kind: if is_static {
            "static_import".to_string()
        } else {
            "import".to_string()
        },
    });
}

// -- Helpers -----------------------------------------------------------------

fn extract_java_visibility(ctx: &Ctx, node: Node) -> Visibility {
    let cursor = &mut node.walk();
    for child in node.children(cursor) {
        if child.kind() == "modifiers" || child.kind() == "modifier" {
            let text = ctx.text(child);
            if text.contains("public") {
                return Visibility::Public;
            } else if text.contains("protected") {
                return Visibility::PubCrate;
            } else if text.contains("private") {
                return Visibility::Private;
            }
        }
    }
    // Package-private (no modifier)
    Visibility::PubCrate
}

fn extract_javadoc(ctx: &Ctx, node: Node) -> Option<String> {
    let mut sib = node.prev_sibling();
    while let Some(s) = sib {
        match s.kind() {
            "block_comment" => {
                let text = ctx.text(s);
                if text.starts_with("/**") {
                    let doc = text
                        .trim_start_matches("/**")
                        .trim_end_matches("*/")
                        .lines()
                        .map(|l| l.trim().trim_start_matches('*').trim())
                        .filter(|l| !l.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !doc.is_empty() {
                        return Some(doc);
                    }
                }
                break;
            }
            "line_comment" => {
                break;
            }
            "marker_annotation" | "annotation" => {
                sib = s.prev_sibling();
                continue;
            }
            _ => break,
        }
    }
    None
}

fn extract_method_sig(ctx: &Ctx, node: Node, name: &str) -> String {
    let vis = extract_java_visibility(ctx, node);
    let vis_str = match vis {
        Visibility::Public => "public ",
        Visibility::PubCrate => "",
        Visibility::PubSuper => "protected ",
        Visibility::Private => "private ",
    };
    let type_text = field_text(ctx, node, "type").unwrap_or_default();
    let params = field_text(ctx, node, "parameters").unwrap_or_else(|| "()".to_string());

    if type_text.is_empty() {
        // Constructor
        format!("{vis_str}{name}{params}")
    } else {
        format!("{vis_str}{type_text} {name}{params}")
    }
}

fn field_text(ctx: &Ctx, node: Node, field: &str) -> Option<String> {
    super::util::field_text(ctx.source, node, field)
}

/// Build a qualified name from the current scope and a local name.
///
/// Delegates to [`super::util::build_qname`] with the `.` separator.
#[inline]
fn build_qname(scope: &[String], name: &str) -> String {
    super::util::build_qname(scope, name, ".")
}

fn ext_scope(scope: &[String], name: &str) -> Vec<String> {
    super::util::extend_scope(scope, name)
}

fn hash_node(ctx: &Ctx, node: Node) -> String {
    super::util::node_hash(ctx.source, node)
}

// -- Tests -------------------------------------------------------------------
