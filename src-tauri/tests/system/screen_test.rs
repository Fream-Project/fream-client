use super::*;

/// Helper Method: Wayland output
///
/// # Arguments
/// * `name` - name
/// * `x` - left
/// * `y` - top
/// * `w` - width
/// * `h` - height
///
/// # Returns
/// WaylandOutput
fn output(name: &str, x: i32, y: i32, w: u32, h: u32) -> WaylandOutput {
    WaylandOutput { name: Some(name.into()), x, y, mode_width: w, mode_height: h, rotated: false }
}

/// Helper Method: GDK screen
///
/// # Arguments
/// * `x` - left
/// * `y` - top
/// * `w` - width
/// * `h` - height
///
/// # Returns
/// GdkScreen
fn screen(x: i32, y: i32, w: u32, h: u32) -> GdkScreen {
    GdkScreen { logical_x: x, logical_y: y, width: w, height: h }
}

// The user's setup: 32:9 ultrawide below a 27" monitor, GDK on Wayland reports no primary monitor
/// Helper Method: Two outputs side by side
///
/// # Returns
/// List of outputs
fn two_monitors() -> Vec<WaylandOutput> {
    vec![output("DP-2", 0, 1440, 5120, 1440), output("DP-3", 1251, 0, 2560, 1440)]
}

/// Picks the output at the window monitors position
#[test]
fn picks_the_output_at_the_window_monitors_position() {
    let outputs = two_monitors();
    assert_eq!(match_output(&outputs, &screen(0, 1440, 5120, 1440)).unwrap().pixel_size(), (5120, 1440));
    assert_eq!(match_output(&outputs, &screen(1251, 0, 2560, 1440)).unwrap().name.as_deref(), Some("DP-3"));
}

/// Fractional scaling uses the real mode not gdks size
#[test]
fn fractional_scaling_uses_the_real_mode_not_gdks_size() {
    // 2560x1440 at 125 %: logical 2048x1152, GDK3 scale 2 -> Tauri would say 4096x2304
    let outputs = vec![output("eDP-1", 0, 0, 2560, 1440), output("HDMI-A-1", 2048, 0, 1920, 1080)];
    let gdk = screen(0, 0, 4096, 2304);
    assert_eq!(match_output(&outputs, &gdk).unwrap().pixel_size(), (2560, 1440));
}

/// Single output is used even if positions differ
#[test]
fn single_output_is_used_even_if_positions_differ() {
    let outputs = vec![output("DP-1", 0, 0, 3440, 1440)];
    assert_eq!(match_output(&outputs, &screen(10, 10, 3440, 1440)).unwrap().pixel_size(), (3440, 1440));
}

/// No guess between several outputs
#[test]
fn no_guess_between_several_outputs() {
    assert!(match_output(&two_monitors(), &screen(500, 500, 1920, 1080)).is_none());
}

/// Outputs without a mode are ignored
#[test]
fn outputs_without_a_mode_are_ignored() {
    let outputs = vec![output("DP-1", 0, 0, 0, 0), output("DP-2", 1920, 0, 2560, 1440)];
    assert_eq!(match_output(&outputs, &screen(7, 7, 1, 1)).unwrap().name.as_deref(), Some("DP-2"));
}

/// Rotated output swaps width and height
#[test]
fn rotated_output_swaps_width_and_height() {
    let mut o = output("DP-1", 0, 0, 2560, 1440);
    o.rotated = true;
    assert_eq!(o.pixel_size(), (1440, 2560));
}

/// Live check against the running compositor: `cargo test wayland_outputs_live -- --ignored --nocapture`.
#[test]
#[ignore]
fn wayland_outputs_live() {
    let outputs = wayland_outputs().expect("no Wayland compositor");
    println!("{:#?}", outputs);
    assert!(outputs.iter().any(|o| o.mode_width > 0));
}
