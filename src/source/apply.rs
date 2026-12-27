//! Gives Haldir a new configuration, and takes it back when Haldir does not run with it.

use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::act::{Ended, Health, LIMIT, complaint};
use super::job::{End, Work, hang_up, one};
use super::remote::Remote;
use super::shell::quote;
use super::trouble::{AWAY, LOOK, Trouble, again};
use crate::actions::Status;
use crate::parse::{Metrics, clean};

/// How long systemd may take to stop Haldir: a program that hangs gets 90 seconds before it is
/// ended, if nobody set another time.
const STOPPING: Duration = Duration::from_secs(180);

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

    /// Asks Haldir whether it would take this text. Nothing changes.
    pub async fn check_config(&self, text: &str) -> Result<(), Trouble> {
        let at = self.at()?;
        let script = format!(
            "umask 077\nt=$(mktemp) || exit 0\ntrap 'rm -f \"$t\"' EXIT\nprintf %s {} > \"$t\" || exit 0\n\
             cd {} 2>/dev/null\n{} validate-config --config \"$t\" >/dev/null",
            quote(text),
            quote(at.dir.as_str()),
            quote(at.binary.as_str()),
        );
        let ran = again!(self.script(&at.run_as, &script, LIMIT).await)?;
        if ran.ok() { Ok(()) } else { Err(ran.reason().into()) }
    }

    /// Replaces the configuration. The node puts the old one back if Haldir does not take it, even
    /// when nobody is connected any more.
    pub async fn configure(&self, old: &str, new: &str, how: Apply, shadow: bool) -> Result<Ended, Trouble> {
        const BACK: &str = "The previous configuration is back and running";
        let ready = self.ready()?;
        // Read first: without it nobody could tell whether Haldir took the change.
        let before = match how {
            Apply::Reload => Some(self.counters_before().await.map_err(untouched)?),
            Apply::Restart => None,
        };
        let fails = if how == Apply::Restart { "Haldir does not start" } else { "Haldir refused it" };
        let report = self.carry(&ready, &Work::Configure { old, new, how }).await?;
        match report.end {
            End::Done => {}
            End::Untouched(why) => return Err(format!("{why}. Nothing was touched").into()),
            End::Back(why) => return Err(format!("{fails}: {why}. {BACK}").into()),
            End::Down(why) => {
                let text =
                    format!("{fails}: {why}. The previous file is back, but Haldir does not run with it");
                return Err(text.into());
            }
        }
        self.changed.notify_one();
        let kept = report.backup.map(|b| format!(" The previous file is {b}.")).unwrap_or_default();
        let taken = match before {
            Some(before) => self.confirmed(&before).await,
            None => self.health().await,
        };
        let why = match taken {
            Ok(health) if health.shadow_mode == shadow => {
                return Ok((Status::Done, format!("Active now.{kept}")));
            }
            Ok(_) => "Haldir kept its old mode".to_owned(),
            // Going back needs the node too, and the new file may be fine.
            Err(Trouble::Lost(why)) => {
                let text =
                    format!("{why} after the file was replaced. When the node is back, check it.{kept}");
                return Err(Trouble::Lost(text));
            }
            Err(Trouble::Refused(why)) => why,
        };
        Err(match self.carry(&ready, &Work::Configure { old: new, new: old, how }).await {
            Ok(back) => match back.end {
                End::Done => format!("{why}. {BACK}").into(),
                End::Untouched(again) => {
                    format!("{why}. The previous file could not be put back: {again}.{kept}").into()
                }
                End::Back(again) | End::Down(again) => {
                    format!("{why}. Haldir does not run with the previous file either: {again}.{kept}").into()
                }
            },
            Err(again) => {
                Trouble::Lost(format!("{why}. {} while putting the previous file back.{kept}", again.text()))
            }
        })
    }

    /// Whether Haldir can be told to read its configuration again. Nothing changes.
    pub async fn can_reload(&self) -> Result<(), Trouble> {
        let ready = self.ready()?;
        if ready.at.service {
            return Ok(());
        }
        let ran = self.look(&format!("{}one >/dev/null", one(&ready))).await?;
        if ran.ok() { Ok(()) } else { Err(ran.reason().into()) }
    }

    /// Haldir reads its configuration again.
    pub async fn reload(&self) -> Result<Health, Trouble> {
        let ready = self.ready()?;
        let before = self.counters_before().await?;
        let script = if ready.at.service {
            format!("systemctl reload {}", quote(ready.at.unit.as_str()))
        } else {
            hang_up(&ready)
        };
        let ran = self.look(&script).await?;
        if !ran.ok() {
            return Err(ran.reason().into());
        }
        self.confirmed(&before).await
    }

    /// Haldir counts every configuration it takes and every one it refuses.
    async fn confirmed(&self, before: &Metrics) -> Result<Health, Trouble> {
        // Only the time in which the node answers counts: the connection may be away for a while.
        let mut answering: Option<Instant> = None;
        let mut heard = Instant::now();
        // One that comes and goes would never reach either end, and later actions wait for this one.
        let last = heard + AWAY + Duration::from_secs(15);
        loop {
            match self.counters().await {
                Some(now) if now.reloads > before.reloads => return self.health().await,
                Some(now) if now.reloads_refused > before.reloads_refused => {
                    let why = self.last_words(None).await;
                    return Err(format!("Haldir refused the configuration while loading it: {why}").into());
                }
                Some(_) => {
                    heard = Instant::now();
                    if answering.get_or_insert(heard).elapsed() > Duration::from_secs(10) {
                        return Err("Haldir did not confirm the new configuration within 10 seconds".into());
                    }
                }
                None => {
                    answering = None;
                    if self.ready().is_err() {
                        self.hurry();
                    }
                    if heard.elapsed() > AWAY {
                        return Err(Trouble::Lost("the connection was lost".into()));
                    }
                }
            }
            if Instant::now() > last {
                return Err(Trouble::Lost("Haldir answers only now and then, and did not confirm it".into()));
            }
            sleep(LOOK).await;
        }
    }

    pub async fn restart(&self) -> Result<Ended, Trouble> {
        // Asked for only here: once the order is out, a node that is away must not read as a refusal.
        let unit = quote(self.at()?.unit.as_str());
        let before = self.service(&unit).await?;
        let order = format!("systemctl reset-failed {unit}; systemctl restart {unit}");
        let carried_out = match self.manage(&order, LIMIT * 2).await {
            Ok(ran) if !ran.ok() => {
                // Its last line only says where to read more.
                let why = ran.error.lines().find(|l| l.starts_with("Job for "));
                let why = why.map_or_else(|| ran.reason(), |l| clean(l.trim_end_matches('.'), 300));
                return Err(format!("Haldir did not start again: {why}").into());
            }
            Ok(_) => true,
            // The order may have arrived: the node is asked once it is back.
            Err(Trouble::Lost(_)) => false,
            Err(why) => return Err(why),
        };
        let ended = self.settled(&unit, &before, carried_out).await?;
        self.changed.notify_one();
        Ok(ended)
    }

    /// Haldir answers twice, two seconds apart: a service that keeps crashing answers in between.
    /// Only an answer from the node can say that it does not start. Unless the order was `carried_out`
    /// nobody knows yet whether there was another start than the one `before`.
    async fn settled(&self, unit: &str, before: &Service, carried_out: bool) -> Result<Ended, Trouble> {
        let last = Instant::now() + STOPPING;
        // From the first answer: the connection may have been away for longer than that.
        let mut end: Option<Instant> = None;
        let mut unclear: Option<Instant> = None;
        let mut steady = 0;
        loop {
            let service = match self.service(unit).await {
                Ok(service) => service,
                // The order was given: a server that is too busy to say more is asked again.
                Err(Trouble::Refused(why)) => {
                    if unclear.get_or_insert_with(Instant::now).elapsed() > AWAY {
                        let text = format!("The server does not say whether Haldir runs again: {why}.");
                        return Ok((Status::Unconfirmed, text));
                    }
                    sleep(LOOK).await;
                    continue;
                }
                Err(lost) => return Err(lost),
            };
            unclear = None;
            let is_old = !carried_out && before.started == service.started;
            if service.crashing && !is_old {
                break;
            }
            if service.busy {
                if Instant::now() > last {
                    let text =
                        "The server is still stopping or starting Haldir. Look at the node in a while.";
                    return Ok((Status::Unconfirmed, text.into()));
                }
                (end, steady) = (None, 0);
                sleep(LOOK).await;
                continue;
            }
            let end = *end.get_or_insert_with(|| Instant::now() + Duration::from_secs(20));
            if is_old {
                // What was sent into a dead connection can still arrive.
                if Instant::now() > end {
                    let text = "The connection was lost, and Haldir has not started again so far. It may \
                                still do so: look at the node.";
                    return Ok((Status::Unconfirmed, text.into()));
                }
                sleep(LOOK).await;
                continue;
            }
            // Haldir that does not answer yet is not an error, a node that is away is.
            let online = match self.health().await {
                Err(Trouble::Lost(why)) => return Err(Trouble::Lost(why)),
                other => other.is_ok_and(|h| h.online),
            };
            steady = if online { steady + 1 } else { 0 };
            if steady == 2 {
                return Ok((Status::Done, "It is running again.".into()));
            }
            if !online && Instant::now() > end {
                break;
            }
            sleep(if online { Duration::from_secs(2) } else { LOOK }).await;
        }
        // Only from this start: an older one can have failed for a reason that is gone.
        Err(format!("Haldir does not start: {}", self.last_words(before.asked).await).into())
    }

    async fn service(&self, unit: &str) -> Result<Service, Trouble> {
        const ASKED: &str = "-p ActiveState -p SubState -p Job -p ExecMainStartTimestampMonotonic";
        let ran = self.look(&format!("systemctl show {unit} {ASKED} && date +Asked=%s")).await?;
        if ran.ok() { Ok(Service::read(&ran.text)) } else { Err(ran.reason().into()) }
    }

    /// What went wrong last, from its own log, in the seconds of its own clock.
    async fn last_words(&self, since: Option<u64>) -> String {
        let Ok(at) = self.at() else { return "its log cannot be read".into() };
        let unit = at.unit.as_str();
        let since = since.map(|at| format!(" --since @{at}")).unwrap_or_default();
        let script = format!("journalctl -u {} -n 80 -o cat --no-pager{since}", quote(unit));
        let said = self.look(&script).await.ok().and_then(|ran| complaint(&ran.text));
        said.unwrap_or_else(|| format!("its log does not say why. Look at `journalctl -u {unit}`"))
    }
}

