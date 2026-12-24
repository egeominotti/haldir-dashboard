//! The nodes of `dashboard.toml`, each watched on its own, and how new ones are added.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Serialize;
use tokio::task::JoinSet;

use crate::api::Sources;
use crate::config::{self, Config, Host, NodeConfig};
use crate::setup;
use crate::source::Source;
use crate::source::peers::Mesh;
use crate::source::remote::Remote;
use crate::source::run_dir::RunDir;
use crate::source::ssh::Ssh;
use crate::source::watch::{Watcher, look};
use crate::state::Fleet;

pub struct Nodes {
    fleet: Fleet,
    sources: Arc<Sources>,
    home: PathBuf,
    file: PathBuf,
    ssh: Arc<Ssh>,
    mesh: Arc<Mesh>,
    tasks: Mutex<JoinSet<()>>,
    /// Two requests to add nodes must not write the file at the same time.
    adding: tokio::sync::Mutex<()>,
}

/// What a node looks like before it is added.
#[derive(Debug, Default, Serialize)]
pub struct Probe {
    pub ok: bool,
    pub version: Option<String>,
    pub mode: Option<String>,
    pub shadow: Option<bool>,
    pub error: Option<String>,
}

impl Nodes {
    /// Reads `~/.haldir/dashboard.toml` and starts watching what it lists, without waiting.
    pub async fn open(home: &Path, fleet: Fleet, sources: Arc<Sources>) -> Result<Self, String> {
        let file = home.join(".haldir/dashboard.toml");
        let config = config::load(&file)?;
        let run = RunDir::open(home).await;
        let run = run.map_err(|err| format!("Cannot prepare a private directory for ssh: {err}."))?;
        let ssh_config = config.ssh_config.as_ref().map(|path| match path.strip_prefix("~") {
            Ok(rest) => home.join(rest),
            Err(_) => path.clone(),
        });
        let nodes = Self {
            fleet,
            sources,
            home: home.to_path_buf(),
            file,
            ssh: Arc::new(Ssh { config: ssh_config, run, connections: AtomicUsize::new(0) }),
            mesh: Arc::default(),
            tasks: Mutex::default(),
            adding: tokio::sync::Mutex::default(),
        };
        nodes.start(&config).await;
        Ok(nodes)
    }

    async fn start(&self, config: &Config) {
        let mut sources = self.sources.write().await;
        for node in &config.nodes {
            let id = node.host.as_str();
            if sources.contains_key(id) {
                continue;
            }
            self.fleet.add_node(id);
            let remote = Arc::new(Remote::new(node.clone()));
            let source = if node.is_local() { Source::Local } else { Source::Ssh };
            sources.insert(id.to_owned(), Arc::new(source(Arc::clone(&remote))));
            let watcher = Watcher {
                remote,
                fleet: self.fleet.clone(),
                ssh: Arc::clone(&self.ssh),
                mesh: Arc::clone(&self.mesh),
            };
            self.tasks.lock().unwrap_or_else(PoisonError::into_inner).spawn(watcher.run());
        }
    }

    /// Hosts that could be added.
    pub fn hosts(&self) -> Vec<String> {
        setup::hosts(&self.home, self.ssh.config.as_deref())
    }

    pub async fn probe(&self, host: &str) -> Result<Probe, String> {
        let host = Host::parse(host)?;
        let config = config::load(&self.file)?;
        let node = config.nodes.into_iter().find(|n| n.host == host).unwrap_or_else(|| NodeConfig::new(host));
        Ok(match look(&node, &self.ssh).await {
            Ok(facts) => Probe {
                ok: true,
                version: facts.version,
                mode: Some(facts.mode),
                shadow: Some(facts.shadow),
                error: None,
            },
            Err(failure) => Probe { error: Some(failure.text), ..Probe::default() },
        })
    }

    /// Saves the hosts and connects to them. The ones already there are tried again at once.
    pub async fn add(&self, hosts: &[String]) -> Result<(), AddError> {
        let hosts = hosts.iter().map(|h| Host::parse(h)).collect::<Result<Vec<_>, _>>();
        let hosts = hosts.map_err(AddError::Invalid)?;
        let _turn = self.adding.lock().await;
        let config = config::add(&self.file, &hosts).map_err(AddError::NotSaved)?;
        for host in &hosts {
            if let Some(Source::Ssh(node) | Source::Local(node)) =
                self.sources.read().await.get(host.as_str()).map(AsRef::as_ref)
            {
                node.retry_now();
            }
        }
        self.start(&config).await;
        Ok(())
    }

    /// Closes every connection.
    pub async fn close(&self) {
        let mut tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
        tasks.shutdown().await;
    }
}

pub enum AddError {
    Invalid(String),
    NotSaved(String),
}
