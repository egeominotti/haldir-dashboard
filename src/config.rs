//! `~/.haldir/dashboard.toml`: which nodes to watch and, when needed, where Haldir lives on them.

use std::fs;
use std::io::{ErrorKind, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::watch::webhook::Webhook;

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
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Alerts {
    pub webhook: Option<Webhook>,
    /// Notifications on this computer.
    pub desktop: bool,
}

impl Alerts {
    pub const fn any(&self) -> bool {
        self.webhook.is_some() || self.desktop
    }
}

/// Only `host` is needed when Haldir runs as the systemd service `haldir`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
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
}

impl NodeConfig {
    pub const fn new(host: Host) -> Self {
        Self { host, config: None, binary: None, user: None }
    }

    pub fn is_local(&self) -> bool {
        self.host.as_str() == THIS_COMPUTER
    }
}

macro_rules! checked_text {
    ($(#[$doc:meta])* $name:ident, $valid:expr, $wrong:literal) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Deserialize)]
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
        t.len() <= 253
            && t.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    },
    "`{}` cannot be used as a host: only letters, digits, dots, dashes and underscores are accepted."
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
    let wrong = |why: &str| {
        format!("{} has a mistake and was left as it is. Fix it and try again.\n{why}", path.display())
    };
    let config: Config = toml::from_str(text).map_err(|err| wrong(&explain(text, &err)))?;
    if let Some(Err(why)) = config.alerts.webhook.as_ref().map(Webhook::check) {
        return Err(wrong(&why));
    }
    for (at, node) in config.nodes.iter().enumerate() {
        if config.nodes.iter().skip(at + 1).any(|other| other.host == node.host) {
            return Err(wrong(&format!("The node `{}` is listed twice.", node.host.as_str())));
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

/// Adds the hosts that are not listed yet. New entries go at the end of the text, so comments
/// and settings written by hand stay as they are.
pub fn add(path: &Path, hosts: &[Host]) -> Result<Config, String> {
    let mut text = read(path)?;
    let mut config = parse(path, &text)?;
    let before = config.nodes.len();
    for host in hosts {
        if config.nodes.iter().all(|n| n.host != *host) {
            config.nodes.push(NodeConfig::new(host.clone()));
            let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
            text.push_str(&format!("{gap}\n[[nodes]]\nhost = \"{}\"\n", host.as_str()));
        }
    }
    if config.nodes.len() == before {
        return Ok(config);
    }
    if parse(path, &text).as_ref() != Ok(&config) {
        return Err(format!(
            "Nodes cannot be added to {} automatically. Write them as `[[nodes]]` tables.",
            path.display()
        ));
    }
    replace(path, &text).map_err(|err| format!("Cannot save {}: {err}.", path.display()))?;
    Ok(config)
}

/// Replaces a private file in one step, so a crash leaves the old or the new one and never half.
pub(crate) fn replace(path: &Path, text: &str) -> std::io::Result<()> {
    // Follows a link, as people keep these files in a dotfiles repository.
    let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let dir = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let temporary = dir.join(format!(".{name}.{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
    let done = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, &path));
    if done.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    done
}
