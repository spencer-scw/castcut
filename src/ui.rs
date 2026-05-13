//! Ratatui rendering. One module for now — split later as widgets grow.

use crate::app::{App, Mode, StatusKind};
use crate::command;
use avt::Vt;
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Widget};

pub fn render(frame: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Min(0),    // viewport (or metadata)
            Constraint::Length(4), // timeline (border + ruler + density + border)
            Constraint::Length(1), // status
            Constraint::Length(1), // command line
        ])
        .split(frame.area());

    // Always render the viewport underneath — metadata is a modal overlay now.
    render_viewport(frame, chunks[0], app);
    render_timeline(frame, chunks[1], app);
    render_status(frame, chunks[2], app);
    render_command_line(frame, chunks[3], app);

    if app.mode == Mode::Metadata {
        render_metadata_modal(frame, chunks[0], app);
    }
    if app.mode == Mode::MarkerInput {
        render_marker_input_modal(frame, chunks[0], app);
    }
    if app.mode == Mode::Command {
        render_command_palette(frame, chunks[3], app);
    }
}

fn render_viewport(frame: &mut Frame, area: Rect, app: &App) {
    let title = format!(
        " {} ({}x{}) {} ",
        app.source_path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "<unnamed>".into()),
        app.cast.header.width,
        app.cast.header.height,
        if app.dirty { "[+]" } else { "" }
    );
    let block = Block::default().borders(Borders::ALL).title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let highlight = app.search.as_ref().map(|s| &s.regex);
    frame.render_widget(
        VtWidget {
            vt: &app.vt,
            highlight,
        },
        inner,
    );
}

/// Renders an avt::Vt cell grid into a Ratatui area, cropping/centering as needed.
pub struct VtWidget<'a> {
    vt: &'a Vt,
    /// If Some, every regex match in every visible line gets a yellow
    /// background overlay. With stream-based search the "current" match isn't
    /// tied to a screen position, so the status bar carries the k/N counter.
    highlight: Option<&'a regex::Regex>,
}

impl<'a> Widget for VtWidget<'a> {
    fn render(self, area: Rect, buf: &mut ratatui::buffer::Buffer) {
        let (cols, rows) = self.vt.size();
        let max_x = area.width as usize;
        let max_y = area.height as usize;
        for (row_i, line) in self.vt.view().enumerate() {
            if row_i >= rows.min(max_y) {
                break;
            }
            for (col_i, cell) in line.cells().iter().enumerate() {
                if col_i >= cols.min(max_x) {
                    break;
                }
                let x = area.x + col_i as u16;
                let y = area.y + row_i as u16;
                let buf_cell = &mut buf[(x, y)];
                buf_cell.set_char(cell.char());
                let style = cell_style(cell.pen());
                buf_cell.set_style(style);
            }
            // Search highlight overlay for this row.
            if let Some(re) = self.highlight {
                highlight_matches_on_row(buf, area, row_i as u16, line, re, max_x);
            }
        }
        // Cursor rendering — invert the cell at cursor position if visible.
        let cur = self.vt.cursor();
        if cur.visible && cur.col < max_x && cur.row < max_y {
            let x = area.x + cur.col as u16;
            let y = area.y + cur.row as u16;
            let buf_cell = &mut buf[(x, y)];
            buf_cell.set_style(buf_cell.style().add_modifier(Modifier::REVERSED));
        }
    }
}

/// Overlay a yellow background on every regex match in `line`'s cells.
fn highlight_matches_on_row(
    buf: &mut ratatui::buffer::Buffer,
    area: Rect,
    row: u16,
    line: &avt::Line,
    re: &regex::Regex,
    max_cols: usize,
) {
    let text: String = line.cells().iter().map(|c| c.char()).collect();
    let style = Style::default().bg(Color::Yellow).fg(Color::Black);
    for m in re.find_iter(&text) {
        let start_byte = m.start();
        let end_byte = m.end();
        if start_byte == end_byte {
            continue; // ignore zero-width matches
        }
        let start_col = text[..start_byte].chars().count();
        let match_chars = text[start_byte..end_byte].chars().count();
        for offset in 0..match_chars {
            let col = start_col + offset;
            if col >= max_cols {
                break;
            }
            let x = area.x + col as u16;
            let y = area.y + row;
            buf[(x, y)].set_style(style);
        }
    }
}

