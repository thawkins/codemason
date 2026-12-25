//! What `cdmn research update` prints while it runs.
//!
//! Each test spawns the built binary in a temp folder with its own config and
//! home. The item's files end the run before it asks a model or the web.

use std::path::Path;
use std::process::Command;

/// Write the item `models`, of the type that `kind` names, and its `SNAPSHOT`
/// when one is given.
fn write_item(root: &Path, kind: &str, options: &str, snapshot: Option<&str>) {
    let dir = root.join("research/models");
    std::fs::create_dir_all(&dir).expect("item dir");
    let report = format!(
        "---\nname: models\ntitle: \"AI models\"\ntopic: \"AI models\"\n{kind}status: complete\n\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n\
         invocation: \"/research create models models{options}\"\n---\n\n# AI models\n"
    );
    std::fs::write(dir.join("RESEARCH-2026-12-01.md"), report).expect("report");
    if let Some(snapshot) = snapshot {
        std::fs::write(dir.join("SNAPSHOT-2026-12-01.json"), snapshot).expect("snapshot");
    }
}

/// The stdout and the stderr of `cdmn research update models <args>` in `root`.
fn update(root: &Path, args: &[&str]) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cdmn"))
        .args(["research", "update", "models"])
        .args(args)
        .current_dir(root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("HOME", root.join("home"))
        .output()
        .expect("spawn cdmn");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    (text(&out.stdout), text(&out.stderr))
}

/// The lines of `text` that contain `part`.
fn lines_with<'a>(text: &'a str, part: &str) -> Vec<&'a str> {
    text.lines().filter(|line| line.contains(part)).collect()
}

#[test]
fn test_an_unused_property_is_printed_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    // A snapshot that cannot be read ends the run.
    write_item(dir.path(), "type: track\n", " --type track", Some("{"));
    let args = ["--type", "track", "--property", "context size"];
    let (stdout, stderr) = update(dir.path(), &args);
    assert_eq!(
        lines_with(&stderr, "--property is not used"),
        ["research: --property is not used: the tracker keeps the list it has"],
        "{stderr}"
    );
    assert!(!stdout.contains("--property"), "{stdout}");

    let (_, stderr) = update(dir.path(), &["--type", "track"]);
    assert!(!stderr.contains("--property"), "{stderr}");
}

#[test]
fn test_the_dropped_options_of_a_report_are_printed_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    // A report without saved pages ends the run.
    let options = " --tier full --max-findings 3";
    write_item(dir.path(), "", options, None);
    let (_, stderr) = update(dir.path(), &["--type", "track"]);
    let told = lines_with(&stderr, "options only a report takes");
    assert_eq!(
        told,
        ["research: not used: options only a report takes: --tier, --max-findings"],
        "{stderr}"
    );
}

#[test]
fn test_json_events_go_to_stdout_only() {
    let dir = tempfile::tempdir().expect("temp dir");
    write_item(dir.path(), "", " --tier full", None);
    let (stdout, stderr) = update(dir.path(), &["--type", "track", "--json"]);
    let told = lines_with(&stdout, "options only a report takes: --tier");
    assert_eq!(told.len(), 1, "{stdout}");
    assert!(
        told[0].starts_with("codemason-research: {\"kind\":\"run_step\""),
        "{told:?}"
    );
    assert!(!stderr.contains("options only a report takes"), "{stderr}");
}
