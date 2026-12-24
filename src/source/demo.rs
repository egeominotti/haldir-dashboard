//! An invented fleet for `--demo`: deterministic, and labelled as a demo in the interface.
//! Attackers keep the rhythms Haldir tells apart: scanners, AI agents and people.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::{ReadCommand, SourceError};
use crate::model::{Ban, Layer, Link, ThreatEvent, Verdict, now_ms};
use crate::state::Fleet;

const DAY_MS: u64 = 86_400_000;
const SILENT: &str = "borea";

struct Spec {
    id: &'static str,
    shadow: bool,
    peers: &'static [&'static str],
    weight: u64,
    dead_letters: u64,
    allowed: Option<u64>,
}

const fn spec(
    id: &'static str,
    shadow: bool,
    peers: &'static [&'static str],
    weight: u64,
    dead_letters: u64,
    allowed: Option<u64>,
) -> Spec {
    Spec { id, shadow, peers, weight, dead_letters, allowed }
}

const NODES: [Spec; 7] = [
    spec("delta", false, &["aurora"], 26, 0, Some(1_182_310)),
    spec("aurora", false, &["borea", "delta"], 34, 0, Some(2_914_077)),
    spec("borea", false, &["aurora"], 12, 0, Some(640_118)),
    spec("cobalto", false, &[], 7, 0, None),
    spec("eco", true, &[], 15, 0, Some(3_390_442)),
    spec("faro", true, &[], 8, 3, Some(702_561)),
    spec("giada", true, &[], 2, 0, None),
];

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
const HUMAN: [Attack; 4] = [
    (Layer::Ssh, "ssh_pub_key", None),
    (Layer::Ssh, "lateral_movement", None),
    (Layer::Canary, "route", Some("/wp-admin/backup.sql")),
    (Layer::DecoyService, "redis", None),
];

/// SplitMix64: small, seedable, good enough to invent traffic.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, low: u64, high: u64) -> u64 {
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

struct Visitor {
    ip: Arc<str>,
    class: &'static str,
    nodes: Vec<&'static Spec>,
    hits: u32,
    at: Option<&'static Spec>,
}

impl Visitor {
    /// `turn` keeps addresses apart, so two visitors never look like one.
    fn new(rng: &mut Rng, turn: u64) -> Self {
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
    fn gap(&self, rng: &mut Rng) -> u64 {
        match self.class {
            "scanner" => rng.range(70, 190),
            "ai_agent" if !self.hits.is_multiple_of(3) => rng.range(40, 200),
            "ai_agent" => rng.range(1_800, 9_000),
            _ => rng.range(8_000, 190_000),
        }
    }

    fn event(&mut self, rng: &mut Rng, ts: u64) -> Option<ThreatEvent> {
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
        let canary = matches!(layer, Layer::Canary).then(|| {
            Arc::from(format!("{:016x}", (1 + rng.range(0, 5)).wrapping_mul(0x9E37_79B9_7F4A_7C15)))
        });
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
        })
    }
}

