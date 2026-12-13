use super::*;

/// Helper Method: Control values with the given buttons fully pressed
///
/// # Arguments
/// * `down` - &[&str] pressed buttons
///
/// # Returns
/// HashMap<String, f32>
fn controls(down: &[&str]) -> HashMap<String, f32> {
    down.iter().map(|b| (b.to_string(), 1.0)).collect()
}

/// Reads combinations in a fixed order
#[test]
fn reads_combinations_in_a_fixed_order() {
    assert_eq!(parse("guide"), Some(vec!["guide"]));
    assert_eq!(parse("start+back"), Some(vec!["back", "start"]));
    assert_eq!(parse(" l1 + r1 + y "), Some(vec!["y", "l1", "r1"]));
    assert_eq!(parse(DEFAULT_PAD_HOTKEY), Some(vec!["guide"]));
}

/// Rejects unknown buttons, sticks, duplicates and too many
#[test]
fn rejects_unknown_buttons_sticks_duplicates_and_too_many() {
    assert!(parse("").is_none());
    assert!(parse("guide+").is_none());
    assert!(parse("lsUp").is_none());
    assert!(parse("a+a").is_none());
    assert!(parse("a+b+x+y+start").is_none());
}

/// Fires once when the last button goes down
#[test]
fn fires_once_when_the_last_button_goes_down() {
    let combo = parse("back+start").unwrap();
    let mut s = ComboState::default();
    assert!(!s.step(&combo, &controls(&["back"])), "only one of two");
    assert!(s.step(&combo, &controls(&["back", "start"])));
    assert!(!s.step(&combo, &controls(&["back", "start"])), "held, no repeat");
    assert!(!s.step(&combo, &controls(&["back"])));
    assert!(s.step(&combo, &controls(&["back", "start"])), "pressed again");
    assert!(!s.step(&combo, &controls(&["a"])));
}

/// A half pulled trigger counts from the threshold on
#[test]
fn a_half_pulled_trigger_counts_from_the_threshold_on() {
    let combo = parse("l2+r2").unwrap();
    let mut s = ComboState::default();
    let mut c = controls(&["l2"]);
    c.insert("r2".into(), 0.3);
    assert!(!s.step(&combo, &c));
    c.insert("r2".into(), 0.6);
    assert!(s.step(&combo, &c));
}

/// The buttons of the combination do not navigate the overlay
#[test]
fn the_buttons_of_the_combination_do_not_navigate_the_overlay() {
    let events = vec![
        NavEvent::Button { button: "start" },
        NavEvent::Button { button: "a" },
        NavEvent::Move { dir: "up" },
        NavEvent::Button { button: "back" },
    ];
    assert_eq!(
        without_combo(events.clone(), &["back", "start"]),
        vec![NavEvent::Button { button: "a" }, NavEvent::Move { dir: "up" }]
    );
    assert_eq!(without_combo(events.clone(), &["guide"]), events);
}
