//! Playback engine: advances `current_time` by wall-clock dt * speed, feeds any
//! events whose timestamp falls into the just-elapsed window into the VT.

use crate::cast::{Cast, EventKind};
use crate::snapshot::parse_resize;
use avt::Vt;
use std::time::Instant;

pub struct Playback {
    pub current_time: f64,
    /// Index of next event NOT yet applied at `current_time`.
    pub next_idx: usize,
    pub playing: bool,
    pub speed: f64,
    last_tick: Instant,
}

impl Playback {
    pub fn new() -> Self {
        Playback {
            current_time: 0.0,
            next_idx: 0,
            playing: false,
            speed: 1.0,
            last_tick: Instant::now(),
        }
    }

    /// Call once per UI frame. Advances time when playing and applies output
    /// events to `vt`. Caller is responsible for redrawing afterward.
    /// Returns true if any events were applied (i.e. the viewport may have changed).
    pub fn tick(&mut self, vt: &mut Vt, cast: &Cast) -> bool {
        let now = Instant::now();
        let real_dt = now.duration_since(self.last_tick).as_secs_f64();
        self.last_tick = now;
        if !self.playing {
            return false;
        }
        let dt = real_dt * self.speed;
        self.current_time += dt;
        let mut applied = false;
        while self.next_idx < cast.events.len()
            && cast.events[self.next_idx].time <= self.current_time
        {
            let ev = &cast.events[self.next_idx];
            match ev.kind {
                EventKind::Output => {
                    vt.feed_str(&ev.data);
                    applied = true;
                }
                EventKind::Resize => {
                    if let Some((c, r)) = parse_resize(&ev.data) {
                        vt.resize(c, r);
                        applied = true;
                    }
                }
                _ => {}
            }
            self.next_idx += 1;
        }
        // Auto-pause at end.
        if self.next_idx >= cast.events.len() {
            self.playing = false;
        }
        applied
    }

    pub fn toggle(&mut self) {
        // Reset wall-clock baseline so paused time doesn't get charged on resume.
        self.last_tick = Instant::now();
        self.playing = !self.playing;
    }

    /// Reset the wall-clock baseline. Call after a seek so the next tick
    /// doesn't apply a huge dt.
    pub fn reset_clock(&mut self) {
        self.last_tick = Instant::now();
    }
}
