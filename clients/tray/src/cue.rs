//! Words in a request that steer routing: a parallel cue ("meanwhile ...")
//! and a hearing check ("can you hear me").
//!
//! Ported from Airglide's `Assignment` cue pattern (`Worker.swift`, MIT, see
//! THIRD_PARTY_NOTICES.md), without "in the background", which here would be
//! confused with Background mode. Matched by hand, so the app needs no regex
//! engine.

/// The cue phrases, lower case. Each must be followed by a word boundary.
const CUES: &[&str] = &[
    "in parallel",
    "meanwhile",
    "also",
    "at the same time",
    "another task",
    "new task",
    "second task",
    "on the side",
    "separately",
    "/parallel",
];

/// Splits a request into (parallel, request without the cue). Without a
/// cue, or with nothing after it, the trimmed input comes back unchanged
/// and `parallel` is false.
pub fn split(input: &str) -> (bool, String) {
    let text = input.trim();
    match after_cue(text).map(|rest| strip_too(rest).trim()) {
        Some(request) if !request.is_empty() => (true, request.to_string()),
        _ => (false, text.to_string()),
    }
}

/// "Can you hear me?", answered by the app itself while an assistant is busy.
pub fn is_hearing_check(input: &str) -> bool {
    let words = input.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
    let check = words.trim_matches(|c: char| !c.is_alphanumeric());
    [
        "can you hear me",
        "hey freefall, can you hear me",
        "hey freefall can you hear me",
    ]
    .contains(&check)
}

/// Airglide's pattern, `(?i)^(?:(?:hey|okay|ok|and)[,.\s]+)*(?:<cue>)\b[,.\s:–—-]*`
/// then `(?:(?:can|could|would) (?:you|u) (?:also )?)?`: what follows the
/// cue, or None without one.
fn after_cue(text: &str) -> Option<&str> {
    let mut rest = text;
    while let Some(after) = ["hey", "okay", "ok", "and"]
        .iter()
        .find_map(|word| prefix(rest, word))
        .filter(|after| after.starts_with(is_filler_gap))
    {
        rest = after.trim_start_matches(is_filler_gap);
    }
    let rest = while_cue(rest).or_else(|| CUES.iter().find_map(|cue| prefix(rest, cue)))?;
    if rest.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || ",.:–—-".contains(c));
    let asked = ["can ", "could ", "would "]
        .iter()
        .find_map(|modal| prefix(rest, modal))
        .and_then(|after| ["you ", "u "].iter().find_map(|you| prefix(after, you)));
    Some(asked.map_or(rest, |after| prefix(after, "also ").unwrap_or(after)))
}

/// "while you're doing that", "while you work on this" and the like.
fn while_cue(text: &str) -> Option<&str> {
    let rest = prefix(text, "while ")?;
    let rest = [
        "you're doing ",
        "you’re doing ",
        "you are doing ",
        "you're working on ",
        "you’re working on ",
        "you are working on ",
        "you do ",
        "you work on ",
    ]
    .iter()
    .find_map(|words| prefix(rest, words))?;
    ["that", "this"].iter().find_map(|word| prefix(rest, word))
}

/// Drops a trailing `[, ]+too[?!.]*` ("open Notes too?").
fn strip_too(request: &str) -> &str {
    let end = request.trim_end_matches(['?', '!', '.']);
    match end
        .len()
        .checked_sub(3)
        .and_then(|at| end.get(at..).map(|too| (at, too)))
    {
        Some((at, too)) if too.eq_ignore_ascii_case("too") && end[..at].ends_with([',', ' ']) => {
            end[..at].trim_end_matches([',', ' '])
        }
        _ => request,
    }
}

fn is_filler_gap(c: char) -> bool {
    c == ',' || c == '.' || c.is_whitespace()
}

/// The rest of `text` after `start`, compared ignoring ASCII case.
fn prefix<'a>(text: &'a str, start: &str) -> Option<&'a str> {
    let head = text.get(..start.len())?;
    head.eq_ignore_ascii_case(start).then(|| &text[start.len()..])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(input: &str) -> Option<String> {
        match split(input) {
            (true, request) => Some(request),
            (false, request) => {
                assert_eq!(request, input.trim(), "no cue keeps the input");
                None
            }
        }
    }

    #[test]
    fn every_cue_phrase_is_stripped() {
        for phrase in [
            "in parallel",
            "meanwhile",
            "also",
            "at the same time",
            "another task",
            "new task",
            "second task",
            "on the side",
            "separately",
            "/parallel",
            "while you're doing that",
            "while you’re working on this",
            "while you are doing this",
            "while you do that",
            "while you work on this",
        ] {
            assert_eq!(
                cue(&format!("{phrase}, open Mail")).as_deref(),
                Some("open Mail"),
                "{phrase}"
            );
        }
    }

    #[test]
    fn fillers_case_and_trailing_too_are_handled() {
        assert_eq!(
            cue("  Hey, okay. MEANWHILE: open Mail too?! ").as_deref(),
            Some("open Mail")
        );
        assert_eq!(
            cue("and also could you also check the weather").as_deref(),
            Some("check the weather")
        );
        assert_eq!(cue("ok meanwhile can u open Notes").as_deref(), Some("open Notes"));
        assert_eq!(cue("Separately — rename the file").as_deref(), Some("rename the file"));
    }

    #[test]
    fn cue_needs_a_word_boundary_and_a_request() {
        assert_eq!(cue("alsoopen Mail"), None);
        assert_eq!(cue("meanwhile"), None);
        assert_eq!(cue("meanwhile ..."), None);
        assert_eq!(cue("open Mail meanwhile"), None, "only at the start");
        assert_eq!(cue("in  parallel open Mail"), None, "Airglide's single spaces");
    }

    #[test]
    fn in_the_background_is_not_a_cue() {
        assert_eq!(cue("in the background, open Mail"), None);
    }

    #[test]
    fn non_ascii_input_is_safe() {
        assert_eq!(cue("ÄLSO öffne Mail"), None);
        assert_eq!(cue("also öffne Mail").as_deref(), Some("öffne Mail"));
        assert_eq!(cue("alsoé x"), None, "é is a word character");
        assert_eq!(cue("while you’re"), None);
    }

    #[test]
    fn hearing_check_matches_only_the_question() {
        for yes in [
            "can you hear me",
            "Can you hear me?",
            "  can   YOU hear me ... ",
            "Hey Freefall, can you hear me?",
        ] {
            assert!(is_hearing_check(yes), "{yes}");
        }
        for no in ["can you hear me now and open Mail", "hear me", "", "you hear me"] {
            assert!(!is_hearing_check(no), "{no}");
        }
    }
}
