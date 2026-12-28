//! Tests for `ask` (gap G4): passage chunking and ranking over an item's
//! `sources/web-NN.md`, the answer checks, and the `ASK.jsonl` thread.

use std::path::Path;
use std::sync::Mutex;

use codemason_research::ask::{
    AskModel, AskReply, NOT_COVERED_MARKER, PASSAGE_CHARS, Passage, ask, check_answer, chunk_text,
    load_passages, load_thread, rank_passages,
};
use codemason_research::{AskError, ResearchName};

/// Write `sources/web-NN.md` for each `(title, body)`, numbered from 1.
fn fixture(root: &Path, name: &str, sources: &[(&str, &str)]) {
    let dir = root.join(name).join("sources");
    std::fs::create_dir_all(&dir).expect("sources dir");
    for (i, (title, body)) in sources.iter().enumerate() {
        let n = i + 1;
        std::fs::write(
            dir.join(format!("web-{n:02}.md")),
            format!(
                "# Web source\n\n- URL: https://site{n}.example/page\n- Title: {title}\n\n\
                 ```text\n{body}\n```\n"
            ),
        )
        .expect("source");
    }
}

fn three_sources(root: &Path) {
    fixture(
        root,
        "runtimes",
        &[
            (
                "Overview",
                "Async runtimes schedule tasks on worker threads.",
            ),
            (
                "Benchmarks",
                "Tokio throughput reached 1.2 million requests per second in the \
                 benchmark, ahead of async-std.",
            ),
            ("History", "Futures were stabilised in Rust 1.36."),
        ],
    );
}

/// A model that records its prompt and replies with a fixed text.
struct StubModel {
    reply: String,
    cut_off: bool,
    prompt: Mutex<String>,
}

impl StubModel {
    fn new(reply: &str) -> Self {
        Self {
            reply: reply.to_string(),
            cut_off: false,
            prompt: Mutex::new(String::new()),
        }
    }
}

#[async_trait::async_trait]
impl AskModel for StubModel {
    async fn complete(&self, _system: &str, prompt: &str) -> anyhow::Result<String> {
        *self.prompt.lock().expect("lock") = prompt.to_string();
        Ok(self.reply.clone())
    }

    async fn reply(&self, system: &str, prompt: &str) -> anyhow::Result<AskReply> {
        Ok(AskReply {
            text: self.complete(system, prompt).await?,
            cut_off: self.cut_off,
        })
    }
}

#[test]
fn test_research_ask_chunks_stay_under_the_passage_size() {
    let body = "word ".repeat(3_000);
    let chunks = chunk_text(&body);
    assert!(chunks.len() >= 4, "{}", chunks.len());
    assert!(chunks.iter().all(|c| c.len() <= PASSAGE_CHARS + 1));
    let lines = "a line of text\n".repeat(600);
    assert!(
        chunk_text(&lines)
            .iter()
            .all(|c| c.len() <= PASSAGE_CHARS + 1)
    );
}

#[test]
fn test_research_ask_ranks_the_source_that_holds_the_answer_first() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    three_sources(tmp.path());
    let name = ResearchName::try_new("runtimes").expect("name");
    let passages = load_passages(tmp.path(), &name).expect("passages");
    assert_eq!(passages.len(), 3);
    assert!(!passages[1].text.contains("```"), "the fence is stripped");
    let ranked = rank_passages("What throughput did Tokio reach?", &passages, 2);
    assert_eq!(ranked.first().map(|p| p.source), Some(2), "{ranked:?}");
}

#[test]
fn test_research_ask_keeps_no_passage_without_a_query_term() {
    let passages = vec![Passage {
        source: 1,
        title: "Overview".into(),
        url: "https://a.example".into(),
        text: "Async runtimes schedule tasks.".into(),
    }];
    assert_eq!(
        rank_passages("Which databases exist?", &passages, 5),
        Vec::<Passage>::new()
    );
}

#[test]
fn test_research_ask_flags_citations_outside_the_passages() {
    let passages = vec![Passage {
        source: 2,
        title: "Benchmarks".into(),
        url: "https://b.example".into(),
        text: "Tokio throughput".into(),
    }];
    let turn = check_answer("q", "Tokio led [#2], see also [#7] and [#2].", &passages);
    assert_eq!(turn.cited, vec![2, 7]);
    assert_eq!(turn.unknown_citations, vec![7]);
    assert!(turn.covered);
}

#[test]
fn test_research_ask_reads_the_not_covered_marker() {
    let turn = check_answer(
        "q",
        &format!("{NOT_COVERED_MARKER} the sources say nothing about pricing."),
        &[],
    );
    assert!(!turn.covered);
    assert_eq!(turn.answer, "the sources say nothing about pricing.");
}

