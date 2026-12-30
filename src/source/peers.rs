//! Names for the peers of a node. Haldir knows them by address; the map draws a line only
//! between nodes that are really linked, so an address has to become the name used here.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use serde::Deserialize;

use super::bans::place;
use crate::actions::target::Target;
use crate::parse::clean;

/// Haldir's own identifier of each node, and its name in the dashboard.
#[derive(Default)]
pub struct Mesh(Mutex<HashMap<String, String>>);

/// The part of `haldir peer status --json` that identifies nodes.
#[derive(Debug, Default, Deserialize)]
pub struct PeerStatus {
    local_node_id: String,
    #[serde(default)]
    peers: Vec<Peer>,
}

#[derive(Debug, Deserialize)]
struct Peer {
    peer_url: String,
    /// Missing while the peer does not answer.
    node_id: Option<String>,
}

impl Mesh {
    pub fn introduce(&self, name: &str, status: &PeerStatus) {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        names.insert(status.local_node_id.clone(), name.to_owned());
    }

    pub fn forget(&self, name: &str) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).retain(|_, known| known != name);
    }

    /// One name per configured address: the node here, or the host when it is not one of them.
    pub fn names(&self, urls: &[String], known: &HashMap<String, String>) -> Vec<String> {
        let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let name = |url: &String| {
            let node = known.get(base(url)).and_then(|id| names.get(id));
            node.cloned().unwrap_or_else(|| clean(host(url), 253))
        };
        let mut out: Vec<String> = urls.iter().map(name).collect();
        out.sort();
        out.dedup();
        out
    }
}

impl PeerStatus {
    pub fn identified(self) -> impl Iterator<Item = (String, String)> {
        self.peers.into_iter().filter_map(|p| Some((base(&p.peer_url).to_owned(), p.node_id?)))
    }
}

/// Without the path: a configuration has it and `haldir peer status` leaves it out.
pub fn base(url: &str) -> &str {
    let start = url.find("://").map_or(0, |at| at + 3);
    let end = url.get(start..).and_then(|rest| rest.find(['/', '?'])).map_or(url.len(), |at| start + at);
    url.get(..end).unwrap_or(url)
}

/// `https://[2001:db8::1]:9092/path` to `2001:db8::1`
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?']).next().unwrap_or(rest);
    match authority.strip_prefix('[').and_then(|a| a.split_once(']')) {
        Some((v6, _)) => v6,
        None => authority.split(':').next().unwrap_or(authority),
    }
}

/// The wider blocks a peer still has, which this node may know nothing of. Only from 0.3.15.
fn blocks_around(detail: &str) -> String {
    let named = detail.split_once("still blocked by the ban of ").map_or("", |(_, nets)| nets);
    let nets: Vec<_> = named.split(", ").take_while(|net| Target::parse(net).is_ok()).collect();
    nets.join(", ")
}

/// Why a peer did not do its part, in place of the words of the network library.
pub fn plain_reason(detail: &str) -> String {
    let lower = detail.to_ascii_lowercase();
    let has = |sign: &str| lower.contains(sign);
    let around = blocks_around(&lower);
    if let Some((_, places)) = lower.split_once("not lifted yet by ") {
        // It took the order. A service of its own did not.
        let names = places.split("; ").filter_map(|one| one.split(':').next());
        // A reason can have the same signs, so only a name that is known counts.
        let names: Vec<_> =
            names.map(|n| (n, place(n))).filter(|(n, name)| n != name).map(|(_, n)| n).collect();
        let who = if names.is_empty() { "something there".into() } else { names.join(", ") };
        let first = if around.is_empty() {
            "it lifted the block, but".into()
        } else {
            format!("the block of {around} there covers it too, and")
        };
        format!("{first} {who} there still has it")
    } else if !around.is_empty() {
        format!("the block of {around} there covers it too")
    } else if has("403") {
        "it refuses this node: its certificate was revoked, or its address is not allowed there".into()
    } else if has("401") || has("signature") {
        "it refused our signature: the shared key differs, or one of the clocks is wrong".into()
    } else if has("certificate") || has("tls") {
        "its certificate was not accepted".into()
    } else if has("timed out") || has("timeout") {
        "it did not answer in time".into()
    } else if has("transport") || has("sending request") || has("connect") {
        "it cannot be reached".into()
    } else if detail.trim().is_empty() {
        "it does not answer".into()
    } else {
        crate::parse::without_addresses(&crate::parse::clean(detail.trim_end_matches('.'), 160))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_of_a_peer_is_not_taken_for_the_peer() {
        let said = "HTTP 200, not lifted yet by cloudflare_waf_list: webhook returned HTTP 403: {a: b; c: d}; crowdsec_lapi: timed out";
        let told = plain_reason(said);
        assert_eq!(told, "it lifted the block, but Cloudflare, CrowdSec there still has it");
        assert!(plain_reason("HTTP 403").contains("refuses this node"));
        // From 0.3.15 a peer also names what is wider and counts what is inside.
        let both = "HTTP 200, still blocked by the ban of 2001:db8:403::/48, 203.0.113.0/24, not lifted yet by crowdsec_lapi: timed out, 2 ban(s) inside it still apply";
        assert_eq!(
            plain_reason(both),
            "the block of 2001:db8:403::/48, 203.0.113.0/24 there covers it too, and CrowdSec there still has it"
        );
        let wider = "HTTP 200, still blocked by the ban of 2001:db8:403::/48, 1 ban(s) inside it still apply";
        assert_eq!(plain_reason(wider), "the block of 2001:db8:403::/48 there covers it too");
        assert!(plain_reason("HTTP 401").contains("shared key"));
    }

    #[test]
    fn peers_are_called_by_their_name_here() {
        let mesh = Mesh::default();
        let status = |id: &str, peers: &str| -> PeerStatus {
            serde_json::from_str(&format!(
                "{{\"local_node_id\":\"{id}\",\"healthy\":true,\"peers\":[{peers}]}}"
            ))
            .unwrap()
        };
        let urls = ["https://203.0.113.7:9092/x", "https://[2001:db8::1]:9092/x", "https://far.example/x"]
            .map(String::from);
        let borea = r#"{"peer_url":"https://203.0.113.7:9092","node_id":"b1"}"#;
        let silent = r#"{"peer_url":"https://far.example/x","node_id":null}"#;
        let aurora = status("a1", &format!("{borea},{silent}"));
        mesh.introduce("aurora", &aurora);
        let known: HashMap<_, _> = aurora.identified().collect();
        assert_eq!(mesh.names(&urls, &known), ["2001:db8::1", "203.0.113.7", "far.example"]);
        mesh.introduce("borea", &status("b1", ""));
        assert_eq!(mesh.names(&urls, &known), ["2001:db8::1", "borea", "far.example"]);
    }
}
