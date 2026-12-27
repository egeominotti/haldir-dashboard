//! The part of a plan that puts nodes in a mesh or takes them out. Everything a node needs besides
//! its keys is in its configuration, so the person sees each line that changes.

use std::net::IpAddr;

use serde::Deserialize;
use serde_json::{Value as Json, json};

use super::form::{self, Values};
use super::plan::{Problem, Step, sentence};
use super::settings::Settings;
use crate::config::Host;
use crate::keys::{Keys, Member};

/// Settings that exist only because a node is in a mesh.
const MESH: [&str; 11] = [
    "http.peer_listen_addr",
    "http.peer_allowed_cidrs",
    "http.peer_tls_cert_path",
    "http.peer_tls_key_path",
    "http.peer_tls_client_ca_path",
    "http.peer_ml_dsa_verify_keys",
    "enforce.peer_urls",
    "enforce.peer_secret_env",
    "enforce.peer_ca_cert_path",
    "enforce.peer_client_cert_path",
    "enforce.peer_client_key_path",
];
const REVOKED: &str = "http.peer_tls_revoked_serials";

/// How a peer is written in the address of another: a number or a name.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct PeerHost(pub String);

impl TryFrom<String> for PeerHost {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        match text.parse::<IpAddr>() {
            Ok(ip) => Ok(Self(ip.to_string())),
            Err(_) => Host::parse(&text).map(|host| Self(host.as_str().to_owned())),
        }
    }
}

/// Keys that a node gets before its new configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Join {
    /// A directory of its own, so the files of an older mesh are never overwritten.
    pub dir: String,
    /// Next to the database, where Haldir looks for it.
    pub shared: String,
}

fn url(address: IpAddr, port: u16) -> String {
    format!("https://{}/_haldir/ingest/peer-sync", std::net::SocketAddr::new(address, port))
}

fn net(address: IpAddr) -> String {
    format!("{address}/{}", if address.is_ipv4() { 32 } else { 128 })
}

fn texts(values: &Values, name: &str) -> Vec<String> {
    let list = values.get(name).and_then(Json::as_array).into_iter().flatten();
    list.filter_map(Json::as_str).map(str::to_owned).collect()
}

fn leads_to(url: &str, addresses: &[IpAddr]) -> bool {
    crate::source::peers::host(url).parse().is_ok_and(|ip| addresses.contains(&ip))
}

