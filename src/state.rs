//! In-memory state of the whole fleet. The only place where events, nodes and bans live.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tokio::sync::broadcast;

use crate::model::{Ban, Counts, Layer, Link, NodeView, ThreatEvent, Verdict, now_ms};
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
    /// Events that only a database told so far. The log may still come with them.
    told: HashSet<u64>,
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
        let State { events, told, .. } = &mut *s;
        events.retain(|event| {
            let stays = &*event.node != id;
            if !stays {
                told.remove(&event.id);
            }
            stays
        });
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
            // An order that nobody may follow blocks nothing.
            node.bans = Some(bans.iter().filter(|b| b.verdict != Verdict::Seen).count());
        }
        s.bans.insert(Arc::from(id), bans);
    }

    /// Adds events that just happened and tells every browser.
    pub fn push_events(&self, events: Vec<ThreatEvent>) {
        if events.is_empty() {
            return;
        }
        let (events, mut changed) = self.recognize(events);
        changed.extend(self.insert(events));
        // No receiver simply means no browser is open.
        let _ = self.0.updates.send(Update::Events(Arc::new(changed)));
    }

    /// Finds what the database told before the log, for example while the log could not be read. The
    /// log knows more, so its event takes the place of the other. Returns those that are new, and
    /// those that changed.
    fn recognize(&self, events: Vec<ThreatEvent>) -> (Vec<ThreatEvent>, Vec<ThreatEvent>) {
        let mut s = self.lock();
        if s.told.is_empty() {
            return (events, Vec::new());
        }
        let State { events: here, told, .. } = &mut *s;
        let (mut new, mut changed) = (Vec::new(), Vec::new());
        // Seldom more than a few, among thousands during an attack.
        let first = events.iter().map(|e| e.ts).min().unwrap_or(0).saturating_sub(SAME_MS);
        let last = events.iter().map(|e| e.ts).max().unwrap_or(0) + SAME_MS;
        let start = here.partition_point(|e| e.ts < first);
        let near = here.range(start..).take_while(|e| e.ts <= last).enumerate();
        let waiting: Vec<usize> =
            near.filter(|(_, e)| told.contains(&e.id)).map(|(at, _)| start + at).collect();
        for event in events {
            let what = |e: &ThreatEvent| sign(e).map(|s| s.what);
            let near = event.ts.saturating_sub(SAME_MS);
            let start = waiting.partition_point(|at| here.get(*at).is_some_and(|e| e.ts < near));
            let twin = waiting
                .iter()
                .skip(start)
                .filter_map(|at| Some((*at, here.get(*at)?)))
                .take_while(|(_, e)| e.ts <= event.ts + SAME_MS)
                .filter(|(_, e)| told.contains(&e.id) && e.node == event.node && e.actor == event.actor)
                .filter(|(_, e)| e.layer == event.layer && what(e) == what(&event))
                .min_by_key(|(_, e)| e.ts.abs_diff(event.ts))
                .map(|(at, _)| at);
            let twin = twin.and_then(|at| here.get_mut(at));
            if let Some(twin) = twin {
                told.remove(&twin.id);
                *twin = ThreatEvent { id: twin.id, ts: twin.ts, ..event };
                changed.push(twin.clone());
            } else {
                new.push(event);
            }
        }
        (new, changed)
    }

    /// Adds past events read when a node connects. Browsers reload once instead of
    /// receiving thousands of old rows as if they were new.
    pub fn load_history(&self, node: &str, from: Option<u64>, events: Vec<ThreatEvent>) {
        // Set first: inserting may discard the oldest part and shorten this range.
        self.update_node(node, |n| n.history_from = from);
        let (events, _) = self.recognize(events);
        self.insert(events);
        let _ = self.0.updates.send(Update::Reset);
    }

    /// The same when a part of the past was read once more, because the log changed under the reader.
    /// What is here already is not added again.
    pub fn read_again(&self, node: &str, from: u64, mut events: Vec<ThreatEvent>) {
        let same = |e: &ThreatEvent| {
            let ThreatEvent { ts, layer, kind, actor, path, offense, method, .. } = e;
            (*ts, *layer, kind.clone(), actor.clone(), path.clone(), *offense, method.clone())
        };
        let mut here: HashMap<_, usize> = HashMap::new();
        for event in self.lock().events.iter().filter(|e| *e.node == *node && e.ts >= from) {
            *here.entry(same(event)).or_default() += 1;
        }
        events.retain(|event| match here.get_mut(&same(event)) {
            Some(left) if *left > 0 => {
                *left -= 1;
                false
            }
            _ => true,
        });
        self.load_history(node, Some(from), events);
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
            // During an attack there are thousands of events around each one that is told.
            let mut of_actor: HashMap<Arc<str>, Vec<usize>> = HashMap::new();
            let first = told.iter().map(|e| e.ts).min().unwrap_or(0).saturating_sub(SAME_MS);
            let start = s.events.partition_point(|e| e.ts < first);
            for (at, event) in s.events.range(start..).enumerate().filter(|(_, e)| *e.node == *id) {
                of_actor.entry(Arc::clone(&event.actor)).or_default().push(start + at);
            }
            for event in told.into_iter().filter(known) {
                let wanted = sign(&event).map(|s| s.what);
                let near = event.ts.saturating_sub(SAME_MS);
                let here = of_actor.get(&event.actor).map_or(&[][..], Vec::as_slice);
                let start = here.partition_point(|at| s.events.get(*at).is_some_and(|e| e.ts < near));
                let twin = here
                    .iter()
                    .skip(start)
                    .filter_map(|at| Some((*at, s.events.get(*at)?)))
                    .take_while(|(_, e)| e.ts <= event.ts + SAME_MS)
                    // Only the database tells what the kernel saw, often many things at once.
                    .filter(|(_, e)| {
                        event.layer != Layer::Kernel
                            || (e.ts, &e.kind, &e.path) == (event.ts, &event.kind, &event.path)
                    })
                    // A person who blocks somebody during an attack is not part of the attack.
                    .filter(|(_, e)| event.layer != Layer::Operator || e.layer == Layer::Operator)
                    // A decoy key typed in the fake SSH is not the command it was typed in.
                    .filter(|(_, e)| wanted.is_none() || wanted == sign(e).map(|s| s.what))
                    .min_by_key(|(_, e)| (e.layer != event.layer, e.ts.abs_diff(event.ts)))
                    .map(|(at, _)| at);
                let twin = twin.and_then(|at| s.events.get_mut(at));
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
            let added = self.insert(missing);
            let logged = |e: &&ThreatEvent| matches!(e.layer, Layer::Canary | Layer::Ssh);
            self.lock().told.extend(added.iter().filter(logged).map(|e| e.id));
            changed.extend(added);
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
        // Nodes tell in turns, so a few of the latest nearly always have to change places, not all.
        let first = events.first().map_or(u64::MAX, |e| e.ts);
        let start = s.events.partition_point(|e| e.ts <= first);
        let in_order = start == s.events.len();
        s.events.extend(events.iter().cloned());
        if !in_order && let Some(late) = s.events.make_contiguous().get_mut(start..) {
            late.sort_by_key(|e| (e.ts, e.id));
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
        let ahead = s.nodes.iter().find(|n| &*n.id == id).and_then(|n| n.clock_ahead);
        let end = by_its_clock(now, ahead).saturating_sub(HOUR_MS);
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
        let told = &mut self.told;
        self.events.retain(|event| match held.get_mut(&event.node) {
            Some(extra) if *extra > 0 => {
                *extra -= 1;
                told.remove(&event.id);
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
        let hour = |n: &NodeView| {
            let there = by_its_clock(now, n.clock_ahead);
            // After a gap the page says how far back it knows, so only that part counts.
            let from = there.saturating_sub(HOUR_MS).max(n.history_from.unwrap_or(0));
            (Arc::clone(&n.id), (from, there + AHEAD_MS))
        };
        let hours: HashMap<Arc<str>, (u64, u64)> = self.nodes.iter().map(hour).collect();
        let first = hours.values().map(|(from, _)| *from).min().unwrap_or(now);
        let mut counts: HashMap<Arc<str>, Counts> = HashMap::new();
        for event in self.events.iter().rev().take_while(|e| e.ts >= first) {
            if hours.get(&event.node).is_some_and(|(from, to)| (*from..=*to).contains(&event.ts)) {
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

/// The present time on a node whose clock is `ahead` seconds ahead. Its events have that time.
pub fn by_its_clock(now: u64, ahead: Option<i64>) -> u64 {
    now.saturating_add_signed(ahead.unwrap_or(0).saturating_mul(1000))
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
    fn the_last_hour_of_a_node_ends_by_its_own_clock() {
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        let now = now_ms();
        let behind = now - 2 * HOUR_MS;
        fleet.update_node("a", |n| n.clock_ahead = Some(-2 * 3600));
        let at = |ts| event(ts, Layer::Waf, Verdict::Dropped);
        fleet.push_events(vec![at(behind - 2 * HOUR_MS), at(behind - 5_000), at(behind - 4_000)]);
        assert_eq!(fleet.watched(now)[0].hour.dropped, 2);
    }

    #[test]
    fn a_past_that_is_read_again_does_not_count_twice() {
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        let at = |ts| event(ts, Layer::DecoyService, Verdict::Trapped);
        // Two things can happen in the same instant.
        fleet.load_history("a", Some(0), vec![at(1), at(5), at(5), at(6)]);
        // How it ended is known only here.
        fleet.lock().events.back_mut().unwrap().verdict = Verdict::Dropped;
        fleet.read_again("a", 5, vec![at(5), at(5), at(5), at(6), at(7)]);
        let seen: Vec<_> = fleet.lock().events.iter().map(|e| (e.ts, e.verdict)).collect();
        let (trapped, dropped) = (Verdict::Trapped, Verdict::Dropped);
        assert_eq!(
            seen,
            [(1, trapped), (5, trapped), (5, trapped), (5, trapped), (6, dropped), (7, trapped)]
        );
    }

    /// What somebody types in the fake SSH is in the log. That it held a decoy key is not.
    #[test]
    fn a_decoy_key_is_not_lost_among_other_events_of_its_user() {
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        let of =
            |layer, kind: &str, ts| ThreatEvent { kind: kind.into(), ..event(ts, layer, Verdict::Trapped) };
        fleet.load_history("a", Some(0), vec![of(Layer::Ssh, "sudo_enum", 10_000)]);
        let told = || {
            vec![
                of(Layer::Canary, "aws_access_key", 9_996),
                of(Layer::Ssh, "ssh_pub_key", 10_003),
                of(Layer::Ssh, "sudo_enum", 10_000),
                of(Layer::Operator, "operator_ban_cidr", 10_500),
            ]
        };
        fleet.recall("a", told());
        fleet.recall("a", told());
        assert_eq!(fleet.event_count(), 4);
        let signs: Vec<String> = fleet.signs()["a"].iter().map(|s| s.what.clone()).collect();
        assert_eq!(signs, ["a decoy AWS key", "a decoy SSH key"]);
    }

    /// While the log cannot be read, its events come from the database.
    #[test]
    fn what_the_database_told_first_is_not_shown_twice() {
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        fleet.load_history("a", Some(0), Vec::new());
        let key =
            |ts, kind: &str| ThreatEvent { kind: kind.into(), ..event(ts, Layer::Canary, Verdict::Trapped) };
        let told =
            || vec![key(10_000, "aws_access_key"), key(10_400, "aws_access_key"), key(50_000, "api_key")];
        fleet.recall("a", told());
        let logged = |ts, kind: &str| ThreatEvent { path: Some("/x".into()), ..key(ts, kind) };
        let mut updates = fleet.subscribe();
        // The third was not in the database: the same person, at the same moment.
        fleet.push_events(vec![
            logged(10_001, "aws_access_key"),
            logged(10_401, "aws_access_key"),
            logged(10_402, "aws_access_key"),
        ]);
        let Ok(Update::Events(sent)) = updates.try_recv() else { panic!("events") };
        assert_eq!(sent.iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2, 4]);
        fleet.load_history("a", Some(0), vec![logged(50_001, "api_key"), logged(90_000, "api_key")]);
        fleet.recall("a", told());
        let seen: Vec<_> = fleet.lock().events.iter().map(|e| (e.ts, e.path.is_some())).collect();
        assert_eq!(seen, [(10_000, true), (10_400, true), (10_402, true), (50_000, true), (90_000, true)]);
        assert!(fleet.lock().told.is_empty());
        fleet.remove_node("a");
        assert_eq!(fleet.event_count(), 0);
    }

    /// The whole fleet waits while this goes on.
    #[test]
    fn a_long_report_during_an_attack_does_not_hold_everything_up() {
        let fleet = Fleet::new(false);
        let nodes: Vec<Arc<str>> = (0..10).map(|n| format!("n{n}").into()).collect();
        nodes.iter().for_each(|id| fleet.add_node(id));
        let of = |n: u64| ThreatEvent {
            node: Arc::clone(&nodes[n as usize % 10]),
            actor: format!("10.0.{}.{}", n >> 8, n & 255).into(),
            ..event(100_000 + n / 5, Layer::Waf, Verdict::Trapped)
        };
        fleet.load_history("n0", Some(0), (0..48_000).map(of).collect());
        let told: Vec<_> = (0..48_000).filter(|n| n % 10 == 0).map(of).collect();
        let began = std::time::Instant::now();
        for _ in 0..7 {
            fleet.recall("n0", told.clone());
        }
        let took = began.elapsed();
        assert_eq!(fleet.event_count(), 48_000);
        assert!(took < std::time::Duration::from_secs(1), "{took:?}");
    }

    /// A decoy key typed in the fake SSH is never in the log, so it is waited for as long as it is here.
    #[test]
    fn a_decoy_key_that_only_the_database_knows_does_not_slow_down_an_attack() {
        let fleet = Fleet::new(false);
        fleet.add_node("a");
        fleet.load_history("a", Some(0), Vec::new());
        fleet.recall("a", vec![event(1_000, Layer::Canary, Verdict::Trapped)]);
        assert_eq!(fleet.lock().told.len(), 1);
        let began = std::time::Instant::now();
        for batch in 0..200_u64 {
            let of = |n| event(100_000 + (batch * 200 + n) / 5, Layer::Waf, Verdict::Trapped);
            fleet.push_events((0..200).map(of).collect());
        }
        let took = began.elapsed();
        assert_eq!(fleet.event_count(), 40_001);
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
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
