//! Decides what is worth a message. No clock, no network: observations and the time go in, alerts
//! come out, one for each change.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::alert::{Alert, Problem};

const MINUTE_MS: u64 = 60_000;
/// Nodes lost within this time of each other were lost together.
const TOGETHER_MS: u64 = 90_000;
/// Without observations for this long, the time that passed says nothing about the nodes.
const BLIND_MS: u64 = MINUTE_MS;
/// Mesh certificates are announced below this many days.
const CERTIFICATE_DAYS: i64 = 14;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// How long a problem lasts before it is worth a message. Restarts and updates are shorter.
    pub grace: u64,
    /// How long a node answers before it counts as back.
    pub steady: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self { grace: 3 * MINUTE_MS, steady: MINUTE_MS }
    }
}

/// One node as it looks now.
#[derive(Debug, Clone)]
pub struct Seen {
    pub node: String,
    /// `None` while it answers.
    pub problem: Option<Problem>,
    /// What the watcher says about the problem.
    pub why: String,
    pub dead_letters: Option<u64>,
    pub shadow: Option<bool>,
    pub certificate_days: Option<i64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Track {
    problem: Option<Problem>,
    /// Start of the present kind of problem.
    problem_since: u64,
    /// Short returns do not reset it, so a node that comes and goes is still noticed.
    bad_since: Option<u64>,
    live_since: Option<u64>,
    /// The problem last announced.
    told: Option<Problem>,
    /// Part of the absence was not observed.
    blind: bool,
    /// How many failures the last message counted.
    letters: u64,
    told_certificate: bool,
    told_expired: bool,
    told_observing: bool,
    shadow: Option<bool>,
}

/// Every node lost at the same moment: most likely this computer is the one offline.
#[derive(Debug, Serialize, Deserialize)]
struct Offline {
    since: u64,
    nodes: Vec<String>,
    /// First proof that the network works again.
    over_since: Option<u64>,
}

/// What was seen and what was already said. Saved, so a restart does not repeat messages.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Decider {
    #[serde(skip)]
    pub limits: Limits,
    #[serde(skip)]
    last: Option<u64>,
    nodes: BTreeMap<String, Track>,
    offline: Option<Offline>,
}

impl Decider {
    pub fn tick(&mut self, now: u64, seen: &[Seen]) -> Vec<Alert> {
        if self.last.is_none_or(|last| now < last || now - last > BLIND_MS) {
            self.after_a_gap(now);
        }
        self.last = Some(now);
        self.nodes.retain(|name, _| seen.iter().any(|s| s.node == *name));
        for s in seen {
            self.nodes.entry(s.node.clone()).or_default().observe(now, s);
        }
        let mut out = Vec::new();
        self.end_offline(now, &mut out);
        self.start_offline(now, seen, &mut out);
        let only = seen.len() == 1;
        for s in seen {
            let waits = self.offline.as_ref().is_some_and(|o| o.nodes.contains(&s.node));
            if let Some(track) = self.nodes.get_mut(&s.node) {
                if !waits {
                    track.connection(now, s, only, self.limits, &mut out);
                }
                if s.problem.is_none() {
                    track.condition(s, &mut out);
                }
            }
        }
        out
    }

    /// The computer slept or the program was stopped: problems have to last again from here.
    fn after_a_gap(&mut self, now: u64) {
        for track in self.nodes.values_mut() {
            track.live_since = track.live_since.map(|_| now);
            track.problem_since = now;
            if track.told.is_some() {
                track.blind = true;
            } else {
                track.bad_since = track.bad_since.map(|_| now);
            }
        }
        if let Some(offline) = &mut self.offline {
            offline.over_since = offline.over_since.map(|_| now);
        }
    }

    fn start_offline(&mut self, now: u64, seen: &[Seen], out: &mut Vec<Alert>) {
        if self.offline.is_some() {
            return;
        }
        let open = || self.nodes.iter().filter(|(_, t)| t.told.is_none());
        let since: Vec<u64> = open()
            .filter(|(_, t)| t.problem == Some(Problem::Unreachable))
            .filter_map(|(_, t)| t.bad_since)
            .collect();
        let (Some(first), Some(last)) = (since.iter().min().copied(), since.iter().max().copied()) else {
            return;
        };
        let all = since.len() == open().count();
        if since.len() < 2
            || !all
            || last - first > TOGETHER_MS
            || now.saturating_sub(first) < self.limits.grace
        {
            return;
        }
        let nodes: Vec<String> = open().map(|(name, _)| name.clone()).collect();
        for name in &nodes {
            if let Some(track) = self.nodes.get_mut(name) {
                track.told = Some(Problem::Unreachable);
            }
        }
        out.push(Alert::AllLost { nodes: nodes.clone(), others: seen.len() - nodes.len(), since: first });
        self.offline = Some(Offline { since: first, nodes, over_since: None });
    }

