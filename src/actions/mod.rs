//! Everything the dashboard can change on a node. Each action is prepared, confirmed by a person,
//! run, and then verified by reading the node again.

mod change;
pub mod engine;
pub mod journal;
pub mod plan;
pub mod settings;
pub mod target;
pub mod toml_edit;

use serde::{Deserialize, Serialize};

use crate::source::file::Digest;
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
            Self::Lift { target, .. } => format!("Unblock {target}"),
            Self::Ban { target, secs } => format!("Block {target} for {}", duration(secs.0)),
            Self::Allow { target } => format!("Never block {target}"),
            Self::Disallow { target } => format!("Stop exempting {target}"),
            Self::RetryDeliveries => "Retry failed deliveries".into(),
            Self::TestAlert => "Send a test alert".into(),
            Self::NewCanary { kind } => format!("New decoy: {}", kind.words()),
            Self::RevokeCanary { id } => format!("Revoke decoy {}", id.0),
            Self::Observe => "Switch to observing".into(),
            Self::Enforce => "Switch to enforcing".into(),
            Self::Reload => "Reload the configuration".into(),
            Self::Restart => "Restart Haldir".into(),
            Self::Update => "Update Haldir".into(),
            Self::Rollback => "Go back to the previous version".into(),
            Self::Configure { .. } => "Change the configuration".into(),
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
}

impl Outcome {
    pub fn new(node: &str, status: Status, text: impl Into<String>) -> Self {
        Self { node: node.into(), status, text: text.into(), bait: None }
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
