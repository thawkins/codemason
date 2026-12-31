//! Workflows that an agent hands to the editor ([`WorkflowDesk`]).
//!
//! An agent's tool runs outside the thread that owns the [`App`]. The app's desk
//! looks files up and checks the draft, or the result of the changes to an open
//! workflow, in the tool's task, sends a [`Request`], and
//! publishes [`Event::WorkflowDeskCalled`], which wakes the app also when its window
//! is idle or minimized. [`App::answer_workflow_desk`] then only compares and adopts.
//! A request is carried out only by who claims it ([`Claim`]), so one that the tool
//! has given up is not carried out later.
//!
//! A draft opens in an empty main tab, unsaved, or waits until the person opens it in
//! a window. Whenever it is in doubt it waits. Changes wait in the document, so they
//! end with it: [`App::end_left_workflow_proposals`] finds that out, however the
//! document was left. What the person decided goes to the agent with the next message
//! that they type in its session ([`App::take_workflow_decisions`]).
//!
//! Nothing here saves, runs or asks anything, takes the keyboard or brings a tab to
//! the front, except the functions for a person's press on a [`WorkflowCard`]. Only
//! such a press accepts or refuses changes, too.
//!
//! Dependencies: `codemason_agent::workflow::desk` (the interface of the tools),
//! `workflow_editor.rs` and `workflow_windows.rs`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use codemason_agent::event::Event;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::tool::workflow_draft::register_workflow_tools;
use codemason_agent::workflow::desk::{
    Asker, DeskError, DeskView, MAX_TEXT, OpenWorkflow, ProposalState, WorkflowDesk, note, revision,
};
use codemason_agent::workflow::{Scope, WorkflowFile, WorkflowService};
use codemason_storage::SessionKind;
use codemason_workflow::{Change, Issue, Severity, Workflow};
use tokio::sync::{mpsc, oneshot};

use super::App;
use super::helpers::short_session_id;
use super::session_origin::SessionOrigin;
use super::session_view::SessionView;
use super::workflow_editor::{WorkflowEditor, one_spelling, path_of};
use super::workflow_pane::blocking;
use crate::workflow_editor::{CheckedProposal, Document, NOTHING_PROPOSED};

/// How long a tool waits for the app.
const WAIT: Duration = Duration::from_secs(10);

/// The most settled lines about workflows that one session keeps. One whose workflow is
/// open counts, but is never dropped.
///
/// They are there to look back at, as the records of
/// [`SETTLED_QUESTIONS_MAX`](super::SETTLED_QUESTIONS_MAX) are.
pub const SETTLED_WORKFLOW_CARDS_MAX: usize = 32;

/// One line in the transcript of a session, after the message `anchor`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowCard {
    /// Which card it is. No other one ever gets this number.
    pub number: u64,
    /// The name of the workflow.
    pub name: String,
    /// The message that was last when the agent handed the workflow over. Without
    /// it, or when that message is gone, the line is at the top.
    pub anchor: Option<String>,
    /// What became of it.
    pub state: CardState,
}

/// What became of what an agent handed over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardState {
    /// The draft was opened in the editor, by itself or by the person.
    DraftOpened,
    /// The draft waits for the person to open or discard it.
    DraftWaiting,
    /// Another draft of the session took its place.
    DraftReplaced,
    /// The person discarded the draft.
    DraftDiscarded,
    /// The proposal waits for the person.
    Proposed,
    /// The person accepted the proposal.
    Accepted,
    /// The person refused the proposal.
    Refused,
    /// The proposal ended without a decision.
    Ended,
}

/// How the workflow that a card is about is open now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardWorkflow {
    /// It is not open: it was closed, or never opened.
    Closed,
    /// It is open, and was never saved.
    NeverSaved,
    /// It is open, and has a file.
    Saved,
}

impl CardWorkflow {
    /// Whether [`App::show_workflow_card`] has something to show.
    #[must_use]
    pub const fn is_open(self) -> bool {
        match self {
            Self::Closed => false,
            Self::NeverSaved | Self::Saved => true,
        }
    }
}

impl CardState {
    /// What the line in the transcript says.
    ///
    /// # Arguments
    ///
    /// * `name` - the name of the workflow, as it is to be shown.
    /// * `workflow` - how that is open, from [`App::card_workflow`].
    ///
    /// # Returns
    ///
    /// One sentence, or two.
    #[must_use]
    pub fn sentence(self, name: &str, workflow: CardWorkflow) -> String {
        let changes = "The proposed changes to the workflow";
        match self {
            Self::DraftOpened if workflow == CardWorkflow::NeverSaved => {
                format!("Drafted the workflow {name}. It is not saved.")
            }
            Self::DraftOpened => format!("Drafted the workflow {name}."),
            Self::DraftWaiting => format!("A draft of the workflow {name} is ready."),
            Self::DraftReplaced => format!("The draft of the workflow {name} was replaced."),
            Self::DraftDiscarded => format!("The draft of the workflow {name} was discarded."),
            Self::Proposed => format!("Proposed changes to the workflow {name}."),
            Self::Accepted => format!("{changes} {name} were accepted."),
            Self::Refused => format!("{changes} {name} were refused."),
            Self::Ended => format!("{changes} {name} ended without a decision."),
        }
    }

