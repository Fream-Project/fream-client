//! Unit tests for `src/input/ei_injector.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Manual check against a running gamescope: `FREAM_TEST_EI_SOCKET=$XDG_RUNTIME_DIR/gamescope-0-ei
/// cargo test ei_injector -- --ignored`, types "ab", moves the mouse, clicks, scrolls
#[test]
#[ignore]
fn types_into_running_gamescope() {
    let socket = PathBuf::from(std::env::var("FREAM_TEST_EI_SOCKET").expect("FREAM_TEST_EI_SOCKET"));
    let ei = EiInjector::connect(&socket, (640, 360)).expect("connect");
    let step = |keys: &[u16], dx, dy, wheel, buttons| {
        ei.apply_kbm_state(keys, dx, dy, wheel, buttons, true);
        std::thread::sleep(Duration::from_millis(60));
    };
    // a down
    step(&[30], 0, 0, 0, 0);
    // b down too
    step(&[30, 48], 0, 0, 0, 0);
    // both up, move
    step(&[], 40, 20, 0, 0);
    // left down
    step(&[], 0, 0, 0, 1);
    // left up
    step(&[], 0, 0, 0, 0);
    // wheel up
    step(&[], 0, 0, 1, 0);
    // -> 319,179 in a 640x360 gamescope
    ei.move_absolute(0.5, 0.5);
    std::thread::sleep(Duration::from_millis(300));
}
