//! The popover's Activity view: the last requests, newest first, with what
//! each used as the brain reported it (`TaskUsage`). Kept in memory only:
//! Clear and quit discard it.
//!
//! Nothing is estimated. Numbers say which kinds of model call they count
//! (`usage.scope`, "Main model + pointer"), a sum with a call that reported
//! no tokens says "at least", and a cost shows only when the provider
//! reported one. Each row says whether it was spoken or typed and opens to
//! the numbers by kind. Speech that never became a task (a stop word, a
//! refused request, or one run by another assistant's session) keeps its
//! own row with what transcribing it used.

use freefall_client_core::protocol::{KindUsage, TaskUpdated, TaskUsage, Verdict};
use serde::Serialize;

/// The title of speech that was transcribed to no words.
pub const NOTHING_HEARD: &str = "Nothing heard";

/// Requests kept; older ones go.
pub const MAX_ENTRIES: usize = 50;

/// Which session a task belongs to: task ids are counted per session, so
/// the same id in another assistant (or a reopened session) is another task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub aid: u8,
    pub session: u64,
}

/// A task, or speech transcribed on its own (by its transcript id).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    Task(String),
    Transcript(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub source: Source,
    pub what: What,
    pub title: String,
    pub state: String,
    pub usage: Option<TaskUsage>,
    /// Whether its instant step did what it said.
    pub verdict: Option<Verdict>,
    /// A transcript's own use (speech to text).
    pub stt: Option<KindUsage>,
}

/// One row as the popover shows it. Empty strings are not shown.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub title: String,
    pub state: String,
    /// "Voice", "Text", or "" from an older brain.
    pub modality: &'static str,
    /// An instant step's verdict: "Done", "Sent", "Not checked" or why it
    /// did not happen; "" without one.
    pub outcome: String,
    /// "8.2 s"; for speech alone, its audio: "4.2 s of audio".
    pub time: String,
    /// "3 model calls", "No model", "1 safety check" (an instant command whose
    /// click, press, typing or opening the hosted safety check looked at first).
    pub calls: String,
    /// "5,200 tokens in (4,000 cached), 310 out", "at least ...".
    pub tokens: String,
    /// What the numbers count: "Main model", "Main model + pointer".
    pub scope: String,
    /// "$0.0042", only when the provider reported it.
    pub cost: String,
    /// "Instant", "Dexter", "Local pointer".
    pub badges: Vec<&'static str>,
    /// The same numbers by kind, for the row opened.
    pub kinds: Vec<KindRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KindRow {
    /// "Main model", "Speech to text".
    pub name: String,
    /// "3 calls · 5,200 tokens in, 310 out · 2 screenshots · $0.0040".
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Activity {
    entries: Vec<Entry>,
}

impl Activity {
    /// A task's update: a new task goes first, a known one is updated in place.
    pub fn push(&mut self, source: Source, update: &TaskUpdated) {
        let what = What::Task(update.task_id.to_string());
        if let Some(entry) = self.entries.iter_mut().find(|e| e.source == source && e.what == what) {
            if !update.title.is_empty() {
                entry.title = update.title.clone();
            }
            entry.state = update.state.clone();
            if update.usage.is_some() {
                entry.usage = update.usage.clone();
            }
            if update.verdict.is_some() {
                entry.verdict = update.verdict.clone();
            }
            return;
        }
        self.insert(Entry {
            source,
            what,
            title: update.title.clone(),
            state: update.state.clone(),
            usage: update.usage.clone(),
            verdict: update.verdict.clone(),
            stt: None,
        });
    }

    /// Speech turned into words, with what that used. It keeps its own row
    /// until a task of the same session takes it (`transcript_used`).
    pub fn push_transcript(&mut self, source: Source, id: &str, text: &str, usage: Option<&KindUsage>) {
        let Some(usage) = usage else {
            return; // an older brain: nothing to show
        };
        let title = if text.trim().is_empty() { NOTHING_HEARD } else { text };
        self.insert(Entry {
            source,
            what: What::Transcript(id.to_owned()),
            title: title.to_owned(),
            state: "transcribed".into(),
            usage: None,
            verdict: None,
            stt: Some(usage.clone()),
        });
    }

    /// A task started from this transcript: the task's own row counts it now.
    pub fn transcript_used(&mut self, source: Source, id: &str) {
        let what = What::Transcript(id.to_owned());
        self.entries.retain(|e| !(e.source == source && e.what == what));
    }

    fn insert(&mut self, entry: Entry) {
        self.entries.insert(0, entry);
        self.entries.truncate(MAX_ENTRIES);
    }

    /// Newest first, at most [`MAX_ENTRIES`].
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    pub fn rows(&self) -> Vec<Row> {
        self.entries.iter().map(row).collect()
    }
}

/// What a card and an Activity row say about an instant step, and the
/// card's tone: "Done" only when a reading showed it, "Sent" when it was
/// only sent, "Not checked" when nothing could check it, else the reason it
/// did not happen.
pub fn verdict_words(v: &Verdict) -> (String, &'static str) {
    match (v.kind.as_str(), v.basis.as_str()) {
        ("happened", "observed") => ("Done".into(), "done"),
        // Sent, and nothing read it back (or a basis this app does not know).
        ("happened", _) => ("Sent".into(), "done"),
        ("did_not_happen", _) => {
            let reason = v.reason.trim().trim_end_matches('.');
            let mut chars = reason.chars();
            let words = match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => "Did not happen".into(),
            };
            (words, "failed")
        }
        _ => ("Not checked".into(), "idle"),
    }
}

