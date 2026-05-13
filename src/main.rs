mod app;
mod cast;
mod command;
mod edit;
mod line_editor;
mod metadata;
mod playback;
mod search;
mod snapshot;
mod timeline;
mod ui;

use anyhow::{Context, Result};
use app::{App, Mode};
use cast::Cast;
use clap::Parser;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers, MouseEventKind};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(name = "castcut", about = "TUI editor for asciinema .cast files")]
struct Cli {
    /// Path to a .cast file to open.
    path: PathBuf,
    /// Print cast metadata and a final-frame text dump, then exit. Useful for
    /// CI/smoke tests where there's no TTY.
    #[arg(long)]
    info: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let cast = Cast::load(&cli.path)
        .with_context(|| format!("loading {}", cli.path.display()))?;

    if cli.info {
        return print_info(&cast);
    }

    let mut app = App::new(cast, cli.path);

    let result = ratatui::run(|terminal| -> std::io::Result<()> {
        // Enable mouse so we can implement click-to-seek on the timeline later.
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture);
        loop {
            terminal.draw(|frame| ui::render(frame, &mut app))?;
            if app.should_quit {
                break;
            }
            // Poll with a short timeout so playback can advance even without keys.
            if event::poll(Duration::from_millis(16))? {
                match event::read()? {
                    Event::Key(key) => {
                        if key.kind == KeyEventKind::Press {
                            handle_key(&mut app, key.code, key.modifiers);
                        }
                    }
                    Event::Mouse(m) => handle_mouse(&mut app, m),
                    Event::Resize(_, _) => {}
                    _ => {}
                }
            }
            app.playback.tick(&mut app.vt, &app.cast);
        }
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture);
        Ok(())
    });

    result.map_err(anyhow::Error::from)
}

fn handle_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    match app.mode {
        Mode::Command => handle_command_key(app, code, mods),
        Mode::Metadata => handle_metadata_key(app, code, mods),
        Mode::Search => handle_search_key(app, code, mods),
        Mode::MarkerInput => handle_marker_input_key(app, code, mods),
        Mode::Normal => handle_normal_key(app, code, mods),
    }
}

fn handle_normal_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    let step = app.seek_step;
    let big = step * 5.0;
    match code {
        KeyCode::Char('q') => {
            if app.dirty {
                app.warn("unsaved changes (`:write` to save, `Q` or `:quit!` to force)");
            } else {
                app.should_quit = true;
            }
        }
        KeyCode::Char('Q') => {
            // Force-quit: discard unsaved changes without prompt.
            app.should_quit = true;
        }
        KeyCode::Char(' ') => {
            app.playback.toggle();
            let msg = if app.playback.playing { "play" } else { "pause" };
            app.info(msg);
        }
        KeyCode::Left | KeyCode::Char('h') => app.nudge(-step),
        KeyCode::Right | KeyCode::Char('l') => app.nudge(step),
        KeyCode::Char('H') => app.nudge(-big),
        KeyCode::Char('L') => app.nudge(big),
        KeyCode::Home => app.seek(0.0),
        KeyCode::End => app.seek(app.duration()),
        KeyCode::Char('[') => app.set_mark_in(),
        KeyCode::Char(']') => app.set_mark_out(),
        KeyCode::Char('x') => app.clear_marks(),
        KeyCode::Char('u') => {
            app.undo();
        }
        KeyCode::Char('U') => {
            app.redo();
        }
        KeyCode::Char('r') if mods.contains(KeyModifiers::CONTROL) => {
            app.redo();
        }
        KeyCode::Char('d') => {
            // Equivalent to :cut — operate on the current selection.
            let (a, b) = app.selection();
            app.push_undo();
            let removed = edit::cut(&mut app.cast, a, b);
            app.clear_marks();
            app.reindex();
            let msg = format!("cut {:.2}-{:.2}s ({} events removed)", a, b, removed);
            app.info(msg);
        }
        KeyCode::Char('m') => app.open_marker_input(),
        KeyCode::Char('M') => app.open_metadata(),
        KeyCode::Char(',') => {
            app.playback.speed = (app.playback.speed * 0.5).max(0.125);
            let msg = format!("speed ×{:.3}", app.playback.speed);
            app.info(msg);
        }
        KeyCode::Char('.') => {
            app.playback.speed = (app.playback.speed * 2.0).min(16.0);
            let msg = format!("speed ×{:.3}", app.playback.speed);
            app.info(msg);
        }
        KeyCode::Char('=') | KeyCode::Char('1') => {
            app.playback.speed = 1.0;
            app.info("speed ×1");
        }
        KeyCode::Char(':') => {
            app.mode = Mode::Command;
            app.command_buf.clear();
            app.palette_highlight = None;
            app.palette_prefix = None;
            app.palette_scroll = 0;
            app.history_pos = None;
            app.saved_buf.clear();
        }
        KeyCode::Char('/') => {
            app.mode = Mode::Search;
            app.search_buf.clear();
        }
        KeyCode::Esc => {
            if app.search.is_some() {
                app.search = None;
                app.info("highlight cleared");
            }
        }
        KeyCode::Char('n') => step_search(app, 1),
        KeyCode::Char('N') => step_search(app, -1),
        KeyCode::Char('T') => {
            // Move the thumbnail timestamp to the playhead.
            let t = app.playback.current_time;
            app.push_undo();
            app.cast.header.thumbnail = Some(t);
            app.dirty = true;
            let msg = format!("thumbnail @ {:.2}s", t);
            app.info(msg);
        }
        KeyCode::Char('>') => {
            let r = command::seek_to_chapter(app, true);
            apply_chapter_result(app, r);
        }
        KeyCode::Char('<') => {
            let r = command::seek_to_chapter(app, false);
            apply_chapter_result(app, r);
        }
        _ => {}
    }
}

