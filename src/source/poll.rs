//! Asks Haldir for its metrics and bans, over and over. What it answers also says it is alive.

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use tokio::time::sleep;

use super::admin::{Admin, AdminError, BANS, Endpoint};
use super::failure::Failure;
use super::shell::{RunAs, Shell};
use super::ssh::Said;
use super::watch::{Forever, Signs, Watcher};
use crate::model::Link;
use crate::parse;

const EVERY: Duration = Duration::from_secs(2);
/// A list of bans this large is asked for less often, in proportion.
const LARGE_BANS: usize = 256 << 10;
/// Rounds before a list that did not arrive is asked for again.
const BANS_AGAIN: usize = 30;
/// A slow network can lose one answer. After this many in a row it is Haldir that hangs.
const HANGS: u32 = 2;
/// How long the server itself has to show that it is there.
const SERVER_LIMIT: Duration = Duration::from_secs(10);

/// What is wrong with a Haldir whose server answers.
#[derive(Clone, Copy)]
enum Down {
    Stopped,
    Hangs,
    /// The service runs, and nobody listens where its file says.
    Elsewhere,
}

impl Watcher {
    pub(super) async fn poll(
        &self,
        shell: &Shell,
        endpoint: Endpoint,
        said: Option<Said>,
        signs: &Signs,
    ) -> Forever {
        let id = self.remote.id();
        let mut admin = Admin::new(endpoint);
        let mut last = None;
        let (mut round, mut bans_at) = (0_usize, 0_usize);
        let mut note = None;
        let (mut silent, mut was_down) = (0, false);
        loop {
            let result = self.metrics(&mut admin, signs).await;
            if result.is_ok() && round >= bans_at {
                match admin.get(BANS).await {
                    Ok(text) => {
                        bans_at = round + 1 + text.len() / LARGE_BANS;
                        note = self.show_bans(&text, &mut last);
                    }
                    Err(AdminError::Refused(status)) => {
                        note = Some(format!("Haldir on `{id}` does not list its bans here ({status})."));
                    }
                    // Too long or too slow. If Haldir ended just now, the next round tells.
                    Err(AdminError::Closed | AdminError::Silent) => {
                        bans_at = round + BANS_AGAIN;
                        note = Some(format!(
                            "The bans of `{id}` are not up to date: the list is too long, or the connection too slow."
                        ));
                    }
                }
            }
            round += 1;
            silent = if matches!(result, Err(AdminError::Silent)) { silent + 1 } else { 0 };
            match result {
                Ok(()) => {
                    // It starts with the file of now, and what is known is from before.
                    if !signs.answering.swap(true, Relaxed) && was_down {
                        self.remote.changed.notify_one();
                    }
                    was_down = false;
                    self.look_alive(signs, note.as_deref());
                }
                Err(AdminError::Silent) => {
                    let server = shell.run(&RunAs::Myself, "", SERVER_LIMIT).await;
                    if !server.is_ok_and(|output| output.started) {
                        return Err(Failure::passing(format!("`{id}` stopped answering. Trying again.")));
                    }
                    if silent >= HANGS {
                        was_down = true;
                        self.went_down(signs);
                        (round, bans_at) = (0, 0);
                        self.show_down(Down::Hangs);
                    }
                }
                Err(AdminError::Closed | AdminError::Refused(_)) => {
                    was_down = true;
                    self.went_down(signs);
                    (round, bans_at) = (0, 0);
                    if said.as_ref().is_some_and(Said::forwarding_forbidden) {
                        return Err(Failure::person(format!(
                            "The ssh server of `{id}` does not forward connections. Set `AllowTcpForwarding local` \
                             in its sshd_config."
                        )));
                    }
                    let runs = signs.running.load(Relaxed);
                    self.show_down(if runs { Down::Elsewhere } else { Down::Stopped });
                }
            }
            sleep(EVERY).await;
        }
    }

    /// The first time, the facts are read again at once: a mistake in its file is the usual reason.
    fn went_down(&self, signs: &Signs) {
        if signs.answering.swap(false, Relaxed) {
            signs.running.store(false, Relaxed);
            self.remote.changed.notify_one();
        }
    }

    async fn metrics(&self, admin: &mut Admin, signs: &Signs) -> Result<(), AdminError> {
        match admin.get("/metrics").await {
            Ok(text) => {
                let metrics = parse::metrics(&text);
                let trips = metrics.trips.unwrap_or(0);
                let before = signs.trips.swap(trips, Relaxed);
                // The first count is of trips that are read anyway. Haldir keeps its count when it starts
                // again, and a new database sets it back.
                if before != u64::MAX && trips != before && trips > 0 {
                    signs.trip.notify_one();
                }
                self.fleet.update_node(self.remote.id(), |n| {
                    n.landlock = metrics.landlock;
                    n.allowed_total = metrics.allowed_total;
                    n.refused_total = metrics.refused_total;
                    n.trouble = metrics.trouble;
                    n.maze_pages = metrics.maze_pages;
                });
                Ok(())
            }
            // Metrics can be turned off. It still answered.
            Err(AdminError::Refused(_)) => Ok(()),
            Err(err) => Err(err),
        }
    }

    /// Returns a note for the reader when the answer makes no sense.
    fn show_bans(&self, text: &str, last: &mut Option<String>) -> Option<String> {
        let id = self.remote.id();
        if last.as_deref() != Some(text) {
            let Ok(bans) = parse::bans(id, text) else {
                return Some(format!("Haldir on `{id}` lists its bans in a way this version cannot read."));
            };
            self.fleet.set_bans(id, bans);
            *last = Some(text.to_owned());
        }
        None
    }

    /// The node answers but Haldir does not. A restart passes; a service that was already stopped
    /// needs somebody.
    fn show_down(&self, down: Down) {
        let id = self.remote.id();
        let unit = self.remote.at().map_or_else(|_| "haldir".into(), |at| at.unit.as_str().to_owned());
        let by_hand = if self.remote.node.is_local() {
            format!("systemctl status {unit}")
        } else {
            format!("{} systemctl status {unit}", self.ssh.by_hand(&self.remote.node.host))
        };
        self.fleet.update_node(id, |n| {
            n.stopped = true;
            n.hangs = !matches!(down, Down::Stopped);
            n.link = if n.last_seen.is_some() { Link::Stale } else { Link::Error };
            let what = match down {
                Down::Stopped => format!("Haldir is not running on `{id}`"),
                Down::Hangs => format!("Haldir runs on `{id}` and does not answer"),
                Down::Elsewhere => format!("Haldir runs on `{id}` and does not answer where its file says"),
            };
            n.error = Some(match &n.broken {
                Some(at) => format!("{what}. Its configuration has a mistake: {at}. Repair it first."),
                None => format!("{what}. Look at `{by_hand}`."),
            });
        });
    }
}
