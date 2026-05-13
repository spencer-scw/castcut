//! Stream-based substring/regex search over the cast event stream.
//!
//! We build a concatenated "searchable buffer" by stripping ANSI escapes from
//! every output event's `data` and joining the visible bytes back-to-back.
//! That handles two QoL cases together:
//!
//!   1. ANSI sequences between visible characters (e.g. a colored prompt
//!      printed as `\x1b[32m$\x1b[0m `) — those bytes are stripped, so a
//!      search for `"$ "` finds the visible characters that were separated
//!      by formatting in the raw stream.
//!   2. Text typed char-by-char in a shell — characters land in separate
//!      events with no escapes between them, so after stripping they sit
//!      next to each other in the buffer. A search for `"echo"` matches.
//!
//! For every byte of the buffer we keep `(event_idx, byte_offset_in_event)`
//! so a match in the buffer points back to the exact byte span in the
//! original event data — the anchor a future redaction feature needs.

use crate::cast::{Cast, EventKind};
use regex::Regex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    Literal,
    Regex,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Match {
    /// Time of the *last* event in the match span — the moment the full
    /// match is visible on screen. For matches contained in a single event
    /// this equals that event's time; for matches that span typed-char
    /// events it's the final character's time.
    pub time: f64,
    /// Index of the *first* event in the match span. Together with
    /// `byte_offset` this points at the start of the match in the raw stream
    /// — the anchor a future redaction feature needs.
    pub event_idx: usize,
    /// Byte offset of the match start inside the first event's *original*
    /// (un-stripped) data.
    pub byte_offset: usize,
}

/// Compile `query` per `mode`. On regex parse failure in Regex mode, fall
/// back to a literal match. The returned regex always uses multi-line mode
/// (`^`/`$` match line boundaries) since the searchable buffer contains
/// embedded `\n`s.
pub fn compile(query: &str, mode: SearchMode) -> Regex {
    match mode {
        SearchMode::Literal => Regex::new(&format!("(?m){}", regex::escape(query)))
            .expect("escaped literal compiles"),
        SearchMode::Regex => Regex::new(&format!("(?m){}", query))
            .unwrap_or_else(|_| {
                Regex::new(&format!("(?m){}", regex::escape(query)))
                    .expect("escaped fallback compiles")
            }),
    }
}

/// All matches of `query` (interpreted per `mode`) against the cast.
/// Convenience wrapper that compiles + runs in one shot — used by tests.
/// The bin path goes through `compile` + `matches_with_regex` so the
/// compiled regex can be reused for viewport highlighting.
#[allow(dead_code)]
pub fn all_matches(cast: &Cast, query: &str, mode: SearchMode) -> Vec<Match> {
    if query.is_empty() {
        return Vec::new();
    }
    let re = compile(query, mode);
    matches_with_regex(cast, &re)
}

/// Lower-level variant that takes a pre-compiled `Regex`. The viewport
/// renderer uses the same regex for cell-level highlighting.
pub fn matches_with_regex(cast: &Cast, re: &Regex) -> Vec<Match> {
    let buf = build_searchable(cast);
    let mut matches = Vec::new();
    for m in re.find_iter(&buf.text) {
        let start = m.start();
        let end = m.end();
        if start >= buf.event_idx.len() {
            continue;
        }
        let start_ei = buf.event_idx[start];
        let start_ob = buf.orig_byte[start];
        // The match becomes visible when its LAST byte lands — that's the
        // event we want to seek to. byte_offset/event_idx still point to
        // the first byte for redaction span tracking.
        let last_byte = end.saturating_sub(1).max(start);
        let landing_ei = buf.event_idx[last_byte];
        matches.push(Match {
            time: cast.events[landing_ei].time,
            event_idx: start_ei,
            byte_offset: start_ob,
        });
    }
    matches
}

/// Concatenated stripped-output buffer with per-byte origin anchors.
struct Searchable {
    text: String,
    /// Same length as `text.as_bytes()`. `event_idx[i]` is the cast event the
    /// byte at `text[i]` came from.
    event_idx: Vec<usize>,
    /// Byte offset inside that event's original `data`.
    orig_byte: Vec<usize>,
}

fn build_searchable(cast: &Cast) -> Searchable {
    let mut out: Vec<u8> = Vec::new();
    let mut event_idx: Vec<usize> = Vec::new();
    let mut orig_byte: Vec<usize> = Vec::new();
    for (ei, ev) in cast.events.iter().enumerate() {
        if !matches!(ev.kind, EventKind::Output) {
            continue;
        }
        let bytes = ev.data.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == 0x1B && i + 1 < bytes.len() {
                i = skip_escape(bytes, i);
            } else if is_strippable_control(bytes[i]) {
                i += 1;
            } else {
                out.push(bytes[i]);
                event_idx.push(ei);
                orig_byte.push(i);
                i += 1;
            }
        }
    }
    Searchable {
        text: String::from_utf8(out).unwrap_or_default(),
        event_idx,
        orig_byte,
    }
}

