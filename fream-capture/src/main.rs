//! Fream Remote Play / screen share capture helper
//!
//! Two sources:
//! * **Remote Play**, `FREAM_PIPEWIRE_NODE=<id>`: the PipeWire video stream of the game's headless gamescope
//!   Its frames already have exactly the viewer's size, no portal, no dialog
//! * **Screen sharing**, no node given: a monitor/window chosen via the XDG ScreenCast portal, restore token in
//!   `FREAM_RESTORE_TOKEN`, types in `FREAM_SOURCE_TYPES`
//!
//! Contract with the Fream app:
//!
//! * configuration via environment variables, `FREAM_PIPEWIRE_NODE`, `FREAM_INIT_KBPS`, `FREAM_TARGET_W/H`,
//!   `FREAM_SOURCE_TYPES`, `FREAM_RESTORE_TOKEN`, `FREAM_CODEC`, `FREAM_H264_QP`, `FREAM_MAX_FPS`, `FREAM_RES_CAP`,
//! * first stdout line: `NODE_ID:<id> CODEC:<jpeg|h264:<enc>> [TOKEN:t]` or `ERR:<reason>`,
//! * then on stdout: concatenated JPEGs, MJPEG or framed H.264 access units, `FRM1` + u32 BE length + u8 flags +
//!   payload, flags 0x01 = H.264, 0x10 = keyframe, 0x20 = the source picture is black, 0x40 = payload starts with u16
//!   BE length + avcC,
//! * control lines on stdin: `CONFIG:<kbps>`, `QUALITY:<q|auto>`, `CHROMA:<420|444>`, `KEYFRAME`,
//!   `H264QP:<qp>`, `RES:<full|WxH>`, `FPS:<n>`, `STOP`,
//!   `KEYFRAME` = "a viewer needs a picture now": H.264 keyframe, and while the source is static the last
//!   picture is sent again, both codecs, also every second while static, see `FrameFeeder`,
//! * errors on stderr, the app redirects it to `~/.cache/fream/portal-helper.log`

use gst::glib;
use gst::prelude::*;
use gstreamer as gst;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Helper Method: Env var as text
///
/// # Arguments
/// * `key` - name
/// * `default` - value if unset
///
/// # Returns
/// Value
fn env_str(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

/// Helper Method: Env var as number
///
/// # Arguments
/// * `key` - name
/// * `default` - value if unset or invalid
///
/// # Returns
/// Value
fn env_i64(key: &str, default: i64) -> i64 {
    std::env::var(key).ok().and_then(|v| v.trim().parse().ok()).unwrap_or(default)
}

/// Helper Method: Log line with time on stderr
///
/// # Arguments
/// * `msg` - message
fn log(msg: &str) {
    let now = unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    };
    eprintln!("{} [fream-capture] {}", now, msg);
}

/// Helper Method: Prints ERR for the client and exits
///
/// # Arguments
/// * `reason` - reason
///
/// # Returns
/// never returns
fn fail(reason: &str) -> ! {
    println!("ERR:{}", reason.replace('\n', " "));
    let _ = std::io::stdout().flush();
    log(&format!("error: {}", reason));
    std::process::exit(1);
}

// XDG ScreenCast portal

/// PipeWire stream the portal gave
struct PortalStream {
    node_id: u32,
    restore_token: Option<String>,
}

/// Helper Method: Opens a screencast session, restore token first
///
/// # Arguments
/// * `restore_token` - token of an earlier choice, None for a new dialog
/// * `source_types` - monitor or window bits
///
/// # Returns
/// Stream, proxy and session
///
/// # Errors
/// Err when the portal refuses
async fn open_screencast(restore_token: Option<&str>, source_types: u32) -> Result<
    (PortalStream, ashpd::desktop::screencast::Screencast<'static>, ashpd::desktop::Session<'static, ashpd::desktop::screencast::Screencast<'static>>),
    String,
> {
    use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
    use ashpd::desktop::PersistMode;
    use ashpd::enumflags2::BitFlags;

    let proxy = Screencast::new().await.map_err(|e| e.to_string())?;
    let session = proxy.create_session().await.map_err(|e| e.to_string())?;
    let mut types: BitFlags<SourceType> = BitFlags::empty();
    if source_types & 1 != 0 {
        types |= SourceType::Monitor;
    }
    if source_types & 2 != 0 {
        types |= SourceType::Window;
    }
    if types.is_empty() {
        types = SourceType::Monitor | SourceType::Window;
    }
    proxy
        .select_sources(&session, CursorMode::Embedded, types, false, restore_token, PersistMode::ExplicitlyRevoked)
        .await
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| e.to_string())?;
    let streams = proxy
        .start(&session, None)
        .await
        .map_err(|e| e.to_string())?
        .response()
        .map_err(|e| e.to_string())?;
    let first = streams.streams().first().ok_or_else(|| "portal returned no stream".to_string())?;
    let out = PortalStream {
        node_id: first.pipe_wire_node_id(),
        restore_token: streams.restore_token().map(|s| s.to_string()).filter(|s| !s.is_empty()),
    };
    Ok((out, proxy, session))
}

/// Helper Method: Opens the portal session on a dedicated thread whose tokio runtime keeps running afterwards: the
/// portal closes the screencast as soon as the D-Bus connection that owns the session goes away
///
/// # Arguments
/// * `restore_token` - Option<String>
/// * `source_types` - u32
///
/// # Returns
/// Result<PortalStream, String>
///
/// # Errors
/// Err with the reason when it fails
fn request_portal_stream(restore_token: Option<String>, source_types: u32) -> Result<PortalStream, String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("portal".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                    return;
                }
            };
            rt.block_on(async move {
                let mut result = open_screencast(restore_token.as_deref(), source_types).await;
                if result.is_err() && restore_token.is_some() {
                    // Saved restore token expired or the monitor layout changed -> interactive selection
                    result = open_screencast(None, source_types).await;
                }
                match result {
                    Ok((stream, proxy, session)) => {
                        let _ = tx.send(Ok(stream));
                        // Keep the session, and the connection alive for the lifetime of the process
                        let _keep = (proxy, session);
                        std::future::pending::<()>().await;
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                    }
                }
            });
        })
        .map_err(|e| e.to_string())?;
    rx.recv().map_err(|_| "portal thread ended".to_string())?
}

