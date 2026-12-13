//! Unit tests for `src/overlay/bridge.rs`, included there as child module `tests`, so private items are reachable

use super::*;
use serde_json::json;

/// Messages round trip as lines
#[test]
fn messages_round_trip_as_lines() {
    let messages = vec![
        BridgeMessage::Hello { game_id: "g1".into() },
        BridgeMessage::Invoke { id: 7, cmd: "list_game_configs".into(), args: json!({ "basePath": "/x" }) },
        BridgeMessage::Reply { id: 7, ok: true, value: json!([1, 2]) },
        BridgeMessage::Reply { id: 8, ok: false, value: json!("boom") },
        BridgeMessage::Event { name: "download-progress".into(), payload: json!({ "gameId": "g1", "p": 0.5 }) },
        BridgeMessage::Close,
        BridgeMessage::Toggle,
        BridgeMessage::Opened { open: true },
    ];
    let mut buf = Vec::new();
    for m in &messages {
        write_message(&mut buf, m).unwrap();
    }
    // One line per message, wire format uses the tag `t`.
    let text = String::from_utf8(buf.clone()).unwrap();
    assert_eq!(text.lines().count(), messages.len());
    assert!(text.lines().next().unwrap().contains(r#""t":"hello""#));
    assert!(text.lines().next().unwrap().contains(r#""gameId":"g1""#));
    assert_eq!(text.lines().last().unwrap(), r#"{"t":"opened","open":true}"#);

    let mut read = Vec::new();
    read_messages(&buf[..], |m| read.push(m));
    assert_eq!(read, messages);
}

/// Bad lines are skipped
#[test]
fn bad_lines_are_skipped() {
    let input = b"not json\n\n{\"t\":\"close\"}\n";
    let mut read = Vec::new();
    read_messages(&input[..], |m| read.push(m));
    assert_eq!(read, vec![BridgeMessage::Close]);
}

/// Event payloads
#[test]
fn event_payloads() {
    assert_eq!(payload_value(r#"{"a":1}"#), json!({ "a": 1 }));
    assert_eq!(payload_value("plain"), json!("plain"));
}
