//! Shared tree-sitter extraction context.
//!
//! Consolidates the `struct Ctx` accumulator and its `alloc_id` / `text`
//! accessors that were copy-pasted into every language parser
//! (see `ANTIPAT.md` M3.4/M3.5).

use crate::types::{ImportEntry, Symbol, SymbolKind, SymbolRef, Visibility};
use tree_sitter::Node;

/// Accumulator threaded through a parser's tree walk.
///
/// Holds the source bytes plus the symbol/import/reference vectors being
/// collected, and a monotonic id counter for synthetic symbol ids.
pub struct Ctx<'a> {
    /// The source bytes the parse tree was built from.
    pub source: &'a [u8],
    /// Symbols extracted so far.
    pub symbols: Vec<Symbol>,
    /// Imports / use statements extracted so far.
    pub imports: Vec<ImportEntry>,
    /// Cross-module symbol references extracted so far.
    pub references: Vec<SymbolRef>,
    /// Next synthetic symbol id to hand out.
    pub next_id: i64,
    /// C++-only flag selecting the C++ extraction arms in the C/C++ parser.
    pub is_cpp: bool,
}

impl Ctx<'_> {
    /// Create an empty context over `source`.
    #[must_use]
    pub fn new(source: &[u8]) -> Ctx<'_> {
        Ctx {
            source,
            symbols: Vec::new(),
            imports: Vec::new(),
            references: Vec::new(),
            next_id: 0,
            is_cpp: false,
        }
    }

    /// Allocate the next synthetic symbol id.
    pub const fn alloc_id(&mut self) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// UTF-8 text of `node`, or `""` when the node is not valid UTF-8.
    #[must_use]
    pub fn text(&self, node: Node) -> &str {
        node.utf8_text(self.source).unwrap_or("")
    }
}

/// A symbol spanning `node`, with every optional field empty.
///
/// The parsers build each symbol as a struct literal over this base
/// (`Symbol { signature: Some(sig), ..symbol_at(node, id, name, kind, vis) }`),
/// so the span and the caller-assigned `file_id` are written in one place.
///
/// # Arguments
///
/// * `node` - the syntax node whose start and end position the symbol spans
///   (lines 1-based, columns 0-based).
/// * `id` - the synthetic id from [`Ctx::alloc_id`].
/// * `name` - the symbol's short name.
/// * `kind` - what the symbol is.
/// * `visibility` - who can see it.
///
/// # Returns
///
/// The symbol, with `file_id` 0 (set by the caller when the file is stored)
/// and no qualified name, parent, signature, doc comment or body hash.
#[must_use]
pub fn symbol_at(
    node: Node,
    id: i64,
    name: String,
    kind: SymbolKind,
    visibility: Visibility,
) -> Symbol {
    let start = node.start_position();
    let end = node.end_position();
    Symbol {
        id,
        file_id: 0,
        name,
        qualified_name: None,
        kind,
        visibility,
        start_line: start.row as u32 + 1,
        end_line: end.row as u32 + 1,
        start_col: start.column as u32,
        end_col: end.column as u32,
        parent_id: None,
        signature: None,
        doc_comment: None,
        body_hash: None,
    }
}
