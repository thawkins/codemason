//! Integration tests for the shared Ollama context-window heuristic (T-307).
//!
//! The single implementation lives in `providers::ollama_shared` and is used by
//! both the local (`ollama`) and cloud (`ollama_cloud`) providers.

use codemason_llm::providers::ollama_shared::estimate_context_window;

#[test]
fn test_estimate_context_window_modern_models_get_128k() {
    // Any model with at least 1B parameters defaults to a 128k window.
    assert_eq!(estimate_context_window("70B"), 131_072);
    assert_eq!(estimate_context_window("8B"), 131_072);
    assert_eq!(estimate_context_window("3B"), 131_072);
    assert_eq!(estimate_context_window("1B"), 131_072);
    assert_eq!(estimate_context_window("1b"), 131_072);
}

#[test]
fn test_estimate_context_window_sub_billion_gets_32k() {
    assert_eq!(estimate_context_window("0.5B"), 32_768);
    assert_eq!(estimate_context_window("0.5b"), 32_768);
}

#[test]
fn test_estimate_context_window_unparsable_defaults_to_128k() {
    // A malformed size string warns and falls back to the 7.0 sentinel, which
    // is treated as a large model (128k).
    assert_eq!(estimate_context_window("unknown"), 131_072);
}

/// A local Ollama with the models `eyes` and `text`, which answers `/api/show`
/// if `shows`. Returns its address.
async fn ollama(shows: bool) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut request = Vec::new();
                let complete = |request: &[u8]| {
                    let text = String::from_utf8_lossy(request);
                    text.starts_with("GET") && text.contains("\r\n\r\n") || text.ends_with('}')
                };
                while !complete(&request) {
                    if socket.read_buf(&mut request).await.unwrap_or(0) == 0 {
                        return;
                    }
                }
                let request = String::from_utf8_lossy(&request).into_owned();
                let (status, body) = if request.starts_with("GET /api/tags") {
                    let details = r#"{"parameter_size":"7B"}"#;
                    let models = ["eyes", "text"]
                        .map(|name| format!(r#"{{"name":"{name}","details":{details}}}"#));
                    ("200 OK", format!(r#"{{"models":[{}]}}"#, models.join(",")))
                } else if shows && request.contains("eyes") {
                    let body = r#"{"capabilities":["completion","vision"]}"#;
                    ("200 OK", body.to_string())
                } else if shows {
                    ("200 OK", r#"{"capabilities":["completion"]}"#.to_string())
                } else {
                    ("404 Not Found", String::new())
                };
                let length = body.len();
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n\
                     Content-Length: {length}\r\nConnection: close\r\n\r\n{body}"
                );
                let _ = socket.write_all(answer.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    address
}

/// The models of that server, and whether each sees.
async fn seeing(shows: bool) -> Vec<(String, bool)> {
    let address = ollama(shows).await;
    let models = codemason_llm::providers::ollama::list_ollama_models(Some(&address)).await;
    let models = models.unwrap().into_iter();
    models.map(|it| (it.id, it.capabilities.vision)).collect()
}

#[tokio::test]
async fn a_local_model_says_whether_it_sees() {
    let expected = [("eyes".to_string(), true), ("text".to_string(), false)];
    assert_eq!(seeing(true).await, expected);
}

#[tokio::test]
async fn a_server_without_show_still_lists_its_models() {
    let expected = [("eyes".to_string(), false), ("text".to_string(), false)];
    assert_eq!(seeing(false).await, expected);
}

/// The check has two seconds: it must not ask for the details of each model.
#[tokio::test]
async fn the_health_check_does_not_wait_for_the_details() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut request = vec![0; 8192];
            let length = socket.read(&mut request).await.unwrap_or(0);
            if request[..length].starts_with(b"GET") {
                let body = r#"{"models":[{"name":"a","details":{"parameter_size":"7B"}}]}"#;
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}", body.len());
                let answer = format!("{head}\r\nConnection: close\r\n\r\n{body}");
                let _ = socket.write_all(answer.as_bytes()).await;
            }
            open.push(socket); // a request for details gets no answer
        }
    });
    let check = codemason_llm::providers::ollama::is_ollama_up(Some(&address));
    let up = tokio::time::timeout(std::time::Duration::from_secs(2), check).await;
    assert_eq!(up, Ok(true));
    server.abort();
    let gone = codemason_llm::providers::ollama::is_ollama_up(Some("http://127.0.0.1:1"));
    assert!(!gone.await);
}
