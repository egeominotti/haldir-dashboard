//! In-memory state of the whole fleet. The only place where events, nodes and bans live.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tokio::sync::broadcast;

use crate::model::{Ban, Counts, Layer, Link, NodeView, ThreatEvent, now_ms};
use crate::watch::intruder::{Sign, sign};

/// Events kept across the fleet. Older ones stay on the nodes.
pub const MAX_EVENTS: usize = 50_000;
/// Room made each time the limit is reached, so that it is not made again for every event.
const ROOM: usize = MAX_EVENTS / 50;
/// A clock this much ahead is not a matter of a slow answer.
const AHEAD_MS: u64 = 60_000;
/// Events sent to a browser when it connects.
const SNAPSHOT_EVENTS: usize = 500;
const HOUR_MS: u64 = 3_600_000;
/// The log and the database of a node write down the same event this close to each other.
const SAME_MS: u64 = 1_500;

#[derive(Debug, Clone)]
pub enum Update {
    Nodes(Arc<Vec<NodeView>>),
    Events(Arc<Vec<ThreatEvent>>),
    /// History changed under the reader: send everything again.
    Reset,
}

#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub demo: bool,
    pub version: &'static str,
    pub now: u64,
    pub nodes: Vec<NodeView>,
    pub events: Vec<ThreatEvent>,
}

#[derive(Clone)]
pub struct Fleet(Arc<Inner>);

struct Inner {
    demo: bool,
    state: Mutex<State>,
    updates: broadcast::Sender<Update>,
}

#[derive(Default)]
pub(crate) struct State {
    /// Ordered by time.
    pub(crate) events: VecDeque<ThreatEvent>,
    pub(crate) nodes: Vec<NodeView>,
    pub(crate) bans: HashMap<Arc<str>, Vec<Ban>>,
    next_id: u64,
    sent: Vec<NodeView>,
}

impl Fleet {
    pub fn new(demo: bool) -> Self {
        let (updates, _) = broadcast::channel(256);
        Self(Arc::new(Inner { demo, state: Mutex::default(), updates }))
    }

