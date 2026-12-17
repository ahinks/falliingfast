//! Up to three assistants: which one a request goes to, their queues, the
//! automatic close of extra assistants and per-assistant modes. Pure Rust,
//! no Qt; the caller passes the time in (seconds on a monotonic clock).
//!
//! The rules are Airglide's `WorkerCoordinator` (MIT, see
//! THIRD_PARTY_NOTICES.md), rebuilt here; the spec's "The coordinator"
//! section lists them.

use std::collections::VecDeque;

use freefall_client_core::protocol::Mode;

use crate::cue;

/// The first assistant and at most two extra ones.
pub const MAX_ASSISTANTS: usize = 3;
/// Requests waiting on one busy assistant.
pub const MAX_QUEUED: usize = 3;
/// An extra assistant closes this long after it completes, counted while
/// nothing holds it open.
pub const AUTO_CLOSE_S: f64 = 5.0;
pub const QUEUE_FULL: &str = "Already 3 requests waiting. Wait or say stop.";
pub const ALL_BUSY: &str = "Three assistants are already working. Wait for one to finish or stop one.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistantState {
    Idle,
    Queued,
    Running,
    WaitingForApproval,
    WaitingForInput,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssistantId(pub u8);

/// Where a request goes.
#[derive(Debug, PartialEq, Eq)]
pub enum Route {
    /// Run the request on this existing assistant now.
    Run(AssistantId, String),
    /// The assistant is busy; the request waits at this position (from 1).
    Queue(AssistantId, usize),
    /// A hearing check while busy: the app answers it, the brain never sees it.
    AnswerHearing(AssistantId),
    /// A parallel request on a new assistant, or on a reused extra one that
    /// starts over (fresh session, earlier history gone). Cue removed.
    Open(AssistantId, String),
    /// Nothing runs; show and speak this copy.
    Refuse(&'static str),
}

/// What a mode switch means for the assistant's brain session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModeChange {
    /// Idle: reopen its session in the new mode now.
    Reopen,
    /// Busy: the task keeps its mode; requests from now on use the new one.
    AfterTask,
    Unchanged,
}

struct Waiting {
    request: String,
    /// The mode chosen when it was queued; it runs in that mode.
    mode: Mode,
}

/// Seconds left before an extra assistant closes; counts down from `since`
/// while nothing holds the assistant, paused (`since` is None) while held.
struct Countdown {
    left: f64,
    since: Option<f64>,
}

pub struct Assistant {
    id: AssistantId,
    state: AssistantState,
    /// The mode its brain session must have now.
    mode: Mode,
    /// The mode switch's choice, for requests from now on.
    wanted: Mode,
    queue: VecDeque<Waiting>,
    hovered: bool,
    draft: bool,
    showing: bool,
    last_used: f64,
    close: Option<Countdown>,
}

impl Assistant {
    fn new(id: AssistantId, mode: Mode, now: f64) -> Assistant {
        Assistant {
            id,
            state: AssistantState::Idle,
            mode,
            wanted: mode,
            queue: VecDeque::new(),
            hovered: false,
            draft: false,
            showing: false,
            last_used: now,
            close: None,
        }
    }

    pub fn id(&self) -> AssistantId {
        self.id
    }
    pub fn state(&self) -> AssistantState {
        self.state
    }
    /// The mode its brain session must have now. After `finished` hands over
    /// a queued request, compare with the session and reopen it if they
    /// differ before sending the request.
    pub fn mode(&self) -> Mode {
        self.mode
    }
    pub fn queued(&self) -> usize {
        self.queue.len()
    }

    fn is_busy(&self) -> bool {
        matches!(
            self.state,
            AssistantState::Queued
                | AssistantState::Running
                | AssistantState::WaitingForApproval
                | AssistantState::WaitingForInput
        )
    }

    /// Something the person is looking at or working on keeps it open.
    fn is_held(&self) -> bool {
        self.hovered || self.draft || self.showing
    }

    /// May take an unrelated parallel request (spec rule 5).
    fn is_free(&self) -> bool {
        !self.is_busy() && self.queue.is_empty() && !self.is_held()
    }

    fn start(&mut self, now: f64) {
        self.state = AssistantState::Running;
        self.last_used = now;
        self.close = None;
    }

    /// The task is over: the mode switch's choice applies, and an extra
    /// assistant starts its close countdown (paused while held).
    fn end(&mut self, state: AssistantState, closes: bool, now: f64) {
        self.state = state;
        self.mode = self.wanted;
        self.last_used = now;
        if closes {
            self.close = Some(Countdown {
                left: AUTO_CLOSE_S,
                since: (!self.is_held()).then_some(now),
            });
        }
    }

    fn close_at(&self) -> Option<f64> {
        let countdown = self.close.as_ref()?;
        countdown.since.map(|since| since + countdown.left)
    }
}

pub struct Coordinator {
    /// The first assistant is always at index 0 and never removed.
    assistants: Vec<Assistant>,
    selected: AssistantId,
    /// The mode of the next assistant opened.
    next_mode: Mode,
}

impl Coordinator {
    pub fn new(mode: Mode) -> Coordinator {
        let first = AssistantId(0);
        Coordinator {
            assistants: vec![Assistant::new(first, mode, 0.0)],
            selected: first,
            next_mode: mode,
        }
    }

