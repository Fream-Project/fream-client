//! Viewer: reassembles video frames from chunks, relay-aware timeout, in-order H.264 delivery, NACK of
//! lost chunks, stall detection and the receive counters used by the stats log and the automatic quality

use super::protocol::*;
use std::collections::VecDeque;

/// Chunks of one frame being assembled
pub(crate) struct FrameAssembly {
    pub(crate) frame_id: u32,
    pub(crate) total_chunks: u16,
    pub(crate) received_chunks: Vec<Option<Vec<u8>>>,
    pub(crate) received_count: u16,
    pub(crate) created_ms: u64,
    pub(crate) first_chunk_us: u64,
    pub(crate) last_chunk_us: u64,
    /// H.264 frame flags, same in every chunk of a frame
    pub(crate) flags: u8,
    pub(crate) nacks_sent: u8,
    pub(crate) last_nack_us: u64,
}

/// A fully reassembled frame, ready for the viewer
pub(crate) struct ReadyFrame {
    pub(crate) frame_id: u32,
    pub(crate) data: Vec<u8>,
    pub(crate) burst_us: u32,
    pub(crate) total_chunks: u16,
    pub(crate) flags: u8,
}

/// Receive counters of one measuring window, stats log + automatic quality
#[derive(Default, Clone)]
pub(crate) struct RecvWindow {
    pub(crate) chunks: u64,
    pub(crate) bytes: u64,
    pub(crate) frames: u64,
    /// Incomplete frames dropped because their missing chunks never arrived in time
    pub(crate) expired: u64,
    /// Incomplete frames dropped because a newer frame was complete first, MJPEG: latest wins
    pub(crate) superseded: u64,
    pub(crate) nacks: u64,
    pub(crate) nack_chunks: u64,
    /// Frames completed thanks to re-sent chunks
    pub(crate) recovered: u64,
    pub(crate) burst_us_sum: u64,
    pub(crate) max_chunk_gap_us: u64,
}

/// How long an incomplete frame may wait for its missing chunks
/// Direct, UDP: short, lost chunks are re-requested, NACK and arrive within a few ms, anything older is
/// useless for a live picture, relay, TCP over the backend: nothing is lost, it only takes longer, a
/// short window there discarded EVERY frame on a slow link, black picture
pub(crate) const ASSEMBLY_TIMEOUT_DIRECT_MS: u64 = 120;
pub(crate) const ASSEMBLY_TIMEOUT_RELAY_MS: u64 = 2000;
pub(crate) const MAX_PENDING_FRAMES: usize = 12;
/// A gap between two displayed frames longer than this is logged as a stall
pub(crate) const STALL_LOG_MS: u64 = 150;

/// Assembles the frames of one sender
#[derive(Default)]
pub(crate) struct PeerVideoAssembler {
    pub(crate) slots: VecDeque<FrameAssembly>,
    pub(crate) last_emitted_frame_id: u32,
    /// H.264: frames are delivered strictly in order, a complete frame waits while an OLDER frame is still
    /// incomplete, its chunks may be re-sent, instead of skipping it and forcing a new keyframe
    pub(crate) ordered: bool,
    pub(crate) ready: std::collections::BTreeMap<u32, ReadyFrame>,
    /// Link to the sender, cached, refreshed by the caller
    pub(crate) relayed: bool,
    pub(crate) link_checked_ms: u64,
    pub(crate) last_chunk_us: u64,
    pub(crate) last_frame_done_us: u64,
    pub(crate) report: RecvWindow,
    pub(crate) report_started_us: u64,
    pub(crate) control: RecvWindow,
    pub(crate) control_started_us: u64,
    /// Since the last completed frame, for the stall log line
    pub(crate) since_frame: RecvWindow,
    /// Log lines produced while holding the assembler lock, the caller writes them out
    pub(crate) log_lines: Vec<String>,
}

