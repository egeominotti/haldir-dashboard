//! Changes a node, then reads it again: an action counts as done only when the node shows it.

use std::time::Duration;

use serde::Deserialize;
use tokio::time::{Instant, sleep};

use super::admin::{Admin, AdminError};
use super::file::{CHANGED, REFUSED, replace, restore};
use super::probe::SERVICE;
use super::remote::{Ready, Remote};
use super::shell::{RunAs, quote};
use crate::actions::target::Target;
use crate::actions::{CanaryKind, Outcome, Status};
use crate::model::Ban;
use crate::parse::{self, clean};

pub(super) const LIMIT: Duration = Duration::from_secs(30);
const LOOK: Duration = Duration::from_millis(400);

/// Asks again until it is true or the time is over.
macro_rules! eventually {
    ($within:expr, $ok:expr) => {{
        let end = Instant::now() + $within;
        loop {
            if $ok {
                break true;
            }
            if Instant::now() > end {
                break false;
            }
            sleep(LOOK).await;
        }
    }};
}

/// How a script ended on the node.
pub struct Ran {
    pub code: i32,
    pub text: String,
    pub error: String,
}

impl Ran {
    pub fn ok(&self) -> bool {
        self.code == 0
    }

    /// Why it failed, in the words of the program.
    pub fn reason(&self) -> String {
        let line = self.error.lines().chain(self.text.lines()).rev().map(str::trim).find(|l| !l.is_empty());
        clean(line.unwrap_or("no reason was given").trim_start_matches("error: ").trim_start_matches("Error: ").trim_end_matches('.'), 300)
    }
}

/// A status and what to tell the reader.
pub type Ended = (Status, String);

/// How a new configuration takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apply {
    Reload,
    Restart,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub online: bool,
    pub version: String,
    pub shadow_mode: bool,
    pub outbox_dead_letter: u64,
}

impl Remote {
    pub async fn script(&self, run_as: &RunAs, script: &str, limit: Duration) -> Result<Ran, String> {
        const END: &str = "#haldir-dashboard-ended";
        let ready = self.ready()?;
        let whole = format!("(\n{script}\n)\nended=$?\necho\necho \"{END} $ended\"");
        let output = ready.shell.run(run_as, &whole, limit).await?;
        if !output.started {
            let who = match run_as {
                RunAs::Sudo(user) => format!("sudo to `{}` was refused: ", user.as_str()),
                _ => String::new(),
            };
            return Err(format!("{who}{}", clean(output.reason(), 200)));
        }
        let (text, code) = output.text.rsplit_once(END).ok_or("the connection ended before the answer")?;
        let code = code.trim().parse().map_err(|_| "the node gave an unreadable answer")?;
        Ok(Ran { code, text: text.trim_end_matches('\n').to_owned(), error: output.error })
    }

    /// Runs `haldir <arguments>` as the user that runs Haldir.
    pub async fn haldir(&self, arguments: &str) -> Result<Ran, String> {
        let at = self.ready()?.at;
        let script = format!(
            "cd {} 2>/dev/null\n{} {arguments} --config {}",
            quote(at.dir.as_str()),
            quote(at.binary.as_str()),
            quote(at.config.as_str())
        );
        self.script(&at.run_as, &script, LIMIT).await
    }

    pub(super) async fn manage(&self, script: &str, limit: Duration) -> Result<Ran, String> {
        let at = self.ready()?.at;
        self.script(&at.manage_as, script, limit).await
    }

    pub fn at(&self) -> Result<super::discover::Installation, String> {
        self.ready().map(|r| r.at)
    }

    /// `haldir.toml` exactly as it is.
    pub async fn read_config(&self) -> Result<String, String> {
        let at = self.ready()?.at;
        // The mark keeps empty lines at the end of the file.
        let script = format!("cat {} && printf '#'", quote(at.config.as_str()));
        let ran = self.script(&at.run_as, &script, LIMIT).await?;
        let text = ran.text.strip_suffix('#').filter(|_| ran.ok());
        text.map(str::to_owned).ok_or_else(|| format!("the configuration cannot be read: {}", ran.reason()))
    }

    pub async fn health(&self) -> Result<Health, String> {
        let ran = self.haldir("status --json").await?;
        serde_json::from_str(&ran.text).map_err(|_| ran.reason())
    }

    async fn admin(&self, path: &str) -> Result<String, AdminError> {
        let endpoint = self.ready().ok().and_then(|r| r.endpoint).ok_or(AdminError::Closed)?;
        Admin::new(endpoint).get(path).await
    }

