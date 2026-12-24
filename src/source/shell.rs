//! Runs small `sh` scripts on a node. The script travels on standard input, so the login shell of
//! the node only ever sees a fixed command, whatever shell it is.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

use crate::config::UserName;

/// Printed before the output of a script: a login shell may print something of its own first.
const START: &str = "#haldir-dashboard";
const MAX_OUTPUT: u64 = 32 << 20;
const MAX_ERROR: u64 = 64 << 10;

/// Text that `sh` takes literally.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// How to become the user that runs Haldir. Opening its database as another user could leave
/// files that Haldir cannot open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunAs {
    Myself,
    /// From root.
    Runuser(UserName),
    /// From anyone else, without asking for a password.
    Sudo(UserName),
}

impl RunAs {
    fn words(&self) -> Vec<&str> {
        match self {
            Self::Myself => vec!["sh"],
            Self::Runuser(user) => vec!["runuser", "-u", user.as_str(), "--", "sh"],
            Self::Sudo(user) => vec!["sudo", "-n", "-u", user.as_str(), "--", "sh"],
        }
    }
}

#[derive(Debug, Clone)]
pub enum Shell {
    Local,
    /// Through the shared connection listening on this socket.
    Ssh(PathBuf),
}

pub struct Output {
    /// False when not even the script could start.
    pub started: bool,
    pub text: String,
    pub error: String,
}

impl Output {
    /// The last line of what went wrong, which is where programs say why.
    pub fn reason(&self) -> &str {
        self.error.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it printed nothing")
    }
}

impl Shell {
    pub fn spawn(&self, run_as: &RunAs) -> std::io::Result<Child> {
        let words = run_as.words();
        let mut command = match self {
            Self::Local => {
                let (program, args) = words.split_first().unwrap_or((&"sh", &[]));
                let mut command = Command::new(program);
                command.args(args);
                command
            }
            Self::Ssh(control) => {
                let mut command = client(control);
                command.args(["-T", "haldir-node"]).arg(format!("exec {}", words.join(" ")));
                command
            }
        };
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn()
    }

    /// Runs a script to its end. `Err` when it could not run or took too long.
    pub async fn run(&self, run_as: &RunAs, script: &str, limit: Duration) -> Result<Output, String> {
        let mut child = self.spawn(run_as).map_err(|err| format!("a command could not start: {err}"))?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        // The braces make `sh` read all of it before running any of it.
        let script = format!("{{\necho '{START}'\nexec </dev/null\n{script}\nexit\n}}\n");
        let feed = async {
            if let Some(mut stdin) = stdin {
                // A shell that ends early is explained by its error output, not by this.
                let _ = stdin.write_all(script.as_bytes()).await;
            }
        };
        let work = async { tokio::join!(feed, collect(stdout, MAX_OUTPUT), collect(stderr, MAX_ERROR)) };
        let ((), out, error) =
            tokio::time::timeout(limit, work).await.map_err(|_| "a command took too long".to_owned())?;
        let start = out.find(START).map(|at| at + START.len() + 1);
        Ok(Output {
            started: start.is_some(),
            text: start.and_then(|at| out.get(at..)).unwrap_or_default().to_owned(),
            error,
        })
    }
}

async fn collect(pipe: Option<impl AsyncRead + Unpin>, limit: u64) -> String {
    let mut bytes = Vec::new();
    if let Some(pipe) = pipe {
        let _ = pipe.take(limit).read_to_end(&mut bytes).await;
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// An `ssh` that can only use an open connection. Without `ProxyCommand` it would quietly open a
/// new one, to a host that is not in the user's configuration, if the shared one had just ended.
pub fn client(control: &Path) -> Command {
    let mut command = Command::new("ssh");
    command
        .args(["-F", "/dev/null", "-o", "ControlMaster=no", "-o", "ProxyCommand=false"])
        .args(["-o", "BatchMode=yes", "-o", "LogLevel=ERROR", "-S"])
        .arg(control);
    command
}