impl RecvWindow {
    /// Helper Method: Applies a change to the window
    ///
    /// # Arguments
    /// * `f` - change
    fn add(&mut self, f: impl Fn(&mut RecvWindow)) {
        f(self);
    }
}

impl PeerVideoAssembler {
    /// Helper Method: Applies a change to all windows
    ///
    /// # Arguments
    /// * `f` - change
    fn count(&mut self, f: impl Fn(&mut RecvWindow) + Copy) {
        self.report.add(f);
        self.control.add(f);
        self.since_frame.add(f);
    }

    /// Helper Method: Assembly timeout, longer over the relay
    ///
    /// # Returns
    /// u64 ms
    fn timeout_ms(&self) -> u64 {
        if self.relayed {
            ASSEMBLY_TIMEOUT_RELAY_MS
        } else {
            ASSEMBLY_TIMEOUT_DIRECT_MS
        }
    }

    /// Adds a chunk, returns frames that became complete
    ///
    /// # Arguments
    /// * `frame_id` - u32
    /// * `chunk_idx` - u16
    /// * `total_chunks` - u16
    /// * `flags` - u8
    /// * `chunk_data` - &[u8]
    /// * `now_ms` - u64
    /// * `now_us` - u64
    ///
    /// # Returns
    /// Vec<ReadyFrame>
    pub(crate) fn insert_chunk(
        &mut self,
        frame_id: u32,
        chunk_idx: u16,
        total_chunks: u16,
        flags: u8,
        chunk_data: &[u8],
        now_ms: u64,
        now_us: u64,
    ) -> Vec<ReadyFrame> {
        let mut out = Vec::new();
        if total_chunks == 0 || total_chunks > MAX_VIDEO_CHUNKS_PER_FRAME || chunk_idx >= total_chunks {
            return out;
        }
        if self.report_started_us == 0 {
            self.report_started_us = now_us;
            self.control_started_us = now_us;
        }
        let gap = if self.last_chunk_us > 0 { now_us.saturating_sub(self.last_chunk_us) } else { 0 };
        self.last_chunk_us = now_us;
        let len = chunk_data.len() as u64;
        self.count(|w| {
            w.chunks += 1;
            w.bytes += len;
            w.max_chunk_gap_us = w.max_chunk_gap_us.max(gap);
        });

        if self.last_emitted_frame_id != 0
            && frame_id <= self.last_emitted_frame_id
            && (self.last_emitted_frame_id - frame_id) < 10_000
        {
            return out;
        }

        // Expire frames whose missing chunks did not arrive in time
        let timeout = self.timeout_ms();
        let before = self.slots.len();
        self.slots.retain(|s| now_ms.saturating_sub(s.created_ms) <= timeout);
        let expired = (before - self.slots.len()) as u64;
        if expired > 0 {
            self.count(|w| w.expired += expired);
        }

        let slot_idx = if let Some(pos) = self.slots.iter().position(|s| s.frame_id == frame_id) {
            pos
        } else {
            if self.slots.len() >= MAX_PENDING_FRAMES {
                self.slots.pop_front();
                self.count(|w| w.expired += 1);
            }
            self.slots.push_back(FrameAssembly {
                frame_id,
                total_chunks,
                received_chunks: vec![None; total_chunks as usize],
                received_count: 0,
                created_ms: now_ms,
                first_chunk_us: now_us,
                last_chunk_us: now_us,
                flags,
                nacks_sent: 0,
                last_nack_us: 0,
            });
            self.slots.len() - 1
        };

        let slot = &mut self.slots[slot_idx];
        if slot.total_chunks != total_chunks {
            return out;
        }
        slot.last_chunk_us = now_us;
        let idx = chunk_idx as usize;
        if slot.received_chunks[idx].is_none() {
            slot.received_chunks[idx] = Some(chunk_data.to_vec());
            slot.received_count += 1;
        }

        if slot.received_count == slot.total_chunks {
            let slot = self.slots.remove(slot_idx).expect("slot exists");
            let burst_us = now_us.saturating_sub(slot.first_chunk_us) as u32;
            let mut full = Vec::with_capacity((slot.total_chunks as usize) * VIDEO_CHUNK_SIZE);
            for part in slot.received_chunks.into_iter().flatten() {
                full.extend_from_slice(&part);
            }
            let recovered = slot.nacks_sent > 0;
            self.count(|w| {
                w.burst_us_sum += burst_us as u64;
                if recovered {
                    w.recovered += 1;
                }
            });
            let frame = ReadyFrame { frame_id, data: full, burst_us, total_chunks, flags: slot.flags };
            if self.ordered {
                if frame.flags & H264_FLAG_KEY != 0 {
                    // A keyframe does not depend on anything older: stop waiting for older frames
                    let older_pending = self.slots.iter().filter(|s| s.frame_id < frame_id).count() as u64;
                    self.slots.retain(|s| s.frame_id > frame_id);
                    let older_ready: Vec<u32> = self.ready.range(..frame_id).map(|(k, _)| *k).collect();
                    for k in &older_ready {
                        self.ready.remove(k);
                    }
                    let skipped = older_pending + older_ready.len() as u64;
                    if skipped > 0 {
                        self.count(|w| w.superseded += skipped);
                    }
                }
                self.ready.insert(frame_id, frame);
            } else {
                // MJPEG: every frame is independent, the newest complete one wins
                let older = self.slots.iter().filter(|s| s.frame_id < frame_id).count() as u64;
                self.slots.retain(|s| s.frame_id > frame_id);
                if older > 0 {
                    self.count(|w| w.superseded += older);
                }
                self.last_emitted_frame_id = frame_id;
                self.on_frame_done(now_us);
                out.push(frame);
                return out;
            }
        }

        if self.ordered {
            // Deliver complete frames as long as no OLDER frame is still being assembled
            while let Some((&next_id, _)) = self.ready.iter().next() {
                if self.slots.iter().any(|s| s.frame_id < next_id) {
                    break;
                }
                let frame = self.ready.remove(&next_id).expect("ready frame exists");
                self.last_emitted_frame_id = next_id;
                self.on_frame_done(now_us);
                out.push(frame);
            }
        }
        out
    }