/// Skip an ANSI escape sequence starting at `bytes[i]` (where `bytes[i] == ESC`).
/// Returns the byte index just past the sequence.
fn skip_escape(bytes: &[u8], i: usize) -> usize {
    debug_assert_eq!(bytes[i], 0x1B);
    if i + 1 >= bytes.len() {
        return bytes.len();
    }
    match bytes[i + 1] {
        b'[' => {
            // CSI: ESC [ <params> <intermediate> <final 0x40..=0x7E>
            let mut j = i + 2;
            while j < bytes.len() && !(0x40..=0x7E).contains(&bytes[j]) {
                j += 1;
            }
            (j + 1).min(bytes.len())
        }
        b']' => {
            // OSC: ESC ] ... terminated by BEL (0x07) or ST (ESC \).
            let mut j = i + 2;
            while j < bytes.len() {
                if bytes[j] == 0x07 {
                    return j + 1;
                }
                if bytes[j] == 0x1B && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                    return j + 2;
                }
                j += 1;
            }
            bytes.len()
        }
        b'P' | b'X' | b'^' | b'_' => {
            // DCS/SOS/PM/APC: terminated by ST (ESC \).
            let mut j = i + 2;
            while j < bytes.len() {
                if bytes[j] == 0x1B && j + 1 < bytes.len() && bytes[j + 1] == b'\\' {
                    return j + 2;
                }
                j += 1;
            }
            bytes.len()
        }
        _ => i + 2, // single-char escape (e.g. ESC c, ESC D, etc.)
    }
}

fn is_strippable_control(b: u8) -> bool {
    // Keep TAB/LF/CR — they're part of the visible text flow we want to
    // match against. Strip everything else under 0x20 and DEL.
    matches!(b, 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F | 0x7F)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::{Cast, Event, EventKind, Header};

    fn cast_with_events(events: Vec<(f64, &str)>) -> Cast {
        Cast {
            header: Header::default(),
            events: events
                .into_iter()
                .map(|(t, d)| Event {
                    time: t,
                    kind: EventKind::Output,
                    data: d.to_string(),
                })
                .collect(),
            source_version: 2,
        }
    }

    #[test]
    fn ansi_codes_are_stripped_before_searching() {
        // Colored prompt: "$ " is separated by an ANSI reset in the raw data,
        // but should still match after stripping.
        let cast = cast_with_events(vec![(0.5, "\x1b[1;32m$\x1b[0m ")]);
        let m = all_matches(&cast, "$ ", SearchMode::Literal);
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn typed_text_across_events_joins_for_search() {
        // Each char in its own event — concatenation lets "echo" match.
        let cast = cast_with_events(vec![
            (0.5, "e"),
            (0.6, "c"),
            (0.7, "h"),
            (0.8, "o"),
        ]);
        let m = all_matches(&cast, "echo", SearchMode::Literal);
        assert_eq!(m.len(), 1);
        // event_idx points at the first event (for redaction span tracking)…
        assert_eq!(m[0].event_idx, 0);
        // …but `time` is the moment the last char landed, since that's when
        // the user actually sees the full match.
        assert!((m[0].time - 0.8).abs() < 1e-9, "got time={}", m[0].time);
    }

    #[test]
    fn demo_cast_finds_typed_command() {
        // The demo cast types "echo" char-by-char — should now match.
        let cast = Cast::load("fixtures/demo.cast").expect("load");
        let m = all_matches(&cast, "echo", SearchMode::Literal);
        assert!(!m.is_empty(), "expected at least one match for 'echo'");
    }

    #[test]
    fn demo_cast_finds_printed_string() {
        let cast = Cast::load("fixtures/demo.cast").expect("load");
        let m = all_matches(&cast, "Cargo.toml", SearchMode::Literal);
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn missing_returns_empty() {
        let cast = Cast::load("fixtures/demo.cast").expect("load");
        assert!(all_matches(&cast, "zzzz-not-in-cast", SearchMode::Literal).is_empty());
    }

    #[test]
    fn regex_mode_matches() {
        let cast = cast_with_events(vec![(0.5, "errno=42 errno=13")]);
        let m = all_matches(&cast, r"errno=\d+", SearchMode::Regex);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn regex_parse_error_falls_back_to_literal() {
        let cast = cast_with_events(vec![(0.5, "literal(foo")]);
        // Unbalanced paren — invalid as regex. Should still find literally.
        let m = all_matches(&cast, "(foo", SearchMode::Regex);
        assert_eq!(m.len(), 1);
    }

    #[test]
    fn literal_special_chars_are_escaped() {
        // `$ ` would behave very differently if accidentally interpreted as regex.
        let cast = cast_with_events(vec![(0.5, "x $ y $ z")]);
        let m = all_matches(&cast, "$ ", SearchMode::Literal);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn match_carries_original_byte_offset() {
        // After stripping the leading escape, the literal "Cargo.toml" sits
        // at byte 8 of the original data: `\x1b[31m` is 5 bytes + "prefix " (7 chars).
        let cast = cast_with_events(vec![(0.5, "\x1b[31mprefix Cargo.toml suffix")]);
        let m = all_matches(&cast, "Cargo.toml", SearchMode::Literal);
        assert_eq!(m.len(), 1);
        // "\x1b[31m" = 5 bytes, then "prefix " = 7 bytes → offset 12.
        assert_eq!(m[0].byte_offset, 12);
    }
}
