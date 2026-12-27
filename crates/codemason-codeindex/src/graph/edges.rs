//! Edge derivation for the semantic code graph.
//!
//! Edges are derived deterministically from the indexed symbols, imports,
//! and references - no LLM or embeddings are used.  See the parent module
//! docs for an overview.

use super::BuildResult;
use crate::graph::resolve::{NameUse, Resolver, Target};
use crate::store::IndexStore;
use crate::types::{
    Confidence, EdgeKind, FileEntry, GraphEdge, ImportEntry, Symbol, SymbolKind, SymbolRef,
};
use anyhow::Result;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::Ordering as AtomicOrdering;
use tracing::debug;

/// Maximum graph edges materialised in one derivation pass.
///
/// SEC-codemason-codeindex-004 (SECTASKS T-049): the resolver links a name to
/// at most one definition, so a common name (`new`, `get`, `clone`) no longer
/// multiplies references by candidates, but an import still links every symbol
/// of its file. When the budget trips the pass stops and logs, rather than
/// exhausting memory.
const MAX_EDGES_PER_PASS: usize = 500_000;

/// Extract a trait name from an `impl` signature such as
/// `impl Trait for Type` or `impl Trait<Type> for Type`.
///
/// Returns the first bare identifier found between `impl` and `for`, or
/// `None` if the signature does not match the `impl ... for ...` form.
fn extract_trait_from_signature(sig: &str) -> Option<String> {
    let s = sig.trim();
    if !s.starts_with("impl") {
        return None;
    }
    let rest = s["impl".len()..].trim_start();
    let for_pos = rest.find(" for")?;
    let trait_part = rest[..for_pos].trim();
    // Take the first identifier token (skip generics, lifetimes, etc.).
    let mut token = String::new();
    for ch in trait_part.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            token.push(ch);
        } else {
            if token.is_empty() {
                continue;
            }
            break;
        }
    }
    if token.is_empty() { None } else { Some(token) }
}

/// Shared name-resolution context built once from all symbols.
///
/// This avoids rebuilding the same `HashMap`s for every file during a full
/// reindex - the previous code rebuilt them N times (once per file), which
/// was O(N^2) in both time and memory.
struct NameResolution<'a> {
    resolver: Resolver<'a>,
    /// All symbols grouped by file_id for `containing_symbol` lookups.
    symbols_by_file: HashMap<i64, Vec<&'a Symbol>>,
}