    /// Whether the person has still to decide.
    const fn waits(self) -> bool {
        match self {
            Self::DraftWaiting | Self::Proposed => true,
            Self::DraftOpened
            | Self::DraftReplaced
            | Self::DraftDiscarded
            | Self::Accepted
            | Self::Refused
            | Self::Ended => false,
        }
    }
}

/// What the app keeps for the agents' workflows.
#[derive(Debug, Default)]
pub(super) struct WorkflowDrafting {
    /// The requests of the tools, once they are offered.
    requests: Option<mpsc::UnboundedReceiver<Request>>,
    /// The drafts that are not open yet, one per session.
    waiting: Vec<WaitingDraft>,
    /// The proposals that wait for the person, each in an open document.
    proposals: Vec<WaitingProposal>,
    /// What the person decided and the agent has not heard of, in order: the session,
    /// and a sentence.
    decisions: Vec<(String, String)>,
    /// How many cards there were, which is the number of the last one.
    cards: u64,
    /// See [`App::note_workflow_name_typed`].
    is_name_typed: bool,
}

/// A draft that the person has not opened.
#[derive(Debug)]
struct WaitingDraft {
    /// The number of its card.
    number: u64,
    /// The session that drafted, and its folder.
    asker: Asker,
    draft: NewDraft,
}

/// A proposal that the person has not decided about.
#[derive(Debug)]
struct WaitingProposal {
    /// The number of its card, and of the proposal in the document.
    number: u64,
    /// The session that proposed.
    session: String,
    /// The name of the workflow.
    workflow: String,
}

/// A checked draft, ready to be opened.
#[derive(Debug)]
pub(super) struct NewDraft {
    pub(super) document: Box<Document>,
    /// Its file as [`one_spelling`] writes it.
    pub(super) path: PathBuf,
}

/// A checked proposal, ready to be shown.
#[derive(Debug)]
struct NewProposal {
    /// The name of the workflow, for the agent.
    workflow: String,
    /// Its file as [`one_spelling`] writes it.
    path: PathBuf,
    /// The text that the changes were made in.
    made_for: String,
    checked: Box<CheckedProposal>,
}

/// Who may act on a request: the first who takes it.
///
/// To look whether the tool still waits would not do: it could give up just after.
#[derive(Debug, Clone, Default)]
struct Claim(Arc<AtomicBool>);

