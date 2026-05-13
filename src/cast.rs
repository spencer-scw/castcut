use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

/// Normalized cast header used in-memory for both asciicast v2 and v3 files.
/// On-disk shape differs (v2 keeps `width`/`height` at top level; v3 nests
/// terminal info under `term`), but the editor sees one flat representation.
/// `Cast::source_version` controls which on-disk shape we emit on save.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Header {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub timestamp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub duration: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub idle_time_limit: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub description: Option<String>,
    /// Time offset (seconds) of the frame to use as the thumbnail.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub thumbnail: Option<f64>,
    /// Default playback speed multiplier for players. Doesn't affect this editor.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub speed: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub env: Option<BTreeMap<String, String>>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub theme: Option<serde_json::Value>,
    /// v3-only: terminal type from `term.type` (e.g. "xterm-256color").
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub term_type: Option<String>,
    /// v3-only: terminal version string from `term.version` (XTVERSION reply).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub term_version: Option<String>,
    /// v3-only: categorization tags.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub tags: Option<Vec<String>>,
    /// Catch-all for any keys we don't model explicitly so we round-trip cleanly.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for Header {
    fn default() -> Self {
        Header {
            version: 2,
            width: 80,
            height: 24,
            timestamp: None,
            duration: None,
            idle_time_limit: None,
            command: None,
            title: None,
            description: None,
            thumbnail: None,
            speed: None,
            env: None,
            theme: None,
            term_type: None,
            term_version: None,
            tags: None,
            extra: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Output,
    Input,
    Marker,
    Resize,
    /// v3 exit event — data carries the exit code as a string.
    Exit,
    Other,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Output => "o",
            EventKind::Input => "i",
            EventKind::Marker => "m",
            EventKind::Resize => "r",
            EventKind::Exit => "x",
            // Unknown future kinds round-trip into `x` — same behavior we had
            // before `Exit` existed. Cleanly preserving the original string
            // would require a payload variant; not worth the API churn yet.
            EventKind::Other => "x",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "o" => EventKind::Output,
            "i" => EventKind::Input,
            "m" => EventKind::Marker,
            "r" => EventKind::Resize,
            "x" => EventKind::Exit,
            _ => EventKind::Other,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Event {
    pub time: f64,
    pub kind: EventKind,
    pub data: String,
}

#[derive(Debug, Clone)]
pub struct Cast {
    pub header: Header,
    pub events: Vec<Event>,
    /// Which on-disk format to emit on save — set on load by parsing the
    /// header's `version` field. v2 and v3 differ in header shape (flat
    /// width/height vs. nested term) and event timing (absolute vs. delta).
    /// Editors always work in absolute time in memory.
    pub source_version: u32,
}

impl Default for Cast {
    fn default() -> Self {
        Self {
            header: Header::default(),
            events: Vec::new(),
            source_version: 2,
        }
    }
}

impl Cast {
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let f = File::open(&path).with_context(|| format!("opening {}", path.as_ref().display()))?;
        Self::from_reader(BufReader::new(f))
    }

    pub fn from_reader<R: BufRead>(r: R) -> Result<Self> {
        let mut lines = r.lines();
        let header_line = lines
            .next()
            .ok_or_else(|| anyhow!("empty cast: no header line"))??;
        let header_v: serde_json::Value = serde_json::from_str(&header_line)
            .with_context(|| "parsing cast header (line 1)")?;
        let version = header_v
            .get("version")
            .and_then(|v| v.as_u64())
            .ok_or_else(|| anyhow!("header missing or non-numeric `version`"))?
            as u32;
        let header = match version {
            2 => parse_header_v2(header_v)?,
            3 => parse_header_v3(header_v)?,
            n => return Err(anyhow!("unsupported cast version {} (only v2/v3 supported)", n)),
        };
        let events = parse_events(lines, version)?;
        Ok(Cast {
            header,
            events,
            source_version: version,
        })
    }

    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let f = File::create(&path)
            .with_context(|| format!("creating {}", path.as_ref().display()))?;
        let mut w = BufWriter::new(f);
        self.write_to(&mut w)?;
        w.flush()?;
        Ok(())
    }

    pub fn write_to<W: Write>(&self, w: &mut W) -> Result<()> {
        match self.source_version {
            3 => write_v3(self, w),
            _ => write_v2(self, w),
        }
    }

    /// Total duration: timestamp of the last event (0 if empty).
    pub fn duration(&self) -> f64 {
        self.events.last().map(|e| e.time).unwrap_or(0.0)
    }

    /// Sync `header.duration` to the current event-list duration. Call before
    /// `save()` so the persisted header matches what was actually written.
    pub fn refresh_duration(&mut self) {
        self.header.duration = Some(self.duration());
    }

    /// First chapter-marker time strictly after `t`, if any.
    pub fn next_marker_after(&self, t: f64) -> Option<f64> {
        self.events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::Marker) && e.time > t + 1e-6)
            .map(|e| e.time)
            .next()
    }

    /// Last chapter-marker time strictly before `t`, if any.
    pub fn prev_marker_before(&self, t: f64) -> Option<f64> {
        self.events
            .iter()
            .filter(|e| matches!(e.kind, EventKind::Marker) && e.time < t - 1e-6)
            .map(|e| e.time)
            .last()
    }

    /// Label for the chapter marker exactly at `t` (within 1e-6 tolerance), if any.
    pub fn marker_label_at(&self, t: f64) -> Option<&str> {
        self.events
            .iter()
            .find(|e| matches!(e.kind, EventKind::Marker) && (e.time - t).abs() <= 1e-6)
            .map(|e| e.data.as_str())
    }
}

