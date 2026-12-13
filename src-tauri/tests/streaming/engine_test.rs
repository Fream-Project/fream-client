//! Manual end-to-end check of the streaming engine, screen sharing / Remote Play sender side
//!
//! Real capture helper + real `StreamManager`: frames must reach a viewer over UDP AND the streamer's own preview on
//! the local viewer WebSocket, `LOCAL_PREVIEW_ID`. The capture source is a PipeWire node, e.g. a headless gamescope,
//! the engine path is the same as for the screen-share portal
//!
//! `FREAM_TEST_NODE=<node> FREAM_TEST_CODEC=jpeg|h264 cargo test engine_test -- --ignored --nocapture`

use super::*;
use crate::multiplayer::call::CallTransport;
use crate::multiplayer::connection::PeerInfo;
use futures_util::StreamExt;
use std::sync::atomic::AtomicBool;
use tokio::net::UdpSocket;
use tokio::sync::RwLock;

/// Helper Method: Peer with a direct endpoint
///
/// # Arguments
/// * `user_id` - user
/// * `endpoint` - address
///
/// # Returns
/// PeerInfo
fn peer(user_id: &str, endpoint: SocketAddr) -> PeerInfo {
    let mut p = PeerInfo::new(
        user_id.to_string(),
        String::new(),
        "02:00:00:00:00:02".to_string(),
        [2, 0, 0, 0, 0, 2],
        true,
    );
    p.endpoint = Some(endpoint);
    p.connected = true;
    p
}

/// Frames reach viewer and preview
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn frames_reach_viewer_and_preview() {
    // FREAM_TEST_NODE=<id>: a PipeWire node, FREAM_TEST_NODE=portal: the screen-share portal, saved selection
    let node_env = std::env::var("FREAM_TEST_NODE").expect("FREAM_TEST_NODE");
    let codec: &'static str = if std::env::var("FREAM_TEST_CODEC").as_deref() == Ok("h264") { "h264" } else { "jpeg" };

    let host_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let viewer_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peers = Arc::new(RwLock::new(HashMap::from([(
        "viewer".to_string(),
        peer("viewer", viewer_sock.local_addr().unwrap()),
    )])));
    let (ws_tx, _ws_rx) = mpsc::unbounded_channel();

    let mgr = StreamManager::new();
    mgr.attach_session(CallTransport {
        user_id: "host".to_string(),
        network_id: "net".to_string(),
        udp_socket: host_sock,
        ws_outbound_tx: ws_tx,
        peers,
        signaling_connected: Arc::new(AtomicBool::new(true)),
        own_candidates: Vec::new(),
    });
    let port = mgr.ensure_local_ws_server();
    mgr.set_self_view(Some(SelfView { audio: None }));

    let source = match node_env.parse::<u32>() {
        Ok(node_id) => CaptureSource::Node { node_id, max_fps: 60 },
        Err(_) => CaptureSource::Portal { reuse_selection: true },
    };
    let helper = tokio::task::spawn_blocking(move || start_capture_helper(source, 6000, 1280, 720, codec, 0, None))
        .await
        .unwrap()
        .expect("capture helper");
    eprintln!("capture codec: {}", helper.codec);
    let CaptureHelper { child, stdin, stdout, node_id, .. } = helper;
    mgr.store_portal_session(child, stdin, node_id);
    mgr.start_stream_engine_with_stdout(stdout);

    // FREAM_TEST_PORT_FILE: write the local WebSocket port there, an external viewer, e.g. the real TypeScript
    // client, can connect meanwhile, FREAM_TEST_SECS: how long to stream, default 4 s
    if let Ok(path) = std::env::var("FREAM_TEST_PORT_FILE") {
        std::fs::write(path, port.to_string()).unwrap();
    }
    let secs: u64 = std::env::var("FREAM_TEST_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(4);
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", port)).await.expect("ws");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    let (mut udp_video, mut preview_frames, mut preview_other) = (0u32, 0u32, 0u32);
    let mut buf = vec![0u8; 2048];
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => break,
            r = viewer_sock.recv_from(&mut buf) => {
                let (n, _) = r.unwrap();
                if buf[..n].starts_with(MAGIC_VIDEO) || buf[..n].starts_with(MAGIC_VIDEO_H264) {
                    udp_video += 1;
                }
            }
            m = ws.next() => {
                if let Some(Ok(tokio_tungstenite::tungstenite::protocol::Message::Binary(b))) = m {
                    // Header: frame_id u32, net u32, burst u32, total u16, sender_len u16, flags u32, sender
                    let sender_len = u16::from_be_bytes([b[14], b[15]]) as usize;
                    let sender = String::from_utf8_lossy(&b[20..20 + sender_len]).to_string();
                    if sender == LOCAL_PREVIEW_ID { preview_frames += 1 } else { preview_other += 1 }
                }
            }
        }
    }
    mgr.stop_stream_engine();
    mgr.stop_video_pipeline();
    eprintln!(
        "codec={} viewer video packets={} preview frames={} other ws frames={}",
        codec, udp_video, preview_frames, preview_other
    );
    assert!(udp_video > 0, "viewer received no video");
    assert!(preview_frames > 0, "preview received no frame");
}