    async fn counters(&self) -> Option<parse::Metrics> {
        self.admin("/metrics").await.ok().map(|text| parse::metrics(&text))
    }

    pub async fn bans(&self) -> Option<Vec<Ban>> {
        let text = self.admin("/_haldir/admin/bans").await.ok()?;
        parse::bans(self.id(), &text).ok()
    }

    pub async fn ban(&self, target: Target, secs: u64) -> Result<Ended, String> {
        let ran =
            self.haldir(&format!("bans ban-cidr {} --ttl-secs {secs} --json", target.network())).await?;
        if !ran.ok() {
            return Err(ran.reason());
        }
        let shown = |bans: &[Ban]| bans.iter().any(|b| Target::parse(&b.target) == Ok(target));
        if eventually!(Duration::from_secs(15), self.bans().await.is_some_and(|b| shown(&b))) {
            Ok((Status::Done, format!("{target} is blocked.")))
        } else {
            Ok((Status::Unconfirmed, "The block is saved but not active yet.".into()))
        }
    }

    /// Haldir keeps bans of an address and of a network of one address apart, and answers
    /// "unbanned" even when the other one stays. Both are lifted, and then the list is read.
    pub async fn lift(&self, target: Target, mesh: bool) -> Result<Ended, String> {
        let mesh = if mesh { " --cluster" } else { "" };
        let mut ways = vec![target.network().to_string()];
        ways.extend(target.single().map(|ip| ip.to_string()));
        let mut unreached = 0;
        for way in ways {
            let ran = self.haldir(&format!("unban {way} --json{mesh}")).await?;
            if !ran.ok() {
                return Err(ran.reason());
            }
            let answer: serde_json::Value = serde_json::from_str(&ran.text).unwrap_or_default();
            unreached =
                unreached.max(answer.get("peers_failed").and_then(serde_json::Value::as_u64).unwrap_or(0));
        }
        let mut left;
        let lifted = eventually!(Duration::from_secs(5), {
            left = self.bans().await.map(|b| still_stopping(&b, target));
            left.as_ref().is_some_and(|nets| !nets.contains(&target))
        });
        let around: Vec<String> = left.iter().flatten().map(ToString::to_string).collect();
        Ok(match (lifted, around.is_empty(), unreached) {
            (true, true, 0) => (Status::Done, format!("{target} is not blocked any more.")),
            (true, true, n) => (
                Status::Unconfirmed,
                format!("Not blocked here any more, but {n} mesh peers did not answer."),
            ),
            (_, false, _) => (
                Status::Failed,
                format!(
                    "{target} is still blocked, by {}. Unblock that, or never block {target}.",
                    around.join(", ")
                ),
            ),
            (false, true, _) => {
                (Status::Unconfirmed, "It ran, but the list of blocks cannot be read.".into())
            }
        })
    }

    /// Replaces the configuration and puts the old one back if Haldir does not take it.
    pub async fn configure(&self, old: &str, new: &str, how: Apply, shadow: bool) -> Result<Ended, String> {
        let ready = self.ready()?;
        let ran = self.manage(&replace(&ready, old, new), LIMIT).await?;
        match ran.code {
            0 => {}
            CHANGED => {
                return Err(
                    "the configuration on the node changed in the meantime. Nothing was touched".into()
                );
            }
            REFUSED => return Err(format!("Haldir refused it: {}. Nothing was touched", ran.reason())),
            _ => {
                return Err(format!("the file could not be replaced: {}. Nothing was touched", ran.reason()));
            }
        }
        let backup = ran.text.trim().to_owned();
        let applied = match self.apply(&ready, how).await {
            Ok(health) if health.shadow_mode != shadow => Err("Haldir kept its old mode".to_owned()),
            other => other.map(|_| ()),
        };
        let Err(why) = applied else {
            self.changed.notify_one();
            return Ok((Status::Done, format!("Active now. The previous file is {backup}.")));
        };
        let back = match self.manage(&restore(&ready, &backup), LIMIT).await {
            Ok(ran) if ran.ok() => self.apply(&ready, how).await.map(|_| ()),
            Ok(ran) => Err(ran.reason()),
            Err(why) => Err(why),
        };
        self.changed.notify_one();
        Err(match back {
            Ok(()) => format!("{why}. The previous configuration is back and running"),
            Err(again) => format!(
                "{why}. Going back failed too: {again}. The previous file is {backup}: put it back by hand"
            ),
        })
    }

