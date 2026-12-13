//! Unit tests for `src/multiplayer/connection.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Helper Method: Peer without addresses
///
/// # Returns
/// PeerInfo
fn peer() -> PeerInfo {
    PeerInfo::new("peer".into(), "10.0.0.3".into(), "02:00:00:00:00:03".into(), [2, 0, 0, 0, 0, 3], false)
}

/// Offer payload round trip
#[test]
fn offer_payload_round_trip() {
    let payload = offer_payload("abc123", "192.168.1.5:4000,1.2.3.4:5000");
    assert_eq!(split_offer_payload(&payload), (Some("abc123"), "192.168.1.5:4000,1.2.3.4:5000"));
    // Without tag, older format the whole payload is the candidate list
    assert_eq!(split_offer_payload("192.168.1.5:4000"), (None, "192.168.1.5:4000"));
    assert_eq!(split_offer_payload("|192.168.1.5:4000"), (None, "192.168.1.5:4000"));
}

/// New session tag drops stale link
#[test]
fn new_session_tag_drops_stale_link() {
    let mut p = peer();
    // First tag: just remembered
    assert!(!adopt_session_tag(&mut p, Some("s1"), "me"));
    p.connected = true;
    p.endpoint = Some("1.2.3.4:5000".parse().unwrap());
    p.candidates = vec!["1.2.3.4:5000".parse().unwrap()];
    // Same tag again or no tag: nothing changes
    assert!(!adopt_session_tag(&mut p, Some("s1"), "me"));
    assert!(!adopt_session_tag(&mut p, None, "me"));
    assert!(p.connected);
    // Peer reconnected with a new session: old endpoint and candidates are gone
    assert!(adopt_session_tag(&mut p, Some("s2"), "me"));
    assert!(!p.connected && !p.relayed);
    assert!(p.endpoint.is_none() && p.candidates.is_empty());
    assert_eq!(p.session_tag.as_deref(), Some("s2"));
}

/// Server messages without sender parse
#[test]
fn server_messages_without_sender_parse() {
    let msg: SignalingMessage = serde_json::from_str(
        r#"{"type":"MEMBERS_CHANGED","senderId":null,"targetId":null,"networkId":"n1","payload":null}"#,
    )
    .unwrap();
    assert_eq!(msg.msg_type, "MEMBERS_CHANGED");
    assert_eq!(msg.sender_id, "");
    let msg: SignalingMessage = serde_json::from_str(r#"{"type":"PEER_OFFLINE","senderId":"u2","payload":"bye"}"#).unwrap();
    assert_eq!(msg.sender_id, "u2");
}

/// Wait for stop ends on stop and on dropped session
#[tokio::test]
async fn wait_for_stop_ends_on_stop_and_on_dropped_session() {
    use std::time::Duration;
    // Stop requested
    let (tx, mut rx) = watch::channel(false);
    let waiter = tokio::spawn(async move { wait_for_stop(&mut rx).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!waiter.is_finished(), "must wait while the session runs");
    tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), waiter).await.expect("ends on stop").unwrap();

    // Session dropped without a stop, the sender is gone: ends as well instead of failing forever
    let (tx, mut rx) = watch::channel(false);
    let waiter = tokio::spawn(async move { wait_for_stop(&mut rx).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(tx);
    tokio::time::timeout(Duration::from_secs(1), waiter).await.expect("ends on dropped sender").unwrap();

    // Already stopped before waiting
    let (tx, mut rx) = watch::channel(false);
    tx.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), wait_for_stop(&mut rx)).await.expect("ends at once");
}
