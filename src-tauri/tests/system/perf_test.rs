//! Unit tests for `src/system/perf.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// CPU lines and usage
#[test]
fn cpu_lines_and_usage() {
    let a = parse_cpu_line("cpu  100 0 50 800 50 0 0 0 0 0").unwrap();
    assert_eq!(a, ("cpu".to_string(), 150, 1000));
    let b = parse_cpu_line("cpu3 200 0 100 1550 100 0 0 0 0 0").unwrap();
    assert_eq!(b.0, "cpu3");
    // 150 more busy of 950 more total
    let u = usage_between((150, 1000), (b.1, b.2)).unwrap();
    assert!((u - 150.0 / 950.0 * 100.0).abs() < 0.01, "{u}");
    assert_eq!(usage_between((10, 10), (10, 10)), None, "no time passed");
    assert!(parse_cpu_line("intr 1 2 3").is_none());
}

/// Meminfo in mib
#[test]
fn meminfo_in_mib() {
    let text = "MemTotal:       32768000 kB\nMemFree:  1000 kB\nMemAvailable:   16384000 kB\nSwapTotal: 8192000 kB\nSwapFree: 8192000 kB\n";
    let (used, total, swap_used, swap_total) = parse_meminfo(text);
    assert_eq!(total, Some(32000.0));
    assert_eq!(used, Some(16000.0));
    assert_eq!(swap_used, Some(0.0));
    assert_eq!(swap_total, Some(8000.0));
}

/// Frame layer message
#[test]
fn frame_layer_message() {
    // As sent by vkfps/fream_vkfps.c: version 1, pid, frame time ns, little endian
    let mut body = Vec::new();
    body.extend_from_slice(&1u32.to_le_bytes());
    body.extend_from_slice(&4242u32.to_le_bytes());
    body.extend_from_slice(&16_666_667u64.to_le_bytes());
    assert_eq!(parse_frame_msg(&body), Some((4242, 16_666_667)));
    assert_eq!(parse_frame_msg(&body[..10]), None, "too short");
    let mut v2 = body.clone();
    v2[0] = 2;
    assert_eq!(parse_frame_msg(&v2), None, "unknown version");
    let mut zero = body.clone();
    zero[8..16].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(parse_frame_msg(&zero), None, "no frame time");
}

/// The game is the busiest presenter
#[test]
fn the_game_is_the_busiest_presenter() {
    // A static launcher, 2 frames and the game, 60 frames in the same second
    let mut frames: Vec<(u32, u64)> = vec![(100, 500_000_000); 2];
    frames.extend(std::iter::repeat((200, 16_666_667)).take(60));
    assert_eq!(busiest_pid(&frames), Some(200));
    assert_eq!(busiest_pid(&[]), None);
}

/// Frame statistics
#[test]
fn frame_statistics() {
    // 59 frames of 16.67 ms and one hitch of 50 ms
    let mut second: Vec<u64> = vec![16_666_667; 59];
    second.push(50_000_000);
    let (fps, ft, max, low) = frame_stats(&second, &second);
    assert!((fps.unwrap() - 58.06).abs() < 0.05, "{fps:?}");
    assert!((ft.unwrap() - 17.22).abs() < 0.01, "{ft:?}");
    assert_eq!(max.map(|m| m.round()), Some(50.0));
    assert_eq!(low.map(|l| l.round()), Some(20.0), "1 % low = the 50 ms frame");
    assert_eq!(frame_stats(&[], &[]), (None, None, None, None));
}

/// Nvidia smi line
#[test]
fn nvidia_smi_line() {
    let v = parse_nvidia_smi("NVIDIA GeForce RTX 4070, 37, 61, 2610, 10501, 112.34, 30, 5120, 12282\n").unwrap();
    assert_eq!(v.name, "NVIDIA GeForce RTX 4070");
    assert_eq!(v.usage, Some(37.0));
    assert_eq!(v.temp, Some(61.0));
    assert_eq!(v.power_w, Some(112.34));
    assert_eq!(v.vram_total_mb, Some(12282.0));
    let na = parse_nvidia_smi("GPU, [N/A], 50, 300, 405, [N/A], [N/A], 100, 4096").unwrap();
    assert_eq!(na.usage, None);
    assert!(parse_nvidia_smi("garbage").is_none());
}

/// Manual check on this machine: two samples one second apart, run a Vulkan program with Fream's layer meanwhile for FPS:
/// `VK_ADD_IMPLICIT_LAYER_PATH=~/.cache/fream/vkfps FREAM_VKFPS=1 vkcube`. `cargo test perf_live -- --ignored --nocapture`
#[test]
#[ignore]
fn perf_live_snapshot() {
    let mut sampler = PerfSampler::default();
    let _ = sampler.sample();
    std::thread::sleep(Duration::from_millis(1500));
    eprintln!("{:#?}", sampler.sample());
}
