//! Tests for parse.rs (M8/T8.4).
//! Compiled as a submodule via #[path], super::* resolves to the source module.

use super::*;

#[test]
fn test_parse_simple_file() {
    let refs = parse_refs("Look at @src/main.rs");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "src/main.rs");
    assert!(matches!(refs[0].kind, FileRef::File(_)));
    assert_eq!(refs[0].span, 8..20);
}

#[test]
fn test_parse_directory() {
    let refs = parse_refs("Check @src/");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "src/");
    assert!(matches!(refs[0].kind, FileRef::Directory(_)));
}

#[test]
fn test_parse_url() {
    let refs = parse_refs("See @https://example.com/docs");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "https://example.com/docs");
    assert!(matches!(refs[0].kind, FileRef::Url(_)));
}

#[test]
fn test_parse_fuzzy_name() {
    let refs = parse_refs("Fix @Cargo");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "Cargo");
    assert!(matches!(refs[0].kind, FileRef::Fuzzy(_)));
}

#[test]
fn test_parse_file_with_extension() {
    let refs = parse_refs("Edit @main.rs");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "main.rs");
    assert!(matches!(refs[0].kind, FileRef::File(_)));
}

#[test]
fn test_skip_email_addresses() {
    let refs = parse_refs("Contact user@example.com for help");
    assert!(
        refs.is_empty(),
        "email addresses should not be parsed as refs"
    );
}

#[test]
fn test_skip_email_with_dot_prefix() {
    let refs = parse_refs("Email dev.team@corp.com");
    assert!(refs.is_empty(), "refs should be empty");
}

#[test]
fn test_multiple_refs() {
    let refs = parse_refs("Compare @src/main.rs with @src/lib.rs");
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].raw, "src/main.rs");
    assert_eq!(refs[1].raw, "src/lib.rs");
}

#[test]
fn test_ref_at_start() {
    let refs = parse_refs("@README.md is important");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "README.md");
}

#[test]
fn test_ref_at_end() {
    let refs = parse_refs("Check @Cargo.toml");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "Cargo.toml");
}

#[test]
fn test_no_refs() {
    let refs = parse_refs("Just plain text");
    assert!(refs.is_empty(), "refs should be empty");
}

#[test]
fn test_bare_at_sign() {
    let refs = parse_refs("@ alone");
    assert!(refs.is_empty(), "bare @ with space should produce no ref");
}

#[test]
fn test_at_end_of_string() {
    let refs = parse_refs("trailing @");
    assert!(refs.is_empty(), "refs should be empty");
}

#[test]
fn test_adjacent_refs() {
    let refs = parse_refs("@src/a.rs @src/b.rs");
    assert_eq!(refs.len(), 2);
}

#[test]
fn test_relative_path() {
    let refs = parse_refs("Edit @./local/file.txt");
    assert_eq!(refs.len(), 1);
    assert!(matches!(refs[0].kind, FileRef::File(_)));
}

#[test]
fn test_span_correctness() {
    let input = "Read @file.txt now";
    let refs = parse_refs(input);
    assert_eq!(refs.len(), 1);
    assert_eq!(&input[refs[0].span.clone()], "@file.txt");
}

#[test]
fn test_url_http() {
    let refs = parse_refs("See @http://localhost:3000/api");
    assert_eq!(refs.len(), 1);
    assert!(matches!(refs[0].kind, FileRef::Url(_)));
}

#[test]
fn test_dotfile() {
    let refs = parse_refs("Check @.gitignore");
    assert_eq!(refs.len(), 1);
    assert!(matches!(refs[0].kind, FileRef::File(_)));
}

// ---------------------------------------------------------------------------
// Quoted references: a path that holds a space stays one token
// ---------------------------------------------------------------------------

#[test]
fn test_quoted_reference_keeps_its_space() {
    let refs = parse_refs(r#"Look at @"my notes/todo list.md" please"#);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "my notes/todo list.md");
    assert!(
        matches!(&refs[0].kind, FileRef::File(p) if p == &PathBuf::from("my notes/todo list.md")),
        "the quoted path is one file reference: {:?}",
        refs[0].kind
    );
}

#[test]
fn test_quoted_directory_keeps_its_trailing_separator() {
    // The trailing separator is what makes a reference a folder.
    let refs = parse_refs(r#"Add @"src tree/""#);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "src tree/");
    assert!(
        matches!(&refs[0].kind, FileRef::Directory(p) if p == &PathBuf::from("src tree")),
        "a quoted folder is a directory reference: {:?}",
        refs[0].kind
    );
}

#[test]
fn test_quoted_reference_span_covers_the_quotes() {
    // Replacing the span must remove the whole quoted token, quotes included.
    let input = r#"Look at @"my file.md" now"#;
    let refs = parse_refs(input);
    assert_eq!(refs.len(), 1);
    assert_eq!(&input[refs[0].span.clone()], r#"@"my file.md""#);
}

#[test]
fn test_quoted_reference_unescapes_the_quote_and_backslash() {
    // A path that itself holds a quote is escaped inside the quoted token.
    let refs = parse_refs(r#"@"a\"b.md""#);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, r#"a"b.md"#);

    let refs = parse_refs(r#"@"a\\b.md""#);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, r"a\b.md");
}

#[test]
fn test_unclosed_quote_is_an_ordinary_token() {
    // The user is still typing: read it as a plain token, not a quoted one
    // that silently swallowed the rest of the line.
    let refs = parse_refs(r"@src/main.rs and more");
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "src/main.rs");
}

#[test]
fn test_quoted_reference_still_takes_a_line_range() {
    let refs = parse_refs(r#"@"src/a b.rs#20-45""#);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, "src/a b.rs#20-45");
    assert_eq!(refs[0].range, Some((20, 45)));
    assert!(
        matches!(&refs[0].kind, FileRef::File(p) if p == &PathBuf::from("src/a b.rs")),
        "the range is not part of the path: {:?}",
        refs[0].kind
    );
}

#[test]
fn test_empty_quoted_reference_is_ignored() {
    assert_eq!(parse_refs(r#"@"" "#), [] as [ParsedRef; 0]);
}

#[test]
fn test_an_unquoted_reference_is_unchanged_by_the_quoted_rule() {
    // The ordinary form must behave exactly as before.
    let refs = parse_refs("Look at @src/main.rs and @lib/ now");
    assert_eq!(refs.len(), 2);
    assert_eq!(refs[0].raw, "src/main.rs");
    assert_eq!(refs[1].raw, "lib/");
}

#[test]
fn test_quoted_reference_keeps_a_backslash_that_is_not_an_escape() {
    // Only `\"` and `\\` are escapes. A typed Windows path must keep its
    // separators instead of collapsing `\m` and `\f` into the letters after
    // them, which produced a path nothing could resolve.
    let refs = parse_refs(r#"Look at @"C:\my notes\file.txt" please"#);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, r"C:\my notes\file.txt");
    assert!(
        matches!(&refs[0].kind, FileRef::File(p) if p == &PathBuf::from(r"C:\my notes\file.txt")),
        "the separators survive: {:?}",
        refs[0].kind
    );
}

#[test]
fn test_quoted_reference_backslash_escapes_still_work() {
    // The two documented escapes are unchanged.
    let refs = parse_refs(r#"@"a\"b\\c.md""#);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs[0].raw, r#"a"b\c.md"#);
}
