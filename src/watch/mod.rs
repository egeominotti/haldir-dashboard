//! `haldir-dashboard watch`: no page and no port, only messages when something needs attention.
//! It reads nodes the same way the dashboard does and never changes them.

pub mod alert;
mod clocks;
pub mod decide;
mod desktop;
pub mod intruder;
pub mod outbox;
pub mod service;
mod versions;
pub mod webhook;

use std::collections::HashMap;
use std::fs::{self, File, TryLockError};
use std::future::Future;
use std::io::Write as _;
use std::path::Path;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::Notify;
use tokio::time::{MissedTickBehavior, interval, sleep};

use crate::api::Sources;
use crate::config::{self, Alerts, Config};
use crate::model::{Link, NodeView, now_ms};
use crate::nodes::{self, Nodes};
use crate::parse;
use crate::source::ReadCommand;
use crate::state::{Fleet, by_its_clock};
use alert::{Alert, Problem};
use decide::{Limits, Seen};
use outbox::{Memory, Message};
use webhook::{Outcome, Service};

const TICK: Duration = Duration::from_secs(2);
/// Longer than a receiver usually takes.
const LAST_WORDS: Duration = Duration::from_secs(5);
/// Certificates change with days, not minutes.
const CERTIFICATES_EVERY_MS: u64 = 6 * 3_600_000;
/// What a usual hour looks like changes slowly, and takes a look at a whole day.
const USUAL_EVERY_MS: u64 = 60_000;
const VERSION: &str = env!("CARGO_PKG_VERSION");
const NOWHERE: &str = "There is nowhere to send alerts. Add this to ~/.haldir/dashboard.toml, with one or both \
    lines:\n\n[alerts]\nwebhook = \"https://...\"\ndesktop = true\n";

type Certificates = Arc<Mutex<HashMap<String, i64>>>;

/// Watches until `stop` ends. The settings are read again whenever the file changes.
pub async fn run(home: &Path, limits: Limits, stop: impl Future) -> Result<(), String> {
    let dir = home.join(".haldir");
    fs::create_dir_all(&dir).map_err(|err| format!("cannot create {}: {err}", dir.display()))?;
    let _alone = alone(&dir.join("watch.lock"))?;
    let file = dir.join("dashboard.toml");
    let mut memory = Memory::load(&dir.join("alerts.json"));
    memory.decider.limits = limits;
    let mut stop = pin!(stop);
    // A mistake in the file must not end the watch: until it is repaired, these are used.
    let mut good: Option<Config> = None;
    loop {
        let text = fs::read(&file).ok();
        let changed = async {
            while fs::read(&file).ok() == text {
                sleep(TICK).await;
            }
        };
        let mut stopped = false;
        let until = async {
            tokio::select! {
                _ = &mut stop => stopped = true,
                () = changed => {}
            }
        };
        let gone = text.is_none().then(|| format!("{} is gone.", file.display()));
        match (ready(&file), &good) {
            (Err(Unready::Nothing(why)), Some(config)) if gone.is_some() => {
                let why = gone.unwrap_or(why);
                say(&why);
                watch(home, config, &mut memory, Some(&why), until).await?;
            }
            (Err(Unready::Mistake(why)), Some(config)) => {
                say(&format!("{why} The previous settings stay in use."));
                watch(home, config, &mut memory, Some(&why), until).await?;
            }
            (Err(Unready::Mistake(why) | Unready::Nothing(why)), _) => {
                good = None;
                say(&format!("{why}\nWaiting for the file to change."));
                until.await;
            }
            (Ok(config), _) => {
                watch(home, &config, &mut memory, None, until).await?;
                good = Some(config);
            }
        }
        if stopped {
            return Ok(());
        }
        say("The settings changed.");
        memory.try_now();
    }
}

/// One line for the log, which on a Mac has no times of its own.
fn say(text: &str) {
    let time = parse::rfc3339(now_ms());
    crate::say(&format!("{} {text}", time.get(..19).unwrap_or(&time).replace('T', " ")));
}

enum Unready {
    /// The file cannot be understood.
    Mistake(String),
    /// It says that there is nothing to do.
    Nothing(String),
}

impl Unready {
    fn text(self) -> String {
        match self {
            Self::Mistake(why) | Self::Nothing(why) => why,
        }
    }
}

