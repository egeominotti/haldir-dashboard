//! Everything the dashboard can change on a node. Each action is prepared, confirmed by a person,
//! run, and then verified by reading the node again.

pub mod catalogue;
mod change;
pub mod engine;
pub mod form;
pub mod journal;
pub mod kernel;
pub mod mesh;
pub mod plan;
mod rows;
pub mod settings;
pub mod target;
pub mod toml_edit;

use serde::{Deserialize, Serialize};

use crate::keys::Member;
use crate::source::file::Digest;
use crate::source::kernel::Watch;
use mesh::PeerHost;
use target::Target;

/// Built only from checked types, so no free text ever reaches a command line.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    /// Lifts the bans on exactly this address or network.
    Lift {
        target: Target,
        #[serde(default)]
        mesh: bool,
        /// Also the bans of addresses and smaller networks inside it.
        #[serde(default)]
        inside: bool,
    },
    Ban {
        target: Target,
        secs: BanTime,
    },
    /// Never stop this address or network again, and lift its bans.
    Allow {
        target: Target,
    },
    /// Takes it off the list of `Allow`.
    Disallow {
        target: Target,
    },
    RetryDeliveries,
    TestAlert,
    NewCanary {
        kind: CanaryKind,
    },
    RevokeCanary {
        id: CanaryId,
    },
    /// Files with false credentials, for whoever gets into the server.
    Plant {
        place: Place,
    },
    /// What the kernel does with programs a site should never start.
    Kernel {
        watch: Watch,
    },
    /// Puts the program that watches the kernel on a node, or takes away the one from here.
    Tetragon {
        install: bool,
    },
    Observe,
    Enforce,
    Reload,
    Restart,
    Update,
    Rollback,
    /// Replaces the configuration, if it is still the one the person started from.
    Configure {
        text: String,
        base: Digest,
    },
    /// Puts these nodes in one mesh, or adds some of them to it.
    Link {
        members: Vec<Member>,
        port: Port,
    },
    /// Takes a node out of its mesh.
    Unlink {
        /// Its name here, or its address when it is not one of the nodes here.
        node: PeerHost,
        address: PeerHost,
    },
}

impl Action {
    /// Can help a node whose Haldir does not run.
    pub const fn is_first_aid(&self) -> bool {
        matches!(self, Self::Restart | Self::Rollback | Self::Configure { .. })
    }

    /// Actions that can interrupt a node run on one node at a time and stop at the first problem.
    pub const fn is_careful(&self) -> bool {
        !matches!(self, Self::Lift { .. } | Self::Ban { .. } | Self::RetryDeliveries | Self::TestAlert)
    }

    /// The short sentence kept in the list of activity.
    pub fn title(&self) -> String {
        match self {
            Self::Lift { target, inside: true, .. } => format!("Unblock {target} and all inside it"),
            Self::Lift { target, .. } => format!("Unblock {target}"),
            Self::Ban { target, secs } => format!("Block {target} for {}", duration(secs.0)),
            Self::Allow { target } => format!("Never block {target}"),
            Self::Disallow { target } => format!("Stop exempting {target}"),
            Self::RetryDeliveries => "Retry failed deliveries".into(),
            Self::TestAlert => "Send a test alert".into(),
            Self::NewCanary { kind } => format!("New decoy: {}", kind.words()),
            Self::RevokeCanary { id } => format!("Revoke decoy {}", id.0),
            Self::Plant { place } => format!("Put decoy files in {}", place.dir()),
            Self::Kernel { watch: Watch::Report } => "Let the kernel report intruders".into(),
            Self::Kernel { watch: Watch::Stop } => "Let the kernel stop intruders".into(),
            Self::Kernel { watch: Watch::Off } => "Take the kernel policy away".into(),
            Self::Tetragon { install: true } => "Install Tetragon".into(),
            Self::Tetragon { install: false } => "Take Tetragon away".into(),
            Self::Observe => "Switch to observing".into(),
            Self::Enforce => "Switch to enforcing".into(),
            Self::Reload => "Reload the configuration".into(),
            Self::Restart => "Restart Haldir".into(),
            Self::Update => "Update Haldir".into(),
            Self::Rollback => "Go back to the previous version".into(),
            Self::Configure { .. } => "Change the configuration".into(),
            Self::Link { members, .. } => {
                let names: Vec<&str> = members.iter().map(|m| m.node.as_str()).collect();
                format!("Link {} in a mesh", names.join(", "))
            }
            Self::Unlink { node, .. } => format!("Take {} out of the mesh", node.0),
        }
    }
}

/// From a minute to a year.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "u64")]
pub struct BanTime(pub u64);

impl TryFrom<u64> for BanTime {
    type Error = &'static str;

    fn try_from(secs: u64) -> Result<Self, Self::Error> {
        if (60..=31_536_000).contains(&secs) {
            Ok(Self(secs))
        } else {
            Err("a block lasts from one minute to one year")
        }
    }
}

/// Not one of those only the system may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "u16")]
pub struct Port(pub u16);

impl TryFrom<u16> for Port {
    type Error = &'static str;

    fn try_from(port: u16) -> Result<Self, Self::Error> {
        if port >= 1024 { Ok(Self(port)) } else { Err("choose a port from 1024 up") }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct CanaryId(pub String);

impl TryFrom<String> for CanaryId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(Self(id.to_ascii_lowercase()))
        } else {
            Err("a decoy identifier has 16 hexadecimal digits")
        }
    }
}

/// Where an intruder looks and where nothing in normal use reads every file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Place {
    Backups,
    OptBackup,
    SrvBackup,
    Root,
}

impl Place {
    pub const fn dir(self) -> &'static str {
        match self {
            Self::Backups => "/var/backups",
            Self::OptBackup => "/opt/backup",
            Self::SrvBackup => "/srv/backup",
            Self::Root => "/root",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CanaryKind {
    Route,
    AwsKey,
    Bearer,
    ApiKey,
    McpTool,
    Semantic,
}

impl CanaryKind {
    pub const fn argument(self) -> &'static str {
        match self {
            Self::Route => "route",
            Self::AwsKey => "aws-key",
            Self::Bearer => "bearer",
            Self::ApiKey => "api-key",
            Self::McpTool => "mcp-tool",
            Self::Semantic => "semantic",
        }
    }

    const fn words(self) -> &'static str {
        match self {
            Self::Route => "secret page",
            Self::AwsKey => "AWS key",
            Self::Bearer => "access token",
            Self::ApiKey => "API key",
            Self::McpTool => "fake AI tool",
            Self::Semantic => "hidden instruction",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Started,
    /// Verified by reading the node again.
    Done,
    /// It ran, but the node does not show the result yet.
    Unconfirmed,
    Failed,
    /// Not tried, because an earlier node had a problem.
    Skipped,
}

/// How an action ended on one node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub node: String,
    pub status: Status,
    pub text: String,
    /// The value of a new decoy, shown once and never recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bait: Option<String>,
    /// Haldir took the change, whatever else is not known. The next node can follow.
    #[serde(skip)]
    pub taken: bool,
}

impl Outcome {
    pub fn new(node: &str, status: Status, text: impl Into<String>) -> Self {
        Self {
            node: node.into(),
            status,
            text: text.into(),
            bait: None,
            taken: matches!(status, Status::Done),
        }
    }
}

pub fn duration(secs: u64) -> String {
    let (count, unit) = match secs {
        s if s % 86_400 == 0 => (s / 86_400, "day"),
        s if s % 3_600 == 0 => (s / 3_600, "hour"),
        s if s % 60 == 0 => (s / 60, "minute"),
        s => (s, "second"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}
