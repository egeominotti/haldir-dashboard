//! Works out what an action will do on one node, before anything runs.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;

use serde::Serialize;

use super::mesh::Join;
use super::settings::Settings;
use super::target::Target;
use super::{Action, toml_edit};
use crate::keys::Keys;
use crate::lookup::lookup;
use crate::model::{Layer, Link, NodeView, ThreatEvent, Verdict, now_ms};
use crate::source::Source;
use crate::source::apply::Apply;
use crate::source::kernel::Load;
use crate::source::trouble::Trouble;
use crate::state::Fleet;

/// What one node is about to go through, in words a person can judge.
#[derive(Serialize)]
pub struct Step {
    pub node: String,
    pub effects: Vec<String>,
    pub warnings: Vec<String>,
    /// Why nothing can run here.
    pub problem: Option<String>,
    /// Lines that change in the configuration; `None` marks a jump.
    pub diff: Vec<Option<(char, String)>>,
    /// Haldir is down, so it has to be started, not reloaded.
    #[serde(skip)]
    pub(super) stopped: bool,
    /// Haldir runs, and does not answer.
    #[serde(skip)]
    pub(super) hangs: bool,
    #[serde(skip)]
    pub work: Work,
    /// Keys to hand over before the configuration changes.
    #[serde(skip)]
    pub join: Option<Join>,
    /// A policy for the kernel, which comes before the configuration too.
    #[serde(skip)]
    pub kernel: Option<Load>,
    #[serde(skip)]
    pub source: Arc<Source>,
    /// This computer as the node sees it, and the blocks there that cover it.
    #[serde(skip)]
    at_risk: Option<(IpAddr, Vec<Target>)>,
    /// Its firewall lets those in who are never blocked, also out of a network that is.
    #[serde(skip)]
    spares: bool,
}

#[derive(Clone)]
pub enum Work {
    /// Nothing more than the action itself.
    Plain,
    Edit {
        old: String,
        new: String,
        how: Apply,
        shadow: bool,
    },
    Version(String),
}

pub(super) type Problem = String;

pub async fn prepare(
    fleet: &Fleet,
    keys: Option<&Keys>,
    action: &Action,
    node: &str,
    source: Arc<Source>,
) -> Step {
    let mut step = Step {
        node: node.into(),
        effects: Vec::new(),
        warnings: Vec::new(),
        problem: None,
        diff: Vec::new(),
        stopped: false,
        hangs: false,
        work: Work::Plain,
        join: None,
        kernel: None,
        source,
        at_risk: None,
        spares: false,
    };
    let view = fleet.lock().nodes.iter().find(|n| &*n.id == node).cloned();
    step.problem = match view {
        None => Some("There is no node with this name.".into()),
        // With Haldir down but the server there, what can bring it back is allowed.
        Some(view) if view.link != Link::Live && !(view.stopped && action.is_first_aid()) => {
            let why = if view.hangs {
                "Haldir does not answer there. Restart it, go back a version or fix its configuration."
            } else if view.stopped {
                "Haldir is not running there. Start it, go back a version or fix its configuration."
            } else {
                "It is not answering, so nothing can be changed."
            };
            Some(why.into())
        }
        // Every command here was tried against these versions only.
        Some(view) if !view.supported && !matches!(action, Action::Update | Action::Rollback) => {
            Some(format!(
                "It runs Haldir {}, which this dashboard only watches.",
                view.version.as_deref().unwrap_or("of an unknown version")
            ))
        }
        Some(view) => {
            (step.stopped, step.hangs) = (view.stopped, view.hangs);
            step.at_risk = step.at_risk(fleet);
            step.spares = lifts_everywhere(&view);
            match step.fill(fleet, keys, action, &view).await {
                Ok(()) => step.comes_along(action, &view).await.err(),
                problem => problem.err(),
            }
        }
    };
    step
}

