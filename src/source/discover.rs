//! Finds Haldir on a node.

use std::net::IpAddr;
use std::path::Path;

use super::failure::Failure;
use super::probe::{LIMIT, SERVICE};
use super::shell::{RunAs, Shell};
use crate::config::{NodeConfig, RemotePath, UserName};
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
    /// Who the connection is logged in as.
    pub login: String,
    /// The address the node sees this dashboard coming from.
    pub from: Option<IpAddr>,
}

/// Asks systemd where Haldir is. What the user wrote in `dashboard.toml` wins.
pub async fn discover(shell: &Shell, node: &NodeConfig) -> Result<Installation, Failure> {
    let host = node.host.as_str();
    let script = format!(
        "echo \"uid=$(id -u)\"\necho \"me=$(id -un)\"\necho \"found=$(command -v haldir)\"\n\
         echo \"from=${{SSH_CONNECTION%% *}}\"\n\
         systemctl show {SERVICE} -p LoadState -p User -p ExecStart -p WorkingDirectory 2>/dev/null"
    );
    let output = shell.run(&RunAs::Myself, &script, LIMIT).await;
    let output = output.map_err(|why| Failure::passing(format!("`{host}` did not answer: {why}.")))?;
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
    let service = value("LoadState") == Some("loaded");
    if !service && node.config.is_none() {
        return Err(Failure::person(format!(
            "There is no `{SERVICE}` service on `{host}`. If Haldir runs another way, set `config` for this \
             node in ~/.haldir/dashboard.toml."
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
    Ok(Installation { binary, config, dir, run_as, manage_as, service, login: parse::clean(me, 32), from })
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
