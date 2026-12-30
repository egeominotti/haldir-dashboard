//! Runs small `sh` scripts on a node. The script travels on standard input, so the login shell of
//! the node only ever sees a fixed command, whatever shell it is.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, copy, sink};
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

/// `limited <seconds> <command>`: a program that hangs ends too, where the server has `timeout`.
pub const LIMITED: &str =
    "limited() { if command -v timeout >/dev/null; then timeout \"$@\"; else shift; \"$@\"; fi; }\n";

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
    /// It did not start, and nobody on the node said so: `ssh` itself ended.
    pub lost: bool,
    /// Printed by the login itself, before the script.
    before: String,
    pub text: String,
    pub error: String,
}

impl Output {
    /// The last line of what went wrong, which is where programs say why. `sudo` says it first, and
    /// a login that is not for people says it as if nothing were wrong.
    pub fn reason(&self) -> &str {
        fn last(text: &str) -> Option<&str> {
            text.lines().rev().map(str::trim).find(|l| !l.is_empty())
        }
        // It says this about its own server at every command, and goes on.
        let noise = |l: &&str| l.contains("unable to resolve host");
        let sudo = self.error.lines().map(str::trim).find(|l| l.starts_with("sudo: ") && !noise(l));
        let before = || if self.started { None } else { last(&self.before) };
        sudo.or_else(|| last(&self.error)).or_else(before).unwrap_or("it printed nothing")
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
        let work = async {
            let ((), out, error) =
                tokio::join!(feed, collect(stdout, MAX_OUTPUT), collect(stderr, MAX_ERROR));
            let start = out.find(START).map(|at| at + START.len() + 1);
            // The words of a refusal differ from server to server. The number does not: `ssh` keeps
            // 255 for itself, and what a command said always comes before its number.
            let lost = start.is_none() && matches!(self, Self::Ssh(_)) && {
                let code = child.wait().await.ok().and_then(|status| status.code());
                code.is_none_or(|code| code == 255)
            };
            (out, error, start, lost)
        };
        let (mut out, error, start, lost) =
            tokio::time::timeout(limit, work).await.map_err(|_| "a command took too long".to_owned())?;
        let (before, text) = match start {
            Some(at) => {
                let before = out.get(..at - START.len() - 1).unwrap_or_default().to_owned();
                // A report can have many megabytes: it is not copied.
                out.drain(..if out.is_char_boundary(at) { at } else { out.len() });
                (before, out)
            }
            None => (out, String::new()),
        };
        Ok(Output { started: start.is_some(), lost, before, text, error })
    }
}

async fn collect(pipe: Option<impl AsyncRead + Unpin>, limit: u64) -> String {
    let mut bytes = Vec::new();
    if let Some(mut pipe) = pipe {
        let _ = (&mut pipe).take(limit).read_to_end(&mut bytes).await;
        // What nobody reads any more ends in the middle of its work.
        let _ = copy(&mut pipe, &mut sink()).await;
    }
    String::from_utf8(bytes).unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_command_with_much_to_complain_about_goes_on_to_its_end() {
        let script = "i=0\nwhile [ $i -lt 3000 ]; do echo 'warning: one more row that cannot be read' >&2; i=$((i + 1)); done\necho done";
        let output = Shell::Local.run(&RunAs::Myself, script, Duration::from_secs(5)).await;
        assert_eq!(output.map(|o| (o.text, o.error.len())), Ok(("done\n".to_owned(), 64 << 10)));
    }

    #[tokio::test]
    async fn the_answer_begins_where_the_script_does() {
        for (script, text) in [("printf 'a\\303b'", "a\u{fffd}b"), ("echo é", "é\n"), ("exit", "")] {
            let output = Shell::Local.run(&RunAs::Myself, script, Duration::from_secs(5)).await.unwrap();
            assert_eq!((output.started, &*output.text, &*output.before), (true, text, ""), "{script}");
        }
    }
}