// Encoder selection & presets

/// Helper Method: Raw format an H264 encoder wants
///
/// # Arguments
/// * `name` - encoder element
///
/// # Returns
/// Format name
fn h264_input_format(name: &str) -> &'static str {
    if name == "openh264enc" {
        "I420"
    } else {
        "NV12"
    }
}

/// Helper Method: First H.264 encoder that actually works: VA-API hardware, then x264, then OpenH264. Probed with a tiny
/// test pipeline because an installed element can still fail at runtime, e.g. no VA driver
///
/// # Returns
/// Option<&str>
fn pick_h264_encoder() -> Option<&'static str> {
    for name in ["vah264enc", "x264enc", "openh264enc"] {
        if gst::ElementFactory::find(name).is_none() {
            continue;
        }
        let desc = format!(
            "videotestsrc num-buffers=2 ! video/x-raw,width=320,height=240 ! videoconvert ! video/x-raw,format={} ! {} ! fakesink",
            h264_input_format(name),
            name
        );
        let Ok(test) = gst::parse::launch(&desc) else { continue };
        if test.set_state(gst::State::Playing).is_err() {
            let _ = test.set_state(gst::State::Null);
            continue;
        }
        let ok = test
            .bus()
            .and_then(|bus| {
                bus.timed_pop_filtered(gst::ClockTime::from_seconds(3), &[gst::MessageType::Eos, gst::MessageType::Error])
            })
            .map(|m| m.type_() == gst::MessageType::Eos)
            .unwrap_or(false);
        let _ = test.set_state(gst::State::Null);
        if ok {
            return Some(name);
        }
        log(&format!("H.264 encoder {} is installed but does not work", name));
    }
    None
}

/// Helper Method: Pipeline text of an H264 encoder with low latency settings
///
/// # Arguments
/// * `name` - encoder element
/// * `kbps` - bitrate
/// * `gop` - keyframe interval
/// * `qp` - quality, 0 for bitrate mode
///
/// # Returns
/// Pipeline text
fn h264_encoder_desc(name: &str, kbps: i64, gop: i64, qp: i64) -> String {
    let k = kbps.max(500);
    let qp = qp.clamp(0, 51);
    // Constant-quality mode: switching vah264enc between cbr and cqp while PLAYING has no effect, measured on an RX
    // 9070, so the mode is fixed per pipeline, the QP itself can change live, `H264QP:`
    if qp > 0 && name == "vah264enc" {
        return format!(
            "vah264enc name=venc rate-control=cqp qpi={qp} qpp={qp} key-int-max={gop} b-frames=0 ref-frames=1 target-usage=4"
        );
    }
    if qp > 0 && name == "x264enc" {
        return format!(
            "x264enc name=venc tune=zerolatency speed-preset=superfast pass=quant quantizer={qp} key-int-max={gop} bframes=0 threads=4"
        );
    }
    match name {
        "vah264enc" => format!(
            "vah264enc name=venc rate-control=cbr bitrate={k} cpb-size={} key-int-max={gop} b-frames=0 ref-frames=1 target-usage=4",
            (k / 2).max(250)
        ),
        "x264enc" => format!(
            "x264enc name=venc tune=zerolatency speed-preset=superfast bitrate={k} key-int-max={gop} bframes=0 vbv-buf-capacity=500 threads=4"
        ),
        _ => format!(
            "openh264enc name=venc bitrate={} rate-control=bitrate complexity=low gop-size={gop} usage-type=camera",
            k * 1000
        ),
    }
}

/// Helper Method: Bitrate in the unit of the encoder
///
/// # Arguments
/// * `name` - encoder element
/// * `kbps` - bitrate
///
/// # Returns
/// Value for the property
fn h264_bitrate_value(name: &str, kbps: i64) -> i64 {
    if name == "openh264enc" {
        kbps * 1000
    } else {
        kbps
    }
}

/// Quality, size and frame rate for a bitrate
struct Preset {
    quality: i64,
    fps: i64,
    max_w: i64,
    max_h: i64,
}

/// Helper Method: Preset for a bitrate and source size
///
/// # Arguments
/// * `kbps` - bitrate
/// * `base_w` - source width
/// * `base_h` - source height
/// * `remote_play` - remote play session
/// * `res_cap` - size limit, None for none
///
/// # Returns
/// Preset
fn preset_for_bitrate(kbps: i64, base_w: i64, base_h: i64, remote_play: bool, res_cap: Option<(i64, i64)>) -> Preset {
    let clamped = kbps.clamp(500, 15000);
    let q = ((38.0 + (clamped - 500) as f64 * (32.0 / 14500.0)).round() as i64).clamp(36, 70);
    let fps = if clamped >= 2000 { 60 } else { 45 };
    let (mut max_w, mut max_h) = if clamped < 2200 {
        (
            ((base_w as f64 * 0.75).round() as i64 & !1).max(640),
            ((base_h as f64 * 0.75).round() as i64 & !1).max(360),
        )
    } else {
        (base_w, base_h)
    };
    if remote_play {
        // Remote Play: never downscale because of the bitrate, only on the viewer's explicit request
        max_w = base_w;
        max_h = base_h;
    }
    // Explicit cap of the transmitted resolution, Remote Play: the viewer's choice, screen sharing: the streamer's,
    // on top of the bitrate-based size
    if let Some((cw, ch)) = res_cap {
        let scale = (cw as f64 / max_w as f64).min(ch as f64 / max_h as f64).min(1.0);
        max_w = ((max_w as f64 * scale).round() as i64 & !1).max(320);
        max_h = ((max_h as f64 * scale).round() as i64 & !1).max(180);
    }
    Preset { quality: q, fps, max_w, max_h }
}