fn apply_chapter_result(app: &mut App, r: command::CommandResult) {
    match r {
        command::CommandResult::Ok(s) => app.info(s),
        command::CommandResult::Warn(s) => app.warn(s),
        command::CommandResult::Err(s) => app.error(s),
        command::CommandResult::Quit => {}
    }
}

/// Step through the active SearchState's match list by `delta` (1 for `n`, -1 for `N`).
/// Same-event matches advance without seeking; otherwise the playhead jumps.
pub fn step_search(app: &mut App, delta: i32) {
    let info = if let Some(s) = app.search.as_mut() {
        let new_i = (s.current as i32) + delta;
        if new_i < 0 || (new_i as usize) >= s.matches.len() {
            None
        } else {
            s.current = new_i as usize;
            let m = s.current_match();
            Some((m.time, s.query.clone(), s.current + 1, s.matches.len(), delta))
        }
    } else {
        app.warn("no previous search (press '/' to search)");
        return;
    };
    match info {
        Some((t, q, cur, total, d)) => {
            if (t - app.playback.current_time).abs() > 1e-3 {
                app.seek(t);
            }
            let arrow = if d >= 0 { '→' } else { '←' };
            let msg = format!("{} {:?} ({}/{})", arrow, q, cur, total);
            app.info(msg);
        }
        None => {
            let label = if delta >= 0 { "no further match" } else { "no earlier match" };
            app.warn(label);
        }
    }
}

