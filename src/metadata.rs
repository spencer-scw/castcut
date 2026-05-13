//! Form-style editor for the cast header + chapter marker list.
//! Toggle from Normal mode with `M`. Tab/↑↓ cycles focus; type to edit;
//! Enter commits the focused field/chapter back into the cast; Esc closes.

use crate::cast::{Cast, EventKind, Header};
use crate::line_editor::LineEditor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Title,
    Description,
    IdleTimeLimit,
    Width,
    Height,
    Thumbnail,
    Speed,
}

impl Field {
    pub const ALL: &'static [Field] = &[
        Field::Title,
        Field::Description,
        Field::IdleTimeLimit,
        Field::Width,
        Field::Height,
        Field::Thumbnail,
        Field::Speed,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "title",
            Field::Description => "description",
            Field::IdleTimeLimit => "idle_time_limit",
            Field::Width => "width",
            Field::Height => "height",
            Field::Thumbnail => "thumbnail",
            Field::Speed => "speed",
        }
    }
}

/// A chapter marker captured at modal-open time, edited inline.
#[derive(Debug, Clone)]
pub struct ChapterEntry {
    /// Index in `cast.events` at the time the editor was opened.
    pub event_idx: usize,
    pub time: f64,
    pub label: LineEditor,
}

pub struct Editor {
    pub focus: usize,
    pub field_buffers: Vec<LineEditor>,
    pub chapters: Vec<ChapterEntry>,
    pub error: Option<String>,
    /// True only while the focused row is in edit mode (typing modifies its
    /// buffer/label). Toggled by `e` on a row, or Enter/Esc to leave.
    pub editing: bool,
}

impl Editor {
    pub fn new(cast: &Cast) -> Self {
        let header = &cast.header;
        let chapters: Vec<ChapterEntry> = cast
            .events
            .iter()
            .enumerate()
            .filter(|(_, e)| matches!(e.kind, EventKind::Marker))
            .map(|(i, e)| ChapterEntry {
                event_idx: i,
                time: e.time,
                label: LineEditor::from(e.data.clone()),
            })
            .collect();
        Editor {
            focus: 0,
            field_buffers: vec![
                LineEditor::from(header.title.clone().unwrap_or_default()),
                LineEditor::from(header.description.clone().unwrap_or_default()),
                LineEditor::from(
                    header
                        .idle_time_limit
                        .map(|v| format!("{}", v))
                        .unwrap_or_default(),
                ),
                LineEditor::from(header.width.to_string()),
                LineEditor::from(header.height.to_string()),
                LineEditor::from(
                    header
                        .thumbnail
                        .map(|v| format!("{}", v))
                        .unwrap_or_default(),
                ),
                LineEditor::from(header.speed.map(|v| format!("{}", v)).unwrap_or_default()),
            ],
            chapters,
            error: None,
            editing: false,
        }
    }

    /// The editor for the row currently focused — `None` if not in edit mode
    /// or if no row is focusable. Lets ui/main pump char/arrow keys without
    /// caring whether the focus is on a field or a chapter.
    pub fn focused_editor_mut(&mut self) -> Option<&mut LineEditor> {
        if !self.editing {
            return None;
        }
        if let Some(i) = self.focused_chapter() {
            Some(&mut self.chapters[i].label)
        } else {
            self.field_buffers.get_mut(self.focus)
        }
    }

    /// Total number of focusable rows (fields + chapters).
    pub fn slot_count(&self) -> usize {
        Field::ALL.len() + self.chapters.len()
    }

    pub fn next(&mut self) {
        let n = self.slot_count().max(1);
        self.focus = (self.focus + 1) % n;
        self.editing = false;
    }
    pub fn prev(&mut self) {
        let n = self.slot_count().max(1);
        self.focus = (self.focus + n - 1) % n;
        self.editing = false;
    }

