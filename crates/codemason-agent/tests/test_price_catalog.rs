//! The catalog of list prices: parsing models.dev, the file on disk, the
//! snapshot in the binary, and the Ollama Cloud corrections.

// Rust 2024 makes `std::env::set_var`/`remove_var` unsafe; this is the one
// sanctioned test use (AGENTS-LANGUAGE.md, Core Code Rules).
#![allow(unsafe_code)]

use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use codemason_agent::cost::{Catalog, current_catalog, forget_catalog, install_catalog};
use codemason_types::cost::PriceTier;

/// A small part of `https://models.dev/api.json`, with one provider that
/// codemason does not have.
const EXTRACT: &str = r#"{
  "anthropic": {"id": "anthropic", "models": {
    "claude-opus-5-6": {"id": "claude-opus-5-6", "cost":
      {"input": 4, "output": 20, "cache_read": 0.2, "cache_write": 5}},
    "claude-haiku-5-5": {"id": "claude-haiku-5-5", "cost":
      {"input": 0.1, "output": 0.5, "cache_read": 0.01, "cache_write": 0.125,
       "tiers": [{"input": 0.5, "output": 2.5, "cache_read": 0.05, "cache_write": 0.625,
                  "tier": {"type": "context", "size": 100000}}],
       "context_over_200k": {"input": 9, "output": 9}}}
  }},
  "ollama-cloud": {"id": "ollama-cloud", "models": {
    "deepseek-v4.1-flash": {"cost": {"input": 0.15, "output": 0.6, "cache_read": 0.003}},
    "gpt-oss:120b": {"cost": {"input": 0.15, "output": 0.6, "cache_read": 0.014}},
    "mistral-large-4": {"cost": {"input": 0.68, "output": 2.09, "cache_read": 0.07}},
    "beam": {"id": "beam"}
  }},
  "elsewhere": {"id": "elsewhere", "models": {
    "stray-model": {"cost": {"input": 1, "output": 1}}
  }}
}"#;

fn at(time: &str) -> DateTime<Utc> {
    time.parse().expect("time")
}

/// A Thursday, outside the peak hours.
fn off_peak() -> DateTime<Utc> {
    at("2026-12-31T11:59:00Z")
}

/// The same day, inside the peak hours.
fn peak() -> DateTime<Utc> {
    at("2026-12-31T12:00:00Z")
}

fn parse(json: &str) -> Catalog {
    Catalog::from_models_dev(json.as_bytes(), off_peak(), None).expect("catalog")
}

fn input(catalog: &Catalog, model: &str, time: DateTime<Utc>) -> Option<f64> {
    catalog
        .price("ollama_cloud", model, time)
        .map(|price| price.input)
}

#[test]
fn test_parses_known_providers_only() {
    let catalog = parse(EXTRACT);
    let price = catalog
        .price("anthropic", "claude-opus-5-6", off_peak())
        .expect("price");
    assert_eq!((price.input, price.output), (4.0, 20.0));
    assert_eq!(
        (price.cache_read, price.cache_write),
        (Some(0.2), Some(5.0))
    );
    assert_eq!(price.tiers, []);

    assert!(input(&catalog, "gpt-oss:120b", off_peak()).is_some());
    let file = String::from_utf8(catalog.to_file().expect("file")).expect("utf-8");
    assert!(!file.contains("stray-model"), "{file}");
}

#[test]
fn test_context_tiers_are_read_and_context_over_200k_is_ignored() {
    let price = parse(EXTRACT)
        .price("anthropic", "claude-haiku-5-5", off_peak())
        .expect("price");
    assert_eq!(
        price.tiers,
        [PriceTier {
            above_input_tokens: 100_000,
            input: 0.5,
            output: 2.5,
            cache_read: Some(0.05),
            cache_write: Some(0.625),
        }]
    );
}

#[test]
fn test_maps_provider_names() {
    let names = [
        ("anthropic", "anthropic"),
        ("openai", "openai"),
        ("xai", "xai"),
        ("openrouter", "openrouter"),
        ("huggingface", "huggingface"),
        ("openai_responses", "openai"),
        ("gemini", "google"),
        ("bedrock", "amazon-bedrock"),
        ("azure_foundry", "azure"),
        ("azure_resource", "azure"),
        ("copilot", "github-copilot"),
        ("ollama_cloud", "ollama-cloud"),
    ];
    for (provider, models_dev) in names {
        let json = serde_json::json!({
            models_dev: {"models": {"m": {"cost": {"input": 1, "output": 2}}}}
        });
        let price = parse(&json.to_string()).price(provider, "m", off_peak());
        assert_eq!(price.map(|p| p.output), Some(2.0), "{provider}");
    }
    let catalog = parse(EXTRACT);
    assert_eq!(
        catalog.price("generic_openai", "claude-opus-5-6", off_peak()),
        None
    );
}