fn handle_command_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    match code {
        KeyCode::Esc => {
            app.mode = Mode::Normal;
            app.command_buf.clear();
            app.palette_highlight = None;
            app.palette_prefix = None;
            app.history_pos = None;
            app.saved_buf.clear();
        }
        KeyCode::Enter => {
            if let Some(i) = app.palette_highlight {
                let prefix = palette_filter_prefix(app);
                let suggestions = command::suggestions(&prefix);
                if let Some(spec) = suggestions.get(i).copied() {
                    app.palette_prefix = None;
                    if spec.needs_args {
                        // Write the name + space and stay in command mode waiting for args.
                        app.command_buf.set(format!("{} ", spec.name));
                        app.palette_highlight = None;
                    } else {
                        // No args needed — execute immediately.
                        app.command_buf.set(spec.name);
                        app.palette_highlight = None;
                        execute_command_buf(app);
                    }
                }
            } else {
                execute_command_buf(app);
            }
        }
        KeyCode::Tab => cycle_palette(app, 1, true),
        KeyCode::BackTab => cycle_palette(app, -1, true),
        KeyCode::Down => {
            if app.palette_highlight.is_some() {
                cycle_palette(app, 1, false);
            } else {
                history_step(app, 1);
            }
        }
        KeyCode::Up => {
            if app.palette_highlight.is_some() {
                cycle_palette(app, -1, false);
            } else {
                history_step(app, -1);
            }
        }
        KeyCode::Left => app.command_buf.left(),
        KeyCode::Right => app.command_buf.right(),
        KeyCode::Home => app.command_buf.home(),
        KeyCode::End => app.command_buf.end(),
        KeyCode::Delete => {
            app.command_buf.delete();
            on_command_edit(app);
        }
        KeyCode::Backspace => {
            if mods.contains(KeyModifiers::ALT) {
                app.command_buf.kill_word_back();
            } else {
                app.command_buf.backspace();
            }
            on_command_edit(app);
        }
        KeyCode::Char('w') if mods.contains(KeyModifiers::CONTROL) => {
            app.command_buf.kill_word_back();
            on_command_edit(app);
        }
        KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
            app.command_buf.kill_to_home();
            on_command_edit(app);
        }
        KeyCode::Char('k') if mods.contains(KeyModifiers::CONTROL) => {
            app.command_buf.kill_to_end();
            on_command_edit(app);
        }
        KeyCode::Char('a') if mods.contains(KeyModifiers::CONTROL) => app.command_buf.home(),
        KeyCode::Char('e') if mods.contains(KeyModifiers::CONTROL) => app.command_buf.end(),
        KeyCode::Char('b') if mods.contains(KeyModifiers::CONTROL) => app.command_buf.left(),
        KeyCode::Char('f') if mods.contains(KeyModifiers::CONTROL) => app.command_buf.right(),
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
            app.command_buf.insert(c);
            on_command_edit(app);
        }
        _ => {}
    }
}

/// Buffer just changed (typed/deleted) — invalidate the palette filter and
/// history-cursor so the popup re-filters and ↑↓ reset to the live buffer.
fn on_command_edit(app: &mut App) {
    app.palette_highlight = None;
    app.palette_prefix = None;
    app.history_pos = None;
}

/// The prefix the palette popup is showing suggestions for. While the user is
/// cycling (palette_prefix is Some), it's the frozen prefix from when they
/// started cycling; otherwise it's just the leading command-word of the buffer.
pub fn palette_filter_prefix(app: &App) -> String {
    app.palette_prefix.clone().unwrap_or_else(|| {
        app.command_buf
            .as_str()
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string()
    })
}

/// Cycle the palette highlight by `delta` and write the selected suggestion
/// into `command_buf`. The popup's filter is frozen to the prefix the user
/// had typed at the moment they started cycling, so flipping through options
/// doesn't shrink the list. If `force_start` is true and no highlight is
/// active, this seeds it (forward = 0, backward = last).
fn cycle_palette(app: &mut App, delta: i32, force_start: bool) {
    // Only cycle when the command word is still being chosen (no space yet)
    // — once args are being typed, tab/arrows shouldn't reach into the palette.
    if app.command_buf.as_str().contains(' ') {
        return;
    }
    // Freeze the filter to whatever was typed at the start of cycling.
    if app.palette_prefix.is_none() && app.palette_highlight.is_none() {
        app.palette_prefix = Some(app.command_buf.as_str().to_string());
    }
    let prefix = palette_filter_prefix(app);
    let suggestions = command::suggestions(&prefix);
    if suggestions.is_empty() {
        return;
    }
    let n = suggestions.len() as i32;
    let next = match app.palette_highlight {
        None => {
            if !force_start {
                return;
            }
            if delta >= 0 { 0 } else { n - 1 }
        }
        Some(i) => (i as i32 + delta).rem_euclid(n),
    };
    app.palette_highlight = Some(next as usize);
    app.command_buf.set(suggestions[next as usize].name);
    // Keep the highlight in view as the list scrolls.
    let visible = palette_visible_count();
    let next_usize = next as usize;
    if next_usize < app.palette_scroll {
        app.palette_scroll = next_usize;
    } else if next_usize >= app.palette_scroll + visible {
        app.palette_scroll = next_usize + 1 - visible;
    }
}

/// Number of suggestion rows the popup shows at once. Kept here (not in ui.rs)
/// so the cycle handler can update scroll position consistently. If the popup
/// renders fewer rows due to a small terminal, the highlight will still be in
/// the rendered window because we cap rendering at this number from the top.
pub const fn palette_visible_count() -> usize {
    10
}

