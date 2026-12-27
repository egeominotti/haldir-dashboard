//! An address or a network, in the one form Haldir uses for it.

use std::fmt;
use std::net::{IpAddr, Ipv6Addr};

use ipnet::{IpNet, Ipv4Net, Ipv6Net};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Target(IpNet);

impl Target {
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let net = match text.parse::<IpAddr>() {
            // `::ffff:192.0.2.1` is the same visitor as `192.0.2.1`.
            Ok(ip) => IpNet::from(ip.to_canonical()),
            Err(_) => {
                let net = text.parse::<IpNet>();
                net.map_err(|_| "Write an address like 192.0.2.1 or a network like 192.0.2.0/24.".to_owned())
                    .and_then(unmapped)?
            }
        };
        Ok(Self(net.trunc()))
    }

    /// The address, when it is only one.
    pub fn single(self) -> Option<IpAddr> {
        (self.0.prefix_len() == self.0.max_prefix_len()).then(|| self.0.network())
    }

    /// With the prefix, even for one address.
    pub const fn network(self) -> IpNet {
        self.0
    }

    pub fn covers(self, other: Self) -> bool {
        self.0.contains(&other.0)
    }

    /// Networks that hold a good part of a provider or of the internet.
    pub const fn is_wide(self) -> bool {
        match self.0 {
            IpNet::V4(net) => net.prefix_len() < 16,
            IpNet::V6(net) => net.prefix_len() < 40,
        }
    }

    /// Loopback and private ranges: usually a proxy, a health check or another own server.
    pub fn is_inside(self) -> bool {
        match self.0 {
            IpNet::V4(net) => {
                let ip = net.network();
                ip.is_loopback() || ip.is_private() || ip.is_link_local()
            }
            IpNet::V6(net) => {
                let ip = net.network();
                ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local()
            }
        }
    }
}

/// `::ffff:192.0.2.0/120` is `192.0.2.0/24` in other clothes. Haldir takes it for that, so every
/// check has to look at it that way too.
fn unmapped(net: IpNet) -> Result<IpNet, String> {
    let IpNet::V6(six) = net else { return Ok(net) };
    let whole = Ipv6Net::new_assert(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0, 0), 96);
    match six.trunc().addr().to_ipv4_mapped() {
        Some(ip) if six.prefix_len() >= 96 => {
            Ipv4Net::new(ip, six.prefix_len() - 96).map(IpNet::V4).map_err(|err| err.to_string())
        }
        _ if six.contains(&whole) => {
            Err("This network holds every IPv4 address too. Choose a smaller one.".into())
        }
        _ => Ok(net),
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.single() {
            Some(ip) => ip.fmt(f),
            None => self.0.fmt(f),
        }
    }
}

impl TryFrom<String> for Target {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text)
    }
}

impl From<Target> for String {
    fn from(target: Target) -> Self {
        target.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_form_for_every_way_to_write_it() {
        let text = |raw| Target::parse(raw).map(|t| t.to_string());
        assert_eq!(text(" 192.0.2.1 ").as_deref(), Ok("192.0.2.1"));
        assert_eq!(text("192.0.2.1/32").as_deref(), Ok("192.0.2.1"));
        assert_eq!(text("::ffff:192.0.2.1").as_deref(), Ok("192.0.2.1"));
        assert_eq!(text("192.0.2.77/24").as_deref(), Ok("192.0.2.0/24"));
        assert_eq!(text("2001:DB8::1").as_deref(), Ok("2001:db8::1"));
        // The same network in IPv6 clothes, and one that would hide all of IPv4.
        assert_eq!(text("::ffff:192.0.2.0/120").as_deref(), Ok("192.0.2.0/24"));
        assert_eq!(text("::ffff:192.0.2.1/128").as_deref(), Ok("192.0.2.1"));
        assert_eq!(text("::ffff:0:0/96").as_deref(), Ok("0.0.0.0/0"));
        assert!(text("::/0").is_err() && text("::ffff:0:0/90").is_err());
        assert_eq!(text("2001:db8::/32").as_deref(), Ok("2001:db8::/32"));
        for bad in ["", "example.com", "192.0.2.1; reboot", "192.0.2.1/33", "--config", "1.2.3"] {
            assert!(text(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn covering_and_size() {
        let t = |raw| Target::parse(raw).unwrap();
        assert!(t("192.0.2.0/24").covers(t("192.0.2.9")));
        assert!(!t("192.0.2.9").covers(t("192.0.2.0/24")));
        assert!(t("0.0.0.0/0").is_wide() && t("2001::/16").is_wide() && !t("192.0.2.0/24").is_wide());
        assert!(t("10.1.0.0/16").is_inside() && !t("192.0.2.0/24").is_inside());
    }
}