fn is_member(values: &Values) -> bool {
    values.contains_key("http.peer_listen_addr") || !texts(values, "enforce.peer_urls").is_empty()
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

impl Step {
    pub(super) async fn link(
        &mut self,
        settings: &Settings,
        members: &[Member],
        port: u16,
        keys: Option<&Keys>,
    ) -> Result<(), Problem> {
        let keys = keys.ok_or("A demo has no mesh.")?;
        keys.tool().await.map_err(sentence)?;
        let me = members.iter().find(|m| m.node.as_str() == self.node);
        let me = me.ok_or("It is not one of the nodes to link.")?;
        let values = form::values(&settings.text)?;
        let mut changes = Values::new();
        let mut urls = texts(&values, "enforce.peer_urls");
        let mut nets = texts(&values, "http.peer_allowed_cidrs");
        let mut met = Vec::new();
        for other in members.iter().filter(|m| m.node != me.node) {
            let mut old = keys.addresses(other.node.as_str());
            old.retain(|ip| members.iter().all(|m| m.address != *ip));
            let knew = urls.len();
            // Where it calls from may still be the old one, and its certificate decides anyway.
            urls.retain(|url| !leads_to(url, &old));
            let moved = urls.len() < knew;
            if moved {
                self.says(format!("From now on it looks for {} at {}.", other.node.as_str(), other.address));
            }
            if !urls.contains(&url(other.address, port)) {
                urls.push(url(other.address, port));
                if !moved {
                    met.push(other.node.as_str());
                }
            }
            if !nets.contains(&net(other.address)) {
                nets.push(net(other.address));
            }
        }
        let enters = !is_member(&values);
        let mut renews = false;
        if !enters {
            let file = |name: &str| values.get(name).and_then(Json::as_str).unwrap_or_default();
            let authority = self.source.read_file(file("http.peer_tls_client_ca_path")).await;
            let authority = authority.map_err(sentence)?;
            if keys.authority().is_none_or(|ours| ours.trim() != authority.trim()) {
                return Err("It is in a mesh that was not made from this computer. Take it out first.".into());
            }
            let certificate = self.source.read_file(file("http.peer_tls_cert_path")).await;
            renews = !keys.is_current(me, &certificate.map_err(sentence)?);
        }
        if enters || renews {
            let (config, data) = self.source.places(&settings.text)?;
            let id = crate::session::random_hex().map_err(|_| "This computer cannot make random numbers.")?;
            let dir = format!("{}/peer-pki/{}", parent(&config), id.get(..8).unwrap_or_default());
            for (name, file) in [
                ("http.peer_tls_cert_path", "node.crt"),
                ("http.peer_tls_key_path", "node.key"),
                ("http.peer_tls_client_ca_path", "peer-ca.crt"),
                ("enforce.peer_client_cert_path", "node.crt"),
                ("enforce.peer_client_key_path", "node.key"),
                ("enforce.peer_ca_cert_path", "peer-ca.crt"),
            ] {
                changes.insert(name.into(), json!(format!("{dir}/{file}")));
            }
            self.join = Some(Join { dir, shared: format!("{data}/haldir-peer.key") });
        }
        if renews {
            self.says(format!(
                "It gets a new certificate, made on this computer for {}: the others refuse one for another address.",
                me.address
            ));
        }
        if enters {
            let any = if me.address.is_ipv4() { "0.0.0.0".to_owned() } else { "[::]".to_owned() };
            changes.insert("http.peer_listen_addr".into(), json!(format!("{any}:{port}")));
            changes.insert("enforce.peer_secret_env".into(), json!("HALDIR_PEER_SECRET"));
            self.says("It gets a certificate of its own, made on this computer. The authority that signs it stays here.");
            self.warns(format!(
                "The others must reach {} on TCP port {port}. If a firewall is in front of it, open that port to them only.",
                me.address
            ));
        }
        if !met.is_empty() {
            self.says(format!("From now on it shares its blocks with {}, and takes theirs.", met.join(", ")));
        }
        let mut revoked = texts(&values, REVOKED);
        for serial in keys.retired() {
            if !revoked.iter().any(|s| s.eq_ignore_ascii_case(&serial)) {
                revoked.push(serial);
            }
        }
        if !revoked.is_empty() {
            changes.insert(REVOKED.into(), json!(revoked));
        }
        changes.insert("enforce.peer_urls".into(), json!(urls));
        changes.insert("http.peer_allowed_cidrs".into(), json!(nets));
        let new = form::set(&settings.text, &changes)?;
        self.edit(settings, new).await
    }

    /// `node` leaves. On that node everything about the mesh goes away; the others forget it and no
    /// longer accept its certificate.
    pub(super) async fn unlink(
        &mut self,
        settings: &Settings,
        node: &PeerHost,
        address: &PeerHost,
        keys: Option<&Keys>,
    ) -> Result<(), Problem> {
        let values = form::values(&settings.text)?;
        if !is_member(&values) {
            return Err("It is not in a mesh.".into());
        }
        let known = keys.map(|keys| (keys, keys.name(&node.0, &address.0)));
        let mut old = Vec::from_iter(address.0.parse::<IpAddr>().ok());
        old.extend(known.iter().flat_map(|(keys, name)| keys.addresses(name)));
        let mut left = texts(&values, "enforce.peer_urls");
        let mut nets = texts(&values, "http.peer_allowed_cidrs");
        left.retain(|url| crate::source::peers::host(url) != address.0 && !leads_to(url, &old));
        nets.retain(|allowed| !old.iter().any(|ip| *allowed == net(*ip)));
        let mut changes = Values::new();
        if node.0 == self.node || left.is_empty() {
            changes.extend(MESH.iter().map(|name| ((*name).to_owned(), Json::Null)));
            self.says(if node.0 == self.node {
                "It leaves the mesh: it no longer sends its blocks to the others, nor takes theirs."
            } else {
                "It was linked only with that node, so it goes back to working alone."
            });
            self.says("Blocks that are already here stay until they end.");
        } else {
            if left.len() == texts(&values, "enforce.peer_urls").len() {
                return Err(format!("It is not linked with {}.", node.0));
            }
            changes.insert("enforce.peer_urls".into(), json!(left));
            // An empty list would let everybody in.
            if !nets.is_empty() {
                changes.insert("http.peer_allowed_cidrs".into(), json!(nets));
            }
            self.says(format!("It forgets {} and shares nothing with it any more.", node.0));
            let serials = match known {
                Some((keys, name)) => keys.serials(&name).await.map_err(sentence)?,
                None => None,
            };
            match serials {
                Some(serials) => {
                    let mut revoked = texts(&values, REVOKED);
                    for serial in serials {
                        if !revoked.iter().any(|s| s.eq_ignore_ascii_case(&serial)) {
                            revoked.push(serial);
                        }
                    }
                    changes.insert(REVOKED.into(), json!(revoked));
                    self.says("The certificate of that node is refused from now on.");
                }
                None => self.warns(
                    "The serial number of its certificate is not known here, so the certificate is not refused. \
                     If someone else controls that server, make a new mesh.",
                ),
            }
        }
        let new = form::set(&settings.text, &changes)?;
        self.edit(settings, new).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_written_as_haldir_wants_them() {
        let v6: IpAddr = "2001:db8::1".parse().unwrap();
        assert_eq!(url(v6, 9092), "https://[2001:db8::1]:9092/_haldir/ingest/peer-sync");
        assert_eq!(
            (net(v6), net("192.0.2.1".parse().unwrap())),
            ("2001:db8::1/128".into(), "192.0.2.1/32".into())
        );
        assert!(leads_to(&url(v6, 9093), &[v6]) && !leads_to("https://b.example/", &[v6]));
        assert!(PeerHost::try_from("a b".to_owned()).is_err());
        assert_eq!(PeerHost::try_from("2001:DB8::1".to_owned()).unwrap().0, "2001:db8::1");
    }
}