fn history_step(app: &mut App, delta: i32) {
    if app.command_history.is_empty() {
        return;
    }
    let h = &app.command_history;
    match app.history_pos {
        None => {
            if delta < 0 {
                // Entering history: save current buffer first.
                app.saved_buf = app.command_buf.as_str().to_string();
                let idx = h.len() - 1;
                app.history_pos = Some(idx);
                app.command_buf.set(h[idx].as_str());
            }
            // delta > 0 at the live buffer is a no-op.
        }
        Some(i) => {
            let new_i = (i as i32) + delta;
            if new_i < 0 {
                app.history_pos = Some(0);
                app.command_buf.set(h[0].as_str());
            } else if (new_i as usize) >= h.len() {
                // Past the most recent → return to the live buffer.
                app.history_pos = None;
                app.command_buf.set(std::mem::take(&mut app.saved_buf));
            } else {
                app.history_pos = Some(new_i as usize);
                app.command_buf.set(h[new_i as usize].as_str());
            }
        }
    }
}

fn execute_command_buf(app: &mut App) {
    let line = app.command_buf.take();
    app.palette_highlight = None;
    app.history_pos = None;
    app.saved_buf.clear();
    app.mode = Mode::Normal;
    let trimmed = line.trim();
    if !trimmed.is_empty() && app.command_history.last().map(|s| s != trimmed).unwrap_or(true) {
        app.command_history.push(trimmed.to_string());
    }
    match command::execute(app, &line) {
        command::CommandResult::Ok(msg) => {
            if !msg.is_empty() {
                app.info(msg);
            }
        }
        command::CommandResult::Warn(msg) => app.warn(msg),
        command::CommandResult::Err(msg) => app.error(format!("error: {}", msg)),
        command::CommandResult::Quit => app.should_quit = true,
    }
}

fn handle_search_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    match code {
        KeyCode::Esc => {
            app.mode = Mode::Normal;
            app.search_buf.clear();
        }
        KeyCode::Enter => {
            let q = app.search_buf.take();
            app.mode = Mode::Normal;
            if q.is_empty() {
                app.info("search cancelled");
                return;
            }
            begin_search(app, q, search::SearchMode::Regex);
        }
        KeyCode::Left => app.search_buf.left(),
        KeyCode::Right => app.search_buf.right(),
        KeyCode::Home => app.search_buf.home(),
        KeyCode::End => app.search_buf.end(),
        KeyCode::Delete => app.search_buf.delete(),
        KeyCode::Backspace => {
            if mods.contains(KeyModifiers::ALT) {
                app.search_buf.kill_word_back();
            } else {
                app.search_buf.backspace();
            }
        }
        KeyCode::Char('w') if mods.contains(KeyModifiers::CONTROL) => {
            app.search_buf.kill_word_back();
        }
        KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
            app.search_buf.kill_to_home();
        }
        KeyCode::Char('k') if mods.contains(KeyModifiers::CONTROL) => {
            app.search_buf.kill_to_end();
        }
        KeyCode::Char('a') if mods.contains(KeyModifiers::CONTROL) => app.search_buf.home(),
        KeyCode::Char('e') if mods.contains(KeyModifiers::CONTROL) => app.search_buf.end(),
        KeyCode::Char('b') if mods.contains(KeyModifiers::CONTROL) => app.search_buf.left(),
        KeyCode::Char('f') if mods.contains(KeyModifiers::CONTROL) => app.search_buf.right(),
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => app.search_buf.insert(c),
        _ => {}
    }
}

/// Run a fresh search: compile the query, compute all matches, point
/// `current` at index 0, seek to that match's time. Called from `/` and
/// from `:search` / `:search-re`.
pub fn begin_search(app: &mut App, query: String, mode: search::SearchMode) {
    let regex = search::compile(&query, mode);
    let matches = search::matches_with_regex(&app.cast, &regex);
    if matches.is_empty() {
        app.search = None;
        let label = match mode {
            search::SearchMode::Literal => "no match",
            search::SearchMode::Regex => "no regex match",
        };
        app.warn(format!("{} for {:?}", label, query));
        return;
    }
    let first = matches[0];
    let total = matches.len();
    app.search = Some(app::SearchState {
        query: query.clone(),
        mode,
        regex,
        matches,
        current: 0,
    });
    app.seek(first.time);
    app.info(format!("→ /{}/ (1/{})  (n/N for next/prev)", query, total));
    let _ = mode; // mode kept on SearchState for the regex; no separate label needed
}

