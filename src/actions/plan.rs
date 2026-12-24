//! Works out what an action will do on one node, before anything runs.

use std::collections::HashSet;
use std::net::IpAddr;
use std::sync::Arc;

use serde::Serialize;

use super::settings::Settings;
use super::target::Target;
use super::{Action, toml_edit};
use crate::lookup::lookup;
use crate::model::{Link, NodeView, Verdict, now_ms};
use crate::source::Source;
use crate::source::apply::Apply;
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
    #[serde(skip)]
    pub work: Work,
    #[serde(skip)]
    pub source: Arc<Source>,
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

type Problem = String;

pub async fn prepare(fleet: &Fleet, action: &Action, node: &str, source: Arc<Source>) -> Step {
    let mut step = Step {
        node: node.into(),
        effects: Vec::new(),
        warnings: Vec::new(),
        problem: None,
        diff: Vec::new(),
        work: Work::Plain,
        source,
    };
    let view = fleet.lock().nodes.iter().find(|n| &*n.id == node).cloned();
    step.problem = match view {
        None => Some("There is no node with this name.".into()),
        Some(view) if view.link != Link::Live => {
            Some("It is not answering, so nothing can be changed.".into())
        }
        // Every command here was tried against these versions only.
        Some(view) if !view.supported && !matches!(action, Action::Update | Action::Rollback) => {
            Some(format!(
                "It runs Haldir {}, which this dashboard only watches.",
                view.version.as_deref().unwrap_or("of an unknown version")
            ))
        }
        Some(view) => step.fill(fleet, action, &view).await.err(),
    };
    step
}

impl Step {
    fn says(&mut self, text: impl Into<String>) {
        self.effects.push(text.into());
    }

    fn warns(&mut self, text: impl Into<String>) {
        self.warnings.push(text.into());
    }

    async fn fill(&mut self, fleet: &Fleet, action: &Action, view: &NodeView) -> Result<(), Problem> {
        match action {
            Action::Lift { target, mesh } => self.lift(fleet, *target, *mesh, view),
            Action::Ban { target, .. } => {
                let settings = self.settings().await?;
                self.ban(*target, &settings, view)?;
            }
            Action::Allow { target } => self.allow(fleet, *target).await?,
            Action::Disallow { target } => {
                let settings = self.settings().await?;
                if !toml_edit::allowed(&settings.text).contains(target) {
                    return Err(format!("{target} is not on its list."));
                }
                self.says(format!("Haldir can stop {target} again. Traffic is not interrupted."));
                let new = toml_edit::disallow(&settings.text, *target)?;
                self.edit(&settings, new)?;
            }
            Action::Observe | Action::Enforce => self.switch(fleet, action == &Action::Observe).await?,
            Action::Configure { text, base } => {
                let settings = self.settings().await?;
                if settings.digest() != *base {
                    return Err("The configuration changed since you opened it. Open it again.".into());
                }
                self.edit(&settings, text.clone())?;
            }
            Action::RetryDeliveries => match view.dead_letters {
                Some(0) => return Err("It has no failed deliveries.".into()),
                _ => self.says("All failed deliveries go back in the queue and are tried again now."),
            },
            Action::TestAlert => {
                self.says("Sends one test message to the alert channel set in its configuration.")
            }
            Action::NewCanary { .. } => {
                self.says("Creates the decoy. Whoever uses it is trapped or dropped.");
                self.says("Its value is shown once, here.");
            }
            Action::RevokeCanary { .. } => {
                self.says("The decoy stops catching anyone. This cannot be undone.");
            }
            Action::Reload => self.says("Haldir reads its configuration again. Traffic is not interrupted."),
            Action::Restart => {
                self.needs_service()?;
                self.restarts();
            }
            Action::Update | Action::Rollback => self.version(action == &Action::Update).await?,
        }
        Ok(())
    }

    async fn settings(&self) -> Result<Settings, Problem> {
        let text = self.source.read_config().await.map_err(sentence)?;
        Settings::read(text)
    }

    fn lift(&mut self, fleet: &Fleet, target: Target, mesh: bool, view: &NodeView) {
        let found = lookup(fleet, target);
        let bans = found.places.into_iter().find(|p| p.node == view.id).map(|p| p.bans).unwrap_or_default();
        let (own, around): (Vec<_>, Vec<_>) =
            bans.into_iter().partition(|b| Target::parse(&b.target) == Ok(target));
        if own.is_empty() {
            self.says(format!("{target} has no block of its own here. This makes sure of it."));
        } else {
            self.says(format!("{target} can reach the site again at once."));
        }
        self.warnings.extend(around.iter().map(|b| {
            format!(
                "The network {} around it is blocked too, so it stays blocked until that is lifted.",
                b.target
            )
        }));
        if mesh && !view.peers.is_empty() {
            self.says(format!("Its mesh peers are asked to do the same: {}.", view.peers.join(", ")));
        }
        self.says("If it does the same thing again, it is stopped again.");
    }