    /// Helper Method: Updates the timing after a frame
    ///
    /// # Arguments
    /// * `now_us` - time in us
    fn on_frame_done(&mut self, now_us: u64) {
        let gap_us = if self.last_frame_done_us > 0 { now_us.saturating_sub(self.last_frame_done_us) } else { 0 };
        if gap_us / 1000 >= STALL_LOG_MS {
            let w = &self.since_frame;
            let cause = if w.max_chunk_gap_us * 10 >= gap_us * 6 {
                "no packets arrived (network / host sending stalled)"
            } else if w.expired > 0 {
                "packets lost, frames incomplete"
            } else {
                "frames arrived slowly (bandwidth)"
            };
            self.log_lines.push(format!(
                "[RP-STALL] {} ms without a new frame: {} | link={} longest packet gap={} ms, expired={}, nack={} ({} chunks), recovered={}",
                gap_us / 1000,
                cause,
                if self.relayed { "relay" } else { "direct" },
                w.max_chunk_gap_us / 1000,
                w.expired,
                w.nacks,
                w.nack_chunks,
                w.recovered
            ));
        }
        self.last_frame_done_us = now_us;
        self.since_frame = RecvWindow::default();
        self.count(|w| w.frames += 1);
        // `count` also bumped since_frame.frames, irrelevant there
    }