#[test]
fn test_bad_entries_are_skipped() {
    let catalog = parse(
        r#"{"openai": {"models": {
            "negative": {"cost": {"input": -1, "output": 1}},
            "string": {"cost": {"input": "1", "output": 1}},
            "missing": {"cost": {"output": 1}},
            "bad-cache": {"cost": {"input": 1, "output": 1, "cache_read": -1}},
            "bad-tier": {"cost": {"input": 1, "output": 1,
                "tiers": [{"input": 1, "tier": {"type": "context", "size": 5}}]}},
            "no-cost": {},
            "good": {"cost": {"input": 1, "output": 2, "surprise": [1]}},
            "free": {"cost": {"input": 0, "output": 0}}
        }}, "google": 7}"#,
    );
    let price = |model| catalog.price("openai", model, off_peak());
    for model in [
        "negative",
        "string",
        "missing",
        "bad-cache",
        "bad-tier",
        "no-cost",
    ] {
        assert_eq!(price(model), None, "{model}");
    }
    assert_eq!(price("good").map(|p| p.output), Some(2.0));
    let free = price("free").expect("a free model has a price");
    assert_eq!((free.input, free.output), (0.0, 0.0));
}

#[test]
fn test_unusable_documents_are_errors() {
    for json in [
        "{}",
        "[]",
        "not json",
        r#"{"openai": {"models": {"m": {"cost": {"input": -1, "output": 1}}}}}"#,
        r#"{"elsewhere": {"models": {"m": {"cost": {"input": 1, "output": 1}}}}}"#,
    ] {
        let result = Catalog::from_models_dev(json.as_bytes(), off_peak(), None);
        assert!(result.is_err(), "{json}");
    }
}

#[test]
fn test_file_round_trip() {
    let etag = Some("\"abc\"".to_string());
    let catalog = Catalog::from_models_dev(EXTRACT.as_bytes(), peak(), etag).expect("catalog");
    let file = catalog.to_file().expect("file");
    let read = Catalog::from_file(&file).expect("read");
    assert_eq!(read, catalog);
    assert_eq!(read.fetched_at(), peak());
    assert_eq!(read.etag(), Some("\"abc\""));

    let mut other: serde_json::Value = serde_json::from_slice(&file).expect("json");
    other["format"] = 2.into();
    assert!(Catalog::from_file(other.to_string().as_bytes()).is_err());

    let empty = r#"{"format":1,"fetched_at":"2026-12-31T00:00:00Z","prices":{}}"#;
    assert!(Catalog::from_file(empty.as_bytes()).is_err());
}

#[test]
fn test_load_uses_the_file_and_falls_back_to_the_snapshot() {
    let dir = crate::test_temp_dir().expect("temp dir");
    let path = dir.path().join("price-catalog.json");
    assert_eq!(Catalog::load(&path), Catalog::snapshot());

    std::fs::write(&path, "{ broken").expect("write");
    assert_eq!(Catalog::load(&path), Catalog::snapshot());

    let catalog = parse(EXTRACT);
    std::fs::write(&path, catalog.to_file().expect("file")).expect("write");
    assert_eq!(Catalog::load(&path), catalog);
}

#[test]
fn test_snapshot_has_prices_for_ollama_cloud() {
    let price = Catalog::snapshot()
        .price("ollama_cloud", "glm-5.4", off_peak())
        .expect("price");
    assert_eq!((price.input, price.output), (1.4, 4.4));
    assert_eq!(price.cache_read, Some(0.26));
}

#[test]
fn test_deepseek_peak() {
    let catalog = Catalog::snapshot();
    for (time, expected) in [
        ("2026-12-31T11:59:00Z", 0.15),
        ("2026-12-31T12:00:00Z", 0.30),
        ("2026-12-31T17:59:00Z", 0.30),
        ("2026-12-31T18:00:00Z", 0.15),
        ("2027-01-01T12:00:00Z", 0.30),
        ("2027-01-02T13:00:00Z", 0.15),
    ] {
        let price = input(&catalog, "deepseek-v4.1-flash", at(time));
        assert_eq!(price, Some(expected), "{time}");
    }
    let pro = catalog
        .price("ollama_cloud", "deepseek-v4-pro", peak())
        .expect("price");
    assert_eq!((pro.input, pro.output), (1.32, 3.96));
    assert_eq!(pro.cache_read, Some(0.044));
}

