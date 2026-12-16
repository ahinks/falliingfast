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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
        if let Some(a) = target.and_then(|id| self.assistants.iter_mut().find(|a| a.id == id)) {
            self.selected = a.id;
            return run_or_queue(a, request, now);
        }
        if !parallel {
            let at = self.assistants.iter().position(|a| a.id == self.selected).unwrap_or(0);
            let a = &mut self.assistants[at];
            if a.is_busy() && cue::is_hearing_check(&request) {
                return Route::AnswerHearing(a.id);
            }
            return run_or_queue(a, request, now);
        }
        self.open(request, now)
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
        let first = self.assistants[0].id == id;
        let a = self.assistant_mut(id).filter(|a| a.is_busy())?;
        a.last_used = now;
        if let Some(next) = a.queue.pop_front() {
            a.mode = next.mode;
            a.start(now);
            return Some(next.request);
        }
        a.state = AssistantState::Completed;
        a.mode = a.wanted;
        if !first {
            let since = (!a.is_held()).then_some(now);
            a.close = Some(Countdown {
                left: AUTO_CLOSE_S,
                since,
            });
        }
        None
    }

    /// Cancels the assistant's task (the caller tells its session) and
    /// clears its queue.
    pub fn stop(&mut self, id: AssistantId) {
        let Some(a) = self.assistant_mut(id) else { return };
        a.queue.clear();
        if a.is_busy() {
            a.state = AssistantState::Cancelled;
            a.mode = a.wanted;
        }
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
        c.stop(FIRST);
        assert_eq!(queued(&c, FIRST), 0);
        assert_eq!(state(&c, FIRST), AssistantState::Cancelled);
        assert_eq!(c.finished(FIRST, 2.0), None, "the stopped task's end starts nothing");
        assert_eq!(c.route("d", None, 3.0), run("d"));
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

    mod random {
        use proptest::prelude::*;

        use super::*;

        #[derive(Clone, Debug)]
        enum Op {
            Route { kind: u8, target: Option<u8> },
            Finished(u8),
            Stop(u8),
            Tick,
            Hover(u8, bool),
            Draft(u8, bool),
            Showing(u8, bool),
            SetMode(u8, u8),
        }

        fn op() -> impl Strategy<Value = Op> {
            let id = 0u8..4;
            prop_oneof![
                3 => (0u8..3, proptest::option::of(id.clone())).prop_map(|(kind, target)| Op::Route { kind, target }),
                2 => id.clone().prop_map(Op::Finished),
                1 => id.clone().prop_map(Op::Stop),
                1 => Just(Op::Tick),
                1 => (id.clone(), any::<bool>()).prop_map(|(i, on)| Op::Hover(i, on)),
                1 => (id.clone(), any::<bool>()).prop_map(|(i, on)| Op::Draft(i, on)),
                1 => (id.clone(), any::<bool>()).prop_map(|(i, on)| Op::Showing(i, on)),
                1 => (id, 0u8..4).prop_map(|(i, m)| Op::SetMode(i, m)),
            ]
        }

        const MODES: [Mode; 4] = [Mode::DryRun, Mode::Guide, Mode::Background, Mode::Drive];

        proptest! {
            #[test]
            fn random_sequences_keep_the_rules(
                steps in proptest::collection::vec((op(), 0.0f64..4.0), 1..120)
            ) {
                let mut c = coordinator();
                // What each assistant still owes: the requests it queued, in order.
                let mut owed: Vec<(AssistantId, VecDeque<String>)> = vec![(FIRST, VecDeque::new())];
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
                            match c.route(&input, target.map(AssistantId), now) {
                                Route::Run(id, text) => {
                                    prop_assert_eq!(text, if hearing { input.clone() } else { task.clone() });
                                    prop_assert!(owed.iter().any(|(o, q)| *o == id && q.is_empty()));
                                }
                                Route::Open(id, text) => {
                                    prop_assert_eq!(kind, 1);
                                    prop_assert_eq!(text, task);
                                    if !owed.iter().any(|(o, _)| *o == id) {
                                        owed.push((id, VecDeque::new()));
                                    }
                                    prop_assert!(owed.iter().any(|(o, q)| *o == id && q.is_empty()));
                                }
                                Route::Queue(id, position) => {
                                    let q = &mut owed.iter_mut().find(|(o, _)| *o == id).expect("queued on an open one").1;
                                    q.push_back(if hearing { input.clone() } else { task });
                                    prop_assert_eq!(position, q.len());
                                }
                                Route::AnswerHearing(_) => prop_assert!(hearing),
                                Route::Refuse(copy) => prop_assert!(copy == QUEUE_FULL || copy == ALL_BUSY),
                            }
                        }
                        Op::Finished(i) => {
                            let next = c.finished(AssistantId(i), now);
                            if let Some((_, q)) = owed.iter_mut().find(|(o, _)| o.0 == i) {
                                prop_assert_eq!(next, q.pop_front(), "queued requests run in order");
                            } else {
                                prop_assert_eq!(next, None);
                            }
                        }
                        Op::Stop(i) => {
                            c.stop(AssistantId(i));
                            if let Some((_, q)) = owed.iter_mut().find(|(o, _)| o.0 == i) {
                                q.clear();
                            }
                        }
                        Op::Tick => {
                            for id in c.tick(now) {
                                prop_assert_ne!(id, FIRST);
                                let at = owed.iter().position(|(o, _)| *o == id).expect("closed an open one");
                                prop_assert!(owed[at].1.is_empty(), "closed with requests waiting");
                                owed.remove(at);
                            }
                        }
                        Op::Hover(i, on) => c.set_hovered(AssistantId(i), on, now),
                        Op::Draft(i, on) => c.set_draft(AssistantId(i), on, now),
                        Op::Showing(i, on) => c.set_showing(AssistantId(i), on, now),
                        Op::SetMode(i, m) => {
                            c.set_mode(AssistantId(i), MODES[usize::from(m)]);
                        }
                    }
                    prop_assert!(c.assistants().len() <= MAX_ASSISTANTS);
                    prop_assert_eq!(c.assistants()[0].id(), FIRST);
                    prop_assert!(c.assistant(c.selected()).is_some());
                    prop_assert_eq!(ids(&c), owed.iter().map(|(o, _)| *o).collect::<Vec<_>>());
                    for (a, (_, q)) in c.assistants().iter().zip(&owed) {
                        prop_assert!(a.queued() <= MAX_QUEUED);
                        prop_assert_eq!(a.queued(), q.len());
                    }
                    if let Some(at) = c.next_close_at() {
                        prop_assert!(at.is_finite());
                    }
                }
            }
        }
    }
}
