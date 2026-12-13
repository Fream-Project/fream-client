//! Network settings from the backend, `GET /api/multiplayer/config` that decide which local addresses are offered
//! as P2P candidates: never the lobby subnet, that is the virtual LAN itself and never the subnets the admin
//! listed as ignored, e.g. a split VPN that is only there to reach the Fream server

use serde::Deserialize;
use std::net::Ipv4Addr;

/// An IPv4 subnet, `a.b.c.d/n`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ipv4Net {
    network: u32,
    prefix: u8,
}

impl Ipv4Net {
    /// Subnet from CIDR text
    ///
    /// # Arguments
    /// * `cidr` - e.g. 10.0.0.0/24
    ///
    /// # Returns
    /// Ipv4Net, None if invalid
    pub fn parse(cidr: &str) -> Option<Self> {
        let (ip, prefix) = cidr.trim().split_once('/')?;
        let prefix: u8 = prefix.trim().parse().ok().filter(|p| *p <= 32)?;
        let ip: Ipv4Addr = ip.trim().parse().ok()?;
        Some(Self { network: u32::from(ip) & mask(prefix), prefix })
    }

    /// From a lobby's `baseIp` + `subnetMask`, e.g. `10.0.0.0` + `255.255.255.0`.
    ///
    /// # Arguments
    /// * `base` - &str
    /// * `netmask` - &str
    ///
    /// # Returns
    /// Option<Self>
    pub fn from_base_and_mask(base: &str, netmask: &str) -> Option<Self> {
        let base: Ipv4Addr = base.trim().parse().ok()?;
        let netmask = u32::from(netmask.trim().parse::<Ipv4Addr>().ok()?);
        // Only contiguous masks are valid
        let prefix = netmask.leading_ones() as u8;
        (mask(prefix) == netmask).then_some(Self { network: u32::from(base) & netmask, prefix })
    }

    /// Prefix length
    ///
    /// # Returns
    /// u8 prefix
    pub fn prefix(&self) -> u8 {
        self.prefix
    }

    /// Address in the subnet
    ///
    /// # Arguments
    /// * `ip` - address
    ///
    /// # Returns
    /// true if inside
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        u32::from(ip) & mask(self.prefix) == self.network
    }

    /// Broadcast address
    ///
    /// # Returns
    /// Ipv4Addr
    pub fn broadcast(&self) -> Ipv4Addr {
        Ipv4Addr::from(self.network | !mask(self.prefix))
    }
}

impl std::fmt::Display for Ipv4Net {
    /// CIDR text
    ///
    /// # Arguments
    /// * `f` - formatter
    ///
    /// # Returns
    /// fmt::Result
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", Ipv4Addr::from(self.network), self.prefix)
    }
}

/// Helper Method: Netmask of a prefix
///
/// # Arguments
/// * `prefix` - prefix length
///
/// # Returns
/// u32 mask
fn mask(prefix: u8) -> u32 {
    if prefix == 0 { 0 } else { u32::MAX << (32 - prefix as u32) }
}

/// Which local / remote addresses may be used for direct P2P, and where to discover the public one
#[derive(Debug, Clone, Default)]
pub struct P2pNetConfig {
    pub lobby_subnet: Option<Ipv4Net>,
    pub ignored: Vec<Ipv4Net>,
    /// STUN servers, `host:port` from the backend, tried in order. Empty: no public candidate, LAN + relay only
    pub stun_servers: Vec<String>,
}

impl P2pNetConfig {
    /// Address may be used for direct P2P
    ///
    /// # Arguments
    /// * `ip` - address
    ///
    /// # Returns
    /// false inside the lobby subnet or ignored ones
    pub fn allows(&self, ip: Ipv4Addr) -> bool {
        !self.lobby_subnet.is_some_and(|n| n.contains(ip)) && !self.ignored.iter().any(|n| n.contains(ip))
    }
}

/// Network config as the server sends it
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfigDto {
    lobby_subnet: String,
    #[serde(default)]
    p2p_ignored_subnets: Vec<String>,
    #[serde(default)]
    stun_servers: Vec<String>,
}

/// Loads the settings from the backend, without them, older backend, offline nothing is filtered except the
/// TAP interface itself, which `detect_all_local_ipv4s` always skips, and no STUN server is known, so only LAN
/// candidates are offered, peers behind other NATs then use the relay
///
/// # Arguments
/// * `server_url` - &str
/// * `jwt` - &str
///
/// # Returns
/// P2pNetConfig
pub async fn fetch_p2p_config(server_url: &str, jwt: &str) -> P2pNetConfig {
    let url = format!("{}/api/multiplayer/config", server_url.trim_end_matches('/'));
    let res = reqwest::Client::new()
        .get(&url)
        .header("Authorization", format!("Bearer {}", jwt.trim_matches('"')))
        .send()
        .await;
    let dto = match res {
        Ok(r) if r.status().is_success() => r.json::<ConfigDto>().await.ok(),
        Ok(r) => {
            eprintln!("[P2P] multiplayer config not available: HTTP {}", r.status());
            None
        }
        Err(e) => {
            eprintln!("[P2P] multiplayer config not available: {}", e);
            None
        }
    };
    let Some(dto) = dto else {
        return P2pNetConfig::default();
    };
    let cfg = P2pNetConfig {
        lobby_subnet: Ipv4Net::parse(&dto.lobby_subnet),
        ignored: dto.p2p_ignored_subnets.iter().filter_map(|s| Ipv4Net::parse(s)).collect(),
        stun_servers: dto.stun_servers.into_iter().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
    };
    println!(
        "[P2P] lobby subnet {:?}, ignored for P2P: [{}], STUN: [{}]",
        cfg.lobby_subnet.map(|n| n.to_string()),
        cfg.ignored.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "),
        cfg.stun_servers.join(", ")
    );
    cfg
}

#[cfg(test)]
#[path = "../../tests/multiplayer/net_config_test.rs"]
mod tests;