fn parse_header_v2(v: serde_json::Value) -> Result<Header> {
    serde_json::from_value(v).with_context(|| "parsing v2 header")
}

fn parse_header_v3(v: serde_json::Value) -> Result<Header> {
    // v3 nests terminal geometry/type/theme under `term`. We lift those into
    // the flat Header struct so the rest of the editor doesn't care about
    // wire shape.
    let mut obj = match v {
        serde_json::Value::Object(m) => m,
        _ => return Err(anyhow!("v3 header is not a JSON object")),
    };
    let term = obj
        .remove("term")
        .ok_or_else(|| anyhow!("v3 header missing required `term` object"))?;
    let mut term_obj = match term {
        serde_json::Value::Object(m) => m,
        _ => return Err(anyhow!("v3 `term` is not an object")),
    };
    let cols = term_obj
        .remove("cols")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| anyhow!("v3 term.cols missing or not an integer"))? as u32;
    let rows = term_obj
        .remove("rows")
        .and_then(|v| v.as_u64())
        .ok_or_else(|| anyhow!("v3 term.rows missing or not an integer"))? as u32;
    let term_type = term_obj
        .remove("type")
        .and_then(|v| v.as_str().map(str::to_owned));
    let term_version = term_obj
        .remove("version")
        .and_then(|v| v.as_str().map(str::to_owned));
    let theme = term_obj.remove("theme");
    // Any extra keys on `term` we drop on purpose — they're not part of the
    // documented spec and we'd otherwise need a second extras bag.
    let _ = term_obj;

    // The remaining top-level keys round-trip via the standard serde derive.
    // We injected `width`/`height` so the same Header struct fits both shapes.
    obj.insert("width".into(), serde_json::Value::from(cols));
    obj.insert("height".into(), serde_json::Value::from(rows));
    if let Some(t) = &term_type {
        obj.insert("term_type".into(), serde_json::Value::from(t.clone()));
    }
    if let Some(t) = &term_version {
        obj.insert("term_version".into(), serde_json::Value::from(t.clone()));
    }
    if let Some(th) = theme {
        obj.insert("theme".into(), th);
    }
    let header: Header = serde_json::from_value(serde_json::Value::Object(obj))
        .with_context(|| "parsing v3 header")?;
    Ok(header)
}