impl<'a> NameResolution<'a> {
    /// Build the resolution context from the full symbol and file sets.
    fn new(
        all_symbols: &'a [Symbol],
        files: impl Iterator<Item = (i64, &'a FileEntry)> + Clone,
    ) -> Self {
        let mut symbols_by_file: HashMap<i64, Vec<&Symbol>> = HashMap::new();
        for sym in all_symbols {
            symbols_by_file.entry(sym.file_id).or_default().push(sym);
        }
        Self {
            resolver: Resolver::new(all_symbols, files),
            symbols_by_file,
        }
    }

    /// Build the resolution context from a [`GraphInputs`] snapshot.
    fn from_inputs(inputs: &'a GraphInputs) -> Self {
        let files = inputs
            .files
            .iter()
            .filter_map(|file| Some((*inputs.file_ids.get(&file.path)?, file)));
        Self::new(&inputs.all_symbols, files)
    }

    /// The symbols of one file.
    fn file_symbols(&self, file_id: i64) -> &[&'a Symbol] {
        self.symbols_by_file
            .get(&file_id)
            .map_or(&[], Vec::as_slice)
    }

    /// The edge from `source` (in `file_id`, at `line`) to `target`. `None`
    /// when that is `source` itself.
    fn edge(
        source: i64,
        file_id: i64,
        line: u32,
        target: Target,
        kind: EdgeKind,
    ) -> Option<GraphEdge> {
        (target.id != source).then_some(GraphEdge {
            source_sym: source,
            target_sym: target.id,
            kind,
            confidence: if target.file_id == file_id {
                Confidence::Extracted
            } else {
                Confidence::Inferred
            },
            source_file: Some(file_id),
            line: Some(line),
        })
    }

    /// Find the symbol that lexically contains a reference at `(file_id, line)`,
    /// using only the symbols for that file (avoids scanning all symbols).
    fn containing_symbol(&self, file_id: i64, line: u32) -> Option<i64> {
        let mut best: Option<(&Symbol, u32)> = None;
        for &sym in self.file_symbols(file_id) {
            if line >= sym.start_line && line <= sym.end_line {
                let span = sym.end_line.saturating_sub(sym.start_line);
                match best {
                    Some((_, best_span)) if span >= best_span => {}
                    _ => best = Some((sym, span)),
                }
            }
        }
        best.map(|(sym, _)| sym.id)
    }
}

/// Append `edge` unless the pass has used up its budget. Returns `false` when
/// it has, so the caller stops.
fn push_within_budget(edges: &mut Vec<GraphEdge>, edge: Option<GraphEdge>) -> bool {
    if edges.len() >= MAX_EDGES_PER_PASS {
        debug!(
            budget = MAX_EDGES_PER_PASS,
            "edge budget reached during derivation; truncating pass"
        );
        return false;
    }
    edges.extend(edge);
    true
}

/// Derive edges from symbol references (calls and type/field-access refs).
///
/// Emits `Calls` edges for `kind = "call"` refs and `References` edges for
/// `kind = "type"` or `kind = "field_access"` refs.
fn derive_ref_edges<'r>(
    refs: impl Iterator<Item = &'r SymbolRef>,
    nr: &NameResolution<'_>,
) -> Vec<GraphEdge> {
    let mut edges = Vec::new();
    // A file uses the same few names again and again, and a common one has
    // thousands of definitions to look through.
    let mut resolved: HashMap<(&str, i64, NameUse), Option<Target>> = HashMap::new();
    for r in refs {
        let (name_use, kind) = match r.kind.as_str() {
            "call" => (NameUse::Call, EdgeKind::Calls),
            "type" => (NameUse::Type, EdgeKind::References),
            "field_access" => (NameUse::Field, EdgeKind::References),
            _ => continue,
        };
        let Some(target) = *resolved
            .entry((&r.symbol_name, r.file_id, name_use))
            .or_insert_with(|| nr.resolver.resolve(&r.symbol_name, r.file_id, name_use))
        else {
            continue;
        };
        let Some(source) = nr.containing_symbol(r.file_id, r.line) else {
            continue;
        };
        let edge = NameResolution::edge(source, r.file_id, r.line, target, kind);
        if !push_within_budget(&mut edges, edge) {
            break;
        }
    }
    edges
}

/// Derive `Imports` edges from imports: every symbol of the importing file
/// links to the definition the import names.
fn derive_import_edges<'r>(
    imports: impl Iterator<Item = &'r ImportEntry>,
    nr: &NameResolution<'_>,
) -> Vec<GraphEdge> {
    let mut edges = Vec::new();
    for imp in imports {
        let name = &imp.imported_name;
        let Some(target) = nr.resolver.resolve(name, imp.file_id, NameUse::Import) else {
            continue;
        };
        for sym in nr.file_symbols(imp.file_id) {
            let edge =
                NameResolution::edge(sym.id, imp.file_id, imp.line, target, EdgeKind::Imports);
            if !push_within_budget(&mut edges, edge) {
                return edges;
            }
        }
    }
    edges
}

