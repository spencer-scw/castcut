//! Event density binning for the timeline scrubber.

use crate::cast::{Cast, EventKind};

/// Bin event counts (and total bytes) into `n_bins` buckets across the cast
/// duration. Used by the timeline widget to render a per-column intensity bar.
pub struct DensityBins {
    #[allow(dead_code)] // event-count view of the same bins; not used yet
    pub counts: Vec<u32>,
    pub bytes: Vec<u32>,
    #[allow(dead_code)]
    pub duration: f64,
}

impl DensityBins {
    pub fn build(cast: &Cast, n_bins: usize) -> Self {
        let duration = cast.duration().max(f64::EPSILON);
        let n_bins = n_bins.max(1);
        let mut counts = vec![0u32; n_bins];
        let mut bytes = vec![0u32; n_bins];
        for ev in &cast.events {
            if !matches!(ev.kind, EventKind::Output) {
                continue;
            }
            let frac = (ev.time / duration).clamp(0.0, 0.9999999);
            let bin = (frac * n_bins as f64) as usize;
            counts[bin] = counts[bin].saturating_add(1);
            bytes[bin] = bytes[bin].saturating_add(ev.data.len() as u32);
        }
        DensityBins {
            counts,
            bytes,
            duration,
        }
    }

    pub fn max_bytes(&self) -> u32 {
        self.bytes.iter().copied().max().unwrap_or(0)
    }
}
