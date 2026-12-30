//! Holds prepared actions until a person confirms them, and runs them one at a time.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures_util::future::join_all;
use serde::Serialize;

use super::journal::{Entry, Journal};
use super::plan::{Step, Work, prepare, sentence};
use super::target::Target;
use super::{Action, Outcome, Status};
use crate::keys::Keys;
use crate::lookup::lookup;
use crate::model::now_ms;
use crate::source::Source;
use crate::source::act::Ended;
use crate::source::apply::{UNTOUCHED, without_reasons};
use crate::source::bans::Reach;
use crate::source::remote::Remote;
use crate::source::trouble::Trouble;
use crate::state::Fleet;

/// Said when the connection was lost on the way.
const MAYBE: &str = " It may have happened: look at the node.";
/// Long enough to read a change, short enough that what was read is still true.
const VALID: Duration = Duration::from_secs(120);

pub struct Engine {
    fleet: Fleet,
    prepared: Mutex<HashMap<String, Prepared>>,
    journal: Journal,
    /// The keys of the mesh. `None` in a demo.
    keys: Option<Keys>,
    /// One for each node: two actions at once on it could undo each other, while an unblock must
    /// never wait for another node.
    turns: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// The keys of the mesh change with the nodes that are in it.
    mesh: tokio::sync::Mutex<()>,
}

struct Prepared {
    action: Action,
    steps: Vec<Step>,
    at: Moment,
}

/// By two clocks. The steady one stands still while the computer sleeps, and the other one can be
/// set: what one of them calls old is old.
struct Moment {
    steady: Instant,
    clock: u64,
}

impl Moment {
    fn now() -> Self {
        Self { steady: Instant::now(), clock: now_ms() }
    }

    fn is_fresh(&self) -> bool {
        self.steady.elapsed() < VALID && Duration::from_millis(now_ms().abs_diff(self.clock)) < VALID
    }

    /// The computer slept since then, for longer than what was read stays true. Waiting for other
    /// nodes makes nothing old: somebody just confirmed it.
    fn slept(&self) -> bool {
        let clock = Duration::from_millis(now_ms().saturating_sub(self.clock));
        clock.saturating_sub(self.steady.elapsed()) >= VALID
    }
}

#[derive(Serialize)]
pub struct Plan<'a> {
    pub id: &'a str,
    pub title: String,
    pub valid_secs: u64,
    pub steps: &'a [Step],
}

impl Engine {
    /// Without a home directory, activity is only kept while the dashboard runs.
    pub fn new(fleet: Fleet, home: Option<&Path>) -> Self {
        Self {
            fleet,
            prepared: Mutex::default(),
            journal: Journal::open(home.map(|h| h.join(".haldir/dashboard-actions.jsonl"))),
            keys: home.map(Keys::new),
            turns: Mutex::default(),
            mesh: tokio::sync::Mutex::default(),
        }
    }

