//! Changes a node, then reads it again: an action counts as done only when the node shows it.

use std::time::Duration;

use serde::Deserialize;

use super::admin::{Admin, AdminError};
use super::apply::Apply;
use super::remote::Remote;
use super::trouble::{AWAY, Trouble, again, eventually};
use crate::actions::target::Target;
use crate::actions::{CanaryKind, Outcome, Status};
use crate::model::Ban;
use crate::parse::{self, clean};

pub(super) const LIMIT: Duration = Duration::from_secs(30);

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
        let line =
            self.error.lines().rev().chain(self.text.lines().rev()).map(str::trim).find(|l| !l.is_empty());
        clean(
            line.unwrap_or("no reason was given")
                .trim_start_matches("error: ")
                .trim_start_matches("Error: ")
                .trim_end_matches('.'),
            300,
        )
    }
}

/// A status and what to tell the reader.
pub type Ended = (Status, String);

#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub online: bool,
    pub version: String,
    pub shadow_mode: bool,
    pub outbox_dead_letter: u64,
}

impl Remote {
    /// Runs `haldir <arguments>`, again if the connection drops.
    pub async fn haldir(&self, arguments: &str) -> Result<Ran, Trouble> {
        again!(self.haldir_once(arguments).await)
    }

    /// Runs `haldir <arguments>` one time and no more.
    pub async fn haldir_once(&self, arguments: &str) -> Result<Ran, Trouble> {
        let (run_as, script) = self.command(arguments)?;
        self.script(&run_as, &script, LIMIT).await
    }

    pub(super) async fn manage(&self, script: &str, limit: Duration) -> Result<Ran, Trouble> {
        let at = self.ready().map_err(|_| Trouble::Lost("the connection was lost".into()))?.at;
        self.script(&at.manage_as, script, limit).await
    }

    /// The same, again if the connection drops.
    pub(super) async fn look(&self, script: &str) -> Result<Ran, Trouble> {
        again!(self.manage(script, LIMIT).await)
    }

    pub fn at(&self) -> Result<super::discover::Installation, String> {
        self.ready().map(|r| r.at)
    }

    pub async fn health(&self) -> Result<Health, Trouble> {
        let ran = self.haldir("status --json").await?;
        serde_json::from_str(&ran.text).map_err(|_| ran.reason().into())
    }

    async fn admin(&self, path: &str) -> Result<String, AdminError> {
        let endpoint = self.ready().ok().and_then(|r| r.endpoint).ok_or(AdminError::Closed)?;
        Admin::new(endpoint).get(path).await
    }

    pub(super) async fn counters(&self) -> Option<parse::Metrics> {
        self.admin("/metrics").await.ok().map(|text| parse::metrics(&text))
    }

    pub async fn bans(&self) -> Option<Vec<Ban>> {
        let text = self.admin("/_haldir/admin/bans").await.ok()?;
        parse::bans(self.id(), &text).ok()
    }

    pub async fn ban(&self, target: Target, secs: u64) -> Result<Ended, Trouble> {
        // An older ban of the same target is not this one.
        let before = self.bans().await.unwrap_or_default();
        let ends = crate::model::now_ms() + secs * 1000;
        let ran =
            self.haldir(&format!("bans ban-cidr {} --ttl-secs {secs} --json", target.network())).await?;
        if !ran.ok() {
            return Err(ran.reason().into());
        }
        let same = |a: &Ban, b: &Ban| a.kind == b.kind && a.target == b.target && a.expires == b.expires;
        let new = |b: &Ban| !before.iter().any(|old| same(old, b));
        let enough = |b: &Ban| b.expires.is_none_or(|at| at + 60_000 >= ends);
        let shown = |bans: &[Ban]| {
            bans.iter().any(|b| Target::parse(&b.target) == Ok(target) && (new(b) || enough(b)))
        };
        if eventually!(AWAY, self.bans().await.is_some_and(|b| shown(&b))) {
            Ok((Status::Done, format!("{target} is blocked.")))
        } else {
            Ok((Status::Unconfirmed, "The block is saved but not active yet.".into()))
        }
    }

