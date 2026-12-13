use super::*;

/// Manual, creates a real uinput controller for a moment, not while a game runs:
/// `cargo test virtual_controller_event_node -- --ignored --nocapture`
#[test]
#[ignore]
fn virtual_controller_event_node() {
    let dev = VirtualInputDevice::create("diagtest").unwrap();
    let sysname = dev.sysname.clone().expect("UI_GET_SYSNAME");
    assert!(sysname.starts_with("input"), "{}", sysname);
    let mut node = None;
    for _ in 0..20 {
        node = event_node_of(&sysname).filter(|n| n.exists());
        if node.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let node = node.expect("event node");
    println!("{} -> {}", sysname, node.display());
    // udev adds the user ACL, uaccess a moment after the node appears
    std::thread::sleep(std::time::Duration::from_millis(1000));
    let held = std::fs::File::open(&node).unwrap();
    let me = format!("{} (", std::process::id());
    assert!(crate::streaming::input_diag::processes_with_open(&node).iter().any(|r| r.starts_with(&me)));
    drop(held);
}