/// A day of visits, with a busy spell so the charts have something to say.
fn history(rng: &mut Rng, now: u64) -> Vec<ThreatEvent> {
    let start = now - DAY_MS;
    let mut events = Vec::new();
    for visit in 0..190 {
        let mut visitor = Visitor::new(rng, visit);
        let mut ts = match visit % 8 {
            0 | 1 => start + DAY_MS * 62 / 100 + rng.range(0, DAY_MS * 9 / 100),
            2 => now - rng.range(0, 3_600_000),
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

fn bans(rng: &mut Rng, node: &Spec, events: &[ThreatEvent], now: u64) -> Vec<Ban> {
    let mut out: Vec<Ban> = Vec::new();
    for e in events.iter().rev().filter(|e| &*e.node == node.id && e.verdict != Verdict::Seen) {
        if out.len() >= 48 {
            break;
        }
        if out.iter().all(|b| b.target != *e.actor) {
            let ttl = if e.verdict == Verdict::Dropped {
                rng.range(3_600_000, DAY_MS)
            } else {
                rng.range(120_000, 1_800_000)
            };
            out.push(Ban {
                node: Arc::from(node.id),
                kind: "ip".into(),
                target: e.actor.to_string(),
                verdict: e.verdict,
                expires: Some(now + ttl),
            });
        }
    }
    out
}

pub struct DemoNode(&'static Spec);

impl DemoNode {
    pub fn all() -> impl Iterator<Item = (&'static str, Self)> {
        NODES.iter().map(|spec| (spec.id, Self(spec)))
    }

    pub(super) fn query(&self, command: &ReadCommand) -> Result<String, SourceError> {
        let now = now_ms();
        if self.0.id == SILENT {
            return Err(SourceError::Unavailable(format!("{SILENT} is not answering.")));
        }
        let value = match command {
            ReadCommand::Report => json!({ "coordinated_campaigns": [], "timelines": [] }),
            ReadCommand::DeadLetters => json!([]),
            ReadCommand::Canaries => json!([
                { "id_hex": "bd12d31b102939d2", "kind": "route", "source": "http:route (/.env)", "status": "active", "created_at_ms": now - 9 * DAY_MS },
                { "id_hex": "8a50b285a981cfc3", "kind": "route", "source": "http:route (/wp-admin/backup.sql)", "status": "active", "created_at_ms": now - 9 * DAY_MS },
                { "id_hex": "e5d35ab27e00bd05", "kind": "aws_access_key", "source": "aws:iam", "status": "active", "created_at_ms": now - 9 * DAY_MS },
                { "id_hex": "41c09f7de2b8a613", "kind": "ssh_pub_key", "source": "ssh:pubkey", "status": "revoked", "created_at_ms": now - 30 * DAY_MS },
            ]),
            ReadCommand::Mesh => json!({
                "healthy": true, "local_version": "0.3.6", "local_cert_days_remaining": (!self.0.peers.is_empty()).then_some(3_412),
                "peers": self.0.peers.iter().map(|p| json!({
                    "peer_url": format!("https://{p}.example:9092/_haldir/ingest/peer-sync"), "reachable": *p != SILENT,
                    "latency_ms": (*p != SILENT).then_some(14), "peer_cert_days_remaining": (*p != SILENT).then_some(3_409),
                    "error": (*p == SILENT).then_some("connection timed out"),
                })).collect::<Vec<_>>(),
            }),
            ReadCommand::Doctor => json!({ "healthy": self.0.dead_letters == 0, "checks": [
                { "name": "config", "status": "ok", "detail": "valid" },
                { "name": "files", "status": "ok", "detail": "sensitive files are private" },
                { "name": "outbox", "status": if self.0.dead_letters > 0 { "warn" } else { "ok" }, "detail": format!("{} failed deliveries", self.0.dead_letters) },
            ] }),
            ReadCommand::Check { .. } => {
                return Err(SourceError::Unavailable(
                    "This is a demo. Connect a node to try a request against its rules.".into(),
                ));
            }
        };
        Ok(value.to_string())
    }
}

/// Fills the fleet with a day of invented history.
pub fn fill(fleet: &Fleet) {
    let now = now_ms();
    let mut rng = Rng(0x4841_4c44_4952);
    let events = history(&mut rng, now);
    for node in &NODES {
        let silent = node.id == SILENT;
        fleet.add_node(node.id);
        fleet.update_node(node.id, |n| {
            n.link = if silent { Link::Stale } else { Link::Live };
            n.error = silent.then(|| "The connection timed out. Trying again.".into());
            n.last_seen = Some(if silent { now - 45_000 } else { now });
            n.version = Some("0.3.6".into());
            n.mode = Some("forward_auth".into());
            n.shadow = Some(node.shadow);
            n.service_since = Some(now - (2 + node.weight / 3) * DAY_MS);
            n.landlock = Some(true);
            n.dead_letters = Some(node.dead_letters);
            n.allowed_total = node.allowed;
            n.live_events = true;
            n.peers = node.peers.iter().map(ToString::to_string).collect();
        });
        fleet.set_bans(node.id, bans(&mut rng, node, &events, now));
        fleet.load_history(
            node.id,
            Some(now - DAY_MS),
            events.iter().filter(|e| &*e.node == node.id).cloned().collect(),
        );
    }
}

/// Keeps new events coming until the process ends.
pub async fn run(fleet: Fleet) {
    let mut rng = Rng(now_ms());
    let mut turn = 400;
    let mut visitor = Visitor::new(&mut rng, turn);
    let mut left = 20;
    loop {
        // Real scanner speed would bury the reader, so the demo never goes below 0.4 s.
        let pause = visitor.gap(&mut rng).clamp(400, 4_000);
        tokio::time::sleep(Duration::from_millis(pause)).await;
        let now = now_ms();
        for node in NODES.iter().filter(|n| n.id != SILENT) {
            fleet.update_node(node.id, |n| n.last_seen = Some(now));
        }
        let event = visitor.event(&mut rng, now).filter(|e| &*e.node != SILENT);
        fleet.push_events(event.into_iter().collect());
        left -= 1;
        if left == 0 {
            turn += 1;
            visitor = Visitor::new(&mut rng, turn);
            left = rng.range(8, 40);
        }
    }
}
