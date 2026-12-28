//! Which file of a release the updater takes, and what it reads from the
//! release metadata (`codemason_agent::updater`).

use codemason_agent::updater::{release_asset_name, release_from_json};
use serde_json::json;

const DIGEST: &str = "40ccbdc258f9484515cec1ffa577d02cc050f9056711585f977093b0f798d280";

/// The updater once looked for names that no release has, so the names it
/// builds are compared with the workflow that publishes the files.
#[test]
fn test_updater_asset_names_are_those_of_the_release_workflow() {
    let workflow = include_str!("../../../.github/workflows/release.yml");
    for (os, arch) in [
        ("linux", "x86_64"),
        ("macos", "aarch64"),
        ("windows", "x86_64"),
    ] {
        let name = release_asset_name("${{ github.ref_name }}", os, arch).expect("published");
        assert!(
            workflow.contains(&format!("ASSET_NAME={name}\"")),
            "{os}/{arch}: the workflow publishes no `{name}`"
        );
    }
}

#[test]
fn test_updater_has_no_asset_for_an_unpublished_platform() {
    assert_eq!(release_asset_name("v1.0.196", "linux", "aarch64"), None);
    assert_eq!(release_asset_name("v1.0.196", "macos", "x86_64"), None);
    assert_eq!(release_asset_name("v1.0.196", "freebsd", "x86_64"), None);
}

/// The packages contain the name of the binary, so only the exact name counts.
#[test]
fn test_updater_takes_the_binary_and_its_digest_not_a_package() {
    let asset = |name: &str| {
        json!({
            "name": name,
            "browser_download_url": format!("https://example.invalid/{name}"),
            "digest": format!("sha256:{}", DIGEST.to_uppercase()),
        })
    };
    let release = json!({
        "tag_name": "v1.0.196",
        "body": "notes",
        "assets": [
            asset("codemason-v1.0.196-linux-x86_64.deb"),
            asset("codemason-v1.0.196-linux-x86_64.rpm"),
            asset("codemason-v1.0.196-linux-x86_64"),
        ],
    });

    let info = release_from_json(&release, "linux", "x86_64").expect("a release");
    assert_eq!(info.version, "1.0.196");
    assert_eq!(
        info.download_url.as_deref(),
        Some("https://example.invalid/codemason-v1.0.196-linux-x86_64")
    );
    assert_eq!(info.sha256.as_deref(), Some(DIGEST));

    let other = release_from_json(&release, "linux", "aarch64").expect("a release");
    assert_eq!((other.download_url, other.sha256), (None, None));
}

#[test]
fn test_updater_refuses_an_answer_without_a_version() {
    let err = release_from_json(&json!({"message": "?"}), "linux", "x86_64").expect_err("no tag");
    assert!(err.to_string().contains("no version"), "{err}");
}
