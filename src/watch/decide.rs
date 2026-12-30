//! Decides what is worth a message. No clock, no network: observations and the time go in, alerts
//! come out, one for each change.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::alert::{Alert, Problem};
use super::clocks::{Clocks, Here};
use super::intruder::Sign;
use super::versions::is_newer;

const MINUTE_MS: u64 = 60_000;
/// Nodes lost within this time of each other were lost together.
const TOGETHER_MS: u64 = 90_000;
/// Without observations for this long, the time that passed says nothing about the nodes.
const BLIND_MS: u64 = MINUTE_MS;
/// Mesh certificates are announced below this many days.
const CERTIFICATE_DAYS: i64 = 14;
const HOUR_MS: u64 = 60 * MINUTE_MS;
/// The same intruder with the same decoy is news again after this long.
const WEEK_MS: u64 = 7 * 24 * HOUR_MS;
/// Signs of intruders are told together when they come close to each other.
const SIGNS_EVERY_MS: u64 = 10 * MINUTE_MS;
/// Every node is asked for its clock within this time. When the one here was put right, its events seem to
/// be from another moment until then.
const ASKED_AGAIN_MS: u64 = 2 * MINUTE_MS;
/// Signs remembered. More of them are an attack that was told already.
const SIGNS: usize = 2_000;
/// Restarts in an hour that are not a coincidence.
const RESTARTS: u32 = 3;
/// A burst is this many threats in an hour, and this many times the usual.
const BURST: u32 = 200;
const BURST_TIMES: u32 = 10;
/// A clock that is wrong by more seconds is told again. The mesh refuses what such a node sends.
pub(super) const FAR_CLOCK: u64 = 300;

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
#[derive(Debug, Clone, Default)]
pub struct Seen {
    pub node: String,
    /// It is this computer, which answers itself without a network.
    pub local: bool,
    /// `None` while it answers.
    pub problem: Option<Problem>,
    /// What the watcher says about the problem.
    pub why: String,
    pub dead_letters: Option<u64>,
    pub shadow: Option<bool>,
    pub certificate_days: Option<i64>,
    /// Times Haldir ended by itself and was started again, in the last hour.
    pub crashes: u32,
    /// Bytes left, when they are few.
    pub disk_low: Option<u64>,
    pub log_refused: bool,
    /// Seconds its clock is ahead of this computer, and the same only when it is enough to matter.
    pub clock: Option<i64>,
    pub clock_ahead: Option<i64>,
    /// Two nodes with the same one are the same Haldir.
    pub same: Option<String>,
    /// It shares its blocks with other nodes.
    pub mesh: bool,
    /// A version of Haldir that is newer than the one there.
    pub newer: Option<String>,
    /// Where the configuration of a Haldir that still runs has a mistake.
    pub broken: Option<String>,
    /// Threats in the last hour, and in a usual one.
    pub hour: u32,
    pub usual: Option<u32>,
    pub signs: Vec<Sign>,
}

/// Something that is wrong for a while. It is told once, and is over after an hour without it.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Fault {
    since: u64,
    last: u64,
    told: bool,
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
    faults: Faults,
    /// Signs of intruders not told yet, and when the last were.
    signs: Vec<(String, String)>,
    /// What the kernel saw and was not told yet.
    inside: Vec<String>,
    signs_told: u64,
    /// The first look at this node. What intruders did before is not news.
    began: Option<u64>,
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
    /// Nobody wants to hear about intruders.
    #[serde(skip)]
    pub quiet: bool,
    #[serde(skip)]
    last: Option<u64>,
    /// Since when the clock says a time before the first look at some node, which it then took too late.
    #[serde(skip)]
    put_right: Option<u64>,
    nodes: BTreeMap<String, Track>,
    offline: Option<Offline>,
    /// Signs of intruders up to here are forgotten and not news.
    forgotten: u64,
    /// Who used what where, and when they last did.
    known: BTreeMap<String, u64>,
    /// What is wrong with this computer.
    faults: Faults,
    clocks: Clocks,
    told_version: Option<String>,
    #[serde(skip)]
    version_since: Option<u64>,
}

type Faults = BTreeMap<String, Fault>;

