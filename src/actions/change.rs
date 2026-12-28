//! The part of a plan that changes the configuration or the version of a node.

use super::plan::{Problem, Step, Work, sentence};

use super::settings::Settings;
use super::toml_edit;
use crate::source::apply::Apply;
use crate::source::version::UNKNOWN;

impl Step {
    pub(super) async fn edit(&mut self, old: &Settings, new: String) -> Result<(), Problem> {
        if old.text == new {
            return Err("Nothing changes.".into());
        }
        let next = Settings::read(new)?;
        next.is_seen()?;
        if next.sentinel && !next.shadow && (!old.sentinel || old.shadow) {
            return Err(
                "Sentinel is experimental. The dashboard does not run it on an enforcing node.".into()
            );
        }
        if let Some((from, ban)) = &self.at_risk
            && !next.walls().is_empty()
            && !toml_edit::allowed(&next.text).iter().any(|net| net.network().contains(from))
        {
            return Err(format!(
                "{ban} is blocked there and includes {from}, the address this dashboard connects from: {} would \
                 cut the connection to the whole server. Unblock it or never block {from} first.",
                next.walls().join(" and ")
            ));
        }
        // The keys of a mesh reach the node only after a yes, so their files are not there yet.
        if self.join.is_none()
            && let Some(node) = self.source.remote()
            && let Err(why) = node.check_config(&next.text).await
        {
            return Err(format!("Haldir would refuse it: {}.", why.text()));
        }
        let restart = toml_edit::needs_restart(&old.text, &next.text);
        if restart.is_none() && !self.stopped {
            self.warns("The present file has a mistake, so nobody can tell what else changes. What needs a restart counts from the next one.");
        }
        let restart = restart.unwrap_or_default();
        let reload = restart.is_empty() && !self.stopped;
        // Without its counters nobody can tell whether Haldir took a reload, and a restart can be seen.
        let blind = reload && self.counts(old).is_err() && self.source.is_service();
        let mut deaf = false;
        if reload && !blind {
            self.counts(old)?;
            deaf = self.is_deaf().await?;
        }
        let how = if reload && !blind && !deaf { Apply::Reload } else { Apply::Restart };
        if how == Apply::Restart {
            self.needs_service().await?;
            if blind {
                self.says("Haldir starts again: its metrics are off, so nobody could tell whether it took the change while running.");
            } else if deaf {
                self.says(
                    "Haldir starts again: its service has no way to make it read its file while it runs.",
                );
            } else if !self.stopped {
                self.says(format!("Haldir has to start again, because of: {}.", restart.join(", ")));
            }
            self.restarts();
        }
        self.says("The current file is kept next to it. If Haldir does not take the new one, the node goes back by itself.");
        self.diff = toml_edit::diff(&old.text, &next.text);
        self.work = Work::Edit { old: old.text.clone(), shadow: next.shadow, new: next.text, how };
        Ok(())
    }

    /// Nothing can make Haldir read its file while it runs, but it can be started again.
    async fn is_deaf(&self) -> Result<bool, Problem> {
        let Some(node) = self.source.remote() else { return Ok(false) };
        match node.can_reload().await.map_err(|why| sentence(why.text()))? {
            Ok(()) => Ok(false),
            Err(_) if self.source.is_service() => Ok(true),
            Err(why) => Err(sentence(why)),
        }
    }

    /// Whether Haldir can be started again from here, asked before anybody says yes.
    pub(super) async fn needs_service(&self) -> Result<(), Problem> {
        if !self.source.is_service() {
            return Err(
                "Haldir does not run as a systemd service here, so it has to be restarted by hand.".into()
            );
        }
        let Some(node) = self.source.remote() else { return Ok(()) };
        node.can_manage().await.map_err(|why| sentence(why.text()))
    }

    pub(super) fn restarts(&mut self) {
        if self.stopped && !self.hangs {
            self.says("Haldir is started. If it cannot start, you see why.");
            return;
        }
        self.says("Haldir stops for a few seconds. Saved blocks come back with it.");
        self.warns("While it is down, what visitors get depends on the proxy in front of it. Without one, the site does not answer.");
    }

    pub(super) async fn version(&mut self, up: bool) -> Result<(), Problem> {
        self.needs_service().await?;
        if !self.stopped {
            self.would_start().await?;
        } else if let Ok(settings) = self.settings().await {
            settings.is_seen()?;
        }
        let (from, to) = self.source.other_version(up).await.map_err(sentence)?;
        if up {
            self.says(format!(
                "Haldir goes from {from} to {to}. The node downloads the release and checks it."
            ));
            self.says("The current version is kept, to go back to. If the new one does not start, the node goes back by itself.");
            self.warns("Its database can move to a newer form. Settings that only the new version knows have to be removed before going back.");
        } else {
            self.says(if from == UNKNOWN {
                format!("Haldir goes back to {to}. The present program does not even run.")
            } else {
                format!("Haldir changes from {from} to {to}. {from} is kept, so you can return to it.")
            });
        }
        self.restarts();
        if !to.starts_with("0.3.") {
            self.warns(format!(
                "This dashboard was made for Haldir 0.3. With {to} it will only watch this node."
            ));
        }
        self.work = Work::Version(to);
        Ok(())
    }
}
