//! The pages one run did not read because of the rules of their site.
//!
//! Depends on [`crate::source::canonical_url`] for telling pages apart.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

use super::{FetchFailure, FetchFailureKind};
use crate::source::canonical_url;

/// Why the rules of a site kept a page from being requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefusalKind {
    /// robots.txt or agents.txt does not allow it.
    NotAllowed,
    /// One of these files could not be read, so no page of the site is.
    RulesUnreadable,
}

impl RefusalKind {
    /// The kind of refusal that `error` is, or `None` for any other error.
    pub(crate) fn of(error: &anyhow::Error) -> Option<Self> {
        match error.downcast_ref::<FetchFailure>()?.kind {
            FetchFailureKind::SiteRules => Some(Self::NotAllowed),
            FetchFailureKind::SiteRulesUnreadable => Some(Self::RulesUnreadable),
            FetchFailureKind::Timeout
            | FetchFailureKind::Network
            | FetchFailureKind::SecurityBlocked
            | FetchFailureKind::HttpStatus
            | FetchFailureKind::AuthWall
            | FetchFailureKind::JsShell
            | FetchFailureKind::Extraction => None,
        }
    }
}

/// A page that the rules of its site kept from being read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefusedPage {
    /// The page's address.
    pub url: String,
    /// Whether the rules say no or could not be read.
    pub kind: RefusalKind,
    /// Which file said no, or could not be read. It holds no text of that file.
    pub reason: String,
    /// The user named the page with `--from-url`.
    pub named: bool,
}

/// The refused pages of a run, each once, in the order met. Clones share them.
#[derive(Debug, Clone, Default)]
pub struct RefusedPages(Arc<Mutex<Vec<RefusedPage>>>);

impl RefusedPages {
    /// Add `page`, unless it is here already.
    pub(crate) fn add(&self, page: RefusedPage) {
        let mut pages = self.lock();
        let url = canonical_url(&page.url);
        if !pages.iter().any(|known| canonical_url(&known.url) == url) {
            pages.push(page);
        }
    }

    /// Take out the page at `url`, which was read after all: two passes asked for
    /// it at once, and its site lets only one page be read.
    pub(crate) fn remove(&self, url: &str) {
        let url = canonical_url(url);
        self.lock().retain(|page| canonical_url(&page.url) != url);
    }

    /// The pages so far.
    #[must_use]
    pub fn list(&self) -> Vec<RefusedPage> {
        self.lock().clone()
    }

    /// Replace the pages, at the start of a run or when one is resumed.
    pub(crate) fn reset(&self, pages: Vec<RefusedPage>) {
        *self.lock() = pages;
    }

    fn lock(&self) -> MutexGuard<'_, Vec<RefusedPage>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
