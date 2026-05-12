//! Command-line parser for the `:` palette, plus suggestion/completion logic.

use crate::app::App;
use crate::cast::{Cast, Event, EventKind};
use crate::edit;
use crate::search;
use crate::snapshot::SnapshotIndex;

pub enum CommandResult {
    Ok(String),
    Err(String),
    Quit,
}

#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
    /// True if the command expects arguments. The palette uses this to decide
    /// whether pressing Enter on a highlighted suggestion executes immediately
    /// (no args needed) or commits the name into the buffer (waiting for args).
    pub needs_args: bool,
    /// Optional Normal-mode keybind for this command. Rendered in the palette
    /// so users discover the shortcut.
    pub shortcut: Option<&'static str>,
}

/// Master command table. The order here is the order shown in the palette
/// when no filter is typed.
pub const COMMANDS: &[CommandSpec] = &[
    // playback
    CommandSpec {
        name: "play",
        usage: ":play",
        description: "toggle play/pause",
        needs_args: false,
        shortcut: Some("space"),
    },
    CommandSpec {
        name: "goto",
        usage: ":goto TIME",
        description: "seek to TIME seconds",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "reset",
        usage: ":reset",
        description: "seek to start",
        needs_args: false,
        shortcut: Some("Home"),
    },
    CommandSpec {
        name: "end",
        usage: ":end",
        description: "seek to end",
        needs_args: false,
        shortcut: Some("End"),
    },
    CommandSpec {
        name: "play-speed",
        usage: ":play-speed FACTOR",
        description: "set playback speed multiplier (, halve · . double · = reset)",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "seek-step",
        usage: ":seek-step SECS",
        description: "step size for arrow-key seek (default 1.0)",
        needs_args: true,
        shortcut: None,
    },
    // marks
    CommandSpec {
        name: "mark-in",
        usage: ":mark-in",
        description: "set in-mark at the current playhead",
        needs_args: false,
        shortcut: Some("["),
    },
    CommandSpec {
        name: "mark-out",
        usage: ":mark-out",
        description: "set out-mark at the current playhead",
        needs_args: false,
        shortcut: Some("]"),
    },
    CommandSpec {
        name: "unmark",
        usage: ":unmark",
        description: "clear both marks",
        needs_args: false,
        shortcut: Some("x"),
    },
    // edits
    CommandSpec {
        name: "cut",
        usage: ":cut",
        description: "drop selected region",
        needs_args: false,
        shortcut: Some("d"),
    },
    CommandSpec {
        name: "speed",
        usage: ":speed FACTOR",
        description: "scale selection's playback (edit: rewrites timestamps)",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "quantize",
        usage: ":quantize MAX_GAP",
        description: "cap idle gaps in selection at MAX_GAP seconds",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "undo",
        usage: ":undo",
        description: "undo the last edit",
        needs_args: false,
        shortcut: Some("u"),
    },
    CommandSpec {
        name: "redo",
        usage: ":redo",
        description: "redo the last undo",
        needs_args: false,
        shortcut: Some("U"),
    },
    // search
    CommandSpec {
        name: "search",
        usage: ":search PATTERN",
        description: "regex search across the event stream (ANSI codes ignored)",
        needs_args: true,
        shortcut: Some("/"),
    },
    CommandSpec {
        name: "next",
        usage: ":next",
        description: "jump to next match of last search",
        needs_args: false,
        shortcut: Some("n"),
    },
    CommandSpec {
        name: "prev",
        usage: ":prev",
        description: "jump to previous match of last search",
        needs_args: false,
        shortcut: Some("N"),
    },
    CommandSpec {
        name: "nohl",
        usage: ":nohl",
        description: "clear search highlight",
        needs_args: false,
        shortcut: Some("Esc"),
    },
    // metadata + io
    CommandSpec {
        name: "metadata",
        usage: ":metadata",
        description: "open the metadata editor",
        needs_args: false,
        shortcut: Some("M"),
    },
    CommandSpec {
        name: "title",
        usage: ":title TEXT",
        description: "set the cast title (empty clears)",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "description",
        usage: ":description TEXT",
        description: "set the cast description (empty clears)",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "idle",
        usage: ":idle SECS",
        description: "set idle_time_limit in the header",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "thumbnail",
        usage: ":thumbnail [TIME]",
        description: "set the cast thumbnail to TIME (default: current playhead)",
        needs_args: false,
        shortcut: Some("T"),
    },
    CommandSpec {
        name: "marker",
        usage: ":marker [LABEL]",
        description: "add a chapter marker at the current playhead",
        needs_args: false,
        shortcut: Some("m"),
    },
    CommandSpec {
        name: "rm-marker",
        usage: ":rm-marker",
        description: "remove the chapter marker nearest the current playhead",
        needs_args: false,
        shortcut: None,
    },
    CommandSpec {
        name: "write",
        usage: ":write [PATH]",
        description: "save the edited cast",
        needs_args: false,
        shortcut: None,
    },
    CommandSpec {
        name: "export",
        usage: ":export PATH",
        description: "save current selection as a new cast",
        needs_args: true,
        shortcut: None,
    },
    CommandSpec {
        name: "quit",
        usage: ":quit",
        description: "exit without saving",
        needs_args: false,
        shortcut: Some("q"),
    },
];