    pub fn assistants(&self) -> &[Assistant] {
        &self.assistants
    }

    pub fn assistant(&self, id: AssistantId) -> Option<&Assistant> {
        self.assistants.iter().find(|a| a.id == id)
    }

    fn assistant_mut(&mut self, id: AssistantId) -> Option<&mut Assistant> {
        self.assistants.iter_mut().find(|a| a.id == id)
    }

    /// The assistant a request without a target or cue goes to.
    pub fn selected(&self) -> AssistantId {
        self.selected
    }

    pub fn route(&mut self, input: &str, target: Option<AssistantId>, now: f64) -> Route {
        let (parallel, request) = cue::split(input);
        let targeted = target.and_then(|id| self.assistants.iter().position(|a| a.id == id));
        if parallel && targeted.is_none() {
            return self.open(request, now);
        }
        let at = targeted
            .or_else(|| self.assistants.iter().position(|a| a.id == self.selected))
            .unwrap_or(0);
        let a = &mut self.assistants[at];
        self.selected = a.id;
        // Answered at once, also in a busy assistant's card; it never queues.
        if a.is_busy() && cue::is_hearing_check(&request) {
            return Route::AnswerHearing(a.id);
        }
        run_or_queue(a, request, now)
    }

    /// A new assistant while fewer than three are open, else the free extra
    /// one used longest ago, starting over in the switch's mode.
    fn open(&mut self, request: String, now: f64) -> Route {
        let mode = self.next_mode;
        // Ids are 0, 1 and 2, so one is unused exactly while fewer than three are open.
        let unused = (0..MAX_ASSISTANTS as u8)
            .map(AssistantId)
            .find(|&id| self.assistant(id).is_none());
        let id = if let Some(id) = unused {
            self.assistants.push(Assistant::new(id, mode, now));
            id
        } else {
            let oldest_free = self.assistants[1..]
                .iter_mut()
                .filter(|a| a.is_free())
                .min_by(|a, b| a.last_used.total_cmp(&b.last_used));
            let Some(a) = oldest_free else {
                return Route::Refuse(ALL_BUSY);
            };
            a.mode = mode;
            a.wanted = mode;
            a.id
        };
        if let Some(a) = self.assistant_mut(id) {
            a.start(now);
        }
        self.selected = id;
        Route::Open(id, request)
    }

    /// The assistant's task ended. Returns its next queued request, which is
    /// now running; None if nothing waits (or it was not busy).
    pub fn finished(&mut self, id: AssistantId, now: f64) -> Option<String> {
        self.end_task(id, AssistantState::Completed, now)
    }

    /// The assistant's task ended with an error, or its session was lost.
    /// Like `finished`, but with nothing queued it shows Failed.
    pub fn failed(&mut self, id: AssistantId, now: f64) -> Option<String> {
        self.end_task(id, AssistantState::Failed, now)
    }

    fn end_task(&mut self, id: AssistantId, state: AssistantState, now: f64) -> Option<String> {
        let first = self.assistants[0].id == id;
        let a = self.assistant_mut(id).filter(|a| a.is_busy())?;
        if let Some(next) = a.queue.pop_front() {
            a.mode = next.mode;
            a.start(now);
            return Some(next.request);
        }
        a.end(state, !first, now);
        None
    }

    /// What a running task is doing now, as its session reports it: Running,
    /// WaitingForApproval (a confirm pill is up) or WaitingForInput. Only
    /// while the assistant is busy, so a late report cannot revive a task
    /// that ended or was stopped; other states come from `finished`,
    /// `failed` and `stop`.
    pub fn set_state(&mut self, id: AssistantId, state: AssistantState) {
        let in_task = matches!(
            state,
            AssistantState::Running | AssistantState::WaitingForApproval | AssistantState::WaitingForInput
        );
        if let Some(a) = self.assistant_mut(id).filter(|a| in_task && a.is_busy()) {
            a.state = state;
        }
    }

    /// Cancels the assistant's task (the caller tells its session) and
    /// clears its queue. A stopped extra assistant closes like a completed one.
    pub fn stop(&mut self, id: AssistantId, now: f64) {
        let first = self.assistants[0].id == id;
        let Some(a) = self.assistant_mut(id) else { return };
        a.queue.clear();
        if a.is_busy() {
            a.end(AssistantState::Cancelled, !first, now);
        }
    }

    /// The × on an extra assistant's card: it closes now, busy or not, with
    /// its queue (the caller stops its session). The first one never closes;
    /// false then, and for an id that is not open.
    pub fn close(&mut self, id: AssistantId) -> bool {
        if self.assistants[0].id == id || self.assistant(id).is_none() {
            return false;
        }
        self.assistants.retain(|a| a.id != id);
        if self.selected == id {
            self.selected = self.assistants[0].id;
        }
        true
    }

    /// Extra assistants whose close time has come; they are removed.
    pub fn tick(&mut self, now: f64) -> Vec<AssistantId> {
        let due: Vec<AssistantId> = self.assistants[1..]
            .iter()
            .filter(|a| a.close_at().is_some_and(|at| at <= now))
            .map(|a| a.id)
            .collect();
        self.assistants.retain(|a| !due.contains(&a.id));
        if due.contains(&self.selected) {
            self.selected = self.assistants[0].id;
        }
        due
    }