fn handle_metadata_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    // When the focused row is in edit mode, send navigation/editing keys to the
    // row's LineEditor so the user can move the cursor mid-buffer. Tab/↑↓ still
    // switch rows (matches the prior nav-mode behavior).
    if let Some(editor) = app.metadata.as_mut() {
        if editor.editing {
            let handled = match code {
                KeyCode::Left => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.left(); }
                    true
                }
                KeyCode::Right => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.right(); }
                    true
                }
                KeyCode::Home => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.home(); }
                    true
                }
                KeyCode::End => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.end(); }
                    true
                }
                KeyCode::Delete => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.delete(); }
                    true
                }
                KeyCode::Char('w') if mods.contains(KeyModifiers::CONTROL) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.kill_word_back(); }
                    true
                }
                KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.kill_to_home(); }
                    true
                }
                KeyCode::Char('k') if mods.contains(KeyModifiers::CONTROL) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.kill_to_end(); }
                    true
                }
                KeyCode::Char('a') if mods.contains(KeyModifiers::CONTROL) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.home(); }
                    true
                }
                KeyCode::Char('e') if mods.contains(KeyModifiers::CONTROL) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.end(); }
                    true
                }
                KeyCode::Char('b') if mods.contains(KeyModifiers::CONTROL) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.left(); }
                    true
                }
                KeyCode::Char('f') if mods.contains(KeyModifiers::CONTROL) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.right(); }
                    true
                }
                KeyCode::Backspace if mods.contains(KeyModifiers::ALT) => {
                    if let Some(ed) = editor.focused_editor_mut() { ed.kill_word_back(); }
                    true
                }
                _ => false,
            };
            if handled {
                return;
            }
        }
    }
    match code {
        KeyCode::Esc => {
            // First Esc exits edit mode (if active); a second closes the modal.
            if let Some(e) = app.metadata.as_mut() {
                if e.editing {
                    e.editing = false;
                    return;
                }
            }
            app.close_metadata();
        }
        KeyCode::Tab | KeyCode::Down => {
            if let Some(e) = app.metadata.as_mut() {
                e.next();
            }
        }
        KeyCode::BackTab | KeyCode::Up => {
            if let Some(e) = app.metadata.as_mut() {
                e.prev();
            }
        }
        KeyCode::Enter => {
            // In edit mode: Enter just exits edit mode (parallels Esc).
            // In nav mode: apply all + close.
            if let Some(e) = app.metadata.as_mut() {
                if e.editing {
                    e.editing = false;
                    return;
                }
            }
            let mut editor = match app.metadata.take() {
                Some(e) => e,
                None => return,
            };
            // Capture pre-edit state so the whole metadata commit is one undo
            // step (header field changes + chapter add/rename/delete).
            app.push_undo();
            let result = editor.commit_all(&mut app.cast);
            match result {
                Ok(()) => {
                    app.dirty = true;
                    let dim_changed = app.vt.size()
                        != (
                            app.cast.header.width as usize,
                            app.cast.header.height as usize,
                        );
                    if dim_changed {
                        app.reindex();
                    }
                    app.mode = Mode::Normal;
                    app.info("metadata applied");
                }
                Err(e) => {
                    editor.error = Some(e.clone());
                    app.error(format!("error: {}", e));
                    app.metadata = Some(editor);
                }
            }
        }
        KeyCode::Backspace => {
            if let Some(e) = app.metadata.as_mut() {
                e.pop_char();
            }
        }
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
            if let Some(e) = app.metadata.as_mut() {
                if e.editing {
                    e.push_char(c);
                } else {
                    // Nav mode commands — same set on fields and chapters,
                    // except `d` only deletes chapters.
                    match c {
                        'j' => e.next(),
                        'k' => e.prev(),
                        'e' => e.editing = true,
                        'd' if e.focused_chapter().is_some() => {
                            if let Some(t) = e.delete_focused_chapter() {
                                let msg = format!("chapter @ {:.2}s deleted", t);
                                app.info(msg);
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}

fn handle_marker_input_key(app: &mut App, code: KeyCode, mods: KeyModifiers) {
    match code {
        KeyCode::Esc => {
            app.mode = Mode::Normal;
            app.marker_input_buf.clear();
            app.info("marker cancelled");
        }
        KeyCode::Enter => {
            let label = app.marker_input_buf.take();
            let t = app.marker_input_time;
            app.mode = Mode::Normal;
            app.push_undo();
            app.cast.events.push(cast::Event {
                time: t,
                kind: cast::EventKind::Marker,
                data: label.clone(),
            });
            app.cast
                .events
                .sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
            app.dirty = true;
            app.reindex();
            let msg = if label.is_empty() {
                format!("marker @ {:.2}s", t)
            } else {
                format!("marker @ {:.2}s: {:?}", t, label)
            };
            app.info(msg);
        }
        KeyCode::Left => app.marker_input_buf.left(),
        KeyCode::Right => app.marker_input_buf.right(),
        KeyCode::Home => app.marker_input_buf.home(),
        KeyCode::End => app.marker_input_buf.end(),
        KeyCode::Delete => app.marker_input_buf.delete(),
        KeyCode::Backspace => {
            if mods.contains(KeyModifiers::ALT) {
                app.marker_input_buf.kill_word_back();
            } else {
                app.marker_input_buf.backspace();
            }
        }
        KeyCode::Char('w') if mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.kill_word_back();
        }
        KeyCode::Char('u') if mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.kill_to_home();
        }
        KeyCode::Char('k') if mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.kill_to_end();
        }
        KeyCode::Char('a') if mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.home();
        }
        KeyCode::Char('e') if mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.end();
        }
        KeyCode::Char('b') if mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.left();
        }
        KeyCode::Char('f') if mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.right();
        }
        KeyCode::Char(c) if !mods.contains(KeyModifiers::CONTROL) => {
            app.marker_input_buf.insert(c);
        }
        _ => {}
    }
}