    /// Delete the focused chapter. Adjusts focus to remain in bounds.
    pub fn delete_focused_chapter(&mut self) -> Option<f64> {
        let i = self.focused_chapter()?;
        let removed = self.chapters.remove(i);
        let n_fields = Field::ALL.len();
        let total = self.slot_count();
        if total == 0 {
            self.focus = 0;
        } else if self.focus >= total {
            self.focus = total - 1;
        }
        if self.chapters.is_empty() {
            self.focus = n_fields.saturating_sub(1);
        }
        self.editing = false;
        Some(removed.time)
    }

    /// Returns `Some(chapter_idx)` when focus is on a chapter row.
    pub fn focused_chapter(&self) -> Option<usize> {
        let nf = Field::ALL.len();
        if self.focus >= nf {
            Some(self.focus - nf)
        } else {
            None
        }
    }

    pub fn push_char(&mut self, c: char) {
        if let Some(ed) = self.focused_editor_mut() {
            ed.insert(c);
        }
    }
    pub fn pop_char(&mut self) {
        if let Some(ed) = self.focused_editor_mut() {
            ed.backspace();
        }
    }

    /// Apply every field + every chapter to `cast`. On the first validation
    /// error, returns the error and leaves any earlier-in-the-loop edits in
    /// place — the caller is expected to keep the modal open so the user can
    /// fix the offending field.
    pub fn commit_all(&mut self, cast: &mut Cast) -> Result<(), String> {
        for i in 0..Field::ALL.len() {
            if let Err(e) =
                apply_field(Field::ALL[i], self.field_buffers[i].as_str(), &mut cast.header)
            {
                self.focus = i;
                self.error = Some(e.clone());
                return Err(e);
            }
        }
        // Rebuild the chapter marker events from the (possibly trimmed) list.
        // We can't rely on the stashed event_idx values because deletes have
        // shifted everything around — drop all existing markers and re-add.
        cast.events
            .retain(|e| !matches!(e.kind, EventKind::Marker));
        for ch in &self.chapters {
            cast.events.push(crate::cast::Event {
                time: ch.time,
                kind: EventKind::Marker,
                data: ch.label.as_str().to_string(),
            });
        }
        cast.events
            .sort_by(|a, b| a.time.partial_cmp(&b.time).unwrap_or(std::cmp::Ordering::Equal));
        self.error = None;
        Ok(())
    }
}

