//! Snapshot-based seeking. We replay the entire event stream through a headless
//! VT once at load time, dumping the VT state every `interval` seconds (and at
//! the start). Each snapshot is a `(event_index, time, dump_string)`. To seek
//! to time t, we find the latest snapshot with `time <= t`, rebuild a fresh Vt,
//! `feed_str(&dump)`, then replay events `[idx..]` until we pass t.
//!
//! `avt::Vt::dump()` returns a single string containing all the escape
//! sequences needed to recreate the current state. That's the keyframe.

use crate::cast::{Cast, EventKind};
use avt::Vt;

#[derive(Debug, Clone)]
pub struct Snapshot {
    /// Index into `cast.events` of the next event NOT yet applied.
    pub next_event_idx: usize,
    /// Cast time corresponding to this snapshot.
    pub time: f64,
    /// VT dimensions in effect at this snapshot. May differ from the header
    /// dims if the cast contained `r` resize events.
    pub cols: usize,
    pub rows: usize,
    /// `Vt::dump()` payload — a replayable string of escape sequences.
    pub state: String,
}

/// Parse a resize event's data field — format "COLSxROWS" per the asciinema v2 spec.
pub fn parse_resize(data: &str) -> Option<(usize, usize)> {
    let (w, h) = data.split_once('x')?;
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
}

pub struct SnapshotIndex {
    /// Original cast header dimensions. Individual snapshots may carry
    /// different dims if `r` resize events fired before that snapshot.
    #[allow(dead_code)]
    pub cols: usize,
    #[allow(dead_code)]
    pub rows: usize,
    /// Snapshot cadence in seconds. Kept so we can rebuild at a different rate.
    #[allow(dead_code)]
    pub interval: f64,
    pub snapshots: Vec<Snapshot>,
}

impl SnapshotIndex {
    /// Build by replaying the full event stream once.
    pub fn build(cast: &Cast, interval: f64) -> Self {
        let cols0 = cast.header.width as usize;
        let rows0 = cast.header.height as usize;
        let mut vt = Vt::new(cols0, rows0);
        let mut cur_cols = cols0;
        let mut cur_rows = rows0;
        let mut snapshots = Vec::new();
        // Anchor at t=0 / idx=0 with an empty VT dump so we never need to
        // special-case "no snapshot found".
        snapshots.push(Snapshot {
            next_event_idx: 0,
            time: 0.0,
            cols: cur_cols,
            rows: cur_rows,
            state: vt.dump(),
        });
        let mut next_snap_at = interval;
        for (i, ev) in cast.events.iter().enumerate() {
            match ev.kind {
                EventKind::Output => {
                    vt.feed_str(&ev.data);
                }
                EventKind::Resize => {
                    if let Some((c, r)) = parse_resize(&ev.data) {
                        vt.resize(c, r);
                        cur_cols = c;
                        cur_rows = r;
                    }
                }
                _ => {}
            }
            if ev.time >= next_snap_at {
                snapshots.push(Snapshot {
                    next_event_idx: i + 1,
                    time: ev.time,
                    cols: cur_cols,
                    rows: cur_rows,
                    state: vt.dump(),
                });
                next_snap_at = ev.time + interval;
            }
        }
        SnapshotIndex {
            cols: cols0,
            rows: rows0,
            interval,
            snapshots,
        }
    }

    /// Latest snapshot with time <= target_time. Always returns at least the t=0 anchor.
    pub fn nearest_at_or_before(&self, target_time: f64) -> &Snapshot {
        // Snapshots are sorted by time. Binary search.
        let i = self
            .snapshots
            .partition_point(|s| s.time <= target_time)
            .saturating_sub(1);
        &self.snapshots[i.min(self.snapshots.len() - 1)]
    }