/// Settings that are good enough to start.
fn ready(file: &Path) -> Result<Config, Unready> {
    let config = config::load(file).map_err(Unready::Mistake)?;
    if config.nodes.is_empty() {
        let why = "There are no nodes to watch. Run haldir-dashboard and pick some.";
        return Err(Unready::Nothing(why.into()));
    }
    if !config.alerts.any() {
        return Err(Unready::Nothing(NOWHERE.into()));
    }
    if config.alerts.webhook.is_some() && config::others_can_read(file) {
        say(&format!(
            "Others on this computer can read the webhook address. Run `chmod 600 {}`.",
            file.display()
        ));
    }
    Ok(config)
}

async fn watch(
    home: &Path,
    config: &Config,
    memory: &mut Memory,
    mistake: Option<&str>,
    until: impl Future<Output = ()>,
) -> Result<(), String> {
    let fleet = Fleet::new(false);
    let sources = Arc::new(Sources::new(HashMap::new()));
    let nodes = Nodes::with(config, home, fleet.clone(), Arc::clone(&sources)).await?;
    let count = config.nodes.len();
    say(&format!(
        "Watching {count} node{}. Alerts go to {}.",
        if count == 1 { "" } else { "s" },
        names(&config.alerts)
    ));
    let certificates = Certificates::default();
    let versions = Mutex::new(memory.versions.clone());
    let ended = Notify::new();
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    if config.alerts.webhook.is_none() {
        memory.forget();
    }
    // A message on its way is not cut off: the receiver may have it already, and it would be sent
    // again at the next start.
    let ending = async {
        until.await;
        ended.notify_one();
        sleep(LAST_WORDS).await;
    };
    let began = now_ms();
    let mut mistake = mistake.map(|why| Alert::BrokenSettings { why: why.to_owned() });
    let mut attacks = config.alerts.attacks.then(Attacks::default);
    memory.decider.quiet = attacks.is_none();
    let look = async {
        loop {
            tokio::select! {
                _ = tick.tick() => {}
                () = ended.notified() => break,
            }
            let now = now_ms();
            let days = certificates.lock().unwrap_or_else(PoisonError::into_inner).clone();
            memory.versions.clone_from(&versions.lock().unwrap_or_else(PoisonError::into_inner));
            let newest = memory.versions.version.as_deref().filter(|_| config.alerts.versions);
            let mut seen: Vec<Seen> = fleet.watched(now).iter().map(|n| seen(n, &days, newest)).collect();
            if let Some(attacks) = &mut attacks {
                attacks.look(&fleet, now, &mut seen);
            }
            let mut alerts = memory.decider.tick(now, &seen);
            // Not at once: whoever is writing the file may not be done.
            if now.saturating_sub(began) >= memory.decider.limits.grace {
                alerts.extend(mistake.take());
            }
            for alert in alerts {
                let message = Message::new(&alert, now);
                say(&message.text(now));
                if config.alerts.desktop {
                    let text = message.text(now);
                    tokio::spawn(async move { complain(desktop::notify(&text).await.err()) });
                }
                if config.alerts.webhook.is_some() {
                    memory.push(message);
                }
            }
            // Before sending: a crash may repeat a message but not lose it.
            complain(memory.save());
            if let Some(webhook) = &config.alerts.webhook
                && let Some(line) = memory.deliver(webhook, now).await
            {
                say(&line);
            }
            complain(memory.save());
        }
    };
    tokio::select! {
        () = ending => {}
        () = look => {}
        () = ask_certificates(&fleet, &sources, &certificates) => {}
        () = versions::ask(&fleet, &sources, &versions), if config.alerts.versions => {}
    }
    nodes.close().await;
    Ok(())
}

fn complain(why: Option<String>) {
    if let Some(why) = why {
        crate::complain(&why);
    }
}

fn seen(node: &NodeView, days: &HashMap<String, i64>, newest: Option<&str>) -> Seen {
    let newer = |version: &&str| node.version.as_ref().is_some_and(|now| versions::is_newer(version, now));
    let problem = match node.link {
        Link::Live => None,
        _ if node.stopped => Some(Problem::Stopped),
        Link::Error => Some(Problem::Refused),
        Link::Connecting | Link::Stale => Some(Problem::Unreachable),
    };
    Seen {
        node: node.id.to_string(),
        local: *node.id == *config::THIS_COMPUTER,
        problem,
        why: node.error.clone().unwrap_or_default(),
        dead_letters: node.dead_letters,
        shadow: node.shadow,
        certificate_days: days.get(&*node.id).copied(),
        crashes: node.crashes,
        disk_low: node.disk.filter(|d| d.low).map(|d| d.free),
        log_refused: node.log_refused,
        clock: node.clock,
        clock_ahead: node.clock_ahead,
        same: node.same.clone(),
        mesh: !node.peers.is_empty(),
        newer: newest.filter(newer).map(str::to_owned),
        broken: node.broken.clone(),
        ..Seen::default()
    }
}

