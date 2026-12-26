use hush_core::time::Timestamp;
use std::{thread::sleep, time::Duration};

/// Labels such as "5m" step with the minute of the real clock, which hardly moves while a
/// test plays seconds on its own. Near the end of one they would step again and again, so
/// this waits until `seconds` can be played.
pub fn far_from_the_minute(seconds: u64) {
    let left = 60_000 - Timestamp::now().0.rem_euclid(60_000) as u64;
    if left < seconds * 1_000 {
        sleep(Duration::from_millis(left + 100));
    }
}