/// Derive `Inherits` and `Implements` edges from the `impl` blocks in `symbols`.
fn derive_impl_edges<'s>(
    symbols: impl Iterator<Item = &'s Symbol>,
    nr: &NameResolution<'_>,
) -> Vec<GraphEdge> {
    let mut edges = Vec::new();
    for sym in symbols.filter(|s| s.kind == SymbolKind::Impl) {
        let link = |name: &str, name_use, kind| {
            let target = nr.resolver.resolve(name, sym.file_id, name_use)?;
            NameResolution::edge(sym.id, sym.file_id, sym.start_line, target, kind)
        };
        edges.extend(link(&sym.name, NameUse::ImplType, EdgeKind::Inherits));
        if let Some(trait_name) = implemented_trait(sym) {
            edges.extend(link(&trait_name, NameUse::Trait, EdgeKind::Implements));
        }
    }
    edges
}

/// The trait an `impl` symbol implements, if any.
fn implemented_trait(sym: &Symbol) -> Option<String> {
    extract_trait_from_signature(sym.signature.as_deref()?)
}

/// What a change to one or more files means for the graph.
#[derive(Debug, Default)]
pub struct EdgeChanges {
    /// The files that were indexed. A removed file is not listed.
    pub file_ids: HashSet<i64>,
    /// The name of every symbol the changed files defined before or define now.
    pub names: HashSet<String>,
}

/// Bring the edges up to date after files changed (incremental update).
///
/// What the changed names mean can be different anywhere in the repository, so
/// the edges into their definitions are derived again for every file that uses
/// them, along with the edges out of the changed files (FR-008). The result is
/// what a full graph build gives.
///
/// This loads every symbol, so call it once for a batch of files.
pub fn refresh_edges(store: &IndexStore, changes: &EdgeChanges) -> Result<()> {
    let EdgeChanges { file_ids, names } = changes;
    if file_ids.is_empty() && names.is_empty() {
        return Ok(());
    }

    // Load all symbols for name resolution (cross-file targets).
    let all_symbols = store.query_symbols(&crate::types::SymbolFilter::default())?;
    let files = store.list_files_with_entries()?;
    let nr = NameResolution::new(&all_symbols, files.iter().map(|(id, file)| (*id, file)));

    let mut refs = Vec::new();
    let mut imports = Vec::new();
    for &file_id in file_ids {
        refs.extend(store.get_file_refs(file_id)?);
        imports.extend(store.get_file_imports(file_id)?);
    }
    for name in names {
        refs.extend(store.find_references(name)?);
        imports.extend(store.find_imports(name)?);
    }
    let impls = all_symbols.iter().filter(|sym| {
        file_ids.contains(&sym.file_id)
            || names.contains(&sym.name)
            || (sym.kind == SymbolKind::Impl
                && implemented_trait(sym).is_some_and(|name| names.contains(&name)))
    });

    let mut edges = derive_ref_edges(refs.iter(), &nr);
    edges.extend(derive_import_edges(imports.iter(), &nr));
    edges.extend(derive_impl_edges(impls, &nr));

    let outdated: Vec<i64> = all_symbols
        .iter()
        .filter(|sym| names.contains(&sym.name))
        .map(|sym| sym.id)
        .collect();

    // Persist in a single transaction (avoids per-edge auto-commit).
    store.begin_transaction()?;
    let result = store
        .delete_edges_into(&outdated)
        .and_then(|()| store.upsert_edges_batch(&edges));
    if result.is_ok() {
        store.commit_transaction()?;
    } else {
        // Roll back on error: BEGIN is still active, so issue a ROLLBACK.
        store.rollback_transaction();
    }
    result?;

    debug!(
        "refresh_edges: {} edges for {} files and {} names",
        edges.len(),
        file_ids.len(),
        names.len(),
    );

    Ok(())
}

/// Progress counter shared by `full_reindex` with [`derive_and_store`] so the
/// per-file loop can report incremental progress to lock-free atomics polled
/// by the UI.
type ProgressCounter = std::sync::atomic::AtomicU32;

