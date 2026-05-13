//! Command-line parser for the `:` palette, plus suggestion/completion logic.

use crate::app::App;
use crate::cast::{Cast, Event, EventKind};
use crate::edit;
use crate::search;
use crate::snapshot::SnapshotIndex;

pub enum CommandResult {
    Ok(String),
    Warn(String),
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
        name: "chap-next",
        usage: ":chap-next",
        description: "seek to the next chapter marker",
        needs_args: false,
        shortcut: Some(">"),
    },
    CommandSpec {
        name: "chap-prev",
        usage: ":chap-prev",
        description: "seek to the previous chapter marker",
        needs_args: false,
        shortcut: Some("<"),
    },
    CommandSpec {
        name: "write",
        usage: ":write [PATH]",
        description: "save the edited cast (~ expands; :write! to mkdir -p)",
        needs_args: false,
        shortcut: None,
    },
    CommandSpec {
        name: "write!",
        usage: ":write! [PATH]",
        description: "save, creating any missing parent directories",
        needs_args: false,
        shortcut: None,
    },
    CommandSpec {
        name: "wq",
        usage: ":wq [PATH]",
        description: "save and quit",
        needs_args: false,
        shortcut: None,
    },
    CommandSpec {
        name: "wq!",
        usage: ":wq! [PATH]",
        description: "save (mkdir -p as needed) and quit",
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
        description: "exit (refuses if unsaved; :quit! to force)",
        needs_args: false,
        shortcut: Some("q"),
    },
    CommandSpec {
        name: "quit!",
        usage: ":quit!",
        description: "exit without saving, discarding unsaved changes",
        needs_args: false,
        shortcut: Some("Q"),
    },
];

/// Aliases — typed prefix → canonical name. Not shown in suggestions.
const ALIASES: &[(&str, &str)] = &[
    ("w", "write"),
    ("w!", "write!"),
    ("q", "quit"),
    ("q!", "quit!"),
    ("clear-marks", "unmark"),
];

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
        "quit" => {
            if app.dirty {
                CommandResult::Warn(
                    "unsaved changes (`:write` to save, `:quit!`/`Q` to force)".into(),
                )
            } else {
                CommandResult::Quit
            }
        }
        "quit!" => CommandResult::Quit,
        "write" => do_write(app, args.first().copied(), false),
        "write!" => do_write(app, args.first().copied(), true),
        "wq" => match do_write(app, args.first().copied(), false) {
            CommandResult::Ok(_) => CommandResult::Quit,
            other => other,
        },
        "wq!" => match do_write(app, args.first().copied(), true) {
            CommandResult::Ok(_) => CommandResult::Quit,
            other => other,
        },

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
            app.push_undo();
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
            app.push_undo();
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
            app.push_undo();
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
            app.push_undo();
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
        "chap-next" => seek_to_chapter(app, true),
        "chap-prev" => seek_to_chapter(app, false),
        "export" => {
            let raw = match args.first() {
                Some(p) => *p,
                None => return CommandResult::Err("usage: :export PATH".into()),
            };
            let path = expand_path(raw);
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

/// Expand a leading `~` (alone or as `~/...`) against `$HOME`. Anything else
/// passes through untouched. We intentionally don't resolve `~user` — that
/// requires platform lookups we'd rather not pull in for a TUI editor.
pub fn expand_path(input: &str) -> std::path::PathBuf {
    if input == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return std::path::PathBuf::from(home);
        }
    }
    if let Some(rest) = input.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return std::path::PathBuf::from(home).join(rest);
        }
    }
    std::path::PathBuf::from(input)
}

/// Shared body of `:write` and `:write!`. `force` enables `mkdir -p` on the
/// destination's parent directory.
fn do_write(app: &mut App, path_arg: Option<&str>, force: bool) -> CommandResult {
    let path = match path_arg {
        Some(p) => expand_path(p),
        None => app.source_path.clone(),
    };
    if force {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                if let Err(e) = std::fs::create_dir_all(parent) {
                    return CommandResult::Err(format!(
                        "mkdir -p {} failed: {}",
                        parent.display(),
                        e
                    ));
                }
            }
        }
    }
    app.cast.refresh_duration();
    match app.cast.save(&path) {
        Ok(_) => {
            app.dirty = false;
            CommandResult::Ok(format!(
                "wrote {} ({} events, {:.2}s)",
                path.display(),
                app.cast.events.len(),
                app.cast.duration()
            ))
        }
        Err(e) => CommandResult::Err(format!("write failed: {}", e)),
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
    let mut out = Cast {
        header: cast.header.clone(),
        events,
        source_version: cast.source_version,
    };
    out.refresh_duration();
    out
}

