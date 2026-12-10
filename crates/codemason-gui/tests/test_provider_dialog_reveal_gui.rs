//! The Provider Setup dialog's API key fields carry an eye that opens the key
//! being entered, and masks it again on the next press.
//!
//! The field is a value the App owns and the key router edits, so the mask is
//! the dialog's own: these tests draw the real dialog
//! (`codemason_gui::dialogs::provider::show`) and read the accessibility tree to
//! see what the field reports before and after the press. The masked state must
//! still never carry the secret, which
//! `test_provider_dialog_masking_gui` pins for the same dialog.

#[path = "support/mod.rs"]
mod support;

use codemason_app_core::app::{App, ProviderSetupStep};
use codemason_app_core::input_field::InputField;
use codemason_app_core::text_utils::mask_secret;
use codemason_gui::dialogs::provider;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// An API key whose middle must never be drawn while the field is masked.
const API_KEY: &str = "sk-SECRETMIDDLE-0123456789";

/// A GitLab PAT whose body must never be drawn while the field is masked.
const GITLAB_PAT: &str = "glpat-SECRETBODY-abcdefgh";

/// Draw the provider dialog for `step` and run the harness to a still frame.
fn harness_for(step: ProviderSetupStep) -> Harness<'static, App> {
    let mut app = support::make_app();
    app.provider_setup = Some(step);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .build_ui_state(
            |ui, app: &mut App| {
                provider::show(ui.ctx(), app);
            },
            app,
        );
    harness.run();
    harness
}

/// The key step of `provider_id`, holding `key`.
fn key_step(provider_id: &str, provider_name: &str, key: &str) -> ProviderSetupStep {
    ProviderSetupStep::EnterKey {
        provider_id: provider_id.to_string(),
        provider_name: provider_name.to_string(),
        key_field: InputField::with_text(key),
        endpoint_field: InputField::new(),
        active_field: 0,
        error: None,
    }
}

/// The value the field labelled `label` reports, if it reports one.
fn value_of(harness: &Harness<'static, App>, label: &str) -> String {
    harness
        .get_by_role_and_label(Role::TextInput, label)
        .accesskit_node()
        .value()
        .unwrap_or_default()
}

#[test]
fn test_the_eye_opens_the_api_key_and_masks_it_again() {
    let mut harness = harness_for(key_step("openai", "OpenAI (GPT)", API_KEY));

    // Closed: the field shows the mask, and never the key.
    let masked = value_of(&harness, "API key");
    assert_eq!(
        masked,
        mask_secret(API_KEY),
        "the field opens masked, as the TUI draws it"
    );
    assert!(
        !masked.contains("SECRETMIDDLE"),
        "the masked field must not carry the key: {masked}"
    );

    harness.get_by_label("Show API key").click();
    harness.run();
    assert_eq!(
        value_of(&harness, "API key"),
        API_KEY,
        "the eye shows the key the field holds, so a pasted one can be checked"
    );

    harness.get_by_label("Hide API key").click();
    harness.run();
    assert_eq!(
        value_of(&harness, "API key"),
        mask_secret(API_KEY),
        "the eye masks the key again, so a look is not a decision to leave it shown"
    );
}

#[test]
fn test_the_eye_is_named_for_the_field_it_belongs_to() {
    // Two masked fields on one surface: the token's eye is not the key's.
    let harness = harness_for(ProviderSetupStep::GitLabSetup {
        url: {
            let mut url = InputField::new();
            url.set_text("https://gitlab.example.com", 0);
            url
        },
        token: InputField::with_text(GITLAB_PAT),
        active_field: 1,
        error: None,
    });
    assert!(
        harness
            .query_by_label("Show Personal access token")
            .is_some(),
        "the token's eye is named after the token field"
    );
    assert!(
        harness.query_by_label("Show API key").is_none(),
        "the key's eye is not drawn on the GitLab step"
    );
}

/// Push a Ctrl+R press into the harness's input and let the frame settle.
///
/// This is the chord the window's key router leaves in egui's input for this
/// dialog (`keys::is_modal_reveal_chord`, pinned in `test_keys`).
fn press_reveal_chord(harness: &mut Harness<'static, App>) {
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::R,
        physical_key: Some(egui::Key::R),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    });
    harness.run();
}

