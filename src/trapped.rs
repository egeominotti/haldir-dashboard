//! Who is in the trap right now, and what got them there.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde::Serialize;

use crate::model::{Ban, Layer, ThreatEvent, Verdict};
use crate::query::{self, class_of};
use crate::state::Fleet;

const MAX: usize = 300;

#[derive(Debug, Serialize)]
pub struct Trapped {
    pub total: usize,
    pub ai_agents: usize,
    /// When the next one gets out.
    pub next: Option<u64>,
    /// Most recently caught first.
    pub agents: Vec<Agent>,
    /// Nodes not included because they did not answer.
    pub missing: Vec<Arc<str>>,
}

#[derive(Debug, Serialize)]
pub struct Agent {
    pub actor: String,
    pub class: Arc<str>,
    pub places: Vec<Place>,
    /// Latest event that trapped it, if it is still in memory.
    pub caught: Option<ThreatEvent>,
    pub count: usize,
    /// Parts of the deception it has touched.
    pub layers: Vec<Layer>,
}

#[derive(Debug, Serialize)]
pub struct Place {
    pub node: Arc<str>,
    /// `None` when it never gets out.
    pub until: Option<u64>,
}

fn is_ai(agent: &Agent) -> bool {
    &*agent.class == "ai_agent"
}

pub fn trapped(fleet: &Fleet) -> Trapped {
    let query::Bans { bans, missing } = query::bans(fleet);
    let mut held: BTreeMap<String, Vec<Place>> = BTreeMap::new();
    for Ban { node, target, expires, .. } in bans.into_iter().filter(|b| b.verdict == Verdict::Trapped) {
        held.entry(target).or_default().push(Place { node, until: expires });
    }
    let state = fleet.lock();
    let mut events: HashMap<&str, Vec<&ThreatEvent>> = HashMap::new();
    for e in state.events.iter().filter(|e| e.verdict.is_threat() && held.contains_key(&*e.actor)) {
        events.entry(&*e.actor).or_default().push(e);
    }
    let mut agents: Vec<Agent> = held
        .iter_mut()
        .map(|(actor, places)| {
            let seen = events.remove(actor.as_str()).unwrap_or_default();
            let mut layers: Vec<Layer> = seen.iter().map(|e| e.layer).collect();
            layers.sort();
            layers.dedup();
            Agent {
                actor: actor.clone(),
                class: class_of(&seen),
                places: std::mem::take(places),
                caught: seen.iter().rev().find(|e| e.verdict == Verdict::Trapped).map(|e| (*e).clone()),
                count: seen.len(),
                layers,
            }
        })
        .collect();
    let at = |a: &Agent| a.caught.as_ref().map(|e| e.ts);
    agents.sort_by(|a, b| at(b).cmp(&at(a)).then_with(|| a.actor.cmp(&b.actor)));
    let (total, ai_agents) = (agents.len(), agents.iter().filter(|a| is_ai(a)).count());
    // One who is held on two nodes gets out with the last of them.
    let out = |a: &Agent| a.places.iter().map(|p| p.until).collect::<Option<Vec<_>>>()?.into_iter().max();
    let next = agents.iter().filter_map(out).min();
    // The page can show AI agents alone, so none of the latest is left out.
    let (mut ai, mut others) = (0, 0);
    agents.retain(|a| {
        let n = if is_ai(a) { &mut ai } else { &mut others };
        *n += 1;
        *n <= MAX
    });
    Trapped { total, ai_agents, next, agents, missing }
}