fn cell_style(pen: &avt::Pen) -> Style {
    let mut s = Style::default();
    if let Some(fg) = pen.foreground() {
        s = s.fg(avt_to_ratatui_color(fg));
    }
    if let Some(bg) = pen.background() {
        s = s.bg(avt_to_ratatui_color(bg));
    }
    let mut m = Modifier::empty();
    if pen.is_bold() {
        m |= Modifier::BOLD;
    }
    if pen.is_faint() {
        m |= Modifier::DIM;
    }
    if pen.is_italic() {
        m |= Modifier::ITALIC;
    }
    if pen.is_underline() {
        m |= Modifier::UNDERLINED;
    }
    if pen.is_strikethrough() {
        m |= Modifier::CROSSED_OUT;
    }
    if pen.is_blink() {
        m |= Modifier::SLOW_BLINK;
    }
    if pen.is_inverse() {
        m |= Modifier::REVERSED;
    }
    s.add_modifier(m)
}

fn avt_to_ratatui_color(c: avt::Color) -> Color {
    match c {
        avt::Color::Indexed(i) => Color::Indexed(i),
        avt::Color::RGB(rgb) => Color::Rgb(rgb.r, rgb.g, rgb.b),
    }
}

fn render_timeline(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default().borders(Borders::ALL).title(" timeline ");
    let inner = block.inner(area);
    app.timeline_rect = Some(inner);
    frame.render_widget(block, area);
    // Split inner into ruler (top) + density strip (bottom).
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);
    let duration = app.duration();
    // Collect chapter marker times to draw on the ruler.
    let markers: Vec<f64> = app
        .cast
        .events
        .iter()
        .filter(|e| matches!(e.kind, crate::cast::EventKind::Marker))
        .map(|e| e.time)
        .collect();
    frame.render_widget(
        TimelineRuler {
            duration,
            cur: app.playback.current_time,
            mark_in: app.mark_in,
            mark_out: app.mark_out,
            markers: &markers,
            thumbnail: app.cast.header.thumbnail,
        },
        rows[0],
    );
    frame.render_widget(
        TimelineWidget {
            cur: app.playback.current_time,
            duration,
            mark_in: app.mark_in,
            mark_out: app.mark_out,
            bytes: &app.bins.bytes,
            max_bytes: app.bins.max_bytes(),
        },
        rows[1],
    );
}

struct TimelineRuler<'a> {
    duration: f64,
    cur: f64,
    mark_in: Option<f64>,
    mark_out: Option<f64>,
    markers: &'a [f64],
    thumbnail: Option<f64>,
}

impl<'a> Widget for TimelineRuler<'a> {
    fn render(self, area: Rect, buf: &mut ratatui::buffer::Buffer) {
        let w = area.width as usize;
        if w == 0 || self.duration <= 0.0 {
            return;
        }
        // Pick a tick interval that lands roughly every ~10 columns.
        let secs_per_col = self.duration / w as f64;
        let candidates = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0];
        let label_step = candidates
            .iter()
            .copied()
            .find(|&s| s / secs_per_col >= 10.0)
            .unwrap_or(*candidates.last().unwrap());
        for col in 0..w {
            let x = area.x + col as u16;
            let cell = &mut buf[(x, area.y)];
            cell.set_char(' ');
        }
        // Tick labels.
        let mut t = 0.0;
        while t <= self.duration + 1e-6 {
            let col = ((t / self.duration) * (w as f64 - 1.0)).round() as usize;
            let label = format_time(t);
            let start = col.min(w.saturating_sub(label.len()));
            for (i, ch) in label.chars().enumerate() {
                if start + i >= w {
                    break;
                }
                let x = area.x + (start + i) as u16;
                let cell = &mut buf[(x, area.y)];
                cell.set_char(ch);
                cell.set_style(Style::default().fg(Color::DarkGray));
            }
            t += label_step;
        }
        let time_to_col =
            |t: f64| -> u16 { ((t / self.duration) * (w as f64 - 1.0)).clamp(0.0, w as f64 - 1.0) as u16 };

