//! What is left on the user's Ollama Cloud account, for `/cost`.
//!
//! [`fetch`] asks for the balance and for the total of the last 24 hours at the
//! same time, and [`render`] writes them down. The key is sent to the given
//! server only: no redirect is followed. Neither an error nor a log line has the
//! key or quotes an answer.
//!
//! The shape of the answers is taken from the schema in Ollama's repository
//! (`docs/openapi.yaml`). It was not checked against the live service.
//!
//! Dependencies: `reqwest`, `codemason_types::cost` (how an amount is written).

use std::sync::Arc;
use std::time::Duration;

use codemason_types::cost::{CostState, format_cost};
use reqwest::{Client, StatusCode, redirect};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use super::refresh::{Lookup, RefreshSource};

/// The address of Ollama Cloud, the only server that has these figures.
pub const OLLAMA_CLOUD_URL: &str = "https://ollama.com";

/// What `/cost` says when there are no figures.
pub const UNAVAILABLE: &str = "Ollama account figures not available\n";

/// The largest answer that is read, in bytes. They are a few kilobytes.
const MAX_BYTES: usize = 1024 * 1024;

/// What is left of the usage that the plan includes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum IncludedCredit {
    /// A plan with credits, in USD.
    Usd {
        /// What is left in this period.
        left: f64,
        /// What the plan includes in a full period.
        allowance: f64,
    },
    /// An older plan with limits, in percent left.
    Percent {
        /// Of the limit of the session.
        session: f64,
        /// Of the limit of the week.
        weekly: f64,
    },
}

/// The figures of an account.
#[derive(Debug, Clone, PartialEq)]
pub struct OllamaAccount {
    /// What is left of the plan.
    pub included: IncludedCredit,
    /// What is left of the credit that was bought, in USD.
    pub purchased_usd: f64,
    /// What all programs together used in the last 24 hours, in USD; `None` when
    /// it is not known.
    pub last_24h_usd: Option<f64>,
}

/// Why there are no figures. No message quotes the answer.
#[derive(Debug, thiserror::Error)]
pub enum AccountError {
    /// No answer, or none in time.
    #[error("the request failed")]
    Http(#[from] reqwest::Error),
    /// The server did not send the figures.
    #[error("the server answered with status {0}")]
    Status(StatusCode),
    /// The answer is too large to be the figures.
    #[error("the answer is larger than {MAX_BYTES} bytes")]
    TooLarge,
    /// The answer is not the JSON that was expected.
    #[error("the answer is not valid (line {line}, column {column})")]
    Invalid {
        /// The line of the first error.
        line: usize,
        /// The column of the first error.
        column: usize,
    },
}

/// The answer of `/api/balance`.
#[derive(Deserialize)]
struct Balance {
    included: Included,
    purchased: Purchased,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Included {
    Credit {
        balance_usd: f64,
        allowance_usd: f64,
    },
    Limits {
        session: Limit,
        weekly: Limit,
    },
}

#[derive(Deserialize)]
struct Limit {
    remaining_percent: f64,
}

#[derive(Deserialize)]
struct Purchased {
    balance_usd: f64,
}

/// The answer of `/api/usage`.
#[derive(Deserialize)]
struct Usage {
    totals: Totals,
}

#[derive(Deserialize)]
struct Totals {
    usage_usd: Option<f64>,
}

/// Asks the server at `base` for the figures of the account that `api_key`
/// belongs to. Takes no longer than `total`.
///
/// # Errors
///
/// Returns an error when the balance cannot be read. When only the total of the
/// last 24 hours cannot be, it is `None`.
pub async fn fetch(
    api_key: &str,
    base: &str,
    total: Duration,
) -> Result<OllamaAccount, AccountError> {
    let client = Client::builder()
        .timeout(total)
        .redirect(redirect::Policy::none())
        // The end of the process does not wait for the lookup of the name.
        .dns_resolver(Arc::new(Lookup(RefreshSource::default().lookup)))
        .user_agent("codemason")
        .build()?;
    // The limit holds for each of them, and so for both.
    let (balance, usage) = tokio::join!(
        get::<Balance>(&client, api_key, format!("{base}/api/balance")),
        get::<Usage>(&client, api_key, format!("{base}/api/usage?range=24h")),
    );
    let last_24h_usd = match usage {
        Ok(usage) => {
            if usage.totals.usage_usd.is_none() {
                tracing::debug!("Ollama's usage answer has no usage_usd");
            }
            usage.totals.usage_usd
        }
        Err(error) => {
            tracing::warn!(%error, "Ollama's total of the last 24 hours is not available");
            None
        }
    };
    let balance = balance?;
    Ok(OllamaAccount {
        included: match balance.included {
            Included::Credit {
                balance_usd,
                allowance_usd,
            } => IncludedCredit::Usd {
                left: balance_usd,
                allowance: allowance_usd,
            },
            Included::Limits { session, weekly } => IncludedCredit::Percent {
                session: session.remaining_percent,
                weekly: weekly.remaining_percent,
            },
        },
        purchased_usd: balance.purchased.balance_usd,
        last_24h_usd,
    })
}

/// Reads the JSON at `url`.
///
/// Assumes that the answers follow the published schema, `BalanceResponse` and
/// `UsageResponse`. One that does not is [`AccountError::Invalid`].
async fn get<T: DeserializeOwned>(
    client: &Client,
    api_key: &str,
    url: String,
) -> Result<T, AccountError> {
    // `bearer_auth` marks the header as sensitive, which hides it in debug output.
    let mut response = client.get(url).bearer_auth(api_key).send().await?;
    if response.status() != StatusCode::OK {
        return Err(AccountError::Status(response.status()));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > MAX_BYTES {
            return Err(AccountError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    // The message of the JSON error can quote the answer.
    serde_json::from_slice(&body).map_err(|error| AccountError::Invalid {
        line: error.line(),
        column: error.column(),
    })
}

/// Writes the figures for `/cost`, one per line and with a line break at the end,
/// or the one line that says that there are none.
#[must_use]
pub fn render(result: &Result<OllamaAccount, AccountError>) -> String {
    let Ok(account) = result else {
        return UNAVAILABLE.to_string();
    };
    let included = match account.included {
        IncludedCredit::Usd { left, allowance } => {
            format!("{} of {} included credit left", usd(left), usd(allowance))
        }
        IncludedCredit::Percent { session, weekly } => {
            format!("{session:.0}% of the session and {weekly:.0}% of the week left")
        }
    };
    let purchased = usd(account.purchased_usd);
    let mut lines = format!("Ollama account: {included}, {purchased} purchased\n");
    if let Some(total) = account.last_24h_usd {
        let total = usd(total);
        lines.push_str(&format!(
            "Ollama total, last 24 hours, all programs: {total}\n"
        ));
    }
    lines
}

/// Writes an amount that is known.
fn usd(amount: f64) -> String {
    format_cost(CostState::Actual, amount, 2).unwrap_or_default()
}
