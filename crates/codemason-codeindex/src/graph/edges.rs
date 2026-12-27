//! Edge derivation for the semantic code graph.
//!
//! Edges are derived deterministically from the indexed symbols, imports,
//! and references - no LLM or embeddings are used.  See the parent module
//! docs for an overview.

use super::BuildResult;
use crate::graph::resolve::{NameUse, Resolver, Target};
use crate::store::IndexStore;
use crate::types::{
    Confidence, EdgeKind, FileEntry, GraphEdge, ImportEntry, Symbol, SymbolFilter, SymbolKind,
    SymbolRef,
};
use anyhow::{Context, Result};
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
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
    /// Build the resolution context from a resolver and the symbols of every
    /// file that edges can start in.
    fn new(resolver: Resolver<'a>, file_symbols: &'a [Symbol]) -> Self {
        let mut symbols_by_file: HashMap<i64, Vec<&Symbol>> = HashMap::new();
        for sym in file_symbols {
            symbols_by_file.entry(sym.file_id).or_default().push(sym);
        }
        Self {
            resolver,
            symbols_by_file,
        }
    }

    /// Build the resolution context from a [`GraphInputs`] snapshot.
    fn from_inputs(inputs: &'a GraphInputs) -> Self {
        let files = inputs
            .files
            .iter()
            .filter_map(|file| Some((*inputs.file_ids.get(&file.path)?, file)));
        Self::new(
            Resolver::new(&inputs.all_symbols, files),
            &inputs.all_symbols,
        )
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
    ///
    /// Of equally small symbols, the first by name wins, so that the answer
    /// does not depend on the order in which the symbols were loaded.
    fn containing_symbol(&self, file_id: i64, line: u32) -> Option<i64> {
        self.file_symbols(file_id)
            .iter()
            .filter(|sym| (sym.start_line..=sym.end_line).contains(&line))
            .min_by_key(|sym| (sym.end_line - sym.start_line, &sym.name, sym.id))
            .map(|sym| sym.id)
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

/// A reference and the definition it means.
struct RefLink<'r> {
    used_at: &'r SymbolRef,
    target: Target,
    kind: EdgeKind,
}

/// Find the definition each reference means, and drop those without one.
///
/// Gives `Calls` links for `kind = "call"` refs and `References` links for
/// `kind = "type"` or `kind = "field_access"` refs.
fn resolve_refs<'r>(
    refs: impl Iterator<Item = &'r SymbolRef>,
    resolver: &Resolver<'_>,
) -> Vec<RefLink<'r>> {
    // A file uses the same few names again and again, and a common one has
    // thousands of definitions to look through.
    let mut resolved: HashMap<(&str, i64, NameUse), Option<Target>> = HashMap::new();
    refs.filter_map(|used_at| {
        let (name_use, kind) = match used_at.kind.as_str() {
            "call" => (NameUse::Call, EdgeKind::Calls),
            "type" => (NameUse::Type, EdgeKind::References),
            "field_access" => (NameUse::Field, EdgeKind::References),
            _ => return None,
        };
        let (name, file_id) = (used_at.symbol_name.as_str(), used_at.file_id);
        let target = (*resolved
            .entry((name, file_id, name_use))
            .or_insert_with(|| resolver.resolve(name, file_id, name_use)))?;
        Some(RefLink {
            used_at,
            target,
            kind,
        })
    })
    .collect()
}

