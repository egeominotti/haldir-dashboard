//! Holds prepared actions until a person confirms them, and runs them one at a time.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use serde::Serialize;

use super::journal::{Entry, Journal};
use super::plan::{Step, Work, prepare, sentence};
use super::{Action, Outcome, Status};
use crate::source::Source;
use crate::source::act::Ended;
use crate::source::apply::Apply;
use crate::source::remote::Remote;
use crate::source::trouble::Trouble;
use crate::state::Fleet;

/// Long enough to read a change, short enough that what was read is still true.
const VALID: Duration = Duration::from_secs(120);

pub struct Engine {
    fleet: Fleet,
    prepared: Mutex<HashMap<String, Prepared>>,
    journal: Journal,
    /// Two actions at once could undo each other.
    turn: tokio::sync::Mutex<()>,
}

struct Prepared {
    action: Action,
    steps: Vec<Step>,
    at: Instant,
}

#[derive(Serialize)]
pub struct Plan<'a> {
    pub id: &'a str,
    pub title: String,
    pub valid_secs: u64,
    pub steps: &'a [Step],
}

impl Engine {
    /// Without a file, activity is only kept while the dashboard runs.
    pub fn new(fleet: Fleet, file: Option<PathBuf>) -> Self {
        Self {
            fleet,
            prepared: Mutex::default(),
            journal: Journal::open(file),
            turn: tokio::sync::Mutex::default(),
        }
    }

    pub fn activity(&self) -> Vec<Entry> {
        self.journal.latest()
    }

    /// Returns the plan as JSON.
    pub async fn prepare(
        &self,
        action: Action,
        nodes: Vec<(String, Arc<Source>)>,
    ) -> Result<serde_json::Value, String> {
        let steps = nodes.into_iter().map(|(id, source)| {
            let (action, fleet) = (&action, &self.fleet);
            async move { prepare(fleet, action, &id, source).await }
        });
        let steps = join_all(steps).await;
        let id = crate::session::random_hex().map_err(|_| "This computer cannot make random numbers.")?;
        let plan = Plan { id: &id, title: action.title(), valid_secs: VALID.as_secs(), steps: &steps };
        let shown = serde_json::to_value(plan).map_err(|_| "The plan cannot be shown.")?;
        let mut prepared = self.prepared.lock().unwrap_or_else(PoisonError::into_inner);
        prepared.retain(|_, p| p.at.elapsed() < VALID);
        prepared.insert(id, Prepared { action, steps, at: Instant::now() });
        Ok(shown)
    }

    /// Runs a prepared action once. It goes on even if the browser leaves.
    pub async fn run(self: &Arc<Self>, id: &str) -> Result<Vec<Outcome>, String> {
        let prepared = self.prepared.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
        let gone = "This confirmation expired or was already used. Start again.";
        let prepared = prepared.filter(|p| p.at.elapsed() < VALID).ok_or(gone)?;
        let engine = Arc::clone(self);
        let work = tokio::spawn(async move { engine.carry_out(prepared).await });
        work.await.map_err(|_| "The action stopped halfway. Look at the node before trying again.".into())
    }

    async fn carry_out(&self, prepared: Prepared) -> Vec<Outcome> {
        let _turn = self.turn.lock().await;
        let Prepared { action, steps, .. } = prepared;
        // Left out from the start, and said again at the end: nobody should think it was done there.
        let (steps, left): (Vec<Step>, Vec<Step>) = steps.into_iter().partition(|s| s.problem.is_none());
        let left = left
            .iter()
            .map(|s| Outcome::new(&s.node, Status::Skipped, s.problem.clone().unwrap_or_default()));
        if !action.is_careful() {
            let ran = join_all(steps.iter().map(|step| self.step(&action, step))).await;
            return ran.into_iter().chain(left).collect();
        }
        let mut out: Vec<Outcome> = Vec::new();
        for step in &steps {
            if out.iter().any(|o| o.status != Status::Done) {
                let why = "Not tried, because of the problem before it.";
                out.push(Outcome::new(&step.node, Status::Skipped, why));
            } else {
                out.push(self.step(&action, step).await);
            }
        }
        out.extend(left);
        out
    }