/// A consistent read-snapshot of everything full-graph edge derivation needs.
///
/// Loading the snapshot takes four SQL scans under one brief store lock; the
/// CPU-heavy derivation ([`derive_edges_from_inputs`]) then runs with **no**
/// store lock held, so FTS search and other store readers stay available for
/// the whole derivation.  Only the final [`persist_edges`] call re-acquires
/// the store lock, and it holds it for a single write transaction touching
/// the `graph_edges` table only.
pub struct GraphInputs {
    /// Every indexed symbol (drives name resolution and per-file grouping).
    pub all_symbols: Vec<Symbol>,
    /// Every symbol reference (drives calls/references edges).
    pub all_refs: Vec<SymbolRef>,
    /// Imports grouped by `file_id` (drives imports edges).
    pub imports_by_file: HashMap<i64, Vec<ImportEntry>>,
    /// All indexed files in path order (drives iteration order + language).
    pub files: Vec<FileEntry>,
    /// `path -> file_id` for resolving each file's symbol/import groups.
    pub file_ids: HashMap<String, i64>,
}

/// Snapshot the store inputs needed for full-graph edge derivation.
///
/// Runs four read-only SQL scans (symbols, refs, imports, files) under the
/// caller's store guard; keep that guard scope short.  Pair with
/// [`derive_edges_from_inputs`] + [`persist_edges`] so the derivation runs
/// without the lock (FR-026 phased graph build).
pub fn load_graph_inputs(store: &IndexStore) -> Result<GraphInputs> {
    let all_symbols = store.query_symbols(&crate::types::SymbolFilter::default())?;
    let all_refs = store.query_all_refs()?;
    // One scan serves both the `files` list and the `file_ids` map.
    let file_rows = store.list_files_with_entries()?;
    let file_ids: HashMap<String, i64> = file_rows
        .iter()
        .map(|(id, entry)| (entry.path.clone(), *id))
        .collect();
    let files: Vec<FileEntry> = file_rows.into_iter().map(|(_, entry)| entry).collect();

    let mut imports_by_file: HashMap<i64, Vec<ImportEntry>> = HashMap::new();
    for (file_id, imp) in store.list_all_imports()? {
        imports_by_file.entry(file_id).or_default().push(imp);
    }

    Ok(GraphInputs {
        all_symbols,
        all_refs,
        imports_by_file,
        files,
        file_ids,
    })
}

/// Derive the full edge set from a [`GraphInputs`] snapshot - pure in-memory.
///
/// Performs no store access at all, so callers may run it without any lock
/// held.  Mirrors the derivation loop of the former long-held-lock
/// `derive_and_store`: ref edges for all files, then import + impl edges per
/// file (files without a detected language are skipped, matching the
/// original behaviour).
pub fn derive_edges_from_inputs(
    inputs: &GraphInputs,
    graph_done: Option<&ProgressCounter>,
) -> Vec<GraphEdge> {
    derive_from_inputs(inputs, |_| true, graph_done)
}

/// Derive the full edge set restricted to a single language - pure in-memory.
///
/// Like [`derive_edges_from_inputs`] but only emits edges whose source
/// reference and source symbol live in files of `language`.
pub fn derive_edges_from_inputs_for_language(
    inputs: &GraphInputs,
    language: &str,
    graph_done: Option<&ProgressCounter>,
) -> Vec<GraphEdge> {
    let of_language = |file: &FileEntry| file.language.as_deref() == Some(language);
    derive_from_inputs(inputs, of_language, graph_done)
}