/// Aliases — typed prefix → canonical name. Not shown in suggestions.
const ALIASES: &[(&str, &str)] = &[("w", "write"), ("q", "quit"), ("clear-marks", "unmark")];

fn resolve_alias(name: &str) -> &str {
    for (a, full) in ALIASES {
        if *a == name {
            return full;
        }
    }
    name
}

/// Commands whose `name` starts with `prefix`. Empty prefix → all commands.
pub fn suggestions(prefix: &str) -> Vec<&'static CommandSpec> {
    if prefix.is_empty() {
        return COMMANDS.iter().collect();
    }
    COMMANDS
        .iter()
        .filter(|c| c.name.starts_with(prefix))
        .collect()
}

/// Longest common prefix of `name` fields in the slice. Currently used by tests
/// only — kept because LCP-style tab-completion may come back as an option.
#[allow(dead_code)]
pub fn longest_common_prefix(specs: &[&CommandSpec]) -> String {
    if specs.is_empty() {
        return String::new();
    }
    let first = specs[0].name;
    let mut end = first.len();
    for s in &specs[1..] {
        let n = s.name;
        let mut i = 0;
        let bytes_a = first.as_bytes();
        let bytes_b = n.as_bytes();
        while i < end && i < n.len() && bytes_a[i] == bytes_b[i] {
            i += 1;
        }
        end = i;
        if end == 0 {
            break;
        }
    }
    first[..end].to_string()
}

