//! The provider list's stored-credential facts: which providers have a
//! credential in the credential store (`App::providers_with_stored_credentials`),
//! and the confirmation asked before one is cleared
//! (`ProviderSetupStep::ClearCredentialConfirm`).

mod support;

use crate::term_events::{KeyCode, KeyEvent, KeyModifiers, handle_key};
use codemason_app_core::app::{PROVIDER_LIST, ProviderSetupStep};

/// `code` with no modifiers.
fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

/// Index of `provider_id` in [`PROVIDER_LIST`].
fn provider_index(provider_id: &str) -> usize {
    PROVIDER_LIST
        .iter()
        .position(|(id, _)| *id == provider_id)
        .expect("provider is in PROVIDER_LIST")
}

/// The provider list step, highlighted on `provider_id`.
fn list_step(provider_id: &str, force_key_entry: bool) -> ProviderSetupStep {
    ProviderSetupStep::SelectProvider {
        selected: provider_index(provider_id),
        force_key_entry,
    }
}

#[tokio::test]
async fn providers_with_stored_credentials_lists_stored_ones_in_list_order() {
    let app = support::make_app();
    app.storage
        .set_provider_auth("openai", "sk-openai-test")
        .expect("store openai key");
    app.storage
        .set_provider_auth("anthropic", "sk-ant-test")
        .expect("store anthropic key");
    // Ollama keeps an empty value as the marker that it was selected, which is
    // not a credential.
    app.storage
        .set_provider_auth("ollama", "")
        .expect("store ollama marker");

    assert_eq!(
        app.providers_with_stored_credentials(),
        vec!["anthropic", "openai"],
        "only the stored credentials, in PROVIDER_LIST order"
    );
}

#[tokio::test]
async fn ask_clear_provider_credential_asks_only_for_a_stored_credential() {
    let mut app = support::make_app();
    app.storage
        .set_provider_auth("anthropic", "sk-ant-test")
        .expect("store anthropic key");

    app.provider_setup = Some(list_step("anthropic", false));
    app.ask_clear_provider_credential(provider_index("anthropic"));
    match app.provider_setup.as_ref().expect("setup") {
        ProviderSetupStep::ClearCredentialConfirm {
            provider_id,
            provider_name,
            selected,
            force_key_entry,
        } => {
            assert_eq!(provider_id, "anthropic");
            assert_eq!(provider_name, "Anthropic (Claude)");
            assert_eq!(*selected, provider_index("anthropic"));
            assert!(!force_key_entry);
        }
        other => panic!("expected ClearCredentialConfirm, got {other:?}"),
    }

    // A provider with no stored credential has nothing to clear, so nothing is
    // asked about it.
    app.provider_setup = Some(list_step("openai", false));
    app.ask_clear_provider_credential(provider_index("openai"));
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectProvider { .. })
        ),
        "an unasked provider left the list: {:?}",
        app.provider_setup
    );
}

#[tokio::test]
async fn enter_on_the_question_clears_the_stored_credential() {
    let mut app = support::make_app();
    app.storage
        .set_provider_auth("anthropic", "sk-ant-test")
        .expect("store anthropic key");
    app.provider_setup = Some(list_step("anthropic", true));
    app.ask_clear_provider_credential(provider_index("anthropic"));

    assert!(handle_key(&mut app, key(KeyCode::Enter)).await.is_none());

    assert!(
        app.storage
            .get_provider_auth("anthropic")
            .expect("read credential")
            .is_none(),
        "Enter must remove the stored credential"
    );
    assert!(
        app.providers_with_stored_credentials().is_empty(),
        "the cleared provider is no longer marked"
    );
    assert!(
        app.status.starts_with("[ok]") && app.status.contains("Anthropic (Claude)"),
        "the status reports the provider cleared: {}",
        app.status
    );
    match app.provider_setup.as_ref().expect("setup") {
        ProviderSetupStep::SelectProvider {
            selected,
            force_key_entry,
        } => {
            assert_eq!(*selected, provider_index("anthropic"), "back on the row");
            assert!(*force_key_entry, "the list step is restored as it was");
        }
        other => panic!("expected the provider list again, got {other:?}"),
    }
}