    pub async fn apply(&self, ready: &Ready, how: Apply) -> Result<Health, String> {
        match how {
            Apply::Restart => self.restart().await,
            Apply::Reload => {
                let before = self.counters().await;
                let ran = if ready.at.service {
                    self.manage(&format!("systemctl reload {SERVICE}"), LIMIT).await?
                } else {
                    self.haldir("reload --json").await?
                };
                if !ran.ok() {
                    return Err(ran.reason());
                }
                let Some(before) = before else {
                    return Err("Haldir did not say whether it accepted the configuration".into());
                };
                let end = Instant::now() + Duration::from_secs(10);
                while Instant::now() < end {
                    if let Some(now) = self.counters().await {
                        if now.reloads > before.reloads {
                            return self.health().await;
                        }
                        if now.reloads_refused > before.reloads_refused {
                            return Err("Haldir refused the configuration while loading it".into());
                        }
                    }
                    sleep(LOOK).await;
                }
                Err("Haldir did not confirm the new configuration within 10 seconds".into())
            }
        }
    }

    pub async fn restart(&self) -> Result<Health, String> {
        let ran = self.manage(&format!("systemctl restart {SERVICE}"), LIMIT * 2).await?;
        if !ran.ok() {
            return Err(format!("Haldir did not start again: {}", ran.reason()));
        }
        let health = self.settled().await;
        self.changed.notify_one();
        health
    }

    /// Haldir answers twice, two seconds apart: a service that keeps crashing answers in between.
    pub(super) async fn settled(&self) -> Result<Health, String> {
        let mut crashed;
        let online = eventually!(Duration::from_secs(20), {
            crashed = self.is_crashing().await;
            crashed || self.health().await.is_ok_and(|h| h.online)
        });
        if online && !crashed {
            sleep(Duration::from_secs(2)).await;
            if !self.is_crashing().await
                && let Ok(health) = self.health().await
                && health.online
            {
                return Ok(health);
            }
        }
        Err(format!("Haldir does not start: {}", self.last_words().await))
    }

    /// systemd is about to start it again, or gave up.
    async fn is_crashing(&self) -> bool {
        let script = format!("systemctl show {SERVICE} -p ActiveState -p SubState");
        let ran = self.manage(&script, LIMIT).await;
        ran.is_ok_and(|r| r.text.contains("SubState=auto-restart") || r.text.contains("ActiveState=failed"))
    }

    /// Why it stopped, from its own log.
    async fn last_words(&self) -> String {
        let script = format!("journalctl -u {SERVICE} -n 40 -o cat --no-pager | grep -i error | tail -1");
        let ran = self.manage(&script, LIMIT).await;
        let said = ran.ok().filter(|r| !r.text.trim().is_empty()).map(|r| r.reason());
        said.unwrap_or_else(|| format!("its log does not say why. Look at `journalctl -u {SERVICE}`"))
    }

    pub async fn new_canary(&self, kind: CanaryKind) -> Result<Outcome, String> {
        #[derive(Deserialize)]
        struct Made {
            id_hex: String,
            token: String,
            secret: Option<String>,
        }
        let ran = self.haldir(&format!("canary generate --kind {}", kind.argument())).await?;
        let made: Made = serde_json::from_str(&ran.text).map_err(|_| ran.reason())?;
        let status =
            if self.canary_is(&made.id_hex, "active").await { Status::Done } else { Status::Unconfirmed };
        let mut outcome =
            Outcome::new(self.id(), status, "Active. Put it where only an intruder would look.");
        outcome.bait = Some(made.secret.map_or(made.token.clone(), |s| format!("{}\n{s}", made.token)));
        Ok(outcome)
    }

    pub async fn canary_is(&self, id: &str, status: &str) -> bool {
        let Ok(ran) = self.haldir("canary list --json").await else { return false };
        let list: Vec<serde_json::Value> = serde_json::from_str(&ran.text).unwrap_or_default();
        list.iter().any(|c| c["id_hex"] == id && c["status"] == status)
    }
}

/// Bans that still stop some of `target`: its own and those of a network around it.
fn still_stopping(bans: &[Ban], target: Target) -> Vec<Target> {
    let nets = bans.iter().filter_map(|b| Target::parse(&b.target).ok());
    let mut out: Vec<Target> = Vec::new();
    for net in nets.filter(|net| net.covers(target)) {
        if !out.contains(&net) {
            out.push(net);
        }
    }
    out
}
