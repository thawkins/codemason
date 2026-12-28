//! `cdmn run` prints the text of a reply that was cut off, but does not end
//! with success: a script would take the text for the whole answer. The
//! commands that make a file from a reply do not make it from a part.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Stdio;

/// Starts a server whose model ends each reply with `finish_reason`.
fn spawn_model(finish_reason: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("address");
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || answer(stream, finish_reason));
        }
    });
    format!("http://{address}")
}

/// Answers the one request of a connection. A broken connection is ignored.
fn answer(mut stream: TcpStream, finish_reason: &str) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let asks_model = line.contains("/v1/chat/completions");
    let mut length = 0;
    loop {
        line.clear();
        reader.read_line(&mut line).ok()?;
        let header = line.trim().to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.strip_prefix("content-length:") {
            length = value.trim().parse().ok()?;
        }
    }
    reader.read_exact(&mut vec![0; length]).ok()?;
    let (kind, reply) = if asks_model {
        let chunk = serde_json::json!({ "choices": [{ "index": 0,
            "finish_reason": finish_reason,
            "delta": { "role": "assistant", "content": "partial text" } }] });
        (
            "text/event-stream",
            format!("data: {chunk}\n\ndata: [DONE]\n\n"),
        )
    } else {
        ("application/json", r#"{"models":[]}"#.to_string())
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n",
        reply.len()
    );
    stream.write_all(head.as_bytes()).ok()?;
    stream.write_all(reply.as_bytes()).ok()
}

/// Runs `cdmn` in `root` with the model at `address`. Returns its exit code and
/// what it printed.
fn cdmn(root: &Path, address: &str, args: &[&str]) -> (Option<i32>, String) {
    for dir in ["home", "config/codemason", "data"] {
        std::fs::create_dir_all(root.join(dir)).expect("fixture folder");
    }
    let config = r#"{ "agent": { "general": { "model": "ollama/test-model" } } }"#;
    std::fs::write(root.join("config/codemason/codemason.json"), config).expect("config");
    let output = crate::bare_cdmn::bare_cdmn(root)
        .env("OLLAMA_HOST", address)
        .args(["--model", "ollama/test-model"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run cdmn");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    (output.status.code(), format!("{stdout}\n{stderr}"))
}

fn scratch() -> tempfile::TempDir {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/run-cut-off");
    std::fs::create_dir_all(&parent).expect("scratch folder");
    tempfile::tempdir_in(&parent).expect("fixture folder")
}

#[test]
fn test_research_cluster_keeps_the_concepts_when_the_reply_is_cut_off() {
    for (finish_reason, cut) in [("length", true), ("stop", false)] {
        let root = scratch();
        let item = root.path().join("research/demo");
        std::fs::create_dir_all(item.join("sources")).expect("item");
        std::fs::write(item.join("sources/web-01.md"), "body").expect("source");
        std::fs::write(item.join("CONCEPTS.md"), "the old concepts").expect("concepts");
        let model = spawn_model(finish_reason);
        let args = ["research", "cluster", "demo", "--force"];
        let (code, said) = cdmn(root.path(), &model, &args);
        assert_eq!(code, Some(i32::from(cut)), "{said}");
        assert_eq!(said.contains("cut off"), cut, "{said}");
        assert_eq!(said.contains("extraction completed"), !cut, "{said}");
        let concepts = std::fs::read_to_string(item.join("CONCEPTS.md")).expect("concepts");
        assert_eq!(concepts == "the old concepts", cut, "{concepts}");
        let partial = std::fs::read_to_string(item.join("CONCEPTS.partial.md"));
        assert_eq!(partial.is_ok(), cut);
        if let Ok(partial) = partial {
            assert!(partial.contains("partial text"), "{partial}");
            assert!(partial.contains("incomplete"), "{partial}");
        }
    }
}

#[test]
fn test_spec_govcreate_writes_no_spec_when_the_reply_is_cut_off() {
    for (finish_reason, cut) in [("length", true), ("stop", false)] {
        let root = scratch();
        std::fs::write(root.path().join("arch.md"), "# Gateway\n\nRoutes.").expect("document");
        let model = spawn_model(finish_reason);
        let args = "spec govcreate demo-arch ./arch.md ./out --language rust --type cmdline";
        let args: Vec<&str> = args.split(' ').collect();
        let (code, said) = cdmn(root.path(), &model, &args);
        assert_eq!(code, Some(i32::from(cut)), "{said}");
        assert_eq!(said.contains("cut off"), cut, "{said}");
        let spec = root.path().join("out/specs/demo-arch/SPEC.md");
        assert_eq!(spec.exists(), !cut, "{said}");
    }
}

#[test]
fn test_run_of_a_cut_off_reply_prints_it_and_fails() {
    let parent = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/temp/run-cut-off");
    std::fs::create_dir_all(&parent).expect("scratch folder");
    for (finish_reason, code) in [("length", 1), ("stop", 0)] {
        let model = spawn_model(finish_reason);
        let root = tempfile::tempdir_in(&parent).expect("fixture folder");
        let root = root.path();
        for dir in ["home", "config/codemason", "data"] {
            std::fs::create_dir_all(root.join(dir)).expect("fixture folder");
        }
        let config = r#"{ "agent": { "general": { "model": "ollama/test-model" } } }"#;
        std::fs::write(root.join("config/codemason/codemason.json"), config).expect("config");
        let output = crate::bare_cdmn::bare_cdmn(root)
            .env("OLLAMA_HOST", &model)
            .args(["--agent", "general", "run", "hello", "--no-tui"])
            .stdin(Stdio::null())
            .output()
            .expect("run cdmn");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stdout.contains("partial text"), "{stdout}\n{stderr}");
        assert_eq!(output.status.code(), Some(code), "{stderr}");
        let told = stderr.contains("the reply was cut off");
        assert_eq!(told, code == 1, "{finish_reason}: {stderr}");
    }
}
