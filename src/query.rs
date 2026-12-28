//! Read-only questions about the fleet. Each chart maps to one function.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::model::{Ban, Layer, Link, ThreatEvent, Verdict, now_ms};
use crate::state::Fleet;

const MAX_GAPS: usize = 240;
const ACTOR_EVENTS: usize = 500;

#[derive(Debug, Default)]
pub struct EventFilter {
    pub from: Option<u64>,
    pub to: Option<u64>,
    pub node: Option<String>,
    pub verdict: Option<Verdict>,
    pub actor: Option<String>,
    pub text: Option<String>,
    /// Names of attacks, parts of Haldir and kinds of attacker that the page calls like `text`.
    pub named: Vec<String>,
    pub before: Option<u64>,
    pub limit: usize,
}

#[derive(Debug, Serialize)]
pub struct EventPage {
    pub events: Vec<ThreatEvent>,
    pub more: bool,
}

pub fn events(fleet: &Fleet, f: &EventFilter) -> EventPage {
    let s = fleet.lock();
    let needle = f.text.as_deref().map(str::to_lowercase);
    let (from, to) = (f.from.unwrap_or(0), f.to.unwrap_or(u64::MAX));
    // Ids follow arrival and rows follow time, so the cursor is found by its row.
    let end = match f.before {
        Some(id) => s.events.iter().position(|e| e.id == id).unwrap_or(0),
        None => s.events.len(),
    };
    let hit = |e: &&ThreatEvent| {
        e.ts >= from
            && e.ts < to
            && f.node.as_deref().is_none_or(|n| *e.node == *n)
            && f.verdict.is_none_or(|v| e.verdict == v)
            && f.actor.as_deref().is_none_or(|a| *e.actor == *a)
            && needle.as_deref().is_none_or(|q| contains(e, q) || is_named(e, &f.named))
    };
    let mut events: Vec<ThreatEvent> =
        s.events.range(..end).rev().filter(hit).take(f.limit + 1).cloned().collect();
    let more = events.len() > f.limit;
    events.truncate(f.limit);
    EventPage { events, more }
}

fn is_named(e: &ThreatEvent, names: &[String]) -> bool {
    names.iter().any(|n| *n == *e.kind || *n == *e.class)
}

fn contains(e: &ThreatEvent, q: &str) -> bool {
    [Some(&e.actor), Some(&e.kind), Some(&e.class), Some(&e.node), e.path.as_ref(), e.clue.as_ref()]
        .into_iter()
        .flatten()
        .any(|text| text.to_lowercase().contains(q))
}

#[derive(Debug, Serialize)]
pub struct Series {
    pub from: u64,
    pub to: u64,
    pub bucket_ms: u64,
    pub nodes: BTreeMap<Arc<str>, NodeSeries>,
}

#[derive(Debug, Serialize)]
pub struct NodeSeries {
    /// Outside this range nothing is known about the node.
    pub covered: Option<[u64; 2]>,
    pub trapped: Vec<u32>,
    pub dropped: Vec<u32>,
    pub seen: Vec<u32>,
}

/// Threats per bucket and node. `to` moves up to the end of the last bucket.
pub fn series(fleet: &Fleet, from: u64, to: u64, buckets: usize) -> Series {
    let count = u64::try_from(buckets.max(1)).unwrap_or(1);
    let bucket_ms = to.saturating_sub(from).div_ceil(count).max(1);
    let to = from.saturating_add(bucket_ms.saturating_mul(count));
    let now = now_ms();
    let s = fleet.lock();
    let mut nodes: BTreeMap<Arc<str>, NodeSeries> = s
        .nodes
        .iter()
        .map(|n| {
            let end = if n.link == Link::Live { Some(now) } else { n.last_seen };
            // It answers, and its log does not tell what happens.
            let end = end.map(|end| end.min(n.blind_since.unwrap_or(u64::MAX)));
            let covered = n.history_from.zip(end).map(|(a, b)| [a, b.max(a)]);
            let empty = || vec![0; buckets.max(1)];
            (Arc::clone(&n.id), NodeSeries { covered, trapped: empty(), dropped: empty(), seen: empty() })
        })
        .collect();
    for e in s.between(from, to) {
        let Some(node) = nodes.get_mut(&e.node) else {
            continue;
        };
        let slot = usize::try_from((e.ts - from) / bucket_ms).unwrap_or(usize::MAX);
        let row = match e.verdict {
            Verdict::Allowed => continue,
            Verdict::Seen => &mut node.seen,
            Verdict::Trapped => &mut node.trapped,
            Verdict::Dropped => &mut node.dropped,
        };
        if let Some(cell) = row.get_mut(slot) {
            *cell = cell.saturating_add(e.count);
        }
    }
    Series { from, to, bucket_ms, nodes }
}