    /// `None` in a demo.
    pub const fn keys(&self) -> Option<&Keys> {
        self.keys.as_ref()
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
            async move { prepare(fleet, self.keys.as_ref(), action, &id, source).await }
        });
        let steps = join_all(steps).await;
        let id = crate::session::random_hex().map_err(|_| "This computer cannot make random numbers.")?;
        let plan = Plan { id: &id, title: action.title(), valid_secs: VALID.as_secs(), steps: &steps };
        let shown = serde_json::to_value(plan).map_err(|_| "The plan cannot be shown.")?;
        let mut prepared = self.prepared.lock().unwrap_or_else(PoisonError::into_inner);
        prepared.retain(|_, p| p.at.is_fresh());
        prepared.insert(id, Prepared { action, steps, at: Moment::now() });
        Ok(shown)
    }

    /// Runs a prepared action once. It goes on even if the browser leaves.
    pub async fn run(self: &Arc<Self>, id: &str) -> Result<Vec<Outcome>, String> {
        let prepared = self.prepared.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
        let gone = "This confirmation expired or was already used. Start again.";
        let prepared = prepared.filter(|p| p.at.is_fresh()).ok_or(gone)?;
        let engine = Arc::clone(self);
        let nodes: Vec<String> = prepared.steps.iter().map(|step| step.node.clone()).collect();
        let work = tokio::spawn(async move { engine.carry_out(prepared).await });
        Ok(work.await.unwrap_or_else(|_| {
            let why = "The action stopped halfway. Look at the node before trying again.";
            nodes.iter().map(|node| Outcome::new(node, Status::Unconfirmed, why)).collect()
        }))
    }

    async fn carry_out(&self, prepared: Prepared) -> Vec<Outcome> {
        let Prepared { action, steps, at } = prepared;
        let _mesh = match action {
            Action::Link { .. } | Action::Unlink { .. } => Some(self.mesh.lock().await),
            _ => None,
        };
        // Left out from the start, and said again at the end: nobody should think it was done there.
        let (steps, left): (Vec<Step>, Vec<Step>) = steps.into_iter().partition(|s| s.problem.is_none());
        let left = left
            .iter()
            .map(|s| Outcome::new(&s.node, Status::Skipped, s.problem.clone().unwrap_or_default()));
        if !action.is_careful() {
            let ran = join_all(steps.iter().map(|step| self.step(&action, step, &at))).await;
            return ran.into_iter().chain(left).collect();
        }
        if let Err(why) = self.make_keys(&action).await {
            let failed = |s: &Step| Outcome::new(&s.node, Status::Failed, sentence(why.clone()));
            return steps.iter().map(failed).chain(left).collect();
        }
        let mut out: Vec<Outcome> = Vec::new();
        for step in &steps {
            if out.iter().any(|o| !o.taken) {
                let why = "Not tried, because of the problem before it.";
                out.push(Outcome::new(&step.node, Status::Skipped, why));
            } else {
                out.push(self.step(&action, step, &at).await);
            }
        }
        // Where one node may refuse the certificate of who leaves, nobody may hand it out again.
        let begun = matches!(action, Action::Unlink { .. })
            && out.iter().any(|o| matches!(o.status, Status::Done | Status::Unconfirmed));
        if begun || out.iter().all(|o| o.status == Status::Done) {
            self.finish(&action, &steps, &mut out).await;
        }
        out.extend(left);
        out
    }

    /// Certificates are made once for everybody, before the first node changes.
    async fn make_keys(&self, action: &Action) -> Result<(), String> {
        match (action, &self.keys) {
            (Action::Link { members, .. }, Some(keys)) => keys.make(members).await,
            _ => Ok(()),
        }
    }

    /// What can only be known, or done, after the last node.
    async fn finish(&self, action: &Action, steps: &[Step], out: &mut [Outcome]) {
        match action {
            Action::Link { .. } => {
                for (step, outcome) in steps.iter().zip(out) {
                    let Some(node) = step.source.remote() else { continue };
                    // Where the previous file is stays worth knowing.
                    let kept = outcome.text.trim_start_matches("Active now.").to_owned();
                    match node.sees_all(Duration::from_secs(20)).await {
                        Ok(missing) if missing.is_empty() => {
                            outcome.text =
                                format!("It is in the mesh and reaches the others. {}", outcome.text);
                        }
                        Ok(missing) => {
                            outcome.status = Status::Unconfirmed;
                            let silent = ["cannot be reached", "did not answer"];
                            let shut = missing.iter().any(|peer| silent.iter().any(|s| peer.contains(s)));
                            outcome.text = format!(
                                "Its configuration is ready, but it does not reach {}.{}{kept}",
                                missing.join(", "),
                                if shut { " Look at the firewall between them." } else { "" }
                            );
                        }
                        Err(why) => {
                            outcome.status = Status::Unconfirmed;
                            outcome.text = format!("{}{kept}", sentence(why.text()));
                        }
                    }
                    let _ = self.journal.add(&action.title(), outcome);
                }
            }
            Action::Unlink { node, address } => {
                if let Some(keys) = &self.keys
                    && let Err(why) = keys.retire(&keys.name(&node.0, &address.0)).await
                {
                    crate::complain(&format!("the certificate of a node was not retired: {why}."));
                }
            }
            _ => {}
        }
    }

    async fn enrol(&self, node: &Remote, step: &Step) -> Result<(), Trouble> {
        let (Some(join), Some(keys)) = (&step.join, &self.keys) else { return Ok(()) };
        node.enrol(join, &keys.papers(node.id())?).await
    }

    /// The target of an unblock is on the list of who is never blocked there.
    fn is_exempt(&self, node: &str, action: &Action) -> bool {
        let Action::Lift { target, .. } = action else { return false };
        let place = lookup(&self.fleet, *target).places.into_iter().find(|p| *p.node == *node);
        place.is_some_and(|p| p.exempt.is_some())
    }

    fn turn(&self, node: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(turns.entry(node.to_owned()).or_default())
    }

    async fn begin(&self, action: &Action, step: &Step) -> Result<Outcome, Trouble> {
        let node = match &*step.source {
            Source::Demo(node) => return node.act(&self.fleet, action, &step.work).map_err(Trouble::from),
            Source::Ssh(node) | Source::Local(node) => node,
        };
        self.enrol(node, step).await?;
        match &step.kernel {
            Some(load) => {
                let (status, text) = node.watch_kernel(load, &step.work).await?;
                Ok(Outcome::new(node.id(), status, text))
            }
            None => {
                let done = act(node, action, &step.work, self.is_exempt(&step.node, action)).await;
                if step.join.is_some() { done.map_err(with_keys) } else { done }
            }
        }
    }

    async fn step(&self, action: &Action, step: &Step, at: &Moment) -> Outcome {
        let turn = self.turn(&step.node);
        let _turn = turn.lock().await;
        let title = action.title();
        // Written first: if this computer dies halfway, the record says something was started.
        if let Err(why) = self.journal.add(&title, &Outcome::new(&step.node, Status::Started, "")) {
            return Outcome::new(
                &step.node,
                Status::Failed,
                format!("Not run, because it cannot be recorded: {why}."),
            );
        }
        let outcome = match can_begin(step, at).await {
            Ok(()) => self.begin(action, step).await,
            Err(why) => Err(format!("{why}. Nothing was done").into()),
        };
        // The list on screen follows at once, not at the next reading.
        if let Source::Ssh(node) | Source::Local(node) = &*step.source
            && matches!(action, Action::Lift { .. } | Action::Ban { .. } | Action::Allow { .. })
            && let Some(bans) = node.bans().await
        {
            self.fleet.set_bans(&step.node, bans);
        }
        if let (Ok(done), Work::Edit { new, shadow, .. }) = (&outcome, &step.work)
            && done.taken
        {
            let list = super::toml_edit::allowed(new).iter().map(ToString::to_string).collect();
            self.fleet.update_node(&step.node, |n| (n.shadow, n.allowlist) = (Some(*shadow), list));
        }
        let outcome = outcome.unwrap_or_else(|why| match why {
            Trouble::Refused(why) => Outcome::new(&step.node, Status::Failed, sentence(why)),
            Trouble::Lost(why) => {
                let text = format!("{}{MAYBE}", sentence(why));
                Outcome::new(&step.node, Status::Unconfirmed, text)
            }
        });
        let mut kept = outcome.clone();
        if let (Action::Configure { .. }, Status::Failed | Status::Unconfirmed) = (action, outcome.status) {
            let (told, maybe) = outcome.text.strip_suffix(MAYBE).map_or((&*outcome.text, ""), |t| (t, MAYBE));
            kept.text = format!("{}{maybe}", without_reasons(told));
        }
        if let Err(why) = self.journal.add(&title, &kept) {
            crate::complain(&format!("the outcome of an action was not recorded: {why}."));
        }
        outcome
    }
}

