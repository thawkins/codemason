//! Pictures of the notice that a job waits for an approval, and of its run
//! in the Workflow tab, for a person to review. See
//! `screenshots.rs` for how they are made and where they go. The job and its folder are
//! made up.

#[path = "support/mod.rs"]
mod support;

use std::path::Path;
use std::time::{Duration, Instant};

use codemason_app_core::log_channel::tui_log_channel;
use codemason_app_core::theme_tokens::ThemeSelection;
use codemason_gui::dialogs::job_notice::{NOTICE_LABEL, SHOW_RUN};
use codemason_gui::{SharedShell, Shell};
use egui::accesskit::Role;
use egui_kittest::kittest::Queryable;

use crate::screenshots::{NORMAL, SMALLEST, Theme, picture};
use crate::test_job_notice_gui::store_waiting;

const SHORT: &str = "/home/ada/parcels";
const LONG: &str = "/home/ada/customers/northern-harbour/deliveries/2026/warehouse-planning/\
                    services/label-printer-of-the-second-hall";

#[test]
fn test_picture_job_notice() {
    let _config = support::scratch_global_config("{}");
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");
    let _enter = runtime.enter();
    for theme in Theme::ALL {
        for (name, size, folder, is_opened) in [
            ("job-notice", NORMAL, SHORT, false),
            ("job-notice-smallest", SMALLEST, LONG, false),
            ("job-run-in-tab", NORMAL, SHORT, true),
        ] {
            let scratch = support::Scratch::new();
            let mut app = support::make_app();
            app.cwd_path = scratch.dir().to_path_buf();
            app.cwd = "~/depot".to_string();
            let style = match theme {
                Theme::Light => "document-light",
                Theme::Dark => "document-dark",
            };
            app.theme = ThemeSelection::Named(style.to_string());
            store_waiting(&app, "nightly", "run", Path::new(folder), 1);
            app.read_session_map(Instant::now());
            let (_agent, events) = tokio::sync::mpsc::unbounded_channel();
            let (_logs_tx, logs) = tui_log_channel(64);
            let shell = Shell::new(app)
                .with_layout_file(scratch.dir().join("gui-layout.json"))
                .with_sources(events, logs, runtime.handle().clone());
            let shell = SharedShell::new(shell);
            let draw = move |ui: &mut egui::Ui, _: &_| shell.update(ui);
            picture(7, name, size, theme, draw, |window| {
                let deadline = Instant::now() + Duration::from_secs(30);
                let is_shown = |window: &egui_kittest::Harness<'_>| {
                    let notice = window.query_by_role_and_label(Role::Status, NOTICE_LABEL);
                    notice.is_some()
                };
                while !is_shown(window) {
                    assert!(Instant::now() < deadline, "never shown");
                    std::thread::sleep(Duration::from_millis(5));
                    window.step();
                }
                if is_opened {
                    window.run_steps(4);
                    let button = window.get_by_role_and_label(Role::Button, SHOW_RUN);
                    button.click();
                    while window.query_by_label_contains("A job started").is_none() {
                        assert!(Instant::now() < deadline, "never read");
                        std::thread::sleep(Duration::from_millis(5));
                        window.step();
                    }
                }
            });
        }
    }
}
