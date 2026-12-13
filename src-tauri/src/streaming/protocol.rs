//! Wire protocol of the stream: packet magics and chunking limits


// Stream & Remote-Input Protocol Magic Headers
pub const MAGIC_VIDEO: &[u8] = b"FREAM_VID:";
pub const MAGIC_SAUDIO: &[u8] = b"FREAM_SA:";
pub const MAGIC_SSTATE: &[u8] = b"FREAM_SS:";
pub const MAGIC_RINPUT: &[u8] = b"FREAM_INP:";
pub const MAGIC_SPING: &[u8] = b"FREAM_SPG:";
pub const MAGIC_SPONG: &[u8] = b"FREAM_SPO:";
/// Sent by a WATCHING peer to request a live bitrate/quality change on the STREAMING peer, used by
/// Remote Play, where the receiver, not the streamer controls quality, reuses the exact same
/// `CONFIG:<kbps>` stdin mechanism `update_stream_settings` already uses for local quality changes
pub const MAGIC_BRQ: &[u8] = b"FREAM_BRQ:";
/// Sent by a WATCHING peer to set the picture quality on the STREAMING peer, Remote Play
/// Payload: `<viewer_id>:<jpeg_quality|auto>:<420|444>[:<max_fps>[:<full|WxH>]]` (max_fps 0 = unlimited, last
/// field = cap for the streamed resolution). Forwarded to the portal helper as `QUALITY:<..>`, `CHROMA:<..>`,
/// `FPS:<..>` and `RES:<..>` stdin lines
pub const MAGIC_QUALITY_REQ: &[u8] = b"FREAM_QRQ:";
/// Sent by a WATCHING peer to switch the video codec of a running Remote Play stream, payload
/// `<viewer_id>:<jpeg|h264>`. The host restarts its capture pipeline with the new codec
pub const MAGIC_CODEC_REQ: &[u8] = b"FREAM_CDC:";
/// Optional H.264 video, Remote Play, opt-in. A SEPARATE packet type, so the MJPEG path, `MAGIC_VIDEO` stays
/// byte-for-byte unchanged. Chunk header after `<sender_id>:` = frame_id u32, chunk_idx u16, total u16, flags u8
pub const MAGIC_VIDEO_H264: &[u8] = b"FREAM_VH4:";
/// Viewer -> streamer: request a fresh H.264 keyframe (frame lost / decoder (re)start). Payload: `<viewer_id>`.
pub const MAGIC_KEYFRAME_REQ: &[u8] = b"FREAM_KFR:";
/// Viewer -> host: re-send these chunks of a recently sent frame, lost on a direct UDP link
/// Payload after `<viewer_id>:`: u8 codec, 0 = MJPEG, 1 = H.264 + u32 BE frame id + u16 BE count +
/// count x u16 BE chunk index
pub const MAGIC_NACK: &[u8] = b"FREAM_NAK:";
/// H.264 frame flags, helper output, wire, local viewer WebSocket header
pub const H264_FLAG_KEY: u8 = 0x10;

// Max payload size per UDP video chunk, fits inside standard MTU without IP fragmentation
pub(crate) const VIDEO_CHUNK_SIZE: usize = 1380;
pub(crate) const MAX_VIDEO_CHUNKS_PER_FRAME: u16 = 450;
