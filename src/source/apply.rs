//! Gives Haldir a new configuration, and takes it back when Haldir does not run with it.

use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::act::{Ended, Health, LIMIT};
use super::file::{BUSY, CHANGED, REFUSED, replace, restore, settled};
use super::probe::SERVICE;
use super::remote::{Ready, Remote};
use super::shell::quote;
use super::trouble::{AWAY, LOOK, Trouble, again};
use crate::actions::Status;

/// How a new configuration takes effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apply {
    Reload,
    Restart,
}

impl Remote {
    /// `haldir.toml` exactly as it is.
    pub async fn read_config(&self) -> Result<String, Trouble> {
        let at = self.at()?;
        // The mark keeps empty lines at the end of the file.
        let script = format!("cat {} && printf '#'", quote(at.config.as_str()));
        let ran = again!(self.script(&at.run_as, &script, LIMIT).await)?;
        let text = ran.text.strip_suffix('#').filter(|_| ran.ok());
        text.map(str::to_owned)
            .ok_or_else(|| format!("the configuration cannot be read: {}", ran.reason()).into())
    }

    /// Replaces the configuration and puts the old one back if Haldir does not take it.
    pub async fn configure(&self, old: &str, new: &str, how: Apply, shadow: bool) -> Result<Ended, Trouble> {
        // The node waits for its turn, then has a deadline of its own.
        let patience = LIMIT * 2;
        let ready = self.ready()?;
        let backup = match self.manage(&replace(&ready, old, new), patience).await {
            // The script may still run: the file is read when nobody writes it any more.
            Err(Trouble::Lost(why)) => {
                let now = self.look(&settled(&ready)).await?;
                if now.text.strip_suffix('#') != Some(new) {
                    let text = format!("{why}. When the node was read again, its file was not the new one");
                    return Err(Trouble::Lost(text));
                }
                None
            }
            Err(why) => return Err(why),
            Ok(ran) => Some(match ran.code {
                0 => ran.text.trim().to_owned(),
                CHANGED => {
                    let why = "the configuration on the node changed in the meantime. Nothing was touched";
                    return Err(why.into());
                }
                REFUSED => {
                    return Err(format!("Haldir refused it: {}. Nothing was touched", ran.reason()).into());
                }
                BUSY => {
                    let why =
                        "someone else is changing this file, or the node is too slow. Nothing was touched";
                    return Err(why.into());
                }
                _ => {
                    let why =
                        format!("the file could not be replaced: {}. Nothing was touched", ran.reason());
                    return Err(why.into());
                }
            }),
        };
        let kept = backup.map(|b| format!(" The previous file is {b}.")).unwrap_or_default();
        let why = match self.apply(&ready, how).await {
            Ok(health) if health.shadow_mode != shadow => "Haldir kept its old mode".to_owned(),
            Ok(_) => {
                self.changed.notify_one();
                return Ok((Status::Done, format!("Active now.{kept}")));
            }
            // Going back needs the node too, and the new file may be fine.
            Err(Trouble::Lost(why)) => {
                let text =
                    format!("{why} after the file was replaced. When the node is back, check it.{kept}");
                return Err(Trouble::Lost(text));
            }
            Err(Trouble::Refused(why)) => why,
        };
        let back = match self.look(&restore(&ready, old, new)).await {
            Ok(ran) if ran.ok() => self.apply(&ready, how).await,
            Ok(ran) if ran.code == CHANGED => {
                let text = format!(
                    "{why}. Meanwhile someone else changed the file, so the previous one was not put back.{kept}"
                );
                return Err(text.into());
            }
            Ok(ran) => {
                let text = format!("{why}. The previous file could not be put back: {}.{kept}", ran.reason());
                return Err(text.into());
            }
            Err(again) => {
                let text = format!("{why}. {} while putting the previous file back.{kept}", again.text());
                return Err(Trouble::Lost(text));
            }
        };
        Err(match back {
            Ok(_) => format!("{why}. The previous configuration is back and running").into(),
            Err(Trouble::Lost(again)) => {
                Trouble::Lost(format!("{why}. The previous file is back, but {again} before it was applied"))
            }
            Err(Trouble::Refused(again)) => format!("{why}. The previous file is back, but: {again}").into(),
        })
    }