pub fn execute(app: &mut App, line: &str) -> CommandResult {
    let line = line.trim();
    if line.is_empty() {
        return CommandResult::Ok(String::new());
    }
    let mut parts = line.split_whitespace();
    let raw_cmd = parts.next().unwrap();
    let cmd = resolve_alias(raw_cmd);
    let args: Vec<&str> = parts.collect();
    match cmd {
        // exit / save
        "quit" => CommandResult::Quit,
        "write" => {
            let path = args
                .first()
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| app.source_path.clone());
            match app.cast.save(&path) {
                Ok(_) => {
                    app.dirty = false;
                    CommandResult::Ok(format!("wrote {}", path.display()))
                }
                Err(e) => CommandResult::Err(format!("write failed: {}", e)),
            }
        }

        // playback
        "play" => {
            app.playback.toggle();
            CommandResult::Ok(if app.playback.playing {
                "play".into()
            } else {
                "pause".into()
            })
        }
        "goto" => {
            let t: f64 = match args.first().and_then(|s| s.parse().ok()) {
                Some(t) if t >= 0.0 => t,
                _ => return CommandResult::Err("usage: :goto TIME_SECS".into()),
            };
            app.seek(t);
            CommandResult::Ok(format!("seek → {:.2}s", t))
        }
        "reset" => {
            app.seek(0.0);
            CommandResult::Ok("seek → 0.00s".into())
        }
        "end" => {
            let d = app.duration();
            app.seek(d);
            CommandResult::Ok(format!("seek → {:.2}s", d))
        }
        "play-speed" => {
            let v: f64 = match args.first().and_then(|s| s.parse().ok()) {
                Some(v) if v > 0.0 => v,
                _ => return CommandResult::Err("usage: :play-speed FACTOR (>0)".into()),
            };
            app.playback.speed = v;
            CommandResult::Ok(format!("play-speed ×{}", v))
        }
        "seek-step" => {
            let v: f64 = match args.first().and_then(|s| s.parse().ok()) {
                Some(v) if v > 0.0 => v,
                _ => return CommandResult::Err("usage: :seek-step SECS (SECS > 0)".into()),
            };
            app.seek_step = v;
            CommandResult::Ok(format!("seek-step = {}s", v))
        }

        // marks
        "mark-in" => {
            app.set_mark_in();
            CommandResult::Ok(format!("mark in @ {:.2}s", app.playback.current_time))
        }
        "mark-out" => {
            app.set_mark_out();
            CommandResult::Ok(format!("mark out @ {:.2}s", app.playback.current_time))
        }
        "unmark" => {
            app.clear_marks();
            CommandResult::Ok("marks cleared".into())
        }

        // edits
        "cut" => {
            let (a, b) = app.selection();
            app.push_undo();
            let removed = edit::cut(&mut app.cast, a, b);
            app.clear_marks();
            app.reindex();
            CommandResult::Ok(format!("cut {:.2}-{:.2}s ({} events removed)", a, b, removed))
        }
        "speed" => {
            let factor: f64 = match args.first().and_then(|s| s.parse().ok()) {
                Some(f) if f > 0.0 => f,
                _ => return CommandResult::Err("usage: :speed FACTOR (FACTOR > 0)".into()),
            };
            let (a, b) = app.selection();
            app.push_undo();
            edit::speed(&mut app.cast, a, b, factor);
            app.reindex();
            CommandResult::Ok(format!("speed ×{:.2} on {:.2}-{:.2}s", factor, a, b))
        }
        "quantize" => {
            let max_gap: f64 = match args.first().and_then(|s| s.parse().ok()) {
                Some(g) if g >= 0.0 => g,
                _ => return CommandResult::Err("usage: :quantize MAX_GAP_SECONDS".into()),
            };
            let (a, b) = app.selection();
            app.push_undo();
            edit::quantize(&mut app.cast, a, b, max_gap);
            app.reindex();
            CommandResult::Ok(format!("quantize ≤{:.2}s on {:.2}-{:.2}s", max_gap, a, b))
        }
        "undo" => {
            app.undo();
            CommandResult::Ok(std::mem::take(&mut app.status))
        }
        "redo" => {
            app.redo();
            CommandResult::Ok(std::mem::take(&mut app.status))
        }

        // search
        "search" => {
            let q = args.join(" ");
            if q.is_empty() {
                return CommandResult::Err("usage: :search PATTERN".into());
            }
            crate::begin_search(app, q, search::SearchMode::Regex);
            CommandResult::Ok(std::mem::take(&mut app.status))
        }
        "next" => {
            crate::step_search(app, 1);
            CommandResult::Ok(std::mem::take(&mut app.status))
        }
        "prev" => {
            crate::step_search(app, -1);
            CommandResult::Ok(std::mem::take(&mut app.status))
        }
        "nohl" => {
            app.search = None;
            CommandResult::Ok("highlight cleared".into())
        }

        // metadata + io
        "metadata" => {
            app.open_metadata();
            CommandResult::Ok("metadata".into())
        }
        "title" => {
            let title = args.join(" ");
            app.cast.header.title = if title.is_empty() {
                None
            } else {
                Some(title.clone())
            };
            app.dirty = true;
            CommandResult::Ok(format!("title = {:?}", title))
        }
        "description" => {
            let text = args.join(" ");
            app.cast.header.description = if text.is_empty() {
                None
            } else {
                Some(text.clone())
            };
            app.dirty = true;
            CommandResult::Ok(format!("description = {:?}", text))
        }
        "idle" => {
            let v: f64 = match args.first().and_then(|s| s.parse().ok()) {
                Some(v) if v >= 0.0 => v,
                _ => return CommandResult::Err("usage: :idle SECONDS".into()),
            };
            app.cast.header.idle_time_limit = Some(v);
            app.dirty = true;
            CommandResult::Ok(format!("idle_time_limit = {}", v))
        }
        "thumbnail" => {
            let t: f64 = match args.first() {
                Some(s) => match s.parse() {
                    Ok(v) if v >= 0.0 => v,
                    _ => return CommandResult::Err("usage: :thumbnail [TIME_SECS >= 0]".into()),
                },
                None => app.playback.current_time,
            };
            app.cast.header.thumbnail = Some(t);
            app.dirty = true;
            CommandResult::Ok(format!("thumbnail @ {:.2}s", t))
        }
        "marker" => {
            let label = args.join(" ");
            let t = app.playback.current_time;
            app.push_undo();
            app.cast.events.push(Event {
                time: t,
                kind: EventKind::Marker,
                data: label.clone(),
            });
            app.cast
                .events
                .sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
            app.dirty = true;
            app.reindex();
            CommandResult::Ok(if label.is_empty() {
                format!("marker @ {:.2}s", t)
            } else {
                format!("marker @ {:.2}s: {:?}", t, label)
            })
        }
        "rm-marker" => {
            let t = app.playback.current_time;
            let nearest = app
                .cast
                .events
                .iter()
                .enumerate()
                .filter(|(_, ev)| matches!(ev.kind, EventKind::Marker))
                .min_by(|(_, a), (_, b)| {
                    (a.time - t)
                        .abs()
                        .partial_cmp(&(b.time - t).abs())
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
            match nearest {
                Some((i, _)) => {
                    app.push_undo();
                    let removed = app.cast.events.remove(i);
                    app.dirty = true;
                    app.reindex();
                    CommandResult::Ok(format!("removed marker @ {:.2}s", removed.time))
                }
                None => CommandResult::Err("no markers to remove".into()),
            }
        }
        "export" => {
            let path: std::path::PathBuf = match args.first() {
                Some(p) => p.into(),
                None => return CommandResult::Err("usage: :export PATH".into()),
            };
            let (a, b) = app.selection();
            let out = export_selection(&app.cast, a, b, &app.snapshots);
            match out.save(&path) {
                Ok(_) => CommandResult::Ok(format!(
                    "exported {:.2}-{:.2}s ({} events) → {}",
                    a,
                    b,
                    out.events.len(),
                    path.display()
                )),
                Err(e) => CommandResult::Err(format!("export failed: {}", e)),
            }
        }

        other => CommandResult::Err(format!("unknown command: {}", other)),
    }
}

/// Build a new Cast containing only events inside `[a, b)`, shifted to start at 0.
/// A synthetic "state-restore" output event is prepended at t=0 so the exported
/// cast plays back identically to the original at the corresponding offset.
fn export_selection(cast: &Cast, a: f64, b: f64, snapshots: &SnapshotIndex) -> Cast {
    let mut events: Vec<Event> = Vec::new();
    let restore = snapshots.vt_at(cast, a).dump();
    if !restore.is_empty() {
        events.push(Event {
            time: 0.0,
            kind: EventKind::Output,
            data: restore,
        });
    }
    for ev in &cast.events {
        if ev.time >= a && ev.time < b {
            events.push(Event {
                time: (ev.time - a).max(0.0),
                kind: ev.kind,
                data: ev.data.clone(),
            });
        }
    }
    Cast {
        header: cast.header.clone(),
        events,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggestions_empty_prefix_returns_all() {
        let all = suggestions("");
        assert_eq!(all.len(), COMMANDS.len());
    }

    #[test]
    fn suggestions_filter_by_prefix() {
        let s = suggestions("se");
        let names: Vec<&str> = s.iter().map(|c| c.name).collect();
        assert!(names.contains(&"seek-step"));
        assert!(names.contains(&"search"));
        assert!(!names.contains(&"cut"));
    }

    #[test]
    fn lcp_finds_common_prefix() {
        // mark-in, mark-out, marker → LCP is "mark"
        let m = suggestions("ma");
        assert_eq!(longest_common_prefix(&m), "mark");
        let qa = suggestions("qua");
        assert_eq!(longest_common_prefix(&qa), "quantize"); // unique match
    }

    #[test]
    fn export_yields_shifted_events_with_restore() {
        let cast = Cast::load("fixtures/demo.cast").expect("load");
        let snaps = SnapshotIndex::build(&cast, 2.0);
        let out = export_selection(&cast, 3.0, 9.0, &snaps);
        // First event must be the synthetic state-restore at t=0.
        assert!(out.events.len() > 1);
        assert_eq!(out.events[0].time, 0.0);
        // All payload events must fall inside [0, window_width).
        let window = 9.0 - 3.0;
        for ev in &out.events[1..] {
            assert!(ev.time >= 0.0);
            assert!(ev.time < window + 1e-6, "ev.time={} outside window", ev.time);
        }
        // And the times should be monotonic.
        for w in out.events.windows(2) {
            assert!(w[0].time <= w[1].time);
        }
    }
}
