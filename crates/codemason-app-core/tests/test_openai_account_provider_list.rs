//! Coverage for the `openai_account` entry in the provider picker list
//! (spec `codexauth` FR-001).
//!
//! The provider setup dialog and `/provider` build their picker from
//! [`PROVIDER_LIST`], so the new provider must appear there under the display
//! name FR-001 states and immediately after `OpenAI (GPT)`.

use codemason_agent::provider::create_default_registry;
use codemason_app_core::app::PROVIDER_LIST;

#[test]
fn test_provider_list_places_openai_account_immediately_after_openai() {
    let ids: Vec<&str> = PROVIDER_LIST.iter().map(|(id, _)| *id).collect();
    let openai = ids
        .iter()
        .position(|id| *id == "openai")
        .expect("PROVIDER_LIST must contain openai");
    let account = ids
        .iter()
        .position(|id| *id == "openai_account")
        .expect("PROVIDER_LIST must contain openai_account");
    assert_eq!(
        account,
        openai + 1,
        "openai_account must sit immediately after OpenAI (GPT) in PROVIDER_LIST"
    );
    assert_eq!(PROVIDER_LIST[openai].1, "OpenAI (GPT)");
    assert_eq!(PROVIDER_LIST[account].1, "OpenAI Account (ChatGPT)");
    assert_eq!(
        PROVIDER_LIST
            .iter()
            .filter(|(id, _)| *id == "openai_account")
            .count(),
        1,
        "openai_account must appear once in PROVIDER_LIST"
    );
}

#[test]
fn test_provider_list_entries_all_have_a_registered_provider() {
    // A picker entry with no registered provider would select a provider id
    // that cannot build a client. The `openai_account` display name must also
    // agree with the registry's own name (FR-001).
    let registry = create_default_registry();
    for (pid, pname) in PROVIDER_LIST {
        let provider = registry
            .get(pid)
            .unwrap_or_else(|| panic!("PROVIDER_LIST names {pid:?} but no provider registers it"));
        if *pid == "openai_account" {
            assert_eq!(
                provider.name(),
                *pname,
                "the picker name and the provider display name must agree"
            );
        }
    }
}
