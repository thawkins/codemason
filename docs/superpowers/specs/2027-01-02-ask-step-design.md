# Ask for information step (visual workflows, phase 6, item 2)

Status: approved by the owner on 2027-01-02, with the session row mark for approvals and the changes
to four tests. The owner chose fixed options for a choice. Scope from item 2 in section 6.7 of
[VISUALWORKFLOW.md](../../plans/VISUALWORKFLOW.md).

## Intent

A workflow can stop and ask a person for facts or a decision that nobody had at its start, and go on
with the answers. Today a person can only approve or reject, with one note. A missing fact means
ending the run and starting again.

**Done when** a workflow can show a form, wait for as long as it takes, and use each answer in a later
prompt and in a Condition step; only a person can answer; and the step can be made, dry run, answered
and followed in the app, by mouse and by keyboard, also for a run that a job started.

## Not included

- Options that come from an earlier step (way B below), and choosing several options.
- Dates, email addresses, files, pictures and passwords as kinds of field.
- Rules such as a smallest number or a pattern, and fields that depend on another answer.
- Sending the form away (email, chat), reminders, a time limit, and several people who each answer.
- Changing an answer after it was sent.

## Approaches

| Way | Gain | Cost |
| --- | --- | --- |
| **A. A step of its own, with fixed options** (chosen) | The editor checks the whole form before a run | An agent's suggestions stand in the message, and the person types the choice |
| B. The same, with options from an earlier step too | A person picks one of an agent's plans | The list is known only in the run; a bad or empty one must fail the step |
| C. Fields added to the approval step | No new kind of step | An approval then has two meanings, and every place that approves needs the form |

B can be added later without breaking a file.

Microsoft's page on the same function in Copilot Studio, read on 2027-01-02, sends the form by
email, takes the first reply, and does not say what happens without one. Here the run waits, as for
an approval.

## Format

```json
"details": {
  "type": "ask",
  "message": "Which release is this? The plan: {{steps.plan.output}}",
  "fields": [
    { "name": "version", "label": "Version", "type": "text", "required": true },
    { "name": "testers", "label": "How many testers", "type": "number", "default": 3 },
    { "name": "channel", "type": "choice", "options": ["stable", "beta"], "required": true },
    { "name": "notes", "label": "Publish notes", "type": "yes_no", "default": "yes" }
  ]
}
```

| Part | Required | Meaning |
| --- | --- | --- |
| `message` | Yes | What the person is asked. Templates work, as in an approval |
| `fields` | Yes | 1 to 20, shown in this order |
| `name` | Yes | Like a step id: lowercase letters, digits, `-`, `_`; once in a form |
| `type` | Yes | `text`, `number`, `choice` or `yes_no` |
| `label` | No | What the person sees; without it the `name` |
| `help` | No | One line under the field |
| `required` | No | Whether it must be filled; not for `yes_no`, which always has an answer |
| `default` | No | What the field holds at first |
| `options` | For `choice` | 2 to 50 different texts |

`label`, `help`, `default` and `options` are fixed text. A placeholder in them is an error, so no agent
or webhook can put an answer into the form. Only `message` can show such text.

**Exits:** `answered` and `declined`. An unlinked `answered` ends that path successfully. An unlinked
`declined` fails the run, as `rejected` does.

**Version:** a file with this step declares `"version": 5`, under the rules of the earlier versions.

## Answers

| Type | Accepted | Kept as | Not filled |
| --- | --- | --- | --- |
| `text` | Any text up to 32 KB, with line ends | Text, without spaces and line ends around it | `""` |
| `number` | A number in the form JSON allows, whole ones up to 64 bits | Number | `null` |
| `choice` | One of the options | Text | `null` |
| `yes_no` | Ticked or not | `"yes"` or `"no"` | Cannot happen; `no` at first |

- A required text that is only spaces counts as not filled. Too long a text is refused, never cut.
- The **output** of the step is one JSON object with every field, in the order of the form. After
  `declined` it is empty.
- **One answer in a prompt:** `{{steps.details.answers.version}}`, in the prompts and messages where
  `{{steps.<id>.output}}` works, under the same rules for earlier steps. It is inserted as plain text,
  like an input of the run, because a person typed it. It is not expanded again. An answer that was not
  filled is empty text.
- After `declined`, or when the step did not run, a note in brackets stands there instead and says so,
  as for the output of a skipped step.
- **All answers:** `{{steps.details.output}}`, marked as data like every output.
- **In a condition:** `value` is `{{steps.details.output}}` and `field` the name of the answer. `null` is
  `uncertain` there already. The single answer is not offered as `value`, so that there is one way.
- **In a command:** not at all. `run` takes no placeholders, as today.

Answers are stored with the run in the session database and go to the models whose prompts use them.
The form says so in one line, and there is no kind of field for a password.

## Waiting and answering

The step waits as an approval does and uses the same parts: no time limit, no process or model held,
a run that is `waiting` after a restart, and only the folder of the run continues it (SPEC.md 19H.6).

- **Only a person answers.** No agent, tool, hook, trigger or HTTP route can, and `--yes` and YOLO do
  not. The rules for the terminal of `cdmn workflow approve` hold for answering too.
- **Checked twice:** in the form while it is filled, and by the service before anything is stored,
  against the copy of the workflow that the run keeps. A refused answer stores nothing.
- **All or nothing.** The answers and the exit are stored in one write. If someone else answered
  first, or the step was asked again in a loop, the answer is refused and the form says so.
