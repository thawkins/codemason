//! Filling in the form of a workflow step in the terminal, for
//! `cdmn workflow answer`.
//!
//! It only asks and shows: [`codemason_agent::workflow::WorkflowService`] checks the
//! answers again and stores them. The words of a form come from a workflow file, so
//! `render` makes them safe to print.
//!
//! Dependencies: [`codemason_workflow`] for the fields, and `render` of
//! [`codemason_agent::workflow`].

use std::collections::BTreeMap;
use std::io::{BufRead, Result, Write};

use codemason_agent::workflow::render::{code, visible_line};
use codemason_workflow::{Field, FieldType};

/// Said before the person agrees to send.
pub const STORED_NOTE: &str = "Your answers are stored with the run and can go to your model.";

/// Splits the words after the run: the first is the step when it has no `=`.
///
/// # Arguments
///
/// * `words` - the arguments as the shell gave them, so a value keeps its spaces and
///   every `=` after the first.
///
/// # Returns
///
/// The step, if one is named, and the answers by the names of their fields.
///
/// # Errors
///
/// What is wrong, for the person: a word without `=` after the step, or a name that is
/// given twice.
pub fn split_answers(
    words: &[String],
) -> std::result::Result<(Option<&str>, BTreeMap<String, String>), String> {
    let (step, rest) = match words.split_first() {
        Some((first, rest)) if !first.contains('=') => (Some(first.as_str()), rest),
        _ => (None, words),
    };
    let mut given = BTreeMap::new();
    for word in rest {
        let Some((name, value)) = word.split_once('=') else {
            return Err(format!(
                "{} is not an answer: write `name=value`",
                code(word)
            ));
        };
        if given.insert(name.to_string(), value.to_string()).is_some() {
            return Err(format!("{} is given twice", code(name)));
        }
    }
    Ok((step, given))
}

/// Checks that the form has a field for every answer in `given`.
///
/// # Errors
///
/// The names that it does not have, and those that it has.
pub fn check_names(
    fields: &[Field],
    given: &BTreeMap<String, String>,
) -> std::result::Result<(), String> {
    let list = |names: Vec<&str>| -> String {
        let names: Vec<String> = names.into_iter().map(code).collect();
        names.join(", ")
    };
    let unknown = given.keys().map(String::as_str);
    let unknown: Vec<&str> = unknown
        .filter(|name| fields.iter().all(|field| field.name != *name))
        .collect();
    if unknown.is_empty() {
        return Ok(());
    }
    let known = fields.iter().map(|field| field.name.as_str()).collect();
    Err(format!(
        "the form has no field {}. Its fields are {}",
        list(unknown),
        list(known)
    ))
}

/// Asks for every field that `given` lacks, then shows all and asks for a yes.
///
/// An empty line takes what the field holds at first. An answer that the field does not
/// accept is asked for again, one in `given` as well.
///
/// # Arguments
///
/// * `fields` - the form.
/// * `given` - answers that the person gave already, by the names of their fields.
/// * `input`, `output` - the terminal.
///
/// # Returns
///
/// What was typed for every field; `None` when the person did not say yes, or the input
/// ended before that.
///
/// # Errors
///
/// When the terminal cannot be read or written.
pub fn ask(
    fields: &[Field],
    mut given: BTreeMap<String, String>,
    input: &mut impl BufRead,
    output: &mut impl Write,
) -> Result<Option<BTreeMap<String, String>>> {
    let mut answers = BTreeMap::new();
    for field in fields {
        let label = code(field.shown_label());
        if let Some(typed) = given.remove(&field.name) {
            match field.check(&typed) {
                Ok(_) => {
                    answers.insert(field.name.clone(), typed);
                    continue;
                }
                Err(why) => writeln!(output, "{label} {why}.")?,
            }
        }
        introduce(field, output)?;
        loop {
            write!(output, "{}", prompt(field))?;
            let Some(line) = read_line(input, output)? else {
                return Ok(None);
            };
            let typed = meant(field, &line);
            match field.check(&typed) {
                Ok(_) => {
                    answers.insert(field.name.clone(), typed);
                    break;
                }
                Err(why) => writeln!(output, "{label} {why}.")?,
            }
        }
    }
    writeln!(output, "\nYour answers:\n")?;
    for field in fields {
        let typed = answers.get(&field.name).map_or("", |typed| typed.trim());
        let shown = if typed.is_empty() {
            "(empty)".to_string()
        } else {
            visible_line(typed)
        };
        writeln!(output, "  {}: {shown}", code(field.shown_label()))?;
    }
    write!(output, "\n{STORED_NOTE}\nSend them? [y/N] ")?;
    let agreed = read_line(input, output)?
        .is_some_and(|line| matches!(line.trim().to_lowercase().as_str(), "y" | "yes"));
    Ok(agreed.then_some(answers))
}

/// The help of `field` and what it offers, above its prompt.
fn introduce(field: &Field, output: &mut impl Write) -> Result<()> {
    writeln!(output)?;
    if let Some(help) = field.help.as_deref().filter(|help| !help.trim().is_empty()) {
        writeln!(output, "{}", visible_line(help))?;
    }
    for (at, option) in field.options.iter().enumerate() {
        writeln!(output, "  {}. {}", at + 1, visible_line(option))?;
    }
    Ok(())
}

/// The line on which `field` is typed, with what an empty line stands for.
fn prompt(field: &Field) -> String {
    let label = code(field.shown_label());
    let needed = if field.required { " (required)" } else { "" };
    let kind = match field.kind {
        FieldType::YesNo => " (yes or no)",
        FieldType::Choice => " (number or text)",
        FieldType::Number => " (a number)",
        FieldType::Text => "",
    };
    let start = field.starting_text();
    let start = if start.is_empty() {
        String::new()
    } else {
        format!(" [{}]", visible_line(&start))
    };
    format!("{label}{kind}{needed}{start}: ")
}

/// The next line without its end; `None` at the end of the input.
fn read_line(input: &mut impl BufRead, output: &mut impl Write) -> Result<Option<String>> {
    output.flush()?;
    let mut line = String::new();
    if input.read_line(&mut line)? == 0 {
        writeln!(output)?;
        return Ok(None);
    }
    let line = line.strip_suffix('\n').unwrap_or(&line);
    Ok(Some(line.strip_suffix('\r').unwrap_or(line).to_string()))
}

/// What the typed `line` means for `field`, as the form stores it.
fn meant(field: &Field, line: &str) -> String {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return field.starting_text();
    }
    match field.kind {
        FieldType::Text | FieldType::Number => line.to_string(),
        FieldType::YesNo => match trimmed.to_lowercase().as_str() {
            "y" | "yes" => "yes".to_string(),
            "n" | "no" => "no".to_string(),
            _ => trimmed.to_string(),
        },
        FieldType::Choice => {
            // Its text comes first: an option can be a number itself.
            if let Some(option) = field.options.iter().find(|it| it.trim() == trimmed) {
                return option.clone();
            }
            let number = trimmed.parse::<usize>().ok();
            let option = number.and_then(|number| field.options.get(number.checked_sub(1)?));
            option.cloned().unwrap_or_else(|| trimmed.to_string())
        }
    }
}