impl Step {
    /// Haldir always reads its whole file, also what somebody else wrote there and it did not know yet.
    async fn comes_along(&mut self, action: &Action, view: &NodeView) -> Result<(), Problem> {
        let starts = match (action, &self.work) {
            (Action::Restart, _) | (_, Work::Version(_) | Work::Edit { how: Apply::Restart, .. }) => true,
            (
                Action::Reload
                | Action::NewCanary { .. }
                | Action::Plant { .. }
                | Action::RevokeCanary { .. },
                _,
            )
            | (_, Work::Edit { .. }) => false,
            _ => return Ok(()),
        };
        if view.unread {
            // An edit was asked about its own text already.
            if starts && !matches!(self.work, Work::Edit { .. }) {
                self.settings().await.map_or(Ok(()), |settings| self.stays_connected(&settings))?;
            }
            self.warns(if starts {
                "Its file has other changes that Haldir has not read yet. They take effect too."
            } else {
                "Its file has other changes that Haldir has not read yet. Those that need no restart take effect too."
            });
        }
        if self.stopped || matches!(action, Action::Observe | Action::Enforce) {
            return Ok(());
        }
        let next = match &self.work {
            Work::Edit { shadow, .. } => Some(*shadow),
            _ => self.settings().await.ok().map(|s| s.shadow),
        };
        // `haldir status` would say what the file says.
        match (view.shadow, next) {
            (Some(true), Some(false)) => {
                self.warns("It only observes now. With this it starts to stop the threats it detects.");
            }
            (Some(false), Some(true)) => {
                self.warns("It stops threats now. With this it only observes, and lets them through.");
            }
            _ => {}
        }
        Ok(())
    }

    /// This computer, when a block there covers it: a firewall would cut the connection.
    fn at_risk(&self, fleet: &Fleet) -> Option<(IpAddr, Vec<Target>)> {
        let from = self.source.seen_from()?.to_canonical();
        let bans = fleet.bans(&self.node).into_iter().filter_map(|b| Target::parse(&b.target).ok());
        Some((from, bans.filter(|net| net.network().contains(&from)).collect()))
    }

    /// What on that server would refuse `from` when `net` is blocked there.
    fn walls(&self, settings: &Settings, from: IpAddr, net: Target) -> Vec<String> {
        let list = toml_edit::allowed(&settings.text);
        let mut walls = settings.walls();
        if list.iter().any(|one| one.covers(net)) {
            walls.clear();
        } else if list.iter().any(|one| one.network().contains(&from)) {
            // Before 0.3.8 a firewall got the whole network, whoever is never blocked inside it.
            walls.retain(|wall| !self.spares && wall.contains("firewall"));
        }
        walls
    }

    /// The blocks that are there do not cut this connection once Haldir works with these settings.
    pub(super) fn stays_connected(&self, settings: &Settings) -> Result<(), Problem> {
        let Some((from, bans)) = &self.at_risk else { return Ok(()) };
        for ban in bans {
            let walls = self.walls(settings, *from, *ban);
            if !walls.is_empty() {
                // Where its firewall stops those too, that list does not help.
                let known = toml_edit::allowed(&settings.text).iter().any(|net| net.network().contains(from));
                return Err(format!(
                    "{ban} is blocked there and includes {from}, the address this dashboard connects from: {} would \
                     cut the connection to the whole server. Unblock it{} first.",
                    walls.join(" and "),
                    if known { String::new() } else { format!(" or never block {from}") }
                ));
            }
        }
        Ok(())
    }

    pub(super) fn says(&mut self, text: impl Into<String>) {
        self.effects.push(text.into());
    }

    pub(super) fn warns(&mut self, text: impl Into<String>) {
        self.warnings.push(text.into());
    }

