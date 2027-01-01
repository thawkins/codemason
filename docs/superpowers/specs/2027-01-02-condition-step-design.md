# Condition step (visual workflows, phase 6, item 1)

Status: waiting for the owner's approval. The owner chose way A below on 2027-01-02, with the
rules in "Comparing". Scope from item 1 in section 6.7 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md).

## Intent

A workflow can choose its path from a value, without asking a model: the same value always takes
the same path, at no cost. Today only a check can branch on a result, and it needs an agent or a
command to do so.

**Done when** a workflow can run its tests, read a number from the result and go one way or the
other; a value that cannot be compared is never taken as a yes or a no; and the step can be made,
dry run, run and followed in the app, by mouse and by keyboard.

## Not included

- Several comparisons in one step, and more than two answers (see Approaches).
- Comparing two values of the workflow with each other. `with` is fixed text or a number.
- Calculations, dates, patterns (regular expressions) and places in a list such as `items[0]`.
- Loops. Only a check can `repeat`. A condition may stand inside the loop of one.

## Approaches

| Way | Gain | Cost |
| --- | --- | --- |
| **A. One comparison, yes or no** (chosen) | Small form; the card says what is decided | More cards for a complicated rule |
| B. Several comparisons with `all` or `any` | Fewer cards | Larger form; harder to see which one decided |
| C. A list of cases, each with its own exit | Best for a choice of many | Every kind of step has fixed exits today; changes the rules engine, the canvas and stored runs |

With A the links that exist already combine conditions:

- **and:** the `yes` of the first leads to the second.
- **or:** the `no` of the first leads to the second, and the `yes` of both lead to the same step.
  A step runs when at least one of its links fired (SPEC.md 19H.3, rule 3).

Microsoft's pages on conditions, read on 2027-01-02, do not say what happens with a missing field,
an empty value or values of different types. The rules below follow our plan instead.

## Format

```json
"enough": {
  "type": "condition",
  "value": "{{steps.test.output}}",
  "field": "coverage.lines",
  "compare": "at_least",
  "with": 80
}
```

| Field | Required | Meaning |
| --- | --- | --- |
| `value` | Yes | Exactly one placeholder: an input or the output of an earlier step, as `items` of `foreach` |
| `field` | No | Names separated by `.`, to read one field of a JSON object |
| `compare` | Yes | See below |
| `with` | Yes | A text or a number. No placeholders: `{{` in it is an error |

| `compare` | In the editor | `with` |
| --- | --- | --- |
| `is`, `is_not` | is, is not | Text or number |
| `contains`, `not_contains` | contains, does not contain | Text, not empty |
| `more_than`, `at_least`, `less_than`, `at_most` | is more than, is at least, is less than, is at most | Number |

**Exits:** `yes`, `no` and `uncertain`. An unlinked `yes` or `no` ends that path successfully. An
unlinked `uncertain` fails the run, as it does for a check.

**Version:** a file with a condition declares `"version": 4`. As before, an older CodeMason refuses
it, the editor raises the version when the first condition is added, and a lower version is an error
that names the fix.

## Comparing

1. **Find the text** of `value`:
   - From a command, or a check with a command: its standard output only, without the lines with the
     exit code and duration and without what follows `[stderr]`. `(no output)` is empty text.
   - From an input that consists only of the payload of a webhook: the payload inside its marker.
   - From anything else: the whole text.
2. **With `field`,** that text must be one JSON object, or one code fence with it. The field's value
   is used: a text as it is, or a number, or `true` / `false`. A text is never read as JSON a second
   time.
3. **Compare.** Spaces and line ends around both sides are ignored.
   - `with` is a text: compared as text. Upper and lower case differ.
   - `with` is a number: the value must be a number, in the form that JSON allows. `80`, `80.0` and
     the text `"80"` are equal; `80%` and `1,200` are not numbers. Whole numbers of up to 64
     bits are compared exactly. Others have the usual precision of a decimal number (`f64`).

The exit is **`uncertain`**, with a reason that says which, when:

- the step named in `value` did not run, or has no output yet in a loop;
- the command did not run to its end, so that there is no exit code;
- the text is not a JSON object, or the field is missing, `null`, a list or an object;
- a number is needed and the value is not one;
- a whole number is too large for 64 bits, because it would be rounded and could seem equal to
  another. Such a number in `with` is an error in the file;
