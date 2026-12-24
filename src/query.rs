//! Read-only questions about the fleet. Each chart maps to one function.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;

use crate::model::{Ban, Layer, Link, ThreatEvent, Verdict, now_ms};
use crate::state::Fleet;

const MAX_POINTS: usize = 400;
const ACTOR_EVENTS: usize = 500;

#[derive(Debug, Default)]
pub struct EventFilter {
    pub from: Option<u64>,
    pub to: Option<u64>,
    pub node: Option<String>,
    pub verdict: Option<Verdict>,
    pub actor: Option<String>,
    pub text: Option<String>,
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
            && needle.as_deref().is_none_or(|q| contains(e, q))
    };
    let mut events: Vec<ThreatEvent> =
        s.events.range(..end).rev().filter(hit).take(f.limit + 1).cloned().collect();
    let more = events.len() > f.limit;
    events.truncate(f.limit);
    EventPage { events, more }
}

fn contains(e: &ThreatEvent, q: &str) -> bool {
    [Some(&e.actor), Some(&e.kind), Some(&e.class), Some(&e.node), e.path.as_ref()]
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
            *cell += 1;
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
        if e.verdict.is_threat() && node.is_none_or(|n| *e.node == *n) {
            *links.entry((Arc::clone(&e.kind), e.layer, Arc::clone(&e.node), e.verdict)).or_default() += 1;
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
pub struct Lane {
    pub actor: Arc<str>,
    pub class: Arc<str>,
    pub nodes: Vec<Arc<str>>,
    pub count: usize,
    pub median_gap_ms: Option<u64>,
    pub points: Vec<(u64, Verdict)>,
    /// True when `points` is a sample of a busier lane.
    pub sampled: bool,
}

/// The busiest attackers with the time of each event, so their rhythm can be compared.
pub fn rhythm(fleet: &Fleet, from: u64, to: u64, limit: usize) -> Vec<Lane> {
    let s = fleet.lock();
    let mut actors: HashMap<&Arc<str>, Vec<&ThreatEvent>> = HashMap::new();
    for e in s.between(from, to).filter(|e| e.verdict.is_threat()) {
        actors.entry(&e.actor).or_default().push(e);
    }
    let mut ranked: Vec<_> = actors.into_iter().collect();
    ranked.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then_with(|| a.0.cmp(b.0)));
    ranked.truncate(limit);
    ranked
        .into_iter()
        .map(|(actor, events)| {
            let step = events.len().div_ceil(MAX_POINTS).max(1);
            Lane {
                actor: Arc::clone(actor),
                class: class_of(&events),
                nodes: nodes_of(&events),
                count: events.len(),
                median_gap_ms: median_gap(&events),
                points: events.iter().step_by(step).map(|e| (e.ts, e.verdict)).collect(),
                sampled: step > 1,
            }
        })
        .collect()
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
    let (first, last) = (events.first()?, events.last()?);
    let mut canaries: Vec<Arc<str>> = events.iter().filter_map(|e| e.canary.clone()).collect();
    canaries.sort();
    canaries.dedup();
    let bans = s.nodes.iter().filter_map(|n| s.bans.get(&n.id)).flatten();
    Some(Actor {
        actor: Arc::clone(&first.actor),
        class: class_of(&events),
        nodes: nodes_of(&events),
        first: first.ts,
        last: last.ts,
        count: events.len(),
        median_gap_ms: median_gap(&events),
        canaries,
        events: events.iter().rev().take(ACTOR_EVENTS).map(|e| (*e).clone()).collect(),
        bans: bans.filter(|b| b.target == id).cloned().collect(),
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
fn class_of(events: &[&ThreatEvent]) -> Arc<str> {
    let known = events.iter().rev().find(|e| &*e.class != "unknown");
    known.or(events.last()).map_or_else(|| Arc::from("unknown"), |e| Arc::clone(&e.class))
}

fn nodes_of(events: &[&ThreatEvent]) -> Vec<Arc<str>> {
    let mut nodes: Vec<Arc<str>> = events.iter().map(|e| Arc::clone(&e.node)).collect();
    nodes.sort();
    nodes.dedup();
    nodes
}

fn median_gap(events: &[&ThreatEvent]) -> Option<u64> {
    let mut gaps: Vec<u64> = events.windows(2).filter_map(|w| Some(w.get(1)?.ts - w.first()?.ts)).collect();
    gaps.sort_unstable();
    gaps.get(gaps.len() / 2).copied()
}
