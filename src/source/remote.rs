//! A node reached with ssh, or this computer: the same commands, through a different shell.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{PoisonError, RwLock};
use std::time::Duration;

use serde::de::IgnoredAny;
use tokio::sync::{Notify, Semaphore};

use super::admin::Endpoint;
use super::discover::Installation;
use super::shell::{Shell, quote};
use super::{ReadCommand, SourceError};
use crate::config::NodeConfig;
use crate::model::now_ms;
use crate::parse::clean;

const LIMIT: Duration = Duration::from_secs(30);
/// sshd allows 10 sessions per connection, and two are used to follow the node.
const PARALLEL: usize = 4;

#[derive(Clone)]
pub struct Ready {
    pub shell: Shell,
    pub at: Installation,
    /// Haldir's admin interface, once it is reachable.
    pub(super) endpoint: Option<Endpoint>,
}

pub struct Remote {
    pub node: NodeConfig,
    /// The open connection, or why there is none.
    state: RwLock<Result<Ready, String>>,
    turns: Semaphore,
    /// Asks for a new attempt now instead of after the pause.
    pub(super) retry: Notify,
    /// The same for an action that waits. It does not shorten the pause after a refused login.
    pub(super) needed: Notify,
    /// When an action last asked for one, in milliseconds.
    hurried: AtomicU64,
    /// Asks to read the facts again now, because something was just changed.
    pub(super) changed: Notify,
}

impl Remote {
    pub fn new(node: NodeConfig) -> Self {
        let why = format!("`{}` is still connecting.", node.host.as_str());
        Self {
            node,
            state: RwLock::new(Err(why)),
            turns: Semaphore::new(PARALLEL),
            retry: Notify::new(),
            needed: Notify::new(),
            hurried: AtomicU64::new(0),
            changed: Notify::new(),
        }
    }

    pub fn id(&self) -> &str {
        self.node.host.as_str()
    }

    pub fn retry_now(&self) {
        self.retry.notify_one();
    }

    /// An action waits for this node, so the usual pause is too long. Not at every look: a server
    /// that sees many attempts in a row may block this computer.
    pub(super) fn hurry(&self) {
        let now = now_ms();
        if now.saturating_sub(self.hurried.load(Ordering::Relaxed)) > 5000 {
            self.hurried.store(now, Ordering::Relaxed);
            self.needed.notify_one();
        }
    }

    pub(super) fn set(&self, state: Result<Ready, String>) {
        *self.state.write().unwrap_or_else(PoisonError::into_inner) = state;
    }

    /// The open connection, or why there is none.
    pub(crate) fn ready(&self) -> Result<Ready, String> {
        self.state.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub async fn query(&self, command: &ReadCommand) -> Result<String, SourceError> {
        let _turn = self.turns.acquire().await;
        let Ready { shell, at, .. } = self.ready().map_err(SourceError::Unavailable)?;
        let line = format!("{} --config {}", arguments(command), quote(at.config.as_str()));
        let (run_as, script) = at.as_service(at.haldir(&line));
        let failed = |why: &str| {
            let why = clean(why.trim_end_matches('.'), 300);
            SourceError::Unavailable(format!("`{}` could not answer: {why}.", self.id()))
        };
        let output = shell.run(&run_as, &script, LIMIT).await.map_err(|why| failed(&why))?;
        // `doctor` and others exit with an error when they find a problem, and still answer.
        if serde_json::from_str::<IgnoredAny>(&output.text).is_ok() {
            Ok(output.text)
        } else {
            Err(failed(output.reason()))
        }
    }
}

fn arguments(command: &ReadCommand) -> String {
    match command {
        ReadCommand::Report { hours, rows } => {
            format!("report --format json --since-hours {hours} --limit {rows}")
        }
        // Haldir takes the last lines first and looks for the name after. Only a workload has a `/`.
        ReadCommand::Kernel { hours } => {
            format!("report --format json --since-hours {hours} --limit 50000 --actor /")
        }
        ReadCommand::Canaries => "canary list --json".into(),
        ReadCommand::Mesh => "peer status --json".into(),
        ReadCommand::Doctor => "doctor --json".into(),
        ReadCommand::DeadLetters => "bans dead-letters --limit 500 --json".into(),
        ReadCommand::Check(request) => {
            // With `=`, a value that starts with a dash is still a value.
            let method = request.method.argument();
            let mut line = format!("check --json --method {method} --uri={}", quote(request.uri.as_str()));
            line.extend(request.ip.map(|ip| format!(" --ip {ip}")));
            line.extend(request.headers.iter().map(|h| format!(" --header={}", quote(&h.0))));
            line.extend(request.body.iter().map(|b| format!(" --body={}", quote(&b.0))));
            line.extend(request.answer.iter().map(|b| format!(" --response-body={}", quote(&b.0))));
            line
        }
    }
}