    fn ban(&mut self, target: Target, settings: &Settings, view: &NodeView) -> Result<(), Problem> {
        let list = toml_edit::allowed(&settings.text);
        if let Some(net) = list.iter().find(|net| net.covers(target)) {
            return Err(format!("{net} is on its list of who is never blocked."));
        }
        self.says(format!("Everything from {target} is refused, usually within a second."));
        let places = settings.destinations();
        if !places.is_empty() {
            self.says(format!("The block is also sent to {}.", places.join(", ")));
        }
        if view.shadow == Some(true) {
            self.warns("This node only observes, but a block made by hand really stops visitors.");
        }
        let proxies = settings.proxies().into_iter().filter(|p| overlap(*p, target));
        self.warnings.extend(proxies.map(|p| {
            format!("It overlaps {p}, a trusted proxy. Blocking a proxy can block every visitor behind it.")
        }));
        if let Some(from) = self.source.seen_from().filter(|ip| target.network().contains(ip)) {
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

    async fn allow(&mut self, fleet: &Fleet, target: Target) -> Result<(), Problem> {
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
        let caught = fleet.lock().events.iter().filter(|e| Target::parse(&e.actor) == Ok(target)).count();
        if caught > 20 {
            self.warns(format!(
                "It caused {caught} events in the last day. Make sure it is not an attacker."
            ));
        }
        let new = toml_edit::allow(&settings.text, target)?;
        self.edit(&settings, new)
    }

    async fn switch(&mut self, fleet: &Fleet, observe: bool) -> Result<(), Problem> {
        let settings = self.settings().await?;
        if settings.shadow == observe {
            return Err(format!("It is already {}.", if observe { "observing" } else { "enforcing" }));
        }
        if observe {
            self.says("Haldir keeps detecting threats and lets them through.");
            self.warns("Attacks are not stopped until you switch back.");
        } else {
            self.says("Haldir starts stopping the threats it detects.");
            let day = now_ms().saturating_sub(86_400_000);
            let s = fleet.lock();
            let seen = s
                .events
                .iter()
                .filter(|e| *e.node == *self.node && e.ts >= day && e.verdict == Verdict::Seen);
            let actors: HashSet<&str> = seen.map(|e| &*e.actor).collect();
            let count = actors.len();
            drop(s);
            self.warns(match count {
                0 => "In the last day it recorded nothing it would have stopped.".to_owned(),
                1 => {
                    "In the last day it would have stopped 1 address. Check it is not a customer.".to_owned()
                }
                n => format!(
                    "In the last day it would have stopped {n} addresses. Check they are not customers."
                ),
            });
        }
        let new = toml_edit::observe(&settings.text, observe)?;
        self.edit(&settings, new)
    }

    fn edit(&mut self, old: &Settings, new: String) -> Result<(), Problem> {
        if old.text == new {
            return Err("Nothing changes.".into());
        }
        let next = Settings::read(new)?;
        if next.sentinel && !next.shadow && (!old.sentinel || old.shadow) {
            return Err(
                "Sentinel is experimental. The dashboard does not run it on an enforcing node.".into()
            );
        }
        let restart = toml_edit::needs_restart(&old.text, &next.text).unwrap_or_default();
        let how = if restart.is_empty() { Apply::Reload } else { Apply::Restart };
        if how == Apply::Restart {
            self.needs_service()?;
            self.says(format!("Haldir has to start again, because of: {}.", restart.join(", ")));
            self.restarts();
        }
        self.says("The current file is kept next to it. If Haldir does not take the new one, it goes back.");
        self.diff = toml_edit::diff(&old.text, &next.text);
        self.work = Work::Edit { old: old.text.clone(), shadow: next.shadow, new: next.text, how };
        Ok(())
    }

    fn needs_service(&self) -> Result<(), Problem> {
        if self.source.is_service() {
            Ok(())
        } else {
            Err("Haldir does not run as a systemd service here, so it has to be restarted by hand.".into())
        }
    }

    fn restarts(&mut self) {
        self.says("Haldir stops for a few seconds. Saved blocks come back with it.");
        self.warns("While it is down, what visitors get depends on the proxy in front of it.");
    }

    async fn version(&mut self, up: bool) -> Result<(), Problem> {
        self.needs_service()?;
        let (from, to) = self.source.other_version(up).await.map_err(sentence)?;
        if up {
            self.says(format!(
                "Haldir goes from {from} to {to}. The node downloads the release and checks it."
            ));
            self.says("The current version is kept, to go back to.");
        } else {
            self.says(format!("Haldir goes back from {from} to {to}."));
        }
        self.restarts();
        if !to.starts_with("0.3.") {
            self.warns(format!(
                "This dashboard was made for Haldir 0.3. With {to} it will only watch this node."
            ));
        }
        self.work = Work::Version(to);
        Ok(())
    }
}

fn overlap(a: Target, b: Target) -> bool {
    a.covers(b) || b.covers(a)
}

/// Errors read as part of a sentence everywhere else.
pub fn sentence(text: String) -> String {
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

    /// The running version and the one an update or a rollback leads to.
    async fn other_version(&self, up: bool) -> Result<(String, String), String> {
        match self {
            Self::Demo(_) => Err("a demo has no other version".into()),
            Self::Ssh(node) | Self::Local(node) => node.other_version(up).await.map_err(Trouble::text),
        }
    }
}