// Shared runtime state, stdin controls, probes and callbacks run on different threads

/// Live settings changed by commands on stdin
struct State {
    current_kbps: i64,
    quality_override: Option<i64>,
    chroma_444: bool,
    max_fps: i64,
    fps_next_due: f64,
    target_max: (i64, i64),
    last_source_dims: (i32, i32),
    res_cap: Option<(i64, i64)>,
    last_keyframe_req: Option<Instant>,
}

/// Pipeline elements and state the commands change
struct Ctx {
    base_w: i64,
    base_h: i64,
    remote_play: bool,
    h264_enc: Option<&'static str>,
    h264_qp: i64,
    vrate: Option<gst::Element>,
    scaps: Option<gst::Element>,
    jenc: Option<gst::Element>,
    venc: Option<gst::Element>,
    fpscaps: Option<gst::Element>,
    fmtcaps: Option<gst::Element>,
    state: Mutex<State>,
    clock: Instant,
}

impl Ctx {
    /// Helper Method: Seconds since the start
    ///
    /// # Returns
    /// f64 seconds
    fn now_s(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    /// Helper Method: Preset for a bitrate with the current limits
    ///
    /// # Arguments
    /// * `st` - live state
    /// * `kbps` - bitrate
    ///
    /// # Returns
    /// Preset
    fn preset(&self, st: &State, kbps: i64) -> Preset {
        preset_for_bitrate(kbps, self.base_w, self.base_h, self.remote_play, st.res_cap)
    }

    /// Helper Method: Sets the scaled size for the source size
    ///
    /// # Arguments
    /// * `st` - live state
    /// * `src_w` - source width
    /// * `src_h` - source height
    fn update_scaled_caps(&self, st: &State, src_w: i32, src_h: i32) {
        if src_w < 32 || src_h < 32 {
            return;
        }
        let (max_w, max_h) = st.target_max;
        let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64).min(1.0);
        let out_w = ((src_w as f64 * scale).round() as i64 & !1).max(64);
        let out_h = ((src_h as f64 * scale).round() as i64 & !1).max(64);
        if let Some(scaps) = &self.scaps {
            if let Ok(caps) = gst::Caps::from_str(&format!("video/x-raw,width={out_w},height={out_h}")) {
                scaps.set_property("caps", &caps);
            }
        }
    }

    /// Helper Method: Changes bitrate, quality and size while running
    ///
    /// # Arguments
    /// * `kbps` - bitrate
    fn apply_live_bitrate(&self, kbps: i64) {
        let mut st = self.state.lock().unwrap();
        st.current_kbps = kbps;
        let p = self.preset(&st, kbps);
        let q = st.quality_override.unwrap_or(p.quality);
        if let (Some(venc), Some(enc)) = (&self.venc, self.h264_enc) {
            if self.h264_qp == 0 {
                venc.set_property_from_str("bitrate", &h264_bitrate_value(enc, kbps).to_string());
                if enc == "vah264enc" {
                    venc.set_property_from_str("cpb-size", &(kbps / 2).max(250).to_string());
                }
            }
        }
        if let Some(jenc) = &self.jenc {
            jenc.set_property_from_str("quality", &q.to_string());
        }
        // Remote Play: the frame rate is the viewer's choice only, `FPS:`, never derived from the bitrate
        if !self.remote_play {
            if let Some(vrate) = &self.vrate {
                vrate.set_property_from_str("max-rate", &p.fps.to_string());
            }
        }
        if (p.max_w, p.max_h) != st.target_max {
            st.target_max = (p.max_w, p.max_h);
            let (sw, sh) = st.last_source_dims;
            if sw >= 32 && sh >= 32 {
                self.update_scaled_caps(&st, sw, sh);
            }
        }
    }

    /// Helper Method: Fixed JPEG quality or back to the preset
    ///
    /// # Arguments
    /// * `q` - quality, None for preset
    fn set_jpeg_quality(&self, q: Option<i64>) {
        let mut st = self.state.lock().unwrap();
        st.quality_override = q.map(|q| q.clamp(10, 100));
        let value = match st.quality_override {
            Some(q) => q,
            None => self.preset(&st, st.current_kbps).quality,
        };
        if let Some(jenc) = &self.jenc {
            jenc.set_property_from_str("quality", &value.to_string());
        }
    }

    /// Helper Method: Full or reduced chroma
    ///
    /// # Arguments
    /// * `full` - full chroma
    fn set_chroma(&self, full: bool) {
        let mut st = self.state.lock().unwrap();
        if full == st.chroma_444 {
            return;
        }
        let Some(fmtcaps) = &self.fmtcaps else { return };
        st.chroma_444 = full;
        let fmt = if full { "Y444" } else { "I420" };
        if let Ok(caps) = gst::Caps::from_str(&format!("video/x-raw,format={fmt},colorimetry=1:4:0:0")) {
            fmtcaps.set_property("caps", &caps);
        }
    }

    /// Helper Method: Frame rate limit
    ///
    /// # Arguments
    /// * `fps` - frames per second, 0 for none
    fn set_max_fps(&self, fps: i64) {
        let mut st = self.state.lock().unwrap();
        st.max_fps = fps.clamp(0, 1000);
        st.fps_next_due = 0.0;
        if self.remote_play {
            if let Some(vrate) = &self.vrate {
                vrate.set_property_from_str("max-rate", &remote_play_rate_cap(st.max_fps).to_string());
            }
        }
        if let Some(fpscaps) = &self.fpscaps {
            let declared = if st.max_fps > 0 { st.max_fps } else { 120 };
            if let Ok(caps) = gst::Caps::from_str(&format!("video/x-raw,framerate={declared}/1")) {
                fpscaps.set_property("caps", &caps);
            }
        }
    }