- `with` is a text and the field is a number with decimals or an exponent: reading JSON loses whether
  it was written `1.10` or `1.1`. The reason says to choose `Number`;
- the compared value holds `[REDACTED]`, because a part was hidden that looked like a secret;
- the text was cut because it was too long. This also holds for `contains`, where the missing part
  could hold the answer.

Empty text is a value: `is` with `""` is `yes` for it.

**Two known limits,** because `Bash` returns one text and says nothing else about it:

- A command that prints a line `[stderr]` itself is read only up to that line.
- A cut is known only by the note that stands in its place. A command that prints such a note itself
  gives `uncertain`. Only the standard output is searched for it, so long errors do no harm.

## Running

- The runner decides in its own loop. Nothing is started: no agent, command, model, question or
  permission, and the step counts neither as an agent start nor towards `limits.parallel`.
- Limits that stop new steps stop a condition too.
- The attempt is stored like any other, so a resumed run keeps its answer. If the app ended in
  between, the step is decided again from the same stored values.
- The output of the step is its reason in one sentence, for example `75 is not at least 80`. The value
  in it is cut at 200 characters. As every output, it is marked as data in a prompt.
- In a triggered run a condition works as in any other.

## Checking a file

New errors: `value` is not exactly one placeholder or is `{{item}}`; an unknown `compare`; a `with`
of the wrong kind, empty for `contains`, or with `{{`; an empty name in `field`. The existing rules on
earlier steps, unknown names and exits hold.

**A warning that would be wrong:** two steps that can change files get the warning "can run in
parallel" unless one follows the other. Behind the `yes` and the `no` of one condition only one of
them can run. The warning is left out for two steps when every path to one starts with one exit of
a condition and every path to the other with another exit of the same condition. Checks keep the
warning they have today.

## In the app

- **Editor:** the box `Add` gets `Condition` (accessible name `Add condition`), after `Check`. The
  settings are `Value` (the inputs and earlier steps to choose from), `Field`, `Compare`, and `With` with
  the choice `Text` or `Number`. They are made from the Material components in use there. A new
  condition has an empty `value` and is shown as a problem until one is chosen.
- **Card:** shows the comparison in words, for example `coverage.lines is at least 80`.
- **Live view:** `yes` and `no` are both shown as finished, never as a fault. `uncertain` looks as it does
  for a check. The details show the reason.
- **Dry run:** the person chooses `yes`, `no` or `uncertain`, as for a check. Nothing is compared,
  because a dry run has no real outputs.
- **Start dialog and list of a job's steps:** the comparison in words.
- **Drafting by an agent:** `workflow_draft` and `workflow_propose` offer the step. Nothing runs
  until the person accepts and starts it, as now.
- **Command line:** `/workflow` and `cdmn workflow` show, check and run it.

## Tests

- Comparing is a pure function in `codemason-workflow`. A table of cases covers every `compare`, every
  reason for `uncertain` above, long whole numbers, letter case, spaces and empty text.
- Rules engine: each exit linked and unlinked, `and`, `or`, and a condition inside a loop.
- Runner: a run that takes each path, a resume, a command with errors on `[stderr]`, a cut output, a
  webhook payload, and a full `limits.parallel` and used up `agent_starts` with a condition next.
- File: versions 1 to 4, each new error, and the warning with and without a condition.
- App: add, change, undo and save a condition by mouse and by keyboard; dry run; live view.
- Each new test is seen failing first. No existing assertion changes without the owner's word.
- **Needs the owner's word:** four existing tests use version 4 as the example of a version that is not
  known, or state that 3 is the newest. They would use 5 and 4 instead and check the same as now:
  `test_validate.rs`, `test_foreach_format.rs`, `test_model.rs` and `test_desktop_format.rs` in
  `crates/codemason-workflow/tests`.

## Documents

SPEC.md (19H.1 to 19H.3, 19H.8 and a section of its own), QUICKSTART.md, GUI-QUICKSTART.md,
CHANGELOG.md, `docs/howtos/WORKFLOWS.md` with one example, and the status in VISUALWORKFLOW.md.

## Left to the builder

Names of types and functions, the split into files, and the exact wording of reasons and errors.