#[derive(Debug, Serialize)]
pub struct FlowLink {
    pub kind: Arc<str>,
    pub layer: Layer,
    pub node: Arc<str>,
    pub verdict: Verdict,
    pub count: u32,
}

pub fn flow(fleet: &Fleet, from: u64, to: u64, node: Option<&str>) -> Vec<FlowLink> {
    let s = fleet.lock();
    let mut links: HashMap<(Arc<str>, Layer, Arc<str>, Verdict), u32> = HashMap::new();
    for e in s.between(from, to) {
        if e.verdict.is_threat() && e.count > 0 && node.is_none_or(|n| *e.node == *n) {
            let link = (Arc::clone(&e.kind), e.layer, Arc::clone(&e.node), e.verdict);
            let total = links.entry(link).or_default();
            *total = total.saturating_add(e.count);
        }
    }
    let mut out: Vec<FlowLink> = links
        .into_iter()
        .map(|((kind, layer, node, verdict), count)| FlowLink { kind, layer, node, verdict, count })
        .collect();
    out.sort_by(|a, b| {
        b.count.cmp(&a.count).then_with(|| (&a.kind, &a.node, a.verdict).cmp(&(&b.kind, &b.node, b.verdict)))
    });
    out
}

#[derive(Debug, Serialize)]
pub struct Attacker {
    pub actor: Arc<str>,
    pub class: Arc<str>,
    /// Events per node reached.
    pub nodes: BTreeMap<Arc<str>, u32>,
    pub count: usize,
    pub last: u64,
    pub median_gap_ms: Option<u64>,
    /// Pause before an event on the same node, and how that event ended.
    pub gaps: Vec<(u64, Verdict)>,
    /// True when `gaps` is a sample of a longer list.
    pub sampled: bool,
}

/// Which attackers come first.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rank {
    #[default]
    Events,
    Nodes,
    Recent,
}

#[derive(Debug, Serialize)]
pub struct Attackers {
    pub total: usize,
    pub attackers: Vec<Attacker>,
}

/// Attackers with the nodes they reached and the pauses between their events.
pub fn attackers(
    fleet: &Fleet,
    from: u64,
    to: u64,
    node: Option<&str>,
    rank: Rank,
    limit: usize,
) -> Attackers {
    let s = fleet.lock();
    let mut found: HashMap<&Arc<str>, Vec<&ThreatEvent>> = HashMap::new();
    for e in s.between(from, to).filter(|e| e.verdict.is_threat() && e.count > 0) {
        if node.is_none_or(|n| *e.node == *n) {
            found.entry(&e.actor).or_default().push(e);
        }
    }
    let total = found.len();
    let mut ranked: Vec<_> =
        found.into_iter().map(|(actor, events)| (nodes_of(&events).len(), actor, events)).collect();
    ranked.sort_by(|a, b| {
        let last = |events: &[&ThreatEvent]| events.last().map_or(0, |e| e.ts);
        let first = match rank {
            Rank::Events => std::cmp::Ordering::Equal,
            Rank::Nodes => b.0.cmp(&a.0),
            Rank::Recent => last(&b.2).cmp(&last(&a.2)),
        };
        first.then_with(|| total_of(&b.2).cmp(&total_of(&a.2))).then_with(|| a.1.cmp(b.1))
    });
    ranked.truncate(limit);
    let attackers = ranked
        .into_iter()
        .map(|(_, actor, events)| {
            let mut nodes = BTreeMap::new();
            for e in &events {
                let total: &mut u32 = nodes.entry(Arc::clone(&e.node)).or_default();
                *total = total.saturating_add(e.count);
            }
            let gaps = gaps(&events);
            let step = gaps.len().div_ceil(MAX_GAPS).max(1);
            Attacker {
                actor: Arc::clone(actor),
                class: class_of(&events),
                nodes,
                count: total_of(&events),
                last: events.last().map_or(0, |e| e.ts),
                median_gap_ms: median(&gaps),
                sampled: step > 1,
                gaps: gaps.into_iter().step_by(step).collect(),
            }
        })
        .collect();
    Attackers { total, attackers }
}

