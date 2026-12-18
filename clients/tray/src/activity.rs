//! The popover's Activity view: the last requests, newest first, with what
//! each used as the brain reported it (`TaskUsage`). Kept in memory only:
//! Clear and quit discard it.
//!
//! Nothing is estimated. Numbers say which kinds of model call they count
//! (`usage.scope`, "Main model" or "Main model + pointer"), a sum with a
//! call that reported no tokens says "at least", and a cost shows only when
//! the provider reported one.

use freefall_client_core::protocol::{TaskUpdated, TaskUsage};
use serde::Serialize;

/// Requests kept; older ones go.
pub const MAX_ENTRIES: usize = 50;

/// Which session a task belongs to: task ids are counted per session, so
/// the same id in another assistant (or a reopened session) is another task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Source {
    pub aid: u8,
    pub session: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub source: Source,
    pub task_id: String,
    pub title: String,
    pub state: String,
    pub usage: Option<TaskUsage>,
}

/// One row as the popover shows it. Empty strings are not shown.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub title: String,
    pub state: String,
    /// "8.2 s".
    pub time: String,
    /// "3 model calls", "No model".
    pub calls: String,
    /// "5,200 tokens in, 310 out", "at least 5,200 tokens in, 310 out".
    pub tokens: String,
    /// What the numbers count: "Main model", "Main model + pointer".
    pub scope: String,
    /// "$0.0042", only when the provider reported it.
    pub cost: String,
    /// "Instant", "Dexter", "Local pointer".
    pub badges: Vec<&'static str>,
}

#[derive(Debug, Default)]
pub struct Activity {
    entries: Vec<Entry>,
}

impl Activity {
    /// A task's update: a new task goes first, a known one is updated in place.
    pub fn push(&mut self, source: Source, update: &TaskUpdated) {
        let task_id = update.task_id.to_string();
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.source == source && e.task_id == task_id)
        {
            if !update.title.is_empty() {
                entry.title = update.title.clone();
            }
            entry.state = update.state.clone();
            if update.usage.is_some() {
                entry.usage = update.usage.clone();
            }
            return;
        }
        self.entries.insert(
            0,
            Entry {
                source,
                task_id,
                title: update.title.clone(),
                state: update.state.clone(),
                usage: update.usage.clone(),
            },
        );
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

/// Whether the latest task ran without a model (the card's Instant badge).
pub fn instant(usage: Option<&TaskUsage>) -> bool {
    usage.is_some_and(|u| u.instant)
}

fn row(e: &Entry) -> Row {
    let mut r = Row {
        title: e.title.clone(),
        state: e.state.clone(),
        time: String::new(),
        calls: String::new(),
        tokens: String::new(),
        scope: String::new(),
        cost: String::new(),
        badges: Vec::new(),
    };
    let Some(u) = &e.usage else {
        return r;
    };
    r.time = duration_text(u.elapsed_ms);
    if u.instant {
        r.badges.push("Instant");
    }
    match u.pointer.as_deref() {
        Some("dexter") => r.badges.push("Dexter"),
        Some("vlm") => r.badges.push("Local pointer"),
        _ => {}
    }
    if u.instant && u.model_calls == 0 {
        r.calls = "No model".into();
        return r;
    }
    // Without a scope nobody knows what the numbers count: no totals.
    if u.scope.is_empty() {
        return r;
    }
    r.scope = scope_text(&u.scope);
    let at_least = if u.partial { "at least " } else { "" };
    r.calls = match u.model_calls {
        1 => "1 model call".into(),
        n => format!("{n} model calls"),
    };
    r.tokens = match (u.input_tokens, u.output_tokens) {
        (Some(i), Some(o)) => format!("{at_least}{} tokens in, {} out", thousands(i), thousands(o)),
        (Some(i), None) => format!("{at_least}{} tokens in", thousands(i)),
        (None, Some(o)) => format!("{at_least}{} tokens out", thousands(o)),
        (None, None) => String::new(),
    };
    if let Some(cost) = u.cost_usd.filter(|c| c.is_finite() && *c >= 0.0) {
        r.cost = format!("{at_least}{}", dollars(cost));
    }
    r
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
    fn numbers_read_plainly() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(duration_text(72_500), "1 min 12 s");
        assert_eq!(dollars(1.254), "$1.25");
    }
}
