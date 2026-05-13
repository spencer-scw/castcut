use crate::cast::{Cast, Event, Header};
use crate::line_editor::LineEditor;
use crate::metadata::Editor as MetadataEditor;
use crate::playback::Playback;
pub use crate::search::{Match, SearchMode};
use regex::Regex;
use crate::snapshot::SnapshotIndex;
use crate::timeline::DensityBins;
use avt::Vt;
use ratatui::layout::Rect;
use std::path::PathBuf;

/// Active search results plus a cursor into them. `n`/`N` move `current`;
/// pressing `/` builds a new one. `current` is always a valid index into
/// `matches` (which is non-empty by construction).
#[derive(Debug, Clone)]
pub struct SearchState {
    pub query: String,
    pub mode: SearchMode,
    /// Compiled regex used for both navigation and viewport highlighting.
    pub regex: Regex,
    pub matches: Vec<Match>,
    pub current: usize,
}

impl SearchState {
    pub fn current_match(&self) -> Match {
        self.matches[self.current]
    }
}

const UNDO_DEPTH: usize = 32;

#[derive(Clone)]
struct UndoFrame {
    header: Header,
    events: Vec<Event>,
    mark_in: Option<f64>,
    mark_out: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Command,
    Metadata,
    Search,
    /// Centered modal that prompts for a chapter marker label.
    MarkerInput,
}

/// Severity tag on the status-line message. Drives the foreground color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusKind {
    #[default]
    Info,
    Warn,
    Error,
}

pub struct App {
    pub cast: Cast,
    pub vt: Vt,
    pub snapshots: SnapshotIndex,
    pub bins: DensityBins,
    pub playback: Playback,
    pub mode: Mode,
    pub mark_in: Option<f64>,
    pub mark_out: Option<f64>,
    pub command_buf: LineEditor,
    /// When `Some(i)`, the i-th filtered command suggestion is "active":
    /// shown highlighted, and Enter commits it instead of executing.
    pub palette_highlight: Option<usize>,
    /// Prefix the user had typed when they first started cycling the palette.
    /// While `Some`, the popup keeps showing this filter even though the
    /// command buffer has been replaced with the highlighted suggestion.
    /// Cleared when the user edits the buffer (typing/backspace) so a fresh
    /// edit re-filters.
    pub palette_prefix: Option<String>,
    /// First-visible index in the palette popup when the list overflows the
    /// popup height. Adjusted in cycle_palette to keep the highlight visible.
    pub palette_scroll: usize,
    /// Most-recent-last list of executed commands.
    pub command_history: Vec<String>,
    /// Position from the start of `command_history` when navigating with ↑↓.
    /// `None` means we're editing the live buffer (not in history nav).
    pub history_pos: Option<usize>,
    /// What was in `command_buf` before the user started ↑/↓ history nav.
    pub saved_buf: String,
    pub search_buf: LineEditor,
    /// Active search (query + match list + cursor). `None` means no search has
    /// been performed (or it was cleared).
    pub search: Option<SearchState>,
    /// Buffer + target time for the chapter-marker prompt modal.
    pub marker_input_buf: LineEditor,
    pub marker_input_time: f64,
    pub seek_step: f64,
    pub status: String,
    pub status_kind: StatusKind,
    pub source_path: PathBuf,
    pub dirty: bool,
    pub should_quit: bool,
    /// Captured by the UI each frame so the mouse handler can do an exact
    /// column→time conversion against the timeline strip.
    pub timeline_rect: Option<Rect>,
    pub metadata: Option<MetadataEditor>,
    undo: Vec<UndoFrame>,
    redo: Vec<UndoFrame>,
}