/// The corrections must match the snapshot they ship with.
#[test]
fn test_corrections_apply_to_the_snapshot() {
    let catalog = Catalog::snapshot();
    assert_eq!(input(&catalog, "beam", off_peak()), Some(0.125));
    assert_eq!(input(&catalog, "mistral-large-4", off_peak()), Some(0.7));
}

#[test]
fn test_dated_deepseek_follows_family() {
    // The snapshot lists the dated model, the extract only the family.
    for catalog in [Catalog::snapshot(), parse(EXTRACT)] {
        for time in [off_peak(), peak()] {
            let family = catalog.price("ollama_cloud", "deepseek-v4.1-flash", time);
            assert!(family.is_some());
            let dated = catalog.price("ollama_cloud", "deepseek-v4.1-flash:1214", time);
            assert_eq!(dated, family);
        }
        assert_eq!(input(&catalog, "gpt-oss:999b", off_peak()), None);
        assert_eq!(input(&catalog, "gpt-oss:1214", off_peak()), None);
        assert_eq!(input(&catalog, "deepseek-v4.1-flash:70b", off_peak()), None);
    }
}

#[test]
fn test_correction_gives_way() {
    let changed = EXTRACT
        .replace(
            r#"{"input": 0.15, "output": 0.6, "cache_read": 0.003}"#,
            r#"{"input": 0.20, "output": 0.6, "cache_read": 0.003}"#,
        )
        .replace(
            r#"{"id": "beam"}"#,
            r#"{"id": "beam", "cost": {"input": 0.5, "output": 1}}"#,
        );
    let catalog = parse(&changed);
    assert_eq!(input(&catalog, "deepseek-v4.1-flash", peak()), Some(0.20));
    assert_eq!(input(&catalog, "beam", peak()), Some(0.5));

    let catalog = parse(EXTRACT);
    assert_eq!(input(&catalog, "deepseek-v4.1-flash", peak()), Some(0.30));
    assert_eq!(input(&catalog, "beam", peak()), Some(0.125));
}

/// The corrections are Ollama Cloud's: another provider's `beam` is not theirs.
#[test]
fn test_corrections_are_for_ollama_cloud_only() {
    let catalog = Catalog::snapshot();
    assert_eq!(catalog.price("openai", "beam", off_peak()), None);
}

