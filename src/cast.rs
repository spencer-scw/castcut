use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::Path;

/// asciinema v2 cast header (first line of a .cast file).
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
    Other,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::Output => "o",
            EventKind::Input => "i",
            EventKind::Marker => "m",
            EventKind::Resize => "r",
            EventKind::Other => "x",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "o" => EventKind::Output,
            "i" => EventKind::Input,
            "m" => EventKind::Marker,
            "r" => EventKind::Resize,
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
        let header: Header = serde_json::from_str(&header_line)
            .with_context(|| "parsing cast header (line 1)")?;
        if header.version != 2 {
            return Err(anyhow!(
                "unsupported cast version {} (only v2 supported)",
                header.version
            ));
        }
        let mut events = Vec::new();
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
            let time = arr[0]
                .as_f64()
                .ok_or_else(|| anyhow!("event line {} time is not a number", i + 2))?;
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
        Ok(Cast { header, events })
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
        let header_json = serde_json::to_string(&self.header)?;
        writeln!(w, "{}", header_json)?;
        for ev in &self.events {
            let line = serde_json::Value::Array(vec![
                serde_json::Value::from(ev.time),
                serde_json::Value::from(ev.kind.as_str()),
                serde_json::Value::from(ev.data.clone()),
            ]);
            writeln!(w, "{}", serde_json::to_string(&line)?)?;
        }
        Ok(())
    }

    /// Total duration: timestamp of the last event (0 if empty).
    pub fn duration(&self) -> f64 {
        self.events.last().map(|e| e.time).unwrap_or(0.0)
    }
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
}
