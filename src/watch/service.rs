//! Runs the watch at login: a launchd agent on macOS, a systemd user unit on Linux. Both belong to
//! the user and need no `sudo`.

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use crate::config;
use crate::parse::clean;

const LABEL: &str = "io.github.egeominotti.haldir-dashboard.watch";
const UNIT: &str = "haldir-dashboard-watch.service";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    Launchd,
    Systemd,
}

impl Manager {
    pub const fn here() -> Self {
        if cfg!(target_os = "macos") { Self::Launchd } else { Self::Systemd }
    }

    pub fn file(self, home: &Path) -> PathBuf {
        match self {
            Self::Launchd => home.join("Library/LaunchAgents").join(format!("{LABEL}.plist")),
            Self::Systemd => {
                let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
                let config = config.filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(".config"));
                config.join("systemd/user").join(UNIT)
            }
        }
    }

    /// systemd refuses a program with one of these in its path, however it is written.
    pub fn can_start(self, program: &str) -> bool {
        self == Self::Launchd || !program.contains(['"', '\'', '\\'])
    }

    /// `path` is where programs are looked for: ssh may need one that is not in the system's
    /// directories, such as a `ProxyCommand`.
    pub fn render(self, program: &str, home: &str, path: &str) -> String {
        match self {
            Self::Launchd => {
                let [program, home, path] = [program, home, path].map(xml);
                format!(
                    r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key><array><string>{program}</string><string>watch</string></array>
  <key>EnvironmentVariables</key><dict><key>PATH</key><string>{path}</string></dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>ThrottleInterval</key><integer>30</integer>
  <key>StandardOutPath</key><string>{home}/.haldir/watch.log</string>
  <key>StandardErrorPath</key><string>{home}/.haldir/watch.log</string>
</dict>
</plist>
"#
                )
            }
            Self::Systemd => format!(
                "[Unit]\nDescription=Haldir Dashboard alerts\nStartLimitIntervalSec=0\n\n\
                 [Service]\nExecStart={} watch\nEnvironment={}\nKillMode=mixed\nRestart=always\nRestartSec=30\n\
                 \n[Install]\nWantedBy=default.target\n",
                // Unlike in an argument, a `$` in the path of the program is only a `$`.
                unit(program),
                unit(&format!("PATH={path}"))
            ),
        }
    }

    /// Tries every node the way the service will: without what only a terminal has, such as keys in an
    /// agent. Returns what does not work.
    fn check(self, program: &Path, home: &Path, path: &str) -> Option<String> {
        let agent = match self {
            Self::Launchd => read("launchctl", &["getenv", "SSH_AUTH_SOCK"]),
            Self::Systemd => {
                let all = read("systemctl", &["--user", "show-environment"]).unwrap_or_default();
                all.lines().find_map(|l| l.strip_prefix("SSH_AUTH_SOCK=").map(ToOwned::to_owned))
            }
        };
        let mut command = Command::new(program);
        command.args(["watch", "--check"]).env_clear().env("HOME", home).env("PATH", path);
        for name in ["USER", "LOGNAME"] {
            command.envs(std::env::var_os(name).map(|value| (name, value)));
        }
        command
            .envs(agent.map(|a| a.trim().to_owned()).filter(|a| !a.is_empty()).map(|a| ("SSH_AUTH_SOCK", a)));
        let output = command.output().ok().filter(|output| !output.status.success())?;
        let said = String::from_utf8_lossy(&output.stdout);
        let wrong: Vec<&str> = said.lines().filter(|l| l.contains("cannot be watched")).collect();
        (!wrong.is_empty()).then(|| wrong.join("\n"))
    }

    /// Whether it starts at the next login. launchd reads every file in its folder.
    fn comes_back(self) -> bool {
        self == Self::Launchd || run("systemctl", &["--user", "is-enabled", "--quiet", UNIT]).is_ok()
    }

    fn start(self, home: &Path, file: &Path) -> Result<(), String> {
        match self {
            Self::Launchd => {
                let domain = domain(home)?;
                let _ = run("launchctl", &["bootout", &format!("{domain}/{LABEL}")]);
                let file = file.to_string_lossy();
                // The old one may still be ending, and until then launchd refuses the new one.
                let mut result = Err(String::new());
                for _ in 0..10 {
                    result = run("launchctl", &["bootstrap", &domain, &file]);
                    if result.is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
                result
            }
            Self::Systemd => {
                run("systemctl", &["--user", "daemon-reload"])?;
                run("systemctl", &["--user", "enable", UNIT])?;
                run("systemctl", &["--user", "restart", UNIT])
            }
        }
    }
}

