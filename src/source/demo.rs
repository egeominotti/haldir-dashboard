//! An invented fleet for `--demo`: deterministic, and labelled as a demo in the interface.
//! Attackers keep the rhythms Haldir tells apart: scanners, AI agents and people.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use self::traffic::{Rng, Visitor, history};
use super::{ReadCommand, SourceError};
use crate::model::{Ban, Link, ThreatEvent, Verdict, now_ms};
use crate::state::Fleet;

mod act;
mod traffic;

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

/// Identifier, kind, where it is hidden and status.
const CANARIES: [(&str, &str, &str, &str); 5] = [
    ("bd12d31b102939d2", "route", "http:route (/.env)", "active"),
    ("8a50b285a981cfc3", "route", "http:route (/wp-admin/backup.sql)", "active"),
    ("5c1e90ab77d2f046", "route", "http:route (/.git/config)", "active"),
    ("e5d35ab27e00bd05", "aws_access_key", "aws:iam", "active"),
    ("41c09f7de2b8a613", "ssh_pub_key", "ssh:pubkey", "revoked"),
];

/// Bans last as long as Haldir's defaults: half an hour in the trap, an hour when dropped.
fn bans(node: &str, events: &[ThreatEvent], now: u64) -> Vec<Ban> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for e in events.iter().rev().filter(|e| &*e.node == node && e.verdict.is_threat()) {
        let ttl = match e.verdict {
            Verdict::Trapped => 1_800_000,
            Verdict::Dropped => 3_600_000,
            _ => continue,
        };
        if seen.insert(&*e.actor) && e.ts + ttl > now {
            out.push(Ban {
                node: Arc::from(node),
                session: None,
                kind: "ip".into(),
                target: e.actor.to_string(),
                verdict: e.verdict,
                expires: Some(e.ts + ttl),
            });
        }
    }
    out
}

pub struct DemoNode {
    spec: &'static Spec,
    pub(super) config: Mutex<String>,
}

impl DemoNode {
    pub fn all() -> impl Iterator<Item = (&'static str, Self)> {
        NODES.iter().map(|spec| (spec.id, Self { spec, config: Mutex::new(act::config(spec)) }))
    }

    pub(super) fn query(&self, command: &ReadCommand) -> Result<String, SourceError> {
        let now = now_ms();
        if self.spec.id == SILENT {
            return Err(SourceError::Unavailable(format!("{SILENT} is not answering.")));
        }
        let value = match command {
            ReadCommand::Report { .. } | ReadCommand::Kernel { .. } => json!({ "coordinated_campaigns": [], "timelines": [] }),
            ReadCommand::DeadLetters => (0..self.spec.dead_letters)
                .map(|n| {
                    json!({
                        "id": n + 1,
                        "action_json": format!("{{\"type\":\"drop_ip\",\"ip\":\"203.0.113.{}\"}}", 40 + n),
                        "attempts": 8,
                        "last_error": "peer https://192.0.2.14:9092/sync did not answer in time",
                        "updated_at_ms": now_ms().saturating_sub((n + 1) * 420_000),
                    })
                })
                .collect(),
            ReadCommand::Canaries => CANARIES
                .iter()
                .map(|(id, kind, source, status)| json!({ "id_hex": id, "kind": kind, "source": source, "status": status, "created_at_ms": now - 9 * DAY_MS }))
                .collect(),
            ReadCommand::Mesh => json!({
                "healthy": true, "local_version": "0.3.6", "local_cert_days_remaining": (!self.spec.peers.is_empty()).then_some(3_412),
                "peers": self.spec.peers.iter().map(|p| json!({
                    "peer_url": format!("https://{p}.example:9092/_haldir/ingest/peer-sync"), "reachable": *p != SILENT,
                    "latency_ms": (*p != SILENT).then_some(14), "peer_cert_days_remaining": (*p != SILENT).then_some(3_409),
                    "error": (*p == SILENT).then_some("connection timed out"),
                })).collect::<Vec<_>>(),
            }),
            ReadCommand::Doctor => json!({ "healthy": self.spec.dead_letters == 0, "checks": [
                { "name": "config", "status": "ok", "detail": "valid" },
                { "name": "files", "status": "ok", "detail": "sensitive files are private" },
                { "name": "outbox", "status": if self.spec.dead_letters > 0 { "warn" } else { "ok" }, "detail": format!("{} failed deliveries", self.spec.dead_letters) },
            ] }),
            ReadCommand::Check(_) => {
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
            n.allowlist = vec![act::OFFICE.into()];
            n.maze_pages = (!node.shadow).then_some(node.weight * 731);
            n.live_events = true;
            n.peers = node.peers.iter().map(ToString::to_string).collect();
        });
        fleet.set_bans(node.id, bans(node.id, &events, now));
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
            fleet.update_node(node.id, |n| {
                n.last_seen = Some(now);
                n.maze_pages = n.maze_pages.map(|pages| pages + 1);
            });
        }
        let event = visitor.event(&mut rng, now).filter(|e| &*e.node != SILENT && act::reaches(&fleet, e));
        if let Some(event) = event {
            let node = Arc::clone(&event.node);
            let mut now_banned = bans(&node, std::slice::from_ref(&event), now);
            let old = fleet.lock().bans.get(&node).cloned().unwrap_or_default();
            let kept = |b: &Ban| b.expires.is_none_or(|at| at > now) && b.target != *event.actor;
            now_banned.extend(old.into_iter().filter(kept));
            fleet.set_bans(&node, now_banned);
            fleet.push_events(vec![event]);
        }
        left -= 1;
        if left == 0 {
            turn += 1;
            visitor = Visitor::new(&mut rng, turn);
            left = rng.range(8, 40);
        }
    }
}
