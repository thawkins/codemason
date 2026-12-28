//! Workflows that an agent hands to the editor ([`WorkflowDesk`]).
//!
//! An agent's tool runs outside the thread that owns the [`App`]. The app's desk
//! looks files up and checks the draft in the tool's task, sends a [`Request`], and
//! publishes [`Event::WorkflowDeskCalled`], which wakes the app also when its window
//! is idle or minimized. [`App::answer_workflow_desk`] then only compares and adopts.
//! A request is carried out only by who claims it ([`Claim`]), so one that the tool
//! has given up is not carried out later.
//!
//! A draft opens in an empty main tab, unsaved, or waits until the person opens it in
//! a window. Whenever it is in doubt it waits. Nothing here saves, runs or asks
//! anything, takes the keyboard or brings a tab to the front, except the functions
//! for a person's press on a [`WorkflowCard`].
//!
//! Dependencies: `codemason_agent::workflow::desk` (the interface of the tools),
//! `workflow_editor.rs` and `workflow_windows.rs`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use codemason_agent::event::Event;
use codemason_agent::session::processor::SessionProcessor;
use codemason_agent::tool::workflow_draft::register_workflow_tools;
use codemason_agent::workflow::desk::{
    Asker, DeskError, DeskView, MAX_TEXT, OpenWorkflow, WorkflowDesk,
};
use codemason_agent::workflow::{Scope, WorkflowFile, WorkflowService};
use codemason_storage::SessionKind;
use codemason_workflow::{Change, Issue, Severity, Workflow};
use tokio::sync::{mpsc, oneshot};

use super::App;
use super::session_origin::SessionOrigin;
use super::session_view::SessionView;
use super::workflow_editor::{WorkflowEditor, one_spelling, path_of};
use super::workflow_pane::blocking;
use crate::workflow_editor::Document;

/// How long a tool waits for the app.
const WAIT: Duration = Duration::from_secs(10);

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

impl CardState {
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
    /// How many cards there were, which is the number of the last one.
    cards: u64,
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

/// A checked draft, ready to be opened.
#[derive(Debug)]
struct NewDraft {
    document: Box<Document>,
    /// Its file as [`one_spelling`] writes it.
    path: PathBuf,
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
}

type Reply<T> = oneshot::Sender<Result<T, DeskError>>;

/// What is open in the app, of whichever project.
#[derive(Debug)]
struct Sight {
    open: Vec<(WorkflowFile, OpenWorkflow)>,
    /// The name of the draft of the asker's session that waits.
    waiting_draft: Option<String>,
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
                    .filter(|(file, _)| belongs_to(service, file))
                    .map(|(_, open)| open)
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
        _asker: &Asker,
        _name: &str,
        _revision: &str,
        _changes: Vec<Change>,
    ) -> Result<Vec<Issue>, DeskError> {
        let why = "changes to an open workflow cannot be proposed yet";
        Err(DeskError::Refused(why.to_string()))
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
fn new_draft(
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
            }
        }
    }

    fn next_desk_request(&mut self) -> Option<Request> {
        self.workflow_drafting.requests.as_mut()?.try_recv().ok()
    }

    /// What is open in the main tab and in all windows, and what of `asker` waits.
    fn look_at_workflows(&self, asker: &Asker) -> Sight {
        let open = self.every_workflow().filter_map(|it| {
            let document = it.editor.document.as_ref()?;
            let seen = OpenWorkflow {
                name: document.file().name.clone(),
                text: document.text().to_string(),
                is_unsaved: it.editor.has_unsaved_changes(),
                issues: document.issues().to_vec(),
                proposal: None,
            };
            Some((document.file().clone(), seen))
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
        if waits_elsewhere || self.is_draft_name_open(&draft) {
            return Err(DeskError::NameUsed(name));
        }
        if let Some(old) = self.remove_workflow_draft(|it| it.asker.session_id == id) {
            self.set_workflow_card(old.number, CardState::DraftReplaced);
        }
        let number = self.next_workflow_card();
        let state = if self.main_tab_takes_draft_of(&asker) {
            let NewDraft { document, path } = draft;
            self.with_main_workflow(|app| {
                app.workflow_editor.adopt_draft(*document, path, number);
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
        if let Some(view) = self.open_view_mut(&id) {
            let anchor = view.messages.last().map(|message| message.id.clone());
            view.workflow_cards.push(WorkflowCard {
                number,
                name,
                anchor,
                state,
            });
        }
        Ok(())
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
        let mut editor = WorkflowEditor::default();
        editor.adopt_draft(*draft.document, draft.path, number);
        editor.show();
        editor.asked_for = true;
        let id = self.add_workflow_window(session, asker.working_dir, editor);
        if let Some(entered) = self.enter_workflow(id) {
            self.check_new_name_again();
            self.exit_workflow(entered);
        }
        self.set_workflow_card(number, CardState::DraftOpened);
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
        let is_dropped = self
            .remove_workflow_draft(|it| it.number == number)
            .is_some();
        if is_dropped {
            self.set_workflow_card(number, CardState::DraftDiscarded);
        }
        is_dropped
    }

    /// Bring what the card is about to the front, with the keyboard. Does nothing when
    /// that is not open: it still waits, or was closed.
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

    /// Drop the draft of a session that is deleted.
    pub(super) fn drop_workflow_draft_of(&mut self, session: &str) {
        self.remove_workflow_draft(|it| it.asker.session_id == session);
    }

    /// Give the current session, whose view is new, the card of its draft that waits.
    pub(super) fn show_waiting_draft_again(&mut self) {
        let Some(id) = self.session.session_id.as_deref() else {
            return;
        };
        let mut waiting = self.workflow_drafting.waiting.iter();
        if let Some(waits) = waiting.find(|it| it.asker.session_id == id) {
            self.session.workflow_cards.push(WorkflowCard {
                number: waits.number,
                name: waits.draft.document.file().name.clone(),
                anchor: self.session.messages.last().map(|it| it.id.clone()),
                state: CardState::DraftWaiting,
            });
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
