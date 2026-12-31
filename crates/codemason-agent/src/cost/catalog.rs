//! The catalog of list prices, from <https://models.dev>.
//!
//! A catalog is read from the models.dev document, from the file that the last
//! refresh left in the user's config directory, or from the snapshot in the
//! binary. The last two share one format; `scripts/update-price-snapshot.py`
//! writes the snapshot. A small list of corrections covers the Ollama Cloud
//! prices that models.dev does not have right.
//!
//! Dependencies: `chrono`, `serde_json`, `codemason_types::cost`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};

use chrono::{DateTime, Datelike, Timelike, Utc, Weekday};
use codemason_types::cost::{ListPrice, PriceTier};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The number of the file format; a file with another number is not read.
const FORMAT: u32 = 1;

/// The file of the last good refresh, in the user's codemason config directory.
const FILE_NAME: &str = "price-catalog.json";

/// The Ollama Cloud provider in models.dev.
const OLLAMA_CLOUD: &str = "ollama-cloud";

/// codemason provider ids and the models.dev provider that has their prices.
/// `generic_openai` is left out: it can be any server.
const PROVIDERS: &[(&str, &str)] = &[
    ("anthropic", "anthropic"),
    ("openai", "openai"),
    ("openai_responses", "openai"),
    ("xai", "xai"),
    ("openrouter", "openrouter"),
    ("huggingface", "huggingface"),
    ("gemini", "google"),
    ("bedrock", "amazon-bedrock"),
    ("azure_foundry", "azure"),
    ("azure_resource", "azure"),
    ("copilot", "github-copilot"),
    ("ollama_cloud", OLLAMA_CLOUD),
];

/// The Ollama Cloud families whose dated variants (`<family>:1214`) follow the
/// family's price. The tags of other models are sizes with their own prices.
const DATED_FAMILIES: &[&str] = &["deepseek-v4.1-flash", "deepseek-v4-pro"];

/// Prices by model id.
type ModelPrices = BTreeMap<String, ListPrice>;

/// Why a catalog could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// The document is not the JSON that was expected.
    #[error("invalid price catalog: {0}")]
    Json(#[from] serde_json::Error),
    /// The file has a format number that this version does not know.
    #[error("unknown price catalog format {0}")]
    Format(u32),
    /// There is no usable price for any provider of codemason.
    #[error("the price catalog has no usable price")]
    NoPrices,
}

/// List prices of the providers codemason has, by models.dev provider and model.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Catalog {
    format: u32,
    fetched_at: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    etag: Option<String>,
    // Sorted, so two versions of the file compare well.
    prices: BTreeMap<String, ModelPrices>,
}

/// The file as [`Catalog::to_file`] writes it, with the prices not yet checked.
#[derive(Deserialize)]
struct CatalogFile {
    format: u32,
    fetched_at: DateTime<Utc>,
    #[serde(default)]
    etag: Option<String>,
    prices: BTreeMap<String, Value>,
}

impl Catalog {
    /// Reads the models.dev document `api.json`, fetched at `fetched_at` with
    /// the given `etag`. Entries that are not usable are left out.
    ///
    /// # Errors
    ///
    /// Returns an error when `json` is not a JSON object, or has no usable price
    /// for a provider of codemason.
    pub fn from_models_dev(
        json: &[u8],
        fetched_at: DateTime<Utc>,
        etag: Option<String>,
    ) -> Result<Self, CatalogError> {
        let document: BTreeMap<String, Value> = serde_json::from_slice(json)?;
        let prices = document
            .iter()
            .filter(|(name, _)| PROVIDERS.iter().any(|(_, known)| known == name))
            .filter_map(|(name, provider)| {
                let models = provider.get("models")?;
                let prices = usable_prices(models, |model| parse_cost(model.get("cost")?))?;
                Some((name.clone(), prices))
            })
            .collect();
        let catalog = Self {
            format: FORMAT,
            fetched_at,
            etag,
            prices,
        };
        catalog.checked()
    }