    pub async fn apply(&self, ready: &Ready, how: Apply) -> Result<Health, Trouble> {
        match how {
            Apply::Restart => self.restart().await,
            Apply::Reload => {
                let before = self.counters().await;
                let ran = if ready.at.service {
                    self.look(&format!("systemctl reload {SERVICE}")).await?
                } else {
                    again!(self.script(&ready.at.run_as, &hang_up(ready.at.config.as_str()), LIMIT).await)?
                };
                if !ran.ok() {
                    return Err(ran.reason().into());
                }
                let Some(before) = before else {
                    return Err("Haldir did not say whether it accepted the configuration".into());
                };
                // Counted from the first answer: the connection may be away for a while.
                let mut end = None;
                let given_up = Instant::now() + AWAY;
                while end.is_none_or(|end| Instant::now() < end) {
                    if Instant::now() > given_up {
                        return Err(Trouble::Lost("the connection was lost".into()));
                    }
                    if let Some(now) = self.counters().await {
                        end.get_or_insert_with(|| Instant::now() + Duration::from_secs(10));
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

    pub async fn restart(&self) -> Result<Health, Trouble> {
        let before = self.started_at().await?;
        match self
            .manage(&format!("systemctl reset-failed {SERVICE}; systemctl restart {SERVICE}"), LIMIT * 2)
            .await
        {
            Ok(ran) if !ran.ok() => {
                return Err(format!("Haldir did not start again: {}", ran.reason()).into());
            }
            // The order may have arrived: the node is asked once it is back.
            Ok(_) | Err(Trouble::Lost(_)) => {}
            Err(why) => return Err(why),
        }
        let health = self.settled().await?;
        self.changed.notify_one();
        if self.started_at().await? == before {
            return Err("the connection was lost before Haldir got the order. It was not restarted".into());
        }
        Ok(health)
    }

    /// Differs after every start.
    async fn started_at(&self) -> Result<String, Trouble> {
        let ran = self.look(&format!("systemctl show {SERVICE} -p ExecMainStartTimestampMonotonic")).await?;
        if ran.ok() { Ok(ran.text) } else { Err(ran.reason().into()) }
    }

    /// Haldir answers twice, two seconds apart: a service that keeps crashing answers in between.
    /// Only an answer from the node can say that it does not start.
    pub(super) async fn settled(&self) -> Result<Health, Trouble> {
        let end = Instant::now() + Duration::from_secs(20);
        let mut steady = 0;
        loop {
            if self.is_crashing().await? {
                break;
            }
            // Haldir that does not answer yet is not an error, a node that is away is.
            let health = match self.health().await {
                Err(Trouble::Lost(why)) => return Err(Trouble::Lost(why)),
                other => other.ok().filter(|h| h.online),
            };
            steady = if health.is_some() { steady + 1 } else { 0 };
            match health {
                Some(health) if steady == 2 => return Ok(health),
                Some(_) => sleep(Duration::from_secs(2)).await,
                None if Instant::now() > end => break,
                None => sleep(LOOK).await,
            }
        }
        Err(format!("Haldir does not start: {}", self.last_words().await).into())
    }

    /// systemd is about to start it again, or gave up.
    async fn is_crashing(&self) -> Result<bool, Trouble> {
        let script = format!("systemctl show {SERVICE} -p ActiveState -p SubState");
        let text = self.look(&script).await?.text;
        Ok(text.contains("SubState=auto-restart") || text.contains("ActiveState=failed"))
    }

    /// Why it stopped, from its own log.
    async fn last_words(&self) -> String {
        let script = format!("journalctl -u {SERVICE} -n 40 -o cat --no-pager | grep -i error | tail -1");
        let ran = self.look(&script).await;
        let said = ran.ok().filter(|r| !r.text.trim().is_empty()).map(|r| r.reason());
        said.unwrap_or_else(|| format!("its log does not say why. Look at `journalctl -u {SERVICE}`"))
    }
}

/// `haldir reload` signals the first Haldir it finds, which can be another one. This one is told
/// by its configuration.
fn hang_up(config: &str) -> String {
    format!(
        "set -- $(ps -axo pid=,args= | H={} awk 'index($0, ENVIRON[\"H\"]) && / run /{{print $1}}')\n\
         [ $# = 1 ] || {{ echo 'it is not clear which process is this Haldir, so reload it by hand' >&2; exit 1; }}\n\
         kill -HUP \"$1\"",
        quote(config)
    )
}