- **An interrupted run** stores the answer and goes on after `resume`, as with an approval.
- **In a loop** each attempt asks again, with the fields as at first.
- Time counts towards `minutes` as with an approval: not while the run only waits, but it goes on while
  another step runs beside it. The step is no agent start and takes no place of `parallel`.

An `approve` or `reject` of this step, and an `answer` or `decline` of an approval, is refused and names the
right command.

## In the app

```
Step details waits for you
Which release is this? The plan: ...

Version *          [ 1.0.203          ]
How many testers   [ 3                ]
channel *          ( ) stable  (o) beta
Publish notes      [x]

Your answers are stored with the run and can go to your model.

               [ Decline ]  [ Send ]
```

- **Form:** in the details of the step in the Workflow tab, where an approval has its note and
  buttons. Material text fields, radio buttons (a menu from six options on) and a checkbox. `*` marks a required
  field, and its accessible name says "required".
- `Send` is off while a required field is empty or a number is not valid. The reason stands under the
  field once it was left. Enter in a text is a new line and never sends.
- What is typed is kept for each run, step and attempt as long as the app is open: also while the
  person looks at another step, tab or run, and when a workflow window closes. It goes when the
  step is answered or the run ends. A workflow with a half filled form counts as in use, as one with
  a typed note does today, so nothing else takes its place in the tab.
- **Being told:** the places that show a waiting approval today show a waiting form too: the session
  map, the tab and window titles, and the notice and messages of a job. Where the words say
  "approval", they say that an answer is needed.
- **New, the session row:** the row of the session that started the run gets the mark that it has
  for a permission request, with the same words, while a form waits. A waiting approval gets it too; today
  only the map shows that. The run of a job has no such session and keeps its notice.
- **Words that other programs read:** the message to a target of a job has `waiting for approval` as its
  outcome today. That stays for an approval. A form has `waiting for an answer`. Each waiting step has its own
  message, which names the step and the command, and never the question. The lists of jobs
  have one state for a run: `waiting for approval` when at least one approval waits, and else
  `waiting for an answer`.
- **Afterwards** the details show each label with its answer, or `declined`.
- **Editor:** the box `Add` gets `Ask` (accessible name `Add ask`), before `Approval`. The settings are the
  message and the list of fields: add, remove, move up and down, and for each its name, label, type, help,
  `Required`, starting value and options (one to a line). A new step has one required text field
  `answer` and an empty message, which is shown as a problem.
- **Renaming** a field also renames its placeholders and the `field` of conditions that read it, in one undo step.
  A deleted field leaves them, shown as problems.
- **Dry run:** the person chooses `answered` or `declined`. The form is shown, but nothing is typed or kept.
- **Start dialog:** the step is listed as `asks you for: Version, How many testers, ...`.
- **Drafting by an agent:** `workflow_draft` and `workflow_propose` offer the step. Nothing runs until the
  person accepts and starts it, as now.

## Commands

| Command | Does |
| --- | --- |
| `cdmn workflow answer <run> [step]` | Asks field by field in the terminal, shows the answers, and stores them after a yes |
| `cdmn workflow answer <run> [step] name=value ...` | The same without asking for the named fields |
| `cdmn workflow decline <run> [step]` | Declines |
| `/workflow answer <run> [step]` | Shows the form in the Workflow tab |
| `/workflow decline <run> [step]` | Declines |

The step is needed only when several wait. `status` and `run` say what waits and name the command. Exit
code 3 stands for "the run waits for a person", which includes a form.

## Checking a file

New errors: no field or more than 20; a bad or repeated name; an unknown `type`; `options` missing,
fewer than 2, more than 50, empty or repeated, or on another type; a `default` of the wrong type or not among the
options; `required` on `yes_no`; a placeholder in fixed text; and `answers.<name>` of a step that is no `ask` or
has no such field. An empty message is a warning, as for an approval.

## Tests

- Checking answers is a pure function in `codemason-workflow`, with a table of cases for every type,
  empty, too long and wrong values.
- Templates: each answer, not filled, declined, skipped, and an answer that itself holds `{{...}}`.
- Runner and service: both exits linked and unlinked, a restart while waiting, an interrupted run, a loop that
  asks again, two people who answer at once, a run of a job, and a condition that reads an answer.
- Who may answer: no tool, hook or route reaches it, and the terminal rules of `approve` hold.
- App: make, change, undo, dry run, answer and decline by mouse and by keyboard; what is typed after a
  change of step, run and window; every place that tells of a waiting approval, with a form; the
  session row with a form and with an approval.
- Each new test is seen failing first. No existing assertion changes without the owner's word.
- **Allowed by the owner on 2027-01-02:** four existing tests in `crates/codemason-workflow/tests`.
  `test_model.rs`, `test_validate.rs` and `test_foreach_format.rs` use version 5 as the example of an
  unknown version, and one of them says "expected 1 to 4". They would use 6 and "1 to 5".
  `test_desktop_format.rs` states that 4 is the newest version and would say 5. They check the same as now.

## Documents

SPEC.md (19F.7, 19H.1 to 19H.8 and a section of its own), QUICKSTART.md, CHANGELOG.md,
`docs/howtos/WORKFLOWS.md` with one example, and the status in VISUALWORKFLOW.md.

## Left to the builder

Names of types and functions, the split into files, and the exact wording of notices and errors.
