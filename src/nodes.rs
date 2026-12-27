//! The nodes of `dashboard.toml`, each watched on its own, and how they come and go.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde::Serialize;
use tokio::task::{AbortHandle, JoinSet};

use crate::api::Sources;
use crate::config::{self, Config, Host, NodeConfig};
use crate::setup;
use crate::source::Source;
use crate::source::failure::Failure;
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
    /// Ends the watch of one node.
    watched: Mutex<HashMap<String, AbortHandle>>,
    /// Two requests must not write the file at the same time.
    writing: tokio::sync::Mutex<()>,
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
        let config = config::load(&home.join(".haldir/dashboard.toml"))?;
        Self::with(&config, home, fleet, sources).await
    }

    /// The same with settings that were already read.
    pub async fn with(
        config: &Config,
        home: &Path,
        fleet: Fleet,
        sources: Arc<Sources>,
    ) -> Result<Self, String> {
        let file = home.join(".haldir/dashboard.toml");
        let ssh = Arc::new(ssh(config, home).await?);
        let nodes = Self {
            fleet,
            sources,
            home: home.to_path_buf(),
            file,
            ssh,
            mesh: Arc::default(),
            tasks: Mutex::default(),
            watched: Mutex::default(),
            writing: tokio::sync::Mutex::default(),
        };
        nodes.start(config).await;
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
                restarts: Mutex::default(),
                recalled: AtomicU64::default(),
                taken: Mutex::default(),
            };
            let task = self.tasks.lock().unwrap_or_else(PoisonError::into_inner).spawn(watcher.run());
            self.watched.lock().unwrap_or_else(PoisonError::into_inner).insert(id.to_owned(), task);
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
                mode: facts.mode,
                shadow: facts.shadow,
                error: None,
            },
            Err(failure) => Probe { error: Some(failure.text), ..Probe::default() },
        })
    }

    /// Saves the hosts and connects to them. The ones already there are tried again at once.
    pub async fn add(&self, hosts: &[String]) -> Result<(), AddError> {
        let hosts = hosts.iter().map(|h| Host::parse(h)).collect::<Result<Vec<_>, _>>();
        let hosts = hosts.map_err(AddError::Invalid)?;
        let _turn = self.writing.lock().await;
        let config = config::add(&self.file, &hosts).map_err(AddError::NotSaved)?;
        for host in &hosts {
            self.connect(host.as_str()).await;
        }
        self.start(&config).await;
        Ok(())
    }

    /// Tries a node again now instead of after the pause. False when there is none with this name.
    pub async fn connect(&self, id: &str) -> bool {
        match self.sources.read().await.get(id).map(AsRef::as_ref) {
            Some(Source::Ssh(node) | Source::Local(node)) => {
                node.retry_now();
                true
            }
            _ => false,
        }
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Changes where alerts go. The background watch notices by itself.
    pub async fn set_alerts(
        &self,
        webhook: Option<&str>,
        desktop: bool,
        attacks: Option<bool>,
    ) -> Result<(), String> {
        let _turn = self.writing.lock().await;
        config::set_alerts(&self.file, webhook, desktop, attacks).map(|_| ())
    }

    /// What `dashboard.toml` says about each node.
    pub fn configured(&self) -> Result<Vec<NodeConfig>, String> {
        config::load(&self.file).map(|c| c.nodes)
    }

    /// Stops watching a node. Nothing changes on the node itself.
    pub async fn remove(&self, host: &str) -> Result<(), AddError> {
        let host = Host::parse(host).map_err(AddError::Invalid)?;
        let _turn = self.writing.lock().await;
        config::remove(&self.file, &host).map_err(AddError::NotSaved)?;
        self.forget(host.as_str()).await;
        Ok(())
    }

    /// Changes where Haldir lives on a node, and connects to it again from the start.
    pub async fn update(&self, node: &NodeConfig) -> Result<(), AddError> {
        let _turn = self.writing.lock().await;
        let config = config::update(&self.file, node).map_err(AddError::NotSaved)?;
        self.forget(node.host.as_str()).await;
        self.start(&config).await;
        Ok(())
    }

    async fn forget(&self, id: &str) {
        let task = self.watched.lock().unwrap_or_else(PoisonError::into_inner).remove(id);
        if let Some(task) = task {
            task.abort();
            // Only then nothing can write about this node any more.
            while !task.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
        self.sources.write().await.remove(id);
        self.mesh.forget(id);
        self.fleet.remove_node(id);
    }

    /// Closes every connection.
    pub async fn close(&self) {
        let mut tasks = std::mem::take(&mut *self.tasks.lock().unwrap_or_else(PoisonError::into_inner));
        tasks.shutdown().await;
    }
}

async fn ssh(config: &Config, home: &Path) -> Result<Ssh, String> {
    let run = RunDir::open(home).await;
    let run = run.map_err(|err| format!("Cannot prepare a private directory for ssh: {err}."))?;
    let config = config.ssh_config.as_ref().map(|path| match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.clone(),
    });
    Ok(Ssh { config, run, connections: AtomicUsize::new(0) })
}

/// Connects once to every node. For each, the version of its Haldir or why it cannot be watched.
pub async fn check(config: &Config, home: &Path) -> Result<Vec<(String, Result<String, String>)>, String> {
    let ssh = Arc::new(ssh(config, home).await?);
    let mut looks = JoinSet::new();
    for (place, node) in config.nodes.iter().cloned().enumerate() {
        let ssh = Arc::clone(&ssh);
        looks.spawn(async move {
            let seen = look(&node, &ssh).await;
            let seen = seen.map(|facts| facts.version.unwrap_or_else(|| "of an unknown version".into()));
            let why = |f: Failure| f.text.trim_end_matches(" Trying again.").to_owned();
            (place, node.host.as_str().to_owned(), seen.map_err(why))
        });
    }
    let mut out = looks.join_all().await;
    out.sort_by_key(|(place, ..)| *place);
    Ok(out.into_iter().map(|(_, name, seen)| (name, seen)).collect())
}

pub enum AddError {
    Invalid(String),
    NotSaved(String),
}