fn handle_mouse(app: &mut App, m: event::MouseEvent) {
    let down_or_drag = matches!(
        m.kind,
        MouseEventKind::Down(_) | MouseEventKind::Drag(_)
    );
    if !down_or_drag {
        return;
    }
    if let Some(rect) = app.timeline_rect {
        if m.row >= rect.y && m.row < rect.y + rect.height && m.column >= rect.x
            && m.column < rect.x + rect.width
        {
            let col = (m.column - rect.x) as f64;
            let w = rect.width.max(1) as f64;
            let t = app.duration() * (col / w);
            app.seek(t);
        }
    }
}

fn print_info(cast: &Cast) -> Result<()> {
    use snapshot::SnapshotIndex;
    use std::time::Instant;
    let t0 = Instant::now();
    let idx = SnapshotIndex::build(cast, 2.0);
    let build_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let total = cast.events.len();
    let output = cast
        .events
        .iter()
        .filter(|e| matches!(e.kind, cast::EventKind::Output))
        .count();
    let resize = cast
        .events
        .iter()
        .filter(|e| matches!(e.kind, cast::EventKind::Resize))
        .count();
    println!("dimensions: {}x{}", cast.header.width, cast.header.height);
    if let Some(title) = &cast.header.title {
        println!("title: {}", title);
    }
    println!("duration: {:.3}s", cast.duration());
    println!("events: {} ({} output, {} resize)", total, output, resize);
    println!(
        "snapshots: {} (built in {:.1}ms)",
        idx.snapshots.len(),
        build_ms
    );
    // Microbenchmark: time 10 seeks evenly across the cast.
    let mut total_seek_us = 0u128;
    let n = 10;
    for i in 0..n {
        let t = (i as f64 / n as f64) * cast.duration();
        let t0 = Instant::now();
        let _ = idx.vt_at(cast, t);
        total_seek_us += t0.elapsed().as_micros();
    }
    println!(
        "seek: avg {:.2}ms over {} samples",
        (total_seek_us as f64 / n as f64) / 1000.0,
        n
    );
    // Replay to the end and dump VISIBLE viewport (scrollback would dominate).
    let vt = idx.vt_at(cast, cast.duration());
    println!("--- final viewport ---");
    for (i, line) in vt.view().enumerate() {
        let text = line.text();
        let trimmed = text.trim_end();
        if !trimmed.is_empty() {
            println!("{:>2} | {}", i, trimmed);
        }
    }
    Ok(())
}