/// What attackers did, for those who want to hear about it.
#[derive(Default)]
struct Attacks {
    usual: HashMap<String, Option<u32>>,
    counted: u64,
}

impl Attacks {
    fn look(&mut self, fleet: &Fleet, now: u64, seen: &mut [Seen]) {
        if now.abs_diff(self.counted) >= USUAL_EVERY_MS {
            self.counted = now;
            self.usual = seen.iter().map(|s| (s.node.clone(), fleet.usual_hour(&s.node, now))).collect();
        }
        let mut signs = fleet.signs();
        for (seen, node) in seen.iter_mut().zip(fleet.nodes()) {
            let hour = node.hour;
            seen.hour = hour.trapped.saturating_add(hour.dropped).saturating_add(hour.seen);
            seen.usual = self.usual.get(&seen.node).copied().flatten();
            seen.signs = signs.remove(&*seen.node).unwrap_or_default();
            for sign in &mut seen.signs {
                // They have the time of the node, and are compared with the time here.
                sign.at = by_its_clock(sign.at, node.clock_ahead.map(|ahead| -ahead));
            }
        }
    }
}

async fn ask_certificates(fleet: &Fleet, sources: &Sources, certificates: &Certificates) {
    let mut asked: HashMap<String, u64> = HashMap::new();
    loop {
        for node in fleet.nodes().iter().filter(|n| n.link == Link::Live) {
            let id = node.id.to_string();
            let now = now_ms();
            if asked.get(&id).is_some_and(|at| now.abs_diff(*at) < CERTIFICATES_EVERY_MS) {
                continue;
            }
            let Some(source) = sources.read().await.get(&id).cloned() else { continue };
            let answer = source.query(&ReadCommand::Mesh).await.unwrap_or_default();
            let Ok(status) = serde_json::from_str::<serde_json::Value>(&answer) else { continue };
            asked.insert(id.clone(), now);
            if let Some(days) = status.get("local_cert_days_remaining").and_then(serde_json::Value::as_i64) {
                certificates.lock().unwrap_or_else(PoisonError::into_inner).insert(id, days);
            }
        }
        sleep(Duration::from_secs(20)).await;
    }
}

/// Held until the program ends, however it ends.
fn alone(path: &Path) -> Result<File, String> {
    let file = File::options().write(true).create(true).truncate(false).open(path);
    let mut file = file.map_err(|err| format!("cannot create {}: {err}", path.display()))?;
    // The page takes it for an instant to see whether somebody else has it.
    let free = (0..10).any(|n| {
        std::thread::sleep(Duration::from_millis(if n == 0 { 0 } else { 50 }));
        file.try_lock().is_ok()
    });
    if !free {
        return Err("alerts are already running on this computer".into());
    }
    // For the page, which can be newer. Not worth ending for.
    let _ = file.set_len(0).and_then(|()| file.write_all(VERSION.as_bytes()));
    Ok(file)
}

fn names(alerts: &Alerts) -> String {
    let webhook = alerts.webhook.as_ref().map(|w| service_name(w.service()));
    let desktop = alerts.desktop.then_some("this desktop");
    webhook.into_iter().chain(desktop).collect::<Vec<_>>().join(" and ")
}

const fn service_name(service: Service) -> &'static str {
    match service {
        Service::Slack => "Slack",
        Service::Discord => "Discord",
        Service::Other => "a webhook",
    }
}

/// Sends one message everywhere. For each destination, why it did not get it.
pub async fn try_all(home: &Path) -> Result<Vec<(&'static str, Option<String>)>, String> {
    let alerts = config::load(&home.join(".haldir/dashboard.toml"))?.alerts;
    if !alerts.any() {
        return Err(NOWHERE.trim_end().into());
    }
    let now = now_ms();
    let message = Message::test(now);
    let mut out = Vec::new();
    if let Some(webhook) = &alerts.webhook {
        let wrong = match webhook.send(&message, now).await {
            Outcome::Sent => None,
            Outcome::Later(why) | Outcome::Unanswered(why) | Outcome::Refused(why) => Some(why),
        };
        out.push((service_name(webhook.service()), wrong));
    }
    if alerts.desktop {
        out.push(("this desktop", desktop::notify(&message.text(now)).await.err()));
    }
    Ok(out)
}