        // Chapter markers — magenta diamonds. Drawn before selection so
        // selection brackets win on collision.
        let marker_style = Style::default()
            .fg(Color::Magenta)
            .add_modifier(Modifier::BOLD);
        for &t in self.markers {
            let cell = &mut buf[(area.x + time_to_col(t), area.y)];
            cell.set_char('\u{25C6}'); // ◆
            cell.set_style(marker_style);
        }

        // Thumbnail indicator — cyan T.
        if let Some(t) = self.thumbnail {
            let cell = &mut buf[(area.x + time_to_col(t), area.y)];
            cell.set_char('T');
            cell.set_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            );
        }

        // Selection brackets — green.
        let mark_style = Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD);
        if let Some(t) = self.mark_in {
            let cell = &mut buf[(area.x + time_to_col(t), area.y)];
            cell.set_char('[');
            cell.set_style(mark_style);
        }
        if let Some(t) = self.mark_out {
            let cell = &mut buf[(area.x + time_to_col(t), area.y)];
            cell.set_char(']');
            cell.set_style(mark_style);
        }
        // Playhead marker on the ruler — always visible regardless of marks.
        let cur_col = time_to_col(self.cur);
        let cell = &mut buf[(area.x + cur_col, area.y)];
        cell.set_char('\u{25BC}'); // ▼ pointing into the density strip below
        cell.set_style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        );
    }
}

fn format_time(t: f64) -> String {
    if t < 60.0 {
        format!("{:.0}s", t)
    } else if t < 3600.0 {
        let m = (t / 60.0) as u32;
        let s = (t - (m as f64) * 60.0).round() as u32;
        format!("{}m{:02}", m, s)
    } else {
        let h = (t / 3600.0) as u32;
        let m = ((t - (h as f64) * 3600.0) / 60.0) as u32;
        format!("{}h{:02}m", h, m)
    }
}

struct TimelineWidget<'a> {
    cur: f64,
    duration: f64,
    mark_in: Option<f64>,
    mark_out: Option<f64>,
    bytes: &'a [u32],
    max_bytes: u32,
}

impl<'a> Widget for TimelineWidget<'a> {
    fn render(self, area: Rect, buf: &mut ratatui::buffer::Buffer) {
        let w = area.width as usize;
        if w == 0 || self.duration <= 0.0 {
            return;
        }
        let bins = self.bytes;
        // Log-normalize so quiet stretches register visually next to bursts.
        let max_log = ((self.max_bytes as f64) + 1.0).ln().max(f64::EPSILON);
        for col in 0..w {
            let frac = col as f64 / w as f64;
            let bin_idx =
                ((frac * bins.len() as f64) as usize).min(bins.len().saturating_sub(1));
            let intensity = (bins[bin_idx] as f64 + 1.0).ln() / max_log;
            let ch = match (intensity * 8.0) as u8 {
                0 => ' ',
                1 => '\u{2581}',
                2 => '\u{2582}',
                3 => '\u{2583}',
                4 => '\u{2584}',
                5 => '\u{2585}',
                6 => '\u{2586}',
                7 => '\u{2587}',
                _ => '\u{2588}',
            };
            let x = area.x + col as u16;
            let y = area.y;
            let cell = &mut buf[(x, y)];
            cell.set_char(ch);
            cell.set_style(Style::default().fg(Color::DarkGray));
        }
        let time_to_col =
            |t: f64| -> u16 { ((t / self.duration) * (w as f64 - 1.0)).clamp(0.0, w as f64 - 1.0) as u16 };
        // Playhead on density row — drawn BEFORE marks so marks stay visible
        // when the playhead crosses one.
        let cur_col = area.x + time_to_col(self.cur);
        let cell = &mut buf[(cur_col, area.y)];
        cell.set_char('\u{2502}'); // │
        cell.set_style(
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        );
        // Marks: solid colored bars on top of the density strip.
        let mark_style = Style::default()
            .fg(Color::Green)
            .add_modifier(Modifier::BOLD);
        if let Some(t) = self.mark_in {
            let col = area.x + time_to_col(t);
            let cell = &mut buf[(col, area.y)];
            cell.set_char('\u{2590}'); // ▐ right half-block, hugs the inside of the selection
            cell.set_style(mark_style);
        }
        if let Some(t) = self.mark_out {
            let col = area.x + time_to_col(t);
            let cell = &mut buf[(col, area.y)];
            cell.set_char('\u{258C}'); // ▌ left half-block, hugs the inside of the selection
            cell.set_style(mark_style);
        }
        // Shade the selection range when both marks are set.
        if let (Some(a), Some(b)) = (self.mark_in, self.mark_out) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            let c0 = time_to_col(lo);
            let c1 = time_to_col(hi);
            for c in (c0 + 1)..c1 {
                let cell = &mut buf[(area.x + c, area.y)];
                cell.set_style(cell.style().fg(Color::LightGreen));
            }
        }
    }
}

