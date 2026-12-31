//! The requests of turns that are not stored yet, for `/cost`.
//!
//! They belong to the app and not to the view of a session, since a session can
//! be opened while its turn runs. Dependencies: `codemason_types::cost`.

use codemason_types::cost::RequestCost;

/// Unstored turns kept for one session: the running one, and the one before it,
/// which can still be on its way to the database.
const TURNS_PER_SESSION: usize = 2;

/// Sessions with unstored turns. More than that do not run at the same time.
const SESSIONS: usize = 64;

/// The requests of one turn that have ended.
#[derive(Debug)]
struct UnstoredTurn {
    session_id: String,
    /// The turn, which is also the id of its stored row.
    run_id: String,
    requests: Vec<RequestCost>,
}

/// The turns that are not stored yet, of every session, collected from
/// `Event::RequestCosted`.
#[derive(Debug, Default)]
pub(super) struct UnstoredCosts {
    /// The turn whose last request is newest comes last.
    turns: Vec<UnstoredTurn>,
}

impl UnstoredCosts {
    /// Adds a request that has ended. When its turn is new, the turns that
    /// `is_stored` knows by their run id are dropped, and after that the ones
    /// that were silent for longest while there are too many.
    pub(super) fn record(
        &mut self,
        session_id: &str,
        run_id: &str,
        cost: &RequestCost,
        is_stored: impl Fn(&str) -> bool,
    ) {
        let known = |turn: &UnstoredTurn| turn.run_id == run_id && turn.session_id == session_id;
        let mut turn = match self.turns.iter().position(known) {
            Some(index) => self.turns.remove(index),
            None => {
                self.turns.retain(|turn| !is_stored(&turn.run_id));
                self.make_room(session_id);
                UnstoredTurn {
                    session_id: session_id.to_string(),
                    run_id: run_id.to_string(),
                    requests: Vec::new(),
                }
            }
        };
        turn.requests.push(cost.clone());
        self.turns.push(turn);
    }

    /// The run id and the requests of each turn of `session_id`.
    pub(super) fn of_session(
        &self,
        session_id: &str,
    ) -> impl Iterator<Item = (&str, &[RequestCost])> {
        self.turns
            .iter()
            .filter(move |turn| turn.session_id == session_id)
            .map(|turn| (turn.run_id.as_str(), turn.requests.as_slice()))
    }

    /// Drops what is over the bounds when `session_id` gets one more turn.
    fn make_room(&mut self, session_id: &str) {
        let of_session = |turn: &UnstoredTurn| turn.session_id == session_id;
        let held = self.turns.iter().filter(|turn| of_session(turn)).count();
        if held >= TURNS_PER_SESSION {
            if let Some(oldest) = self.turns.iter().position(of_session) {
                self.turns.remove(oldest);
            }
            return;
        }
        // The last turn of each session, so the first of them is the session
        // that was silent for longest.
        let last_turns: Vec<&UnstoredTurn> = self
            .turns
            .iter()
            .enumerate()
            .filter(|(index, turn)| {
                let mut later = self.turns.iter().skip(index + 1);
                !later.any(|other| other.session_id == turn.session_id)
            })
            .map(|(_, turn)| turn)
            .collect();
        if held == 0 && last_turns.len() >= SESSIONS {
            let silent = last_turns.first().map(|turn| turn.session_id.clone());
            self.turns
                .retain(|turn| Some(&turn.session_id) != silent.as_ref());
        }
    }
}
