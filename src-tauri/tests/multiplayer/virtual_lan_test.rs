//! Unit tests for `src/multiplayer/virtual_lan.rs`, included there as child module `tests`

use super::*;
use std::io::Write;
use std::os::fd::FromRawFd;

/// Helper Method: Pipe as two files
///
/// # Returns
/// Reader and writer
fn pipe() -> (File, File) {
    let mut fds = [0; 2];
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) }
}

/// Tap readable waits with timeout
#[test]
fn tap_readable_waits_with_timeout() {
    let (read, mut write) = pipe();
    let start = Instant::now();
    assert!(!tap_readable(&read, 50), "nothing to read");
    assert!(start.elapsed() >= Duration::from_millis(40), "waited for the timeout");
    assert!(start.elapsed() < Duration::from_secs(1));

    write.write_all(b"frame").unwrap();
    assert!(tap_readable(&read, 50), "data is readable");

    // The other end closed, like a deleted interface: reported readable so read() can fail and end the reader
    let (read, write) = pipe();
    drop(write);
    assert!(tap_readable(&read, 50));
}

/// Split candidates drops empty entries
#[test]
fn split_candidates_drops_empty_entries() {
    assert_eq!(split_candidates("a:1, b:2,,"), vec!["a:1".to_string(), "b:2".to_string()]);
    assert!(split_candidates("").is_empty());
}

/// Needs a TAP: run in a private network namespace, e.g
/// `unshare -rn sh -c 'ip tuntap add dev ftest0 mode tap && <test binary> --ignored tap_free_after_reader_stops'`.
#[test]
#[ignore]
fn tap_free_after_reader_stops() {
    let name = std::env::var("FREAM_TEST_TAP").unwrap_or_else(|_| "ftest0".to_string());
    let tap = open_tap_device(&name).expect("open test TAP");
    let (stop_tx, stop_rx) = watch::channel(false);
    let (frames_tx, _frames_rx) = mpsc::unbounded_channel();
    let reader = spawn_tap_reader(tap, stop_rx, frames_tx);
    std::thread::sleep(Duration::from_millis(100));

    // While the session runs the TAP is taken, only one descriptor can attach
    assert!(open_tap_device(&name).is_err(), "second attach must fail while the reader runs");

    // Stopped without any traffic: the reader ends within its poll interval and frees the TAP
    let start = Instant::now();
    stop_tx.send(true).unwrap();
    reader.join().unwrap();
    assert!(start.elapsed() < Duration::from_millis(TAP_POLL_MS as u64 * 3), "reader ended quickly");
    open_tap_device(&name).expect("TAP free for the next session");

    // A session dropped without a stop ends its reader as well
    let tap = open_tap_device(&name).unwrap();
    let (stop_tx, stop_rx) = watch::channel(false);
    let (frames_tx, _frames_rx) = mpsc::unbounded_channel();
    let reader = spawn_tap_reader(tap, stop_rx, frames_tx);
    drop(stop_tx);
    reader.join().unwrap();
    open_tap_device(&name).expect("TAP free after a dropped session");
}

/// Helper Method: Lobby member
///
/// # Arguments
/// * `id` - user id
/// * `ip` - virtual IP
///
/// # Returns
/// PeerMemberInput
fn member(id: &str, ip: &str) -> PeerMemberInput {
    PeerMemberInput { user_id: id.into(), virtual_ip_address: ip.into(), virtual_mac_address: "02:00:00:00:00:01".into() }
}

/// Member list changes include new addresses
#[tokio::test]
async fn member_list_changes_include_new_addresses() {
    let (stop_tx, _stop_rx) = watch::channel(false);
    let (ws_tx, _ws_rx) = mpsc::unbounded_channel();
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let session = ActiveSession {
        user_id: "me".into(),
        network_id: "net".into(),
        server_url: String::new(),
        jwt: String::new(),
        virtual_ip: "10.0.0.2".into(),
        virtual_mac: "02:00:00:00:00:02".into(),
        local_udp_port: 0,
        candidate_payload: String::new(),
        lan_subnet: Ipv4Net::parse("10.0.0.0/24").unwrap(),
        udp_socket: socket,
        stop_tx,
        ws_outbound_tx: ws_tx,
        peers: Arc::new(RwLock::new(HashMap::new())),
        ping_samples: Arc::new(Mutex::new(HashMap::new())),
        tap_reader: None,
        tap_writer: Weak::new(),
    };
    let me = member("me", "10.0.0.2");
    assert!(apply_member_list(&session, vec![me.clone(), member("a", "10.0.0.3")]).await.changed, "new member");
    assert!(!apply_member_list(&session, vec![me.clone(), member("a", "10.0.0.3")]).await.changed, "same list");
    assert!(apply_member_list(&session, vec![me.clone(), member("a", "10.0.0.9")]).await.changed, "new address");
    let left = apply_member_list(&session, vec![me]).await;
    assert!(left.changed && left.still_member, "member left");
}
