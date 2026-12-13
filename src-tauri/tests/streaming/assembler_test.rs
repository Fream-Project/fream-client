//! Unit tests for `src/streaming/assembler.rs`, included there as child module `assembler_tests`, so private items are reachable

use super::*;

/// Helper Method: Test chunks of a frame
///
/// # Arguments
/// * `n` - number of chunks
///
/// # Returns
/// Chunk bytes
fn chunks(n: u16) -> Vec<Vec<u8>> {
    (0..n).map(|i| vec![i as u8; 10]).collect()
}

/// Mjpeg lost chunk is nacked when next frame arrives and recovered
#[test]
fn mjpeg_lost_chunk_is_nacked_when_next_frame_arrives_and_recovered() {
    let mut a = PeerVideoAssembler::default();
    let c = chunks(3);
    // frame 1: chunk 1 lost
    assert!(a.insert_chunk(1, 0, 3, 0, &c[0], 0, 0).is_empty());
    assert!(a.insert_chunk(1, 2, 3, 0, &c[2], 0, 100).is_empty());
    // frame 2 starts arriving 3 ms later -> NACK for frame 1, chunk 1
    assert!(a.insert_chunk(2, 0, 3, 0, &c[0], 3, 3_000).is_empty());
    let nacks = a.collect_nacks(3_100, 2_000);
    assert_eq!(nacks, vec![(1, vec![1u16])]);
    // no repeated NACK right away
    assert!(a.collect_nacks(3_200, 2_000).is_empty());
    // re-sent chunk completes frame 1
    let out = a.insert_chunk(1, 1, 3, 0, &c[1], 5, 5_000);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].frame_id, 1);
    assert_eq!(out[0].data.len(), 30);
    assert_eq!(a.report.recovered, 1);
}

/// H264 waits for older incomplete frame then delivers in order
#[test]
fn h264_waits_for_older_incomplete_frame_then_delivers_in_order() {
    let mut a = PeerVideoAssembler { ordered: true, ..Default::default() };
    let c = chunks(2);
    assert_eq!(a.insert_chunk(1, 0, 2, 0x11, &c[0], 0, 0).len(), 0);
    // keyframe 1
    assert_eq!(a.insert_chunk(1, 1, 2, 0x11, &c[1], 0, 10).len(), 1);
    // frame 2: chunk 1 lost
    assert!(a.insert_chunk(2, 0, 2, 0x01, &c[0], 16, 16_000).is_empty());
    // frame 3 complete, but must wait for frame 2
    assert!(a.insert_chunk(3, 0, 2, 0x01, &c[0], 33, 33_000).is_empty());
    assert!(a.insert_chunk(3, 1, 2, 0x01, &c[1], 33, 33_100).is_empty());
    assert_eq!(a.collect_nacks(36_000, 2_000), vec![(2, vec![1u16])]);
    let out = a.insert_chunk(2, 1, 2, 0x01, &c[1], 37, 37_000);
    assert_eq!(out.iter().map(|f| f.frame_id).collect::<Vec<_>>(), vec![2, 3]);
}

/// H264 keyframe releases waiting frames
#[test]
fn h264_keyframe_releases_waiting_frames() {
    let mut a = PeerVideoAssembler { ordered: true, ..Default::default() };
    let c = chunks(2);
    a.insert_chunk(1, 0, 2, 0x11, &c[0], 0, 0);
    a.insert_chunk(1, 1, 2, 0x11, &c[1], 0, 10);
    // never completes
    a.insert_chunk(2, 0, 2, 0x01, &c[0], 16, 16_000);
    // keyframe
    let out = a.insert_chunk(5, 0, 1, 0x11, &c[0], 50, 50_000);
    assert_eq!(out.iter().map(|f| f.frame_id).collect::<Vec<_>>(), vec![5]);
    assert!(a.slots.is_empty());
}

/// Direct link expires slow frame but relay waits
#[test]
fn direct_link_expires_slow_frame_but_relay_waits() {
    let c = chunks(2);
    let mut direct = PeerVideoAssembler::default();
    direct.insert_chunk(1, 0, 2, 0, &c[0], 0, 0);
    assert!(direct.insert_chunk(1, 1, 2, 0, &c[1], 300, 300_000).is_empty());
    assert_eq!(direct.report.expired, 1);

    let mut relay = PeerVideoAssembler { relayed: true, ..Default::default() };
    relay.insert_chunk(1, 0, 2, 0, &c[0], 0, 0);
    let out = relay.insert_chunk(1, 1, 2, 0, &c[1], 300, 300_000);
    assert_eq!(out.len(), 1);
    // relay: never NACK, TCP does not lose packets
    relay.insert_chunk(2, 0, 2, 0, &c[0], 310, 310_000);
    assert!(relay.collect_nacks(400_000, 2_000).is_empty());
}

/// Stall is logged with cause
#[test]
fn stall_is_logged_with_cause() {
    let mut a = PeerVideoAssembler::default();
    let c = chunks(1);
    a.insert_chunk(1, 0, 1, 0, &c[0], 1, 1_000);
    a.insert_chunk(2, 0, 1, 0, &c[0], 401, 401_000);
    assert_eq!(a.log_lines.len(), 1);
    assert!(a.log_lines[0].contains("400 ms"), "{}", a.log_lines[0]);
    assert!(a.log_lines[0].contains("no packets arrived"), "{}", a.log_lines[0]);
}