impl Decider {
    pub fn tick(&mut self, now: u64, seen: &[Seen]) -> Vec<Alert> {
        if self.last.is_none_or(|last| now < last || now - last > BLIND_MS) {
            self.after_a_gap(now);
        }
        self.last = Some(now);
        if let Some(at) = self.put_right.filter(|at| now - at >= ASKED_AGAIN_MS) {
            self.put_right = None;
            self.nodes.values_mut().for_each(|track| track.began = track.began.map(|began| began.min(at)));
        }
        self.nodes.retain(|name, _| seen.iter().any(|s| s.node == *name));
        for s in seen {
            let track = self.nodes.entry(s.node.clone()).or_default();
            track.observe(now, s);
            if self.quiet {
                track.forget_signs();
            } else if self.put_right.is_none() {
                track.remember(now, s, self.forgotten, &mut self.known);
            }
        }
        self.forget(now);
        let mut out = Vec::new();
        self.end_offline(now, &mut out);
        self.start_offline(now, seen, &mut out);
        let here = self.clocks.look(seen);
        if here != Here::Unknown
            && news(&mut self.faults, "clock", now, here != Here::Right, self.limits.grace)
            && let Here::Wrong(ahead) = here
        {
            out.push(Alert::OwnClock { ahead: -ahead });
        }
        let only = seen.len() == 1;
        for s in seen {
            let waits = self.offline.as_ref().is_some_and(|o| o.nodes.contains(&s.node));
            if let Some(track) = self.nodes.get_mut(&s.node) {
                if !waits {
                    track.connection(now, s, only, self.limits, &mut out);
                }
                if s.problem.is_none() {
                    track.condition(s, &mut out);
                    track.health(now, s, self.limits, &mut out);
                    track.clock(now, s, here, self.limits, &mut out);
                }
                track.intruders(now, s, &mut out);
            }
        }
        self.versions(now, seen, &mut out);
        out
    }

    /// Each version is told once, for all nodes together. For those that do not answer yet it waits.
    fn versions(&mut self, now: u64, seen: &[Seen], out: &mut Vec<Alert>) {
        let newer = seen.iter().find_map(|s| s.newer.clone());
        let is_news =
            |version: &String| self.told_version.as_ref().is_none_or(|told| is_newer(version, told));
        let Some(version) = newer.filter(is_news) else {
            self.version_since = None;
            return;
        };
        let since = *self.version_since.get_or_insert(now);
        if seen.iter().any(|s| s.problem.is_some()) && now.saturating_sub(since) < self.limits.grace {
            return;
        }
        let nodes = seen.iter().filter(|s| s.newer.is_some()).map(|s| s.node.clone()).collect();
        self.told_version = Some(version.clone());
        out.push(Alert::NewVersion { version, nodes });
    }

    fn forget(&mut self, now: u64) {
        self.known.retain(|_, last| now.saturating_sub(*last) < WEEK_MS);
        if let Some(more) = self.known.len().checked_sub(SIGNS).filter(|more| *more > 0) {
            let mut times: Vec<u64> = self.known.values().copied().collect();
            times.sort_unstable();
            self.forgotten = times.get(more - 1).copied().unwrap_or_default().max(self.forgotten);
            self.known.retain(|_, last| *last > self.forgotten);
        }
    }

    /// The computer slept or the program was stopped: problems have to last again from here.
    fn after_a_gap(&mut self, now: u64) {
        self.version_since = None;
        let is_ahead = self.nodes.values().any(|track| track.began.is_some_and(|began| began > now));
        self.put_right = is_ahead.then_some(now);
        // What began before the clock was set back goes back with it.
        let back = self.last.map_or(0, |last| last.saturating_sub(now));
        let faults = self.nodes.values_mut().flat_map(|track| track.faults.values_mut());
        for fault in faults.chain(self.faults.values_mut()).filter(|fault| !fault.told) {
            (fault.since, fault.last) = (now, now);
        }
        for track in self.nodes.values_mut() {
            track.bad_since = track.bad_since.map(|since| since.saturating_sub(back));
            track.live_since = track.live_since.map(|_| now);
            track.problem_since = now;
            if track.told.is_some() {
                track.blind = true;
            } else {
                track.bad_since = track.bad_since.map(|_| now);
            }
        }
        if let Some(offline) = &mut self.offline {
            offline.since = offline.since.saturating_sub(back);
            offline.over_since = offline.over_since.map(|_| now);
        }
    }

