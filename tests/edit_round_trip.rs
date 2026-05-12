//! Integration test: load demo.cast → cut a window → save → reload → verify.

use std::env;
use std::path::PathBuf;

// We're using castcut's public modules from the library side. Since the crate
// is currently bin-only, we recompile the relevant code inline as needed via
// the bin's modules. Easiest path: declare the modules we need via `path`.
#[path = "../src/cast.rs"]
mod cast;
#[path = "../src/edit.rs"]
mod edit;

#[test]
fn cut_then_save_then_reload_round_trips() {
    let cast = cast::Cast::load("fixtures/demo.cast").expect("load demo");
    let orig_duration = cast.duration();
    let orig_count = cast.events.len();
    assert!(orig_duration > 14.0);

    let mut edited = cast.clone();
    // Cut the sleep section: between events around t=3.0 and t=9.4.
    let removed = edit::cut(&mut edited, 3.5, 9.3);
    assert!(removed > 0, "cut should have removed at least one event");

    // Save to a temp file and reload.
    let mut tmp: PathBuf = env::temp_dir();
    tmp.push(format!("castcut_round_trip_{}.cast", std::process::id()));
    edited.save(&tmp).expect("save");
    let reloaded = cast::Cast::load(&tmp).expect("reload");
    let _ = std::fs::remove_file(&tmp);

    assert_eq!(reloaded.events.len(), edited.events.len());
    assert_eq!(reloaded.events.len(), orig_count - removed);
    assert!(reloaded.duration() < orig_duration);
    assert!((reloaded.duration() - edited.duration()).abs() < 1e-6);

    // Times should still be monotonically nondecreasing.
    for w in reloaded.events.windows(2) {
        assert!(w[0].time <= w[1].time, "events not monotonic");
    }
}
