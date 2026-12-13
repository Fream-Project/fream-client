//! Unit tests for `src/streaming/mod.rs`, included there as child module `share_tests`, so private items are reachable

use super::*;

/// Parses own pad assignments only
#[test]
fn parses_own_pad_assignments_only() {
    let got = parse_pad_assignments("dev-a/0=1,dev-b/0=2,dev-a/1=3,broken", "dev-a");
    assert_eq!(got, HashMap::from([(0u8, 1u8), (1u8, 3u8)]));
    assert!(parse_pad_assignments("", "dev-a").is_empty());
}

/// Share resolution cap
#[test]
fn share_resolution_cap() {
    assert_eq!(parse_share_res("1920x1080"), Some((1920, 1080)));
    assert_eq!(parse_share_res("full"), None);
    assert_eq!(parse_share_res("10x10"), None);
}

/// Viewer never gets player one
#[test]
fn viewer_never_gets_player_one() {
    let mgr = StreamManager::new();
    mgr.inner.stream_config.lock().unwrap().pad_players.insert("dev-a:0".into(), 0);
    assert_eq!(mgr.pad_player("dev-a", 0), 1);
    assert_eq!(mgr.pad_player("dev-b", 0), 2);
}

/// Helper Method: Stream config with input rights
///
/// # Arguments
/// * `modes` - input mode per viewer
/// * `mouse` - mouse per viewer
///
/// # Returns
/// StreamConfig
fn cfg_with(modes: &[(&str, PeerInputMode)], mouse: &[(&str, bool)]) -> StreamConfig {
    let mut cfg = StreamConfig::default();
    cfg.active = true;
    for (p, m) in modes {
        cfg.peer_input_modes.insert(p.to_string(), *m);
    }
    for (p, on) in mouse {
        cfg.peer_mouse_enabled.insert(p.to_string(), *on);
    }
    cfg
}

/// Permissions follow the input mode
#[test]
fn permissions_follow_the_input_mode() {
    let cfg = cfg_with(
        &[
            ("ctrl", PeerInputMode::Controller),
            ("kb", PeerInputMode::Keyboard),
            ("kbm", PeerInputMode::Keyboard),
            ("all", PeerInputMode::All),
            ("off", PeerInputMode::Off),
        ],
        &[("kbm", true), ("ctrl", true), ("off", true)],
    );
    let p = |peer: &str| InputPermissions::of(&cfg, peer, false);
    assert_eq!(p("ctrl"), InputPermissions { controller: true, keyboard: false, mouse: false }, "mouse switch alone grants nothing without keyboard mode");
    assert_eq!(p("kb"), InputPermissions { controller: false, keyboard: true, mouse: false });
    assert_eq!(p("kbm"), InputPermissions { controller: false, keyboard: true, mouse: true });
    assert_eq!(p("all"), InputPermissions::ALL);
    assert_eq!(p("off"), InputPermissions::default());
    assert_eq!(p("unknown"), InputPermissions::default(), "a viewer without an entry gets nothing");
    assert_eq!(InputPermissions::of(&cfg, "unknown", true), InputPermissions::ALL, "own account gets everything");
}

/// Permission list roundtrip for every viewer
#[test]
fn permission_list_roundtrip_for_every_viewer() {
    let cfg = cfg_with(
        &[("dev-a", PeerInputMode::Controller), ("dev-b", PeerInputMode::All), ("dev-c", PeerInputMode::Keyboard), ("dev-d", PeerInputMode::Off)],
        &[("dev-c", true)],
    );
    let list = input_permissions_list(&cfg, "me");
    assert_eq!(list, "dev-a=c,dev-b=ckm,dev-c=km,dev-d=", "sorted, stable");
    for peer in ["dev-a", "dev-b", "dev-c", "dev-d", "stranger"] {
        assert_eq!(parse_input_permissions(&list, "streamer", peer), InputPermissions::of(&cfg, peer, false), "{}", peer);
    }
}

/// Permission parsing is strict about the peer id
#[test]
fn permission_parsing_is_strict_about_the_peer_id() {
    // A peer id that is a prefix of another must not match it
    let list = "dev-a1=ckm,dev-a=c";
    assert_eq!(parse_input_permissions(list, "s", "dev-a"), InputPermissions { controller: true, keyboard: false, mouse: false });
    assert_eq!(parse_input_permissions("garbage,,=,dev-x", "s", "dev-x"), InputPermissions::default());
    assert_eq!(parse_input_permissions("", "s", "dev-x"), InputPermissions::default());
    // Own account, streamer id == our id without an entry: everything, like the streamer applies it
    assert_eq!(parse_input_permissions("", "me", "me"), InputPermissions::ALL);
    assert_eq!(parse_input_permissions("me=c", "me", "me"), InputPermissions { controller: true, keyboard: false, mouse: false });
}

/// State packet carries assignments and permissions
#[test]
fn state_packet_carries_assignments_and_permissions() {
    let mgr = StreamManager::new();
    {
        let mut cfg = mgr.inner.stream_config.lock().unwrap();
        *cfg = cfg_with(&[("dev-a", PeerInputMode::All), ("dev-b", PeerInputMode::Controller)], &[]);
        cfg.pad_players.insert("dev-a:0".into(), 2);
    }
    let pkt = mgr.stream_state_packet("streamer");
    let text = String::from_utf8(pkt[MAGIC_SSTATE.len()..].to_vec()).unwrap();
    let (uid, rest) = text.split_once(':').unwrap();
    assert_eq!(uid, "streamer");
    let mut parts = rest.splitn(3, ':');
    assert_eq!(parts.next(), Some("1"));
    let assignments = parts.next().unwrap();
    let permissions = parts.next().unwrap();
    assert_eq!(parse_pad_assignments(assignments, "dev-a"), HashMap::from([(0u8, 2u8)]));
    assert_eq!(parse_input_permissions(permissions, "streamer", "dev-a"), InputPermissions::ALL);
    assert_eq!(parse_input_permissions(permissions, "streamer", "dev-b"), InputPermissions { controller: true, keyboard: false, mouse: false });
}

/// State packet without controllers still carries permissions
#[test]
fn state_packet_without_controllers_still_carries_permissions() {
    let mgr = StreamManager::new();
    *mgr.inner.stream_config.lock().unwrap() = cfg_with(&[("dev-a", PeerInputMode::Keyboard)], &[("dev-a", true)]);
    let text = String::from_utf8(mgr.stream_state_packet("s")[MAGIC_SSTATE.len()..].to_vec()).unwrap();
    assert_eq!(text, "s:1::dev-a=km");
}

/// Inactive or remote play state packet has no lists
#[test]
fn inactive_or_remote_play_state_packet_has_no_lists() {
    let mgr = StreamManager::new();
    *mgr.inner.stream_config.lock().unwrap() = cfg_with(&[("dev-a", PeerInputMode::All)], &[]);
    mgr.inner.stream_config.lock().unwrap().active = false;
    assert_eq!(String::from_utf8(mgr.stream_state_packet("s")[MAGIC_SSTATE.len()..].to_vec()).unwrap(), "s:0");
    mgr.inner.stream_config.lock().unwrap().active = true;
    mgr.set_remote_play_pads(true);
    assert_eq!(String::from_utf8(mgr.stream_state_packet("s")[MAGIC_SSTATE.len()..].to_vec()).unwrap(), "s:1");
}