fn render_status(frame: &mut Frame, area: Rect, app: &App) {
    let speed = app.playback.speed;
    let cur = app.playback.current_time;
    let dur = app.duration();
    let mut spans = vec![
        Span::styled(
            if app.playback.playing { " ▶ " } else { " ⏸ " },
            Style::default().fg(if app.playback.playing {
                Color::Green
            } else {
                Color::Yellow
            }),
        ),
        Span::raw(format!("{:>7.2}s / {:.2}s  ", cur, dur)),
        Span::styled(
            format!("×{:.2}  ", speed),
            Style::default().fg(Color::Cyan),
        ),
    ];
    if let Some(m) = app.mark_in {
        spans.push(Span::styled(
            format!("in {:.2}  ", m),
            Style::default().fg(Color::Green),
        ));
    }
    if let Some(m) = app.mark_out {
        spans.push(Span::styled(
            format!("out {:.2}  ", m),
            Style::default().fg(Color::Green),
        ));
    }
    let status_style = match app.status_kind {
        StatusKind::Info => Style::default(),
        StatusKind::Warn => Style::default().fg(Color::Yellow),
        StatusKind::Error => Style::default()
            .fg(Color::Red)
            .add_modifier(Modifier::BOLD),
    };
    // Severity glyph so the kind is obvious even on monochrome / colorblind setups.
    let glyph = match app.status_kind {
        StatusKind::Info => "",
        StatusKind::Warn => "⚠ ",
        StatusKind::Error => "✖ ",
    };
    if !glyph.is_empty() {
        spans.push(Span::styled(glyph, status_style));
    }
    spans.push(Span::styled(app.status.as_str(), status_style));
    let p = Paragraph::new(Line::from(spans));
    frame.render_widget(p, area);
}

