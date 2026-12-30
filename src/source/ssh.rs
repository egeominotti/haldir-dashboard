//! One shared ssh connection to a node, made by the user's own `ssh` with their configuration,
//! keys and agent. Every command and the admin API go through it.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStderr, Command};
use tokio::task::JoinHandle;

use super::failure::{Failure, from_ssh, plain_or_quoted};
use super::run_dir::RunDir;
use super::shell::{Shell, client};
use crate::config::Host;

/// `ConnectTimeout` covers the network. This also covers a login that never ends.
const LOGIN_LIMIT: Duration = Duration::from_secs(30);
const COMMAND_LIMIT: Duration = Duration::from_secs(10);
/// Lines kept of what ssh says.
const LOG_LINES: usize = 80;

/// How to reach nodes with ssh.
pub struct Ssh {
    /// Used instead of `~/.ssh/config`.
    pub config: Option<PathBuf>,
    pub run: RunDir,
    pub connections: AtomicUsize,
}

impl Ssh {
    /// The command a person can type to reach the node the same way.
    pub fn by_hand(&self, host: &Host) -> String {
        let config = self.config.as_ref().map(|c| format!("-F {} ", plain_or_quoted(&c.to_string_lossy())));
        format!("ssh {}{}", config.unwrap_or_default(), host.as_str())
    }

    /// Opens a connection. Never asks anything: what needs an answer becomes a `Failure`.
    pub async fn connect(&self, host: &Host) -> Result<(Connection, Ending), Failure> {
        let number = self.connections.fetch_add(1, Ordering::Relaxed);
        let control = self.run.socket(number, "ctl");
        let mut command = Command::new("ssh");
        if let Some(config) = &self.config {
            command.arg("-F").arg(config);
        }
        command.arg("-S").arg(&control).args(["-N", "-T"]);
        for option in [
            "ControlMaster=yes",
            "ControlPersist=no",
            "BatchMode=yes",
            "ConnectTimeout=10",
            // The node is read every two seconds, so silence for this long means that it is gone.
            "ServerAliveInterval=5",
            "ServerAliveCountMax=4",
            "Compression=yes",
            // What the user set up for their own sessions is not wanted here.
            "ClearAllForwardings=yes",
            "ForwardAgent=no",
            "ForwardX11=no",
            "PermitLocalCommand=no",
            "RemoteCommand=none",
            // The only way ssh tells a locked key from a refused one.
            "LogLevel=DEBUG1",
        ] {
            command.args(["-o", option]);
        }
        command
            .arg("--")
            .arg(host.as_str())
            // A jump host is reached by a second ssh that does not inherit `BatchMode`: without
            // this its questions would end up in the terminal.
            .env("SSH_ASKPASS", "false")
            .env("SSH_ASKPASS_REQUIRE", "force")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            // With whatever it starts to get there, so that all of it can be ended.
            .process_group(0)
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(|err| match err.kind() {
            std::io::ErrorKind::NotFound => {
                Failure::person("`ssh` is not installed on this computer. Install OpenSSH.".to_owned())
            }
            _ => Failure::passing(format!("`ssh` cannot start: {err}. Trying again.")),
        })?;
        let said = Said::default();
        let reader = child.stderr.take().map(|pipe| tokio::spawn(listen(pipe, said.clone())));
        let by_hand = self.by_hand(host);
        let connection = Connection {
            host: host.clone(),
            api: self.run.socket(number, "api"),
            control,
            said: said.clone(),
        };
        let mut ending = Ending { host: host.clone(), by_hand, child, said, reader, open: false };
        let ready = tokio::select! {
            failure = ending.wait() => return Err(failure),
            ready = tokio::time::timeout(LOGIN_LIMIT, connection.opened()) => ready,
        };
        match ready {
            Ok(()) => {
                ending.open = true;
                Ok((connection, ending))
            }
            Err(_) => Err(Failure::passing(format!(
                "`{}` took too long to log in. Trying again; `{}` shows where it stops.",
                host.as_str(),
                ending.by_hand
            ))),
        }
    }
}

/// The last things ssh said about a connection.
#[derive(Clone, Default)]
pub struct Said(Arc<Mutex<VecDeque<String>>>);

impl Said {
    fn push(&self, line: String) {
        let mut lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if lines.len() == LOG_LINES {
            lines.pop_front();
        }
        lines.push_back(line);
    }

    fn text(&self) -> String {
        let lines = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        lines.iter().fold(String::new(), |text, line| text + line + "\n")
    }

    /// True when the server refused to forward, which only its administrator can change.
    pub fn forwarding_forbidden(&self) -> bool {
        self.text().contains("administratively prohibited")
    }
}

async fn listen(pipe: ChildStderr, said: Said) {
    let mut lines = BufReader::new(pipe).split(b'\n');
    while let Ok(Some(line)) = lines.next_segment().await {
        said.push(String::from_utf8_lossy(&line).trim_end().to_owned());
    }
}

/// The process that holds the connection, which closes when this is dropped.
pub struct Ending {
    host: Host,
    by_hand: String,
    child: Child,
    said: Said,
    reader: Option<JoinHandle<()>>,
    /// The login worked.
    open: bool,
}

impl Ending {
    /// Waits until the connection is lost, and says why.
    pub async fn wait(&mut self) -> Failure {
        let _ = self.child.wait().await;
        if let Some(reader) = &mut self.reader {
            // A proxy command may outlive ssh and keep the pipe open.
            let _ = tokio::time::timeout(Duration::from_secs(1), reader).await;
            self.reader = None;
        }
        from_ssh(&self.said.text(), self.host.as_str(), &self.by_hand, self.open)
    }
}

impl Drop for Ending {
    fn drop(&mut self) {
        // A killed ssh cannot end its proxy command, which can wait for ever for a network that is gone.
        // This is the signal it would send. There is no number once ssh has ended by itself.
        let ssh = self.child.id().and_then(|id| Pid::from_raw(i32::try_from(id).ok()?));
        if let Some(ssh) = ssh {
            let _ = kill_process_group(ssh, Signal::HUP);
        }
    }
}

/// What goes through an open connection.
pub struct Connection {
    host: Host,
    control: PathBuf,
    api: PathBuf,
    said: Said,
}

impl Connection {
    pub fn shell(&self) -> Shell {
        Shell::Ssh(self.control.clone())
    }

    pub fn said(&self) -> Said {
        self.said.clone()
    }

    /// ssh creates the control socket once it is logged in.
    async fn opened(&self) {
        while !self.control.exists() {
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }

    /// Makes an address of the node reachable through a socket only this user can open.
    pub async fn forward(&self, to: SocketAddr) -> Result<PathBuf, Failure> {
        let mut command = client(&self.control);
        let route = format!("{}:{to}", self.api.display());
        command.args(["-O", "forward", "-L", &route, "haldir-node"]).stdin(Stdio::null()).kill_on_drop(true);
        let failed = |why: &str| {
            Failure::passing(format!("ssh could not forward {to} of `{}`: {why}", self.host.as_str()))
        };
        match tokio::time::timeout(COMMAND_LIMIT, command.output()).await {
            Ok(Ok(output)) if output.status.success() => Ok(self.api.clone()),
            Ok(Ok(output)) => Err(failed(String::from_utf8_lossy(&output.stderr).trim())),
            Ok(Err(err)) => Err(failed(&err.to_string())),
            Err(_) => Err(failed("it did not answer.")),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // ssh is killed, so it does not remove them itself.
        let _ = std::fs::remove_file(&self.control);
        let _ = std::fs::remove_file(&self.api);
    }
}