/// Derive the edges out of the files that `wanted` accepts.
fn derive_from_inputs(
    inputs: &GraphInputs,
    wanted: impl Fn(&FileEntry) -> bool,
    graph_done: Option<&ProgressCounter>,
) -> Vec<GraphEdge> {
    let nr = NameResolution::from_inputs(inputs);
    let file_ids: Vec<i64> = inputs
        .files
        .iter()
        .filter(|file| file.language.is_some() && wanted(file))
        .filter_map(|file| inputs.file_ids.get(&file.path).copied())
        .collect();
    let sources: HashSet<i64> = file_ids.iter().copied().collect();

    let refs = inputs.all_refs.iter();
    let mut all_edges = derive_ref_edges(refs.filter(|r| sources.contains(&r.file_id)), &nr);
    for file_id in file_ids {
        if let Some(imports) = inputs.imports_by_file.get(&file_id) {
            all_edges.extend(derive_import_edges(imports.iter(), &nr));
        }
        let symbols = nr.file_symbols(file_id).iter().copied();
        all_edges.extend(derive_impl_edges(symbols, &nr));
        if let Some(done) = graph_done {
            done.fetch_add(1, AtomicOrdering::Relaxed);
        }
    }
    all_edges
}

/// Persist a derived edge set: clear + bulk-insert in one transaction, then
/// return the confidence-split [`BuildResult`] summary.
///
/// Touches only the `graph_edges` table; keep the caller's store-guard scope
/// limited to this call so FTS/store readers are blocked for a single write
/// transaction, not the derivation.
pub fn persist_edges(store: &IndexStore, edges: &[GraphEdge]) -> Result<BuildResult> {
    let start = std::time::Instant::now();

    // Persist: clear + bulk-insert in one transaction. The clear stays
    // inside the transaction so a crash between clear and commit cannot leave
    // the edge table permanently empty (which would trip the TUI empty-graph
    // guard until the next rebuild).
    store.begin_transaction()?;
    let result = (|| -> anyhow::Result<()> {
        store.clear_edges()?;
        store.upsert_edges_batch(edges)
    })();
    if result.is_ok() {
        store.commit_transaction()?;
    } else {
        store.rollback_transaction();
    }
    result?;

    // The edge table was just cleared and repopulated with exactly the
    // `edges` slice, so the confidence split can be counted in memory -
    // two SQL scans under the store lock are unnecessary.
    let edges_extracted = edges
        .iter()
        .filter(|e| e.confidence == Confidence::Extracted)
        .count();
    let edges_inferred = edges
        .iter()
        .filter(|e| e.confidence == Confidence::Inferred)
        .count();

    debug!(
        "persist_edges: {} edges ({} EXTRACTED, {} INFERRED) in {}ms",
        edges_extracted + edges_inferred,
        edges_extracted,
        edges_inferred,
        start.elapsed().as_millis()
    );

    Ok(BuildResult {
        edges_total: edges_extracted + edges_inferred,
        edges_extracted,
        edges_inferred,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

/// Rebuild the entire semantic edge graph for all indexed files.
///
/// Loads a [`GraphInputs`] snapshot, derives all edges in memory, and
/// persists them in a single transaction.  This is the full-graph path
/// used by `SymbolGraph::build` (FR-007); `CodeIndex` uses the split
/// load/derive/persist phases directly so the store lock is released during
/// the CPU-heavy derivation (FR-026).
///
/// `graph_done` (when supplied) is incremented once per file processed in the
/// import/impl loop so callers can display live progress.
pub fn derive_and_store(
    store: &IndexStore,
    graph_done: Option<&ProgressCounter>,
) -> Result<BuildResult> {
    let start = std::time::Instant::now();

    let inputs = load_graph_inputs(store)?;
    if inputs.all_symbols.is_empty() {
        store.clear_edges()?;
        return Ok(BuildResult {
            edges_total: 0,
            edges_extracted: 0,
            edges_inferred: 0,
            elapsed_ms: start.elapsed().as_millis() as u64,
        });
    }

    let all_edges = derive_edges_from_inputs(&inputs, graph_done);
    let mut result = persist_edges(store, &all_edges)?;
    result.elapsed_ms = start.elapsed().as_millis() as u64;

    debug!(
        "derive_and_store: {} edges in {}ms",
        result.edges_total, result.elapsed_ms
    );

    Ok(result)
}