    /// Return a fresh Vt hydrated to exactly `target_time` against `cast`.
    /// Applies all output events (and resize events) with `time <= target_time`.
    pub fn vt_at(&self, cast: &Cast, target_time: f64) -> Vt {
        let snap = self.nearest_at_or_before(target_time);
        let mut vt = Vt::new(snap.cols, snap.rows);
        vt.feed_str(&snap.state);
        for ev in &cast.events[snap.next_event_idx..] {
            if ev.time > target_time {
                break;
            }
            match ev.kind {
                EventKind::Output => {
                    vt.feed_str(&ev.data);
                }
                EventKind::Resize => {
                    if let Some((c, r)) = parse_resize(&ev.data) {
                        vt.resize(c, r);
                    }
                }
                _ => {}
            }
        }
        vt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::Cast;

    /// Compare two VT states by their visible content + cursor pos.
    /// We compare `view()` (visible area) rather than `text()` because
    /// `dump()` doesn't round-trip scrollback — but the visible viewport
    /// is what castcut renders, so that's the meaningful equivalence.
    fn vt_signature(vt: &Vt) -> (Vec<String>, usize, usize) {
        let cur = vt.cursor();
        let lines: Vec<String> = vt.view().map(|l| l.text()).collect();
        (lines, cur.col, cur.row)
    }

    #[test]
    fn seek_matches_full_replay() {
        let cast = Cast::load("fixtures/demo.cast").expect("load fixture");
        let idx = SnapshotIndex::build(&cast, 2.0);
        // Pick several target times across the cast and verify the snapshot-
        // assisted VT matches a from-scratch replay.
        for &t in &[0.5, 1.5, 2.6, 5.0, 6.5, 10.3, 12.1, 14.9] {
            let via_snap = idx.vt_at(&cast, t);
            let mut full = Vt::new(cast.header.width as usize, cast.header.height as usize);
            for ev in &cast.events {
                if ev.time > t {
                    break;
                }
                full.feed_str(&ev.data);
            }
            assert_eq!(
                vt_signature(&via_snap),
                vt_signature(&full),
                "mismatch at t={}",
                t
            );
        }
    }

    #[test]
    fn snapshot_index_has_multiple_keyframes() {
        let cast = Cast::load("fixtures/demo.cast").expect("load fixture");
        let idx = SnapshotIndex::build(&cast, 2.0);
        // Anchor + at least 6 keyframes across 15s @ 2s intervals.
        assert!(idx.snapshots.len() >= 6, "got {} snapshots", idx.snapshots.len());
    }

    #[test]
    fn parse_resize_handles_v2_format() {
        assert_eq!(parse_resize("80x24"), Some((80, 24)));
        assert_eq!(parse_resize("132x50"), Some((132, 50)));
        assert_eq!(parse_resize("garbage"), None);
        assert_eq!(parse_resize("80"), None);
    }

    /// Validate against a real recorded cast (Spencer's logs-box-v2.cast).
    /// Skipped if the fixture isn't present, so this is portable.
    #[test]
    fn replays_real_cast_correctly() {
        let path = "fixtures/logs-box-v2.cast";
        if std::fs::metadata(path).is_err() {
            eprintln!("skipping {} not present", path);
            return;
        }
        let cast = Cast::load(path).expect("load real cast");
        assert!(cast.events.len() > 100);
        let idx = SnapshotIndex::build(&cast, 2.0);
        // Pick mid-cast targets and compare snapshot-assisted vs from-scratch.
        for &t in &[1.0, 5.5, 12.0, 18.0, cast.duration() - 0.5] {
            let via_snap = idx.vt_at(&cast, t);
            let mut full = Vt::new(cast.header.width as usize, cast.header.height as usize);
            for ev in &cast.events {
                if ev.time > t {
                    break;
                }
                match ev.kind {
                    EventKind::Output => {
                        full.feed_str(&ev.data);
                    }
                    EventKind::Resize => {
                        if let Some((c, r)) = parse_resize(&ev.data) {
                            full.resize(c, r);
                        }
                    }
                    _ => {}
                }
            }
            assert_eq!(
                vt_signature(&via_snap),
                vt_signature(&full),
                "real-cast mismatch at t={}",
                t
            );
        }
    }

    #[test]
    fn snapshot_captures_post_resize_dims() {
        use crate::cast::{Cast, Event, EventKind, Header};
        let cast = Cast {
            header: Header {
                width: 80,
                height: 24,
                ..Header::default()
            },
            events: vec![
                Event {
                    time: 0.5,
                    kind: EventKind::Output,
                    data: "hi".into(),
                },
                Event {
                    time: 3.0,
                    kind: EventKind::Resize,
                    data: "132x50".into(),
                },
                Event {
                    time: 5.0,
                    kind: EventKind::Output,
                    data: "post".into(),
                },
            ],
            source_version: 2,
        };
        let idx = SnapshotIndex::build(&cast, 2.0);
        // The snapshot taken at or after t=3.0 should reflect new dims.
        let snap = idx.nearest_at_or_before(4.0);
        assert_eq!((snap.cols, snap.rows), (132, 50));
        // Restoring at t=4.0 should give a 132x50 Vt.
        let vt = idx.vt_at(&cast, 4.0);
        assert_eq!(vt.size(), (132, 50));
    }
}
