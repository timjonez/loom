use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressKind {
    Tailscale,
    Lan,
}

impl AddressKind {
    pub fn label(&self) -> &'static str {
        match self {
            AddressKind::Tailscale => "Tailscale",
            AddressKind::Lan => "LAN",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CandidateAddress {
    pub ip: IpAddr,
    pub interface: String,
    pub kind: AddressKind,
}

/// Tailscale's CGNAT range (100.64.0.0/10) or a private LAN range.
pub fn classify(ip: IpAddr) -> Option<AddressKind> {
    let IpAddr::V4(v4) = ip else { return None };
    let [a, b, ..] = v4.octets();
    if a == 100 && (64..128).contains(&b) {
        Some(AddressKind::Tailscale)
    } else if v4.is_private() {
        Some(AddressKind::Lan)
    } else {
        None
    }
}

/// Addresses Loom can listen on, Tailscale ones first.
pub fn candidate_addresses() -> Vec<CandidateAddress> {
    let mut out: Vec<CandidateAddress> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .filter_map(|i| {
            let ip = i.ip();
            classify(ip).map(|kind| CandidateAddress { ip, interface: i.name, kind })
        })
        .collect();
    out.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.interface.cmp(&b.interface)));
    out.dedup_by(|a, b| a.ip == b.ip);
    out
}

/// The address to listen on: `setting` when set, or the first candidate.
/// Listening on every interface must be asked for explicitly with `0.0.0.0`.
pub fn resolve_bind(setting: Option<&str>, candidates: &[CandidateAddress]) -> Result<IpAddr> {
    match setting.map(str::trim).filter(|s| !s.is_empty() && *s != "auto") {
        Some(s) => s.parse().with_context(|| format!("invalid listen address: {s}")),
        None => match candidates.first() {
            Some(c) => Ok(c.ip),
            None => bail!("no Tailscale or LAN address found; set a listen address"),
        },
    }
}

/// The address a phone should dial: the bind address, or the first candidate
/// when listening on every interface.
pub fn advertised_host(bind: IpAddr, candidates: &[CandidateAddress]) -> IpAddr {
    if bind.is_unspecified() {
        candidates
            .first()
            .map(|c| c.ip)
            .unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST))
    } else {
        bind
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn classifies_tailscale_lan_and_public() {
        assert_eq!(classify(ip("100.101.2.3")), Some(AddressKind::Tailscale));
        assert_eq!(classify(ip("100.63.0.1")), None);
        assert_eq!(classify(ip("100.128.0.1")), None);
        assert_eq!(classify(ip("192.168.1.20")), Some(AddressKind::Lan));
        assert_eq!(classify(ip("10.0.0.5")), Some(AddressKind::Lan));
        assert_eq!(classify(ip("8.8.8.8")), None);
        assert_eq!(classify(ip("fd7a:115c:a1e0::1")), None);
    }

    #[test]
    fn resolves_bind_from_setting_or_first_candidate() {
        let cands = vec![
            CandidateAddress { ip: ip("100.64.0.7"), interface: "tailscale0".into(), kind: AddressKind::Tailscale },
            CandidateAddress { ip: ip("192.168.1.2"), interface: "wlan0".into(), kind: AddressKind::Lan },
        ];
        assert_eq!(resolve_bind(None, &cands).unwrap(), ip("100.64.0.7"));
        assert_eq!(resolve_bind(Some("auto"), &cands).unwrap(), ip("100.64.0.7"));
        assert_eq!(resolve_bind(Some(" 192.168.1.2 "), &cands).unwrap(), ip("192.168.1.2"));
        assert!(resolve_bind(Some("nope"), &cands).is_err());
        assert!(resolve_bind(None, &[]).is_err());
        assert_eq!(advertised_host(ip("0.0.0.0"), &cands), ip("100.64.0.7"));
        assert_eq!(advertised_host(ip("192.168.1.2"), &cands), ip("192.168.1.2"));
    }
}