fn parse_events<R: BufRead>(
    lines: std::io::Lines<R>,
    version: u32,
) -> Result<Vec<Event>> {
    let mut events = Vec::new();
    let mut running_time = 0.0f64;
    for (i, line) in lines.enumerate() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let v: serde_json::Value = serde_json::from_str(&line)
            .with_context(|| format!("parsing event on line {}", i + 2))?;
        let arr = v
            .as_array()
            .ok_or_else(|| anyhow!("event line {} is not a JSON array", i + 2))?;
        if arr.len() < 3 {
            return Err(anyhow!(
                "event line {} expected [time, kind, data], got {} elements",
                i + 2,
                arr.len()
            ));
        }
        let n = arr[0]
            .as_f64()
            .ok_or_else(|| anyhow!("event line {} time is not a number", i + 2))?;
        let time = if version == 3 {
            // v3 intervals are deltas from the previous event.
            running_time += n.max(0.0);
            running_time
        } else {
            n
        };
        let kind = EventKind::from_str(
            arr[1]
                .as_str()
                .ok_or_else(|| anyhow!("event line {} kind is not a string", i + 2))?,
        );
        let data = arr[2]
            .as_str()
            .ok_or_else(|| anyhow!("event line {} data is not a string", i + 2))?
            .to_owned();
        events.push(Event { time, kind, data });
    }
    Ok(events)
}

fn write_v2<W: Write>(cast: &Cast, w: &mut W) -> Result<()> {
    // Force the on-disk version field to 2 even if in-memory drifted.
    let mut h = cast.header.clone();
    h.version = 2;
    // v3-only fields never appear in v2 output.
    h.term_type = None;
    h.term_version = None;
    h.tags = None;
    let header_json = serde_json::to_string(&h)?;
    writeln!(w, "{}", header_json)?;
    for ev in &cast.events {
        let line = serde_json::Value::Array(vec![
            serde_json::Value::from(ev.time),
            serde_json::Value::from(ev.kind.as_str()),
            serde_json::Value::from(ev.data.clone()),
        ]);
        writeln!(w, "{}", serde_json::to_string(&line)?)?;
    }
    Ok(())
}

