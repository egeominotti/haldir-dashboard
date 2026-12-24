//! In-memory state of the whole fleet. The only place where events, nodes and bans live.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use tokio::sync::broadcast;

use crate::model::{Ban, Counts, Link, NodeView, ThreatEvent, now_ms};

/// Events kept across the fleet. Older ones stay on the nodes.
pub const MAX_EVENTS: usize = 50_000;
/// Events sent to a browser when it connects.
const SNAPSHOT_EVENTS: usize = 500;
const HOUR_MS: u64 = 3_600_000;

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
        let excess = s.events.len().saturating_sub(MAX_EVENTS);
        s.events.drain(..excess);
        // What was dropped to stay within the limit is no longer covered.
        if excess > 0
            && let Some(oldest) = s.events.front().map(|e| e.ts)
        {
            for node in &mut s.nodes {
                node.history_from = node.history_from.map(|from| from.max(oldest));
            }
        }
        events
    }

    pub fn nodes(&self) -> Vec<NodeView> {
        self.lock().nodes.clone()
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
    a.maze_pages = b.maze_pages;
    a == *b
}

impl State {
    fn count_last_hour(&mut self, now: u64) {
        let from = now.saturating_sub(HOUR_MS);
        let mut counts: HashMap<Arc<str>, Counts> = HashMap::new();
        for event in self.events.iter().rev().take_while(|e| e.ts >= from) {
            counts.entry(Arc::clone(&event.node)).or_default().add(event.verdict);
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