fn render_metadata_modal(frame: &mut Frame, parent: Rect, app: &App) {
    use crate::metadata::Field;
    let Some(editor) = app.metadata.as_ref() else {
        return;
    };
    let n_fields = Field::ALL.len();
    let n_chapters = editor.chapters.len();
    // Field rows + (blank + "chapters:" + chapter rows) + borders + help row + optional error row.
    let chapter_block = if n_chapters > 0 { 2 + n_chapters } else { 0 };
    let mut modal_h = (n_fields + chapter_block) as u16 + 4;
    if editor.error.is_some() {
        modal_h += 1;
    }
    let modal_w = parent.width.min(72).max(40);
    let modal_h = modal_h.min(parent.height.saturating_sub(2));
    let x = parent.x + (parent.width.saturating_sub(modal_w)) / 2;
    let y = parent.y + (parent.height.saturating_sub(modal_h)) / 2;
    let area = Rect::new(x, y, modal_w, modal_h);

    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(" metadata ")
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut lines: Vec<Line> = Vec::new();

    // Header fields.
    for (i, field) in Field::ALL.iter().enumerate() {
        let focused = i == editor.focus;
        let editing = focused && editor.editing;
        let marker = if focused { "▶ " } else { "  " };
        let label_style = if focused {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Color::Gray)
        };
        let value_style = if editing {
            Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        } else if focused {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        };
        let value = &editor.field_buffers[i];
        let spans = vec![
            Span::styled(marker, label_style),
            Span::styled(format!("{:>16}: ", field.label()), label_style),
            Span::styled(value.as_str(), value_style),
        ];
        lines.push(Line::from(spans));
    }

    // Chapter markers list.
    if !editor.chapters.is_empty() {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  chapters:",
            Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
        )));
        for (i, ch) in editor.chapters.iter().enumerate() {
            let absolute = n_fields + i;
            let focused = editor.focus == absolute;
            let editing = focused && editor.editing;
            let marker = if focused { "▶ " } else { "  " };
            let label_style = if focused {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Magenta)
            };
            let value_style = if editing {
                Style::default().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
            } else if focused {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
            };
            let spans = vec![
                Span::styled(marker, label_style),
                Span::styled(format!("{:>10.2}s  ", ch.time), label_style),
                Span::styled(ch.label.as_str(), value_style),
            ];
            lines.push(Line::from(spans));
        }
    }

    if let Some(err) = &editor.error {
        lines.push(Line::from(Span::styled(
            format!("  error: {}", err),
            Style::default().fg(Color::Red),
        )));
    }
    lines.push(Line::from(""));
    // Contextual help line.
    let on_chapter = editor.focused_chapter().is_some();
    let editing = editor.editing;
    let key = Style::default().fg(Color::Cyan);
    let desc = Style::default().fg(Color::DarkGray);
    let push = |spans: &mut Vec<Span<'static>>, k: &str, d: &str, first: &mut bool| {
        if !*first {
            spans.push(Span::styled("   ", desc));
        }
        spans.push(Span::styled(k.to_string(), key));
        spans.push(Span::styled(format!(" {}", d), desc));
        *first = false;
    };
    let mut hint: Vec<Span<'static>> = vec![Span::raw("  ")];
    let mut first = true;
    if editing {
        push(&mut hint, "enter/esc", "stop editing", &mut first);
    } else {
        push(&mut hint, "↑↓/jk", "nav", &mut first);
        push(&mut hint, "e", "edit", &mut first);
        if on_chapter {
            push(&mut hint, "d", "delete", &mut first);
        }
        push(&mut hint, "enter", "apply", &mut first);
        push(&mut hint, "esc", "cancel", &mut first);
    }
    lines.push(Line::from(hint));
    frame.render_widget(Paragraph::new(lines), inner);

    // When a row is in edit mode, park the terminal cursor over its buffer.
    // Field rows: marker (2) + label `{:>16}: ` (18) = 20 cols of prefix.
    // Chapter rows: marker (2) + time `{:>10.2}s  ` (13) = 15 cols of prefix.
    if editor.editing {
        let nf = Field::ALL.len();
        if let Some(k) = editor.focused_chapter() {
            let cursor = editor.chapters[k].label.cursor_col();
            let row = (nf as u16) + 2 + (k as u16); // blank + "chapters:" + k
            place_cursor(frame, inner, 15, row, cursor);
        } else if editor.focus < nf {
            let cursor = editor.field_buffers[editor.focus].cursor_col();
            place_cursor(frame, inner, 20, editor.focus as u16, cursor);
        }
    }
}

fn render_marker_input_modal(frame: &mut Frame, parent: Rect, app: &App) {
    let modal_w = parent.width.min(60).max(40);
    let modal_h = 5u16.min(parent.height.saturating_sub(2));
    let x = parent.x + (parent.width.saturating_sub(modal_w)) / 2;
    let y = parent.y + (parent.height.saturating_sub(modal_h)) / 2;
    let area = Rect::new(x, y, modal_w, modal_h);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" chapter marker @ {:.2}s ", app.marker_input_time))
        .border_style(Style::default().fg(Color::Magenta));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines = vec![
        Line::from(""),
        Line::from(vec![
            Span::styled(
                "  name: ",
                Style::default().fg(Color::Magenta).add_modifier(Modifier::BOLD),
            ),
            Span::raw(app.marker_input_buf.as_str()),
        ]),
        Line::from(""),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
    // "  name: " is 8 cells; the buffer sits on the second line of the modal.
    place_cursor(frame, inner, 8, 1, app.marker_input_buf.cursor_col());
}

