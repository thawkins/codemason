//! The research commands in the documents parse: a reader who copies one gets the
//! run it describes, not a refusal.

use codemason_research::cli::ResearchCliCommand;

/// The documents, by the name a failure shows.
const DOCUMENTS: &[(&str, &str)] = &[
    ("QUICKSTART.md", include_str!("../../../QUICKSTART.md")),
    (
        "GUI-QUICKSTART.md",
        include_str!("../../../GUI-QUICKSTART.md"),
    ),
    (
        "docs/howtos/research.md",
        include_str!("../../../docs/howtos/research.md"),
    ),
];

/// The `/research` lines of the code blocks of `text`, without comments. Lines
/// that show a form (`<name>`, `[--all]`, `a|b`) are not commands.
fn commands(text: &str) -> Vec<&str> {
    let mut in_block = false;
    let mut found = Vec::new();
    for line in text.lines().map(str::trim) {
        if line.starts_with("```") {
            in_block = !in_block;
        } else if in_block && let Some(command) = line.strip_prefix("/research ") {
            let command = command.split("  #").next().unwrap_or(command).trim();
            if !command.contains(['<', '[', '|']) {
                found.push(command);
            }
        }
    }
    found
}

#[test]
fn test_documented_commands_parse() {
    let mut refused = Vec::new();
    let mut parsed = 0;
    for (name, text) in DOCUMENTS {
        for command in commands(text) {
            match ResearchCliCommand::parse(command) {
                ResearchCliCommand::Invalid(why) => {
                    refused.push(format!("{name}: /research {command}: {why}"));
                }
                ResearchCliCommand::Unknown(_) => {
                    refused.push(format!("{name}: /research {command}: no such command"));
                }
                _ => parsed += 1,
            }
        }
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
    assert!(parsed > 40, "only {parsed} commands were found");
}
