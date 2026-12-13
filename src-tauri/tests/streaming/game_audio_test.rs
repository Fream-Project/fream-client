//! Unit tests for `src/streaming/game_audio.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Parses sink name
#[test]
fn parses_sink_name() {
    assert_eq!(sink_name_of("sink_name=fream_rp_abc sink_properties=x"), Some("fream_rp_abc"));
    assert_eq!(sink_name_of("sink_properties=x"), None);
}