impl Claim {
    /// Whether the caller is the first.
    fn take(&self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

/// Takes the claim when the tool call ends, however it does, so that a request of a
/// cancelled call is not carried out.
struct WithdrawOnDrop(Claim);

impl Drop for WithdrawOnDrop {
    fn drop(&mut self) {
        self.0.take();
    }
}

/// What a tool asks of the app.
#[derive(Debug)]
struct Request {
    asker: Asker,
    claim: Claim,
    ask: Ask,
}

#[derive(Debug)]
enum Ask {
    /// What is open.
    Look(Reply<Sight>),
    /// Open the draft, or keep it until the person does.
    Draft(NewDraft, Reply<()>),
    /// Show the changes to an open workflow.
    Propose(NewProposal, Reply<()>),
}

type Reply<T> = oneshot::Sender<Result<T, DeskError>>;

/// What is open in the app, of whichever project.
#[derive(Debug)]
struct Sight {
    open: Vec<Seen>,
    /// The name of the draft of the asker's session that waits.
    waiting_draft: Option<String>,
}

/// An open workflow.
#[derive(Debug)]
struct Seen {
    file: WorkflowFile,
    /// The agent names that its document knows.
    agents: Vec<String>,
    open: OpenWorkflow,
}

/// The app's end of the tools.
struct AppDesk {
    requests: mpsc::UnboundedSender<Request>,
    /// Weak, because the processor holds the tools, and they hold this.
    processor: Weak<SessionProcessor>,
}

impl AppDesk {
    /// The service for the folder of `asker`, whose session must be one in which a
    /// person chats. Whether it is open in the app only the app knows.
    async fn service_for(&self, asker: &Asker) -> Result<Arc<WorkflowService>, DeskError> {
        let processor = self.processor.upgrade().ok_or(DeskError::NotAvailable)?;
        let storage = Arc::clone(processor.session_manager.storage());
        let folder = asker.working_dir.clone();
        let service = Arc::new(WorkflowService::new(processor, folder));
        let id = asker.session_id.clone();
        let kind = blocking(&service, move |_| storage.session_kind(&id)).await;
        match kind.map_err(internal)?.map_err(internal)? {
            Some(SessionKind::Interactive | SessionKind::Scheduled) => Ok(service),
            Some(
                SessionKind::Subagent
                | SessionKind::Teammate
                | SessionKind::Skill
                | SessionKind::ScheduledRun
                | SessionKind::Workflow,
            )
            | None => Err(DeskError::NotAvailable),
        }
    }

    /// What a person calls the session of `asker`.
    async fn title_of(
        &self,
        asker: &Asker,
        service: &Arc<WorkflowService>,
    ) -> Result<String, DeskError> {
        let processor = self.processor.upgrade().ok_or(DeskError::NotAvailable)?;
        let storage = Arc::clone(processor.session_manager.storage());
        let id = asker.session_id.clone();
        let session = blocking(service, move |_| storage.get_session(&id)).await;
        let title = session.map_err(internal)?.map_err(internal)?;
        let title = title.map(|session| session.title).unwrap_or_default();
        Ok(if title.is_empty() {
            format!("untitled {}", short_session_id(&asker.session_id))
        } else {
            title
        })
    }

    /// Send a request to the app and wait for its reply, at most [`WAIT`].
    async fn ask<T>(
        &self,
        asker: &Asker,
        ask: impl FnOnce(Reply<T>) -> Ask,
    ) -> Result<T, DeskError> {
        let (reply, mut answer) = oneshot::channel();
        let withdraw = WithdrawOnDrop(Claim::default());
        let request = Request {
            asker: asker.clone(),
            claim: withdraw.0.clone(),
            ask: ask(reply),
        };
        let processor = self.processor.upgrade().ok_or(DeskError::NotAvailable)?;
        let sent = self.requests.send(request);
        sent.map_err(|_| DeskError::NotAvailable)?;
        processor.event_bus.publish(Event::WorkflowDeskCalled {
            session_id: asker.session_id.clone(),
        });
        let answer = match tokio::time::timeout(WAIT, &mut answer).await {
            Ok(answer) => answer,
            Err(_) if withdraw.0.take() => return Err(DeskError::TimedOut),
            // The app is carrying it out just now.
            Err(_) => answer.await,
        };
        answer.map_err(|_| DeskError::NotAvailable)?
    }
}

/// A failure that the agent can do nothing about.
fn internal(e: impl std::fmt::Display) -> DeskError {
    DeskError::Refused(e.to_string())
}

#[async_trait]
impl WorkflowDesk for AppDesk {
    async fn open_workflows(&self, asker: &Asker) -> Result<DeskView, DeskError> {
        let service = self.service_for(asker).await?;
        let sight = self.ask(asker, Ask::Look).await?;
        let view = blocking(&service, move |service| {
            let open = sight.open.into_iter();
            DeskView {
                open: open
                    .filter(|it| belongs_to(service, &it.file))
                    .map(|it| it.open)
                    .collect(),
                waiting_draft: sight.waiting_draft,
                agents: service.agent_names(),
            }
        });
        view.await.map_err(internal)
    }

    async fn draft(
        &self,
        asker: &Asker,
        name: &str,
        workflow: Workflow,
    ) -> Result<Vec<Issue>, DeskError> {
        let service = self.service_for(asker).await?;
        let name = name.to_string();
        let made = blocking(&service, move |it| new_draft(it, &name, &workflow));
        let draft = made.await.map_err(internal)??;
        let warnings = draft.document.issues().to_vec();
        self.ask(asker, |reply| Ask::Draft(draft, reply)).await?;
        Ok(warnings)
    }

    async fn propose(
        &self,
        asker: &Asker,
        name: &str,
        read: &str,
        changes: Vec<Change>,
    ) -> Result<Vec<Issue>, DeskError> {
        let service = self.service_for(asker).await?;
        let sight = self.ask(asker, Ask::Look).await?;
        let from = self.title_of(asker, &service).await?;
        let (name, read) = (name.to_string(), read.to_string());
        let session = asker.session_id.clone();
        let made = blocking(&service, move |it| {
            new_proposal(it, sight, name, &read, changes, session, from)
        });
        let proposal = made.await.map_err(internal)??;
        let warnings = proposal.checked.warnings.clone();
        self.ask(asker, |reply| Ask::Propose(proposal, reply))
            .await?;
        Ok(warnings)
    }
}

/// Whether the open `file` is one of the folder of `service`: it is found from
/// there, or it is where a new workflow of its name would be saved.
fn belongs_to(service: &WorkflowService, file: &WorkflowFile) -> bool {
    let is_new_there = || {
        let new = service.new_file(&file.name);
        new.is_ok_and(|new| one_spelling(&new.path) == one_spelling(&file.path))
    };
    service.finds_file(file).is_ok() || is_new_there()
}

/// Make the document of a draft, and check it as a run would.
pub(super) fn new_draft(
    service: &WorkflowService,
    name: &str,
    workflow: &Workflow,
) -> Result<NewDraft, DeskError> {
    let file = service.new_file(name).map_err(|e| {
        if path_of(service, name, true).is_some() {
            DeskError::NameUsed(name.to_string())
        } else {
            internal(e)
        }
    })?;
    let path = one_spelling(&file.path);
    let document = Document::draft(file, workflow, service.agent_names()).map_err(internal)?;
    if document.text().len() > MAX_TEXT {
        return Err(DeskError::TooLarge);
    }
    let errors: Vec<Issue> = document
        .issues()
        .iter()
        .filter(|issue| issue.severity == Severity::Error)
        .cloned()
        .collect();
    if !errors.is_empty() {
        return Err(DeskError::Invalid(errors));
    }
    let document = Box::new(document);
    Ok(NewDraft { document, path })
}

/// Make `changes` in the workflow `name` of `sight`, whose text must still be the one
/// with the revision `read`, and check the result as a run would.
fn new_proposal(
    service: &WorkflowService,
    sight: Sight,
    name: String,
    read: &str,
    changes: Vec<Change>,
    session: String,
    from: String,
) -> Result<NewProposal, DeskError> {
    let mut open = sight.open.into_iter();
    let found = open.find(|it| it.open.name == name && belongs_to(service, &it.file));
    let Some(Seen { file, agents, open }) = found else {
        return Err(DeskError::NotOpen(name));
    };
    if revision(&open.text) != read {
        return Err(DeskError::Outdated);
    }
    let checked = CheckedProposal::new(
        &file,
        &agents,
        &open.text,
        &open.issues,
        changes,
        session,
        from,
    )?;
    Ok(NewProposal {
        workflow: name,
        path: one_spelling(&file.path),
        made_for: open.text,
        checked: Box::new(checked),
    })
}

impl App {
    /// Give the agents of this app's sessions the tools that hand a workflow to the
    /// editor. Only the desktop app calls it, once, before any session has a turn.
    pub fn offer_workflow_drafting(&mut self) {
        let (requests, received) = mpsc::unbounded_channel();
        self.workflow_drafting.requests = Some(received);
        let desk = AppDesk {
            requests,
            processor: Arc::downgrade(&self.session_processor),
        };
        register_workflow_tools(&self.session_processor.tool_registry, Arc::new(desk));
    }

    /// Give the agents of this app's sessions the tool that looks at the windows the
    /// person shares. It is offered only while `DESK` is on. Only the desktop app calls
    /// it, once, before any session has a turn.
    pub fn offer_desk_look(&self) {
        let tool = Arc::new(codemason_agent::tool::desk_look::DeskLookTool);
        self.session_processor.tool_registry.register(tool);
    }

    /// Answer all requests of the tools that nobody has given up. It reads no file and
    /// checks no workflow. Called when no session and no workflow is entered.
    pub(super) fn answer_workflow_desk(&mut self) {
        while let Some(request) = self.next_desk_request() {
            let Request { asker, claim, ask } = request;
            if !claim.take() {
                continue;
            }
            let is_open = self.is_open_session(&asker.session_id);
            // INTENTIONAL: a call that is cancelled only now has nobody to tell.
            match ask {
                Ask::Look(reply) => {
                    let sight = is_open.then(|| self.look_at_workflows(&asker));
                    let _ = reply.send(sight.ok_or(DeskError::NotAvailable)); // INTENTIONAL: see above
                }
                Ask::Draft(draft, reply) => {
                    let taken = if is_open {
                        self.take_workflow_draft(asker, draft)
                    } else {
                        Err(DeskError::NotAvailable)
                    };
                    let _ = reply.send(taken); // INTENTIONAL: see above
                }
                Ask::Propose(proposal, reply) => {
                    let taken = if is_open {
                        self.take_workflow_proposal(asker, proposal)
                    } else {
                        Err(DeskError::NotAvailable)
                    };
                    let _ = reply.send(taken); // INTENTIONAL: see above
                }
            }
        }
    }

    /// Whether the housekeeping pass has a request to answer, or finds a proposal
    /// whose workflow was left.
    pub(super) fn workflow_drafting_pending(&self) -> bool {
        let requests = self.workflow_drafting.requests.as_ref();
        requests.is_some_and(|requests| !requests.is_empty())
            || self.first_left_workflow_proposal().is_some()
    }

    fn next_desk_request(&mut self) -> Option<Request> {
        self.workflow_drafting.requests.as_mut()?.try_recv().ok()
    }

    /// What is open in the main tab and in all windows, and what of `asker` waits.
    fn look_at_workflows(&self, asker: &Asker) -> Sight {
        let open = self.every_workflow().filter_map(|it| {
            let document = it.editor.document.as_ref()?;
            Some(Seen {
                file: document.file().clone(),
                agents: document.agents().to_vec(),
                open: OpenWorkflow {
                    name: document.file().name.clone(),
                    text: document.text().to_string(),
                    is_unsaved: it.editor.has_unsaved_changes(),
                    issues: document.issues().to_vec(),
                    proposal: document.proposal_state_for(&asker.session_id),
                },
            })
        });
        let mut waiting = self.workflow_drafting.waiting.iter();
        let own = waiting.find(|it| it.asker.session_id == asker.session_id);
        Sight {
            open: open.collect(),
            waiting_draft: own.map(|it| it.draft.document.file().name.clone()),
        }
    }

    /// Open the draft of `asker` in the main tab, or keep it until the person opens
    /// it. It takes the place of one that waits from the same session.
    ///
    /// # Errors
    ///
    /// When its name was used since the draft was checked; nothing has changed then.
    fn take_workflow_draft(&mut self, asker: Asker, draft: NewDraft) -> Result<(), DeskError> {
        let name = draft.document.file().name.clone();
        let id = asker.session_id.clone();
        let mut waiting = self.workflow_drafting.waiting.iter();
        let waits_elsewhere =
            waiting.any(|it| it.asker.session_id != id && it.draft.path == draft.path);
        if waits_elsewhere {
            return Err(DeskError::Refused(format!(
                "the name `{name}` is already used: a draft of that name waits in another \
                 session. Choose another name, or ask the person to open or discard that draft"
            )));
        }
        if self.is_draft_name_open(&draft) {
            return Err(DeskError::NameUsed(name));
        }
        if let Some(old) = self.remove_workflow_draft(|it| it.asker.session_id == id) {
            self.set_workflow_card(old.number, CardState::DraftReplaced);
        }
        let number = self.next_workflow_card();
        let state = if self.main_tab_takes_draft_of(&asker) {
            let NewDraft { document, path } = draft;
            self.with_main_workflow(|app| {
                app.workflow_editor
                    .adopt_draft(*document, path, Some(number));
            });
            CardState::DraftOpened
        } else {
            self.workflow_drafting.waiting.push(WaitingDraft {
                number,
                asker,
                draft,
            });
            CardState::DraftWaiting
        };
        self.add_workflow_card(&id, number, name, state);
        Ok(())
    }

    /// Have the changes of `asker` wait for the person in the open workflow. They take
    /// the place of those that wait there from the same session.
    ///
    /// # Errors
    ///
    /// When the workflow was closed or edited since the changes were checked, or
    /// changes of another session wait there. Nothing has changed then.
    fn take_workflow_proposal(
        &mut self,
        asker: Asker,
        proposal: NewProposal,
    ) -> Result<(), DeskError> {
        let NewProposal {
            workflow,
            path,
            made_for,
            mut checked,
        } = proposal;
        let Some(document) = self.open_workflow_document(&path) else {
            return Err(DeskError::NotOpen(workflow));
        };
        // The person can have typed while the changes were checked.
        if document.text() != made_for {
            return Err(DeskError::Outdated);
        }
        let old = document.proposal().map(|view| view.number);
        let old = old.and_then(|number| self.waiting_workflow_proposal(number));
        if let Some(at) = old {
            if self.workflow_drafting.proposals[at].session != asker.session_id {
                return Err(DeskError::OtherSession);
            }
            // The agent knows that, so it is not told.
            let replaced = self.workflow_drafting.proposals.remove(at);
            self.set_workflow_card(replaced.number, CardState::Ended);
        }
        let number = self.next_workflow_card();
        checked.view.number = number;
        if let Some(document) = self.open_workflow_document(&path) {
            document.propose(checked);
        }
        self.workflow_drafting.proposals.push(WaitingProposal {
            number,
            session: asker.session_id.clone(),
            workflow: workflow.clone(),
        });
        self.add_workflow_card(&asker.session_id, number, workflow, CardState::Proposed);
        Ok(())
    }

    /// The open workflow with this `file`, spelled as [`one_spelling`] does.
    fn open_workflow_document(&mut self, file: &Path) -> Option<&mut Document> {
        let mut editors = self.every_workflow_editor_mut();
        let editor = editors.find(|editor| editor.has_open(file))?;
        editor.document.as_mut()
    }

    /// The place of the proposal `number` among those that wait.
    fn waiting_workflow_proposal(&self, number: u64) -> Option<usize> {
        let mut waiting = self.workflow_drafting.proposals.iter();
        waiting.position(|it| it.number == number)
    }

    /// The place of the first proposal that waits although no open workflow has it any
    /// more.
    fn first_left_workflow_proposal(&self) -> Option<usize> {
        let mut waiting = self.workflow_drafting.proposals.iter();
        waiting.position(|proposal| {
            let mut all = self.every_workflow();
            !all.any(|it| it.editor.proposal_number() == Some(proposal.number))
        })
    }

    /// Settle the proposals whose workflow was left, however that was: closed, or
    /// another one was opened in its place.
    pub(super) fn end_left_workflow_proposals(&mut self) {
        while let Some(at) = self.first_left_workflow_proposal() {
            self.settle_workflow_proposal(at, CardState::Ended, |name| {
                format!("Your proposal for `{name}` ended without a decision.")
            });
        }
    }

    /// Remove the proposal at this place from those that wait, and have its agent hear
    /// what became of it.
    ///
    /// `decision` is that, in a sentence, made with the name of the workflow.
    fn settle_workflow_proposal(
        &mut self,
        at: usize,
        state: CardState,
        decision: impl FnOnce(&str) -> String,
    ) {
        let WaitingProposal {
            number,
            session,
            workflow,
        } = self.workflow_drafting.proposals.remove(at);
        self.set_workflow_card(number, state);
        let decision = decision(&workflow);
        self.workflow_drafting.decisions.push((session, decision));
    }

    /// Take what the person decided about the workflows of the agent of `session`
    /// since the last call, for the message that they send now.
    ///
    /// # Returns
    ///
    /// One marked line for each decision ([`note`]), or `None` without any. Each begins
    /// with a line break, because it follows what was typed.
    pub(super) fn take_workflow_decisions(&mut self, session: &str) -> Option<String> {
        self.end_left_workflow_proposals();
        let all = std::mem::take(&mut self.workflow_drafting.decisions);
        let (own, others) = all.into_iter().partition(|(of, _)| of == session);
        self.workflow_drafting.decisions = others;
        let lines: Vec<(String, String)> = own;
        let lines: String = lines
            .iter()
            .map(|(_, it)| format!("\n{}", note(it)))
            .collect();
        (!lines.is_empty()).then_some(lines)
    }

    /// Do `act`, which sends a message that nobody typed: the decisions wait for the
    /// next one that a person types.
    pub(super) fn without_workflow_decisions(&mut self, act: impl FnOnce(&mut Self)) {
        self.end_left_workflow_proposals();
        let decisions = std::mem::take(&mut self.workflow_drafting.decisions);
        act(self);
        self.workflow_drafting.decisions = decisions;
    }

    /// Forget what the agent of the session `id` has not heard, because its history is
    /// gone, and with it what that is about.
    pub(super) fn forget_workflow_decisions(&mut self, id: &str) {
        let decisions = &mut self.workflow_drafting.decisions;
        decisions.retain(|(session, _)| session != id);
    }

    /// Whether the changes that wait for the current workflow can be accepted now.
    /// Cheap enough for every frame: whether they still fit is only known when they
    /// are accepted.
    ///
    /// # Errors
    ///
    /// Why not, for a person: there are none, a dry run or a question is open, or a
    /// field is unfinished.
    pub fn workflow_proposal_can_be_accepted(&self) -> Result<(), String> {
        let editor = &self.workflow_editor;
        let document = editor.document.as_ref();
        let Some(document) = document.filter(|it| it.proposal().is_some()) else {
            return Err(NOTHING_PROPOSED.to_string());
        };
        if self.workflow_editor_blocked() || editor.shows_question() {
            return Err("Answer the question first".to_string());
        }
        if document.dry_run().is_some() {
            return Err("Close the dry run first".to_string());
        }
        document.can_save()
    }

    /// Make the changes that wait for the current workflow, all of them, as one undo
    /// step, because the person has accepted them. Nothing is saved. A name that is
    /// being typed is used first.
    ///
    /// When they cannot be made, [`crate::workflow_editor::ProposalView::error`] says
    /// why, and they go on waiting.
    ///
    /// # Arguments
    ///
    /// * `number` - that of the proposal that the person has read.
    ///
    /// # Returns
    ///
    /// Whether they were made. `false`, with nothing done, for any other number than
    /// that of the proposal that waits, and while
    /// [`Self::workflow_proposal_can_be_accepted`] says no.
    pub fn accept_workflow_proposal(&mut self, number: u64) -> bool {
        let Some(at) = self.shown_workflow_proposal(number) else {
            return false;
        };
        if self.workflow_proposal_can_be_accepted().is_err() {
            return false;
        }
        let editor = &mut self.workflow_editor;
        let accepted = editor.document.as_mut().map(Document::accept_proposal);
        if !matches!(accepted, Some(Ok(()))) {
            return false;
        }
        // That was about the text of before.
        editor.refused = None;
        self.settle_workflow_proposal(at, CardState::Accepted, |name| {
            format!("The person accepted your proposal for `{name}`.")
        });
        true
    }

    /// Let go of the changes that wait for the current workflow, because the person has
    /// refused them. The workflow stays as it is.
    ///
    /// # Arguments
    ///
    /// * `number` - that of the proposal that the person has read.
    ///
    /// # Returns
    ///
    /// Whether they were refused. `false`, with nothing done, for any other number than
    /// that of the proposal that waits.
    pub fn refuse_workflow_proposal(&mut self, number: u64) -> bool {
        let Some(at) = self.shown_workflow_proposal(number) else {
            return false;
        };
        if let Some(document) = &mut self.workflow_editor.document {
            document.settle_proposal(ProposalState::Refused);
        }
        self.settle_workflow_proposal(at, CardState::Refused, |name| {
            format!("The person refused your proposal for `{name}`.")
        });
        true
    }

    /// Have the canvas show the result of the changes that wait for the current
    /// workflow, or the workflow as it is. The result has what the person has edited
    /// since the changes came. If they no longer fit, the workflow is shown as it is, and
    /// [`crate::workflow_editor::ProposalView::outdated`] says why.
    ///
    /// # Arguments
    ///
    /// * `on` - whether to show the result.
    pub fn show_workflow_proposal_on_canvas(&mut self, on: bool) {
        if let Some(document) = &mut self.workflow_editor.document {
            document.show_proposal_on_canvas(on);
        }
    }

    /// The place among those that wait of the proposal `number`, if that is the one of
    /// the current workflow.
    fn shown_workflow_proposal(&self, number: u64) -> Option<usize> {
        let is_shown = self.workflow_editor.proposal_number() == Some(number);
        is_shown
            .then(|| self.waiting_workflow_proposal(number))
            .flatten()
    }

    /// Give the session `id`, if it is open, a card below its last message.
    ///
    /// Of more than [`SETTLED_WORKFLOW_CARDS_MAX`] that wait for nothing, the oldest go,
    /// but none whose workflow is open. Only here, so that no card moves when a person
    /// decides on one.
    fn add_workflow_card(&mut self, id: &str, number: u64, name: String, state: CardState) {
        let Some(view) = self.open_view_mut(id) else {
            return;
        };
        let anchor = view.messages.last().map(|message| message.id.clone());
        view.workflow_cards.push(WorkflowCard {
            number,
            name,
            anchor,
            state,
        });
        let cards = view.workflow_cards.iter();
        let settled = cards.filter(|card| !card.state.waits());
        let settled: Vec<u64> = settled.map(|card| card.number).collect();
        let excess = settled.len().saturating_sub(SETTLED_WORKFLOW_CARDS_MAX);
        let closed = settled
            .into_iter()
            .filter(|number| self.workflow_of_card(*number).is_none());
        let old: Vec<u64> = closed.take(excess).collect();
        if !old.is_empty()
            && let Some(view) = self.open_view_mut(id)
        {
            let cards = &mut view.workflow_cards;
            cards.retain(|card| !old.contains(&card.number));
        }
    }

    /// Say whether the person is typing the name of a new workflow in the main tab, which
    /// only the frontend sees. A draft does not open there meanwhile, but waits. Call it
    /// in every frame, once the tab is drawn.
    ///
    /// # Arguments
    ///
    /// * `is_typed` - whether the field has text, also what is only being composed.
    pub const fn note_workflow_name_typed(&mut self, is_typed: bool) {
        self.workflow_drafting.is_name_typed = is_typed;
    }

    /// Whether the draft of `asker` can open in the main tab without anything of the
    /// person giving way, and belongs to the project that is selected.
    fn main_tab_takes_draft_of(&self, asker: &Asker) -> bool {
        // A quit that goes on would have to ask about the draft.
        let asks_to_quit =
            self.quit_confirm_open || self.quit_workflows().is_some() || self.is_quit_waiting();
        let is_selected = self.selected_session() == Some(asker.session_id.as_str());
        self.main_workflow_is_empty()
            && !asks_to_quit
            && !self.workflow_drafting.is_name_typed
            // While another session is entered, the folder is not that of the tab.
            && !self.is_swapped_in()
            && (is_selected || self.branch_directory() == asker.working_dir)
    }

    /// Whether a workflow is open that has the file of `draft`, or that is found under
    /// its name from the same folder. No other file of that name can be: the
    /// project's was looked for, and so only one of the user is left.
    fn is_draft_name_open(&self, draft: &NewDraft) -> bool {
        let name = &draft.document.file().name;
        let is_of_user = |document: &Document| {
            document.file().scope == Scope::User && document.file().name == *name
        };
        self.every_workflow().any(|it| {
            it.editor.has_open(&draft.path) || it.editor.document.as_ref().is_some_and(is_of_user)
        })
    }

    /// The number of a new card. Drafts and proposals share the count.
    const fn next_workflow_card(&mut self) -> u64 {
        self.workflow_drafting.cards += 1;
        self.workflow_drafting.cards
    }

    fn remove_workflow_draft(
        &mut self,
        is_it: impl Fn(&WaitingDraft) -> bool,
    ) -> Option<WaitingDraft> {
        let waiting = &mut self.workflow_drafting.waiting;
        let at = waiting.iter().position(is_it)?;
        Some(waiting.remove(at))
    }

    /// Set the state of a card. Its session can be closed; then it has none.
    fn set_workflow_card(&mut self, number: u64, state: CardState) {
        let views = std::iter::once(&mut self.session).chain(self.background.iter_mut());
        let mut cards = views.flat_map(|view| view.workflow_cards.iter_mut());
        if let Some(card) = cards.find(|card| card.number == number) {
            card.state = state;
        }
    }

    /// Open a draft that waits in a window of its own, with the keyboard, because the
    /// person wants that. The window belongs to the session that drafted and its
    /// folder, whichever session is selected.
    ///
    /// When a workflow of that name was opened since, the draft goes on waiting, and
    /// [`App::status`] says why. When a file of that name was made since,
    /// [`WorkflowEditor::error`] says so in the window, and saving asks first.
    ///
    /// # Arguments
    ///
    /// * `number` - that of its card.
    ///
    /// # Returns
    ///
    /// Whether it was opened. `false`, with nothing done, for any number but that of a
    /// draft that waits, and while its session is closed.
    pub fn open_workflow_draft(&mut self, number: u64) -> bool {
        let mut waiting = self.workflow_drafting.waiting.iter();
        let Some(waits) = waiting.find(|it| it.number == number) else {
            return false;
        };
        let Some(session) = self
            .open_view(&waits.asker.session_id)
            .map(SessionOrigin::of)
        else {
            return false;
        };
        if self.is_draft_name_open(&waits.draft) {
            let name = &waits.draft.document.file().name;
            self.status = format!(
                "A workflow named `{name}` is open already. Close it first, or discard the draft."
            );
            return false;
        }
        let Some(WaitingDraft { asker, draft, .. }) =
            self.remove_workflow_draft(|it| it.number == number)
        else {
            return false;
        };
        let name = draft.document.file().name.clone();
        let mut editor = WorkflowEditor::default();
        editor.adopt_draft(*draft.document, draft.path, Some(number));
        editor.show();
        editor.asked_for = true;
        let id = self.add_workflow_window(session, asker.working_dir.clone(), editor);
        if let Some(entered) = self.enter_workflow(id) {
            self.check_new_name_again();
            self.exit_workflow(entered);
        }
        self.set_workflow_card(number, CardState::DraftOpened);
        let decision = format!("The person opened your draft `{name}`.");
        let decisions = &mut self.workflow_drafting.decisions;
        decisions.push((asker.session_id, decision));
        true
    }

    /// Drop a draft that waits, because the person does not want it.
    ///
    /// # Arguments
    ///
    /// * `number` - that of its card.
    ///
    /// # Returns
    ///
    /// Whether it was dropped. `false`, with nothing done, for any number but that of
    /// a draft that waits.
    pub fn discard_workflow_draft(&mut self, number: u64) -> bool {
        let Some(WaitingDraft { asker, draft, .. }) =
            self.remove_workflow_draft(|it| it.number == number)
        else {
            return false;
        };
        self.set_workflow_card(number, CardState::DraftDiscarded);
        let name = &draft.document.file().name;
        let decision = format!("The person discarded your draft `{name}`.");
        let decisions = &mut self.workflow_drafting.decisions;
        decisions.push((asker.session_id, decision));
        true
    }

    /// How the workflow that a card is about is open now. Cheap enough for every frame.
    ///
    /// # Arguments
    ///
    /// * `number` - that of the card.
    #[must_use]
    pub fn card_workflow(&self, number: u64) -> CardWorkflow {
        let mut all = self.every_workflow();
        let found = all.find(|it| it.editor.is_of_card(number));
        match found.and_then(|it| it.editor.document.as_ref()) {
            None => CardWorkflow::Closed,
            Some(document) if document.saved_text().is_none() => CardWorkflow::NeverSaved,
            Some(_) => CardWorkflow::Saved,
        }
    }

    /// Bring what the card is about to the front, with the keyboard: the draft, or the
    /// workflow with the proposal that waits. Does nothing when that is not open: the
    /// draft still waits, or the workflow was closed.
    ///
    /// # Arguments
    ///
    /// * `number` - that of the card.
    pub fn show_workflow_card(&mut self, number: u64) {
        match self.workflow_of_card(number) {
            Some((id, true)) => {
                self.bring_workflow_to_front(id, crate::workflow_pane::WorkflowSide::Edit);
            }
            Some((_, false)) => self.with_main_workflow(Self::open_workflow_editor),
            None => {}
        }
    }

    /// Drop the draft and the proposals of a session that is deleted, and what its
    /// agent has not heard. The workflows stay as they are.
    pub(super) fn drop_workflow_drafting_of(&mut self, session: &str) {
        self.remove_workflow_draft(|it| it.asker.session_id == session);
        let drafting = &mut self.workflow_drafting;
        drafting.decisions.retain(|(of, _)| of != session);
        let (dropped, kept) = std::mem::take(&mut drafting.proposals)
            .into_iter()
            .partition(|it| it.session == session);
        drafting.proposals = kept;
        let dropped: Vec<WaitingProposal> = dropped;
        for editor in self.every_workflow_editor_mut() {
            let number = editor.proposal_number();
            if dropped.iter().any(|it| Some(it.number) == number)
                && let Some(document) = &mut editor.document
            {
                document.settle_proposal(ProposalState::Ended);
            }
        }
    }

    /// Give the current session, whose view is new, the cards of what still waits: its
    /// draft and its proposals, in the order in which they came.
    pub(super) fn show_waiting_workflows_again(&mut self) {
        let Some(id) = self.session.session_id.clone() else {
            return;
        };
        self.end_left_workflow_proposals();
        let WorkflowDrafting {
            waiting, proposals, ..
        } = &self.workflow_drafting;
        let drafts = waiting.iter().filter(|it| it.asker.session_id == id);
        let drafts = drafts.map(|it| {
            let name = it.draft.document.file().name.clone();
            (it.number, name, CardState::DraftWaiting)
        });
        let proposals = proposals.iter().filter(|it| it.session == id);
        let proposals = proposals.map(|it| (it.number, it.workflow.clone(), CardState::Proposed));
        let mut cards: Vec<_> = drafts.chain(proposals).collect();
        cards.sort_unstable_by_key(|(number, ..)| *number);
        for (number, name, state) in cards {
            self.add_workflow_card(&id, number, name, state);
        }
    }
}

impl SessionView {
    /// Drop the cards that say only what has been. One that waits stays, because the
    /// person can decide nowhere else about a draft.
    pub(super) fn drop_settled_workflow_cards(&mut self) {
        self.workflow_cards.retain(|card| card.state.waits());
    }
}