/// Whether no model planned the latest task (the card's Instant badge).
pub fn instant(usage: Option<&TaskUsage>) -> bool {
    usage.is_some_and(|u| u.instant)
}

fn row(e: &Entry) -> Row {
    let mut r = Row {
        title: e.title.clone(),
        state: e.state.clone(),
        modality: "",
        outcome: e.verdict.as_ref().map(|v| verdict_words(v).0).unwrap_or_default(),
        time: String::new(),
        calls: String::new(),
        tokens: String::new(),
        scope: String::new(),
        cost: String::new(),
        badges: Vec::new(),
        kinds: Vec::new(),
    };
    if let Some(stt) = &e.stt {
        r.state = "Speech only, no task".into();
        r.modality = "Voice";
        r.scope = "Speech to text".into();
        r.time = stt.audio_s.map(|s| format!("{s:.1} s of audio")).unwrap_or_default();
        r.calls = calls_text(stt.calls);
        r.tokens = tokens_text(stt.input_tokens, stt.output_tokens, stt.cached_input_tokens, "");
        r.cost = stt
            .cost_usd
            .filter(|c| c.is_finite() && *c >= 0.0)
            .map(dollars)
            .unwrap_or_default();
        return r;
    }
    let Some(u) = &e.usage else {
        return r;
    };
    r.time = duration_text(u.elapsed_ms);
    r.modality = match u.modality.as_deref() {
        Some("voice") => "Voice",
        Some("text") => "Text",
        _ => "",
    };
    if u.instant {
        r.badges.push("Instant");
    }
    match u.pointer.as_deref() {
        Some("dexter") => r.badges.push("Dexter"),
        Some("vlm") => r.badges.push("Local pointer"),
        _ => {}
    }
    // No model ran (the brain's word for it; a spoken one still has its
    // speech to text below).
    if u.instant && u.by_kind.is_empty() {
        r.calls = "No model".into();
        return r;
    }
    // Without a scope nobody knows what the numbers count: no totals.
    if u.scope.is_empty() {
        return r;
    }
    r.scope = scope_text(&u.scope);
    let at_least = if u.partial { "at least " } else { "" };
    let checks: u64 = u
        .by_kind
        .iter()
        .filter(|(k, _)| k.as_str() != "stt")
        .map(|(_, v)| u64::from(v.calls))
        .sum();
    r.calls = if u.instant {
        match checks {
            0 => "No model".into(),
            1 => "1 safety check".into(),
            n => format!("{n} safety checks"),
        }
    } else {
        calls_text(u.model_calls)
    };
    r.tokens = tokens_text(u.input_tokens, u.output_tokens, u.cached_input_tokens, at_least);
    if let Some(images) = u.images.filter(|n| *n > 0) {
        r.tokens = [r.tokens.clone(), screenshots(images)]
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
    }
    if let Some(cost) = u.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
        r.cost = format!("{at_least}{}", dollars(cost));
    }
    r.kinds = u
        .by_kind
        .iter()
        .map(|(kind, k)| KindRow {
            name: scope_text(std::slice::from_ref(kind)),
            text: kind_text(k),
        })
        .collect();
    r
}

