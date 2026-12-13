//! Inline tests for `archive.rs` - compiled inside the module tree
//! via the `#[path]` delegation left in the source file
//! (ANTIPAT M2 inline-test migration; no behaviour change).

// Scratch directories under target/temp/ (see target_temp.rs).
#[allow(clippy::duplicate_mod)] // each src-included test file loads the helper
#[path = "../target_temp.rs"]
mod target_temp;

use super::*;

#[test]
fn test_archive_manifest_serialization() {
    let mut files = HashMap::new();
    files.insert("transcript.json".to_string(), "abc123".to_string());

    let manifest = ArchiveManifest {
        manifest_version: MANIFEST_VERSION,
        session_id: "test-session".to_string(),
        session_title: "Test Session".to_string(),
        session_directory: "/tmp/test".to_string(),
        project: None,
        created_at: Utc::now().to_rfc3339(),
        message_count: 10,
        trigger_count: 2,
        cron_job_count: 1,
        loop_state_count: 0,
        files,
        sensitivity_warning: "Warning".to_string(),
    };

    let json = serde_json::to_string(&manifest).unwrap();
    let _back: ArchiveManifest = serde_json::from_str(&json).unwrap();
}

#[test]
fn test_sha256_file_empty() {
    let temp_dir = target_temp::test_temp_dir().unwrap();
    let file_path = temp_dir.path().join("empty.txt");
    fs::write(&file_path, b"").unwrap();

    let hash = sha256_file(&file_path).unwrap();
    // SHA-256 of empty string
    assert_eq!(
        hash,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

#[test]
fn test_sha256_file_content() {
    let temp_dir = target_temp::test_temp_dir().unwrap();
    let file_path = temp_dir.path().join("test.txt");
    fs::write(&file_path, b"hello world").unwrap();

    let hash = sha256_file(&file_path).unwrap();
    // SHA-256 of "hello world"
    assert_eq!(
        hash,
        "b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"
    );
}

#[test]
fn test_archive_config_defaults() {
    let config = ArchiveConfig::default();
    assert!(config.include_triggers);
    assert!(config.include_cron);
    assert!(config.include_loop_state);
    assert!(!config.include_cost);
}

#[test]
fn test_import_config_defaults() {
    let config = ImportConfig::default();
    assert!(!config.activate_triggers);
    assert!(!config.activate_cron);
    assert!(config.restore_loop_state);
    assert!(config.verify_checksums);
    assert!(!config.import_triggers);
}

/// Accepts the 10-byte gzip header, then fails every write with ENOSPC, so
/// only the final flush (buffered deflate data + CRC trailer) can fail.
struct FailAfterHeader {
    written: usize,
}

impl std::io::Write for FailAfterHeader {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        const GZIP_HEADER_LEN: usize = 10;
        if self.written >= GZIP_HEADER_LEN {
            return Err(std::io::Error::from(std::io::ErrorKind::StorageFull));
        }
        let n = buf.len().min(GZIP_HEADER_LEN - self.written);
        self.written += n;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The export must report a failed gzip trailer write rather than return a
/// truncated archive as success.
#[test]
fn test_write_tarball_reports_gzip_finish_write_error() {
    let dir = target_temp::test_temp_dir().expect("tempdir");
    std::fs::write(dir.path().join("session.json"), "{}").expect("source file");

    let result = write_tarball(dir.path(), FailAfterHeader { written: 0 });
    assert!(
        result.is_err(),
        "a failed gzip trailer write must surface as an error"
    );
}