/// Shared body of `:chap-next` / `:chap-prev` and the `<`/`>` keybinds.
/// `forward = true` jumps to the next marker after the playhead; otherwise the previous.
pub fn seek_to_chapter(app: &mut App, forward: bool) -> CommandResult {
    let now = app.playback.current_time;
    let target = if forward {
        app.cast.next_marker_after(now)
    } else {
        app.cast.prev_marker_before(now)
    };
    let any = app
        .cast
        .events
        .iter()
        .any(|e| matches!(e.kind, EventKind::Marker));
    let dir = if forward { "next" } else { "previous" };
    let arrow = if forward { '→' } else { '←' };
    match target {
        Some(t) => {
            app.seek(t);
            let label_part = match app.cast.marker_label_at(t) {
                Some(l) if !l.is_empty() => format!(": {:?}", l),
                _ => String::new(),
            };
            CommandResult::Ok(format!("{} chapter @ {:.2}s{}", arrow, t, label_part))
        }
        None if !any => CommandResult::Err("no chapter markers".into()),
        None => CommandResult::Err(format!("no {} chapter", dir)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::App;
    use crate::cast::{Event, EventKind, Header};
    use std::path::PathBuf;

    fn make_app(events: Vec<Event>) -> App {
        let cast = Cast {
            header: Header::default(),
            events,
            source_version: 2,
        };
        App::new(cast, PathBuf::from("/tmp/castcut_test.cast"))
    }

    fn unique_tmp(name: &str) -> PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "castcut_{}_{}_{}.cast",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        p
    }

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
    fn title_edit_pushes_undo_and_can_be_reversed() {
        let mut app = make_app(vec![]);
        assert!(app.cast.header.title.is_none());
        match execute(&mut app, "title hello") {
            CommandResult::Ok(_) => {}
            other => panic!("unexpected: {:?}", match other {
                CommandResult::Ok(s) | CommandResult::Warn(s) | CommandResult::Err(s) => s,
                CommandResult::Quit => "Quit".into(),
            }),
        }
        assert_eq!(app.cast.header.title.as_deref(), Some("hello"));
        assert!(app.dirty);
        assert!(app.undo(), "undo should succeed");
        assert!(app.cast.header.title.is_none());
    }

    #[test]
    fn thumbnail_edit_is_undoable() {
        let mut app = make_app(vec![]);
        let _ = execute(&mut app, "thumbnail 4.5");
        assert_eq!(app.cast.header.thumbnail, Some(4.5));
        app.undo();
        assert!(app.cast.header.thumbnail.is_none());
    }

    #[test]
    fn dirty_quit_refuses_clean_quit_allows() {
        let mut app = make_app(vec![]);
        app.dirty = true;
        match execute(&mut app, "quit") {
            CommandResult::Warn(_) => {}
            _ => panic!("expected dirty quit to warn"),
        }
        match execute(&mut app, "quit!") {
            CommandResult::Quit => {}
            _ => panic!("quit! should always quit"),
        }
        app.dirty = false;
        match execute(&mut app, "quit") {
            CommandResult::Quit => {}
            _ => panic!("clean quit should succeed"),
        }
    }

    #[test]
    fn wq_writes_then_quits() {
        let mut app = make_app(vec![]);
        let path = unique_tmp("wq");
        match execute(&mut app, &format!("wq {}", path.display())) {
            CommandResult::Quit => {}
            other => panic!(
                "expected Quit, got {:?}",
                match other {
                    CommandResult::Ok(s) | CommandResult::Warn(s) | CommandResult::Err(s) => s,
                    CommandResult::Quit => "Quit".into(),
                }
            ),
        }
        assert!(path.exists());
        assert!(!app.dirty);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wq_propagates_write_failure_without_quitting() {
        let bad = std::env::temp_dir().join(format!(
            "castcut_wq_fail_{}/nested/x.cast",
            std::process::id()
        ));
        let mut app = make_app(vec![]);
        match execute(&mut app, &format!("wq {}", bad.display())) {
            CommandResult::Err(_) => {}
            CommandResult::Quit => panic!("wq should not quit on write failure"),
            other => panic!(
                "expected Err, got {:?}",
                match other {
                    CommandResult::Ok(s) | CommandResult::Warn(s) | CommandResult::Err(s) => s,
                    CommandResult::Quit => "Quit".into(),
                }
            ),
        }
    }

    #[test]
    fn write_refreshes_header_duration() {
        let mut app = make_app(vec![Event {
            time: 3.25,
            kind: EventKind::Output,
            data: "hi".into(),
        }]);
        assert!(app.cast.header.duration.is_none());
        let path = unique_tmp("dur");
        let cmd = format!("write {}", path.display());
        let _ = execute(&mut app, &cmd);
        assert_eq!(app.cast.header.duration, Some(3.25));
        // And the on-disk header should agree.
        let reloaded = Cast::load(&path).expect("reload");
        let _ = std::fs::remove_file(&path);
        assert_eq!(reloaded.header.duration, Some(3.25));
    }

    #[test]
    fn bang_write_creates_missing_parents_plain_write_does_not() {
        let parent = std::env::temp_dir().join(format!(
            "castcut_mkdir_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let nested = parent.join("nested/dir");
        let target = nested.join("out.cast");
        assert!(!nested.exists());

        let mut app = make_app(vec![]);
        // Plain write should fail because the parent dirs don't exist.
        match execute(&mut app, &format!("write {}", target.display())) {
            CommandResult::Err(_) => {}
            _ => panic!("expected plain write to fail with missing dirs"),
        }
        assert!(!target.exists());
        // write! should mkdir -p and succeed.
        match execute(&mut app, &format!("write! {}", target.display())) {
            CommandResult::Ok(_) => {}
            CommandResult::Warn(e) | CommandResult::Err(e) => {
                panic!("write! failed: {}", e)
            }
            CommandResult::Quit => panic!("unexpected Quit"),
        }
        assert!(target.exists());
        let _ = std::fs::remove_dir_all(&parent);
    }

    #[test]
    fn tilde_in_write_path_expands() {
        // Only run if HOME is set (it is on every platform we target).
        let Ok(home) = std::env::var("HOME") else {
            return;
        };
        let name = format!(
            "castcut_tilde_{}_{}.cast",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        let mut app = make_app(vec![]);
        let _ = execute(&mut app, &format!("write ~/{}", name));
        let expected = std::path::PathBuf::from(home).join(&name);
        assert!(expected.exists(), "tilde should expand to $HOME");
        let _ = std::fs::remove_file(&expected);
    }

    #[test]
    fn chap_next_and_prev_seek_between_markers() {
        let mut app = make_app(vec![
            Event { time: 1.0, kind: EventKind::Marker, data: "a".into() },
            Event { time: 5.0, kind: EventKind::Marker, data: "b".into() },
            Event { time: 9.0, kind: EventKind::Marker, data: "".into() },
        ]);
        // Start at 0 — next should hit 1.0
        let _ = execute(&mut app, "chap-next");
        assert!((app.playback.current_time - 1.0).abs() < 1e-6);
        // → 5.0
        let _ = execute(&mut app, "chap-next");
        assert!((app.playback.current_time - 5.0).abs() < 1e-6);
        // → 9.0
        let _ = execute(&mut app, "chap-next");
        assert!((app.playback.current_time - 9.0).abs() < 1e-6);
        // No more after.
        match execute(&mut app, "chap-next") {
            CommandResult::Err(s) => assert!(s.contains("next")),
            _ => panic!("expected no-next-chapter error"),
        }
        // And prev walks back.
        let _ = execute(&mut app, "chap-prev");
        assert!((app.playback.current_time - 5.0).abs() < 1e-6);
    }

    #[test]
    fn chap_next_with_no_markers_errors() {
        let mut app = make_app(vec![Event {
            time: 1.0,
            kind: EventKind::Output,
            data: "x".into(),
        }]);
        match execute(&mut app, "chap-next") {
            CommandResult::Err(s) => assert!(s.contains("no chapter markers")),
            _ => panic!("expected no-markers error"),
        }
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