    async fn fill(
        &mut self,
        fleet: &Fleet,
        keys: Option<&Keys>,
        action: &Action,
        view: &NodeView,
    ) -> Result<(), Problem> {
        match action {
            Action::Lift { target, mesh, inside } => {
                self.lift(fleet, *target, *mesh, *inside, view);
                let settings = self.settings().await?;
                self.keepers(&settings, view);
            }
            Action::Ban { target, secs } => {
                let settings = self.settings().await?;
                self.ban(fleet, *target, secs.0, &settings, view)?;
            }
            Action::Allow { target } => self.allow(fleet, *target, view).await?,
            Action::Disallow { target } => {
                let settings = self.settings().await?;
                if !toml_edit::allowed(&settings.text).contains(target) {
                    return Err(format!("{target} is not on its list."));
                }
                self.says(format!("Haldir can stop {target} again. Traffic is not interrupted."));
                let place = lookup(fleet, *target).places.into_iter().find(|p| p.node == view.id);
                for ban in place.map(|p| p.bans).unwrap_or_default() {
                    self.warns(format!("It is stopped at once: {} is blocked.", ban.target));
                }
                let new = toml_edit::disallow(&settings.text, *target)?;
                self.edit(&settings, new).await?;
            }
            Action::Kernel { watch } => self.kernel(*watch, view).await?,
            Action::Tetragon { install } => self.tetragon(*install).await?,
            Action::Observe | Action::Enforce => self.switch(fleet, action == &Action::Observe, view).await?,
            Action::Configure { text, base } => {
                // This is also how a file with a mistake is repaired.
                let present = self.source.read_config().await.map_err(sentence)?;
                let settings = Settings::read(present.clone()).unwrap_or_else(|_| Settings::broken(present));
                if settings.digest() != *base {
                    return Err("The configuration changed since you opened it. Read it again, then repeat your change.".into());
                }
                self.edit(&settings, text.clone()).await?;
            }
            Action::RetryDeliveries => match view.dead_letters {
                Some(0) => return Err("It has no failed deliveries.".into()),
                _ => {
                    self.says("All failed deliveries go back in the queue and are tried again now.");
                    self.says("Those for blocks that already ended are dropped.");
                }
            },
            Action::TestAlert => {
                if !self.settings().await?.has_alerts() && !matches!(&*self.source, Source::Demo(_)) {
                    return Err("It has no alert channel. Set `enforce.alert_webhook_url` and \
                                `enforce.alert_format` in its configuration first."
                        .into());
                }
                self.says("Sends one test message to the alert channel set in its configuration.");
            }
            Action::NewCanary { .. } => {
                let settings = self.settings().await?;
                self.counts(&settings)?;
                self.says(if settings.shadow {
                    "Creates the decoy. This node only observes: whoever uses it is recorded, not stopped."
                } else {
                    "Creates the decoy. Whoever uses it is trapped or dropped."
                });
                self.says("Haldir reads its configuration again, to start using it.");
                self.says("Its value is shown once, here.");
            }
            Action::Plant { place } => {
                let settings = self.settings().await?;
                self.counts(&settings)?;
                if let Some(node) = self.source.remote() {
                    node.can_plant(*place).await.map_err(|why| sentence(why.text()))?;
                }
                self.says(format!(
                    "Writes three files with false credentials in {}: a backup of settings, a database file and a public key.",
                    place.dir()
                ));
                self.says("Nothing real is in them. Whoever tries those credentials on a site behind Haldir is noticed.");
                self.says("Haldir reads its configuration again, to start using them.");
                self.says("To take them away, delete the files and revoke the four new decoys.");
                if !matches!(place, super::Place::Root) {
                    self.warns("Anyone with a login on the server can read them.");
                }
            }
            Action::RevokeCanary { .. } => {
                let settings = self.settings().await?;
                self.counts(&settings)?;
                self.says("Haldir reads its configuration again, to forget it.");
                self.says("The decoy stops catching anyone. This cannot be undone.");
            }
            Action::Reload => {
                let settings = self.settings().await?;
                self.counts(&settings)?;
                if let Some(node) = self.source.remote() {
                    node.can_reload().await.map_err(|why| sentence(why.text()))?.map_err(sentence)?;
                }
                self.says("Haldir reads its configuration again. Traffic is not interrupted.");
            }
            Action::Restart => {
                self.needs_service().await?;
                self.would_start().await?;
                self.restarts();
            }
            Action::Link { members, port } => {
                let settings = self.settings().await?;
                self.link(&settings, members, port.0, keys).await?;
            }
            Action::Unlink { node, address } => {
                let settings = self.settings().await?;
                self.unlink(&settings, node, address, keys).await?;
            }
            Action::Update | Action::Rollback => self.version(action == &Action::Update).await?,
        }
        Ok(())
    }

    pub(super) async fn settings(&self) -> Result<Settings, Problem> {
        let text = self.source.read_config().await.map_err(sentence)?;
        Settings::read(text).map_err(|why| format!("Its configuration has a mistake. {why} Repair it first."))
    }

    /// A Haldir that runs with a broken file is only alive until its next start.
    pub(super) async fn would_start(&self) -> Result<(), Problem> {
        let Some(node) = self.source.remote() else { return Ok(()) };
        let text = self.source.read_config().await.map_err(sentence)?;
        node.check_config(&text).await.map_err(|why| {
            format!(
                "Haldir would not start again: its configuration has a mistake ({}). Repair it first.",
                why.text()
            )
        })?;
        Settings::read(text)?.is_seen()
    }

