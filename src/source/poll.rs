//! Asks Haldir for its metrics and bans, over and over. What it answers also says it is alive.

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use tokio::time::sleep;

use super::admin::{Admin, AdminError, Endpoint};
use super::failure::Failure;
use super::ssh::Said;
use super::watch::{Forever, Signs, Watcher};
use crate::model::Link;
use crate::parse;

const EVERY: Duration = Duration::from_secs(2);
/// A list of bans this large is asked for less often, in proportion.
const LARGE_BANS: usize = 256 << 10;

impl Watcher {
    pub(super) async fn poll(&self, endpoint: Endpoint, said: Option<Said>, signs: &Signs) -> Forever {
        let id = self.remote.id();
        let mut admin = Admin::new(endpoint);
        let mut last = None;
        let (mut round, mut bans_at) = (0_usize, 0_usize);
        let mut note = None;
        loop {
            let mut result = self.metrics(&mut admin).await;
            if result.is_ok() && round >= bans_at {
                match admin.get("/_haldir/admin/bans").await {
                    Ok(text) => {
                        bans_at = round + 1 + text.len() / LARGE_BANS;
                        note = self.show_bans(&text, &mut last);
                    }
                    Err(AdminError::Refused(status)) => {
                        note = Some(format!("Haldir on `{id}` does not list its bans here ({status})."));
                    }
                    Err(err) => result = Err(err),
                }
            }
            round += 1;
            match result {
                Ok(()) => {
                    signs.answering.store(true, Relaxed);
                    self.look_alive(signs, note.as_deref());
                }
                Err(AdminError::Silent) => {
                    return Err(Failure::passing(format!("`{id}` stopped answering. Trying again.")));
                }
                Err(AdminError::Closed | AdminError::Refused(_)) => {
                    signs.answering.store(false, Relaxed);
                    (round, bans_at) = (0, 0);
                    if said.as_ref().is_some_and(Said::forwarding_forbidden) {
                        return Err(Failure::person(format!(
                            "The ssh server of `{id}` does not forward connections. Set `AllowTcpForwarding local` \
                             in its sshd_config."
                        )));
                    }
                    self.show_stopped();
                }
            }
            sleep(EVERY).await;
        }
    }

    async fn metrics(&self, admin: &mut Admin) -> Result<(), AdminError> {
        match admin.get("/metrics").await {
            Ok(text) => {
                let metrics = parse::metrics(&text);
                self.fleet.update_node(self.remote.id(), |n| {
                    n.landlock = metrics.landlock;
                    n.allowed_total = metrics.allowed_total;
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
    fn show_stopped(&self) {
        let id = self.remote.id();
        let by_hand = if self.remote.node.is_local() {
            "systemctl status haldir".into()
        } else {
            format!("{} systemctl status haldir", self.ssh.by_hand(&self.remote.node.host))
        };
        self.fleet.update_node(id, |n| {
            n.stopped = true;
            n.link = if n.last_seen.is_some() { Link::Stale } else { Link::Error };
            n.error = Some(format!("Haldir is not running on `{id}`. Look at `{by_hand}`."));
        });
    }
}
