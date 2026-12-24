//! Moves Haldir to another version, and back when the new one does not run.

use std::time::Duration;

use serde::Deserialize;

use super::act::{Ended, Health, LIMIT, Ran};
use super::remote::Remote;
use super::shell::quote;
use super::trouble::Trouble;
use crate::actions::Status;

/// Downloads a release.
const UPDATE_LIMIT: Duration = Duration::from_secs(240);

impl Remote {
    /// The running version and the one an update or a rollback leads to.
    pub async fn other_version(&self, up: bool) -> Result<(String, String), Trouble> {
        #[derive(Deserialize)]
        struct Check {
            current_version: String,
            target_version: String,
            update_available: bool,
        }
        let plain = |v: &str| v.trim().trim_start_matches("haldir ").trim_start_matches('v').to_owned();
        let (from, to) = if up {
            let ran = self.update("--check").await?;
            let check: Check = serde_json::from_str(&ran.text).map_err(|_| ran.reason())?;
            if !check.update_available {
                return Err(format!("{} is already the latest version", plain(&check.current_version)).into());
            }
            (plain(&check.current_version), plain(&check.target_version))
        } else {
            let binary = quote(self.ready()?.at.binary.as_str());
            let ran = self.manage(&format!("{binary}.prev --version && {binary} --version"), LIMIT).await?;
            match ran.text.lines().collect::<Vec<_>>().as_slice() {
                [to, from] if ran.ok() => (plain(from), plain(to)),
                _ => return Err("there is no previous version on this node".into()),
            }
        };
        let valid =
            |v: &String| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b));
        if valid(&from) && valid(&to) {
            Ok((from, to))
        } else {
            Err("the version has an unexpected form".into())
        }
    }

    /// Updates or goes back. A new version that does not run is replaced by the old one.
    pub async fn change_version(&self, arguments: &str, to: &str, undo: bool) -> Result<Ended, Trouble> {
        let sent = self.update(&format!("{arguments} --restart-systemd")).await;
        if let Ok(ran) = &sent
            && !ran.ok()
        {
            return Err(ran.reason().into());
        }
        let why = match (self.runs(to).await, sent) {
            (Ok(_), _) => return Ok((Status::Done, format!("Haldir {to} is running."))),
            // It may still be downloading: going back now would get in its way.
            (Err(why), Err(Trouble::Lost(lost))) => {
                return Err(Trouble::Lost(format!("{lost} halfway. {}. Look again in a minute", why.text())));
            }
            (Err(Trouble::Refused(why)), _) if undo => why,
            (Err(why), _) => return Err(why),
        };
        let back = self.update("--rollback --restart-systemd").await;
        let running = match back {
            Ok(ran) if ran.ok() => self.settled().await.map(|h| h.version),
            Ok(ran) => Err(ran.reason().into()),
            Err(why) => Err(why),
        };
        Err(match running {
            Ok(version) => format!("{why}. It went back to {version}, which is running").into(),
            Err(again) => format!("{why}. Going back failed too: {}", again.text()).into(),
        })
    }

    async fn update(&self, arguments: &str) -> Result<Ran, Trouble> {
        let binary = self.ready()?.at.binary;
        self.manage(&format!("{} update {arguments} --json", quote(binary.as_str())), UPDATE_LIMIT).await
    }

    /// After an update or a rollback.
    async fn runs(&self, version: &str) -> Result<Health, Trouble> {
        let health = self.settled().await?;
        self.changed.notify_one();
        let running = health.version.trim_start_matches("haldir ").to_owned();
        if running == version {
            Ok(health)
        } else {
            Err(format!("Haldir runs {running}, not {version}").into())
        }
    }
}