    /// Reads the format that [`Self::to_file`] writes. Entries that are not usable
    /// are left out, as from the models.dev document.
    ///
    /// # Errors
    ///
    /// Returns an error when `json` does not have that format or has no price.
    pub fn from_file(json: &[u8]) -> Result<Self, CatalogError> {
        let file: CatalogFile = serde_json::from_slice(json)?;
        let prices = file.prices.iter().filter_map(|(name, models)| {
            let prices = usable_prices(models, |price| {
                ListPrice::deserialize(price).ok() // no-error-ok: a bad entry is skipped
            })?;
            Some((name.clone(), prices))
        });
        let catalog = Self {
            format: file.format,
            fetched_at: file.fetched_at,
            etag: file.etag,
            prices: prices.collect(),
        };
        catalog.checked()
    }

    /// Writes the catalog in the format of the file on disk.
    ///
    /// # Errors
    ///
    /// Returns an error when a price is not a finite number.
    pub fn to_file(&self) -> Result<Vec<u8>, CatalogError> {
        Ok(serde_json::to_vec(self)?)
    }

    /// The prices that ship in the binary.
    #[must_use]
    pub fn snapshot() -> Self {
        let json = include_bytes!("../../assets/price-snapshot.json");
        Self::from_file(json).unwrap_or_else(|error| {
            // A test reads the asset, so this is not expected to happen. Without
            // prices every cost is unknown, and nothing else breaks.
            tracing::error!(%error, "The price snapshot in the binary is not readable");
            Self {
                format: FORMAT,
                fetched_at: DateTime::UNIX_EPOCH,
                etag: None,
                prices: BTreeMap::new(),
            }
        })
    }

    /// Reads the catalog file at `path`, or takes the snapshot when there is no
    /// file or it is not readable. The latter logs a warning.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        let error = match std::fs::read(path) {
            Ok(json) => match Self::from_file(&json) {
                Ok(catalog) => return catalog,
                Err(error) => error.to_string(),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Self::snapshot(),
            Err(error) => error.to_string(),
        };
        tracing::warn!(
            path = %path.display(),
            %error,
            "The price catalog is not readable; using the prices that ship with codemason"
        );
        Self::snapshot()
    }

    /// The same prices, found at `at` to be still those of the source.
    pub(super) fn confirmed(&self, at: DateTime<Utc>) -> Self {
        Self {
            fetched_at: at,
            ..self.clone()
        }
    }

    /// When the prices were downloaded, or last found to be unchanged.
    #[must_use]
    pub const fn fetched_at(&self) -> DateTime<Utc> {
        self.fetched_at
    }

    /// The `ETag` of the download, to ask whether it changed.
    #[must_use]
    pub fn etag(&self) -> Option<&str> {
        self.etag.as_deref()
    }

    /// The list price of a model of a codemason provider for a request that
    /// starts at `at`, or `None` when none is known.
    ///
    /// The model id must match exactly, apart from the dated DeepSeek models of
    /// Ollama Cloud.
    #[must_use]
    pub fn price(&self, provider_id: &str, model_id: &str, at: DateTime<Utc>) -> Option<ListPrice> {
        let (_, provider) = PROVIDERS.iter().find(|(id, _)| *id == provider_id)?;
        let listed = |model: &str| self.prices.get(*provider)?.get(model);
        if *provider != OLLAMA_CLOUD {
            return listed(model_id).cloned();
        }
        let family = dated_family(model_id).unwrap_or(model_id);
        let price = listed(model_id).or_else(|| listed(family));
        CORRECTIONS
            .iter()
            .find(|c| c.model == family && c.when.includes(at) && c.replaces.as_ref() == price)
            .map(|correction| &correction.price)
            .or(price)
            .cloned()
    }

    /// `self`, when it has the known format and at least one price.
    fn checked(self) -> Result<Self, CatalogError> {
        if self.format != FORMAT {
            return Err(CatalogError::Format(self.format));
        }
        if self.prices.values().all(BTreeMap::is_empty) {
            return Err(CatalogError::NoPrices);
        }
        Ok(self)
    }
}

/// The prices that `read` finds in `models` and that can be charged, or `None` if
/// there is none.
fn usable_prices(
    models: &Value,
    read: impl Fn(&Value) -> Option<ListPrice>,
) -> Option<ModelPrices> {
    let prices: ModelPrices = models
        .as_object()?
        .iter()
        .filter_map(|(id, model)| Some((id.clone(), read(model).filter(ListPrice::is_usable)?)))
        .collect();
    (!prices.is_empty()).then_some(prices)
}