    fn lift(&mut self, fleet: &Fleet, target: Target, mesh: bool, inside: bool, view: &NodeView) {
        let place = lookup(fleet, target).places.into_iter().find(|p| p.node == view.id);
        let (bans, within, exempt) =
            place.map(|p| (p.bans, p.inside, p.exempt.is_some())).unwrap_or_default();
        let (own, around): (Vec<_>, Vec<_>) =
            bans.into_iter().partition(|b| Target::parse(&b.target) == Ok(target));
        let around: HashSet<String> = around.into_iter().map(|b| b.target).collect();
        self.says(match (own.is_empty(), around.is_empty() || exempt) {
            (true, _) => format!("{target} has no block of its own here. This makes sure of it."),
            (false, true) => format!("Haldir lets {target} in again at once."),
            (false, false) => format!("The block of {target} itself is lifted."),
        });
        if exempt && !around.is_empty() {
            self.says("It is never blocked here, so it gets in even though a network around it is blocked.");
        } else {
            self.warnings.extend(around.iter().map(|net| {
                format!(
                    "The network {net} around it is blocked too, so it stays blocked until that is lifted."
                )
            }));
        }
        match (within, inside) {
            (0, _) => {}
            (n, true) => self.says(format!("Also lifted: {}.", blocks(n, "inside it"))),
            (n, false) => self.warns(format!("Not lifted: {}.", blocks(n, "inside it"))),
        }
        if !view.peers.is_empty() {
            let peers = view.peers.join(", ");
            if mesh {
                self.says(format!("Its mesh peers are asked to do the same: {peers}."));
            } else {
                self.warns(format!("Its mesh peers keep blocking it: {peers}."));
            }
        }
        self.says("If it does the same thing again, it is stopped again.");
    }

    /// Before 0.3.8 Haldir only added blocks to these. Taking them away was not in its power.
    fn keepers(&mut self, settings: &Settings, view: &NodeView) {
        let places = settings.keepers();
        if places.is_empty() {
            return;
        }
        let places = places.join(", ");
        if lifts_everywhere(view) {
            self.says(format!("It is lifted from {places} too."));
        } else {
            self.warns(format!(
                "If the block was also sent to {places}, it stays there until it ends by itself. Haldir \
                 lifts it there too from version 0.3.8."
            ));
        }
    }

    pub(super) fn counts(&self, settings: &Settings) -> Result<(), Problem> {
        if settings.is_counting() || matches!(&*self.source, Source::Demo(_)) {
            return Ok(());
        }
        Err("Its metrics are off (observability.metrics_enabled), so nobody could tell whether Haldir took the change.".into())
    }

