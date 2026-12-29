use std::net::{IpAddr, ToSocketAddrs};

use url::Url;

use crate::{MidasError, Result};

/// Validate that a URL is safe to fetch (prevents SSRF to loopback, private networks,
/// link-local/cloud metadata, and non-HTTP(S) schemes).
pub fn validate_external_url(raw: &str) -> Result<Url> {
    let url =
        Url::parse(raw).map_err(|e| MidasError::Security(format!("invalid URL '{raw}': {e}")))?;

    match url.scheme() {
        "https" | "http" => {}
        other => {
            return Err(MidasError::Security(format!(
                "disallowed URL scheme '{other}'"
            )));
        }
    }

    let host = url
        .host_str()
        .ok_or_else(|| MidasError::Security("URL is missing host".to_string()))?;

    let lower_host = host.to_ascii_lowercase();
    if lower_host == "localhost"
        || lower_host.ends_with(".localhost")
        || lower_host.ends_with(".local")
        || lower_host.ends_with(".internal")
    {
        return Err(MidasError::Security(format!(
            "disallowed internal hostname '{host}'"
        )));
    }

    // Check literal IP hosts directly.
    if let Ok(ip) = host.parse::<IpAddr>()
        && is_blocked_ip(ip)
    {
        return Err(MidasError::Security(format!(
            "disallowed IP address '{ip}'"
        )));
    }

    Ok(url)
}

/// Resolve host via DNS and verify every resolved address is public (DNS-pinning helper).
pub fn resolve_and_pin_public_ips(url: &Url) -> Result<Vec<IpAddr>> {
    let host = url
        .host_str()
        .ok_or_else(|| MidasError::Security("URL is missing host".to_string()))?;
    let port = url.port_or_known_default().unwrap_or(443);

    let addrs = (host, port)
        .to_socket_addrs()
        .map_err(|e| MidasError::Security(format!("DNS resolution failed for '{host}': {e}")))?;

    let mut public_ips = Vec::new();
    for addr in addrs {
        let ip = addr.ip();
        if is_blocked_ip(ip) {
            return Err(MidasError::Security(format!(
                "DNS resolved '{host}' to blocked IP '{ip}'"
            )));
        }
        public_ips.push(ip);
    }

    if public_ips.is_empty() {
        return Err(MidasError::Security(format!(
            "DNS returned no addresses for '{host}'"
        )));
    }

    Ok(public_ips)
}

/// Returns `true` if `ip` is loopback, private, link-local, multicast, unspecified,
/// documentation, or carrier-grade NAT.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_broadcast()
                || v4.is_multicast()
                || v4.is_unspecified()
                || v4.is_documentation()
                // CGNAT 100.64.0.0/10
                || (v4.octets()[0] == 100 && (v4.octets()[1] & 0b1100_0000) == 64)
        }
        IpAddr::V6(v6) => {
            if let Some(mapped) = v6.to_ipv4_mapped() {
                return is_blocked_ip(IpAddr::V4(mapped));
            }
            v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || v6.is_unique_local()
                || v6.is_unicast_link_local()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_internal_and_non_http_urls() {
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("http://localhost:8000/api").is_err());
        assert!(validate_external_url("http://127.0.0.1:8001").is_err());
        assert!(validate_external_url("http://169.254.169.254/latest/meta-data").is_err());
        assert!(validate_external_url("http://10.0.0.5/secret").is_err());
        assert!(validate_external_url("http://192.168.1.1/").is_err());
        assert!(validate_external_url("https://api.frankfurter.app/latest").is_ok());
    }
}
