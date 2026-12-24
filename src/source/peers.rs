//! Names for the peers of a node. Haldir knows them by address; the map draws a line only
//! between nodes that are really linked, so an address has to become the name used here.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use serde::Deserialize;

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

    /// One name per configured address: the node here, or the host when it is not one of them.
    pub fn names(&self, urls: &[String], known: &HashMap<String, String>) -> Vec<String> {
        let names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let name = |url: &String| {
            let node = known.get(url).and_then(|id| names.get(id));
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
        self.peers.into_iter().filter_map(|p| Some((p.peer_url, p.node_id?)))
    }
}

/// `https://[2001:db8::1]:9092/path` to `2001:db8::1`
fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?']).next().unwrap_or(rest);
    match authority.strip_prefix('[').and_then(|a| a.split_once(']')) {
        Some((v6, _)) => v6,
        None => authority.split(':').next().unwrap_or(authority),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let borea = r#"{"peer_url":"https://203.0.113.7:9092/x","node_id":"b1"}"#;
        let silent = r#"{"peer_url":"https://far.example/x","node_id":null}"#;
        let aurora = status("a1", &format!("{borea},{silent}"));
        mesh.introduce("aurora", &aurora);
        let known: HashMap<_, _> = aurora.identified().collect();
        assert_eq!(mesh.names(&urls, &known), ["2001:db8::1", "203.0.113.7", "far.example"]);
        mesh.introduce("borea", &status("b1", ""));
        assert_eq!(mesh.names(&urls, &known), ["2001:db8::1", "borea", "far.example"]);
    }
}