/// Build the Normal-mode hint line as styled spans. Keys are cyan; their
/// descriptions are dark-gray. Items are separated by two spaces.
fn build_hint_spans() -> Vec<Span<'static>> {
    let items: &[(&str, &str)] = &[
        ("space", "play/pause"),
        ("←→", "seek"),
        ("[  ]", "select"),
        ("d", "cut"),
        ("u/U", "undo/redo"),
        (",/.", "speed"),
        ("/", "search"),
        ("m", "marker"),
        ("</>", "chapter"),
        ("M", "metadata"),
        ("T", "thumbnail"),
        (":", "command"),
        ("q", "quit"),
    ];
    let key_style = Style::default().fg(Color::Cyan);
    let desc_style = Style::default().fg(Color::DarkGray);
    let mut spans = vec![Span::raw(" ")];
    for (i, (k, d)) in items.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(Span::styled(*k, key_style));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(*d, desc_style));
    }
    spans
}

fn render_command_palette(frame: &mut Frame, command_line: Rect, app: &App) {
    // Filter by the frozen prefix while cycling; otherwise by the live buffer.
    let prefix = app.palette_prefix.clone().unwrap_or_else(|| {
        app.command_buf
            .as_str()
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string()
    });
    let suggestions = command::suggestions(&prefix);
    if suggestions.is_empty() {
        return;
    }
    let visible = crate::palette_visible_count().min(suggestions.len());
    let popup_h = (visible as u16) + 2; // borders
    let popup_w = command_line.width;
    let y = command_line.y.saturating_sub(popup_h);
    let area = Rect::new(command_line.x, y, popup_w, popup_h);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let scroll = app.palette_scroll.min(suggestions.len().saturating_sub(visible));
    let lines: Vec<Line> = suggestions
        .iter()
        .enumerate()
        .skip(scroll)
        .take(visible)
        .map(|(i, spec)| {
            let active = app.palette_highlight == Some(i);
            // Single-char marker so the usage `:` lines up with the prompt
            // `:` in the command bar below.
            let marker = if active { "▶" } else { " " };
            let usage_style = if active {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::White)
            };
            let desc_style = Style::default().fg(Color::DarkGray);
            let shortcut_style = Style::default().fg(Color::Magenta);
            let shortcut = match spec.shortcut {
                Some(k) => format!("[{}]", k),
                None => String::new(),
            };
            Line::from(vec![
                Span::raw(marker),
                Span::styled(format!("{:<22}", spec.usage), usage_style),
                Span::styled(format!("{:<7}", shortcut), shortcut_style),
                Span::styled(spec.description, desc_style),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_command_line(frame: &mut Frame, area: Rect, app: &App) {
    // Both prompts use a 2-space leading pad + 1-char prompt glyph (`:` or `/`),
    // so the user's buffer starts at column 3 within `area`.
    const PROMPT_COLS: u16 = 3;
    match app.mode {
        Mode::Command => {
            let line = Line::from(vec![
                Span::raw("  "),
                Span::styled(":", Style::default().fg(Color::Yellow)),
                Span::raw(app.command_buf.as_str()),
            ]);
            frame.render_widget(Paragraph::new(line), area);
            place_cursor(frame, area, PROMPT_COLS, 0, app.command_buf.cursor_col());
        }
        Mode::Search => {
            let line = Line::from(vec![
                Span::raw("  "),
                Span::styled("/", Style::default().fg(Color::Magenta)),
                Span::raw(app.search_buf.as_str()),
            ]);
            frame.render_widget(Paragraph::new(line), area);
            place_cursor(frame, area, PROMPT_COLS, 0, app.search_buf.cursor_col());
        }
        _ => {
            frame.render_widget(Paragraph::new(Line::from(build_hint_spans())), area);
        }
    }
}

/// Position the terminal cursor inside `area` at `(prefix_cols + col, row)`,
/// clamped to the area's bounds.
fn place_cursor(frame: &mut Frame, area: Rect, prefix_cols: u16, row: u16, col: usize) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let want_x = area.x.saturating_add(prefix_cols).saturating_add(col as u16);
    let max_x = area.x + area.width - 1;
    let x = want_x.min(max_x);
    let want_y = area.y.saturating_add(row);
    let max_y = area.y + area.height - 1;
    let y = want_y.min(max_y);
    frame.set_cursor_position(Position { x, y });
}