/// The file is checked like the document it came from: a bad entry is no reason
/// to lose the others.
#[test]
fn test_bad_entries_of_the_file_are_skipped() {
    let tier = |tier: &str| format!(r#"{{"input": 1, "output": 1, "tiers": [{tier}]}}"#);
    let bad = [
        r#"{"input": -1, "output": 1}"#.to_string(),
        r#"{"input": 1, "output": 1, "cache_read": -1}"#.to_string(),
        r#"{"input": 1}"#.to_string(),
        r#"{"input": "1", "output": 1}"#.to_string(),
        "7".to_string(),
        tier(r#"{"above_input_tokens": 5, "input": -1, "output": 1}"#),
        tier(r#"{"above_input_tokens": -5, "input": 1, "output": 1}"#),
        tier(r#"{"input": 1, "output": 1}"#),
    ];
    let file = |models: &str| {
        format!(
            r#"{{"format": 1, "fetched_at": "2026-12-31T00:00:00Z",
                "prices": {{"openai": {{{models}}}, "google": 7}}}}"#
        )
    };
    for bad in bad {
        let models = format!(r#""bad": {bad}, "good": {{"input": 1, "output": 2}}"#);
        let catalog = Catalog::from_file(file(&models).as_bytes()).expect("catalog");
        assert_eq!(catalog.price("openai", "bad", off_peak()), None, "{bad}");
        let good = catalog.price("openai", "good", off_peak());
        assert_eq!(good.map(|price| price.output), Some(2.0), "{bad}");

        let alone = file(&format!(r#""bad": {bad}"#));
        assert!(Catalog::from_file(alone.as_bytes()).is_err(), "{bad}");
    }
}

/// Collects the log of this thread.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("lock").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Puts `XDG_CONFIG_HOME` back when dropped, and the snapshot to use.
struct ConfigHome(Option<std::ffi::OsString>);

impl ConfigHome {
    /// The caller holds the env lock of this binary.
    fn set(dir: &std::path::Path) -> Self {
        let before = std::env::var_os("XDG_CONFIG_HOME");
        // SAFETY: see above.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", dir) };
        crate::pin_catalog();
        forget_catalog();
        Self(before)
    }
}

impl Drop for ConfigHome {
    fn drop(&mut self) {
        match &self.0 {
            // SAFETY: the test still holds the env lock.
            Some(value) => unsafe { std::env::set_var("XDG_CONFIG_HOME", value) },
            // SAFETY: the test still holds the env lock.
            None => unsafe { std::env::remove_var("XDG_CONFIG_HOME") },
        }
        install_catalog(Catalog::snapshot());
    }
}

#[test]
fn test_the_catalog_in_use_comes_from_the_config_directory() {
    let _lock = crate::global_env_lock();
    let dir = crate::test_temp_dir().expect("temp dir");
    let _home = ConfigHome::set(dir.path());
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _log = tracing::subscriber::set_default(subscriber);
    let logged = || String::from_utf8(log.0.lock().expect("lock").clone()).expect("utf-8");

    let path = dir.path().join("codemason/price-catalog.json");
    std::fs::create_dir_all(dir.path().join("codemason")).expect("config dir");
    let catalog = parse(EXTRACT);
    std::fs::write(&path, catalog.to_file().expect("file")).expect("write");
    assert_eq!(*current_catalog(), catalog);
    assert_eq!(logged(), "");

    std::fs::write(&path, "{ broken").expect("write");
    assert_eq!(*current_catalog(), catalog, "it is read once");
    forget_catalog();
    for _ in 0..2 {
        assert_eq!(*current_catalog(), Catalog::snapshot());
    }
    let logged = logged();
    assert_eq!(logged.lines().count(), 1, "{logged}");
    assert!(logged.contains("WARN") && logged.contains("price-catalog.json"));
}

/// The snapshot script and the parser agree on what a usable price is.
#[cfg(unix)]
#[test]
fn test_the_snapshot_script_reads_as_the_parser_does() {
    let tiers = |tiers: &str| format!(r#"{{"input": 1, "output": 1, "tiers": {tiers}}}"#);
    let tier = |tier: &str| tiers(&format!(r#"[{{"input": 2, "output": 2, "tier": {tier}}}]"#));
    let costs = [
        r#"{"input": 1, "output": 2, "cache_read": 0.1}"#.to_string(),
        r#"{"input": -1, "output": 2}"#.to_string(),
        tiers("[]"),
        tiers("null"),
        tiers("{}"),
        tiers("[7]"),
        tiers(r#"[{"input": 2, "output": 2}]"#),
        tier("null"),
        tier("7"),
        tier(r#"{"size": 5}"#),
        tier(r#"{"type": 5, "size": 5}"#),
        tier(r#"{"type": "context"}"#),
        tier(r#"{"type": "context", "size": 5}"#),
        tier(r#"{"type": "context", "size": -5}"#),
        tier(r#"{"type": "context", "size": 5.0}"#),
        tier(r#"{"type": "context", "size": "5"}"#),
        tier(r#"{"type": "context", "size": true}"#),
        tier(r#"{"type": "other"}"#),
    ];
    let models: Vec<String> = costs
        .iter()
        .enumerate()
        .map(|(index, cost)| format!(r#""m{index:02}": {{"cost": {cost}}}"#))
        .collect();
    let models = models.join(",");
    // The script wants a price for each of its providers.
    let providers: Vec<String> = [
        "amazon-bedrock",
        "anthropic",
        "azure",
        "github-copilot",
        "google",
        "huggingface",
        "ollama-cloud",
        "openai",
        "openrouter",
        "xai",
    ]
    .iter()
    .map(|name| format!(r#""{name}": {{"models": {{{models}}}}}"#))
    .collect();
    let document = format!("{{{}}}", providers.join(","));

    let dir = crate::test_temp_dir().expect("temp dir");
    let (source, out) = (dir.path().join("api.json"), dir.path().join("out.json"));
    std::fs::write(&source, &document).expect("write");
    let script = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../scripts/update-price-snapshot.py"
    );
    let run = std::process::Command::new("python3")
        .arg(script)
        .arg(&source)
        .args(["--fetched-at", "2026-12-31", "--out"])
        .arg(&out)
        .output()
        .expect("python3");
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "{stderr}");

    let written = Catalog::from_file(&std::fs::read(&out).expect("read")).expect("catalog");
    let day = at("2026-12-31T00:00:00Z");
    let parsed = Catalog::from_models_dev(document.as_bytes(), day, None).expect("catalog");
    assert_eq!(written, parsed);
    for (index, usable) in [(0, true), (2, true), (6, false), (12, true), (13, false)] {
        let price = parsed.price("openai", &format!("m{index:02}"), day);
        assert_eq!(price.is_some(), usable, "{}", costs[index]);
    }
}
