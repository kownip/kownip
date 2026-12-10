//! Which addresses moss may connect to for an address someone else gave,
//! and the host name lookup those checks run on. The indexer client and the
//! sign-in provider client share it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// Whether `ip` is on the local network or otherwise not a public host:
/// moss refuses it for addresses someone else gave (an indexer's links, a
/// sign-in provider's discovery) unless the admin chose it.
///
/// IPv4: loopback, unspecified (`0.0.0.0/8`), private (RFC 1918), link-local
/// (`169.254/16` with the cloud metadata address), shared CGNAT
/// (`100.64/10`), IETF protocol assignments (`192.0.0.0/24`), benchmarking
/// (`198.18/15`), reserved `240/4` with broadcast, and multicast.
///
/// IPv6: loopback, unspecified, unique local (`fc00::/7`), link-local
/// (`fe80::/10`), old site-local (`fec0::/10`), multicast, documentation
/// (`2001:db8::/32`) and local-use NAT64 (`64:ff9b:1::/48`, whose prefix
/// length the operator picks, so it is refused whole). Forms that carry an
/// IPv4 address are judged by that address: mapped (`::ffff:a.b.c.d`),
/// translated (`::ffff:0:a.b.c.d`), compatible (`::a.b.c.d`), NAT64
/// (`64:ff9b::/96`), 6to4 (`2002::/16`) and Teredo (`2001::/32`, the
/// server and the client address).
pub fn is_refused(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4_refused(v4),
        IpAddr::V6(v6) => v6_refused(v6),
    }
}

fn v4_refused(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (b & 0xc0) == 64)
        || (a == 192 && b == 0 && c == 0)
        || (a == 198 && (b & 0xfe) == 18)
}

fn v6_refused(ip: Ipv6Addr) -> bool {
    let embedded = embedded_v4(ip);
    if !embedded.is_empty() {
        return embedded.into_iter().any(v4_refused);
    }
    let s = ip.segments();
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (s[0] & 0xfe00) == 0xfc00
        || (s[0] & 0xffc0) == 0xfe80
        || (s[0] & 0xffc0) == 0xfec0
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] == 0x64 && s[1] == 0xff9b && s[2] == 1)
}

fn v4_of(high: u16, low: u16) -> Ipv4Addr {
    Ipv4Addr::new((high >> 8) as u8, high as u8, (low >> 8) as u8, low as u8)
}

/// The IPv4 addresses an IPv6 address stands for, when it is one of the
/// forms that reach an IPv4 host; empty otherwise.
pub fn embedded_v4(ip: Ipv6Addr) -> Vec<Ipv4Addr> {
    let s = ip.segments();
    let last = v4_of(s[6], s[7]);
    match s {
        // Mapped `::ffff:a.b.c.d`.
        [0, 0, 0, 0, 0, 0xffff, _, _] => vec![last],
        // Translated `::ffff:0:a.b.c.d` (SIIT).
        [0, 0, 0, 0, 0xffff, 0, _, _] => vec![last],
        // Compatible `::a.b.c.d` (deprecated); `::` and `::1` are not.
        [0, 0, 0, 0, 0, 0, hi, lo] if !(hi == 0 && lo <= 1) => vec![last],
        // NAT64, the well-known prefix (RFC 6052).
        [0x64, 0xff9b, 0, 0, 0, 0, _, _] => vec![last],
        // 6to4: `2002:aabb:ccdd::/48`.
        [0x2002, hi, lo, ..] => vec![v4_of(hi, lo)],
        // Teredo: the server in bits 32..64, the client inverted at the end.
        [0x2001, 0, hi, lo, ..] => vec![v4_of(hi, lo), v4_of(!s[6], !s[7])],
        _ => Vec::new(),
    }
}

/// Looks up the addresses of a host name.
#[async_trait::async_trait]
pub trait Lookup: Send + Sync {
    /// The addresses of `host`.
    async fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>>;
}

/// The system resolver.
pub struct SystemLookup;

#[async_trait::async_trait]
impl Lookup for SystemLookup {
    async fn lookup(&self, host: &str) -> std::io::Result<Vec<IpAddr>> {
        Ok(tokio::net::lookup_host((host, 0))
            .await?
            .map(|a| a.ip())
            .collect())
    }
}
