//! Actions on the invented fleet: they change what is on screen and nothing else.

use std::sync::{Arc, PoisonError};

use super::{DemoNode, Spec};
use crate::actions::plan::Work;
use crate::actions::target::Target;
use crate::actions::{Action, Outcome, Status, toml_edit};
use crate::model::{Ban, ThreatEvent, Verdict, now_ms};
use crate::source::text::TextCommand;
use crate::state::Fleet;

pub(super) const OFFICE: &str = "192.0.2.0/28";

pub(super) fn config(spec: &Spec) -> String {
    format!(
        "# Invented configuration for the demo.\nmode = \"forward_auth\"\nshadow_mode = {}\n\
         # The office is never stopped.\nallowlist_cidrs = [\"{OFFICE}\"]\n\
         trusted_proxies = [\"127.0.0.1/8\", \"::1/128\"]\n\n[http]\nlisten_addr = \"127.0.0.1:8080\"\n\
         admin_listen_addr = \"127.0.0.1:9090\"\ntarpit_permits = 256\n\n[classifier]\nblock_ttl_secs = 3600\n\
         tarpit_ttl_secs = 1800\n\n[storage]\nsqlite_path = \"/var/lib/haldir/haldir.db\"\nretention_days = 30\n",
        spec.shadow
    )
}

/// Visitors that are never blocked do not cause events.
pub(super) fn reaches(fleet: &Fleet, event: &ThreatEvent) -> bool {
    let Ok(actor) = Target::parse(&event.actor) else { return true };
    let s = fleet.lock();
    let list = s.nodes.iter().filter(|n| n.id == event.node).flat_map(|n| &n.allowlist);
    !list.filter_map(|net| Target::parse(net).ok()).any(|net| net.covers(actor))
}

impl DemoNode {
    pub fn config(&self) -> String {
        self.config.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn text(&self, command: TextCommand) -> Result<String, String> {
        match command {
            TextCommand::Bait(_) | TextCommand::WordPressPlugin => {
                Ok("<!-- Invented for the demo. A real node writes a snippet of its own here. -->\n".into())
            }
            TextCommand::Report { .. } => Err("This is a demo. Connect a node to get its report.".into()),
        }
    }

    pub fn act(&self, fleet: &Fleet, action: &Action, work: &Work) -> Result<Outcome, String> {
        let id = self.spec.id;
        let mut bans = fleet.lock().bans.get(id).cloned().unwrap_or_default();
        let is = |b: &Ban, target: Target| Target::parse(&b.target) == Ok(target);
        match action {
            Action::Lift { target, inside: true, .. } => {
                bans.retain(|b| !Target::parse(&b.target).is_ok_and(|net| target.covers(net)));
            }
            Action::Lift { target, .. } | Action::Allow { target } => bans.retain(|b| !is(b, *target)),
            Action::Ban { target, secs } => {
                bans.retain(|b| !is(b, *target));
                bans.push(Ban {
                    node: Arc::from(id),
                    session: None,
                    kind: "cidr".into(),
                    target: target.network().to_string(),
                    verdict: Verdict::Dropped,
                    expires: Some(now_ms() + secs.0 * 1000),
                });
            }
            Action::RetryDeliveries => fleet.update_node(id, |n| n.dead_letters = Some(0)),
            Action::Restart => fleet.update_node(id, |n| n.service_since = Some(now_ms())),
            _ => {}
        }
        fleet.set_bans(id, bans);
        if let Work::Edit { new, shadow, .. } = work {
            self.config.lock().unwrap_or_else(PoisonError::into_inner).clone_from(new);
            let list = toml_edit::allowed(new).iter().map(ToString::to_string).collect();
            fleet.update_node(id, |n| (n.shadow, n.allowlist) = (Some(*shadow), list));
        }
        let mut outcome = Outcome::new(id, Status::Done, "Done in the demo. No server was touched.");
        if matches!(action, Action::NewCanary { .. }) {
            outcome.bait = Some("/_internal/canary/an-invented-value".into());
        }
        Ok(outcome)
    }
}