/// Validate `value` against `field`'s type and write it into `header`.
fn apply_field(field: Field, value: &str, header: &mut Header) -> Result<(), String> {
    let buf = value.trim();
    match field {
        Field::Title => {
            header.title = if buf.is_empty() { None } else { Some(buf.to_string()) };
        }
        Field::Description => {
            header.description = if buf.is_empty() { None } else { Some(buf.to_string()) };
        }
        Field::IdleTimeLimit => {
            if buf.is_empty() {
                header.idle_time_limit = None;
            } else {
                let v: f64 = buf
                    .parse()
                    .map_err(|_| format!("idle_time_limit: not a number ({})", buf))?;
                if v < 0.0 {
                    return Err("idle_time_limit must be >= 0".into());
                }
                header.idle_time_limit = Some(v);
            }
        }
        Field::Width => {
            let v: u32 = buf
                .parse()
                .map_err(|_| format!("width: not a positive integer ({})", buf))?;
            if v == 0 {
                return Err("width must be > 0".into());
            }
            header.width = v;
        }
        Field::Height => {
            let v: u32 = buf
                .parse()
                .map_err(|_| format!("height: not a positive integer ({})", buf))?;
            if v == 0 {
                return Err("height must be > 0".into());
            }
            header.height = v;
        }
        Field::Thumbnail => {
            if buf.is_empty() {
                header.thumbnail = None;
            } else {
                let v: f64 = buf
                    .parse()
                    .map_err(|_| format!("thumbnail: not a number ({})", buf))?;
                if v < 0.0 {
                    return Err("thumbnail must be >= 0".into());
                }
                header.thumbnail = Some(v);
            }
        }
        Field::Speed => {
            if buf.is_empty() {
                header.speed = None;
            } else {
                let v: f64 = buf
                    .parse()
                    .map_err(|_| format!("speed: not a number ({})", buf))?;
                if v <= 0.0 {
                    return Err("speed must be > 0".into());
                }
                header.speed = Some(v);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::{Cast, Event, EventKind, Header};

    fn make_cast(events: Vec<Event>) -> Cast {
        Cast {
            header: Header::default(),
            events,
            source_version: 2,
        }
    }

    #[test]
    fn commit_all_applies_every_field() {
        let mut cast = make_cast(vec![]);
        let mut e = Editor::new(&cast);
        e.field_buffers[0].set("new title");
        e.field_buffers[1].set("a description");
        e.field_buffers[3].set("120"); // width
        e.field_buffers[5].set("3.5"); // thumbnail
        e.commit_all(&mut cast).unwrap();
        assert_eq!(cast.header.title.as_deref(), Some("new title"));
        assert_eq!(cast.header.description.as_deref(), Some("a description"));
        assert_eq!(cast.header.width, 120);
        assert_eq!(cast.header.thumbnail, Some(3.5));
    }

    #[test]
    fn empty_title_clears_field() {
        let mut cast = make_cast(vec![]);
        cast.header.title = Some("old".into());
        let mut e = Editor::new(&cast);
        e.field_buffers[0].set("");
        e.commit_all(&mut cast).unwrap();
        assert_eq!(cast.header.title, None);
    }

    #[test]
    fn invalid_width_aborts_with_focus_on_error() {
        let mut cast = make_cast(vec![]);
        let mut e = Editor::new(&cast);
        e.field_buffers[3].set("abc");
        let err = e.commit_all(&mut cast).unwrap_err();
        assert!(err.contains("width"));
        assert_eq!(cast.header.width, 80); // untouched
        assert_eq!(e.focus, 3); // focus moved to the bad field
        assert_eq!(e.error.as_deref(), Some(err.as_str()));
    }

    #[test]
    fn commit_all_renames_chapters() {
        let mut cast = make_cast(vec![Event {
            time: 5.0,
            kind: EventKind::Marker,
            data: "old".into(),
        }]);
        let mut e = Editor::new(&cast);
        e.chapters[0].label.set("renamed");
        e.commit_all(&mut cast).unwrap();
        assert_eq!(cast.events[0].data, "renamed");
    }

    #[test]
    fn deleting_a_chapter_removes_its_event_on_commit() {
        let mut cast = make_cast(vec![
            Event {
                time: 1.0,
                kind: EventKind::Output,
                data: "out".into(),
            },
            Event {
                time: 5.0,
                kind: EventKind::Marker,
                data: "keep me".into(),
            },
            Event {
                time: 10.0,
                kind: EventKind::Marker,
                data: "drop me".into(),
            },
        ]);
        let mut e = Editor::new(&cast);
        assert_eq!(e.chapters.len(), 2);
        // Focus the SECOND chapter (index 1 in chapters → focus 7+1 = 8).
        e.focus = Field::ALL.len() + 1;
        let removed_time = e.delete_focused_chapter().unwrap();
        assert_eq!(removed_time, 10.0);
        e.commit_all(&mut cast).unwrap();
        let markers: Vec<_> = cast
            .events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::Marker))
            .collect();
        assert_eq!(markers.len(), 1);
        assert_eq!(markers[0].time, 5.0);
        assert_eq!(markers[0].data, "keep me");
    }

    #[test]
    fn typing_requires_edit_mode_for_chapters_and_fields() {
        let cast = make_cast(vec![Event {
            time: 1.0,
            kind: EventKind::Marker,
            data: "name".into(),
        }]);
        let mut e = Editor::new(&cast);
        // Field (focus=0 → title): typing in nav mode is a no-op.
        e.push_char('X');
        assert_eq!(e.field_buffers[0].as_str(), "");
        e.editing = true;
        e.push_char('A');
        assert_eq!(e.field_buffers[0].as_str(), "A");
        // Chapter: same rule.
        e.editing = false;
        e.focus = Field::ALL.len();
        e.push_char('X');
        assert_eq!(e.chapters[0].label.as_str(), "name");
        e.editing = true;
        e.push_char('!');
        assert_eq!(e.chapters[0].label.as_str(), "name!");
    }
}