/// Asked as late as possible: another action, the node before this one and a silent connection can
/// each take a while.
async fn can_begin(step: &Step, at: &Moment) -> Result<(), &'static str> {
    if let Some(node) = step.source.remote() {
        if node.ready().is_err() {
            return Err("the node is not connected");
        }
        // A connection can be dead without anybody knowing yet.
        if !node.answers().await {
            return Err("the node does not answer");
        }
    }
    if at.slept() { Err("this computer slept in the meantime, or its clock changed") } else { Ok(()) }
}

/// Haldir itself lets everybody on its list in, whatever blocks are left. A service such as Cloudflare
/// does not know that list.
fn allowed(target: Target, lifted: Result<Ended, Trouble>) -> Ended {
    match lifted {
        Ok((Status::Done, _)) => (Status::Done, format!("{target} is never blocked any more.")),
        Ok((_, text)) => (Status::Unconfirmed, format!("From now on Haldir never blocks {target}. {text}")),
        Err(why) => {
            let text = format!(
                "From now on Haldir never blocks {target}, but an older block may be left: {}.",
                why.text().trim_end_matches('.')
            );
            (Status::Unconfirmed, text)
        }
    }
}

/// The keys of a mesh are written before its configuration.
fn with_keys(why: Trouble) -> Trouble {
    const KEYS: &str = "The configuration was not touched, but the new keys of the mesh are on the node";
    match why {
        Trouble::Refused(text) => Trouble::Refused(text.replace(UNTOUCHED, KEYS)),
        lost @ Trouble::Lost(_) => lost,
    }
}