/// Writes the service and starts it. Doing it again replaces the old one. Returns what to tell
/// the user.
pub fn install(home: &Path) -> Result<String, String> {
    let manager = Manager::here();
    let program = std::env::current_exe().map_err(|err| format!("this program cannot be found: {err}"))?;
    let unusable = |p: &Path| format!("{} has a name a service cannot use", p.display());
    let readable = |p: &Path| {
        let text = p.to_str().filter(|t| !t.contains(char::is_control)).map(ToOwned::to_owned);
        text.ok_or_else(|| unusable(p))
    };
    let path = std::env::var("PATH").ok().filter(|p| !p.is_empty() && !p.contains(char::is_control));
    let path = path.unwrap_or_else(|| "/usr/local/bin:/usr/bin:/bin".into());
    let name = readable(&program)?;
    if !manager.can_start(&name) {
        return Err(unusable(&program));
    }
    let text = manager.render(&name, &readable(home)?, &path);
    let file = manager.file(home);
    config::replace(&file, &text).map_err(|err| format!("cannot write {}: {err}", file.display()))?;
    manager.start(home, &file).map_err(|why| {
        let later = if manager.comes_back() { "It starts at your next login" } else { "Try it again" };
        format!("{} was written but could not be started now: {why}. {later}", file.display())
    })?;
    let mut said = format!("Watching from now on, and at every login. Service: {}", file.display());
    if manager == Manager::Systemd && !stays() {
        said.push_str(
            "\nIt stops when you log out. To keep it running, allow it once with:\n  \
             sudo loginctl enable-linger \"$USER\"",
        );
    }
    if let Some(problems) = manager.check(&program, home, &path) {
        said.push_str("\n\nTried from the background, where no terminal and no unlocked key helps:\n");
        said.push_str(&problems);
    }
    Ok(said)
}

/// Services of this user go on after they log out.
fn stays() -> bool {
    let user = std::env::var("USER").unwrap_or_default();
    !user.is_empty() && !user.contains('/') && Path::new("/var/lib/systemd/linger").join(user).exists()
}

pub fn uninstall(home: &Path) -> Result<String, String> {
    let manager = Manager::here();
    let file = manager.file(home);
    // Without its file it would still run, and nobody could stop it from here any more.
    if manager == Manager::Systemd
        && file.is_file()
        && let Err(why) = run("systemctl", &["--user", "show-environment"])
    {
        return Err(format!(
            "nothing was removed, because systemd cannot be asked: {why}. Do it in a login of this user, not \
             through su or sudo"
        ));
    }
    // Stopping fails when it does not run, which is what is wanted.
    match manager {
        Manager::Launchd => {
            let _ = run("launchctl", &["bootout", &format!("{}/{LABEL}", domain(home)?)]);
        }
        Manager::Systemd => {
            let _ = run("systemctl", &["--user", "disable", "--now", UNIT]);
        }
    }
    match fs::remove_file(&file) {
        Ok(()) => {}
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok("The service was not installed.".into()),
        Err(err) => return Err(format!("cannot remove {}: {err}", file.display())),
    }
    if manager == Manager::Systemd {
        let _ = run("systemctl", &["--user", "daemon-reload"]);
    }
    // The service manager can be out of reach, so what runs is asked itself. It takes a moment to end.
    let ended = (0..20).any(|n| {
        std::thread::sleep(Duration::from_millis(if n == 0 { 0 } else { 250 }));
        !super::is_running(home)
    });
    if !ended {
        return Err("the service was removed, but alerts still run on this computer now. End \
                    `haldir-dashboard watch` by hand"
            .into());
    }
    Ok("The service was removed. Your settings in ~/.haldir/dashboard.toml are still there.".into())
}

/// launchd keeps the agents of each logged in user apart.
fn domain(home: &Path) -> Result<String, String> {
    let owner = fs::metadata(home).map_err(|err| format!("cannot read {}: {err}", home.display()))?.uid();
    Ok(format!("gui/{owner}"))
}

fn read(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok().filter(|o| o.status.success())?;
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run(program: &str, args: &[&str]) -> Result<(), String> {
    let output: Output = Command::new(program)
        .args(args)
        .output()
        .map_err(|err| format!("`{program}` cannot start: {err}"))?;
    if output.status.success() {
        return Ok(());
    }
    let why = clean(String::from_utf8_lossy(&output.stderr).trim().trim_end_matches('.'), 300);
    Err(format!("`{program} {}` said: {why}", args.first().copied().unwrap_or_default()))
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A quoted value of a systemd unit.
fn unit(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%"))
}