    /// When the network is back, one message says who answers and who does not.
    fn end_offline(&mut self, now: u64, out: &mut Vec<Alert>) {
        let Some(offline) = &mut self.offline else { return };
        let tracks = &self.nodes;
        offline.nodes.retain(|name| tracks.contains_key(name));
        let steady = |name: &String| tracks.get(name).is_some_and(|t| t.steady(now, self.limits));
        let (back, missing): (Vec<String>, Vec<String>) = offline.nodes.iter().cloned().partition(steady);
        // A server that answers, even without Haldir, proves the network works.
        let reached = |name: &String| {
            let track = tracks.get(name);
            track.is_some_and(|t| t.problem.is_some_and(|p| p != Problem::Unreachable))
        };
        if offline.nodes.is_empty() {
            self.offline = None;
            return;
        }
        if back.is_empty() && !missing.iter().any(reached) {
            offline.over_since = None;
            return;
        }
        let over = *offline.over_since.get_or_insert(now);
        if !missing.is_empty() && now.saturating_sub(over) < self.limits.grace {
            return;
        }
        let returned = |name: &String| tracks.get(name).and_then(|t| t.live_since);
        let until = back.iter().filter_map(returned).min().unwrap_or(over);
        let blind = offline.nodes.iter().any(|n| tracks.get(n).is_some_and(|t| t.blind));
        let away = until.saturating_sub(offline.since);
        self.offline = None;
        for name in &back {
            if let Some(track) = self.nodes.get_mut(name) {
                track.recovered();
            }
        }
        out.push(Alert::FoundAgain { back, missing, away, blind });
    }
}

impl Track {
    fn observe(&mut self, now: u64, seen: &Seen) {
        match seen.problem {
            None => {
                self.live_since.get_or_insert(now);
                self.problem = None;
            }
            Some(problem) => {
                self.live_since = None;
                self.bad_since.get_or_insert(now);
                if self.problem != Some(problem) {
                    self.problem = Some(problem);
                    self.problem_since = now;
                }
            }
        }
    }

    fn steady(&self, now: u64, limits: Limits) -> bool {
        self.live_since.is_some_and(|since| now.saturating_sub(since) >= limits.steady)
    }

    fn recovered(&mut self) {
        self.told = None;
        self.bad_since = None;
        self.blind = false;
    }

    /// Lost, lost in another way, or back.
    fn connection(&mut self, now: u64, seen: &Seen, only: bool, limits: Limits, out: &mut Vec<Alert>) {
        let node = || seen.node.clone();
        let Some(problem) = seen.problem else {
            if self.steady(now, limits) {
                let (from, to) = (self.bad_since, self.live_since);
                if self.told.is_some() {
                    let away = to.unwrap_or(now).saturating_sub(from.unwrap_or(now));
                    out.push(Alert::Back { node: node(), away, blind: self.blind });
                }
                self.recovered();
            }
            return;
        };
        let since = match self.told {
            None => self.bad_since.unwrap_or(now),
            Some(told) if told != problem => self.problem_since,
            Some(_) => return,
        };
        if now.saturating_sub(since) >= limits.grace {
            self.told = Some(problem);
            out.push(Alert::Lost { node: node(), problem, why: seen.why.clone(), since, only });
        }
    }

    /// What a node that answers says about itself.
    fn condition(&mut self, seen: &Seen, out: &mut Vec<Alert>) {
        let node = || seen.node.clone();
        if let Some(count) = seen.dead_letters {
            // Told again when it gets ten times worse, not at every step.
            if count > 0 && (self.letters == 0 || count / 10 >= self.letters) {
                out.push(Alert::Undelivered { node: node(), count });
                self.letters = count;
            } else if count == 0 {
                self.letters = 0;
            }
        }
        if let Some(shadow) = seen.shadow {
            if shadow && self.shadow == Some(false) {
                self.told_observing = true;
                out.push(Alert::Observing { node: node() });
            } else if !shadow && self.told_observing {
                self.told_observing = false;
                out.push(Alert::Enforcing { node: node() });
            }
            self.shadow = Some(shadow);
        }
        if let Some(days) = seen.certificate_days {
            let soon = days < CERTIFICATE_DAYS;
            let expired = days < 0;
            if (soon && !self.told_certificate) || (expired && !self.told_expired) {
                out.push(Alert::Certificate { node: node(), days });
            }
            self.told_certificate = soon;
            self.told_expired = expired;
        }
    }
}
