//! Invented visitors: what they ask for, and the rhythm they ask it with.

use std::sync::Arc;

use super::{CANARIES, DAY_MS, NODES, Spec};
use crate::model::{Layer, ThreatEvent, Verdict};

type Attack = (Layer, &'static str, Option<&'static str>);
const SCANNER: [Attack; 7] = [
    (Layer::Exploit, "webshell_probe", Some("/shell.php")),
    (Layer::Waf, "script_probe_flood", Some("/wp-content/x.php")),
    (Layer::Waf, "not_found_probe_flood", Some("/old/backup.zip")),
    (Layer::Exploit, "path_traversal_lfi", Some("/../../etc/passwd")),
    (Layer::Waf, "syntactic_sqli", Some("/search")),
    (Layer::Exploit, "log4shell_jndi", None),
    (Layer::Waf, "syntactic_xss", Some("/comments")),
];
const AGENT: [Attack; 6] = [
    (Layer::Canary, "semantic_nonce", None),
    (Layer::Canary, "route", None),
    (Layer::ApiDecoy, "internal_api_decoy", Some("/internal/config")),
    (Layer::Canary, "mcp_bait_tool", None),
    (Layer::Canary, "aws_access_key", None),
    (Layer::Waf, "syntactic_nosqli", Some("/api/v1/users")),
];
const HUMAN: [Attack; 5] = [
    (Layer::Ssh, "ssh_pub_key", None),
    (Layer::Ssh, "ssh_pivot", None),
    (Layer::Ssh, "sudo_enum", None),
    (Layer::Canary, "route", None),
    (Layer::DecoyService, "redis", None),
];

/// SplitMix64: small, seedable, good enough to invent traffic.
pub(super) struct Rng(pub(super) u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub(super) fn range(&mut self, low: u64, high: u64) -> u64 {
        low + self.next() % (high - low).max(1)
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        let len = u64::try_from(items.len()).unwrap_or(1).max(1);
        items.get(usize::try_from(self.next() % len).unwrap_or(0))
    }

    fn node(&mut self) -> &'static Spec {
        let mut left = self.range(0, NODES.iter().map(|n| n.weight).sum());
        for node in &NODES {
            if left < node.weight {
                return node;
            }
            left -= node.weight;
        }
        &NODES[0]
    }
}

pub(super) struct Visitor {
    ip: Arc<str>,
    class: &'static str,
    nodes: Vec<&'static Spec>,
    hits: u32,
    at: Option<&'static Spec>,
}

impl Visitor {
    /// `turn` keeps addresses apart, so two visitors never look like one.
    pub(super) fn new(rng: &mut Rng, turn: u64) -> Self {
        let class = match rng.range(0, 10) {
            0..=4 => "scanner",
            5..=8 => "ai_agent",
            _ => "human_attacker",
        };
        let host = 1 + turn * 89 % 254;
        let ip = match turn % 8 {
            0 => format!("2001:db8:{:x}::{:x}", rng.range(1, 0xffff), rng.range(1, 0xff)),
            1..=4 => format!("203.0.113.{host}"),
            _ => format!("198.51.100.{host}"),
        };
        let mut nodes = vec![rng.node()];
        while rng.range(0, 10) < 3 {
            let other = rng.node();
            if !nodes.iter().any(|n| n.id == other.id) {
                nodes.push(other);
            }
        }
        Self { ip: Arc::from(ip), class, nodes, hits: 0, at: None }
    }

    /// Pause before the next request: steady for scanners, bursts and thinking time for
    /// AI agents, irregular for people.
    pub(super) fn gap(&self, rng: &mut Rng) -> u64 {
        match self.class {
            "scanner" => rng.range(70, 190),
            "ai_agent" if !self.hits.is_multiple_of(3) => rng.range(40, 200),
            "ai_agent" => rng.range(1_800, 9_000),
            _ => rng.range(8_000, 190_000),
        }
    }

    pub(super) fn event(&mut self, rng: &mut Rng, ts: u64) -> Option<ThreatEvent> {
        self.hits += 1;
        let attacks: &[Attack] = match self.class {
            "scanner" => &SCANNER,
            "ai_agent" => &AGENT,
            _ => &HUMAN,
        };
        // The better of two draws, so some attacks are common and some rare.
        let (first, second) = (rng.range(0, attacks.len() as u64), rng.range(0, attacks.len() as u64));
        let (layer, kind, path) = *attacks.get(usize::try_from(first.min(second)).unwrap_or(0))?;
        // Attackers stay on a node for a while before moving to the next.
        let node = match self.at {
            Some(node) if rng.range(0, 14) > 0 => node,
            _ => *rng.pick(&self.nodes)?,
        };
        self.at = Some(node);
        let verdict = match () {
            () if node.shadow => Verdict::Seen,
            () if self.hits > 12 && rng.range(0, 4) == 0 => Verdict::Dropped,
            () => Verdict::Trapped,
        };
        let known: Vec<&str> = CANARIES.iter().filter(|c| c.1 == kind).map(|c| c.0).collect();
        let canary = rng.pick(&known).map(|id| Arc::from(*id));
        Some(ThreatEvent {
            id: 0,
            ts,
            node: Arc::from(node.id),
            verdict,
            ip: Some(Arc::clone(&self.ip)),
            actor: Arc::clone(&self.ip),
            class: Arc::from(self.class),
            layer,
            kind: Arc::from(kind),
            path: path.map(Arc::from),
            offense: Some(self.hits),
            canary,
            count: 1,
            method: None,
            clue: None,
        })
    }
}

/// A day of visits, with a busy spell so the charts have something to say.
pub(super) fn history(rng: &mut Rng, now: u64) -> Vec<ThreatEvent> {
    let start = now - DAY_MS;
    let mut events = Vec::new();
    for visit in 0..190 {
        let mut visitor = Visitor::new(rng, visit);
        let mut ts = match visit % 8 {
            0 | 1 => start + DAY_MS * 62 / 100 + rng.range(0, DAY_MS * 9 / 100),
            2 | 3 => now - rng.range(0, 2_700_000),
            _ => start + rng.range(0, DAY_MS),
        };
        for _ in 0..rng.range(6, 95) {
            ts += visitor.gap(rng);
            if ts >= now - 45_000 {
                break;
            }
            events.extend(visitor.event(rng, ts));
        }
    }
    events
}