    /// Helper Method: H264 quality while running
    ///
    /// # Arguments
    /// * `qp` - quality
    fn set_h264_qp(&self, qp: i64) {
        let (Some(venc), Some(enc)) = (&self.venc, self.h264_enc) else { return };
        if self.h264_qp == 0 {
            return;
        }
        let qp = qp.clamp(1, 51).to_string();
        match enc {
            "vah264enc" => {
                venc.set_property_from_str("qpi", &qp);
                venc.set_property_from_str("qpp", &qp);
            }
            "x264enc" => venc.set_property_from_str("quantizer", &qp),
            _ => {}
        }
    }

    /// Helper Method: Size limit while running
    ///
    /// # Arguments
    /// * `cap` - width and height, None for none
    fn set_res_cap(&self, cap: Option<(i64, i64)>) {
        let kbps = {
            let mut st = self.state.lock().unwrap();
            if st.res_cap == cap {
                return;
            }
            st.res_cap = cap;
            st.current_kbps
        };
        self.apply_live_bitrate(kbps);
    }

    /// Helper Method: Asks the encoder for a keyframe
    fn force_keyframe(&self) {
        let Some(venc) = &self.venc else { return };
        {
            let mut st = self.state.lock().unwrap();
            if st.last_keyframe_req.map(|t| t.elapsed() < Duration::from_millis(150)).unwrap_or(false) {
                return;
            }
            st.last_keyframe_req = Some(Instant::now());
        }
        if let Some(pad) = venc.static_pad("src") {
            let ev = gst_video::UpstreamForceKeyUnitEvent::builder().all_headers(true).build();
            pad.send_event(ev);
        }
    }
}

use std::str::FromStr;

/// Helper Method: Remote Play: `videorate` cap for the viewer's frame-rate limit, 0 = unlimited
/// `<w>x<h>` -> resolution cap, `None` for empty / `full` / invalid
///
/// # Arguments
/// * `v` - &str
///
/// # Returns
/// Option<(i64, i64)>
fn parse_res_cap(v: &str) -> Option<(i64, i64)> {
    let (w, h) = v.trim().to_ascii_lowercase().split_once('x').map(|(w, h)| (w.to_string(), h.to_string()))?;
    let (w, h) = (w.parse::<i64>().ok()?, h.parse::<i64>().ok()?);
    Some((w.max(320), h.max(180)))
}

/// Helper Method: Rate limit of remote play
///
/// # Arguments
/// * `max_fps` - frame rate limit, 0 for none
///
/// # Returns
/// Frames per second
fn remote_play_rate_cap(max_fps: i64) -> i64 {
    if max_fps > 0 { max_fps } else { 1000 }
}

/// Helper Method: Width and height of caps
///
/// # Arguments
/// * `caps` - caps
///
/// # Returns
/// Size, None if missing
fn caps_size(caps: &gst::CapsRef) -> Option<(i32, i32)> {
    let s = caps.structure(0)?;
    Some((s.get::<i32>("width").ok()?, s.get::<i32>("height").ok()?))
}

// Output

/// The newest source picture is black, see `picture_is_black`. Travels with every H.264 frame, flag 0x20 up
/// to the viewer, which can then tell a black source from a picture it failed to show
static SOURCE_BLACK: AtomicBool = AtomicBool::new(false);

/// Black = no sample of the luma plane is brighter than this, video range black is 16, a dark game scene still has
/// brighter pixels somewhere
const BLACK_MAX_LUMA: u8 = 28;

/// Helper Method: Whether the luma plane, I420 / NV12: plane 0 is black everywhere, checked on a 64 x 36 grid
///
/// # Arguments
/// * `data` - &[u8]
/// * `width` - usize
/// * `height` - usize
/// * `stride` - usize
/// * `offset` - usize
///
/// # Returns
/// Option<bool>
fn picture_is_black(data: &[u8], width: usize, height: usize, stride: usize, offset: usize) -> Option<bool> {
    if width == 0 || height == 0 || stride < width {
        return None;
    }
    let (cols, rows) = (64.min(width), 36.min(height));
    for r in 0..rows {
        let y = r * (height - 1) / (rows - 1).max(1);
        let line = offset + y * stride;
        for c in 0..cols {
            let x = c * (width - 1) / (cols - 1).max(1);
            if *data.get(line + x)? > BLACK_MAX_LUMA {
                return Some(false);
            }
        }
    }
    Some(true)
}

/// Helper Method: Updates `SOURCE_BLACK` from a converted frame and logs changes, max. once per 2 s
///
/// # Arguments
/// * `buffer` - &gst::Buffer
/// * `caps` - &gst::Caps
/// * `last_log` - &mut Option<Instant>
fn note_source_luma(buffer: &gst::Buffer, caps: &gst::Caps, last_log: &mut Option<Instant>) {
    let Ok(info) = gst_video::VideoInfo::from_caps(caps) else { return };
    if !matches!(info.format(), gst_video::VideoFormat::I420 | gst_video::VideoFormat::Nv12) {
        return;
    }
    let Ok(map) = buffer.map_readable() else { return };
    let Some(black) = picture_is_black(
        map.as_slice(),
        info.width() as usize,
        info.height() as usize,
        info.stride()[0].max(0) as usize,
        info.offset()[0],
    ) else {
        return;
    };
    if SOURCE_BLACK.swap(black, Ordering::Relaxed) != black
        && last_log.map(|t| t.elapsed() >= Duration::from_secs(2)).unwrap_or(true)
    {
        *last_log = Some(Instant::now());
        log(if black { "source picture is black" } else { "source picture visible again" });
    }
}

