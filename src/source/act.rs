//! Changes a node, then reads it again: an action counts as done only when the node shows it.

use std::time::Duration;

use serde::Deserialize;
use tokio::time::sleep;

use super::admin::{Admin, AdminError};
use super::remote::Remote;
use super::trouble::{AWAY, LOOK, Trouble, again};
use crate::actions::{CanaryKind, Outcome, Status};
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
        if let Some(why) = complaint(&self.error) {
            return why;
        }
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

/// What Haldir says went wrong, out of its answer or its log. About a mistake in the file it says
/// where first and what last, with the line itself in between: that one can hold a secret.
pub(super) fn complaint(said: &str) -> Option<String> {
    // systemd writes in the same log, and what follows its words is another matter.
    let of_systemd = |l: &str| {
        l.contains(".service: ")
            || ["Started ", "Starting ", "Stopped ", "Stopping "].iter().any(|word| l.starts_with(word))
    };
    let mut found: Vec<String> = Vec::new();
    let mut goes_on = false;
    for line in said.lines() {
        if let Ok(record) = serde_json::from_str::<serde_json::Value>(line) {
            if let Some(why) = record.get("error").and_then(serde_json::Value::as_str) {
                found = why.lines().map(str::to_owned).collect();
            }
            goes_on = false;
        } else if !found.is_empty() && line.contains("its log has the reason") {
            // `haldir reload` in the unit says this below the reason itself.
            goes_on = false;
        } else if let Some(why) = line.strip_prefix("error: ").or_else(|| line.strip_prefix("Error: ")) {
            found = vec![why.to_owned()];
            goes_on = true;
        } else if of_systemd(line) {
            goes_on = false;
        } else if goes_on {
            found.push(line.to_owned());
        }
    }
    let first = found.first()?.trim_start_matches("configuration error: ");
    let at = found.iter().find_map(|l| {
        let (_, rest) = l.split_once(" at line ")?;
        rest.split(|c: char| !c.is_ascii_digit()).next().filter(|n| !n.is_empty())
    });
    let last = found.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or(first);
    let what = match at {
        Some(line) => format!("line {line}: {}", last.split(", expected one of").next().unwrap_or(last)),
        None => first.to_owned(),
    };
    Some(clean(what.trim().trim_end_matches('.'), 700)).filter(|w| !w.is_empty())
}

/// A status and what to tell the reader.
pub type Ended = (Status, String);

#[derive(Debug, Clone, Deserialize)]
pub struct Health {
    pub online: bool,
    version: String,
    /// The program that answers. From 0.3.9 `version` is what the running Haldir says in its counters,
    /// and `unknown` when they are off or late.
    command_version: Option<String>,
    /// What its file says, also when Haldir has not read it yet.
    pub shadow_mode: bool,
    pub outbox_dead_letter: u64,
    #[serde(default)]
    pub outbox_pending: u64,
}

