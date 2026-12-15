use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use tokio::net::lookup_host;

pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_blocked_v4(v4),
        IpAddr::V6(v6) => is_blocked_v6(v6),
    }
}

fn is_blocked_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        // CGNAT 100.64.0.0/10
        || (ip.octets()[0] == 100 && (ip.octets()[1] & 0b1100_0000) == 64)
}

fn is_blocked_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_blocked_v4(v4);
    }
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        // Unique local fc00::/7
        || (ip.segments()[0] & 0xfe00) == 0xfc00
        // Link-local fe80::/10
        || (ip.segments()[0] & 0xffc0) == 0xfe80
}

pub fn validate_hostname(host: &str) -> Result<String, String> {
    let trimmed = host.trim().trim_end_matches('.').to_lowercase();
    if trimmed.is_empty() || trimmed.len() > 253 {
        return Err("Invalid hostname length".to_string());
    }
    if trimmed == "localhost"
        || trimmed.ends_with(".localhost")
        || trimmed.ends_with(".local")
        || trimmed.ends_with(".internal")
    {
        return Err("Local/internal hostnames are not allowed".to_string());
    }
    if !trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == ':')
    {
        return Err("Hostname contains invalid characters".to_string());
    }
    Ok(trimmed)
}

pub async fn resolve_public_ips(host: &str, port: u16) -> Result<Vec<IpAddr>, String> {
    let clean = validate_hostname(host)?;
    let addrs = lookup_host((clean.as_str(), port))
        .await
        .map_err(|e| format!("DNS resolution failed: {e}"))?;

    let mut ips = Vec::new();
    for addr in addrs {
        let ip = addr.ip();
        if is_blocked_ip(ip) {
            return Err(format!("Blocked private/internal IP address: {ip}"));
        }
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    if ips.is_empty() {
        return Err("No DNS records found".to_string());
    }
    Ok(ips)
}