/// Helper Method: Writes an H264 sample as frame packet on stdout
///
/// # Arguments
/// * `sample` - encoded sample
/// * `avcc` - last caps and their codec data
///
/// # Returns
/// Ok when written
///
/// # Errors
/// io error of stdout
fn write_h264_sample(sample: &gst::Sample, avcc: &mut (Option<gst::Caps>, Vec<u8>)) -> std::io::Result<()> {
    let Some(buf) = sample.buffer() else { return Ok(()) };
    let Ok(map) = buf.map_readable() else { return Ok(()) };
    let mut flags: u8 = 0x01;
    if SOURCE_BLACK.load(Ordering::Relaxed) {
        flags |= 0x20;
    }
    let mut prefix: Vec<u8> = Vec::new();
    if !buf.flags().contains(gst::BufferFlags::DELTA_UNIT) {
        flags |= 0x10;
        if let Some(caps) = sample.caps() {
            let same = avcc.0.as_ref().map(|c| c.as_ref() == caps).unwrap_or(false);
            if !same {
                avcc.0 = Some(caps.to_owned());
                avcc.1.clear();
                if let Some(cd) = caps.structure(0).and_then(|s| s.get::<gst::Buffer>("codec_data").ok()) {
                    if let Ok(m) = cd.map_readable() {
                        avcc.1 = m.as_slice().to_vec();
                    }
                }
            }
        }
        if !avcc.1.is_empty() {
            flags |= 0x40;
            prefix.extend_from_slice(&(avcc.1.len() as u16).to_be_bytes());
            prefix.extend_from_slice(&avcc.1);
        }
    }
    let len = (prefix.len() + map.len()) as u32;
    let mut out = std::io::stdout().lock();
    out.write_all(b"FRM1")?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(&[flags])?;
    out.write_all(&prefix)?;
    out.write_all(map.as_slice())?;
    out.flush()
}

// Frame feeder: capture chain -> encoder chain, repeats the last picture while the source is static

/// While the source delivers nothing for this long, the last picture is encoded and sent again, and then at this
/// interval
const REPEAT_IDLE: Duration = Duration::from_millis(1000);

/// Moves the converted frames from the capture chain, `rawsink` into the encoder, `rawsrc` and keeps the
/// newest one
///
/// gamescope and the ScreenCast portal only deliver a frame when the picture CHANGES, and a consumer that
/// connects while it is static gets none at all (measured 2026-11-13 with the FIFA 18 launcher in a headless
/// gamescope: one frame at startup, then nothing, also not for a newly connected PipeWire consumer), a viewer
/// that joined after the last change, or lost that one JPEG, waited for a picture forever, so the last
/// picture is sent again: right away when a picture is requested, `KEYFRAME`, and every `REPEAT_IDLE` while
/// the source is idle
struct FrameFeeder {
    appsrc: gst_app::AppSrc,
    state: Mutex<FeederState>,
}

/// Frame feeder state, last frame and repeat mode
struct FeederState {
    /// Newest frame with its caps, never a PipeWire buffer, holding one would starve the source's pool
    last: Option<(gst::Buffer, gst::Caps)>,
    caps_set: Option<gst::Caps>,
    last_push: Instant,
    last_kick: Option<Instant>,
    repeating: bool,
    last_black_log: Option<Instant>,
}

/// Helper Method: Plain system memory, videoconvert's output, anything else may belong to the source, PipeWire memfd /
/// DMA-BUF, e.g. if the conversion ever becomes a passthrough
///
/// # Arguments
/// * `buffer` - &gst::BufferRef
///
/// # Returns
/// bool
fn is_system_memory(buffer: &gst::BufferRef) -> bool {
    buffer.n_memory() > 0 && (0..buffer.n_memory()).all(|i| buffer.peek_memory(i).is_type("SystemMemory"))
}

impl FrameFeeder {
    fn new(appsrc: gst_app::AppSrc) -> Self {
        FrameFeeder {
            appsrc,
            state: Mutex::new(FeederState {
                last: None,
                caps_set: None,
                last_push: Instant::now(),
                last_kick: None,
                repeating: false,
                last_black_log: None,
            }),
        }
    }

    /// Helper Method: A new frame from the capture chain
    ///
    /// # Arguments
    /// * `buffer` - gst::Buffer
    /// * `caps` - gst::Caps
    fn on_frame(&self, buffer: gst::Buffer, caps: gst::Caps) {
        let keep = if is_system_memory(&buffer) {
            buffer.clone()
        } else {
            buffer.copy_deep().unwrap_or_else(|_| buffer.clone())
        };
        let mut st = self.state.lock().unwrap();
        note_source_luma(&keep, &caps, &mut st.last_black_log);
        st.last = Some((keep, caps.clone()));
        if st.repeating {
            st.repeating = false;
            log("source active again");
        }
        self.push(&mut st, &buffer, &caps);
    }

    /// Helper Method: Pushes a frame into the encoder branch
    ///
    /// # Arguments
    /// * `st` - feeder state
    /// * `buffer` - frame
    /// * `caps` - caps of the frame
    fn push(&self, st: &mut FeederState, buffer: &gst::Buffer, caps: &gst::Caps) {
        if st.caps_set.as_ref() != Some(caps) {
            self.appsrc.set_caps(Some(caps));
            st.caps_set = Some(caps.clone());
        }
        // New buffer object, same memory: the appsrc stamps it with the current time
        let mut out = buffer.copy();
        if let Some(b) = out.get_mut() {
            b.set_pts(gst::ClockTime::NONE);
            b.set_dts(gst::ClockTime::NONE);
            b.set_duration(gst::ClockTime::NONE);
        }
        let _ = self.appsrc.push_buffer(out);
        st.last_push = Instant::now();
    }