    pub fn bans(&self, node: &str) -> Vec<Ban> {
        self.lock().bans.get(node).cloned().unwrap_or_default()
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_demo(&self) -> bool {
        self.0.demo
    }

    pub fn subscribe(&self) -> broadcast::Receiver<Update> {
        self.0.updates.subscribe()
    }

    pub fn add_node(&self, id: &str) {
        let mut s = self.lock();
        if !s.nodes.iter().any(|n| &*n.id == id) {
            s.nodes.push(NodeView::new(id));
        }
    }

    /// Forgets a node and everything that came from it.
    pub fn remove_node(&self, id: &str) {
        let mut s = self.lock();
        s.nodes.retain(|n| &*n.id != id);
        s.events.retain(|e| &*e.node != id);
        s.bans.remove(id);
        drop(s);
        let _ = self.0.updates.send(Update::Reset);
    }

    /// Number of events in memory.
    pub fn event_count(&self) -> usize {
        self.lock().events.len()
    }

    pub fn has_node(&self, id: &str) -> bool {
        self.lock().nodes.iter().any(|n| &*n.id == id)
    }

    pub fn update_node(&self, id: &str, change: impl FnOnce(&mut NodeView)) {
        if let Some(node) = self.lock().nodes.iter_mut().find(|n| &*n.id == id) {
            change(node);
        }
    }

    pub fn set_bans(&self, id: &str, bans: Vec<Ban>) {
        let mut s = self.lock();
        if let Some(node) = s.nodes.iter_mut().find(|n| &*n.id == id) {
            node.bans = Some(bans.len());
        }
        s.bans.insert(Arc::from(id), bans);
    }

    /// Adds events that just happened and tells every browser.
    pub fn push_events(&self, events: Vec<ThreatEvent>) {
        if events.is_empty() {
            return;
        }
        let added = self.insert(events);
        // No receiver simply means no browser is open.
        let _ = self.0.updates.send(Update::Events(Arc::new(added)));
    }

    /// Adds past events read when a node connects. Browsers reload once instead of
    /// receiving thousands of old rows as if they were new.
    pub fn load_history(&self, node: &str, from: Option<u64>, events: Vec<ThreatEvent>) {
        // Set first: inserting may discard the oldest part and shorten this range.
        self.update_node(node, |n| n.history_from = from);
        self.insert(events);
        let _ = self.0.updates.send(Update::Reset);
    }

    /// Takes what the database of a node tells. Most of it came from the log already; what did not
    /// is added, and what the log could not know is put right.
    pub fn recall(&self, id: &str, told: Vec<ThreatEvent>) {
        let (mut changed, mut missing) = (Vec::new(), Vec::new());
        {
            let mut s = self.lock();
            let Some(node) = s.nodes.iter().find(|n| &*n.id == id) else { return };
            // The kernel is never in the log, so it is told also when there is none.
            let from = node.history_from;
            let known = |e: &ThreatEvent| from.map_or(e.layer == Layer::Kernel, |from| e.ts >= from);
            for event in told.into_iter().filter(known) {
                let near = event.ts.saturating_sub(SAME_MS);
                let start = s.events.partition_point(|e| e.ts < near);
                let twin = s
                    .events
                    .range_mut(start..)
                    .take_while(|e| e.ts <= event.ts + SAME_MS)
                    .filter(|e| *e.node == *id && e.actor == event.actor)
                    // Only the database tells what the kernel saw, often many things at once.
                    .filter(|e| {
                        event.layer != Layer::Kernel
                            || (e.ts, &e.kind, &e.path) == (event.ts, &event.kind, &event.path)
                    })
                    .min_by_key(|e| (e.layer != event.layer, e.ts.abs_diff(event.ts)));
                match twin {
                    // The log says that someone talked to a fake service, not how it ended.
                    Some(e) if e.layer == Layer::DecoyService && e.layer == event.layer => {
                        if e.verdict != event.verdict {
                            e.verdict = event.verdict;
                            changed.push(e.clone());
                        }
                    }
                    Some(_) => {}
                    None if matches!(
                        event.layer,
                        Layer::Canary | Layer::Ssh | Layer::Kernel | Layer::Operator
                    ) =>
                    {
                        missing.push(event);
                    }
                    None => {}
                }
            }
        }
        if !missing.is_empty() {
            changed.extend(self.insert(missing));
        }
        if !changed.is_empty() {
            let _ = self.0.updates.send(Update::Events(Arc::new(changed)));
        }
    }

    fn insert(&self, mut events: Vec<ThreatEvent>) -> Vec<ThreatEvent> {
        events.sort_by_key(|e| e.ts);
        let mut s = self.lock();
        for event in &mut events {
            s.next_id += 1;
            event.id = s.next_id;
        }
        let in_order = match (s.events.back(), events.first()) {
            (Some(last), Some(first)) => last.ts <= first.ts,
            _ => true,
        };
        s.events.extend(events.iter().cloned());
        if !in_order {
            s.events.make_contiguous().sort_by_key(|e| (e.ts, e.id));
        }
        if s.events.len() > MAX_EVENTS {
            s.make_room(MAX_EVENTS - ROOM);
        }
        events
    }

    pub fn nodes(&self) -> Vec<NodeView> {
        self.lock().nodes.clone()
    }

    /// The nodes with their last hour counted, for who does not publish them every second.
    pub fn watched(&self, now: u64) -> Vec<NodeView> {
        let mut s = self.lock();
        s.count_last_hour(now);
        s.nodes.clone()
    }

    /// Threats in a usual hour of this node: the middle one of the last day, without the present
    /// hour. `None` when too little of the day is known.
    pub fn usual_hour(&self, id: &str, now: u64) -> Option<u32> {
        const ENOUGH: u64 = 6;
        let s = self.lock();
        let from = s.nodes.iter().find(|n| &*n.id == id)?.history_from?;
        let end = now.saturating_sub(HOUR_MS);
        let hours = (end.saturating_sub(from) / HOUR_MS).min(23);
        if hours < ENOUGH {
            return None;
        }
        let start = end - hours * HOUR_MS;
        let mut counts = vec![0_u32; usize::try_from(hours).ok()?];
        for event in s.between(start, end).filter(|e| &*e.node == id && e.verdict.is_threat()) {
            let hour = usize::try_from((event.ts - start) / HOUR_MS).ok()?;
            if let Some(count) = counts.get_mut(hour) {
                *count = count.saturating_add(event.count);
            }
        }
        counts.sort_unstable();
        counts.get(counts.len() / 2).copied()
    }

    /// Signs of intruders in memory, by node.
    pub fn signs(&self) -> HashMap<String, Vec<Sign>> {
        let mut out: HashMap<String, Vec<Sign>> = HashMap::new();
        for event in &self.lock().events {
            if let Some(sign) = sign(event) {
                out.entry(event.node.to_string()).or_default().push(sign);
            }
        }
        out
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut s = self.lock();
        s.count_last_hour(now_ms());
        let events = s.events.iter().rev().take(SNAPSHOT_EVENTS).cloned().collect();
        Snapshot {
            demo: self.0.demo,
            version: env!("CARGO_PKG_VERSION"),
            now: now_ms(),
            nodes: s.nodes.clone(),
            events,
        }
    }

    /// Publishes nodes only when something changed. Called once a second.
    pub fn publish_nodes(&self) {
        let changed = {
            let mut s = self.lock();
            s.count_last_hour(now_ms());
            let same =
                s.sent.len() == s.nodes.len() && s.sent.iter().zip(&s.nodes).all(|(a, b)| same_view(a, b));
            if same {
                return;
            }
            s.sent = s.nodes.clone();
            s.nodes.clone()
        };
        let _ = self.0.updates.send(Update::Nodes(Arc::new(changed)));
    }
}

/// `last_seen` moves every couple of seconds on a healthy node; that alone is not news.
fn same_view(a: &NodeView, b: &NodeView) -> bool {
    if b.link != Link::Live {
        return a == b;
    }
    let mut a = a.clone();
    a.last_seen = b.last_seen;
    a.allowed_total = b.allowed_total;
    a.refused_total = b.refused_total;
    a.maze_pages = b.maze_pages;
    a == *b
}

impl State {
    /// Forgets the oldest events of the nodes that have the most, so that a noisy node only
    /// shortens its own history.
    fn make_room(&mut self, most: usize) {
        let mut held: HashMap<Arc<str>, usize> = HashMap::new();
        for event in &self.events {
            *held.entry(Arc::clone(&event.node)).or_default() += 1;
        }
        let share = fair_share(held.values().copied().collect(), most);
        held.values_mut().for_each(|n| *n = n.saturating_sub(share));
        let mut oldest: HashMap<Arc<str>, u64> = HashMap::new();
        self.events.retain(|event| match held.get_mut(&event.node) {
            Some(extra) if *extra > 0 => {
                *extra -= 1;
                // The next one that stays is where its history starts now.
                oldest.insert(Arc::clone(&event.node), event.ts + 1);
                false
            }
            _ => true,
        });
        for node in &mut self.nodes {
            if let Some(start) = oldest.get(&node.id) {
                node.history_from = node.history_from.map(|from| from.max(*start));
            }
        }
    }