/// Reads a models.dev `cost`, or returns `None` when a rate in it is missing or
/// not a number.
///
/// `context_over_200k` is not read, because `tiers` repeats it.
fn parse_cost(cost: &Value) -> Option<ListPrice> {
    let mut price = parse_rates(cost)?;
    if let Some(entries) = cost.get("tiers") {
        for entry in entries.as_array()? {
            let tier = entry.get("tier")?;
            if tier.get("type")?.as_str()? != "context" {
                continue;
            }
            let rates = parse_rates(entry)?;
            price.tiers.push(PriceTier {
                above_input_tokens: tier.get("size")?.as_u64()?,
                input: rates.input,
                output: rates.output,
                cache_read: rates.cache_read,
                cache_write: rates.cache_write,
            });
        }
    }
    Some(price)
}

/// The four rates of a price or of a tier, as a price without tiers. Only the
/// cache rates may be missing.
fn parse_rates(cost: &Value) -> Option<ListPrice> {
    let mut price = ListPrice {
        input: cost.get("input")?.as_f64()?,
        output: cost.get("output")?.as_f64()?,
        ..ListPrice::default()
    };
    if let Some(value) = cost.get("cache_read").filter(|v| !v.is_null()) {
        price.cache_read = Some(value.as_f64()?);
    }
    if let Some(value) = cost.get("cache_write").filter(|v| !v.is_null()) {
        price.cache_write = Some(value.as_f64()?);
    }
    Some(price)
}

/// The family of a dated DeepSeek model, such as `deepseek-v4.1-flash:1214`.
fn dated_family(model_id: &str) -> Option<&str> {
    let (family, date) = model_id.split_once(':')?;
    let is_date = date.len() == 4 && date.bytes().all(|b| b.is_ascii_digit());
    (is_date && DATED_FAMILIES.contains(&family)).then_some(family)
}

/// A price of Ollama Cloud that models.dev does not have right.
#[derive(Debug, Deserialize)]
struct Correction {
    model: String,
    when: When,
    /// The models.dev price this was written against; `None`: it had no price.
    /// The correction applies only while that is still so. A change in models.dev
    /// wins, and an old correction cannot hide a new price.
    replaces: Option<ListPrice>,
    price: ListPrice,
}

/// The hours in which a [`Correction`] applies.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
enum When {
    /// 12:00 to 18:00 UTC, Monday to Friday.
    Peak,
    Always,
}

impl When {
    fn includes(&self, at: DateTime<Utc>) -> bool {
        match self {
            Self::Peak => {
                !matches!(at.weekday(), Weekday::Sat | Weekday::Sun)
                    && (12..18).contains(&at.hour())
            }
            Self::Always => true,
        }
    }
}

/// The corrections for Ollama Cloud, checked against <https://ollama.com/pricing>.
static CORRECTIONS: LazyLock<Vec<Correction>> = LazyLock::new(|| {
    let json = include_bytes!("../../assets/price-corrections.json");
    serde_json::from_slice(json).unwrap_or_else(|error| {
        tracing::error!(%error, "The price corrections in the binary are not readable");
        Vec::new()
    })
});

/// The file of the last good refresh, or `None` when the user has no config
/// directory.
#[must_use]
pub fn catalog_file() -> Option<PathBuf> {
    codemason_config::Config::global_config_dir().map(|dir| dir.join(FILE_NAME))
}

/// The catalog in use; `None` until the first use.
static CURRENT: RwLock<Option<Arc<Catalog>>> = RwLock::new(None);

/// Returns the catalog this process uses: the last one installed, else the file
/// of the last good refresh, else the snapshot.
#[must_use]
pub fn current_catalog() -> Arc<Catalog> {
    if let Some(catalog) = &*CURRENT.read().unwrap_or_else(PoisonError::into_inner) {
        return Arc::clone(catalog);
    }
    let mut current = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
    // Another thread may have been first; the closure runs only if not.
    let catalog = current.get_or_insert_with(|| {
        Arc::new(catalog_file().map_or_else(Catalog::snapshot, |file| Catalog::load(&file)))
    });
    Arc::clone(catalog)
}

/// Forgets the catalog in use, so that the next use reads the file again, as a
/// new process does.
#[doc(hidden)]
pub fn forget_catalog() {
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = None;
}

/// Makes `catalog` the one this process uses from now on. A [`PriceBook`] that
/// exists keeps the one it has.
///
/// [`PriceBook`]: super::PriceBook
pub fn install_catalog(catalog: Catalog) {
    *CURRENT.write().unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(catalog));
}