    /// Helper Method: Pushes the last frame again while the source is idle
    ///
    /// # Arguments
    /// * `st` - feeder state
    ///
    /// # Returns
    /// true if a frame was pushed
    fn repeat_last(&self, st: &mut FeederState) -> bool {
        let Some((buffer, caps)) = st.last.clone() else { return false };
        self.push(st, &buffer, &caps);
        true
    }

    /// Helper Method: Timer: while the source is idle, the last picture goes out again every `REPEAT_IDLE`.
    fn tick(&self) {
        let mut st = self.state.lock().unwrap();
        if st.last_push.elapsed() >= REPEAT_IDLE && self.repeat_last(&mut st) && !st.repeating {
            st.repeating = true;
            log("source idle: sending the last picture again every second");
        }
    }

    /// Helper Method: A picture is needed now, viewer joined, decoder restarted, frame lost: if the source is idle, the last
    /// one is sent again right away, H.264: as the requested keyframe, max, once per 150 ms
    fn kick(&self) {
        let mut st = self.state.lock().unwrap();
        if st.last_kick.map(|t| t.elapsed() < Duration::from_millis(150)).unwrap_or(false) {
            return;
        }
        st.last_kick = Some(Instant::now());
        // Idle source: the next picture would only come with the next repeat, up to 1 s later, so send it now
        // (measured: a request 90 ms after a repeat was answered 0.9 s later), active source: its next frame is
        // due anyway, unless it has been quiet for 100 ms
        if st.repeating || st.last_push.elapsed() >= Duration::from_millis(100) {
            self.repeat_last(&mut st);
        }
    }
}

// main

