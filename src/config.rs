//! `~/.haldir/dashboard.toml`: which nodes to watch and, when needed, where Haldir lives on them.

mod edit;

use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::watch::webhook::Webhook;
pub(crate) use edit::replace;
pub use edit::{AlertChanges, add, remove, set_alerts, update};

/// The name of this computer in the list of nodes. It is reached without ssh.
pub const THIS_COMPUTER: &str = "localhost";

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Used instead of `~/.ssh/config`.
    pub ssh_config: Option<PathBuf>,
    #[serde(default)]
    pub nodes: Vec<NodeConfig>,
    #[serde(default)]
    pub alerts: Alerts,
}

/// Where `haldir-dashboard watch` sends its messages.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Alerts {
    pub webhook: Option<Webhook>,
    /// Notifications on this computer.
    pub desktop: bool,
    /// Also about intruders and bursts of attacks, not only about the nodes.
    pub attacks: bool,
    /// Also about new versions of Haldir, which a node looks for once a day.
    pub versions: bool,
}

impl Default for Alerts {
    fn default() -> Self {
        Self { webhook: None, desktop: false, attacks: true, versions: false }
    }
}

impl Alerts {
    pub const fn any(&self) -> bool {
        self.webhook.is_some() || self.desktop
    }
}

/// Only `host` is needed when Haldir runs as the systemd service `haldir`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeConfig {
    /// An alias from the ssh configuration, or `localhost`.
    pub host: Host,
    /// Path of `haldir.toml` on the node.
    pub config: Option<RemotePath>,
    /// Path of the `haldir` program on the node.
    pub binary: Option<RemotePath>,
    /// User that runs Haldir on the node.
    pub user: Option<UserName>,
    /// Name of its systemd service, when it is not `haldir`.
    pub service: Option<UnitName>,
}

impl NodeConfig {
    pub const fn new(host: Host) -> Self {
        Self { host, config: None, binary: None, user: None, service: None }
    }

    pub fn is_local(&self) -> bool {
        self.host.as_str() == THIS_COMPUTER
    }
}

macro_rules! checked_text {
    ($(#[$doc:meta])* $name:ident, $valid:expr, $wrong:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String")]
        pub struct $name(String);

        impl $name {
            pub fn parse(text: &str) -> Result<Self, String> {
                let valid: fn(&str) -> bool = $valid;
                if valid(text) { Ok(Self(text.into())) } else { Err(format!($wrong, text.escape_debug())) }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = String;

            fn try_from(text: String) -> Result<Self, String> {
                Self::parse(&text)
            }
        }
    };
}

checked_text!(
    /// Never starts with `-` and holds nothing a shell could interpret: ssh pastes it into
    /// `ProxyCommand` and `Match exec`.
    Host,
    |t| {
        // `server` or `user@server`.
        let name = |t: &str| {
            t.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        };
        t.len() <= 253 && t.split_once('@').map_or_else(|| name(t), |(user, host)| name(user) && name(host))
    },
    "`{}` cannot be used as a host: write a name of your ssh configuration, `server` or `user@server`."
);

checked_text!(
    RemotePath,
    |t| t.starts_with('/') && t.len() <= 1024 && !t.contains(char::is_control),
    "`{}` is not an absolute path."
);

checked_text!(
    UserName,
    |t| {
        t.len() <= 32
            && t.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    },
    "`{}` is not a user name."
);

checked_text!(
    UnitName,
    |t| {
        t.len() <= 128
            && t.starts_with(|c: char| c.is_ascii_alphanumeric())
            && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"._@-".contains(&b))
    },
    "`{}` is not the name of a service."
);

/// A missing file means no nodes yet. Anything else that cannot be understood is an error.
pub fn load(path: &Path) -> Result<Config, String> {
    parse(path, &read(path)?)
}

fn read(path: &Path) -> Result<String, String> {
    match fs::read_to_string(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(String::new()),
        other => other.map_err(|err| format!("Cannot read {}: {err}.", path.display())),
    }
}

fn parse(path: &Path, text: &str) -> Result<Config, String> {
    understand(text).map_err(|why| {
        format!("{} has a mistake and was left as it is. Fix it and try again.\n{why}", path.display())
    })
}

/// Says only what is wrong, not where the text comes from.
fn understand(text: &str) -> Result<Config, String> {
    let config: Config = toml::from_str(text).map_err(|err| explain(text, &err))?;
    config.alerts.webhook.as_ref().map_or(Ok(()), Webhook::check)?;
    for (at, node) in config.nodes.iter().enumerate() {
        if config.nodes.iter().skip(at + 1).any(|other| other.host == node.host) {
            return Err(format!("The node `{}` is listed twice.", node.host.as_str()));
        }
    }
    Ok(config)
}

/// The parser quotes the line with the mistake, which must not show the address of a webhook.
fn explain(text: &str, err: &toml::de::Error) -> String {
    let said = err.to_string();
    if !said.contains("webhook") && !said.contains("//") {
        return said.trim_end().to_owned();
    }
    let start = err.span().map_or(0, |s| s.start);
    let line = text.bytes().take(start).filter(|b| *b == b'\n').count() + 1;
    format!(
        "Line {line} cannot be understood. A webhook is written as `webhook = \"https://...\"` below `[alerts]`."
    )
}

pub fn others_can_read(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o077 != 0)
}
