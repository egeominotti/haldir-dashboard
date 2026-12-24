//! `haldir-dashboard watch`: no page and no port, only messages when something needs attention.
//! It reads nodes the same way the dashboard does and never changes them.

pub mod alert;
pub mod decide;
mod desktop;
pub mod outbox;
pub mod service;
pub mod webhook;

use std::collections::HashMap;
use std::fs::{self, File};
use std::future::Future;
use std::path::Path;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::{MissedTickBehavior, interval, sleep};

use crate::api::Sources;
use crate::config::{self, Alerts, Config};
use crate::model::{Link, NodeView, now_ms};
use crate::nodes::Nodes;
use crate::source::ReadCommand;
use crate::state::Fleet;
use alert::Problem;
use decide::{Limits, Seen};
use outbox::{Memory, Message};
use webhook::{Outcome, Service};

const TICK: Duration = Duration::from_secs(2);
/// Certificates change with days, not minutes.
const CERTIFICATES_EVERY_MS: u64 = 6 * 3_600_000;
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
        match ready(&file) {
            Ok(config) => watch(home, &config, &mut memory, until).await?,
            Err(why) => {
                println!("{why}\nWaiting for the file to change.");
                until.await;
            }
        }
        if stopped {
            return Ok(());
        }
        println!("The settings changed.");
        memory.try_now();
    }
}

/// Settings that are good enough to start.
fn ready(file: &Path) -> Result<Config, String> {
    let config = config::load(file)?;
    if config.nodes.is_empty() {
        return Err("There are no nodes to watch. Run haldir-dashboard and pick some.".into());
    }
    if !config.alerts.any() {
        return Err(NOWHERE.into());
    }
    if config.alerts.webhook.is_some() && config::others_can_read(file) {
        println!("Others on this computer can read the webhook address. Run `chmod 600 {}`.", file.display());
    }
    Ok(config)
}

async fn watch(
    home: &Path,
    config: &Config,
    memory: &mut Memory,
    until: impl Future<Output = ()>,
) -> Result<(), String> {
    let fleet = Fleet::new(false);
    let sources = Arc::new(Sources::new(HashMap::new()));
    let nodes = Nodes::open(home, fleet.clone(), Arc::clone(&sources)).await?;
    let count = config.nodes.len();
    println!(
        "Watching {count} node{}. Alerts go to {}.",
        if count == 1 { "" } else { "s" },
        names(&config.alerts)
    );
    let certificates = Certificates::default();
    let mut tick = interval(TICK);
    tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
    if config.alerts.webhook.is_none() {
        memory.forget();
    }
    let look = async {
        loop {
            tick.tick().await;
            let now = now_ms();
            let days = certificates.lock().unwrap_or_else(PoisonError::into_inner).clone();
            let seen: Vec<Seen> = fleet.nodes().iter().map(|n| seen(n, &days)).collect();
            for alert in memory.decider.tick(now, &seen) {
                let message = Message::new(&alert, now);
                println!("{}", message.text(now));
                if config.alerts.desktop {
                    let text = message.text(now);
                    tokio::spawn(async move { complain(desktop::notify(&text).await.err()) });
                }
                if config.alerts.webhook.is_some() {
                    memory.push(message);
                }
            }
            // Before sending: a crash may repeat a message but not lose it.
            complain(memory.save().err());
            if let Some(webhook) = &config.alerts.webhook
                && let Some(line) = memory.deliver(webhook, now).await
            {
                println!("{line}");
            }
            complain(memory.save().err());
        }
    };
    tokio::select! {
        () = until => {}
        () = look => {}
        () = ask_certificates(&fleet, &sources, &certificates) => {}
    }
    nodes.close().await;
    Ok(())
}

fn complain(why: Option<String>) {
    if let Some(why) = why {
        eprintln!("haldir-dashboard: {why}");
    }
}

fn seen(node: &NodeView, days: &HashMap<String, i64>) -> Seen {
    let problem = match node.link {
        Link::Live => None,
        _ if node.stopped => Some(Problem::Stopped),
        Link::Error => Some(Problem::Refused),
        Link::Connecting | Link::Stale => Some(Problem::Unreachable),
    };
    Seen {
        node: node.id.to_string(),
        problem,
        why: node.error.clone().unwrap_or_default(),
        dead_letters: node.dead_letters,
        shadow: node.shadow,
        certificate_days: days.get(&*node.id).copied(),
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
    let file = File::create(path).map_err(|err| format!("cannot create {}: {err}", path.display()))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(_) => Err("alerts are already running on this computer".into()),
    }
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

/// Sends one message everywhere. False when some of them did not get it.
pub async fn test(home: &Path) -> Result<bool, String> {
    let alerts = config::load(&home.join(".haldir/dashboard.toml"))?.alerts;
    if !alerts.any() {
        return Err(NOWHERE.trim_end().into());
    }
    let now = now_ms();
    let message = Message::test(now);
    let mut good = true;
    let mut report = |name: &str, wrong: Option<String>| {
        good &= wrong.is_none();
        println!("{name}: {}", wrong.map_or_else(|| "sent".into(), |why| format!("not sent, {why}")));
    };
    if let Some(webhook) = &alerts.webhook {
        let wrong = match webhook.send(&message, now).await {
            Outcome::Sent => None,
            Outcome::Later(why) | Outcome::Refused(why) => Some(why),
        };
        report(service_name(webhook.service()), wrong);
    }
    if alerts.desktop {
        report("this desktop", desktop::notify(&message.text(now)).await.err());
    }
    Ok(good)
}

/// Installs only what would work.
pub fn install(home: &Path) -> Result<String, String> {
    ready(&home.join(".haldir/dashboard.toml"))?;
    service::install(home)
}
