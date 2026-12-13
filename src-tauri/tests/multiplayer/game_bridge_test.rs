//! Unit tests for `src/multiplayer/game_bridge.rs`: a TCP client plays the emulator, protocol 1

use super::*;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// Helper Method: Event sink collecting events
///
/// # Returns
/// Sink and collected events
fn collector() -> (EventSink, Arc<Mutex<Vec<GameEvent>>>) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink_events = events.clone();
    (Arc::new(move |e: GameEvent| sink_events.lock().unwrap().push(e)), events)
}

/// Helper Method: Waits for an event of a kind
///
/// # Arguments
/// * `events` - collected events
/// * `kind` - event kind
///
/// # Returns
/// GameEvent
async fn wait_for(events: &Arc<Mutex<Vec<GameEvent>>>, kind: &str) -> GameEvent {
    for _ in 0..200 {
        if let Some(e) = events.lock().unwrap().iter().find(|e| e.kind == kind) {
            return e.clone();
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no {} event, got {:?}", kind, events.lock().unwrap());
}

type Emulator = (BufReader<tokio::net::tcp::OwnedReadHalf>, tokio::net::tcp::OwnedWriteHalf);

/// Helper Method: Connects a fake emulator with a hello
///
/// # Arguments
/// * `port` - bridge port
/// * `hello` - hello message
///
/// # Returns
/// Emulator
async fn connect_with(port: u16, hello: Value) -> Emulator {
    let stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (read, mut write) = stream.into_split();
    write.write_all(format!("{}\n", hello).as_bytes()).await.unwrap();
    (BufReader::new(read), write)
}

/// Helper Method: Connects a fake emulator for a game
///
/// # Arguments
/// * `port` - bridge port
/// * `game` - game id
///
/// # Returns
/// Emulator
async fn emulator(port: u16, game: &str) -> Emulator {
    connect_with(
        port,
        json!({"t": "hello", "protocol": 1, "game": game, "emulator": "test-emu", "user": "76561197960265729",
               "capabilities": ["invite_dialog", "invite_sent", "join"]}),
    )
    .await
}

/// Helper Method: Fream closes the connection: `read_line` gets nothing
///
/// # Arguments
/// * `read` - &mut BufReader<tokio::net::tcp::OwnedReadHalf>
///
/// # Returns
/// bool
async fn closed_by_fream(read: &mut BufReader<tokio::net::tcp::OwnedReadHalf>) -> bool {
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), read.read_line(&mut line)).await.unwrap().unwrap_or(0) == 0
}

/// Reports invites and the session of a game
#[tokio::test]
async fn reports_invites_and_the_session_of_a_game() {
    let bridge = GameBridge::default();
    let (sink, events) = collector();
    let port = bridge.start(sink).await.unwrap();
    assert_eq!(bridge.address("g1"), Some(format!("127.0.0.1:{}/g1", port)));

    let (_read, mut write) = emulator(port, "g1").await;
    let connected = wait_for(&events, "connected").await;
    assert_eq!(connected.game_id, "g1");

    let token = r#"{"lobby":"109775241012345678","connect":""}"#;
    let line = |v: Value| format!("{}\n", v);
    write.write_all(line(json!({"t": "session", "join_token": token})).as_bytes()).await.unwrap();
    write.write_all(line(json!({"t": "invite_dialog", "join_token": token})).as_bytes()).await.unwrap();
    write.write_all(line(json!({"t": "invite_sent", "to": "76561197960265730", "join_token": token})).as_bytes()).await.unwrap();
    let dialog = wait_for(&events, "invite_dialog").await;
    assert_eq!(dialog.join_token, token);
    let sent = wait_for(&events, "invite_sent").await;
    assert_eq!((sent.peer.as_str(), sent.join_token.as_str()), ("76561197960265730", token));
    let state = bridge.state("g1");
    assert!(state.connected);
    assert_eq!(state.join_token, token);
    assert_eq!(state.emulator, "test-emu");
    assert_eq!(state.user, "76561197960265729");
    assert_eq!(state.capabilities, vec!["invite_dialog", "invite_sent", "join"]);

    drop(write);
    drop(_read);
    wait_for(&events, "disconnected").await;
    assert!(!bridge.state("g1").connected);
}

/// Join waits for a starting game
#[tokio::test]
async fn join_waits_for_a_starting_game() {
    let bridge = GameBridge::default();
    let (sink, events) = collector();
    let port = bridge.start(sink).await.unwrap();

    // The game is not running yet: the join waits
    let join = json!({"t": "join", "join_token": "tok-42", "from": "7"});
    assert!(!bridge.send_or_queue("g2", join.clone()));

    let (mut read, _write) = emulator(port, "g2").await;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(2), read.read_line(&mut line)).await.expect("join delivered").unwrap();
    let msg: Value = serde_json::from_str(line.trim()).unwrap();
    assert_eq!(msg, join);
    wait_for(&events, "connected").await;

    // Connected: sent at once
    assert!(bridge.send_or_queue("g2", json!({"t": "join", "join_token": "tok-43", "from": "7"})));
    line.clear();
    tokio::time::timeout(Duration::from_secs(2), read.read_line(&mut line)).await.unwrap().unwrap();
    assert!(line.contains("tok-43"));
}

/// Turns away emulators without a game or with another protocol
#[tokio::test]
async fn turns_away_emulators_without_a_game_or_with_another_protocol() {
    let bridge = GameBridge::default();
    let (sink, events) = collector();
    let port = bridge.start(sink).await.unwrap();

    let (mut read, mut write) = emulator(port, "").await;
    write.write_all(b"{\"t\":\"invite_dialog\",\"join_token\":\"x\"}\n").await.unwrap();
    assert!(closed_by_fream(&mut read).await);

    let (mut read, _write) = connect_with(port, json!({"t": "hello", "protocol": 2, "game": "g3"})).await;
    assert!(closed_by_fream(&mut read).await);
    let (mut read, _write) = connect_with(port, json!({"t": "hello", "game": "g3"})).await;
    assert!(closed_by_fream(&mut read).await);

    assert!(events.lock().unwrap().is_empty());
    assert!(!bridge.state("g3").connected);
}