    fn start_offline(&mut self, now: u64, seen: &[Seen], out: &mut Vec<Alert>) {
        if self.offline.is_some() {
            return;
        }
        let far = |name: &String| !seen.iter().any(|s| s.local && s.node == *name);
        let open = || self.nodes.iter().filter(|(name, t)| t.told.is_none() && far(name));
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
        let others = seen.iter().filter(|s| !s.local).count().saturating_sub(nodes.len());
        out.push(Alert::AllLost { nodes: nodes.clone(), others, since: first });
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

/// True once, when something has been wrong for long enough.
fn news(faults: &mut Faults, what: &str, now: u64, wrong: bool, grace: u64) -> bool {
    if !wrong {
        if faults.get(what).is_some_and(|f| !f.told || now.abs_diff(f.last) > HOUR_MS) {
            faults.remove(what);
        }
        return false;
    }
    let fresh = || Fault { since: now, last: now, told: false };
    let fault = faults.entry(what.to_owned()).or_insert_with(fresh);
    // Everything here is saved when it changes: once a minute is enough.
    if now.abs_diff(fault.last) >= MINUTE_MS {
        fault.last = now;
    }
    let tell = !fault.told && now.saturating_sub(fault.since) >= grace;
    fault.told |= tell;
    tell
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

    /// Keeps the signs that were not seen before.
    fn remember(&mut self, now: u64, seen: &Seen, forgotten: u64, known: &mut BTreeMap<String, u64>) {
        let began = *self.began.get_or_insert(now);
        // Events stay in memory longer than signs are remembered.
        let from = began.max(forgotten + 1).max(now.saturating_sub(WEEK_MS) + 1);
        for sign in seen.signs.iter().filter(|s| s.at >= from) {
            let last = known.insert(format!("{} {} {}", seen.node, sign.who, sign.what), sign.at);
            if last.is_none() && !sign.inside {
                self.signs.push((sign.who.clone(), sign.what.clone()));
            } else if last.is_none() && !self.inside.contains(&sign.what) {
                self.inside.push(sign.what.clone());
            }
        }
    }

    fn forget_signs(&mut self) {
        self.signs.clear();
        self.inside.clear();
        self.began = None;
    }

    fn intruders(&mut self, now: u64, seen: &Seen, out: &mut Vec<Alert>) {
        let nothing = self.signs.is_empty() && self.inside.is_empty();
        if nothing || now.abs_diff(self.signs_told) < SIGNS_EVERY_MS {
            return;
        }
        self.signs_told = now;
        let node = || seen.node.clone();
        if !self.inside.is_empty() {
            out.push(Alert::Inside { node: node(), what: std::mem::take(&mut self.inside) });
        }
        if !self.signs.is_empty() {
            out.push(Alert::Intruder { node: node(), who: std::mem::take(&mut self.signs) });
        }
    }

    /// What is wrong with a node that still answers.
    fn health(&mut self, now: u64, seen: &Seen, limits: Limits, out: &mut Vec<Alert>) {
        let node = || seen.node.clone();
        if self.news("restarts", now, seen.crashes >= RESTARTS, 0) {
            out.push(Alert::Restarting { node: node(), times: seen.crashes });
        }
        if self.news("disk", now, seen.disk_low.is_some(), 0) {
            out.push(Alert::DiskLow { node: node(), free: seen.disk_low.unwrap_or_default() });
        }
        if self.news("log", now, seen.log_refused, limits.grace) {
            out.push(Alert::Blind { node: node() });
        }
        if self.news("configuration", now, seen.broken.is_some(), limits.grace) {
            out.push(Alert::BrokenConfig { node: node(), at: seen.broken.clone().unwrap_or_default() });
        }
        let usual = seen.usual.unwrap_or(u32::MAX);
        let burst = seen.hour >= BURST && seen.hour / BURST_TIMES >= usual;
        if self.news("burst", now, burst, 0) {
            out.push(Alert::Burst { node: node(), hour: seen.hour, usual });
        }
    }

    fn clock(&mut self, now: u64, seen: &Seen, here: Here, limits: Limits, out: &mut Vec<Alert>) {
        let wrong = seen.clock_ahead.filter(|_| !matches!(here, Here::Wrong(_)));
        let is_far = wrong.is_some_and(|ahead| ahead.unsigned_abs() > FAR_CLOCK);
        let far = self.news("clock far", now, is_far, limits.grace);
        if self.news("clock", now, wrong.is_some(), limits.grace) || far {
            let ahead = wrong.unwrap_or_default();
            out.push(Alert::Clock { node: seen.node.clone(), ahead, mesh: seen.mesh });
        }
    }

    fn news(&mut self, what: &str, now: u64, wrong: bool, grace: u64) -> bool {
        news(&mut self.faults, what, now, wrong, grace)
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
