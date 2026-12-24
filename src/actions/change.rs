//! The part of a plan that changes the configuration or the version of a node.

use super::plan::{Problem, Step, Work, sentence};

use super::settings::Settings;
use super::toml_edit;
use crate::source::apply::Apply;
use crate::source::version::UNKNOWN;

impl Step {
    pub(super) fn edit(&mut self, old: &Settings, new: String) -> Result<(), Problem> {
        if old.text == new {
            return Err("Nothing changes.".into());
        }
        let next = Settings::read(new)?;
        if next.sentinel && !next.shadow && (!old.sentinel || old.shadow) {
            return Err(
                "Sentinel is experimental. The dashboard does not run it on an enforcing node.".into()
            );
        }
        let restart = toml_edit::needs_restart(&old.text, &next.text).unwrap_or_default();
        let reload = restart.is_empty() && !self.stopped;
        let how = if reload { Apply::Reload } else { Apply::Restart };
        if how == Apply::Reload {
            self.counts(old)?;
        }
        if how == Apply::Restart {
            self.needs_service()?;
            if !self.stopped {
                self.says(format!("Haldir has to start again, because of: {}.", restart.join(", ")));
            }
            self.restarts();
        }
        self.says("The current file is kept next to it. If Haldir does not take the new one, it goes back.");
        self.diff = toml_edit::diff(&old.text, &next.text);
        self.work = Work::Edit { old: old.text.clone(), shadow: next.shadow, new: next.text, how };
        Ok(())
    }

    pub(super) fn needs_service(&self) -> Result<(), Problem> {
        if self.source.is_service() {
            Ok(())
        } else {
            Err("Haldir does not run as a systemd service here, so it has to be restarted by hand.".into())
        }
    }

    pub(super) fn restarts(&mut self) {
        if self.stopped {
            self.says("Haldir is started. If it cannot start, you see why.");
            return;
        }
        self.says("Haldir stops for a few seconds. Saved blocks come back with it.");
        self.warns("While it is down, what visitors get depends on the proxy in front of it.");
    }

    pub(super) async fn version(&mut self, up: bool) -> Result<(), Problem> {
        self.needs_service()?;
        let (from, to) = self.source.other_version(up).await.map_err(sentence)?;
        if up {
            self.says(format!(
                "Haldir goes from {from} to {to}. The node downloads the release and checks it."
            ));
            self.says("The current version is kept, to go back to.");
        } else {
            self.says(if from == UNKNOWN {
                format!("Haldir goes back to {to}. The present program does not even run.")
            } else {
                format!("Haldir goes back from {from} to {to}.")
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
