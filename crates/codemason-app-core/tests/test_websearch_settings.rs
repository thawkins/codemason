//! Tests for the web-search engine settings behind `Config > Setup >
//! Websearch`: the snapshot the dialog edits and the file a save writes.
//!
//! These tests verify:
//! - the snapshot lists every engine `mf_search` knows, in `SEARCH_ENGINES`
//!   order, with the stored key and polite-pool address read out of the config;
//! - a switched-off engine reads as off and is recorded in
//!   `websearch.disabled_engines`, sorted;
//! - a save preserves the keys the dialog does not own, so the config file
//!   loses nothing;
//! - clearing a key removes it rather than storing an empty string, and
//!   switching every engine back on removes the `websearch` section;
//! - `differs_from` sees a change to the switch, the key or the address and
//!   nothing else.

use codemason_app_core::app::{WebsearchEngineSettings, WebsearchSettings};
use codemason_config::Config;

mod support;

/// The engine with `id` from `settings`.
fn engine<'a>(settings: &'a WebsearchSettings, id: &str) -> &'a WebsearchEngineSettings {
    settings
        .engines
        .iter()
        .find(|e| e.id == id)
        .unwrap_or_else(|| panic!("{id} is missing from the settings"))
}

/// The engine with `id` from `settings`, to change.
fn engine_mut<'a>(
    settings: &'a mut WebsearchSettings,
    id: &str,
) -> &'a mut WebsearchEngineSettings {
    settings
        .engines
        .iter_mut()
        .find(|e| e.id == id)
        .unwrap_or_else(|| panic!("{id} is missing from the settings"))
}

/// A config with a stored key for every keyed engine and a polite-pool address.
fn configured() -> Config {
    let mut config = Config::default();
    config.langsearch_api_key = Some("ls-stored".to_string());
    config.tavily_api_key = Some("tvly-stored".to_string());
    config.perplexity_api_key = Some("pplx-stored".to_string());
    config.exa_api_key = Some("exa-stored".to_string());
    config.serper_api_key = Some("serper-stored".to_string());
    config.openalex_email = Some("reader@example.com".to_string());
    config
}

#[test]
fn test_settings_list_every_engine_in_search_engines_order() {
    let settings = WebsearchSettings::from_config(&Config::default());
    let ids: Vec<&str> = settings.engines.iter().map(|e| e.id).collect();
    assert_eq!(
        ids,
        codemason_config::SEARCH_ENGINES.to_vec(),
        "the dialog must offer exactly the engines mf_search knows, in its order"
    );
}

#[test]
fn test_settings_show_the_stored_credentials_and_switches() {
    let mut config = configured();
    config.websearch.set_enabled("exa", false);
    config.websearch.set_enabled("wikipedia", false);
    let settings = WebsearchSettings::from_config(&config);

    let tavily = engine(&settings, "tavily");
    assert_eq!(
        tavily.api_key.as_str(),
        "tvly-stored",
        "the dialog shows the key already stored"
    );
    assert!(tavily.enabled, "an engine nothing switched off is enabled");
    assert!(tavily.needs_api_key, "Tavily needs a key field");
    assert_eq!(
        tavily.env_var,
        Some("TAVILY_API_KEY"),
        "the card names the variable that overrides the stored key"
    );

    let exa = engine(&settings, "exa");
    assert!(!exa.enabled, "a switched-off engine reads as off");
    assert_eq!(
        exa.api_key.as_str(),
        "exa-stored",
        "its key is still shown, so switching back on needs no retyping"
    );

    let wikipedia = engine(&settings, "wikipedia");
    assert!(
        !wikipedia.enabled,
        "the keyless engines carry the switch too"
    );
    assert!(!wikipedia.needs_api_key, "Wikipedia needs no key");
    assert_eq!(wikipedia.env_var, None, "and no variable overrides it");

    let openalex = engine(&settings, "openalex");
    assert!(!openalex.needs_api_key, "OpenAlex is keyless");
    assert!(openalex.needs_contact_email, "OpenAlex takes an address");
    assert_eq!(openalex.contact_email.as_str(), "reader@example.com");
    assert_eq!(openalex.env_var, Some("OPENALEX_EMAIL"));
}

