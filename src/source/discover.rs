//! Finds Haldir on a node.

use std::net::IpAddr;
use std::path::Path;

use super::failure::Failure;
use super::probe::{LIMIT, SERVICE};
use super::shell::{LIMITED, RunAs, Shell, quote};
use crate::config::{NodeConfig, RemotePath, UnitName, UserName};
use crate::parse;

const DEFAULT_CONFIG: &str = "/etc/haldir/haldir.toml";

/// Where Haldir is and who may read its files. Found once per connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    pub binary: RemotePath,
    pub config: RemotePath,
    /// Relative paths in the configuration start here.
    pub dir: RemotePath,
    pub run_as: RunAs,
    /// Who may replace its configuration and restart it.
    pub manage_as: RunAs,
    /// Whether systemd runs it.
    pub service: bool,
    /// The name systemd knows it by.
    pub unit: UnitName,
    /// The service has variables of its own, and they can be read here.
    pub variables: bool,
    /// Who the connection is logged in as.
    pub login: String,
    /// The address the node sees this dashboard coming from.
    pub from: Option<IpAddr>,
}

/// Asks systemd where Haldir is. What the user wrote in `dashboard.toml` wins.
pub async fn discover(shell: &Shell, node: &NodeConfig) -> Result<Installation, Failure> {
    let host = node.host.as_str();
    let unit = unit(node).map_err(Failure::person)?;
    let script = format!(
        "echo \"uid=$(id -u)\"\necho \"me=$(id -un)\"\necho \"found=$(command -v haldir)\"\n\
         echo \"from=${{SSH_CONNECTION%% *}}\"\n\
         systemctl show {unit} -p LoadState -p User -p ExecStart -p WorkingDirectory 2>/dev/null\n\
         own=$(systemctl show {unit} -p Environment -p EnvironmentFiles -p PassEnvironment --value 2>/dev/null)\n\
         if [ -n \"$own\" ] && {{ [ \"$(id -u)\" = 0 ] || sudo -n -u root -- sh -c : 2>/dev/null; }}; then\n\
           echo variables=1\n\
         fi",
        unit = quote(unit.as_str())
    );
    let output = shell.run(&RunAs::Myself, &script, LIMIT).await;
    let output = output.map_err(|why| Failure::passing(format!("`{host}` did not answer: {why}.")))?;
    if output.lost {
        return Err(Failure::passing(format!("`{host}` did not answer: the connection was lost.")));
    }
    if !output.started {
        return Err(Failure::person(format!(
            "`{host}` does not let this login run commands: {}.",
            parse::clean(output.reason(), 200)
        )));
    }
    installation(&output.text, node)
}

fn installation(said: &str, node: &NodeConfig) -> Result<Installation, Failure> {
    let host = node.host.as_str();
    let value = |key: &str| {
        let found = said.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('='));
        found.map(str::trim).filter(|v| !v.is_empty())
    };
    let unit = unit(node).map_err(Failure::person)?;
    let found = value("LoadState") == Some("loaded");
    let runs = value("ExecStart").and_then(config_argument).unwrap_or(DEFAULT_CONFIG);
    // A service with another configuration is another Haldir: it must never be the one restarted.
    let other = |path: &RemotePath| node.service.is_none() && path.as_str() != runs;
    let service = found && !node.config.as_ref().is_some_and(other);
    if !service && node.config.is_none() {
        return Err(Failure::person(format!(
            "There is no `{}` service on `{host}`. If Haldir runs another way, say where its configuration \
             is: open this node in Setup, or set `config` in ~/.haldir/dashboard.toml.",
            unit.as_str()
        )));
    }
    let unusable = |what: &str| Failure::person(format!("The {what} of Haldir on `{host}` cannot be used."));
    let started = value("ExecStart").filter(|_| service).unwrap_or_default();
    let config = match &node.config {
        Some(path) => path.clone(),
        None => RemotePath::parse(config_argument(started).unwrap_or(DEFAULT_CONFIG))
            .map_err(|_| unusable("configuration path"))?,
    };
    let program = started.split_once("path=").and_then(|(_, rest)| rest.split(" ;").next());
    let binary = match &node.binary {
        Some(path) => path.clone(),
        None => RemotePath::parse(program.or_else(|| value("found")).unwrap_or("/usr/local/bin/haldir"))
            .map_err(|_| unusable("program path"))?,
    };
    // systemd starts services in `/`; by hand it is usually the directory of the configuration.
    let parent = Path::new(config.as_str()).parent().and_then(Path::to_str).unwrap_or("/");
    let dir = if service && node.config.is_none() {
        value("WorkingDirectory").map_or("/", |d| d.trim_start_matches(['!', '-']))
    } else {
        parent
    };
    let dir = RemotePath::parse(dir).map_err(|_| unusable("working directory"))?;
    let me = value("me").unwrap_or_default();
    let user = match (&node.user, service) {
        (Some(user), _) => user.as_str(),
        // systemd leaves it empty for root.
        (None, true) => value("User").unwrap_or("root"),
        (None, false) => me,
    };
    // Without a service, whoever runs Haldir also owns its files.
    let manage_as = match (service, value("uid"), UserName::parse("root")) {
        (true, uid, Ok(root)) if uid != Some("0") => RunAs::Sudo(root),
        _ => RunAs::Myself,
    };
    let run_as = if user == me {
        RunAs::Myself
    } else {
        let user = UserName::parse(user).map_err(|_| unusable("user"))?;
        if value("uid") == Some("0") { RunAs::Runuser(user) } else { RunAs::Sudo(user) }
    };
    let manage_as = if service { manage_as } else { run_as.clone() };
    let from = value("from").and_then(|ip| ip.parse().ok());
    let login = parse::clean(me, 32);
    let variables = service && value("variables").is_some();
    Ok(Installation { binary, config, dir, run_as, manage_as, service, unit, variables, login, from })
}