#[tokio::test]
async fn test_research_ask_answers_and_records_the_turn() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    three_sources(tmp.path());
    let model = StubModel::new("Tokio reached 1.2 million requests per second [#2] [#9].");
    let turn = ask(
        tmp.path(),
        "runtimes",
        "What throughput did Tokio reach?",
        &model,
    )
    .await
    .expect("answered");
    assert_eq!(turn.cited, vec![2, 9]);
    assert_eq!(turn.unknown_citations, vec![9], "#9 was not given");
    let prompt = model.prompt.lock().expect("lock").clone();
    assert!(prompt.contains("[#2] Benchmarks"), "{prompt}");
    assert!(prompt.contains("Question: What throughput did Tokio reach?"));

    let thread = load_thread(tmp.path(), "runtimes").expect("thread");
    assert_eq!(thread, vec![turn.clone()]);

    // A follow-up carries the earlier turn into the prompt and appends.
    let follow = StubModel::new("Async-std was second [#2].");
    ask(tmp.path(), "runtimes", "And which came second?", &follow)
        .await
        .expect("answered");
    assert!(
        follow
            .prompt
            .lock()
            .expect("lock")
            .contains("Q: What throughput did Tokio reach?")
    );
    assert_eq!(
        load_thread(tmp.path(), "runtimes").expect("thread").len(),
        2
    );
}

#[tokio::test]
async fn test_research_ask_refuses_an_item_without_sources_and_an_empty_question() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir_all(tmp.path().join("bare")).expect("dir");
    let model = StubModel::new("unused");
    assert!(matches!(
        ask(tmp.path(), "bare", "anything?", &model).await,
        Err(AskError::NoSources(_) | AskError::Io(_))
    ));
    three_sources(tmp.path());
    assert!(matches!(
        ask(tmp.path(), "runtimes", "   ", &model).await,
        Err(AskError::EmptyQuestion)
    ));
    assert_eq!(load_thread(tmp.path(), "runtimes").expect("thread"), vec![]);
}

/// PR 263 review: questions answered at the same time each keep their turn.
/// The thread used to be read, extended and replaced, so the last replace
/// dropped the other answers.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn test_research_ask_concurrent_questions_all_keep_their_turn() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    three_sources(tmp.path());
    let root = std::sync::Arc::new(tmp.path().to_path_buf());
    let model = std::sync::Arc::new(StubModel::new("Tokio leads [#2]."));
    let tasks: Vec<_> = (0..24)
        .map(|i| {
            let root = root.clone();
            let model = model.clone();
            tokio::spawn(async move {
                ask(
                    &root,
                    "runtimes",
                    &format!("Question {i} about Tokio?"),
                    &*model,
                )
                .await
            })
        })
        .collect();
    for task in tasks {
        task.await.expect("join").expect("answered");
    }
    let thread = load_thread(&root, "runtimes").expect("thread");
    assert_eq!(thread.len(), 24, "every answer is in the thread");
}

/// PR 263 review: an item with a local source before its web sources cites
/// `web-01.md` as `[#2]`. Passages carry the report's numbers, read from its
/// References Index, not the web file's ordinal.
#[test]
fn test_research_ask_passages_use_the_report_numbers() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    three_sources(tmp.path());
    let row = |n: usize, kind: &str, path: &str| {
        format!("| {n} | {kind} | page | - | {path} | T | - | - | - | - | - | - |\n")
    };
    let report = format!(
        "---\nname: runtimes\n---\n\nBody.\n\n## References Index\n\n\
         | # | Type | Media | Language | Path/URL | Title | Author | Published | Relevance | \
         Search tool | Engine | Captured |\n\
         |---|---|---|---|---|---|---|---|---|---|---|---|\n{}{}{}{}",
        row(1, "doc", "notes/local.md"),
        row(2, "web", "https://site1.example/page"),
        row(3, "web", "https://site3.example/page"),
        row(4, "web", "https://site2.example/page"),
    );
    std::fs::write(tmp.path().join("runtimes/RESEARCH-2026-12-01.md"), report).expect("report");
    let name = ResearchName::try_new("runtimes").expect("name");
    let passages = load_passages(tmp.path(), &name).expect("passages");
    let by_url: Vec<(String, usize)> = passages.iter().map(|p| (p.url.clone(), p.source)).collect();
    assert!(
        by_url.contains(&("https://site1.example/page".to_string(), 2)),
        "{by_url:?}"
    );
    assert!(
        by_url.contains(&("https://site2.example/page".to_string(), 4)),
        "{by_url:?}"
    );
    assert!(
        by_url.contains(&("https://site3.example/page".to_string(), 3)),
        "{by_url:?}"
    );
}