#[test]
fn test_clearing_a_credential_removes_its_key_from_the_file() {
    let settings = WebsearchSettings::from_config(&configured());
    let mut root: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(r#"{"username":"alice"}"#).expect("parse");
    settings.write_json(&mut root).expect("write");
    assert_eq!(root["tavily_api_key"], "tvly-stored");

    let mut cleared = settings.clone();
    for e in &mut cleared.engines {
        e.api_key.clear();
        e.contact_email.clear();
    }
    cleared.write_json(&mut root).expect("write");
    assert!(
        !root.contains_key("tavily_api_key"),
        "a cleared key must be removed, not stored blank: {root:?}"
    );
    assert!(
        !root.contains_key("openalex_email"),
        "a cleared address must be removed too: {root:?}"
    );
    assert!(
        !root.contains_key("websearch"),
        "nothing is switched off, so the section is not written: {root:?}"
    );
    assert_eq!(
        root["username"], "alice",
        "the write must keep every key the dialog does not own"
    );
}

#[test]
fn test_switching_engines_off_records_them_sorted() {
    let mut settings = WebsearchSettings::from_config(&Config::default());
    for e in &mut settings.engines {
        // Switch most off, in an order that is not the catalogue's.
        if matches!(e.id, "wikipedia" | "openalex" | "tavily") {
            e.enabled = false;
        }
    }
    let mut root = serde_json::Map::new();
    settings.write_json(&mut root).expect("write");
    assert_eq!(
        root["websearch"]["disabled_engines"],
        serde_json::json!(["openalex", "tavily", "wikipedia"]),
        "the switch list is sorted so one switch always writes one file: {root:?}"
    );
}

#[test]
fn test_differs_from_sees_a_switch_a_key_and_an_address() {
    let settings = WebsearchSettings::from_config(&configured());
    assert!(
        !settings.differs_from(&settings.clone()),
        "an untouched snapshot has nothing to save"
    );

    let mut switched = settings.clone();
    engine_mut(&mut switched, "serper").enabled = false;
    assert!(settings.differs_from(&switched), "a switch is a change");

    let mut keyed = settings.clone();
    engine_mut(&mut keyed, "tavily").api_key = "tvly-new".to_string();
    assert!(settings.differs_from(&keyed), "a key is a change");

    let mut addressed = settings.clone();
    engine_mut(&mut addressed, "openalex").contact_email = "new@example.com".to_string();
    assert!(
        settings.differs_from(&addressed),
        "the polite-pool address is a change"
    );
}

#[test]
fn test_saving_writes_the_switch_and_the_key_and_keeps_the_rest() {
    // The write target is a process-global; the guard holds the lock for the
    // whole test and restores the previous target on drop. env-isolation:
    // scratch_config_target() holds the binary-wide global_env_lock.
    let config = crate::scratch_config_target();
    std::fs::write(config.path(), r#"{"username":"alice","theme":"nord"}"#)
        .expect("seed the config file");

    let mut app = support::make_app();
    let mut settings = WebsearchSettings::from_config(&Config::default());
    for e in &mut settings.engines {
        if e.id == "wikipedia" {
            e.enabled = false;
        }
        if e.id == "tavily" {
            e.api_key = "  tvly-typed  ".to_string();
        }
        if e.id == "openalex" {
            e.contact_email = "reader@example.com".to_string();
        }
    }
    app.save_websearch_settings(&settings)
        .expect("the settings are saved");

    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("read the saved config"),
    )
    .expect("parse the saved config");
    assert_eq!(
        written["websearch"]["disabled_engines"],
        serde_json::json!(["wikipedia"]),
        "the switch is written: {written}"
    );
    assert_eq!(
        written["tavily_api_key"], "tvly-typed",
        "the key is written with its surrounding whitespace trimmed: {written}"
    );
    assert_eq!(
        written["openalex_email"], "reader@example.com",
        "the polite-pool address is written: {written}"
    );
    assert_eq!(written["username"], "alice", "unrelated keys survive");
    assert_eq!(written["theme"], "nord", "unrelated keys survive");
}

#[test]
fn test_switching_every_engine_back_on_removes_the_section() {
    let config = crate::scratch_config_target();
    std::fs::write(
        config.path(),
        r#"{"websearch":{"disabled_engines":["tavily","wikipedia"]}}"#,
    )
    .expect("seed the config file");

    let mut app = support::make_app();
    let mut settings = WebsearchSettings::from_config(&Config::default());
    for e in &mut settings.engines {
        e.enabled = true;
    }
    app.save_websearch_settings(&settings)
        .expect("the settings are saved");

    let written: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(config.path()).expect("read the saved config"),
    )
    .expect("parse the saved config");
    assert!(
        written.get("websearch").is_none(),
        "a config with nothing switched off carries no section: {written}"
    );
}
