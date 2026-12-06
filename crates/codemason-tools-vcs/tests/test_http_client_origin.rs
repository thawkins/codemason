//! The one origin rule: the comparison that decides whether a forge token may
//! be attached to a URL, and that the shared HTTP client's redirect policy
//! applies so a redirect cannot carry the token to another host.

use codemason_tools_vcs::http_client::same_origin;

#[test]
fn test_http_client_same_origin_matches_scheme_host_and_port() {
    assert!(same_origin(
        "https://api.github.com/repos/a/b",
        "https://api.github.com"
    ));
    assert!(
        same_origin("https://API.GITHUB.COM/x", "https://api.github.com"),
        "host comparison is case-insensitive because DNS hostnames are"
    );
    assert!(
        same_origin("https://host:443/x", "https://host/y"),
        "an explicit default port is the same origin as an implicit one"
    );
    assert!(
        !same_origin("http://api.github.com/x", "https://api.github.com"),
        "a downgrade to http is another origin"
    );
    assert!(!same_origin(
        "https://evil.example/x",
        "https://api.github.com"
    ));
    assert!(!same_origin(
        "https://api.github.com:8443/x",
        "https://api.github.com"
    ));
}

#[test]
fn test_http_client_same_origin_refuses_unparseable_input() {
    assert!(
        !same_origin("not a url", "https://api.github.com"),
        "an unparseable URL withholds the token rather than guessing"
    );
    assert!(!same_origin("https://api.github.com/x", "not a url"));
}

#[test]
fn test_http_client_same_origin_refuses_a_lookalike_host() {
    assert!(
        !same_origin(
            "https://api.github.com.evil.example/x",
            "https://api.github.com"
        ),
        "a host that merely starts with the configured one is a different origin"
    );
}