    fn count_last_hour(&mut self, now: u64) {
        let (from, to) = (now.saturating_sub(HOUR_MS), now + AHEAD_MS);
        // After a gap the page says how far back it knows, so only that part counts.
        let since: HashMap<Arc<str>, u64> =
            self.nodes.iter().filter_map(|n| Some((Arc::clone(&n.id), n.history_from?))).collect();
        let mut counts: HashMap<Arc<str>, Counts> = HashMap::new();
        for event in self.events.iter().rev().skip_while(|e| e.ts > to).take_while(|e| e.ts >= from) {
            if since.get(&event.node).is_none_or(|since| event.ts >= *since) {
                counts.entry(Arc::clone(&event.node)).or_default().add(event.verdict, event.count);
            }
        }
        for node in &mut self.nodes {
            node.hour = counts.get(&node.id).copied().unwrap_or_default();
        }
    }

    /// Events inside `[from, to)`, oldest first.
    pub(crate) fn between(&self, from: u64, to: u64) -> impl Iterator<Item = &ThreatEvent> {
        let start = self.events.partition_point(|e| e.ts < from);
        self.events.range(start..).take_while(move |e| e.ts < to)
    }
}

/// The most that each may keep for all of them to fit in `most`.
fn fair_share(mut held: Vec<usize>, most: usize) -> usize {
    held.sort_unstable();
    let (mut left, mut waiting) = (most, held.len());
    for n in held {
        if n * waiting > left {
            return left / waiting;
        }
        left -= n;
        waiting -= 1;
    }
    usize::MAX
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Verdict;

    fn event(ts: u64, layer: Layer, verdict: Verdict) -> ThreatEvent {
        ThreatEvent {
            id: 0,
            ts,
            node: Arc::from("a"),
            verdict,
            ip: None,
            actor: Arc::from("203.0.113.9"),
            class: Arc::from("unknown"),
            layer,
            kind: Arc::from("x"),
            path: None,
            offense: None,
            canary: None,
            count: 1,
            method: None,
            clue: None,
        }
    }

    #[test]
    fn a_usual_hour_is_the_middle_one_and_the_present_does_not_count() {
        let now = 40 * HOUR_MS;
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        let in_hour = |hour: u64, count| ThreatEvent {
            count,
            ..event(now - (hour + 1) * HOUR_MS + 5, Layer::Waf, Verdict::Dropped)
        };
        // Quiet at night, one attack, and what goes on now.
        let counts = [900, 10, 12, 700, 9, 11, 0, 10, 13, 10];
        let events =
            counts.into_iter().enumerate().rev().map(|(hour, count)| in_hour(hour as u64, count)).collect();
        fleet.load_history("a", Some(now - 10 * HOUR_MS), events);
        assert_eq!(fleet.usual_hour("a", now), Some(10));
        assert_eq!(fleet.usual_hour("nobody", now), None);
        // Too little is known to say what is usual.
        fleet.load_history("a", Some(now - 5 * HOUR_MS), vec![in_hour(1, 3)]);
        assert_eq!(fleet.usual_hour("a", now), None);
    }

    #[test]
    fn a_noisy_node_only_shortens_its_own_history() {
        assert_eq!(fair_share(vec![10, 2, 50], 30), 18);
        assert_eq!(fair_share(vec![10, 10], 30), usize::MAX);
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        fleet.add_node("b");
        let quiet =
            (0..100).map(|n| ThreatEvent { node: Arc::from("b"), ..event(n, Layer::Waf, Verdict::Seen) });
        fleet.load_history("b", Some(0), quiet.collect());
        let noisy = (0..MAX_EVENTS as u64 + 10).map(|n| event(1_000 + n, Layer::Waf, Verdict::Dropped));
        fleet.load_history("a", Some(500), noisy.collect());
        let from = |id: &str| fleet.nodes().iter().find(|n| &*n.id == id).and_then(|n| n.history_from);
        let count = |id: &str| fleet.lock().events.iter().filter(|e| &*e.node == id).count();
        assert_eq!((from("b"), count("b")), (Some(0), 100));
        assert_eq!(count("a"), MAX_EVENTS - ROOM - 100);
        let first = fleet.lock().events.iter().find(|e| &*e.node == "a").map(|e| e.ts);
        assert_eq!(from("a"), first);
    }

    #[test]
    fn the_last_hour_ends_now() {
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        let now = now_ms();
        let at = |ts| event(ts, Layer::Waf, Verdict::Dropped);
        fleet.push_events(vec![at(now - 2 * HOUR_MS), at(now - 5_000), at(now + 3 * HOUR_MS)]);
        assert_eq!(fleet.snapshot().nodes[0].hour.dropped, 1);
    }

    #[test]
    fn what_the_log_left_out_is_added_once() {
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        let (service, route) = (Layer::DecoyService, Layer::Canary);
        let log = vec![event(100_000, service, Verdict::Trapped), event(200_000, route, Verdict::Dropped)];
        fleet.load_history("a", Some(50_000), log);
        let told = || {
            vec![
                event(10_000, route, Verdict::Dropped),
                event(100_900, service, Verdict::Dropped),
                event(200_001, route, Verdict::Trapped),
                event(300_000, route, Verdict::Dropped),
                event(400_000, Layer::Waf, Verdict::Dropped),
            ]
        };
        fleet.recall("a", told());
        let seen = || fleet.lock().events.iter().map(|e| (e.ts, e.verdict)).collect::<Vec<_>>();
        let want = [(100_000, Verdict::Dropped), (200_000, Verdict::Dropped), (300_000, Verdict::Dropped)];
        assert_eq!(seen(), want);
        let mut updates = fleet.subscribe();
        fleet.recall("a", told());
        assert_eq!(seen(), want);
        assert!(updates.try_recv().is_err(), "nothing new, nothing to tell");

        // Without a log only the database tells what the kernel saw.
        fleet.add_node("b");
        let mut told = vec![event(1, route, Verdict::Dropped), event(2, Layer::Kernel, Verdict::Seen)];
        told.iter_mut().for_each(|e| e.node = "b".into());
        fleet.recall("b", told);
        let b: Vec<_> = fleet.lock().events.iter().filter(|e| &*e.node == "b").map(|e| e.ts).collect();
        assert_eq!(b, [2]);
    }
}