fn calls_text(n: u32) -> String {
    match n {
        1 => "1 model call".into(),
        n => format!("{n} model calls"),
    }
}

/// "5,200 tokens in (4,000 cached), 310 out".
fn tokens_text(input: Option<u64>, output: Option<u64>, cached: Option<u64>, at_least: &str) -> String {
    let cached = cached
        .filter(|c| *c > 0)
        .map(|c| format!(" ({} cached)", thousands(c)))
        .unwrap_or_default();
    match (input, output) {
        (Some(i), Some(o)) => format!("{at_least}{} tokens in{cached}, {} out", thousands(i), thousands(o)),
        (Some(i), None) => format!("{at_least}{} tokens in{cached}", thousands(i)),
        (None, Some(o)) => format!("{at_least}{} tokens out", thousands(o)),
        (None, None) => String::new(),
    }
}

fn screenshots(n: u32) -> String {
    match n {
        1 => "1 screenshot".into(),
        n => format!("{n} screenshots"),
    }
}

/// One kind's numbers on one line.
fn kind_text(k: &KindUsage) -> String {
    let mut parts = vec![match k.calls {
        1 => "1 call".to_owned(),
        n => format!("{n} calls"),
    }];
    parts.push(tokens_text(k.input_tokens, k.output_tokens, k.cached_input_tokens, ""));
    if let Some(n) = k.images.filter(|n| *n > 0) {
        parts.push(screenshots(n));
    }
    if let Some(s) = k.audio_s {
        parts.push(format!("{s:.1} s of audio"));
    }
    if let Some(c) = k.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
        parts.push(dollars(c));
    }
    parts.retain(|p| !p.is_empty());
    parts.join(" \u{b7} ")
}

