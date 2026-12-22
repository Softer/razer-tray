use razer_tray::{apply_debounce, apply_sleep_detection, format_device_label, is_poll_due};
use std::time::Duration;

const TICK: Duration = Duration::from_secs(5);

/// Replays the main loop for one device. `reads` holds the outcome of each
/// battery read, the first one being the read at discovery. Returns, per tick,
/// whether the device was read and the displayed level.
fn replay(reads: &[Option<u8>], ticks: u32) -> Vec<(bool, Option<u8>)> {
    let mut reads = reads.iter().copied();
    let mut level = reads.next().expect("discovery read");
    let mut last_raw = level;
    let mut failed_reads = u8::from(level.is_none());
    let mut since_last_poll = Duration::ZERO;
    let mut out = Vec::new();
    for _ in 0..ticks {
        since_last_poll += TICK;
        let due = is_poll_due(failed_reads, since_last_poll, TICK);
        if due {
            let raw = reads.next().expect("more reads than expected");
            since_last_poll = Duration::ZERO;
            failed_reads = if raw.is_none() { failed_reads + 1 } else { 0 };
            let post_sleep = apply_sleep_detection(raw, level, false);
            level = apply_debounce(post_sleep, level, last_raw);
            last_raw = post_sleep;
        }
        out.push((due, level));
    }
    out
}

fn read_ticks(replayed: &[(bool, Option<u8>)]) -> Vec<usize> {
    (1..)
        .zip(replayed)
        .filter(|(_, (due, _))| *due)
        .map(|(tick, _)| tick)
        .collect()
}

#[test]
fn sleep_detection_keeps_prev_on_none() {
    assert_eq!(
        apply_sleep_detection(None, Some(50), false),
        Some(50),
        "None (raw 0 = USB failure) from prev=50% means sleep, keep prev"
    );
}

#[test]
fn sleep_detection_drops_when_prev_was_low() {
    assert_eq!(
        apply_sleep_detection(None, Some(3), false),
        None,
        "prev below MIN_DROP=5 means battery was already near-dead, accept None"
    );
}

#[test]
fn sleep_detection_drops_when_charging() {
    assert_eq!(
        apply_sleep_detection(None, Some(50), true),
        None,
        "charging + None is not sleep, pass through"
    );
}

#[test]
fn sleep_detection_passes_normal_levels() {
    assert_eq!(apply_sleep_detection(Some(72), Some(73), false), Some(72));
    assert_eq!(apply_sleep_detection(Some(50), Some(50), false), Some(50));
}

#[test]
fn sleep_detection_first_appearance_returns_raw() {
    assert_eq!(apply_sleep_detection(Some(80), None, false), Some(80));
    assert_eq!(apply_sleep_detection(None, None, false), None);
}

#[test]
fn debounce_commits_when_unchanged() {
    assert_eq!(apply_debounce(Some(50), Some(50), Some(50)), Some(50));
}

#[test]
fn debounce_holds_first_change() {
    assert_eq!(
        apply_debounce(Some(49), Some(50), Some(50)),
        Some(50),
        "single transient drop is held back, not committed"
    );
}

#[test]
fn debounce_commits_after_second_matching_read() {
    assert_eq!(
        apply_debounce(Some(49), Some(50), Some(49)),
        Some(49),
        "two consecutive same readings flip the displayed level"
    );
}

#[test]
fn debounce_first_appearance_commits_immediately() {
    assert_eq!(
        apply_debounce(Some(80), None, None),
        Some(80),
        "no previous level (first read or post-reconnect) commits without confirmation"
    );
}

#[test]
fn debounce_oscillation_never_commits() {
    let mut last_raw = Some(50);
    let mut displayed = Some(50);
    for &raw in &[Some(49), Some(50), Some(49), Some(50)] {
        displayed = apply_debounce(raw, displayed, last_raw);
        last_raw = raw;
    }
    assert_eq!(
        displayed,
        Some(50),
        "alternating noise must never reach a stable commit"
    );
}

#[test]
fn debounce_disconnect_takes_two_ticks() {
    let displayed_after_first = apply_debounce(None, Some(50), Some(50));
    assert_eq!(displayed_after_first, Some(50));
    let displayed_after_second = apply_debounce(None, Some(50), None);
    assert_eq!(displayed_after_second, None);
}

#[test]
fn format_label_handles_all_cases() {
    assert_eq!(
        format_device_label(Some("Razer DeathAdder V3 Pro"), Some(67), false),
        "Razer DeathAdder V3 Pro: 67%"
    );
    assert_eq!(
        format_device_label(Some("Razer BlackWidow V3 Pro"), Some(23), true),
        "Razer BlackWidow V3 Pro: 23% (charging)"
    );
    assert_eq!(
        format_device_label(Some("Razer Viper Ultimate"), None, false),
        "Razer Viper Ultimate: not found"
    );
    assert_eq!(
        format_device_label(None, Some(50), false),
        "Razer Device: 50%",
        "missing name falls back to DEFAULT_DEVICE_NAME"
    );
}

#[test]
fn poll_due_every_tick_while_awake() {
    assert!(is_poll_due(0, TICK, TICK));
    assert!(
        !is_poll_due(0, Duration::ZERO, TICK),
        "a device read at discovery is not read again in the same tick"
    );
}

#[test]
fn poll_due_next_tick_after_single_failed_read() {
    assert!(
        is_poll_due(1, TICK, TICK),
        "one failed read may be a glitch or a receiver still starting up"
    );
}

#[test]
fn poll_due_once_a_minute_while_asleep() {
    for failed_reads in [2, 3, u8::MAX] {
        assert!(!is_poll_due(failed_reads, TICK, TICK));
        assert!(!is_poll_due(failed_reads, Duration::from_secs(59), TICK));
        assert!(is_poll_due(failed_reads, Duration::from_secs(60), TICK));
    }
}

#[test]
fn sleeping_device_keeps_level_and_is_read_once_a_minute() {
    let replayed = replay(&[Some(50), None, None, None, None], 26);
    assert_eq!(read_ticks(&replayed), [1, 2, 14, 26]);
    assert!(replayed.iter().all(|&(_, level)| level == Some(50)));
}

#[test]
fn new_level_after_wake_is_confirmed_on_next_tick() {
    let replayed = replay(&[Some(50), None, None, Some(48), Some(48)], 15);
    assert_eq!(read_ticks(&replayed), [1, 2, 14, 15]);
    assert_eq!(replayed[13].1, Some(50), "first new reading is held back");
    assert_eq!(replayed[14].1, Some(48), "confirmed 5 seconds later");
}

#[test]
fn device_asleep_at_startup_shows_level_on_first_good_read() {
    let replayed = replay(&[None, None, Some(80)], 13);
    assert_eq!(read_ticks(&replayed), [1, 13]);
    assert_eq!(replayed[11].1, None);
    assert_eq!(replayed[12].1, Some(80));
}

#[test]
fn failed_read_at_startup_recovers_on_next_tick() {
    let replayed = replay(&[None, Some(80)], 1);
    assert_eq!(replayed, [(true, Some(80))]);
}

#[test]
fn near_empty_device_still_drops_after_two_failed_reads() {
    let replayed = replay(&[Some(3), None, None], 2);
    assert_eq!(replayed, [(true, Some(3)), (true, None)]);
}