/// Static picture, e.g. a game launcher in a headless gamescope: the source delivers frames only while the picture
/// changes, a viewer that connects 3 s later must still get a picture, the capture helper sends the last one again,
/// on UDP and on the local viewer WebSocket
///
/// `FREAM_TEST_NODE=<node of a gamescope showing a STATIC picture> FREAM_TEST_CODEC=jpeg|h264
/// [FREAM_TEST_X_DISPLAY=:N] cargo test static_picture -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn static_picture_reaches_late_viewer() {
    let node_id: u32 = std::env::var("FREAM_TEST_NODE").expect("FREAM_TEST_NODE").parse().expect("node id");
    let codec: &'static str = if std::env::var("FREAM_TEST_CODEC").as_deref() == Ok("h264") { "h264" } else { "jpeg" };

    let host_sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let viewer_sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let peers = Arc::new(RwLock::new(HashMap::from([(
        "viewer".to_string(),
        peer("viewer", viewer_sock.local_addr().unwrap()),
    )])));
    let (ws_tx, _ws_rx) = mpsc::unbounded_channel();
    let mgr = StreamManager::new();
    mgr.attach_session(CallTransport {
        user_id: "host".to_string(),
        network_id: "net".to_string(),
        udp_socket: host_sock,
        ws_outbound_tx: ws_tx,
        peers,
        signaling_connected: Arc::new(AtomicBool::new(true)),
        own_candidates: Vec::new(),
    });
    let port = mgr.ensure_local_ws_server();
    let helper = tokio::task::spawn_blocking(move || {
        start_capture_helper(CaptureSource::Node { node_id, max_fps: 60 }, 6000, 1280, 720, codec, 0, None)
    })
    .await
    .unwrap()
    .expect("capture helper");
    let CaptureHelper { child, stdin, stdout, node_id, .. } = helper;
    mgr.store_portal_session(child, stdin, node_id);
    mgr.start_stream_engine_with_stdout(stdout);
    // The game was static before the capture started: it needs one redraw to give the capture a picture
    if let Ok(display) = std::env::var("FREAM_TEST_X_DISPLAY") {
        crate::streaming::repaint::nudge_after_capture_start(display);
    }

    let started = tokio::time::Instant::now();
    let mut udp_times: Vec<f32> = Vec::new();
    let mut buf = vec![0u8; 2048];
    // First 3 s, nobody watches locally, UDP frames are recorded
    let until = started + Duration::from_secs(3);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(until) => break,
            r = viewer_sock.recv_from(&mut buf) => {
                let (n, _) = r.unwrap();
                if buf[..n].starts_with(MAGIC_VIDEO) || buf[..n].starts_with(MAGIC_VIDEO_H264) {
                    // Packets of one frame arrive together: a gap of > 50 ms starts the next frame
                    let t = started.elapsed().as_secs_f32();
                    if udp_times.last().map(|l| t - l > 0.05).unwrap_or(true) { udp_times.push(t); }
                }
            }
        }
    }
    // Then a viewer opens the local window, it must see a picture within 1.5 s
    mgr.set_self_view(Some(SelfView { audio: None }));
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{}", port)).await.expect("ws");
    let joined = started.elapsed().as_secs_f32();
    let mut preview_at = None;
    let until = started + Duration::from_secs(6);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(until) => break,
            r = viewer_sock.recv_from(&mut buf) => {
                let (n, _) = r.unwrap();
                if buf[..n].starts_with(MAGIC_VIDEO) || buf[..n].starts_with(MAGIC_VIDEO_H264) {
                    // Packets of one frame arrive together: a gap of > 50 ms starts the next frame
                    let t = started.elapsed().as_secs_f32();
                    if udp_times.last().map(|l| t - l > 0.05).unwrap_or(true) { udp_times.push(t); }
                }
            }
            m = ws.next() => {
                if let Some(Ok(tokio_tungstenite::tungstenite::protocol::Message::Binary(_))) = m {
                    preview_at.get_or_insert(started.elapsed().as_secs_f32());
                }
            }
        }
    }
    mgr.stop_stream_engine();
    mgr.stop_video_pipeline();
    eprintln!("codec={} UDP frame packets at {:?}", codec, udp_times);
    eprintln!("local viewer joined at {:.2}s, first picture at {:?}", joined, preview_at);
    let late_udp = udp_times.iter().filter(|t| **t > 3.0).count();
    assert!(late_udp > 0, "no picture reached the UDP viewer after the source went static");
    let first = preview_at.expect("the late local viewer got no picture");
    assert!(first - joined < 1.5, "late viewer waited {:.2}s for a picture", first - joined);
}