/// Derive edges from resolved references: the symbol around each reference
/// links to the definition it means.
fn derive_ref_edges(links: &[RefLink<'_>], nr: &NameResolution<'_>) -> Vec<GraphEdge> {
    let mut edges = Vec::new();
    for link in links {
        let (file_id, line) = (link.used_at.file_id, link.used_at.line);
        let Some(source) = nr.containing_symbol(file_id, line) else {
            continue;
        };
        let edge = NameResolution::edge(source, file_id, line, link.target, link.kind);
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

/// How often [`refresh_edges`] and [`build_edges`] try to work without keeping
/// the store, when the index changes under them, before they keep it.
const MAX_SHARED_ATTEMPTS: usize = 3;

/// Bring the edges up to date after files changed (incremental update).
///
/// What the changed names mean can be different anywhere in the repository, so
/// the edges into their definitions are derived again for every file that uses
/// them, along with the edges out of the changed files (FR-008). The result is
/// what a full graph build gives.
///
/// `lock_store` gives access to the store. It is called for each step that
/// needs the store and the result is dropped after it, so other readers get
/// their turn while the links are worked out. When the index changed in the
/// meantime the update starts over: symbol IDs do not survive an index update,
/// so its links could point at symbols that are gone.
pub fn refresh_edges<S: Deref<Target = IndexStore>>(
    lock_store: impl Fn() -> S,
    changes: &EdgeChanges,
) -> Result<()> {
    if changes.file_ids.is_empty() && changes.names.is_empty() {
        return Ok(());
    }
    for _ in 0..MAX_SHARED_ATTEMPTS {
        if try_refresh_edges(&lock_store, changes)? {
            return Ok(());
        }
    }
    let store = lock_store();
    try_refresh_edges(|| &*store, changes)?;
    Ok(())
}

/// One attempt of [`refresh_edges`]. Returns `false`, with nothing stored, when
/// the store changed before the edges could be stored.
fn try_refresh_edges<S: Deref<Target = IndexStore>>(
    lock_store: impl Fn() -> S,
    changes: &EdgeChanges,
) -> Result<bool> {
    let start = std::time::Instant::now();
    let (inputs, version) = {
        let store = lock_store();
        (RefreshInputs::load(&store, changes)?, store.change_count())
    };

    let files = inputs.files.iter().map(|(id, file)| (*id, file));
    let resolver = Resolver::new(&inputs.definitions, files);
    let links = resolve_refs(inputs.refs.iter(), &resolver);
    // A common name is used all over the repository but means something in few
    // files, so only those files' symbols are loaded.
    let mut linked_files: HashSet<i64> = links.iter().map(|link| link.used_at.file_id).collect();
    linked_files.extend(inputs.imports.iter().map(|imp| imp.file_id));

    let mut file_symbols = Vec::new();
    let mut stored = Vec::new();
    {
        let store = lock_store();
        for file_id in linked_files {
            file_symbols.extend(store.get_file_symbols(file_id)?);
        }
        for sym in &inputs.definitions {
            if changes.names.contains(&sym.name) {
                stored.extend(store.query_edges_into(sym.id)?);
            }
        }
    }

    let nr = NameResolution::new(resolver, &file_symbols);
    let mut edges = derive_ref_edges(&links, &nr);
    edges.extend(derive_import_edges(inputs.imports.iter(), &nr));
    edges.extend(derive_impl_edges(inputs.impls.iter(), &nr));

    // Most edges are stored already, and writing is the slowest part.
    let mut missing: HashMap<_, GraphEdge> = edges
        .into_iter()
        .map(|edge| ((edge.source_sym, edge.target_sym, edge.kind), edge))
        .collect();
    let mut outdated = Vec::new();
    for edge in stored {
        let key = (edge.source_sym, edge.target_sym, edge.kind);
        match missing.get(&key) {
            Some(derived) if *derived == edge => {
                missing.remove(&key);
            }
            Some(_) => {}
            None => outdated.push(edge),
        }
    }
    let missing: Vec<GraphEdge> = missing.into_values().collect();

    let store = lock_store();
    if store.change_count() != version {
        debug!("refresh_edges: the index changed during the update; starting over");
        return Ok(false);
    }
    // Persist in a single transaction (avoids per-edge auto-commit).
    store.begin_transaction()?;
    let result = store
        .delete_edges_batch(&outdated)
        .and_then(|()| store.upsert_edges_batch(&missing));
    if result.is_ok() {
        store.commit_transaction()?;
    } else {
        // Roll back on error: BEGIN is still active, so issue a ROLLBACK.
        store.rollback_transaction();
    }
    result?;

    debug!(
        "refresh_edges: {} edges stored and {} deleted for {} files and {} names in {}ms",
        missing.len(),
        outdated.len(),
        changes.file_ids.len(),
        changes.names.len(),
        start.elapsed().as_millis(),
    );
    Ok(true)
}

/// The part of the index that an incremental update looks at.
struct RefreshInputs {
    /// The references in the changed files and to the changed names.
    refs: Vec<SymbolRef>,
    /// The imports in the changed files and of the changed names.
    imports: Vec<ImportEntry>,
    /// The `impl` blocks in the changed files and for the changed names.
    impls: Vec<Symbol>,
    /// Every definition that a name used in one of the above can mean, and
    /// every definition of a changed name.
    definitions: Vec<Symbol>,
    /// Every indexed file.
    files: Vec<(i64, FileEntry)>,
}

impl RefreshInputs {
    fn load(store: &IndexStore, changes: &EdgeChanges) -> Result<Self> {
        let EdgeChanges { file_ids, names } = changes;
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
        let mut impls = store.query_symbols(&SymbolFilter {
            kind: Some(SymbolKind::Impl),
            ..SymbolFilter::default()
        })?;
        impls.retain(|sym| {
            file_ids.contains(&sym.file_id)
                || names.contains(&sym.name)
                || implemented_trait(sym).is_some_and(|name| names.contains(&name))
        });

        let traits: Vec<String> = impls.iter().filter_map(implemented_trait).collect();
        let mut used: HashSet<&str> = names.iter().chain(&traits).map(String::as_str).collect();
        used.extend(refs.iter().map(|r| r.symbol_name.as_str()));
        used.extend(imports.iter().map(|imp| imp.imported_name.as_str()));
        used.extend(impls.iter().map(|sym| sym.name.as_str()));
        let mut definitions = Vec::new();
        for name in used {
            definitions.extend(store.find_symbols(name)?);
        }
        Ok(Self {
            refs,
            imports,
            impls,
            definitions,
            files: store.list_files_with_entries()?,
        })
    }
}

/// Progress counter shared by `full_reindex` with [`derive_and_store`] so the
/// per-file loop can report incremental progress to lock-free atomics polled
/// by the UI.
pub type ProgressCounter = std::sync::atomic::AtomicU32;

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
    let all_symbols = store.query_symbols(&SymbolFilter::default())?;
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
    let refs = refs.filter(|r| sources.contains(&r.file_id));
    let mut all_edges = derive_ref_edges(&resolve_refs(refs, &nr.resolver), &nr);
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

/// Build the graph in steps that hold the store only briefly (FR-026).
///
/// `lock_store` is called once to snapshot the inputs and once to store the
/// edges; the derivation between them runs without the store, so FTS search
/// and the other store readers stay available. With `language` the graph holds
/// only the edges out of files in that language. `graph_total` and
/// `graph_done` report the progress in files.
///
/// When the index changed before the edges could be stored, the build starts
/// over, as in [`refresh_edges`]: edges to symbols that are gone cannot be
/// stored, so one saved file would fail the whole build.
pub fn build_edges<S: Deref<Target = IndexStore>>(
    lock_store: impl Fn() -> S,
    language: Option<&str>,
    graph_total: &ProgressCounter,
    graph_done: &ProgressCounter,
) -> Result<BuildResult> {
    for _ in 0..MAX_SHARED_ATTEMPTS {
        if let Some(result) = try_build_edges(&lock_store, language, graph_total, graph_done)? {
            return Ok(result);
        }
    }
    let store = lock_store();
    try_build_edges(|| &*store, language, graph_total, graph_done)?
        .context("the index changed while the graph build held it")
}

/// One attempt of [`build_edges`]. Returns `None`, with nothing stored, when
/// the store changed before the edges could be stored.
fn try_build_edges<S: Deref<Target = IndexStore>>(
    lock_store: impl Fn() -> S,
    language: Option<&str>,
    graph_total: &ProgressCounter,
    graph_done: &ProgressCounter,
) -> Result<Option<BuildResult>> {
    graph_total.store(0, AtomicOrdering::Relaxed);
    graph_done.store(0, AtomicOrdering::Relaxed);
    let (inputs, version) = {
        let store = lock_store();
        (load_graph_inputs(&store)?, store.change_count())
    };
    graph_total.store(inputs.files.len() as u32, AtomicOrdering::Relaxed);
    let edges = match language {
        Some(lang) => derive_edges_from_inputs_for_language(&inputs, lang, Some(graph_done)),
        None => derive_edges_from_inputs(&inputs, Some(graph_done)),
    };
    let store = lock_store();
    if store.change_count() != version {
        debug!("build_edges: the index changed during the build; starting over");
        return Ok(None);
    }
    persist_edges(&store, &edges).map(Some)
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