    async fn step(&self, action: &Action, step: &Step) -> Outcome {
        let title = action.title();
        // Written first: if this computer dies halfway, the record says something was started.
        if let Err(why) = self.journal.add(&title, &Outcome::new(&step.node, Status::Started, "")) {
            return Outcome::new(
                &step.node,
                Status::Failed,
                format!("Not run, because it cannot be recorded: {why}."),
            );
        }
        let outcome = match &*step.source {
            Source::Demo(node) => node.act(&self.fleet, action, &step.work).map_err(Trouble::from),
            Source::Ssh(node) | Source::Local(node) => match node.ready() {
                Ok(_) => act(node, action, &step.work).await,
                Err(_) => Err("the node is not connected. Nothing was done".into()),
            },
        };
        // The list on screen follows at once, not at the next reading.
        if let Source::Ssh(node) | Source::Local(node) = &*step.source
            && matches!(action, Action::Lift { .. } | Action::Ban { .. } | Action::Allow { .. })
            && let Some(bans) = node.bans().await
        {
            self.fleet.set_bans(&step.node, bans);
        }
        if let (Ok(done), Work::Edit { new, shadow, .. }) = (&outcome, &step.work)
            && done.status == Status::Done
        {
            let list = super::toml_edit::allowed(new).iter().map(ToString::to_string).collect();
            self.fleet.update_node(&step.node, |n| (n.shadow, n.allowlist) = (Some(*shadow), list));
        }
        let outcome = outcome.unwrap_or_else(|why| match why {
            Trouble::Refused(why) => Outcome::new(&step.node, Status::Failed, sentence(why)),
            Trouble::Lost(why) => {
                let text = format!("{} It may have happened: look at the node.", sentence(why));
                Outcome::new(&step.node, Status::Unconfirmed, text)
            }
        });
        // Why a file was refused can quote a value from it: that is for the screen only.
        let mut kept = outcome.clone();
        if let (Action::Configure { .. }, Some((first, _))) = (action, outcome.text.split_once(':'))
            && outcome.status == Status::Failed
        {
            kept.text = format!("{first}.");
        }
        if let Err(why) = self.journal.add(&title, &kept) {
            eprintln!("haldir-dashboard: the outcome of an action was not recorded: {why}.");
        }
        outcome
    }
}

async fn act(node: &Remote, action: &Action, work: &Work) -> Result<Outcome, Trouble> {
    let (status, text): Ended = match (action, work) {
        (Action::Lift { target, mesh }, _) => node.lift(*target, *mesh).await?,
        (Action::Ban { target, secs }, _) => node.ban(*target, secs.0).await?,
        (Action::Allow { target }, Work::Edit { old, new, how, shadow }) => {
            node.configure(old, new, *how, *shadow).await?;
            // The allowlist wins over any block that is left.
            match node.lift(*target, false).await {
                Ok((Status::Done, _)) => (Status::Done, format!("{target} is never blocked any more.")),
                _ => (
                    Status::Done,
                    format!("{target} is never blocked any more, even though a block is still in the list."),
                ),
            }
        }
        (_, Work::Edit { old, new, how, shadow }) => node.configure(old, new, *how, *shadow).await?,
        (Action::Reload, _) => {
            let ready = node.ready()?;
            node.apply(&ready, Apply::Reload).await?;
            (Status::Done, "The configuration was read again.".into())
        }
        (Action::Restart, _) => {
            node.restart().await?;
            (Status::Done, "It is running again.".into())
        }
        (Action::Update, Work::Version(to)) => {
            node.change_version(&format!("--version {to}"), to, true).await?
        }
        (Action::Rollback, Work::Version(to)) => node.change_version("--rollback", to, false).await?,
        (Action::RetryDeliveries, _) => simple(node, "bans requeue-dead-letters").await?,
        (Action::TestAlert, _) => simple(node, "test-alert").await?,
        (Action::NewCanary { kind }, _) => return node.new_canary(*kind).await,
        (Action::RevokeCanary { id }, _) => node.revoke_canary(&id.0).await?,
        _ => return Err("this action was prepared in a way that cannot run".into()),
    };
    Ok(Outcome::new(node.id(), status, text))
}

async fn simple(node: &Remote, arguments: &str) -> Result<Ended, Trouble> {
    let ran = node.haldir_once(arguments).await?;
    if ran.ok() { Ok((Status::Done, sentence(ran.reason()))) } else { Err(ran.reason().into()) }
}
