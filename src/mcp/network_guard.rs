use std::net::IpAddr;

use url::{Host, Url};

use crate::errors::AppError;

/// Network target guard policy enforced on MCP-initiated HTTP requests and every redirect hop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NetworkGuardPolicy {
    pub allow_private_networks: bool,
}

impl NetworkGuardPolicy {
    pub fn new(allow_private_networks: bool) -> Self {
        Self {
            allow_private_networks,
        }
    }
}

/// Returns `true` if `ip` belongs to loopback, private, link-local, cloud metadata, CGNAT,
/// reserved, unspecified, broadcast, or multicast ranges.
pub fn is_private_or_restricted_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let octets = v4.octets();
            let is_cgnat = octets[0] == 100 && (octets[1] & 0xc0) == 64;
            let is_ietf_protocol = octets[0] == 192 && octets[1] == 0 && octets[2] == 0;
            let is_test_net_1 = octets[0] == 192 && octets[1] == 0 && octets[2] == 2;
            let is_benchmark = octets[0] == 198 && (octets[1] == 18 || octets[1] == 19);
            let is_test_net_2 = octets[0] == 198 && octets[1] == 51 && octets[2] == 100;
            let is_test_net_3 = octets[0] == 203 && octets[1] == 0 && octets[2] == 113;
            let is_reserved = octets[0] >= 240;

            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || v4.is_unspecified()
                || v4.is_broadcast()
                || v4.is_multicast()
                || is_cgnat
                || is_ietf_protocol
                || is_test_net_1
                || is_benchmark
                || is_test_net_2
                || is_test_net_3
                || is_reserved
        }
        IpAddr::V6(v6) => {
            if let Some(mapped_v4) = v6.to_ipv4_mapped() {
                return is_private_or_restricted_ip(IpAddr::V4(mapped_v4));
            }
            let seg0 = v6.segments()[0];
            let is_ula = (seg0 & 0xfe00) == 0xfc00;
            let is_link_local = (seg0 & 0xffc0) == 0xfe80;

            v6.is_loopback() || v6.is_unspecified() || v6.is_multicast() || is_ula || is_link_local
        }
    }
}

/// Returns `true` if `host` refers to localhost or internal/cloud metadata domains.
pub fn is_restricted_hostname(host: &str) -> bool {
    let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
    normalized == "localhost"
        || normalized.ends_with(".localhost")
        || normalized == "metadata"
        || normalized == "metadata.google.internal"
        || normalized.ends_with(".local")
        || normalized.ends_with(".internal")
}

/// Validate a target URL (initial or redirect hop) against MCP network policy.
pub async fn validate_url_target(url: &Url, policy: &NetworkGuardPolicy) -> Result<(), AppError> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(AppError::InvalidUrl(format!(
            "unsupported URL scheme '{}' (expected http or https)",
            url.scheme()
        )));
    }

    if policy.allow_private_networks {
        return Ok(());
    }

    let Some(host) = url.host() else {
        return Err(AppError::InvalidUrl("URL is missing a host".to_string()));
    };

    let host_display = match host {
        Host::Ipv4(v4) => {
            if is_private_or_restricted_ip(IpAddr::V4(v4)) {
                return Err(blocked_error(&v4.to_string()));
            }
            return Ok(());
        }
        Host::Ipv6(v6) => {
            if is_private_or_restricted_ip(IpAddr::V6(v6)) {
                return Err(blocked_error(&v6.to_string()));
            }
            return Ok(());
        }
        Host::Domain(domain) => {
            if is_restricted_hostname(domain) {
                return Err(blocked_error(domain));
            }
            if let Ok(ip) = domain.parse::<IpAddr>() {
                if is_private_or_restricted_ip(ip) {
                    return Err(blocked_error(domain));
                }
                return Ok(());
            }
            domain.to_string()
        }
    };

    let port = url.port_or_known_default().unwrap_or(80);
    if let Ok(addrs) = tokio::net::lookup_host((host_display.as_str(), port)).await {
        for addr in addrs {
            if is_private_or_restricted_ip(addr.ip()) {
                return Err(blocked_error(&host_display));
            }
        }
    }

    Ok(())
}

fn blocked_error(host: &str) -> AppError {
    AppError::PolicyBlocked(format!(
        "Target host '{host}' resolves to a private, loopback, link-local, or metadata address and is blocked by MCP network policy. Enable 'Allow localhost & private network targets' in Settings -> Integrations -> MCP if intended."
    ))
}