    fn ban(
        &mut self,
        fleet: &Fleet,
        target: Target,
        secs: u64,
        settings: &Settings,
        view: &NodeView,
    ) -> Result<(), Problem> {
        let list = toml_edit::allowed(&settings.text);
        if let Some(net) = list.iter().find(|net| net.covers(target)) {
            return Err(format!("{net} is on its list of who is never blocked."));
        }
        // Haldir keeps the block that lasts longer.
        let ends = now_ms() + secs * 1000;
        let place = lookup(fleet, target).places.into_iter().find(|p| p.node == view.id);
        for ban in place.map(|p| p.bans).unwrap_or_default() {
            let left = ban.expires.map(|at| at.saturating_sub(now_ms()) / 1000);
            let time =
                left.map_or_else(|| "for good".to_owned(), |secs| format!("for {} more", roughly(secs)));
            let longer = ban.expires.is_none_or(|at| at + 60_000 > ends);
            if Target::parse(&ban.target) != Ok(target) {
                self.says(format!("The network {} around it is already blocked {time}.", ban.target));
            } else if longer {
                return Err(format!("It is already blocked {time}. To make that shorter, unblock it first."));
            } else {
                self.says(format!("It is already blocked {time}. That becomes longer."));
            }
        }
        let from =
            self.source.seen_from().map(|ip| ip.to_canonical()).filter(|ip| target.network().contains(ip));
        let walls = settings.walls();
        if let Some(from) = from {
            let shut = self.walls(settings, from, target);
            if !shut.is_empty() {
                let known = list.iter().any(|net| net.network().contains(&from));
                return Err(format!(
                    "It includes {from}, the address this dashboard connects from, and {} would cut the connection \
                     to the whole server. {}",
                    shut.join(" and "),
                    if known {
                        "Before version 0.3.8 it does so to who is never blocked too. Choose a smaller network."
                            .to_owned()
                    } else {
                        format!("Never block {from} first, then try again.")
                    }
                ));
            }
        }
        let from = from.filter(|ip| !list.iter().any(|net| net.network().contains(ip)));
        self.says(format!("Everything from {target} is refused, usually within a second."));
        let spared = list.iter().any(|net| target.covers(*net));
        let mut places = settings.destinations();
        if spared && lifts_everywhere(view) {
            // It would stop there who is never blocked here.
            places.retain(|p| !walls.contains(p));
        }
        if !places.is_empty() {
            self.says(format!("The block is also sent to {}.", places.join(", ")));
        }
        let nodes = fleet.nodes();
        let watching =
            nodes.iter().filter(|n| n.shadow == Some(true) && view.peers.iter().any(|p| **p == *n.id));
        for peer in watching {
            self.warns(format!("{} only observes: it notes the block and stops nobody.", peer.id));
        }
        if view.shadow == Some(true) {
            self.warns("This node only observes, but a block made by hand really stops visitors.");
        }
        let proxies = settings.proxies().into_iter().filter(|p| overlap(*p, target));
        self.warnings.extend(proxies.map(|p| {
            format!("It overlaps {p}, a trusted proxy. Blocking a proxy can block every visitor behind it.")
        }));
        if let Some(from) = from {
            self.warns(format!("It includes {from}, the address this dashboard connects from."));
        }
        if target.is_wide() {
            self.warns("This is a very large network, with many people who did nothing.");
        } else if target.is_inside() {
            self.warns("This is a private address: often a proxy or another server of yours.");
        }
        let inside: Vec<String> =
            list.iter().filter(|net| target.covers(**net)).map(ToString::to_string).collect();
        if !inside.is_empty() {
            self.says(format!("Still let through, because they are never blocked: {}.", inside.join(", ")));
        }
        Ok(())
    }

    async fn allow(&mut self, fleet: &Fleet, target: Target, view: &NodeView) -> Result<(), Problem> {
        let settings = self.settings().await?;
        if let Some(net) = toml_edit::allowed(&settings.text).into_iter().find(|net| net.covers(target)) {
            return Err(match net == target {
                true => format!("{target} is already never blocked here."),
                false => format!("{target} is already never blocked here, as part of {net}."),
            });
        }
        self.says(format!("Haldir never stops {target} again, whatever it does. Its blocks are lifted."));
        self.says("Traffic is not interrupted.");
        if target.is_wide() {
            self.warns("This is a very large network: attackers inside it would never be stopped.");
        }
        if let Some(p) = settings.proxies().into_iter().find(|p| overlap(*p, target)) {
            self.warns(format!("It overlaps {p}, a trusted proxy."));
        }
        let day = now_ms().saturating_sub(DAY_MS);
        let of_target = |e: &&ThreatEvent| e.ts >= day && Target::parse(&e.actor) == Ok(target);
        let caught = fleet.lock().events.iter().filter(of_target).count();
        if caught > 20 {
            self.warns(format!(
                "It caused {caught} events in the last day. Make sure it is not an attacker."
            ));
        }
        self.keepers(&settings, view);
        let new = toml_edit::allow(&settings.text, target)?;
        self.edit(&settings, new).await
    }