/// The same from the command line. False when some of them did not get it.
pub async fn test(home: &Path) -> Result<bool, String> {
    let tried = try_all(home).await?;
    for (name, wrong) in &tried {
        let how = wrong.as_ref().map_or_else(|| "sent".into(), |why| format!("not sent, {why}"));
        crate::say(&format!("{name}: {how}"));
    }
    Ok(tried.iter().all(|(_, wrong)| wrong.is_none()))
}

/// Connects to every node once. False when some cannot be watched, which was then explained.
pub async fn check(home: &Path) -> Result<bool, String> {
    let config = config::load(&home.join(".haldir/dashboard.toml"))?;
    let seen = nodes::check(&config, home).await?;
    for (name, seen) in &seen {
        match seen {
            Ok(version) => crate::say(&format!("{name}: Haldir {version}")),
            Err(why) => crate::say(&format!("{name}: cannot be watched. {why}")),
        }
    }
    Ok(seen.iter().all(|(_, seen)| seen.is_ok()))
}

/// What the page shows about alerts. The address of the webhook is not part of it.
#[derive(Debug, Serialize)]
pub struct Settings {
    pub webhook: Option<&'static str>,
    pub desktop: bool,
    /// Intruders and bursts of attacks are told too.
    pub attacks: bool,
    /// New versions of Haldir are told too.
    pub versions: bool,
    /// Why the last message did not arrive, and since when.
    pub failed: Option<outbox::Failed>,
    pub waiting: usize,
    /// Starts at every login.
    pub installed: bool,
    /// Runs now, installed or started by hand.
    pub running: bool,
    /// What runs is another version than this one, which may not understand the settings.
    pub outdated: bool,
}

const LOCK: &str = ".haldir/watch.lock";

/// Whether alerts run on this computer now, as a service or started by hand.
fn is_running(home: &Path) -> bool {
    File::open(home.join(LOCK)).is_ok_and(|file| matches!(file.try_lock(), Err(TryLockError::WouldBlock)))
}

pub fn settings(home: &Path) -> Result<Settings, String> {
    let alerts = config::load(&home.join(".haldir/dashboard.toml"))?.alerts;
    let running = is_running(home);
    let memory = Memory::load(&home.join(".haldir/alerts.json"));
    Ok(Settings {
        attacks: alerts.attacks,
        versions: alerts.versions,
        waiting: memory.waiting(),
        failed: memory.failed,
        webhook: alerts.webhook.as_ref().map(|w| service_name(w.service())),
        desktop: alerts.desktop,
        installed: service::Manager::here().file(home).is_file(),
        running,
        outdated: running && fs::read_to_string(home.join(LOCK)).is_ok_and(|version| version != VERSION),
    })
}

/// Installs only what would work.
pub fn install(home: &Path) -> Result<String, String> {
    ready(&home.join(".haldir/dashboard.toml")).map_err(Unready::text)?;
    service::install(home)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Layer, ThreatEvent, Verdict};

    #[test]
    fn an_intruder_on_a_node_with_a_slow_clock_is_news() {
        let (fleet, now) = (Fleet::new(false), now_ms());
        fleet.add_node("a");
        fleet.update_node("a", |n| n.clock_ahead = Some(-3600));
        fleet.push_events(vec![ThreatEvent {
            id: 0,
            ts: now - 3_600_000,
            node: "a".into(),
            verdict: Verdict::Trapped,
            ip: None,
            actor: "203.0.113.9".into(),
            class: "unknown".into(),
            layer: Layer::Canary,
            kind: "aws_access_key".into(),
            path: None,
            offense: None,
            canary: None,
            count: 1,
            method: None,
            clue: None,
        }]);
        fleet.watched(now);
        let mut seen = [Seen { node: "a".into(), ..Seen::default() }];
        Attacks::default().look(&fleet, now, &mut seen);
        assert_eq!(seen[0].signs[0].at, now);
        assert_eq!(seen[0].hour, 1);
    }
}