/// The GitLab step, with its token field active.
fn gitlab_step() -> ProviderSetupStep {
    let mut url = InputField::new();
    url.set_text("https://gitlab.example.com", 0);
    ProviderSetupStep::GitLabSetup {
        url,
        token: InputField::with_text(GITLAB_PAT),
        active_field: 1,
        error: None,
    }
}

#[test]
fn test_the_reveal_chord_opens_the_active_secret_and_masks_it_again() {
    // Tab, Enter and Space are the form's own keys, so the eye cannot be reached
    // from the keyboard; Ctrl+R is the keyboard path to the same choice.
    let mut harness = harness_for(key_step("openai", "OpenAI (GPT)", API_KEY));
    assert_eq!(
        value_of(&harness, "API key"),
        mask_secret(API_KEY),
        "the field starts masked"
    );

    press_reveal_chord(&mut harness);
    assert_eq!(
        value_of(&harness, "API key"),
        API_KEY,
        "Ctrl+R opens the key for a reader who never touches the pointer"
    );

    press_reveal_chord(&mut harness);
    assert_eq!(
        value_of(&harness, "API key"),
        mask_secret(API_KEY),
        "and masks it again, so a look is still not a decision to leave it shown"
    );
}

#[test]
fn test_the_reveal_chord_acting_on_an_inactive_field_leaves_it_masked() {
    // The GitLab step holds a URL and a token. With the URL active, the chord
    // must not open the token the reader is not editing.
    let mut harness = harness_for(ProviderSetupStep::GitLabSetup {
        url: {
            let mut url = InputField::new();
            url.set_text("https://gitlab.example.com", 0);
            url
        },
        token: InputField::with_text(GITLAB_PAT),
        active_field: 0,
        error: None,
    });
    press_reveal_chord(&mut harness);
    assert_eq!(
        value_of(&harness, "Personal access token"),
        mask_secret(GITLAB_PAT),
        "the chord acts on the step's active field, not on every secret it draws"
    );
}

#[test]
fn test_a_reopened_flow_starts_masked() {
    // The reveal is a per-invocation reading choice. `provider::show` is not
    // called while the flow is closed, so without the reset `dialogs::show` makes
    // when the dialog stops being the active one, a token typed into a second
    // `/gitlab setup` would be drawn in clear text from the first one's flag.
    let mut app = support::make_app();
    app.provider_setup = Some(gitlab_step());
    let mut harness = Harness::builder()
        .with_size(egui::vec2(900.0, 600.0))
        .build_ui_state(
            |ui, app: &mut App| {
                codemason_gui::dialogs::show(ui.ctx(), app);
            },
            app,
        );
    harness.run();
    harness.get_by_label("Show Personal access token").click();
    harness.run();
    assert_eq!(
        value_of(&harness, "Personal access token"),
        GITLAB_PAT,
        "the eye opened the token"
    );

    // Cancel, then open the same flow again.
    harness.state_mut().provider_setup = None;
    harness.run();
    harness.state_mut().provider_setup = Some(gitlab_step());
    harness.run();
    assert_eq!(
        value_of(&harness, "Personal access token"),
        mask_secret(GITLAB_PAT),
        "a token entered after reopening the flow starts masked"
    );
}

#[test]
fn test_opening_one_providers_key_does_not_open_the_next() {
    let mut harness = harness_for(key_step("openai", "OpenAI (GPT)", API_KEY));
    harness.get_by_label("Show API key").click();
    harness.run();
    assert_eq!(value_of(&harness, "API key"), API_KEY, "the key is open");

    // Stepping to another provider's key starts masked: the choice belonged to
    // the step that showed that key, not to every key.
    harness.state_mut().provider_setup = Some(key_step(
        "anthropic",
        "Anthropic (Claude)",
        "sk-ant-OTHERKEY-9876",
    ));
    harness.run();
    assert_eq!(
        value_of(&harness, "API key"),
        mask_secret("sk-ant-OTHERKEY-9876"),
        "another provider's key starts masked"
    );
}