    /// When `tick` next has something to close, so the caller can arm one
    /// timer instead of polling. None while no countdown runs.
    pub fn next_close_at(&self) -> Option<f64> {
        self.assistants
            .iter()
            .filter_map(Assistant::close_at)
            .min_by(f64::total_cmp)
    }

    /// The pointer is over the assistant's card.
    pub fn set_hovered(&mut self, id: AssistantId, on: bool, now: f64) {
        self.hold(id, now, |a| a.hovered = on);
    }

    /// The assistant's field holds unsent text.
    pub fn set_draft(&mut self, id: AssistantId, on: bool, now: f64) {
        self.hold(id, now, |a| a.draft = on);
    }

    /// The assistant shows something outside its card (a point or drawing).
    pub fn set_showing(&mut self, id: AssistantId, on: bool, now: f64) {
        self.hold(id, now, |a| a.showing = on);
    }

    /// Applies a change to what holds the assistant open, then pauses or
    /// resumes its close countdown to match.
    fn hold(&mut self, id: AssistantId, now: f64, change: impl FnOnce(&mut Assistant)) {
        let Some(a) = self.assistant_mut(id) else { return };
        change(a);
        let held = a.is_held();
        let Some(countdown) = a.close.as_mut() else { return };
        match (held, countdown.since) {
            (true, Some(since)) => {
                countdown.left -= (now - since).max(0.0);
                countdown.since = None;
            }
            (false, None) => countdown.since = Some(now),
            _ => {}
        }
    }

    /// The popover's mode switch for this assistant; assistants opened next
    /// get the same mode. Words never change the mode.
    pub fn set_mode(&mut self, id: AssistantId, mode: Mode) -> ModeChange {
        self.next_mode = mode;
        let Some(a) = self.assistant_mut(id) else {
            return ModeChange::Unchanged;
        };
        if a.wanted == mode {
            return ModeChange::Unchanged;
        }
        a.wanted = mode;
        if !a.is_busy() {
            a.mode = mode;
            ModeChange::Reopen
        } else if a.mode != mode {
            ModeChange::AfterTask
        } else {
            ModeChange::Unchanged
        }
    }
}