impl App {
    pub fn new(cast: Cast, source_path: PathBuf) -> Self {
        let snapshots = SnapshotIndex::build(&cast, 2.0);
        let bins = DensityBins::build(&cast, 200);
        let vt = Vt::new(cast.header.width as usize, cast.header.height as usize);
        App {
            cast,
            vt,
            snapshots,
            bins,
            playback: Playback::new(),
            mode: Mode::Normal,
            mark_in: None,
            mark_out: None,
            command_buf: LineEditor::new(),
            palette_highlight: None,
            palette_prefix: None,
            palette_scroll: 0,
            command_history: Vec::new(),
            history_pos: None,
            saved_buf: String::new(),
            search_buf: LineEditor::new(),
            search: None,
            marker_input_buf: LineEditor::new(),
            marker_input_time: 0.0,
            seek_step: 1.0,
            status: "loaded".to_string(),
            status_kind: StatusKind::Info,
            source_path,
            dirty: false,
            should_quit: false,
            timeline_rect: None,
            metadata: None,
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    /// Set the status line to `s` with severity Info (default green/white).
    pub fn info<S: Into<String>>(&mut self, s: S) {
        self.status = s.into();
        self.status_kind = StatusKind::Info;
    }

    /// Set the status line to `s` with severity Warn (yellow). Use for soft
    /// no-ops ("nothing to undo", "no further match") and unsaved-buffer guards.
    pub fn warn<S: Into<String>>(&mut self, s: S) {
        self.status = s.into();
        self.status_kind = StatusKind::Warn;
    }

    /// Set the status line to `s` with severity Error (red). Use for failed
    /// commands and validation errors.
    pub fn error<S: Into<String>>(&mut self, s: S) {
        self.status = s.into();
        self.status_kind = StatusKind::Error;
    }

    /// Open the metadata editor, seeding its buffers from the current header
    /// and the current chapter marker list.
    pub fn open_metadata(&mut self) {
        self.metadata = Some(MetadataEditor::new(&self.cast));
        self.mode = Mode::Metadata;
    }

    /// Open the chapter-marker prompt modal, anchored at the current playhead.
    pub fn open_marker_input(&mut self) {
        self.marker_input_buf = LineEditor::new();
        self.marker_input_time = self.playback.current_time;
        self.mode = Mode::MarkerInput;
    }

    pub fn close_metadata(&mut self) {
        self.metadata = None;
        self.mode = Mode::Normal;
    }

    /// Capture current edit-relevant state into the undo stack. Call before
    /// any destructive mutation of `cast.header`, `cast.events`, or marks.
    pub fn push_undo(&mut self) {
        if self.undo.len() >= UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.undo.push(self.snapshot_frame());
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(frame) = self.undo.pop() else {
            self.warn("nothing to undo");
            return false;
        };
        self.redo.push(self.snapshot_frame());
        self.restore_frame(frame);
        self.info("undo");
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(frame) = self.redo.pop() else {
            self.warn("nothing to redo");
            return false;
        };
        self.undo.push(self.snapshot_frame());
        self.restore_frame(frame);
        self.info("redo");
        true
    }

    fn snapshot_frame(&self) -> UndoFrame {
        UndoFrame {
            header: self.cast.header.clone(),
            events: self.cast.events.clone(),
            mark_in: self.mark_in,
            mark_out: self.mark_out,
        }
    }

    fn restore_frame(&mut self, frame: UndoFrame) {
        self.cast.header = frame.header;
        self.cast.events = frame.events;
        self.mark_in = frame.mark_in;
        self.mark_out = frame.mark_out;
        self.reindex();
    }

    pub fn duration(&self) -> f64 {
        self.cast.duration()
    }

    /// Hard seek: rebuild the VT from the nearest snapshot and replay forward.
    pub fn seek(&mut self, target: f64) {
        let t = target.clamp(0.0, self.duration());
        self.vt = self.snapshots.vt_at(&self.cast, t);
        self.playback.current_time = t;
        // Rewind next_idx to the first event strictly past t.
        self.playback.next_idx = self
            .cast
            .events
            .partition_point(|e| e.time <= t);
        self.playback.reset_clock();
    }

    /// Step playhead by `delta` seconds (positive or negative).
    pub fn nudge(&mut self, delta: f64) {
        self.seek(self.playback.current_time + delta);
    }

    /// Rebuild snapshot index and density bins. Call after any destructive edit.
    pub fn reindex(&mut self) {
        self.snapshots = SnapshotIndex::build(&self.cast, 2.0);
        self.bins = DensityBins::build(&self.cast, 200);
        // Clamp playhead to (possibly) shorter duration.
        let t = self.playback.current_time.min(self.duration());
        self.seek(t);
        self.dirty = true;
    }

    pub fn set_mark_in(&mut self) {
        self.mark_in = Some(self.playback.current_time);
        let msg = format!("mark in @ {:.2}s", self.playback.current_time);
        self.info(msg);
    }

    pub fn set_mark_out(&mut self) {
        self.mark_out = Some(self.playback.current_time);
        let msg = format!("mark out @ {:.2}s", self.playback.current_time);
        self.info(msg);
    }

    pub fn clear_marks(&mut self) {
        self.mark_in = None;
        self.mark_out = None;
        self.info("marks cleared");
    }

    /// Resolved selection [in, out) using marks if present; otherwise full duration.
    pub fn selection(&self) -> (f64, f64) {
        let a = self.mark_in.unwrap_or(0.0);
        let b = self.mark_out.unwrap_or(self.duration());
        if a <= b { (a, b) } else { (b, a) }
    }
}