/// Takes over the variables on standard input, except those that belong to the process itself or
/// to the shell.
const VARIABLES: &str = r#"while IFS= read -r l; do
case $l in
PATH=*|HOME=*|USER=*|LOGNAME=*|SHELL=*|PWD=*|TERM=*|LANG=*|RUST_LOG=*|LD_*|NOTIFY_SOCKET=*) ;;
IFS=*|UID=*|EUID=*|PPID=*|ENV=*|SHELLOPTS=*|BASH*) ;;
INVOCATION_ID=*|JOURNAL_STREAM=*|SYSTEMD_*|MEMORY_PRESSURE_*|LISTEN_*|WATCHDOG_*) ;;
[A-Za-z_]*=*) n=${l%%=*}; case $n in *[!A-Za-z0-9_]*) ;; *) export "$l" ;; esac ;;
esac
done
"#;

impl Installation {
    /// Who runs Haldir.
    pub(super) fn user(&self) -> &str {
        match &self.run_as {
            RunAs::Runuser(user) | RunAs::Sudo(user) => user.as_str(),
            RunAs::Myself => &self.login,
        }
    }

    /// `haldir <arguments>`, where relative paths mean what they mean to the service. It ends a bit
    /// after nobody waits for it any more.
    pub(super) fn haldir(&self, arguments: &str) -> String {
        let (dir, binary) = (quote(self.dir.as_str()), quote(self.binary.as_str()));
        format!("{LIMITED}cd {dir} 2>/dev/null\nlimited 40 {binary} {arguments}")
    }

    /// How to run a script as the user of the service, with the variables of the service: some of
    /// its passwords may be only there. They are read on the node and do not leave it. A process
    /// can rewrite its own list, so nobody but its user takes them over.
    pub(super) fn as_service(&self, script: String) -> (RunAs, String) {
        if !self.variables {
            return (self.run_as.clone(), script);
        }
        let is_other = self.run_as != RunAs::Myself || self.manage_as != RunAs::Myself;
        let user = is_other.then(|| self.user());
        let become_it = user.map(|user| format!("runuser -u {} -- ", quote(user))).unwrap_or_default();
        let script = format!(
            "p=$(systemctl show {} -p MainPID --value 2>/dev/null)\n\
             {{ tr '\\0' '\\n' <\"/proc/${{p:-0}}/environ\"; }} 2>/dev/null | {become_it}sh -c {}",
            quote(self.unit.as_str()),
            quote(&format!("{VARIABLES}{script}"))
        );
        (self.manage_as.clone(), script)
    }
}

fn unit(node: &NodeConfig) -> Result<UnitName, String> {
    node.service.clone().map_or_else(|| UnitName::parse(SERVICE), Ok)
}

