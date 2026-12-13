use super::*;

/// Helper Method: Layout from setxkbmap like text
///
/// # Arguments
/// * `layout` - layout
/// * `variant` - variant
///
/// # Returns
/// KeyboardLayout, None if invalid
fn layout(layout: &str, variant: &str) -> Option<KeyboardLayout> {
    Some(KeyboardLayout { layout: layout.into(), variant: variant.into(), options: None })
}

/// Gnome german keymap
#[test]
fn gnome_german_keymap() {
    // Measured: GNOME, mutter names its compiled keymap like this for the German layout
    assert_eq!(parse_symbols_name("pc_de_inet(evdev)"), layout("de", ""));
}

/// Plus separated names with variant
#[test]
fn plus_separated_names_with_variant() {
    assert_eq!(parse_symbols_name("pc+de(nodeadkeys)+inet(evdev)"), layout("de", "nodeadkeys"));
}

/// Several layouts keep their group order
#[test]
fn several_layouts_keep_their_group_order() {
    assert_eq!(parse_symbols_name("pc+us+de(nodeadkeys):2+inet(evdev)"), layout("us,de", ",nodeadkeys"));
    assert_eq!(parse_symbols_name("pc_fr(oss_latin9)_ru:3_de:2_inet(evdev)"), layout("fr,de,ru", "oss_latin9,,"));
}

/// Options and inet are no layouts
#[test]
fn options_and_inet_are_no_layouts() {
    assert_eq!(parse_symbols_name("pc+us+inet(evdev)+ctrl(nocaps)+compose(ralt)"), layout("us", ""));
}

/// Unknown names give none
#[test]
fn unknown_names_give_none() {
    assert_eq!(parse_symbols_name("(unnamed)"), None);
    assert_eq!(parse_symbols_name(""), None);
    assert_eq!(parse_symbols_name("pc"), None);
}

/// Symbols name from keymap text
#[test]
fn symbols_name_from_keymap_text() {
    let keymap = "xkb_keymap {\nxkb_keycodes \"evdev_aliases(qwertz)\" {\n};\nxkb_symbols \"pc_de_inet(evdev)\" {\n\tname[1]=\"German\";\n};\n};";
    assert_eq!(keymap_symbols_name(keymap), Some("pc_de_inet(evdev)"));
    assert_eq!(keymap_symbols_name("xkb_keymap {}"), None);
}

/// X11 rules names
#[test]
fn x11_rules_names() {
    let value = b"evdev\0pc105\0de,us\0nodeadkeys,\0caps:escape\0";
    assert_eq!(
        parse_rules_names(value),
        Some(KeyboardLayout { layout: "de,us".into(), variant: "nodeadkeys,".into(), options: Some("caps:escape".into()) })
    );
    assert_eq!(parse_rules_names(b"evdev\0pc105\0\0\0\0"), None);
}

/// Gamescope env contains layout and variant
#[test]
fn gamescope_env_contains_layout_and_variant() {
    let kb = KeyboardLayout { layout: "de".into(), variant: "nodeadkeys".into(), options: Some("caps:escape".into()) };
    if std::env::var_os("XKB_DEFAULT_LAYOUT").is_none() {
        let env = kb.gamescope_env();
        assert!(env.contains(&("XKB_DEFAULT_LAYOUT", "de".to_string())));
        assert!(env.contains(&("XKB_DEFAULT_VARIANT", "nodeadkeys".to_string())));
        assert!(env.contains(&("XKB_DEFAULT_OPTIONS", "caps:escape".to_string())));
    }
}

/// Live: `cargo test host_keyboard_layout_live -- --ignored --nocapture`.
#[test]
#[ignore]
fn host_keyboard_layout_live() {
    let kb = host_keyboard_layout().expect("no layout found");
    println!("{:?}", kb);
}
