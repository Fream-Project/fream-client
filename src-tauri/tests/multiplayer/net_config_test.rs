//! Unit tests for `src/multiplayer/net_config.rs`, included there as child module `tests`, so private items are reachable

use super::*;

/// Subnet math
#[test]
fn subnet_math() {
    let n = Ipv4Net::from_base_and_mask("10.0.0.0", "255.255.255.0").unwrap();
    assert_eq!(n.prefix(), 24);
    assert_eq!(n.broadcast(), Ipv4Addr::new(10, 0, 0, 255));
    assert!(n.contains(Ipv4Addr::new(10, 0, 0, 7)));
    let n = Ipv4Net::parse("172.20.0.0/16").unwrap();
    assert_eq!(n.broadcast(), Ipv4Addr::new(172, 20, 255, 255));
    assert!(Ipv4Net::from_base_and_mask("10.0.0.0", "255.0.255.0").is_none());
}

/// Filters lobby and ignored
#[test]
fn filters_lobby_and_ignored() {
    let cfg = P2pNetConfig {
        lobby_subnet: Ipv4Net::parse("10.0.0.0/24"),
        ignored: vec![Ipv4Net::parse("100.64.0.0/10").unwrap()],
        stun_servers: Vec::new(),
    };
    assert!(!cfg.allows(Ipv4Addr::new(10, 0, 0, 5)));
    assert!(!cfg.allows(Ipv4Addr::new(100, 100, 1, 1)));
    assert!(cfg.allows(Ipv4Addr::new(192, 168, 1, 20)));
    assert!(cfg.allows(Ipv4Addr::new(10, 0, 1, 5)));
}
