use super::*;

/// Counters are one sorted line
#[test]
fn counters_are_one_sorted_line() {
    let mut c = BTreeMap::new();
    c.insert("host.rx_pad_pressed", 12);
    c.insert("host.drop_mode_off", 3);
    c.insert("host.rx_pad", 250);
    assert_eq!(format_counters(&c), "host.drop_mode_off=3 host.rx_pad=250 host.rx_pad_pressed=12");
}

/// Finds the processes that have a file open
#[test]
fn finds_the_processes_that_have_a_file_open() {
    let path = std::env::temp_dir().join(format!("fream-input-diag-test-{}", std::process::id()));
    std::fs::write(&path, b"x").unwrap();
    let path = path.canonicalize().unwrap();
    let held = std::fs::File::open(&path).unwrap();
    let readers = processes_with_open(&path);
    let me = format!("{} (", std::process::id());
    assert!(readers.iter().any(|r| r.starts_with(&me)), "{:?}", readers);
    drop(held);
    assert!(!processes_with_open(&path).iter().any(|r| r.starts_with(&me)));
    let _ = std::fs::remove_file(&path);
}

/// Manual: `FREAM_TEST_X_DISPLAY=:N cargo test focus_of_a_live_display -- --ignored --nocapture`, e.g. a headless
/// gamescope with a game or glxgears
#[test]
#[ignore]
fn focus_of_a_live_display() {
    let display = std::env::var("FREAM_TEST_X_DISPLAY").expect("FREAM_TEST_X_DISPLAY");
    let (conn, screen) = x11rb::connect(Some(&display)).unwrap();
    let text = describe_focus(&conn, screen).unwrap();
    println!("{}", text);
    assert!(text.contains("input focus="));
}