/// "Main model + pointer".
fn scope_text(scope: &[String]) -> String {
    let names: Vec<&str> = scope
        .iter()
        .map(|kind| match kind.as_str() {
            "planner" => "main model",
            "pointer" => "pointer",
            "decider" => "safety checks",
            "grounder" => "grounding",
            "live" => "live voice",
            "stt" => "speech to text",
            other => other,
        })
        .collect();
    let text = names.join(" + ");
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// "820 ms", "8.2 s", "1 min 12 s".
fn duration_text(ms: u64) -> String {
    match ms {
        0..1000 => format!("{ms} ms"),
        1000..60_000 => format!("{:.1} s", ms as f64 / 1000.0),
        _ => format!("{} min {} s", ms / 60_000, (ms % 60_000) / 1000),
    }
}

/// "5,200".
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// "$0.0042", "$1.25".
fn dollars(cost: f64) -> String {
    if cost < 1.0 {
        format!("${cost:.4}")
    } else {
        format!("${cost:.2}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const A: Source = Source { aid: 0, session: 1 };

    fn update(id: u64, state: &str, usage: Option<TaskUsage>) -> TaskUpdated {
        TaskUpdated {
            task_id: json!(id),
            state: state.into(),
            title: format!("task {id}"),
            usage,
            verdict: None,
        }
    }

    /// As the brain sends it (fields it leaves out keep their defaults).
    fn usage() -> TaskUsage {
        serde_json::from_value(json!({
            "model_calls": 3,
            "input_tokens": 5200,
            "output_tokens": 310,
            "elapsed_ms": 8200,
            "instant": false,
            "scope": ["planner"],
        }))
        .expect("a task usage")
    }

    #[test]
    fn activity_keeps_50_newest_and_clears() {
        let mut a = Activity::default();
        for id in 1..=60 {
            a.push(A, &update(id, "active", None));
        }
        assert_eq!(a.entries().len(), MAX_ENTRIES);
        assert_eq!(a.entries()[0].title, "task 60", "newest first");
        assert_eq!(a.entries()[49].title, "task 11");
        // An update of a known task changes it in place.
        a.push(A, &update(30, "done", Some(usage())));
        assert_eq!(a.entries().len(), MAX_ENTRIES);
        assert_eq!(a.entries()[0].title, "task 60");
        let thirty = a.entries().iter().find(|e| e.title == "task 30").unwrap();
        assert_eq!((thirty.state.as_str(), thirty.usage.is_some()), ("done", true));
        // The same task id in another session is another task.
        a.push(Source { aid: 1, session: 7 }, &update(60, "active", None));
        assert_eq!(a.entries()[0].source.aid, 1);
        assert_eq!(a.entries().iter().filter(|e| e.title == "task 60").count(), 2);
        a.clear();
        assert!(a.entries().is_empty() && a.rows().is_empty());
    }

    #[test]
    fn cost_shows_only_when_reported() {
        let mut a = Activity::default();
        a.push(A, &update(1, "done", Some(usage())));
        let row = &a.rows()[0];
        assert_eq!(row.cost, "", "no cost reported: none shown, none estimated");
        assert_eq!(row.tokens, "5,200 tokens in, 310 out");
        assert_eq!(row.scope, "Main model");
        assert_eq!((row.calls.as_str(), row.time.as_str()), ("3 model calls", "8.2 s"));

        let reported = TaskUsage {
            cost_usd: Some(0.0042),
            ..usage()
        };
        a.push(A, &update(2, "done", Some(reported.clone())));
        assert_eq!(a.rows()[0].cost, "$0.0042");

        // A call without its tokens: the sums are a lower bound, and say so.
        let partial = TaskUsage {
            partial: true,
            scope: vec!["planner".into(), "pointer".into()],
            ..reported
        };
        a.push(A, &update(3, "done", Some(partial)));
        let row = &a.rows()[0];
        assert_eq!(row.tokens, "at least 5,200 tokens in, 310 out");
        assert_eq!(row.cost, "at least $0.0042");
        assert_eq!(row.scope, "Main model + pointer");

        // An older brain without a scope: no totals at all.
        let unknown = TaskUsage {
            scope: Vec::new(),
            cost_usd: Some(0.5),
            ..usage()
        };
        a.push(A, &update(4, "done", Some(unknown)));
        let row = &a.rows()[0];
        assert_eq!(
            (row.tokens.as_str(), row.cost.as_str(), row.calls.as_str()),
            ("", "", "")
        );
        assert_eq!(row.time, "8.2 s");
    }

    fn verdict(kind: &str, basis: &str, reason: &str) -> Verdict {
        Verdict {
            kind: kind.into(),
            basis: basis.into(),
            reason: reason.into(),
        }
    }

    #[test]
    fn a_verdict_says_done_only_when_a_reading_showed_it() {
        let cases = [
            (verdict("happened", "observed", ""), "Done", "done"),
            (verdict("happened", "delivered", ""), "Sent", "done"),
            (
                verdict("cannot_tell", "observed", "no scroll bars"),
                "Not checked",
                "idle",
            ),
            (
                verdict("did_not_happen", "observed", "the page did not move."),
                "The page did not move",
                "failed",
            ),
            (verdict("did_not_happen", "observed", ""), "Did not happen", "failed"),
        ];
        for (v, words, tone) in cases {
            assert_eq!(verdict_words(&v), (words.to_string(), tone), "{v:?}");
        }
        // The row says it too, once the task's last update brings it.
        let mut a = Activity::default();
        a.push(A, &update(1, "active", None));
        assert_eq!(a.rows()[0].outcome, "");
        a.push(
            A,
            &TaskUpdated {
                verdict: Some(verdict("happened", "delivered", "")),
                ..update(1, "done", None)
            },
        );
        assert_eq!(a.rows()[0].outcome, "Sent");
        // A later update without one keeps it.
        a.push(A, &update(1, "done", None));
        assert_eq!(a.rows()[0].outcome, "Sent");
    }

    #[test]
    fn instant_badge_when_no_model_ran() {
        let mut a = Activity::default();
        let instant = TaskUsage {
            model_calls: 0,
            input_tokens: None,
            output_tokens: None,
            elapsed_ms: 140,
            instant: true,
            ..usage()
        };
        assert!(super::instant(Some(&instant)));
        assert!(!super::instant(Some(&usage())) && !super::instant(None));
        a.push(A, &update(1, "done", Some(instant)));
        let row = &a.rows()[0];
        assert_eq!(row.badges, ["Instant"]);
        assert_eq!(
            (row.calls.as_str(), row.tokens.as_str(), row.time.as_str()),
            ("No model", "", "140 ms")
        );

        for (pointer, badge) in [("dexter", "Dexter"), ("vlm", "Local pointer")] {
            a.push(
                A,
                &update(
                    2,
                    "done",
                    Some(TaskUsage {
                        pointer: Some(pointer.into()),
                        ..usage()
                    }),
                ),
            );
            assert_eq!(a.rows()[0].badges, [badge]);
        }
    }

    #[test]
    fn rows_say_voice_or_text_cached_tokens_and_open_to_each_kind() {
        let mut a = Activity::default();
        let spoken: TaskUsage = serde_json::from_value(json!({
            "model_calls": 4,
            "input_tokens": 9000,
            "output_tokens": 400,
            "cached_input_tokens": 6000,
            "images": 2,
            "cost_usd": 0.0031,
            "elapsed_ms": 5100,
            "instant": false,
            "modality": "voice",
            "scope": ["planner", "stt"],
            "by_kind": {
                "planner": {"calls": 3, "input_tokens": 8800, "output_tokens": 390, "cached_input_tokens": 6000, "images": 2, "cost_usd": 0.003},
                "stt": {"calls": 1, "input_tokens": 200, "output_tokens": 10, "audio_s": 2.4, "cost_usd": 0.0001}
            }
        }))
        .unwrap();
        a.push(A, &update(1, "done", Some(spoken)));
        let row = &a.rows()[0];
        assert_eq!(row.modality, "Voice");
        assert_eq!(row.tokens, "9,000 tokens in (6,000 cached), 400 out, 2 screenshots");
        assert_eq!(row.scope, "Main model + speech to text");
        assert_eq!(
            row.kinds,
            [
                KindRow {
                    name: "Main model".into(),
                    text: "3 calls \u{b7} 8,800 tokens in (6,000 cached), 390 out \u{b7} 2 screenshots \u{b7} $0.0030"
                        .into(),
                },
                KindRow {
                    name: "Speech to text".into(),
                    text: "1 call \u{b7} 200 tokens in, 10 out \u{b7} 2.4 s of audio \u{b7} $0.0001".into(),
                },
            ]
        );
        // Instant: no model ran, whatever else counted (its speech to text).
        let instant: TaskUsage = serde_json::from_value(json!({
            "model_calls": 1, "elapsed_ms": 90, "instant": true, "modality": "text", "scope": []
        }))
        .unwrap();
        a.push(A, &update(2, "done", Some(instant)));
        let row = &a.rows()[0];
        assert_eq!((row.modality, row.calls.as_str()), ("Text", "No model"));
        // The hosted safety check read the screen first: that is a model call.
        let checked: TaskUsage = serde_json::from_value(json!({
            "model_calls": 2, "elapsed_ms": 900, "instant": true, "modality": "voice", "scope": ["decider", "stt"],
            "images": 1, "by_kind": {"decider": {"calls": 1, "images": 1}, "stt": {"calls": 1, "audio_s": 1.0}}
        }))
        .unwrap();
        a.push(A, &update(3, "done", Some(checked)));
        assert_eq!(a.rows()[0].calls, "1 safety check");
    }

    #[test]
    fn speech_without_a_task_keeps_its_own_row_until_a_task_takes_it() {
        let mut a = Activity::default();
        let stt: KindUsage = serde_json::from_value(json!({"calls": 1, "audio_s": 1.2, "cost_usd": 0.0002})).unwrap();
        a.push_transcript(A, "t1", "stop", Some(&stt));
        a.push_transcript(A, "t2", "open the downloads", Some(&stt));
        a.push_transcript(A, "t3", "old brain", None);
        assert_eq!(a.entries().len(), 2, "nothing reported, no row");
        let row = &a.rows()[1];
        assert_eq!(row.title, "stop");
        assert_eq!((row.modality, row.state.as_str()), ("Voice", "Speech only, no task"));
        assert_eq!((row.time.as_str(), row.cost.as_str()), ("1.2 s of audio", "$0.0002"));
        // The task of the same session counts it now: the row goes.
        a.transcript_used(A, "t2");
        a.transcript_used(Source { aid: 1, session: 9 }, "t1");
        let titles: Vec<_> = a.entries().iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["stop"]);
    }

    #[test]
    fn numbers_read_plainly() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(duration_text(72_500), "1 min 12 s");
        assert_eq!(dollars(1.254), "$1.25");
    }
}