/// `{ path=/usr/bin/haldir ; argv[]=/usr/bin/haldir run --config /etc/haldir/haldir.toml ; ... }`
fn config_argument(started: &str) -> Option<&str> {
    let (_, rest) = started.split_once("--config")?;
    rest.trim_start_matches(['=', ' ']).split_whitespace().next()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Host;

    const SYSTEMD: &str = "uid=0\nme=root\nfound=\nUser=trap\nWorkingDirectory=\nLoadState=loaded\n\
        ExecStart={ path=/opt/haldir ; argv[]=/opt/haldir run --config /etc/h/h.toml ; ignore_errors=no ; pid=7 }\n";

    fn node() -> NodeConfig {
        NodeConfig::new(Host::parse("aurora").unwrap())
    }

    #[test]
    fn the_service_says_where_haldir_is_and_who_runs_it() {
        let at = installation(SYSTEMD, &node()).unwrap();
        assert_eq!(
            (at.binary.as_str(), at.config.as_str(), at.dir.as_str()),
            ("/opt/haldir", "/etc/h/h.toml", "/")
        );
        let user = UserName::parse("trap").unwrap();
        assert_eq!(at.run_as, RunAs::Runuser(user.clone()));
        let other = SYSTEMD.replace("uid=0\nme=root", "uid=1000\nme=alice");
        assert_eq!(installation(&other, &node()).unwrap().run_as, RunAs::Sudo(user));
        let same = SYSTEMD.replace("uid=0\nme=root", "uid=99\nme=trap");
        assert_eq!(installation(&same, &node()).unwrap().run_as, RunAs::Myself);
        let root = SYSTEMD.replace("User=trap", "User=");
        assert_eq!(installation(&root, &node()).unwrap().run_as, RunAs::Myself);
    }

    #[test]
    fn the_variables_of_the_service_come_along_and_nothing_else_does() {
        let file = std::env::temp_dir().join(format!("haldir-environ-{}", std::process::id()));
        let odd = "A_SECRET=it's $(id) \"x\" \\ a=b==\0PATH=/nowhere\0LD_PRELOAD=x\0UID=7\0B=two\nlines\0a b=c\0C=\0";
        std::fs::write(&file, odd).unwrap();
        let script = format!(
            "tr '\\0' '\\n' <'{}' | sh -c {}",
            file.display(),
            quote(&format!(
                "{VARIABLES}printf '%s|' \"$A_SECRET\" \"$B\" \"${{C-unset}}\" \"${{LD_PRELOAD-unset}}\"\nls / >/dev/null"
            ))
        );
        let ran = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "it's $(id) \"x\" \\ a=b==|two||unset|");
    }

    #[test]
    fn a_service_with_variables_is_used_through_whoever_can_read_them() {
        let said = format!("{SYSTEMD}variables=1\n");
        let at = installation(&said, &node()).unwrap();
        let (run_as, script) = at.as_service("haldir 'x'".into());
        assert_eq!(run_as, RunAs::Myself);
        assert!(
            script.contains(" | runuser -u 'trap' -- sh -c '") && script.ends_with("haldir '\\''x'\\'''"),
            "{script}"
        );
        let other = said.replace("uid=0\nme=root", "uid=1000\nme=alice");
        let (run_as, _) = installation(&other, &node()).unwrap().as_service(String::new());
        assert_eq!(run_as, RunAs::Sudo(UserName::parse("root").unwrap()));
        let plain = installation(SYSTEMD, &node()).unwrap().as_service("x".into());
        assert_eq!(plain, (RunAs::Runuser(UserName::parse("trap").unwrap()), "x".into()));
    }

    #[test]
    fn a_second_haldir_is_not_taken_for_the_service() {
        let mut node = node();
        node.config = Some(RemotePath::parse("/etc/h2/h.toml").unwrap());
        assert!(!installation(SYSTEMD, &node).unwrap().service);
        node.config = Some(RemotePath::parse("/etc/h/h.toml").unwrap());
        assert!(installation(SYSTEMD, &node).unwrap().service);
        node.service = Some(UnitName::parse("haldir-two").unwrap());
        let at = installation(SYSTEMD, &node).unwrap();
        assert!(at.service && at.unit.as_str() == "haldir-two");
        assert!(UnitName::parse("--now").is_err() && UnitName::parse("a b").is_err());
    }

    #[test]
    fn what_the_user_wrote_wins() {
        let mut node = node();
        let none = "uid=1000\nme=alice\nfound=/usr/bin/haldir\nLoadState=not-found\n";
        assert!(installation(none, &node).unwrap_err().text.contains("dashboard.toml"));
        node.config = Some(RemotePath::parse("/srv/haldir.toml").unwrap());
        let at = installation(none, &node).unwrap();
        assert_eq!((at.binary.as_str(), at.dir.as_str()), ("/usr/bin/haldir", "/srv"));
        assert_eq!(at.run_as, RunAs::Myself);
        node.user = Some(UserName::parse("trap").unwrap());
        assert!(matches!(installation(none, &node).unwrap().run_as, RunAs::Sudo(_)));
        let hostile = SYSTEMD.replace("User=trap", "User=-x;reboot");
        assert!(installation(&hostile, &self::node()).is_err());
    }
}