#[tokio::test]
async fn esc_on_the_question_keeps_the_credential_and_the_flow() {
    let mut app = support::make_app();
    app.storage
        .set_provider_auth("anthropic", "sk-ant-test")
        .expect("store anthropic key");
    app.provider_setup = Some(list_step("anthropic", false));
    app.ask_clear_provider_credential(provider_index("anthropic"));

    assert!(handle_key(&mut app, key(KeyCode::Esc)).await.is_none());

    assert_eq!(
        app.storage
            .get_provider_auth("anthropic")
            .expect("read credential")
            .as_deref(),
        Some("sk-ant-test"),
        "Esc must leave the credential alone"
    );
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectProvider { .. })
        ),
        "Esc returns to the provider list rather than closing the flow: {:?}",
        app.provider_setup
    );
}

#[tokio::test]
async fn a_typing_key_on_the_question_keeps_asking() {
    let mut app = support::make_app();
    app.storage
        .set_provider_auth("anthropic", "sk-ant-test")
        .expect("store anthropic key");
    app.provider_setup = Some(list_step("anthropic", false));
    app.ask_clear_provider_credential(provider_index("anthropic"));

    assert!(
        handle_key(&mut app, key(KeyCode::Char('x')))
            .await
            .is_none()
    );

    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::ClearCredentialConfirm { .. })
        ),
        "a key the question does not use leaves it asking: {:?}",
        app.provider_setup
    );
    assert_eq!(
        app.storage
            .get_provider_auth("anthropic")
            .expect("read credential")
            .as_deref(),
        Some("sk-ant-test"),
        "no key other than Enter clears the credential"
    );
}

#[tokio::test]
async fn c_on_a_stored_credential_asks_to_clear_it() {
    let mut app = support::make_app();
    app.storage
        .set_provider_auth("anthropic", "sk-ant-test")
        .expect("store anthropic key");
    app.provider_setup = Some(list_step("anthropic", false));

    assert!(
        handle_key(&mut app, key(KeyCode::Char('c')))
            .await
            .is_none()
    );

    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::ClearCredentialConfirm { .. })
        ),
        "c is the keyboard path to the row's Clear button: {:?}",
        app.provider_setup
    );
    assert_eq!(
        app.storage
            .get_provider_auth("anthropic")
            .expect("read credential")
            .as_deref(),
        Some("sk-ant-test"),
        "c asks before it clears, as the button does"
    );
}

#[tokio::test]
async fn c_on_a_provider_with_no_stored_credential_keeps_the_list() {
    let mut app = support::make_app();
    app.provider_setup = Some(list_step("openai", true));

    assert!(
        handle_key(&mut app, key(KeyCode::Char('c')))
            .await
            .is_none()
    );

    match app.provider_setup.as_ref().expect("setup") {
        ProviderSetupStep::SelectProvider {
            selected,
            force_key_entry,
        } => {
            assert_eq!(*selected, provider_index("openai"), "the row is kept");
            assert!(*force_key_entry, "the list step is unchanged");
        }
        other => panic!("c asked about a provider with nothing to clear: {other:?}"),
    }
}

#[tokio::test]
async fn a_delete_the_store_refuses_is_reported_as_an_error() {
    let mut app = support::make_app();
    app.storage
        .set_provider_auth("anthropic", "sk-ant-test")
        .expect("store anthropic key");
    app.provider_setup = Some(list_step("anthropic", false));
    app.ask_clear_provider_credential(provider_index("anthropic"));

    // Make every write (and read) of the credential store fail, as a broken
    // database would: a panic while holding the connection lock poisons it,
    // and `lock_conn!` turns that into an error. The panic is caught so the
    // test can observe what the dialog does with the failure.
    let storage = app.storage.clone();
    let guard = storage.conn_lock_for_test().expect("lock the connection");
    let poisoned = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _guard = guard;
        panic!("poison the credential store for the test");
    }));
    assert!(poisoned.is_err(), "the connection lock must be poisoned");

    assert!(handle_key(&mut app, key(KeyCode::Enter)).await.is_none());

    assert!(
        app.status.starts_with("[err]"),
        "a credential the store refused to delete must not be reported as cleared: {}",
        app.status
    );
    assert!(
        app.status.contains("Anthropic (Claude)"),
        "the error names the provider it could not clear: {}",
        app.status
    );
    assert!(
        matches!(
            app.provider_setup,
            Some(ProviderSetupStep::SelectProvider { .. })
        ),
        "the dialog returns to the provider list: {:?}",
        app.provider_setup
    );
}
