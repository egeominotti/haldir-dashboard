//! Moves Haldir to another version, and back when the new one does not run.

use std::time::Duration;

use serde::Deserialize;

use super::act::{Ended, LIMIT, Ran};
use super::job::{End, Work};
use super::remote::Remote;
use super::shell::quote;
use super::trouble::Trouble;
use crate::actions::Status;

/// Looks for a release.
const UPDATE_LIMIT: Duration = Duration::from_secs(60);

/// The version of a program that cannot say it.
pub const UNKNOWN: &str = "unknown";
const STRANGE: &str = "the version has an unexpected form";

#[derive(Deserialize)]
struct Check {
    current_version: String,
    target_version: String,
    update_available: bool,
}

impl Check {
    fn read(ran: &Ran) -> Result<Self, Trouble> {
        serde_json::from_str(&ran.text).map_err(|_| offline(ran.reason()).into())
    }
}

impl Remote {
    /// The latest release. Haldir on the node looks for it, and changes nothing, so its own user is
    /// enough: not every login may become root.
    pub async fn newest_version(&self) -> Result<String, Trouble> {
        let at = self.ready()?.at;
        let (run_as, script) = at.as_service(at.haldir("update --check --json"));
        let newest = plain(&Check::read(&self.script(&run_as, &script, UPDATE_LIMIT).await?)?.target_version);
        if is_version(&newest) { Ok(newest) } else { Err(STRANGE.into()) }
    }

    /// The running version and the one an update or a rollback leads to.
    pub async fn other_version(&self, up: bool) -> Result<(String, String), Trouble> {
        let (from, to) = if up {
            let check = Check::read(&self.update("--check").await?)?;
            if !check.update_available {
                return Err(format!("{} is already the latest version", plain(&check.current_version)).into());
            }
            (plain(&check.current_version), plain(&check.target_version))
        } else {
            let at = self.ready()?.at;
            let (binary, config) = (quote(at.binary.as_str()), quote(at.config.as_str()));
            // The path can be a link. The previous program is next to what it leads to.
            let script = format!(
                "p=$(readlink -f {binary})\n\"$p.prev\" --version && {{ \"$p\" --version || echo {UNKNOWN}; }}"
            );
            let ran = self.manage(&script, LIMIT).await?;
            let (to, from) = match ran.text.lines().collect::<Vec<_>>().as_slice() {
                [to, from] if ran.ok() => (plain(to), plain(from)),
                _ => return Err("there is no previous version on this node".into()),
            };
            // An older Haldir does not start with a setting it does not know.
            let script = format!(
                "p=$(readlink -f {binary})\ncd {} 2>/dev/null\n\"$p.prev\" validate-config --config {config} >/dev/null",
                quote(at.dir.as_str())
            );
            let ran = self.script(&at.run_as, &script, LIMIT).await?;
            if !ran.ok() {
                return Err(format!(
                    "Haldir {to} would not start with the present configuration: {}. Change that first",
                    ran.reason()
                )
                .into());
            }
            (from, to)
        };
        if is_version(&from) && is_version(&to) { Ok((from, to)) } else { Err(STRANGE.into()) }
    }

    /// Moves to the version in the plan. The node goes back by itself when it does not run.
    pub async fn change_version(&self, to: &str, up: bool) -> Result<Ended, Trouble> {
        let ready = self.ready()?;
        // One that does not run has nothing to lose.
        if self.health().await.is_ok_and(|h| h.online) {
            self.would_start().await?;
        }
        let work = if up { Work::Update(to) } else { Work::Rollback(to) };
        let report = self.carry(&ready, &work).await?;
        self.changed.notify_one();
        match report.end {
            End::Done => {}
            End::Untouched(why) => {
                return Err(format!("{}. The present version stays", offline(why)).into());
            }
            End::Back(why) => {
                let now = self.health().await.map(|h| plain(h.version())).unwrap_or_else(|_| "before".into());
                return Err(format!(
                    "Haldir {to} does not start: {why}. It went back to {now}, which is running"
                )
                .into());
            }
            End::Down(why) | End::Stuck(why) | End::Unsure(why) => {
                return Err(format!(
                    "Haldir {to} does not start: {why}. The version from before is back, but it does not run either"
                )
                .into());
            }
        }
        let running = plain(self.still_well().await?.version());
        if running == to {
            Ok((Status::Done, format!("Haldir {to} is running.")))
        } else {
            Err(format!("Haldir runs {running}, not {to}").into())
        }
    }

    async fn update(&self, arguments: &str) -> Result<Ran, Trouble> {
        let binary = self.ready()?.at.binary;
        self.manage(&format!("{} update {arguments} --json", quote(binary.as_str())), UPDATE_LIMIT).await
    }
}

fn is_version(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
}

fn plain(version: &str) -> String {
    version.trim().trim_start_matches("haldir ").trim_start_matches('v').to_owned()
}

/// Haldir calls it a configuration error when it cannot look for releases.
fn offline(why: String) -> String {
    let lower = why.to_ascii_lowercase();
    if let Some((_, status)) = lower.rsplit_once("returned http ")
        && lower.contains("failed to resolve latest release")
    {
        return format!("github.com did not say which version is the latest: it answered {status}");
    }
    if ["latest release", "error sending request", "dns error", "timed out", "connect error"]
        .iter()
        .any(|sign| lower.contains(sign))
    {
        "the node cannot reach github.com, where new versions are".into()
    } else {
        why
    }
}

#[cfg(test)]
mod tests {
    use super::offline;

    #[test]
    fn a_github_that_answers_is_not_called_unreachable() {
        let limited = offline(
            "failed to resolve latest release: `https://github.com/x/releases/latest` returned HTTP 429"
                .into(),
        );
        assert_eq!(limited, "github.com did not say which version is the latest: it answered 429");
        assert!(offline("error sending request for url".into()).contains("cannot reach github.com"));
        let missing = "download `https://github.com/x/SHA256SUMS` returned HTTP 404";
        assert_eq!(offline(missing.into()), missing);
        assert_eq!(offline("line 4 is wrong".into()), "line 4 is wrong");
    }
}
