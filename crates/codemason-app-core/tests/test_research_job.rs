//! The job handler for scheduled research updates (`app::research_job`):
//! what it claims, which folder it works in, and what it refuses.

use std::path::Path;

use codemason_agent::scheduled::handler::{JobHandler, RESEARCH_AGENT};
use codemason_agent::scheduled::{Job, JobKind, Work};
use codemason_app_core::app::research_job::ResearchUpdates;
use codemason_research::run_claim::ItemRunClaim;

mod support;

/// The app job that updates item `name` of the project in `folder`.
fn job(folder: &Path, prompt: &str) -> Job {
    Job {
        id: "update".to_string(),
        work: Work::Agent {
            agent: Some(RESEARCH_AGENT.to_string()),
            prompt: prompt.to_string(),
        },
        directory: folder.to_path_buf(),
        kind: JobKind::App {
            reset_session: true,
            stateful: false,
        },
    }
}

fn handler() -> ResearchUpdates {
    ResearchUpdates::new(support::make_app().session_processor.clone())
}

#[tokio::test]
async fn an_update_claims_its_item() {
    let folder = crate::test_temp_dir().expect("temp dir");
    let handler = handler();
    assert_eq!(handler.agent(), RESEARCH_AGENT);
    let job = job(folder.path(), "/research update tides");

    let first = handler.prepare(&job).expect("free");
    let second = handler.prepare(&job).map(drop);

    assert_eq!(
        second,
        Err("research/tides is already being run or changed; try again when it finishes".into())
    );
    drop(first);
    drop(handler.prepare(&job).expect("released"));
}

#[tokio::test]
async fn an_update_works_in_the_folder_of_its_job() {
    let folder = crate::test_temp_dir().expect("temp dir");
    std::fs::create_dir_all(folder.path().join("research/tides")).expect("item dir");
    let report = "---\nname: tides\ntitle: Tides\ntopic: Tides\nstatus: complete\n\
         created: 2026-12-01T09:00:00Z\nmodified: 2026-12-01T09:00:00Z\n---\n\n# Tides\n";
    std::fs::write(
        folder.path().join("research/tides/RESEARCH-2026-12-01.md"),
        report,
    )
    .expect("report");
    // The process works in another project.
    let app = support::make_app();
    assert_ne!(app.cwd_path, folder.path());
    let handler = ResearchUpdates::new(app.session_processor.clone());

    let work = handler
        .prepare(&job(folder.path(), "/research update tides"))
        .expect("free");

    let root = folder.path().join("research");
    assert!(ItemRunClaim::try_claim(&root, "tides").is_none());
    // Only the item of that folder has no command recorded.
    assert_eq!(
        work.await,
        Err("research/tides has no recorded command to replay".to_string())
    );
    assert!(ItemRunClaim::try_claim(&root, "tides").is_some());
}

#[tokio::test]
async fn a_prompt_that_is_no_update_is_refused() {
    let folder = crate::test_temp_dir().expect("temp dir");

    let refused = handler()
        .prepare(&job(folder.path(), "summarise the repo"))
        .map(drop);

    assert_eq!(
        refused,
        Err(
            "`summarise the repo` is not a research schedule prompt (expected `/research \
             update <name>`)"
                .to_string()
        )
    );
}
