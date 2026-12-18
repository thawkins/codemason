//! Registration coverage for the `openai_account` provider (spec `codexauth`
//! FR-001).
//!
//! FR-001 requires the provider under id `openai_account` with display name
//! `OpenAI Account (ChatGPT)` in the provider registry and the wire-profile
//! table, without changing the existing `openai` provider. Everything here is
//! offline: no client is created and no endpoint is contacted.

use codemason_llm::provider::create_default_registry;
use codemason_llm::provider::openai_account::{
    OPENAI_ACCOUNT_DISPLAY_NAME, OPENAI_ACCOUNT_PROVIDER_ID, OpenAiAccountProvider,
};
use codemason_llm::provider::wire::profile_table::{OPENAI_CHAT, OPENAI_RESPONSES, profile_for};

#[test]
fn test_openai_account_provider_is_registered_with_id_and_display_name() {
    let registry = create_default_registry();
    let provider = registry
        .get(OPENAI_ACCOUNT_PROVIDER_ID)
        .expect("FR-001: openai_account must be registered in the default registry");
    assert_eq!(provider.id(), "openai_account");
    assert_eq!(provider.name(), "OpenAI Account (ChatGPT)");
    assert_eq!(OPENAI_ACCOUNT_PROVIDER_ID, "openai_account");
    assert_eq!(OPENAI_ACCOUNT_DISPLAY_NAME, "OpenAI Account (ChatGPT)");
    assert!(
        provider.as_any_static().is::<OpenAiAccountProvider>(),
        "the registered provider must be the OpenAiAccountProvider"
    );
    assert!(
        registry
            .list()
            .iter()
            .any(|p| p.id == "openai_account" && p.name == "OpenAI Account (ChatGPT)"),
        "the registry's provider list must carry the openai_account entry"
    );
}

#[test]
fn test_openai_account_provider_declares_the_responses_wire_profile() {
    assert_eq!(profile_for("openai_account"), Some(OPENAI_RESPONSES));
}

#[test]
fn test_openai_account_registration_leaves_openai_provider_untouched() {
    let registry = create_default_registry();
    let openai = registry
        .get("openai")
        .expect("openai provider stays registered");
    assert_eq!(openai.id(), "openai");
    assert_eq!(openai.name(), "OpenAI");
    assert_eq!(profile_for("openai"), Some(OPENAI_CHAT));
    assert!(
        registry.get("openai_account").is_some(),
        "both OpenAI providers are registered at once"
    );
}

#[test]
fn test_openai_account_provider_has_no_credential_env_variable() {
    // D-4: the account credential is an OAuth token pair in provider_auth, never
    // an environment variable.
    assert_eq!(
        codemason_config::credential_env::provider_credential_env_vars("openai_account").len(),
        0
    );
    assert!(codemason_config::credential_env::provider_credential_env("openai_account").is_none());
}