#[derive(Debug, Serialize)]
pub struct Actor {
    pub actor: Arc<str>,
    pub class: Arc<str>,
    pub nodes: Vec<Arc<str>>,
    pub first: u64,
    pub last: u64,
    pub count: usize,
    pub median_gap_ms: Option<u64>,
    pub canaries: Vec<Arc<str>>,
    /// Newest first, bounded.
    pub events: Vec<ThreatEvent>,
    pub bans: Vec<Ban>,
}

pub fn actor(fleet: &Fleet, id: &str) -> Option<Actor> {
    let s = fleet.lock();
    let events: Vec<&ThreatEvent> = s.events.iter().filter(|e| *e.actor == *id).collect();
    let now = now_ms();
    let lists = s.nodes.iter().filter_map(|n| s.bans.get(&n.id)).flatten();
    let bans = lists.filter(|b| b.target == id && b.expires.is_none_or(|at| at > now));
    let bans: Vec<Ban> = bans.cloned().collect();
    // What is still blocked is told also when what it did is long forgotten.
    if events.is_empty() && bans.is_empty() {
        return None;
    }
    let mut canaries: Vec<Arc<str>> = events.iter().filter_map(|e| e.canary.clone()).collect();
    canaries.sort();
    canaries.dedup();
    Some(Actor {
        actor: Arc::from(id),
        class: class_of(&events),
        nodes: nodes_of(&events),
        first: events.first().map_or(0, |e| e.ts),
        last: events.last().map_or(0, |e| e.ts),
        count: total_of(&events),
        median_gap_ms: median(&gaps(&events)),
        canaries,
        events: events.iter().rev().take(ACTOR_EVENTS).map(|e| (*e).clone()).collect(),
        bans,
    })
}

#[derive(Debug, Serialize)]
pub struct Bans {
    pub bans: Vec<Ban>,
    /// Nodes whose bans are not included because they did not answer.
    pub missing: Vec<Arc<str>>,
}

pub fn bans(fleet: &Fleet) -> Bans {
    let s = fleet.lock();
    let (live, missing): (Vec<_>, Vec<_>) =
        s.nodes.iter().partition(|n| n.link == Link::Live && s.bans.contains_key(&n.id));
    let now = now_ms();
    let bans = live
        .iter()
        .filter_map(|n| s.bans.get(&n.id))
        .flatten()
        .filter(|b| b.expires.is_none_or(|at| at > now))
        .cloned()
        .collect();
    Bans { bans, missing: missing.into_iter().map(|n| Arc::clone(&n.id)).collect() }
}

/// Latest definite classification: Haldir starts from "unknown" and refines it.
pub(crate) fn class_of(events: &[&ThreatEvent]) -> Arc<str> {
    let known = events.iter().rev().find(|e| &*e.class != "unknown");
    known.or(events.last()).map_or_else(|| Arc::from("unknown"), |e| Arc::clone(&e.class))
}

fn total_of(events: &[&ThreatEvent]) -> usize {
    events.iter().map(|e| e.count as usize).sum()
}

fn nodes_of(events: &[&ThreatEvent]) -> Vec<Arc<str>> {
    let mut nodes: Vec<Arc<str>> = events.iter().map(|e| Arc::clone(&e.node)).collect();
    nodes.sort();
    nodes.dedup();
    nodes
}

/// Pauses are measured per node, as Haldir does when it classifies an attacker. The line that sums
/// up a burst comes when Haldir writes it, not when somebody attacked, so it says nothing here.
fn gaps(events: &[&ThreatEvent]) -> Vec<(u64, Verdict)> {
    let mut last: HashMap<&Arc<str>, u64> = HashMap::new();
    events
        .iter()
        .filter(|e| e.count == 1)
        .filter_map(|e| last.insert(&e.node, e.ts).map(|before| (e.ts.saturating_sub(before), e.verdict)))
        .collect()
}

fn median(gaps: &[(u64, Verdict)]) -> Option<u64> {
    let mut sorted: Vec<u64> = gaps.iter().map(|(gap, _)| *gap).collect();
    sorted.sort_unstable();
    let high = *sorted.get(sorted.len() / 2)?;
    let low = *sorted.get(sorted.len().saturating_sub(1) / 2)?;
    Some(low + (high - low) / 2)
}