    async fn switch(&mut self, fleet: &Fleet, observe: bool, view: &NodeView) -> Result<(), Problem> {
        let settings = self.settings().await?;
        if settings.shadow == observe {
            if view.unread && view.shadow == Some(!observe) {
                return Err(
                    "Its file says so already, and Haldir has not read it yet. Make it read its file again."
                        .into(),
                );
            }
            return Err(format!("It is already {}.", if observe { "observing" } else { "enforcing" }));
        }
        if observe {
            self.says("Haldir keeps detecting threats and lets them through.");
            self.warns("Attacks are not stopped until you switch back.");
            let stay = fleet.bans(&self.node).iter().filter(|b| b.verdict != Verdict::Seen).count();
            if stay > 0 {
                self.warns(format!(
                    "Observing does not lift what is already there: {}. Unblock whom you want to let in on the \
                     Bans screen.",
                    blocks(stay, "until they end")
                ));
            }
        } else {
            self.says("Haldir starts stopping the threats it detects.");
            let day = now_ms().saturating_sub(DAY_MS);
            let count = {
                let s = fleet.lock();
                let seen = s
                    .events
                    .iter()
                    // What the kernel saw inside the server is no visitor.
                    .filter(|e| e.layer != Layer::Kernel)
                    .filter(|e| *e.node == *self.node && e.ts >= day && e.verdict == Verdict::Seen);
                seen.map(|e| &*e.actor).collect::<HashSet<&str>>().len()
            };
            // A log that is not there, or not for long, says little about whom it would stop.
            let whole = view.live_events && view.history_from.is_some_and(|from| from <= day);
            if !whole {
                self.warns(
                    "Not all of its last day is known here, so look first at whom it would stop on the node.",
                );
            }
            self.warns(match count {
                0 if !whole => return self.switched(&settings, observe).await,
                0 => "In the last day it recorded nothing it would have stopped.".to_owned(),
                1 => {
                    "In the last day it would have stopped 1 address. Check it is not a customer.".to_owned()
                }
                n => format!(
                    "In the last day it would have stopped {n} addresses. Check they are not customers."
                ),
            });
        }
        self.switched(&settings, observe).await
    }

    async fn switched(&mut self, settings: &Settings, observe: bool) -> Result<(), Problem> {
        let new = toml_edit::observe(&settings.text, observe)?;
        self.edit(settings, new).await
    }
}

const DAY_MS: u64 = 86_400_000;

/// `1 block inside it`
fn blocks(n: usize, rest: &str) -> String {
    if n == 1 { format!("1 block {rest}") } else { format!("{n} blocks {rest}") }
}

/// `3 hours`, never shorter than it is.
fn roughly(secs: u64) -> String {
    let (n, unit) = match secs {
        0..=5_400 => (secs.div_ceil(60), "minute"),
        5_401..=129_600 => (secs.div_ceil(3600), "hour"),
        _ => (secs.div_ceil(86_400), "day"),
    };
    if n == 1 { format!("1 {unit}") } else { format!("{n} {unit}s") }
}

/// From 0.3.8 an unblock reaches firewalls and services too.
fn lifts_everywhere(view: &NodeView) -> bool {
    let version = view.version.as_deref().unwrap_or_default();
    let patch = version.strip_prefix("0.3.").map(|p| p.split(|c: char| !c.is_ascii_digit()).next());
    patch.flatten().and_then(|p| p.parse::<u32>().ok()).is_some_and(|p| p >= 8)
}

fn overlap(a: Target, b: Target) -> bool {
    a.covers(b) || b.covers(a)
}

/// Errors read as part of a sentence everywhere else.
pub fn sentence(text: String) -> String {
    // The name of a unit is written as it is.
    if text.split(' ').next().is_some_and(|word| word.trim_end_matches('.').contains('.')) {
        return format!("{}.", text.trim_end_matches('.'));
    }
    let mut chars = text.trim_end_matches('.').chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).chain(['.']).collect()).unwrap_or_default()
}

impl Source {
    /// The address the node sees this dashboard coming from.
    pub(super) fn seen_from(&self) -> Option<IpAddr> {
        match self {
            Self::Demo(_) => None,
            Self::Ssh(node) | Self::Local(node) => node.at().ok()?.from,
        }
    }

    pub(super) fn is_service(&self) -> bool {
        match self {
            Self::Demo(_) => true,
            Self::Ssh(node) | Self::Local(node) => node.at().is_ok_and(|at| at.service),
        }
    }

    pub async fn read_config(&self) -> Result<String, String> {
        match self {
            Self::Demo(node) => Ok(node.config()),
            Self::Ssh(node) | Self::Local(node) => node.read_config().await.map_err(Trouble::text),
        }
    }

    /// The latest release of Haldir.
    pub async fn newest_version(&self) -> Result<String, String> {
        match self {
            Self::Demo(_) => Err("a demo has no other version".into()),
            Self::Ssh(node) | Self::Local(node) => node.newest_version().await.map_err(Trouble::text),
        }
    }

    /// The running version and the one an update or a rollback leads to.
    pub(super) async fn other_version(&self, up: bool) -> Result<(String, String), String> {
        match self {
            Self::Demo(_) => Err("a demo has no other version".into()),
            Self::Ssh(node) | Self::Local(node) => node.other_version(up).await.map_err(Trouble::text),
        }
    }
}