/// Captures the screen, encodes and writes frames on stdout, reads commands on stdin
fn main() {
    let init_kbps = env_i64("FREAM_INIT_KBPS", 6000);
    let base_w = env_i64("FREAM_TARGET_W", 1280) & !1;
    let base_h = env_i64("FREAM_TARGET_H", 720) & !1;
    // Remote Play: the node of the game's headless gamescope, frames already have the viewer's size
    let given_node = env_i64("FREAM_PIPEWIRE_NODE", 0);
    let remote_play = given_node > 0;
    let want_h264 = env_str("FREAM_CODEC", "jpeg").trim().eq_ignore_ascii_case("h264");
    let h264_qp = env_i64("FREAM_H264_QP", 0).clamp(0, 51);
    let default_fps = if remote_play { 60 } else { 0 };
    let max_fps_env = env_i64("FREAM_MAX_FPS", default_fps).max(0);
    // Initial resolution cap, `<w>x<h>`, empty = none, later changes come as `RES:` on stdin
    let init_res_cap = parse_res_cap(&env_str("FREAM_RES_CAP", ""));

    let gst_ok = gst::init().is_ok();

    let (node, restore_token) = if remote_play {
        (given_node as u32, None)
    } else {
        let saved_token = env_str("FREAM_RESTORE_TOKEN", "").trim().to_string();
        let source_types = env_i64("FREAM_SOURCE_TYPES", 3) as u32;
        match request_portal_stream((!saved_token.is_empty()).then_some(saved_token), source_types) {
            Ok(s) => (s.node_id, s.restore_token),
            Err(e) => {
                log(&format!("portal: {}", e));
                fail("Selection cancelled by user");
            }
        }
    };
    if !gst_ok {
        fail("GStreamer could not be initialized");
    }

    let h264_enc = if want_h264 { pick_h264_encoder() } else { None };
    let mut parts = vec![
        format!("NODE_ID:{}", node),
        format!("CODEC:{}", h264_enc.map(|e| format!("h264:{e}")).unwrap_or_else(|| "jpeg".into())),
    ];
    if let Some(tok) = &restore_token {
        parts.push(format!("TOKEN:{}", tok));
    }
    println!("{}", parts.join(" "));
    let _ = std::io::stdout().flush();

    let init = preset_for_bitrate(init_kbps, base_w, base_h, remote_play, init_res_cap);
    let (init_q, init_w, init_h) = (init.quality, init.max_w, init.max_h);
    let init_fps = if remote_play { remote_play_rate_cap(max_fps_env) } else { init.fps };

    // Same pipeline for both sources, Remote Play, game picture, viewer's size scales with a sharper filter,
    // screen sharing, desktop text with nearest neighbour and the faster JPEG DCT
    // Two chains: capture -> scale -> convert ends in `rawsink`, the encoder starts at `rawsrc`, `FrameFeeder`
    // connects them and keeps the newest converted frame to send it again while the source is static
    let (convert, encode) = if let Some(enc) = h264_enc {
        // PipeWire reports a VARIABLE frame rate, 0/1, without a declared rate the encoder's rate control
        // overshoots the bitrate ~1.8x, measured, so the frame-rate limit is declared
        let declared_fps = if max_fps_env > 0 { max_fps_env } else if remote_play { 120 } else { init_fps };
        (
            format!(
                "capssetter name=fpscaps caps=\"video/x-raw,framerate={declared_fps}/1\" replace=false ! \
                 videoconvert n-threads=4 ! video/x-raw,format={fmt},colorimetry=bt709",
                fmt = h264_input_format(enc),
            ),
            format!(
                "{encdesc} ! video/x-h264,profile=constrained-baseline ! \
                 h264parse config-interval=-1 ! video/x-h264,stream-format=avc,alignment=au ! \
                 appsink name=hsink sync=false async=false max-buffers=8 drop=false",
                encdesc = h264_encoder_desc(enc, init_kbps, (declared_fps * 4).max(60), h264_qp),
            ),
        )
    } else {
        (
            "videoconvert n-threads=4 ! \
             capsfilter name=fmtcaps caps=\"video/x-raw,format=I420,colorimetry=1:4:0:0\""
                .to_string(),
            format!(
                "jpegenc name=jenc quality={init_q} idct-method={idct} ! \
                 fdsink fd=1 sync=false async=false blocksize=262144",
                idct = if remote_play { 0 } else { 1 }
            ),
        )
    };
    let pipeline_str = format!(
        "pipewiresrc path={node} do-timestamp=true always-copy=false ! \
         queue max-size-buffers=1 leaky=downstream ! \
         videorate name=vrate drop-only=true max-rate={init_fps} ! \
         videoscale name=scaler method={scale_method} add-borders=false n-threads=4 ! \
         capsfilter name=scaps caps=\"video/x-raw,width={init_w},height={init_h}\" ! \
         {convert} ! appsink name=rawsink sync=false async=false max-buffers=1 drop=true \
         appsrc name=rawsrc is-live=true format=time do-timestamp=true max-bytes=0 max-buffers=2 leaky-type=downstream ! \
         {encode}",
        scale_method = if remote_play { 2 } else { 0 }
    );

    let pipeline = match gst::parse::launch(&pipeline_str) {
        Ok(p) => p.downcast::<gst::Pipeline>().unwrap_or_else(|_| fail("not a pipeline")),
        Err(e) => fail(&format!("pipeline: {}", e)),
    };
    log(&format!(
        "started: node={} source={} codec={} target={}x{} kbps={} qp={}",
        node,
        if remote_play { "gamescope" } else { "portal" },
        h264_enc.unwrap_or("jpeg"),
        base_w,
        base_h,
        init_kbps,
        h264_qp
    ));

    let ctx = Arc::new(Ctx {
        base_w,
        base_h,
        remote_play,
        h264_enc,
        h264_qp,
        vrate: pipeline.by_name("vrate"),
        scaps: pipeline.by_name("scaps"),
        jenc: pipeline.by_name("jenc"),
        venc: pipeline.by_name("venc"),
        fpscaps: pipeline.by_name("fpscaps"),
        fmtcaps: pipeline.by_name("fmtcaps"),
        state: Mutex::new(State {
            current_kbps: init_kbps,
            quality_override: None,
            chroma_444: false,
            max_fps: max_fps_env,
            fps_next_due: 0.0,
            target_max: (init_w, init_h),
            last_source_dims: (0, 0),
            res_cap: init_res_cap,
            last_keyframe_req: None,
        }),
        clock: Instant::now(),
    });
    let main_loop = glib::MainLoop::new(None, false);

    // Capture chain -> encoder chain, see `FrameFeeder`
    let appsrc = pipeline
        .by_name("rawsrc")
        .and_then(|e| e.downcast::<gst_app::AppSrc>().ok())
        .unwrap_or_else(|| fail("pipeline has no rawsrc"));
    let feeder = Arc::new(FrameFeeder::new(appsrc));
    if let Some(sink) = pipeline.by_name("rawsink").and_then(|e| e.downcast::<gst_app::AppSink>().ok()) {
        let f = feeder.clone();
        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |sink| {
                    let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    if let (Some(buffer), Some(caps)) = (sample.buffer_owned(), sample.caps_owned()) {
                        f.on_frame(buffer, caps);
                    }
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
    } else {
        fail("pipeline has no rawsink");
    }
    {
        let f = feeder.clone();
        glib::timeout_add(Duration::from_millis(100), move || {
            f.tick();
            glib::ControlFlow::Continue
        });
    }

    // H.264 output
    if h264_enc.is_some() {
        if let Some(sink) = pipeline.by_name("hsink").and_then(|e| e.downcast::<gst_app::AppSink>().ok()) {
            let avcc = Mutex::new((None::<gst::Caps>, Vec::<u8>::new()));
            let ml = main_loop.clone();
            sink.set_callbacks(
                gst_app::AppSinkCallbacks::builder()
                    .new_sample(move |sink| {
                        let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                        if write_h264_sample(&sample, &mut avcc.lock().unwrap()).is_err() {
                            // The app closed the pipe
                            ml.quit();
                            return Err(gst::FlowError::Eos);
                        }
                        Ok(gst::FlowSuccess::Ok)
                    })
                    .build(),
            );
        }
    }

    // Frame-rate limit, 0 = unlimited. `videorate max-rate` does NOT work with PipeWire's variable frame
    // rate, measured 100+ fps with max-rate=60, so surplus frames are dropped by a probe at the very start of
    // the main branch, before they are scaled or encoded
    if let Some(pad) = pipeline.by_name("scaler").and_then(|e| e.static_pad("sink")) {
        let c = ctx.clone();
        pad.add_probe(gst::PadProbeType::BUFFER, move |_, _| {
            let now = c.now_s();
            let mut st = c.state.lock().unwrap();
            if st.max_fps <= 0 {
                return gst::PadProbeReturn::Ok;
            }
            let interval = 1.0 / st.max_fps as f64;
            // Small tolerance so a 240 Hz source maps cleanly onto 60 fps, every 4th frame
            if now + interval * 0.25 < st.fps_next_due {
                return gst::PadProbeReturn::Drop;
            }
            st.fps_next_due = (st.fps_next_due + interval).max(now);
            gst::PadProbeReturn::Ok
        });
    }

    if let Some(pad) = pipeline.by_name("scaler").and_then(|e| e.static_pad("sink")) {
        let c = ctx.clone();
        pad.add_probe(gst::PadProbeType::EVENT_DOWNSTREAM, move |_, info| {
            if let Some(gst::PadProbeData::Event(ev)) = &info.data {
                if let gst::EventView::Caps(caps) = ev.view() {
                    if let Some((w, h)) = caps_size(caps.caps()) {
                        let mut st = c.state.lock().unwrap();
                        if w >= 32 && h >= 32 && (w, h) != st.last_source_dims {
                            st.last_source_dims = (w, h);
                            c.update_scaled_caps(&st, w, h);
                        }
                    }
                }
            }
            gst::PadProbeReturn::Ok
        });
    }

    // stdin controls
    {
        let c = ctx.clone();
        let f = feeder.clone();
        let ml = main_loop.clone();
        std::thread::Builder::new()
            .name("controls".into())
            .spawn(move || {
                for line in std::io::stdin().lock().lines() {
                    let Ok(line) = line else { break };
                    let s = line.trim();
                    let arg = |p: &str| s.strip_prefix(p).map(|v| v.trim().to_ascii_lowercase());
                    if let Some(v) = arg("CONFIG:") {
                        if let Ok(k) = v.parse() {
                            c.apply_live_bitrate(k);
                        }
                    } else if let Some(v) = arg("QUALITY:") {
                        if v.is_empty() || v == "auto" {
                            c.set_jpeg_quality(None);
                        } else if let Ok(q) = v.parse() {
                            c.set_jpeg_quality(Some(q));
                        }
                    } else if let Some(v) = arg("CHROMA:") {
                        c.set_chroma(v == "444");
                    } else if s == "KEYFRAME" {
                        // H.264: the next frame becomes a keyframe, a static source gets its last picture
                        // sent again, otherwise a new viewer would wait for the next change, MJPEG too
                        c.force_keyframe();
                        f.kick();
                    } else if let Some(v) = arg("H264QP:") {
                        if let Ok(q) = v.parse() {
                            c.set_h264_qp(q);
                        }
                    } else if let Some(v) = arg("RES:") {
                        if v.is_empty() || v == "full" {
                            c.set_res_cap(None);
                        } else if let Some(cap) = parse_res_cap(&v) {
                            c.set_res_cap(Some(cap));
                        }
                    } else if let Some(v) = arg("FPS:") {
                        if let Ok(f) = v.parse() {
                            c.set_max_fps(f);
                        }
                    } else if s == "STOP" {
                        break;
                    }
                }
                // STOP or the app closed stdin
                ml.quit();
            })
            .ok();
    }

    let bus = pipeline.bus().unwrap_or_else(|| fail("pipeline has no bus"));
    let ml = main_loop.clone();
    let _bus_watch = bus
        .add_watch(move |_, msg| {
            match msg.view() {
                gst::MessageView::Error(err) => {
                    log(&format!(
                        "GST-ERROR from {}: {} | {}",
                        msg.src().map(|s| s.name().to_string()).unwrap_or_else(|| "?".into()),
                        err.error(),
                        err.debug().map(|d| d.to_string()).unwrap_or_default()
                    ));
                    ml.quit();
                }
                gst::MessageView::Eos(_) => {
                    log("GST: end of stream (capture ended)");
                    ml.quit();
                }
                _ => {}
            }
            glib::ControlFlow::Continue
        })
        .unwrap_or_else(|e| fail(&format!("bus watch: {}", e)));

    {
        let ml = main_loop.clone();
        glib::unix_signal_add(libc::SIGTERM, move || {
            ml.quit();
            glib::ControlFlow::Break
        });
    }

    if pipeline.set_state(gst::State::Playing).is_err() {
        log("pipeline refused to start (PLAYING)");
    }
    static RUNNING: AtomicBool = AtomicBool::new(true);
    main_loop.run();
    RUNNING.store(false, Ordering::Relaxed);
    let _ = pipeline.set_state(gst::State::Null);
    log("stopped");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper Method: Image plane filled with one value
    ///
    /// # Arguments
    /// * `_w` - width, unused
    /// * `h` - height
    /// * `stride` - bytes per row
    /// * `value` - fill byte
    ///
    /// # Returns
    /// Plane bytes
    fn plane(_w: usize, h: usize, stride: usize, value: u8) -> Vec<u8> {
        vec![value; stride * h]
    }

    /// Video range black is black
    #[test]
    fn video_range_black_is_black() {
        assert_eq!(picture_is_black(&plane(1920, 1080, 1920, 16), 1920, 1080, 1920, 0), Some(true));
        assert_eq!(picture_is_black(&plane(1920, 1080, 1920, 0), 1920, 1080, 1920, 0), Some(true));
    }

    /// Dark scene with one bright area is not black
    #[test]
    fn dark_scene_with_one_bright_area_is_not_black() {
        let (w, h) = (1280, 720);
        let mut p = plane(w, h, w, 18);
        // A small bright HUD element near the bottom right still counts as a picture
        for y in 600..720 {
            for x in 1100..1280 {
                p[y * w + x] = 200;
            }
        }
        assert_eq!(picture_is_black(&p, w, h, w, 0), Some(false));
    }

    /// Grey desktop is not black
    #[test]
    fn grey_desktop_is_not_black() {
        assert_eq!(picture_is_black(&plane(640, 480, 640, 125), 640, 480, 640, 0), Some(false));
    }

    /// Padding beyond the width is ignored
    #[test]
    fn padding_beyond_the_width_is_ignored() {
        // Stride padding filled with bright garbage must not count
        let (w, h, stride) = (100, 50, 128);
        let mut p = vec![16u8; stride * h];
        for y in 0..h {
            for x in w..stride {
                p[y * stride + x] = 255;
            }
        }
        assert_eq!(picture_is_black(&p, w, h, stride, 0), Some(true));
    }

    /// Plane offset is respected and short buffers fail
    #[test]
    fn plane_offset_is_respected_and_short_buffers_fail() {
        let mut p = vec![255u8; 10];
        p.extend(vec![16u8; 64 * 36]);
        assert_eq!(picture_is_black(&p, 64, 36, 64, 10), Some(true));
        assert_eq!(picture_is_black(&p[..100], 64, 36, 64, 10), None);
        assert_eq!(picture_is_black(&p, 0, 36, 64, 0), None);
        assert_eq!(picture_is_black(&p, 64, 36, 32, 0), None);
    }

    /// Single pixel frame
    #[test]
    fn single_pixel_frame() {
        assert_eq!(picture_is_black(&[10], 1, 1, 1, 0), Some(true));
        assert_eq!(picture_is_black(&[90], 1, 1, 1, 0), Some(false));
    }
}