fn write_v3<W: Write>(cast: &Cast, w: &mut W) -> Result<()> {
    // Serialize via serde, then surgically reshape the top-level object into
    // the v3 layout: lift width/height/term_type/term_version/theme into the
    // nested `term` object; drop the synthetic flat width/height keys.
    let mut h = cast.header.clone();
    h.version = 3;
    let mut v = serde_json::to_value(&h)?;
    let obj = v
        .as_object_mut()
        .ok_or_else(|| anyhow!("serialized header is not an object"))?;
    let width = obj.remove("width").unwrap_or(serde_json::Value::from(80u32));
    let height = obj.remove("height").unwrap_or(serde_json::Value::from(24u32));
    let term_type = obj.remove("term_type");
    let term_version = obj.remove("term_version");
    let theme = obj.remove("theme");
    let mut term = serde_json::Map::new();
    term.insert("cols".into(), width);
    term.insert("rows".into(), height);
    if let Some(t) = term_type {
        term.insert("type".into(), t);
    }
    if let Some(t) = term_version {
        term.insert("version".into(), t);
    }
    if let Some(t) = theme {
        term.insert("theme".into(), t);
    }
    obj.insert("term".into(), serde_json::Value::Object(term));
    writeln!(w, "{}", serde_json::to_string(&v)?)?;

    let mut prev = 0.0f64;
    for ev in &cast.events {
        let interval = (ev.time - prev).max(0.0);
        prev = ev.time;
        let line = serde_json::Value::Array(vec![
            serde_json::Value::from(interval),
            serde_json::Value::from(ev.kind.as_str()),
            serde_json::Value::from(ev.data.clone()),
        ]);
        writeln!(w, "{}", serde_json::to_string(&line)?)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn loads_demo_fixture() {
        let cast = Cast::load("fixtures/demo.cast").expect("load");
        assert_eq!(cast.header.version, 2);
        assert_eq!(cast.header.width, 80);
        assert_eq!(cast.header.height, 24);
        assert_eq!(cast.header.title.as_deref(), Some("castcut demo"));
        assert!(cast.events.len() > 10);
        assert!(cast.duration() > 14.0);
        // First event contains an ESC byte
        assert!(cast.events[0].data.contains('\u{1b}'));
    }

    #[test]
    fn round_trip_preserves_events() {
        let cast = Cast::load("fixtures/demo.cast").expect("load");
        let mut buf = Vec::new();
        cast.write_to(&mut buf).expect("write");
        let cast2 = Cast::from_reader(Cursor::new(buf)).expect("reparse");
        assert_eq!(cast.events.len(), cast2.events.len());
        for (a, b) in cast.events.iter().zip(&cast2.events) {
            assert!((a.time - b.time).abs() < 1e-9);
            assert_eq!(a.data, b.data);
        }
    }

    #[test]
    fn rejects_v1_cast() {
        let v1 = r#"{"version":1,"width":80,"height":24,"stdout":[]}"#;
        let err = Cast::from_reader(Cursor::new(v1)).unwrap_err();
        assert!(err.to_string().contains("unsupported cast version"));
    }

    #[test]
    fn loads_v3_demo_fixture() {
        let cast = Cast::load("fixtures/demo-v3.cast").expect("load v3");
        assert_eq!(cast.source_version, 3);
        assert_eq!(cast.header.version, 3);
        assert_eq!(cast.header.width, 80);
        assert_eq!(cast.header.height, 24);
        assert_eq!(cast.header.term_type.as_deref(), Some("xterm-256color"));
        assert!(cast.header.theme.is_some());
        // 8 events: 5 output + 1 marker + 1 resize + 1 exit.
        assert_eq!(cast.events.len(), 8);
        // Deltas should sum to 0.25 + 0.5 + 0.2 + 3.0 + 1.5 + 0.5 + 1.0 + 0.05 = 7.0.
        let dur = cast.duration();
        assert!((dur - 7.0).abs() < 1e-6, "got duration {}", dur);
        // The "x" event should land as Exit, not Other.
        assert!(matches!(cast.events.last().unwrap().kind, EventKind::Exit));
        // And the marker comes through with its label.
        let marker = cast
            .events
            .iter()
            .find(|e| matches!(e.kind, EventKind::Marker))
            .expect("marker");
        assert_eq!(marker.data, "midpoint");
    }

    #[test]
    fn v3_round_trip_preserves_events_and_shape() {
        let cast = Cast::load("fixtures/demo-v3.cast").expect("load v3");
        let mut buf = Vec::new();
        cast.write_to(&mut buf).expect("write");
        // Header should be v3 on disk (nested `term`, no top-level width/height).
        let written = String::from_utf8(buf.clone()).expect("utf8");
        let header_line = written.lines().next().unwrap();
        assert!(header_line.contains("\"version\":3"));
        assert!(header_line.contains("\"term\""));
        assert!(!header_line.contains("\"width\""));
        // Reparse and compare.
        let cast2 = Cast::from_reader(Cursor::new(buf)).expect("reparse v3");
        assert_eq!(cast2.source_version, 3);
        assert_eq!(cast.events.len(), cast2.events.len());
        for (a, b) in cast.events.iter().zip(&cast2.events) {
            assert!((a.time - b.time).abs() < 1e-9, "time drift {} vs {}", a.time, b.time);
            assert_eq!(a.kind.as_str(), b.kind.as_str());
            assert_eq!(a.data, b.data);
        }
        // Term info round-trips.
        assert_eq!(cast.header.term_type, cast2.header.term_type);
        assert_eq!(cast.header.width, cast2.header.width);
        assert_eq!(cast.header.height, cast2.header.height);
    }

    #[test]
    fn v2_save_does_not_leak_term_fields() {
        let mut cast = Cast::load("fixtures/demo.cast").expect("load v2");
        // Pretend a v3-only field is set in memory (shouldn't ever happen for
        // v2-sourced casts but proves the v2 writer scrubs them).
        cast.header.term_type = Some("xterm-256color".into());
        let mut buf = Vec::new();
        cast.write_to(&mut buf).expect("write");
        let written = String::from_utf8(buf).expect("utf8");
        let header_line = written.lines().next().unwrap();
        assert!(header_line.contains("\"version\":2"));
        assert!(header_line.contains("\"width\":80"));
        assert!(!header_line.contains("\"term\""));
        assert!(!header_line.contains("term_type"));
    }
}