/// What systemd says about Haldir.
struct Service {
    /// Differs after every start.
    started: String,
    /// systemd is about to start it again, or gave up.
    crashing: bool,
    /// On its way from one state to another.
    busy: bool,
    /// When the node said so, in seconds.
    asked: Option<u64>,
}

impl Service {
    fn read(said: &str) -> Self {
        let value = |name: &str| said.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('='));
        let state = value("ActiveState").unwrap_or_default();
        let waits = value("Job").is_some_and(|job| !matches!(job.trim(), "" | "0"));
        Self {
            started: value("ExecMainStartTimestampMonotonic").unwrap_or_default().to_owned(),
            crashing: state == "failed"
                || value("SubState").is_some_and(|sub| sub.starts_with("auto-restart")),
            busy: waits || matches!(state, "activating" | "deactivating" | "reloading"),
            asked: value("Asked").and_then(|at| at.trim().parse().ok()),
        }
    }
}

fn untouched(why: Trouble) -> Trouble {
    match why {
        Trouble::Refused(why) => Trouble::Refused(format!("{why}. Nothing was touched")),
        lost @ Trouble::Lost(_) => lost,
    }
}

#[cfg(test)]
mod tests {
    use super::Service;

    #[test]
    fn what_systemd_says_tells_a_crash_from_work_in_progress() {
        let read = |state: &str, sub: &str, job: &str| {
            let said =
                format!("{job}ExecMainStartTimestampMonotonic=42\nActiveState={state}\nSubState={sub}\n");
            let service = Service::read(&said);
            assert_eq!(service.started, "42");
            (service.crashing, service.busy)
        };
        assert_eq!(read("active", "running", ""), (false, false));
        assert_eq!(read("active", "running", "Job=0\n"), (false, false));
        assert_eq!(read("active", "running", "Job=1234\n"), (false, true), "the order waits for its turn");
        assert_eq!(read("deactivating", "stop-sigterm", "Job=1234\n"), (false, true));
        assert!(read("activating", "auto-restart", "").0);
        assert!(read("activating", "auto-restart-queued", "").0);
        assert!(read("failed", "failed", "").0);
    }
}