/// A saved report has its URLs made into links, and a local file before the
/// web page moves its number away from that of `web-01.md`.
#[test]
fn test_web_sources_take_the_numbers_of_a_report_with_linked_urls() {
    let dir = crate::test_temp_dir().expect("tempdir");
    let name = ResearchName::try_new("numbered").expect("name");
    let item = dir.path().join("numbered");
    std::fs::create_dir_all(item.join("sources")).expect("dirs");
    std::fs::write(
        item.join("sources/web-01.md"),
        "- URL: https://a.com/x\n- Title: X\n",
    )
    .expect("source");
    let report = "## Topic\n\nabout the ## References Index\n\n## References Index\n\n\
        | # | Type | Media | Language | Path/URL | Title |\n\
        |---|------|-------|----------|----------|-------|\n\
        | 1 | local | - | - | notes.md | Notes |\n\
        | 2 | web | page | - | [https://a.com/x](https://a.com/x) | X |\n";
    std::fs::write(item.join("RESEARCH-2026-12-01.md"), report).expect("report");
    let sources =
        codemason_research::cluster::load_cited_web_sources(dir.path(), &name).expect("sources");
    assert_eq!(sources[0].index, 2);
}

/// Write `web-NN.md` for each URL and a report with the `rows` of its index,
/// and give the number each file then has, in the order of the files.
fn numbers_with(urls: &[&str], rows: &str) -> Vec<usize> {
    let dir = crate::test_temp_dir().expect("tempdir");
    let name = ResearchName::try_new("numbered").expect("name");
    let sources = dir.path().join("numbered/sources");
    std::fs::create_dir_all(&sources).expect("dirs");
    for (at, url) in urls.iter().enumerate() {
        let file = sources.join(format!("web-{:02}.md", at + 1));
        std::fs::write(file, format!("- URL: {url}\n- Title: T\n")).expect("source");
    }
    let report = format!(
        "## Topic\n\nx\n\n## References Index\n\n\
         | # | Type | Media | Language | Path/URL | Title |\n\
         |---|------|-------|----------|----------|-------|\n{rows}"
    );
    std::fs::write(dir.path().join("numbered/RESEARCH-2026-12-01.md"), report).expect("report");
    let mut metas =
        codemason_research::cluster::load_cited_web_sources(dir.path(), &name).expect("sources");
    metas.sort_by(|a, b| a.file.cmp(&b.file));
    metas.iter().map(|meta| meta.index).collect()
}

#[test]
fn test_no_two_web_sources_share_a_number() {
    let linked = |n: usize, url: &str| format!("| {n} | web | page | - | [{url}]({url}) | T |\n");
    let (a, b, x, y) = (
        "https://a.com/",
        "https://b.com/",
        "https://x.com/",
        "https://y.com/",
    );
    let local = |n: usize| format!("| {n} | local | - | - | notes{n}.md | Notes |\n");
    // (what, the files' URLs in order, the rows of the index, their numbers)
    let rows: Vec<(&str, Vec<&str>, String, Vec<usize>)> = vec![
        (
            "files outside the index that overlap its numbers",
            vec![x, b, y, a],
            linked(1, a) + &linked(2, b),
            vec![3, 2, 4, 1],
        ),
        (
            "a local file has the highest number",
            vec![a, x],
            linked(1, a) + &local(2) + &local(3),
            vec![1, 4],
        ),
        (
            "only local files are listed",
            vec![x, y],
            local(1),
            vec![2, 3],
        ),
        ("one page saved twice", vec![a, a], linked(1, a), vec![1, 2]),
        (
            "one page saved and listed twice",
            vec![a, a],
            linked(1, a) + &linked(2, a),
            vec![1, 2],
        ),
        (
            // As `linkify_urls` leaves addresses it cannot take whole.
            "addresses with odd characters",
            vec![x, "https://a.com/p|q", "https://a.com/caf\u{e9}"],
            "| 1 | web | page | - | [https://a.com/p](https://a.com/p)\\|q | T |\n\
             | 2 | web | page | - | [https://a.com/caf](https://a.com/caf)\u{e9} | T |\n"
                .to_string(),
            vec![3, 1, 2],
        ),
        ("no numbers", vec![x, y], String::new(), vec![1, 2]),
        (
            "the row for no sources",
            vec![x, y],
            "| 1 | other | - | - | - | No sources captured |\n".to_string(),
            vec![1, 2],
        ),
    ];
    let mut failures = Vec::new();
    for (what, urls, index, expected) in rows {
        let got = numbers_with(&urls, &index);
        if got != expected {
            failures.push(format!("{what}: {got:?}, not {expected:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A part of an answer is of use, but the reader must know that it is one.
#[tokio::test]
async fn test_research_ask_marks_a_cut_off_answer() {
    let tmp = crate::test_temp_dir().expect("temp dir");
    three_sources(tmp.path());
    let mut model = StubModel::new("Tokio leads [#2], but");
    model.cut_off = true;
    let turn = ask(tmp.path(), "runtimes", "Which leads?", &model)
        .await
        .expect("answered");
    assert!(turn.answer.starts_with("Tokio leads [#2], but"));
    assert!(turn.answer.contains("cut off"), "{}", turn.answer);
    assert_eq!(turn.cited, vec![2]);
    let thread = load_thread(tmp.path(), "runtimes").expect("thread");
    assert_eq!(thread, vec![turn], "the thread says so too");
}