async fn act(node: &Remote, action: &Action, work: &Work, exempt: bool) -> Result<Outcome, Trouble> {
    let (status, text): Ended = match (action, work) {
        (Action::Lift { target, mesh, inside }, _) => {
            node.lift(*target, Reach { mesh: *mesh, inside: *inside, exempt }).await?
        }
        (Action::Ban { target, secs }, _) => node.ban(*target, secs.0).await?,
        (Action::Allow { target }, Work::Edit { old, new, how, shadow }) => {
            node.configure(old, new, *how, *shadow).await?;
            allowed(*target, node.lift(*target, Reach { exempt: true, ..Reach::default() }).await)
        }
        (Action::Tetragon { install: true }, _) => node.install_tetragon().await?,
        (Action::Tetragon { install: false }, _) => node.remove_tetragon().await?,
        (_, Work::Edit { old, new, how, shadow }) => node.configure(old, new, *how, *shadow).await?,
        (Action::Reload, _) => {
            node.reload().await?;
            (Status::Done, "The configuration was read again.".into())
        }
        (Action::Restart, _) => node.restart().await?,
        (Action::Update, Work::Version(to)) => node.change_version(to, true).await?,
        (Action::Rollback, Work::Version(to)) => node.change_version(to, false).await?,
        (Action::RetryDeliveries, _) => node.retry_deliveries().await?,
        (Action::TestAlert, _) => node.test_alert().await?,
        (Action::NewCanary { kind }, _) => return node.new_canary(*kind).await,
        (Action::Plant { place }, _) => node.plant(*place).await?,
        (Action::RevokeCanary { id }, _) => node.revoke_canary(&id.0).await?,
        _ => return Err("this action was prepared in a way that cannot run".into()),
    };
    let mut outcome = Outcome::new(node.id(), status, text);
    // It came this far only with the new list in use.
    outcome.taken |= matches!(action, Action::Allow { .. });
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_from_before_a_sleep_is_old() {
        let mut then = Moment::now();
        assert!(then.is_fresh());
        // An hour of sleep: only the clock on the wall went on.
        then.clock -= 3_600_000;
        assert!(!then.is_fresh());
        then.clock += 7_200_000;
        assert!(!then.is_fresh(), "a clock that was set back says nothing about its age");
    }

    #[test]
    fn never_blocked_is_said_only_when_nothing_blocks_it_any_more() {
        let target = Target::parse("192.0.2.1").unwrap();
        assert_eq!(allowed(target, Ok((Status::Done, "Lifted.".into()))).0, Status::Done);
        let kept = "It is still blocked by Cloudflare.";
        let (status, text) = allowed(target, Ok((Status::Unconfirmed, kept.into())));
        assert_eq!(status, Status::Unconfirmed);
        assert_eq!(text, format!("From now on Haldir never blocks 192.0.2.1. {kept}"));
        let (status, text) = allowed(target, Err("the list cannot be read.".into()));
        assert_eq!(status, Status::Unconfirmed);
        assert!(text.ends_with("an older block may be left: the list cannot be read."), "{text}");
    }

    #[test]
    fn a_link_that_was_refused_says_what_is_on_the_node() {
        let why = with_keys(format!("Haldir would refuse it: a mistake. {UNTOUCHED}.").into());
        let why = why.text();
        assert!(!why.contains(UNTOUCHED) && why.contains("keys of the mesh are on the node"));
    }

    /// Confirmed in time, but it had to wait, and the computer slept meanwhile.
    #[tokio::test]
    async fn nothing_begins_after_a_sleep() {
        use crate::source::demo::{self, DemoNode};
        let fleet = Fleet::new(true);
        demo::fill(&fleet);
        let engine = Engine::new(fleet.clone(), None);
        let ban = r#"{"do": "ban", "target": "198.51.100.7", "secs": 600}"#;
        let run = async |asleep: u64| {
            let action: Action = serde_json::from_str(ban).unwrap();
            let (_, node) = DemoNode::all().find(|(id, _)| *id == "delta").unwrap();
            let step = prepare(&fleet, None, &action, "delta", Arc::new(Source::Demo(node))).await;
            let mut at = Moment::now();
            at.clock -= asleep;
            engine.carry_out(Prepared { action, steps: vec![step], at }).await.remove(0)
        };
        let out = run(3_600_000).await;
        assert_eq!(out.text, "This computer slept in the meantime, or its clock changed. Nothing was done.");
        assert_eq!(out.status, Status::Failed);
        assert!(!fleet.bans("delta").iter().any(|b| b.target.starts_with("198.51.100.7")));
        assert_eq!(run(0).await.status, Status::Done);
    }
}
