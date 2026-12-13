use super::*;

/// One test: the storage root is process-wide state
#[test]
fn logs_live_in_the_client_folder_of_the_storage_root() {
    let root = std::env::temp_dir().join(format!("fream-client-dir-test-{}", std::process::id()));

    set_storage_root("");
    assert!(client_dir().is_none());
    assert!(logs_dir("remote-play").is_none());

    set_storage_root(&format!("  {}  ", root.display()));
    assert_eq!(client_dir(), Some(root.join("Client")));
    let dir = logs_dir("remote-play").unwrap();
    assert_eq!(dir, root.join("Client").join("logs").join("remote-play"));
    assert!(dir.is_dir());

    set_storage_root("");
    assert!(client_dir().is_none());
    let _ = std::fs::remove_dir_all(&root);
}
