//! Research collections in the app (gap G6): `/research collection`,
//! `/research move`, and what the Research List's collection drawer and
//! Collection editor call.
//!
//! The collections live in `research/_collections/` under the focused
//! project ([`codemason_research::collection`]); every call here reads or
//! writes those small files directly.
//!
//! Dependencies: `codemason-research` (the collection files).

use codemason_research::cli::CollectionAction;
pub use codemason_research::collection::{Collection, CollectionDefaults};

use super::App;

/// Render one collection for the transcript.
#[must_use]
pub fn format_collection(collection: &Collection) -> String {
    let mut text = format!("**{}**\n\n", collection.name);
    if collection.instructions.trim().is_empty() {
        text.push_str("Instructions: none\n");
    } else {
        text.push_str(&format!(
            "Instructions: {}\n",
            collection.instructions.trim()
        ));
    }
    if collection.pinned_sources.is_empty() {
        text.push_str("Pinned sources: none\n");
    } else {
        text.push_str("Pinned sources:\n");
        for source in &collection.pinned_sources {
            text.push_str(&format!("- {source}\n"));
        }
    }
    let defaults = &collection.defaults;
    let set: Vec<String> = [
        ("depth", &defaults.depth),
        ("tier", &defaults.tier),
        ("mode", &defaults.mode),
        ("format", &defaults.format),
    ]
    .into_iter()
    .filter_map(|(key, value)| value.as_ref().map(|v| format!("{key} {v}")))
    .collect();
    if set.is_empty() {
        text.push_str("Defaults: none\n");
    } else {
        text.push_str(&format!("Defaults: {}\n", set.join(", ")));
    }
    text
}

impl App {
    /// The focused project's research root.
    fn collection_root(&self) -> std::path::PathBuf {
        self.cwd_path.join("research")
    }

    /// The focused project's collections, by name; none when they cannot be
    /// read.
    #[must_use]
    pub fn research_collections(&self) -> Vec<Collection> {
        codemason_research::collection::list(&self.collection_root()).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "research: could not list collections");
            Vec::new()
        })
    }

    /// Write `collection`, replacing one of the same name.
    ///
    /// # Errors
    ///
    /// Why it could not be written.
    pub fn research_collection_save(&mut self, collection: &Collection) -> Result<(), String> {
        codemason_research::collection::save(&self.collection_root(), collection)
            .map_err(|e| e.to_string())?;
        self.status = format!("research: saved collection '{}'", collection.name);
        Ok(())
    }

    /// Delete collection `name`. Its items keep their `collection:` field.
    ///
    /// # Errors
    ///
    /// Why it could not be deleted.
    pub fn research_collection_delete(&mut self, name: &str) -> Result<(), String> {
        codemason_research::collection::delete(&self.collection_root(), name)
            .map_err(|e| e.to_string())?;
        self.status = format!("research: deleted collection '{name}'");
        Ok(())
    }

    /// Put item `name` in `collection` (`None` takes it out), as
    /// `/research move` does.
    pub fn research_move_from_menu(&mut self, name: &str, collection: Option<&str>) {
        self.session.force_new_message = true;
        let cmd = codemason_research::cli::ResearchCliCommand::Move {
            name: name.to_string(),
            collection: collection.map(str::to_string),
        };
        let invocation = format!("/research move {name} {}", collection.unwrap_or("none"));
        self.dispatch_research_command(cmd, invocation);
    }

    /// Run a `/research collection` action and say what it did.
    pub(crate) fn run_collection_action(&mut self, action: CollectionAction) -> String {
        let root = self.collection_root();
        let result = match action {
            CollectionAction::List => {
                let collections = self.research_collections();
                if collections.is_empty() {
                    Ok("No collections. `/research collection create <name> \
                        [instructions]` makes one."
                        .to_string())
                } else {
                    Ok(collections
                        .iter()
                        .map(|c| format!("- {}", c.name))
                        .collect::<Vec<_>>()
                        .join("\n"))
                }
            }
            CollectionAction::Show { name } => codemason_research::collection::load(&root, &name)
                .map(|c| format_collection(&c))
                .map_err(|e| e.to_string()),
            CollectionAction::Create { name, instructions } => {
                // Creating over an existing collection keeps what the command
                // does not set.
                let mut collection = codemason_research::collection::load(&root, &name)
                    .unwrap_or_else(|_| Collection {
                        name: name.clone(),
                        ..Collection::default()
                    });
                if !instructions.trim().is_empty() {
                    collection.instructions = instructions;
                }
                self.research_collection_save(&collection)
                    .map(|()| format!("[ok] Saved collection '{name}'."))
            }
            CollectionAction::Delete { name } => self
                .research_collection_delete(&name)
                .map(|()| format!("[ok] Deleted collection '{name}'; its items keep the label.")),
        };
        match result {
            Ok(text) => text,
            Err(e) => format!("**Error:** {e}"),
        }
    }
}
