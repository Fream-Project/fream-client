//! Unit tests for `src/system/wifi_tuning.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Terse parsing
#[test]
fn terse_parsing() {
    assert_eq!(split_terse(r"wlp2s0:wifi:connected:1234-uuid"), vec!["wlp2s0", "wifi", "connected", "1234-uuid"]);
    assert_eq!(unescape_terse(r"AA\:BB\:CC"), "AA:BB:CC");
    assert_eq!(split_terse(r"My\:Net:x"), vec!["My:Net", "x"]);
}

/// Proc wireless parsing
#[test]
fn proc_wireless_parsing() {
    let text = "Inter-| sta-|   Quality        |   Discarded packets               | Missed | WE\n \
                face | tus | link level noise |  nwid  crypt   frag  retry   misc | beacon | 22\n \
                wlan0: 0000   46.  -64.  -256        0      0      0      0      0        0\n";
    assert_eq!(parse_proc_wireless(text, "wlan0"), Some(-64));
    assert_eq!(parse_proc_wireless(text, "wlan1"), None);
}

/// Iw link parsing
#[test]
fn iw_link_parsing() {
    let text = "Connected to 2c:91:ab:e6:21:26 (on wlan0)\n\tSSID: Net\n\tfreq: 5580.0\n\tsignal: -62 dBm\n\ttx bitrate: 433.3 MBit/s VHT-MCS 9\n";
    let info = parse_iw_link(text);
    assert_eq!(info.bssid.as_deref(), Some("2C:91:AB:E6:21:26"));
    assert_eq!(info.freq_mhz, Some(5580));
    assert_eq!(info.signal_dbm, Some(-62));
    assert_eq!(info.tx_mbit, Some(433.3));
}

/// Bands
#[test]
fn bands() {
    assert_eq!(band_of(2437), Some("2.4"));
    assert_eq!(band_of(5580), Some("5"));
    assert_eq!(band_of(5955), Some("6"));
}

/// Status without tools does not panic
#[test]
fn status_without_tools_does_not_panic() {
    let s = current_status();
    assert!(!s.optimization.is_empty());
    if let Some(dev) = wifi_devices().first() {
        // The raw nl80211 request must get an answer for an existing Wi-Fi interface, the frequency is only present
        // while associated
        let iface = nl80211::interface(dev);
        assert!(iface.is_some(), "nl80211 query for {} failed", dev);
    }
}
