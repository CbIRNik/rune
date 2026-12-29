//! Network endpoint validation, SSRF protection, and safe URL classification for `rune-daemon`.

use std::net::IpAddr;

use rune_proto::NodeEndpoint;

use crate::error::DaemonError;

/// Official Rune community public relay/storage node (all application traffic — DMs, MLS,
/// call signaling, and v2 anti-replay auth — is end-to-end encrypted/signed at the protocol layer).
pub fn default_community_public_node() -> NodeEndpoint {
    let pk = rune_proto::PublicKeyBytes::from_hex(
        "9934cdcfb62b07666e16eaa3d3d1c8f8d9772111520d93d870583f9f8cc80f41",
    )
    .expect("valid default community node pubkey");
    NodeEndpoint {
        node_id: rune_proto::NodeId(pk),
        relay_url: None,
        api_url: Some("http://77.239.127.114:8445".into()),
        direct_addrs: vec![],
    }
}

/// Extracts the normalized canonical host string (unbracketed IPv4/IPv6 or lowercase domain)
/// using RFC 3986 / WHATWG `Url::parse` so decimal/octal/hex IPv4 encodings (`http://2852039166`)
/// cannot bypass SSRF checks!
pub fn extract_url_host(raw: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw.trim()).ok()?;
    if parsed.scheme() != "https" && parsed.scheme() != "http" {
        return None;
    }
    let host = parsed.host_str()?;
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    Some(unbracketed.to_ascii_lowercase())
}

/// Returns `true` if `ep` points to a loopback address (`127.0.0.0/8`, `::1`, `localhost`,
/// `::ffff:127.0.0.1`, or `0.0.0.0`). Uses canonical `Url` + `IpAddr` parsing.
pub fn is_loopback_node(ep: &NodeEndpoint) -> bool {
    let Some(url) = ep.api_url.as_deref() else {
        return false;
    };
    let Some(host) = extract_url_host(url) else {
        return false;
    };
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip.to_canonical() {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
            IpAddr::V6(v6) => v6.is_loopback() || v6.is_unspecified(),
        };
    }
    false
}

/// Returns `true` if the host is link-local / cloud metadata (`169.254.0.0/16`, `fe80::/10`),
/// NAT64 (`64:ff9b::/96`), multicast, broadcast, or unspecified.
pub fn is_metadata_or_link_local_host(host: &str) -> bool {
    let Ok(ip) = host.parse::<IpAddr>() else {
        return false;
    };
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            v4.is_link_local()
                || v4.is_multicast()
                || v4.is_broadcast()
                || v4.is_unspecified()
                || v4.octets()[0] == 0
                || v4.octets()[0] >= 240
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            let is_link_local = (s[0] & 0xffc0) == 0xfe80;
            let is_nat64 = s[0] == 0x0064 && s[1] == 0xff9b;
            v6.is_unspecified() || v6.is_multicast() || is_link_local || is_nat64
        }
    }
}

/// Validates a `NodeEndpoint` URL before persisting it into `known_nodes` (blocks SSRF to cloud
/// metadata endpoints including decimal/octal IPv4 obfuscation, non-http(s) schemes, embedded
/// credentials, and malformed hosts).
pub fn validate_node_endpoint(ep: &NodeEndpoint) -> Result<(), DaemonError> {
    if let Some(raw_url) = ep.api_url.as_deref() {
        let parsed = reqwest::Url::parse(raw_url.trim())
            .map_err(|_| DaemonError::InvalidState("malformed node api_url".into()))?;
        if parsed.scheme() != "https" && parsed.scheme() != "http" {
            return Err(DaemonError::InvalidState(
                "node api_url must use https:// or http://".into(),
            ));
        }
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(DaemonError::InvalidState(
                "node api_url must not contain credentials".into(),
            ));
        }
        let host = extract_url_host(raw_url)
            .ok_or_else(|| DaemonError::InvalidState("malformed node api_url host".into()))?;
        if host.is_empty() || is_metadata_or_link_local_host(&host) {
            return Err(DaemonError::InvalidState(
                "node api_url points to a disallowed link-local/metadata address".into(),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune_proto::{NodeId, PublicKeyBytes};

    fn ep(url: &str) -> NodeEndpoint {
        NodeEndpoint {
            node_id: NodeId(PublicKeyBytes([0x11; 32])),
            relay_url: None,
            api_url: Some(url.into()),
            direct_addrs: vec![],
        }
    }

    #[test]
    fn net_guard_blocks_obfuscated_metadata_nat64_and_userinfo_ssrf() {
        // Canonical & decimal-obfuscated AWS/GCP metadata (2852039166 == 169.254.169.254)
        assert!(validate_node_endpoint(&ep("http://169.254.169.254/latest")).is_err());
        assert!(validate_node_endpoint(&ep("http://2852039166:8445")).is_err());
        assert!(validate_node_endpoint(&ep("http://[64:ff9b::169.254.169.254]:8445")).is_err());
        assert!(validate_node_endpoint(&ep("https://user:pass@node.example:8445")).is_err());
        assert!(validate_node_endpoint(&ep("javascript:alert(1)")).is_err());
        // Hex-obfuscated loopback detected accurately
        assert!(is_loopback_node(&ep("http://0x7f000001:8445")));
        assert!(is_loopback_node(&ep("http://[::ffff:127.0.0.1]:8445")));
        // Valid HTTPS public node allowed
        assert!(validate_node_endpoint(&ep("https://77.239.127.114:8445")).is_ok());
    }
}
