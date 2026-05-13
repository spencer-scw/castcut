//! Selection-based edit operations: cut, speed-adjust, quantize idle gaps.
//!
//! Each op rewrites `cast.events` in place. After any edit the snapshot index
//! must be rebuilt — that responsibility lives in the app/command handler.

use crate::cast::{Cast, EventKind};

/// Drop output events with `mark_in <= time < mark_out` and shift all events
/// after `mark_out` left by `(mark_out - mark_in)` so the timeline closes up.
pub fn cut(cast: &mut Cast, mark_in: f64, mark_out: f64) -> usize {
    if mark_out <= mark_in {
        return 0;
    }
    let span = mark_out - mark_in;
    let mut removed = 0;
    cast.events.retain(|ev| {
        let keep = ev.time < mark_in || ev.time >= mark_out;
        if !keep {
            removed += 1;
        }
        keep
    });
    for ev in &mut cast.events {
        if ev.time >= mark_out {
            ev.time -= span;
        }
    }
    removed
}

/// Scale timestamps inside `[mark_in, mark_out)` by `1/factor` (so a factor of
/// 2.0 makes that region play twice as fast). Events outside are shifted to
/// account for the new span length.
pub fn speed(cast: &mut Cast, mark_in: f64, mark_out: f64, factor: f64) {
    if factor <= 0.0 || mark_out <= mark_in {
        return;
    }
    let old_span = mark_out - mark_in;
    let new_span = old_span / factor;
    let delta = new_span - old_span; // negative if speeding up
    for ev in &mut cast.events {
        if ev.time < mark_in {
            continue;
        } else if ev.time < mark_out {
            ev.time = mark_in + (ev.time - mark_in) / factor;
        } else {
            ev.time += delta;
        }
    }
}

/// Clamp idle gaps between consecutive output events inside `[mark_in, mark_out)`
/// to at most `max_gap` seconds. Each clamped gap accumulates a shift that is
/// applied to all subsequent events so the timeline closes up.
pub fn quantize(cast: &mut Cast, mark_in: f64, mark_out: f64, max_gap: f64) {
    if max_gap < 0.0 || mark_out <= mark_in {
        return;
    }
    let mut total_shift = 0.0;
    let mut prev_time: Option<f64> = None;
    for ev in &mut cast.events {
        let original = ev.time;
        ev.time -= total_shift;
        if matches!(ev.kind, EventKind::Output) && original >= mark_in && original < mark_out {
            if let Some(prev) = prev_time {
                let gap = ev.time - prev;
                if gap > max_gap {
                    let trim = gap - max_gap;
                    ev.time -= trim;
                    total_shift += trim;
                }
            }
            prev_time = Some(ev.time);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cast::{Cast, Event, EventKind, Header};

    fn mk(times: &[f64]) -> Cast {
        Cast {
            header: Header::default(),
            events: times
                .iter()
                .map(|&t| Event {
                    time: t,
                    kind: EventKind::Output,
                    data: "x".to_string(),
                })
                .collect(),
            source_version: 2,
        }
    }

    #[test]
    fn cut_removes_window_and_shifts_tail() {
        let mut c = mk(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0]);
        let removed = cut(&mut c, 1.5, 3.5);
        assert_eq!(removed, 2);
        let times: Vec<f64> = c.events.iter().map(|e| e.time).collect();
        assert_eq!(times, vec![0.0, 1.0, 2.0, 3.0]);
    }

    #[test]
    fn speed_2x_halves_span() {
        let mut c = mk(&[0.0, 1.0, 2.0, 3.0, 4.0]);
        speed(&mut c, 1.0, 3.0, 2.0);
        let times: Vec<f64> = c.events.iter().map(|e| e.time).collect();
        // Span [1,3) (2s) becomes 1s. Events: 0, 1, 1.5, 2, 3.
        assert_eq!(times.len(), 5);
        assert!((times[0] - 0.0).abs() < 1e-6);
        assert!((times[1] - 1.0).abs() < 1e-6);
        assert!((times[2] - 1.5).abs() < 1e-6);
        assert!((times[3] - 2.0).abs() < 1e-6);
        assert!((times[4] - 3.0).abs() < 1e-6);
    }

    #[test]
    fn quantize_caps_idle_gaps() {
        let mut c = mk(&[0.0, 5.0, 5.1, 10.0]);
        // mark_out is exclusive, so use 10.001 to include the last event.
        quantize(&mut c, 0.0, 10.001, 0.5);
        let times: Vec<f64> = c.events.iter().map(|e| e.time).collect();
        // Gap 0->5 trimmed to 0.5. Gap 5->5.1 untouched. Gap 5.1->10 trimmed to 0.5.
        assert!((times[0] - 0.0).abs() < 1e-6);
        assert!((times[1] - 0.5).abs() < 1e-6);
        assert!((times[2] - 0.6).abs() < 1e-6);
        assert!((times[3] - 1.1).abs() < 1e-6);
    }

    #[test]
    fn quantize_passthrough_outside_window() {
        let mut c = mk(&[0.0, 5.0, 10.0]);
        // Window doesn't include event #2 (at 5.0), so nothing should change.
        quantize(&mut c, 100.0, 200.0, 0.5);
        let times: Vec<f64> = c.events.iter().map(|e| e.time).collect();
        assert_eq!(times, vec![0.0, 5.0, 10.0]);
    }
}