    /// Missing chunks to re-request now: `(frame_id, chunk indices)`. Only for direct links, relay is TCP
    /// A frame is considered to have lost chunks when a NEWER frame is already arriving, or when nothing
    /// came for it for a while, lost tail
    ///
    /// # Arguments
    /// * `now_us` - u64
    /// * `rtt_us` - u64
    ///
    /// # Returns
    /// Vec<(u32, Vec<u16>)>
    pub(crate) fn collect_nacks(&mut self, now_us: u64, rtt_us: u64) -> Vec<(u32, Vec<u16>)> {
        let mut out = Vec::new();
        if self.relayed || self.slots.is_empty() {
            return out;
        }
        let newest = self.slots.iter().map(|s| s.frame_id).max().unwrap_or(0).max(self.ready.keys().next_back().copied().unwrap_or(0));
        let retry_after = (rtt_us * 2 + 4_000).clamp(8_000, 60_000);
        let mut nacks = 0u64;
        let mut chunks = 0u64;
        for slot in self.slots.iter_mut() {
            if slot.nacks_sent >= 3 || slot.received_count == slot.total_chunks {
                continue;
            }
            let quiet = now_us.saturating_sub(slot.last_chunk_us);
            let newer_arriving = slot.frame_id < newest && quiet >= 2_000;
            if !(newer_arriving || quiet >= 20_000) {
                continue;
            }
            if slot.last_nack_us > 0 && now_us.saturating_sub(slot.last_nack_us) < retry_after {
                continue;
            }
            let missing: Vec<u16> = slot
                .received_chunks
                .iter()
                .enumerate()
                .filter(|(_, c)| c.is_none())
                .map(|(i, _)| i as u16)
                .take(200)
                .collect();
            if missing.is_empty() {
                continue;
            }
            slot.nacks_sent += 1;
            slot.last_nack_us = now_us;
            nacks += 1;
            chunks += missing.len() as u64;
            out.push((slot.frame_id, missing));
        }
        if nacks > 0 {
            self.count(|w| {
                w.nacks += nacks;
                w.nack_chunks += chunks;
            });
        }
        out
    }

    /// Stats line every 5 s, written to the session log
    ///
    /// # Arguments
    /// * `now_us` - u64
    /// * `codec` - &str
    /// * `rtt_us` - u64
    ///
    /// # Returns
    /// Option<String>
    pub(crate) fn take_report(&mut self, now_us: u64, codec: &str, rtt_us: u64) -> Option<String> {
        let span = now_us.saturating_sub(self.report_started_us);
        if self.report_started_us == 0 || span < 5_000_000 {
            return None;
        }
        let w = std::mem::take(&mut self.report);
        self.report_started_us = now_us;
        let secs = span as f64 / 1e6;
        Some(format!(
            "[RP-STATS] {} link={} fps={:.0} recv={:.1} Mbit/s rtt={:.1} ms burst={:.1} ms | loss={:.2}% nack={} recovered={} expired={} superseded={} longest packet gap={} ms",
            codec,
            if self.relayed { "relay" } else { "direct" },
            w.frames as f64 / secs,
            w.bytes as f64 * 8.0 / secs / 1e6,
            rtt_us as f64 / 1000.0,
            if w.frames > 0 { w.burst_us_sum as f64 / w.frames as f64 / 1000.0 } else { 0.0 },
            if w.chunks > 0 { w.nack_chunks as f64 * 100.0 / w.chunks as f64 } else { 0.0 },
            w.nacks,
            w.recovered,
            w.expired,
            w.superseded,
            w.max_chunk_gap_us / 1000
        ))
    }

    /// Counters for the automatic quality control, about once per second
    ///
    /// # Arguments
    /// * `now_us` - u64
    ///
    /// # Returns
    /// Option<(RecvWindow, f64)>
    pub(crate) fn take_control_window(&mut self, now_us: u64) -> Option<(RecvWindow, f64)> {
        let span = now_us.saturating_sub(self.control_started_us);
        if self.control_started_us == 0 || span < 1_000_000 {
            return None;
        }
        self.control_started_us = now_us;
        Some((std::mem::take(&mut self.control), span as f64 / 1e6))
    }
}

#[cfg(test)]
#[path = "../../tests/streaming/assembler_test.rs"]
mod assembler_tests;
