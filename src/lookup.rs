//! Everything known about one address: where it is stopped, why, and where it never will be.

use std::sync::Arc;

use serde::Serialize;

use crate::actions::target::Target;
use crate::model::{Ban, Link, ThreatEvent, Verdict, now_ms};
use crate::state::Fleet;

#[derive(Debug, Serialize)]
pub struct Lookup {
    pub target: Target,
    pub places: Vec<Place>,
}

#[derive(Debug, Serialize)]
pub struct Place {
    pub node: Arc<str>,
    /// False when nothing below can be trusted, because the node does not answer.
    pub live: bool,
    /// Bans that stop it here, its own or of a network around it.
    pub bans: Vec<Ban>,
    /// For a network: how many addresses and smaller networks in it are stopped.
    pub inside: usize,
    /// The entry of the allowlist that covers it.
    pub exempt: Option<String>,
    /// The last time it was stopped here, if still in memory.
    pub stopped: Option<ThreatEvent>,
    /// Start of the events in memory.
    pub since: Option<u64>,
}

pub fn lookup(fleet: &Fleet, target: Target) -> Lookup {
    let covers = |text: &str| Target::parse(text).is_ok_and(|net| net.covers(target));
    let now = now_ms();
    let name = target.to_string();
    let s = fleet.lock();
    let places = s.nodes.iter().map(|n| {
        let current = |b: &&Ban| b.expires.is_none_or(|at| at > now);
        let bans = || s.bans.get(&n.id).into_iter().flatten().filter(current);
        let within =
            |b: &&Ban| !covers(&b.target) && Target::parse(&b.target).is_ok_and(|net| target.covers(net));
        let stops = |e: &&ThreatEvent| {
            matches!(e.verdict, Verdict::Trapped | Verdict::Dropped) && *e.actor == *name && e.node == n.id
        };
        Place {
            node: Arc::clone(&n.id),
            // Connected, and its list of bans was read.
            live: n.link == Link::Live && s.bans.contains_key(&n.id),
            bans: bans().filter(|b| covers(&b.target)).cloned().collect(),
            inside: bans().filter(within).count(),
            exempt: n.allowlist.iter().find(|net| covers(net)).cloned(),
            stopped: s.events.iter().rev().find(stops).cloned(),
            since: n.history_from,
        }
    });
    Lookup { target, places: places.collect() }
}
