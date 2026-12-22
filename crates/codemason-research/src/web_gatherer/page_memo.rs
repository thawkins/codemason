//! The pages one run has fetched, so that none is fetched twice.
//!
//! Depends on [`crate::source::canonical_url`] for telling pages apart.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::OnceCell;

use super::WebFetchedPage;

/// Remembers fetched pages by address. Share one between the gatherers of a
/// run whose passes can find the same page.
#[derive(Debug, Default)]
pub struct PageMemo {
    pages: Mutex<HashMap<String, Arc<OnceCell<WebFetchedPage>>>>,
}

impl PageMemo {
    /// The page at `url`: the one fetched earlier, or what `fetch` gives now.
    ///
    /// Two callers that want the same page at the same time share one fetch.
    /// A failure is not remembered, so a later pass tries again.
    pub(super) async fn get_or_fetch(
        &self,
        url: &str,
        fetch: impl Future<Output = anyhow::Result<WebFetchedPage>>,
    ) -> anyhow::Result<WebFetchedPage> {
        let page = {
            let mut pages = self.pages.lock().unwrap_or_else(PoisonError::into_inner);
            pages
                .entry(crate::source::canonical_url(url))
                .or_default()
                .clone()
        };
        page.get_or_try_init(|| fetch).await.cloned()
    }
}