impl Health {
    /// The version that runs, or that of the program when the running one does not say it.
    pub(super) fn version(&self) -> &str {
        let own = self.command_version.as_deref().filter(|_| self.version == "unknown");
        own.unwrap_or(&self.version)
    }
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
        let at = self.open()?.at;
        self.script(&at.manage_as, script, limit).await
    }

    /// The same, again if the connection drops.
    pub(super) async fn look(&self, script: &str) -> Result<Ran, Trouble> {
        again!(self.manage(script, LIMIT).await)
    }

    /// Whether this login may change the service. Nothing is done.
    pub async fn can_manage(&self) -> Result<(), Trouble> {
        self.look(":").await.map(|_| ())
    }

    pub fn at(&self) -> Result<super::discover::Installation, String> {
        self.ready().map(|r| r.at)
    }

    pub async fn health(&self) -> Result<Health, Trouble> {
        let ran = self.haldir("status --json").await?;
        serde_json::from_str(&ran.text).map_err(|_| ran.reason().into())
    }

    /// Asked about a Haldir that was just seen running: that one question fails says nothing about it.
    pub(super) async fn still_well(&self) -> Result<Health, Trouble> {
        let end = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            match self.health().await {
                Err(Trouble::Refused(_)) if tokio::time::Instant::now() < end => sleep(LOOK).await,
                Err(Trouble::Refused(why)) => {
                    return Err(Trouble::Lost(format!("Haldir did not say how it is: {why}")));
                }
                other => return other,
            }
        }
    }

    pub(super) async fn admin(&self, path: &str) -> Result<String, AdminError> {
        let endpoint = self.ready().ok().and_then(|r| r.endpoint).ok_or(AdminError::Closed)?;
        Admin::new(endpoint).get(path).await
    }

    pub(super) async fn counters(&self) -> Option<parse::Metrics> {
        self.admin("/metrics").await.ok().map(|text| parse::metrics(&text))
    }

    /// The counters before a change. One lost answer must not decide what happens to the node.
    pub(super) async fn counters_before(&self) -> Result<parse::Metrics, Trouble> {
        for _ in 0..4 {
            if let Some(counters) = self.counters().await {
                return Ok(counters);
            }
            // The server first: a connection that was away says nothing about Haldir.
            if !self.answers().await {
                return Err("the connection was lost before it began".into());
            }
            sleep(LOOK).await;
        }
        Err("Haldir does not answer on its admin address, so nobody could tell whether it takes a change"
            .into())
    }

    /// Puts failed deliveries back in the queue and waits for how they end this time.
    pub async fn retry_deliveries(&self) -> Result<Ended, Trouble> {
        let ran = self.haldir_once("bans requeue-dead-letters").await?;
        if !ran.ok() {
            return Err(ran.reason().into());
        }
        let mut health = self.health().await?;
        let end = tokio::time::Instant::now() + Duration::from_secs(12);
        while health.outbox_pending > 0 && tokio::time::Instant::now() < end {
            sleep(LOOK).await;
            health = self.health().await?;
        }
        Ok(match (health.outbox_dead_letter, health.outbox_pending) {
            (0, 0) => {
                (Status::Done, "Nothing is left waiting: each was delivered, or its block had ended.".into())
            }
            (0, n) => (Status::Unconfirmed, format!("They are on their way: {n} still waiting.")),
            (n, _) => {
                let why = self.last_dead_letter().await.map(|why| format!(" {why}.")).unwrap_or_default();
                (Status::Failed, format!("{n} failed again.{why}"))
            }
        })
    }

    async fn last_dead_letter(&self) -> Option<String> {
        let ran = self.haldir("bans dead-letters --limit 500 --json").await.ok()?;
        let rows: Vec<serde_json::Value> = serde_json::from_str(&ran.text).ok()?;
        let why = rows.iter().rev().find_map(|r| r.get("last_error")?.as_str())?;
        Some(parse::without_addresses(&clean(why.trim_end_matches('.'), 700)))
    }

    /// The alert channel answers, or says why not.
    pub async fn test_alert(&self) -> Result<Ended, Trouble> {
        let ran = self.haldir_once("test-alert").await?;
        if ran.ok() {
            Ok((Status::Done, "The alert channel took the message. Look there for it.".into()))
        } else {
            Err(parse::without_addresses(&ran.reason()).into())
        }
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
            Ok(()) => {
                let id = made.id_hex.get(..8).unwrap_or(&made.id_hex);
                (
                    Status::Done,
                    format!("Active as decoy {}. Put it where only an intruder would look.", clean(id, 8)),
                )
            }
            Err(why) => (Status::Unconfirmed, format!("Created, but maybe not active yet: {why}.")),
        };
        let mut outcome = Outcome::new(self.id(), status, text);
        outcome.bait = Some(bait);
        Ok(outcome)
    }

    pub async fn revoke_canary(&self, id: &str) -> Result<Ended, Trouble> {
        let ran = self.haldir(&format!("canary revoke --id {id}")).await?;
        // A second try, after a lost connection, is refused because the first one worked.
        if !ran.ok() && !self.canary_is(id, "revoked").await {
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
        self.reload().await.map(|_| ()).map_err(Trouble::text)
    }

    async fn canary_is(&self, id: &str, status: &str) -> bool {
        self.canaries(status).await.is_ok_and(|ids| ids.iter().any(|one| one == id))
    }

    /// The decoys in this state, by their number.
    pub(super) async fn canaries(&self, status: &str) -> Result<Vec<String>, Trouble> {
        let ran = self.haldir("canary list --json").await?;
        let list: Vec<serde_json::Value> = serde_json::from_str(&ran.text).map_err(|_| ran.reason())?;
        let there = list.iter().filter(|c| c["status"] == status);
        Ok(there.filter_map(|c| c["id_hex"].as_str().map(str::to_owned)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::complaint;

    #[test]
    fn a_mistake_in_the_file_is_told_with_its_line_and_without_its_text() {
        let toml = "error: configuration error: failed to parse TOML configuration: TOML parse error at line 7, \
            column 1\n  |\n7 | password = \"hidden\"\n  | ^^^\nunknown field `password`, expected one of `mode`\n\n";
        assert_eq!(complaint(toml).unwrap(), "line 7: unknown field `password`");
        let log = format!("Started haldir.service - Haldir.\n{toml}haldir.service: Main process exited");
        assert_eq!(complaint(&log).unwrap(), "line 7: unknown field `password`");
        let json = r#"{"level":"WARN","message":"SIGHUP reload rejected","error":"configuration error: TOML parse error at line 1, column 1\n  |\n1 | a\nunknown field `a`, expected one of `b`\n"}"#;
        assert_eq!(complaint(json).unwrap(), "line 1: unknown field `a`");
        let start = "error: HTTP server error: failed to bind listener `nonsense`: invalid socket address\nhaldir.service: Failed";
        assert!(complaint(start).unwrap().ends_with("`nonsense`: invalid socket address"));
        // From 0.3.14 the unit reloads with `haldir reload`, which writes in the same log.
        let refused = "error: the daemon refused `/etc/haldir/haldir.toml` and keeps its old configuration; its log has the reason: journalctl -u haldir";
        let log = format!("{json}\n{refused}\nhaldir.service: Control process exited");
        assert_eq!(complaint(&log).unwrap(), "line 1: unknown field `a`");
        assert!(complaint(refused).unwrap().starts_with("the daemon refused `"));
        assert_eq!(complaint("{\"message\":\"all is well\"}\nStopped"), None);
        // Started again, and cut there.
        for start in ["Started haldir.service - Haldir.", "Started Haldir Honeypot.", "Stopped Haldir."] {
            let log = format!("{toml}haldir.service: Main process exited\n{start}\nmore of it");
            assert_eq!(complaint(&log).unwrap(), "line 7: unknown field `password`");
        }
    }
}
