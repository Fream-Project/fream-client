use super::*;

/// Parses modifiers and the physical key
#[test]
fn parses_modifiers_and_the_physical_key() {
    let k = Hotkey::parse("Shift+Tab").unwrap();
    assert_eq!((k.shift, k.ctrl, k.alt, k.super_key, k.evdev), (true, false, false, false, 15));
    assert_eq!(k.x_keycode(), Some(23));
    assert_eq!(k.x_modifiers(), 1);

    let k = Hotkey::parse("Ctrl+Alt+Super+KeyO").unwrap();
    assert_eq!(k.x_modifiers(), (1 << 2) | (1 << 3) | (1 << 6));
    assert_eq!(k.evdev, 24);

    let k = Hotkey::parse("F12").unwrap();
    assert_eq!(k.x_modifiers(), 0);
    assert_eq!(k.x_keycode(), Some(96));
}

/// Rejects unknown keys and modifiers
#[test]
fn rejects_unknown_keys_and_modifiers() {
    assert!(Hotkey::parse("").is_none());
    assert!(Hotkey::parse("Shift+").is_none());
    assert!(Hotkey::parse("Hyper+Tab").is_none());
    assert!(Hotkey::parse("Shift+NoSuchKey").is_none());
}

/// The default is shift tab
#[test]
fn the_default_is_shift_tab() {
    assert_eq!(Hotkey::parse(DEFAULT_HOTKEY), Hotkey::parse("Shift+Tab"));
}

/// Manual: `FREAM_TEST_X_DISPLAY=:N cargo test grabs_and_regrabs_on_a_live_display -- --ignored`, any X display, e.g
/// a headless gamescope
#[test]
#[ignore]
fn grabs_and_regrabs_on_a_live_display() {
    let display = std::env::var("FREAM_TEST_X_DISPLAY").expect("FREAM_TEST_X_DISPLAY");
    let grab = crate::overlay::x11::HotkeyGrab::spawn(Some(&display), Hotkey::parse("Ctrl+Shift+KeyO").unwrap(), || {})
        .unwrap();
    grab.set(Hotkey::parse("F12").unwrap()).unwrap();
    grab.set(Hotkey::parse(DEFAULT_HOTKEY).unwrap()).unwrap();
}
