//! A node reached with ssh, or this computer: the same commands, through a different shell.

use std::sync::{PoisonError, RwLock};
use std::time::Duration;

use serde::de::IgnoredAny;
use tokio::sync::{Notify, Semaphore};

use super::admin::Endpoint;
use super::discover::Installation;
use super::shell::{Shell, quote};
use super::{ReadCommand, SourceError};
use crate::config::NodeConfig;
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
    /// Asks to read the facts again now, because something was just changed.
    pub(super) changed: Notify,
}

impl Remote {
    pub fn new(node: NodeConfig) -> Self {
        let why = format!("`{}` is still connecting.", node.host.as_str());
        let turns = Semaphore::new(PARALLEL);
        Self { node, state: RwLock::new(Err(why)), turns, retry: Notify::new(), changed: Notify::new() }
    }

    pub fn id(&self) -> &str {
        self.node.host.as_str()
    }

    pub fn retry_now(&self) {
        self.retry.notify_one();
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
        let script = format!(
            "cd {} 2>/dev/null\n{} {} --config {}",
            quote(at.dir.as_str()),
            quote(at.binary.as_str()),
            arguments(command),
            quote(at.config.as_str())
        );
        let failed = |why: &str| {
            let why = clean(why.trim_end_matches('.'), 300);
            SourceError::Unavailable(format!("`{}` could not answer: {why}.", self.id()))
        };
        let output = shell.run(&at.run_as, &script, LIMIT).await.map_err(|why| failed(&why))?;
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
        ReadCommand::Report => "report --format json --since-hours 24 --limit 5000".into(),
        ReadCommand::Canaries => "canary list --json".into(),
        ReadCommand::Mesh => "peer status --json".into(),
        ReadCommand::Doctor => "doctor --json".into(),
        ReadCommand::DeadLetters => "bans dead-letters --json".into(),
        ReadCommand::Check { uri, ip } => {
            let ip = ip.map(|ip| format!(" --ip {ip}")).unwrap_or_default();
            format!("check --json --uri {}{ip}", quote(uri.as_str()))
        }
    }
}