/// Rules 1 to 3: a free assistant runs the request, a busy one queues it.
fn run_or_queue(a: &mut Assistant, request: String, now: f64) -> Route {
    if !a.is_busy() {
        a.start(now);
        return Route::Run(a.id, request);
    }
    if a.queue.len() >= MAX_QUEUED {
        return Route::Refuse(QUEUE_FULL);
    }
    a.queue.push_back(Waiting {
        request,
        mode: a.wanted,
    });
    Route::Queue(a.id, a.queue.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: AssistantId = AssistantId(0);
    const SECOND: AssistantId = AssistantId(1);
    const THIRD: AssistantId = AssistantId(2);

    fn coordinator() -> Coordinator {
        Coordinator::new(Mode::DryRun)
    }

    fn run(text: &str) -> Route {
        Route::Run(FIRST, text.to_string())
    }

    fn state(c: &Coordinator, id: AssistantId) -> AssistantState {
        c.assistant(id).expect("open").state()
    }

    fn queued(c: &Coordinator, id: AssistantId) -> usize {
        c.assistant(id).expect("open").queued()
    }

    fn ids(c: &Coordinator) -> Vec<AssistantId> {
        c.assistants().iter().map(Assistant::id).collect()
    }

    /// Three assistants open; the extras finished at 3 (third) and 4 (second).
    fn three_with_free_extras() -> Coordinator {
        let mut c = coordinator();
        assert_eq!(c.route("a", None, 0.0), run("a"));
        assert_eq!(c.route("meanwhile b", None, 1.0), Route::Open(SECOND, "b".into()));
        assert_eq!(c.route("meanwhile c", None, 2.0), Route::Open(THIRD, "c".into()));
        assert_eq!(c.finished(THIRD, 3.0), None);
        assert_eq!(c.finished(SECOND, 4.0), None);
        c
    }

    #[test]
    fn starts_with_the_first_assistant_selected_and_idle() {
        let c = coordinator();
        assert_eq!(ids(&c), [FIRST]);
        assert_eq!(c.selected(), FIRST);
        assert_eq!(state(&c, FIRST), AssistantState::Idle);
        assert_eq!(c.next_close_at(), None);
    }

    #[test]
    fn targeted_request_goes_to_that_assistant() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("also b", None, 1.0);
        assert_eq!(c.route("c", Some(FIRST), 2.0), Route::Queue(FIRST, 1));
        assert_eq!(c.selected(), FIRST);
        c.finished(SECOND, 3.0);
        assert_eq!(c.route("d", Some(SECOND), 3.5), Route::Run(SECOND, "d".into()));
        assert_eq!(c.selected(), SECOND);
        // A closed or unknown target falls back to the selected assistant.
        assert_eq!(c.route("e", Some(THIRD), 4.0), Route::Queue(SECOND, 1));
    }

    #[test]
    fn free_selected_runs_there() {
        let mut c = coordinator();
        assert_eq!(c.route("  open Mail ", None, 0.0), run("open Mail"));
        assert_eq!(state(&c, FIRST), AssistantState::Running);
        assert_eq!(c.finished(FIRST, 1.0), None);
        assert_eq!(state(&c, FIRST), AssistantState::Completed);
        assert_eq!(c.route("open Notes", None, 2.0), run("open Notes"));
    }

    #[test]
    fn busy_selected_queues_with_position() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        assert_eq!(c.route("b", None, 1.0), Route::Queue(FIRST, 1));
        assert_eq!(c.route("c", None, 2.0), Route::Queue(FIRST, 2));
        assert_eq!(c.finished(FIRST, 3.0).as_deref(), Some("b"));
        assert_eq!(state(&c, FIRST), AssistantState::Running);
        assert_eq!(c.finished(FIRST, 4.0).as_deref(), Some("c"));
        assert_eq!(c.finished(FIRST, 5.0), None);
        assert_eq!(state(&c, FIRST), AssistantState::Completed);
    }

    #[test]
    fn fourth_waiting_is_refused_with_exact_copy() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        for (i, text) in ["b", "c", "d"].into_iter().enumerate() {
            assert_eq!(c.route(text, None, 1.0), Route::Queue(FIRST, i + 1));
        }
        assert_eq!(
            c.route("e", None, 2.0),
            Route::Refuse("Already 3 requests waiting. Wait or say stop.")
        );
        assert_eq!(c.route("e", Some(FIRST), 2.0), Route::Refuse(QUEUE_FULL));
        assert_eq!(queued(&c, FIRST), 3);
    }

    #[test]
    fn hearing_check_is_answered_while_busy() {
        let mut c = coordinator();
        assert_eq!(
            c.route("Can you hear me?", None, 0.0),
            run("Can you hear me?"),
            "free: the brain answers"
        );
        c.finished(FIRST, 1.0);
        c.route("a", None, 2.0);
        assert_eq!(c.route("Can you hear me?", None, 3.0), Route::AnswerHearing(FIRST));
        assert_eq!(queued(&c, FIRST), 0);
        assert_eq!(state(&c, FIRST), AssistantState::Running);
    }

    #[test]
    fn meanwhile_opens_a_second_assistant_and_strips_the_cue() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        assert_eq!(
            c.route("Meanwhile, open Notes too", None, 1.0),
            Route::Open(SECOND, "open Notes".into())
        );
        assert_eq!(ids(&c), [FIRST, SECOND]);
        assert_eq!(c.selected(), SECOND);
        assert_eq!(state(&c, SECOND), AssistantState::Running);
        assert_eq!(state(&c, FIRST), AssistantState::Running);
        assert_eq!(c.assistant(SECOND).expect("open").mode(), Mode::DryRun);
    }

    #[test]
    fn fourth_parallel_reuses_the_oldest_free_extra() {
        let mut c = three_with_free_extras();
        c.set_mode(FIRST, Mode::Guide);
        // The third finished first, so it was used longest ago.
        assert_eq!(c.route("also d", None, 4.5), Route::Open(THIRD, "d".into()));
        assert_eq!(ids(&c), [FIRST, SECOND, THIRD]);
        assert_eq!(c.selected(), THIRD);
        let third = c.assistant(THIRD).expect("open");
        assert_eq!((third.state(), third.mode()), (AssistantState::Running, Mode::Guide));
        assert_eq!(c.route("also e", None, 4.6), Route::Open(SECOND, "e".into()));
    }

    #[test]
    fn no_free_extra_refuses_with_exact_copy() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("meanwhile b", None, 1.0);
        c.route("meanwhile c", None, 2.0);
        assert_eq!(
            c.route("meanwhile d", None, 3.0),
            Route::Refuse("Three assistants are already working. Wait for one to finish or stop one.")
        );
        // An extra with a queue is not free either.
        c.route("x", Some(THIRD), 3.0);
        c.finished(THIRD, 4.0);
        assert_eq!(queued(&c, THIRD), 0);
        assert_eq!(c.route("meanwhile d", None, 5.0), Route::Refuse(ALL_BUSY));
        assert_eq!(ids(&c), [FIRST, SECOND, THIRD]);
    }

    #[test]
    fn hovered_or_drafting_or_showing_is_not_free() {
        type Hold = fn(&mut Coordinator, AssistantId, bool, f64);
        let holds: [Hold; 3] = [
            Coordinator::set_hovered,
            Coordinator::set_draft,
            Coordinator::set_showing,
        ];
        for hold in holds {
            let mut c = three_with_free_extras();
            hold(&mut c, SECOND, true, 4.0);
            hold(&mut c, THIRD, true, 4.0);
            assert_eq!(c.route("meanwhile d", None, 4.5), Route::Refuse(ALL_BUSY));
            hold(&mut c, SECOND, false, 4.6);
            assert_eq!(c.route("meanwhile d", None, 4.7), Route::Open(SECOND, "d".into()));
        }
    }

    #[test]
    fn in_the_background_is_not_a_cue() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        assert_eq!(
            c.route("in the background, open Mail", None, 1.0),
            Route::Queue(FIRST, 1)
        );
        assert_eq!(ids(&c), [FIRST]);
        assert_eq!(c.finished(FIRST, 2.0).as_deref(), Some("in the background, open Mail"));
    }

    #[test]
    fn extra_closes_5s_after_finishing_unless_hovered() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("meanwhile b", None, 1.0);
        assert_eq!(c.next_close_at(), None, "busy: no countdown");
        c.finished(SECOND, 10.0);
        assert_eq!(c.next_close_at(), Some(15.0));
        assert_eq!(c.tick(12.0), []);
        // Hovering pauses with 3 s left; leaving resumes from there.
        c.set_hovered(SECOND, true, 12.0);
        assert_eq!(c.next_close_at(), None);
        assert_eq!(c.tick(100.0), []);
        c.set_hovered(SECOND, false, 100.0);
        assert_eq!(c.next_close_at(), Some(103.0));
        assert_eq!(c.tick(102.9), []);
        assert_eq!(c.tick(103.0), [SECOND]);
        assert_eq!(ids(&c), [FIRST]);
        assert_eq!(c.selected(), FIRST, "the closed one was selected");
        assert_eq!(c.next_close_at(), None);
        // A new request on a counting-down extra stops the countdown.
        c.route("meanwhile c", None, 200.0);
        c.finished(SECOND, 201.0);
        c.route("d", Some(SECOND), 202.0);
        assert_eq!(c.tick(300.0), []);
    }

    #[test]
    fn the_x_closes_an_extra_at_once_and_never_the_first() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("meanwhile b", None, 1.0);
        c.route("c", None, 2.0);
        assert_eq!(queued(&c, SECOND), 1);
        assert!(!c.close(FIRST));
        assert!(c.close(SECOND), "busy, with a queue: closes anyway");
        assert!(!c.close(SECOND));
        assert_eq!(ids(&c), [FIRST]);
        assert_eq!(c.selected(), FIRST);
        assert_eq!(c.finished(SECOND, 3.0), None, "its late end starts nothing");
        assert_eq!(c.route("meanwhile d", None, 4.0), Route::Open(SECOND, "d".into()));
    }

    #[test]
    fn first_never_auto_closes() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.finished(FIRST, 1.0);
        assert_eq!(c.next_close_at(), None);
        assert_eq!(c.tick(1000.0), []);
        assert_eq!(ids(&c), [FIRST]);
    }

    #[test]
    fn stop_clears_the_queue() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("b", None, 1.0);
        c.route("c", None, 1.0);
        c.stop(FIRST, 1.5);
        assert_eq!(queued(&c, FIRST), 0);
        assert_eq!(state(&c, FIRST), AssistantState::Cancelled);
        assert_eq!(c.finished(FIRST, 2.0), None, "the stopped task's end starts nothing");
        assert_eq!(c.route("d", None, 3.0), run("d"));
    }

    #[test]
    fn stopped_extra_closes_5s_later_unless_held() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("meanwhile b", None, 1.0);
        assert_eq!(c.route("c", Some(SECOND), 1.5), Route::Queue(SECOND, 1));
        c.stop(SECOND, 10.0);
        assert_eq!(state(&c, SECOND), AssistantState::Cancelled);
        assert_eq!(queued(&c, SECOND), 0);
        assert_eq!(c.next_close_at(), Some(15.0));
        c.set_hovered(SECOND, true, 11.0);
        assert_eq!(c.next_close_at(), None, "hover pauses it");
        assert_eq!(c.tick(100.0), []);
        c.set_hovered(SECOND, false, 50.0);
        assert_eq!(c.next_close_at(), Some(54.0));
        assert_eq!(c.tick(54.0), [SECOND]);
        // Stopping one that already counts down keeps its close time.
        c.route("meanwhile d", None, 60.0);
        c.finished(SECOND, 61.0);
        c.stop(SECOND, 64.0);
        assert_eq!(c.next_close_at(), Some(66.0));
        // The first assistant never counts down.
        c.stop(FIRST, 70.0);
        assert_eq!(state(&c, FIRST), AssistantState::Cancelled);
        assert_eq!(c.tick(70.0), [SECOND]);
        assert_eq!(c.next_close_at(), None);
    }

    #[test]
    fn draft_and_showing_pause_the_countdown() {
        type Hold = fn(&mut Coordinator, AssistantId, bool, f64);
        let holds: [Hold; 2] = [Coordinator::set_draft, Coordinator::set_showing];
        for hold in holds {
            let mut c = coordinator();
            c.route("a", None, 0.0);
            c.route("meanwhile b", None, 1.0);
            c.finished(SECOND, 10.0);
            hold(&mut c, SECOND, true, 12.0);
            assert_eq!(c.next_close_at(), None);
            assert_eq!(c.tick(100.0), []);
            hold(&mut c, SECOND, false, 100.0);
            assert_eq!(c.next_close_at(), Some(103.0), "resumes with 3 s left");
            assert_eq!(c.tick(103.0), [SECOND]);
            // Held when it finishes: the countdown starts paused.
            c.route("meanwhile c", None, 200.0);
            hold(&mut c, SECOND, true, 201.0);
            c.finished(SECOND, 202.0);
            assert_eq!(c.next_close_at(), None);
            hold(&mut c, SECOND, false, 210.0);
            assert_eq!(c.next_close_at(), Some(215.0));
        }
    }

    #[test]
    fn hearing_check_to_a_busy_target_is_answered() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("meanwhile b", None, 1.0);
        assert_eq!(
            c.route("Can you hear me?", Some(FIRST), 2.0),
            Route::AnswerHearing(FIRST)
        );
        assert_eq!(queued(&c, FIRST), 0, "never joins the queue");
        assert_eq!(c.selected(), FIRST);
        for text in ["b", "c", "d"] {
            c.route(text, Some(FIRST), 3.0);
        }
        assert_eq!(
            c.route("hey Freefall, can you hear me", Some(FIRST), 4.0),
            Route::AnswerHearing(FIRST),
            "a full queue does not refuse it"
        );
        assert_eq!(queued(&c, FIRST), 3);
        c.finished(SECOND, 5.0);
        assert_eq!(
            c.route("can you hear me", Some(SECOND), 6.0),
            Route::Run(SECOND, "can you hear me".into()),
            "free: the brain answers"
        );
    }

    #[test]
    fn mode_change_reopens_only_an_idle_assistant() {
        let mut c = coordinator();
        assert_eq!(c.set_mode(FIRST, Mode::DryRun), ModeChange::Unchanged);
        assert_eq!(c.set_mode(FIRST, Mode::Guide), ModeChange::Reopen);
        assert_eq!(c.assistant(FIRST).expect("open").mode(), Mode::Guide);
        c.route("a", None, 0.0);
        assert_eq!(c.route("meanwhile b", None, 1.0), Route::Open(SECOND, "b".into()));
        assert_eq!(
            c.assistant(SECOND).expect("open").mode(),
            Mode::Guide,
            "opened in the switch's mode"
        );
        assert_eq!(c.set_mode(SECOND, Mode::Background), ModeChange::AfterTask);
        assert_eq!(
            c.assistant(SECOND).expect("open").mode(),
            Mode::Guide,
            "busy keeps its mode"
        );
        assert_eq!(
            c.assistant(FIRST).expect("open").mode(),
            Mode::Guide,
            "others untouched"
        );
        assert_eq!(
            c.set_mode(SECOND, Mode::Guide),
            ModeChange::Unchanged,
            "back to the running mode"
        );
        c.set_mode(SECOND, Mode::Background);
        assert_eq!(c.finished(SECOND, 2.0), None);
        assert_eq!(
            c.assistant(SECOND).expect("open").mode(),
            Mode::Background,
            "applies when the task ends"
        );
        assert_eq!(c.set_mode(AssistantId(9), Mode::DryRun), ModeChange::Unchanged);
    }

    #[test]
    fn queued_request_needing_another_mode_waits() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("b", None, 1.0);
        assert_eq!(c.set_mode(FIRST, Mode::Drive), ModeChange::AfterTask);
        assert_eq!(c.route("c", None, 2.0), Route::Queue(FIRST, 2));
        let mode = |c: &Coordinator| c.assistant(FIRST).expect("open").mode();
        assert_eq!(c.finished(FIRST, 3.0).as_deref(), Some("b"));
        assert_eq!(mode(&c), Mode::DryRun, "b was asked for in Dry run");
        assert_eq!(c.finished(FIRST, 4.0).as_deref(), Some("c"));
        assert_eq!(mode(&c), Mode::Drive, "c waited for the switch to Drive");
    }

    #[test]
    fn session_reports_set_the_state_only_while_busy() {
        let mut c = coordinator();
        c.set_state(FIRST, AssistantState::WaitingForApproval);
        assert_eq!(
            state(&c, FIRST),
            AssistantState::Idle,
            "nothing runs: a stale pill changes nothing"
        );
        c.route("a", None, 0.0);
        c.set_state(FIRST, AssistantState::WaitingForApproval);
        assert_eq!(state(&c, FIRST), AssistantState::WaitingForApproval);
        c.set_state(FIRST, AssistantState::WaitingForInput);
        assert_eq!(state(&c, FIRST), AssistantState::WaitingForInput);
        c.set_state(FIRST, AssistantState::Completed);
        assert_eq!(
            state(&c, FIRST),
            AssistantState::WaitingForInput,
            "only finished ends a task"
        );
        c.set_state(FIRST, AssistantState::Running);
        assert_eq!(state(&c, FIRST), AssistantState::Running);
        c.stop(FIRST, 1.0);
        c.set_state(FIRST, AssistantState::Running);
        assert_eq!(state(&c, FIRST), AssistantState::Cancelled, "a late report after stop");
    }

    #[test]
    fn failed_task_shows_failed_and_still_runs_the_queue() {
        let mut c = coordinator();
        c.route("a", None, 0.0);
        c.route("b", None, 0.5);
        c.set_state(FIRST, AssistantState::WaitingForApproval);
        assert_eq!(c.failed(FIRST, 1.0).as_deref(), Some("b"));
        assert_eq!(state(&c, FIRST), AssistantState::Running);
        assert_eq!(c.failed(FIRST, 2.0), None);
        assert_eq!(state(&c, FIRST), AssistantState::Failed);
        assert_eq!(c.failed(FIRST, 3.0), None, "not busy: nothing to end");
        // A failed extra closes like a completed one.
        assert_eq!(c.route("meanwhile c", None, 4.0), Route::Open(SECOND, "c".into()));
        assert_eq!(c.failed(SECOND, 5.0), None);
        assert_eq!(c.next_close_at(), Some(5.0 + AUTO_CLOSE_S));
    }

    mod random {
        use proptest::prelude::*;

        use super::*;

        #[derive(Clone, Debug)]
        enum Op {
            Route { kind: u8, target: Option<u8> },
            Finished(u8, bool),
            Stop(u8),
            SetState(u8, u8),
            Tick,
            Hover(u8, bool),
            Draft(u8, bool),
            Showing(u8, bool),
            SetMode(u8, u8),
            Close(u8),
        }

        fn op() -> impl Strategy<Value = Op> {
            let id = 0u8..4;
            prop_oneof![
                3 => (0u8..3, proptest::option::of(id.clone())).prop_map(|(kind, target)| Op::Route { kind, target }),
                2 => (id.clone(), any::<bool>()).prop_map(|(i, failed)| Op::Finished(i, failed)),
                1 => id.clone().prop_map(Op::Stop),
                1 => (id.clone(), 0u8..8).prop_map(|(i, s)| Op::SetState(i, s)),
                1 => Just(Op::Tick),
                1 => (id.clone(), any::<bool>()).prop_map(|(i, on)| Op::Hover(i, on)),
                1 => (id.clone(), any::<bool>()).prop_map(|(i, on)| Op::Draft(i, on)),
                1 => (id.clone(), any::<bool>()).prop_map(|(i, on)| Op::Showing(i, on)),
                1 => (id.clone(), 0u8..4).prop_map(|(i, m)| Op::SetMode(i, m)),
                1 => id.prop_map(Op::Close),
            ]
        }

        const MODES: [Mode; 4] = [Mode::DryRun, Mode::Guide, Mode::Background, Mode::Drive];
        const STATES: [AssistantState; 8] = [
            AssistantState::Idle,
            AssistantState::Queued,
            AssistantState::Running,
            AssistantState::WaitingForApproval,
            AssistantState::WaitingForInput,
            AssistantState::Completed,
            AssistantState::Cancelled,
            AssistantState::Failed,
        ];

        /// What the test knows about one open assistant.
        struct Shadow {
            id: AssistantId,
            /// The requests it queued, in order.
            owed: VecDeque<String>,
            /// When it last finished or was stopped.
            ended: f64,
            /// Hovered, draft, showing.
            holds: [bool; 3],
        }

        impl Shadow {
            fn new(id: AssistantId, now: f64) -> Shadow {
                Shadow {
                    id,
                    owed: VecDeque::new(),
                    ended: now,
                    holds: [false; 3],
                }
            }
        }

        proptest! {
            #[test]
            fn random_sequences_keep_the_rules(
                steps in proptest::collection::vec((op(), 0.0f64..4.0), 1..120)
            ) {
                let mut c = coordinator();
                let mut open: Vec<Shadow> = vec![Shadow::new(FIRST, 0.0)];
                let mut now = 0.0;
                for (n, (op, dt)) in steps.into_iter().enumerate() {
                    now += dt;
                    match op {
                        Op::Route { kind, target } => {
                            let task = format!("task {n}");
                            let input = match kind {
                                0 => task.clone(),
                                1 => format!("meanwhile, {task}"),
                                _ => "can you hear me".to_string(),
                            };
                            let hearing = kind == 2;
                            // An open target receives it; else the selected one, unless a cue opens one.
                            let receiver = target
                                .map(AssistantId)
                                .filter(|&id| c.assistant(id).is_some())
                                .or((kind != 1).then(|| c.selected()));
                            let receiver_busy = receiver.and_then(|id| c.assistant(id)).is_some_and(Assistant::is_busy);
                            let queue_full = receiver_busy
                                && receiver.and_then(|id| c.assistant(id)).is_some_and(|a| a.queued() == MAX_QUEUED);
                            let three_open = c.assistants().len() == MAX_ASSISTANTS;
                            let free_extras: Vec<AssistantId> =
                                c.assistants()[1..].iter().filter(|a| a.is_free()).map(Assistant::id).collect();
                            let due = match receiver {
                                Some(_) if queue_full && !hearing => Some(QUEUE_FULL),
                                None if three_open && free_extras.is_empty() => Some(ALL_BUSY),
                                _ => None,
                            };
                            let route = c.route(&input, target.map(AssistantId), now);
                            let refused = match route {
                                Route::Refuse(copy) => Some(copy),
                                _ => None,
                            };
                            prop_assert_eq!(refused, due, "refused exactly when the rules say so");
                            match route {
                                Route::Run(id, text) => {
                                    prop_assert_eq!(Some(id), receiver);
                                    prop_assert_eq!(text, if hearing { input.clone() } else { task.clone() });
                                    prop_assert!(open.iter().any(|s| s.id == id && s.owed.is_empty()));
                                }
                                Route::Open(id, text) => {
                                    prop_assert_eq!(kind, 1);
                                    prop_assert_eq!(receiver, None);
                                    prop_assert_eq!(text, task);
                                    if three_open {
                                        prop_assert!(free_extras.contains(&id), "reuses a free extra");
                                        let ended = |id: AssistantId| open.iter().find(|s| s.id == id).map(|s| s.ended);
                                        prop_assert!(
                                            free_extras.iter().all(|&o| ended(id) <= ended(o)),
                                            "reuses the extra freed longest ago"
                                        );
                                    } else {
                                        prop_assert!(!open.iter().any(|s| s.id == id), "a new one");
                                        open.push(Shadow::new(id, now));
                                    }
                                    prop_assert!(open.iter().any(|s| s.id == id && s.owed.is_empty()));
                                }
                                Route::Queue(id, position) => {
                                    prop_assert_eq!(Some(id), receiver);
                                    prop_assert!(!hearing, "a hearing check never queues");
                                    let s = open.iter_mut().find(|s| s.id == id).expect("queued on an open one");
                                    s.owed.push_back(task);
                                    prop_assert_eq!(position, s.owed.len());
                                }
                                Route::AnswerHearing(id) => {
                                    prop_assert!(hearing);
                                    prop_assert_eq!(Some(id), receiver);
                                    prop_assert!(receiver_busy);
                                }
                                Route::Refuse(_) => {}
                            }
                        }
                        Op::Finished(i, failed) => {
                            let busy = c.assistant(AssistantId(i)).is_some_and(Assistant::is_busy);
                            let next = if failed {
                                c.failed(AssistantId(i), now)
                            } else {
                                c.finished(AssistantId(i), now)
                            };
                            if let Some(s) = open.iter_mut().find(|s| s.id.0 == i) {
                                prop_assert_eq!(next.clone(), s.owed.pop_front(), "queued requests run in order");
                                if busy && next.is_none() {
                                    s.ended = now;
                                    let ended = if failed { AssistantState::Failed } else { AssistantState::Completed };
                                    prop_assert_eq!(state(&c, AssistantId(i)), ended);
                                }
                            } else {
                                prop_assert_eq!(next, None);
                            }
                        }
                        Op::SetState(i, s) => {
                            let before = c.assistant(AssistantId(i)).map(|a| (a.state(), a.queued()));
                            c.set_state(AssistantId(i), STATES[usize::from(s)]);
                            let after = c.assistant(AssistantId(i)).map(|a| (a.state(), a.queued()));
                            if let (Some((was, queued)), Some((is, still))) = (before, after) {
                                let busy = |st| {
                                    matches!(
                                        st,
                                        AssistantState::Queued
                                            | AssistantState::Running
                                            | AssistantState::WaitingForApproval
                                            | AssistantState::WaitingForInput
                                    )
                                };
                                prop_assert_eq!(busy(was), busy(is), "a report never starts or ends a task");
                                prop_assert_eq!(queued, still);
                            }
                        }
                        Op::Stop(i) => {
                            let busy = c.assistant(AssistantId(i)).is_some_and(Assistant::is_busy);
                            c.stop(AssistantId(i), now);
                            if let Some(s) = open.iter_mut().find(|s| s.id.0 == i) {
                                s.owed.clear();
                                if busy {
                                    s.ended = now;
                                }
                            }
                        }
                        Op::Tick => {
                            for id in c.tick(now) {
                                prop_assert_ne!(id, FIRST);
                                let at = open.iter().position(|s| s.id == id).expect("closed an open one");
                                prop_assert!(open[at].owed.is_empty(), "closed with requests waiting");
                                prop_assert_eq!(open[at].holds, [false; 3], "closed while held");
                                open.remove(at);
                            }
                        }
                        Op::Hover(i, on) => {
                            c.set_hovered(AssistantId(i), on, now);
                            if let Some(s) = open.iter_mut().find(|s| s.id.0 == i) {
                                s.holds[0] = on;
                            }
                        }
                        Op::Draft(i, on) => {
                            c.set_draft(AssistantId(i), on, now);
                            if let Some(s) = open.iter_mut().find(|s| s.id.0 == i) {
                                s.holds[1] = on;
                            }
                        }
                        Op::Showing(i, on) => {
                            c.set_showing(AssistantId(i), on, now);
                            if let Some(s) = open.iter_mut().find(|s| s.id.0 == i) {
                                s.holds[2] = on;
                            }
                        }
                        Op::SetMode(i, m) => {
                            c.set_mode(AssistantId(i), MODES[usize::from(m)]);
                        }
                        Op::Close(i) => {
                            let closed = c.close(AssistantId(i));
                            let at = open.iter().position(|s| s.id.0 == i);
                            prop_assert_eq!(closed, at.is_some_and(|at| at > 0), "only an open extra closes");
                            if closed {
                                open.remove(at.expect("open"));
                            }
                        }
                    }
                    prop_assert!(c.assistants().len() <= MAX_ASSISTANTS);
                    prop_assert_eq!(c.assistants()[0].id(), FIRST);
                    prop_assert!(c.assistant(c.selected()).is_some());
                    prop_assert_eq!(ids(&c), open.iter().map(|s| s.id).collect::<Vec<_>>());
                    for (a, s) in c.assistants().iter().zip(&open) {
                        prop_assert!(a.queued() <= MAX_QUEUED);
                        prop_assert_eq!(a.queued(), s.owed.len());
                    }
                    if let Some(at) = c.next_close_at() {
                        prop_assert!(at.is_finite());
                    }
                }
            }
        }
    }
}
