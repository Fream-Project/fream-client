//! Unit tests for `src/input/ui_nav.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Helper Method: Control values from pairs
///
/// # Arguments
/// * `pairs` - control and value
///
/// # Returns
/// Map control to value
fn controls(pairs: &[(&str, f32)]) -> HashMap<String, f32> {
    pairs.iter().map(|(k, v)| (k.to_string(), *v)).collect()
}

/// Direction fires once then repeats while held
#[test]
fn direction_fires_once_then_repeats_while_held() {
    let mut s = NavState::default();
    let t0 = Instant::now();
    let down = controls(&[("dpadDown", 1.0)]);
    assert_eq!(s.step(&down, t0), vec![NavEvent::Move { dir: "down" }]);
    assert!(s.step(&down, t0 + Duration::from_millis(100)).is_empty(), "no repeat before the delay");
    assert_eq!(s.step(&down, t0 + REPEAT_DELAY), vec![NavEvent::Move { dir: "down" }]);
    assert!(s.step(&down, t0 + REPEAT_DELAY + Duration::from_millis(50)).is_empty());
    assert_eq!(s.step(&down, t0 + REPEAT_DELAY + REPEAT_EVERY), vec![NavEvent::Move { dir: "down" }]);
    // Released and pressed again: fires at once
    assert!(s.step(&controls(&[]), t0 + Duration::from_secs(2)).is_empty());
    assert_eq!(s.step(&down, t0 + Duration::from_secs(2)), vec![NavEvent::Move { dir: "down" }]);
}

/// Left stick counts from half deflection
#[test]
fn left_stick_counts_from_half_deflection() {
    let mut s = NavState::default();
    let t0 = Instant::now();
    assert!(s.step(&controls(&[("lsLeft", 0.3)]), t0).is_empty());
    assert_eq!(s.step(&controls(&[("lsLeft", 0.8)]), t0), vec![NavEvent::Move { dir: "left" }]);
}

/// Buttons fire once per press
#[test]
fn buttons_fire_once_per_press() {
    let mut s = NavState::default();
    let t0 = Instant::now();
    let a = controls(&[("a", 1.0)]);
    assert_eq!(s.step(&a, t0), vec![NavEvent::Button { button: "a" }]);
    assert!(s.step(&a, t0 + Duration::from_secs(1)).is_empty(), "held A does not repeat");
    assert!(s.step(&controls(&[]), t0 + Duration::from_secs(1)).is_empty());
    assert_eq!(s.step(&a, t0 + Duration::from_secs(1)), vec![NavEvent::Button { button: "a" }]);
}

/// Right stick scrolls with deadzone and rate
#[test]
fn right_stick_scrolls_with_deadzone_and_rate() {
    let mut s = NavState::default();
    let t0 = Instant::now();
    assert!(s.step(&controls(&[("rsDown", 0.1)]), t0).is_empty(), "inside the deadzone");
    assert_eq!(s.step(&controls(&[("rsDown", 0.6)]), t0), vec![NavEvent::Scroll { x: 0.0, y: 0.6 }]);
    assert!(s.step(&controls(&[("rsDown", 0.6)]), t0 + Duration::from_millis(5)).is_empty(), "rate limited");
    assert_eq!(
        s.step(&controls(&[("rsDown", 0.6)]), t0 + SCROLL_EVERY),
        vec![NavEvent::Scroll { x: 0.0, y: 0.6 }]
    );
}

/// Reset swallows what is held
#[test]
fn reset_swallows_what_is_held() {
    // A button pressed while no Fream window was focused must not fire when the window gets the focus
    let mut s = NavState::default();
    let held = controls(&[("a", 1.0), ("dpadUp", 1.0)]);
    s.reset_to(&held);
    let t = Instant::now();
    assert!(s.step(&held, t).is_empty());
    assert!(s.step(&held, t + Duration::from_secs(5)).is_empty(), "no repeat of a swallowed direction");
    assert!(s.step(&controls(&[]), t + Duration::from_secs(5)).is_empty());
    assert_eq!(s.step(&controls(&[("a", 1.0)]), t + Duration::from_secs(5)), vec![NavEvent::Button { button: "a" }]);
}