    /// Haldir keeps bans of an address and of a network of one address apart, and answers
    /// "unbanned" even when the other one stays. Both are lifted, and then the list is read.
    pub async fn lift(&self, target: Target, mesh: bool) -> Result<Ended, Trouble> {
        let mesh = if mesh { " --cluster" } else { "" };
        let mut ways = vec![target.network().to_string()];
        ways.extend(target.single().map(|ip| ip.to_string()));
        let (mut unreached, mut refused) = (0, None);
        for way in ways {
            // With a peer that does not answer it fails too, after lifting the ban here.
            let ran = self.haldir(&format!("unban {way} --json{mesh}")).await?;
            let answer: serde_json::Value = serde_json::from_str(&ran.text).unwrap_or_default();
            let failed = answer.get("peers_failed").and_then(serde_json::Value::as_u64).unwrap_or(0);
            unreached = unreached.max(failed);
            if !ran.ok() && failed == 0 {
                refused = Some(ran.reason());
            }
        }
        let mut left;
        let lifted = eventually!(Duration::from_secs(5), {
            left = self.bans().await;
            left.as_ref().is_some_and(|bans| !still_stopping(bans, target).contains(&target))
        });
        let Some(bans) = left else {
            return Err(Trouble::Lost("it ran, but the list of blocks cannot be read".into()));
        };
        let around = still_stopping(&bans, target);
        if let Some(why) = refused.filter(|_| !lifted) {
            return Err(format!("{target} is still blocked: {why}").into());
        }
        if !around.is_empty() {
            let nets: Vec<String> = around.iter().map(ToString::to_string).collect();
            let nets = nets.join(", ");
            let text =
                format!("{target} is still blocked, by {nets}. Unblock that, or never block {target}.");
            return Ok((Status::Failed, text));
        }
        let inside = bans.iter().filter_map(|b| Target::parse(&b.target).ok()).filter(|b| target.covers(*b));
        let inside = match inside.count() {
            0 => String::new(),
            n => format!(" {n} blocks of addresses inside it stay."),
        };
        Ok(if unreached > 0 {
            let peers = if unreached == 1 { "1 mesh peer".into() } else { format!("{unreached} mesh peers") };
            let text = format!("Not blocked here any more, but {peers} did not confirm.{inside}");
            (Status::Unconfirmed, text)
        } else {
            (Status::Done, format!("Haldir does not block {target} any more.{inside}"))
        })
    }

    pub async fn new_canary(&self, kind: CanaryKind) -> Result<Outcome, Trouble> {
        #[derive(Deserialize)]
        struct Made {
            id_hex: String,
            token: String,
            secret: Option<String>,
        }
        let ran = self.haldir_once(&format!("canary generate --kind {}", kind.argument())).await?;
        let made: Made = serde_json::from_str(&ran.text).map_err(|_| ran.reason())?;
        let bait = made.secret.map_or(made.token.clone(), |s| format!("{}\n{s}", made.token));
        // Whatever happens next, this is the only time its value can be shown.
        let (status, text) = match self.decoys(&made.id_hex, "active").await {
            Ok(()) => (Status::Done, "Active. Put it where only an intruder would look.".to_owned()),
            Err(why) => (Status::Unconfirmed, format!("Created, but maybe not active yet: {why}.")),
        };
        let mut outcome = Outcome::new(self.id(), status, text);
        outcome.bait = Some(bait);
        Ok(outcome)
    }

    pub async fn revoke_canary(&self, id: &str) -> Result<Ended, Trouble> {
        let ran = self.haldir(&format!("canary revoke --id {id}")).await?;
        if !ran.ok() {
            return Err(ran.reason().into());
        }
        Ok(match self.decoys(id, "revoked").await {
            Ok(()) => (Status::Done, "It does not catch anyone any more.".into()),
            Err(why) => (Status::Unconfirmed, format!("Revoked, but it may still catch someone: {why}.")),
        })
    }

    /// Haldir reads its decoys when it starts and when it reloads, not when they change.
    async fn decoys(&self, id: &str, status: &str) -> Result<(), String> {
        if !self.canary_is(id, status).await {
            return Err(format!("the list does not show it as {status}"));
        }
        let ready = self.ready()?;
        self.apply(&ready, Apply::Reload).await.map(|_| ()).map_err(Trouble::text)
    }

    async fn canary_is(&self, id: &str, status: &str) -> bool {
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
