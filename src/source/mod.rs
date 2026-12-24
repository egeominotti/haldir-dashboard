//! Where a node's data comes from.

pub mod act;
mod admin;
pub mod apply;
pub mod demo;
mod discover;
mod failure;
pub mod file;
pub mod follow;
pub mod peers;
mod poll;
mod probe;
pub mod remote;
pub mod run_dir;
mod shell;
pub mod ssh;
pub mod trouble;
pub mod version;
pub mod watch;

use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;

use remote::Remote;

/// A question a node answers with a Haldir command. None of them changes anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadCommand {
    Report,
    Canaries,
    Mesh,
    Doctor,
    DeadLetters,
    Check { uri: SafeUri, ip: Option<IpAddr> },
}

/// A request path that is safe to place in a remote command: only letters, digits and
/// `/ . _ ~ % ? = & -` survive, everything else is percent-encoded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafeUri(String);

impl SafeUri {
    const MAX: usize = 2048;

    pub fn parse(raw: &str) -> Result<Self, SourceError> {
        if !raw.starts_with('/') {
            return Err(SourceError::Invalid("The path must start with /.".into()));
        }
        if raw.len() > Self::MAX {
            return Err(SourceError::Invalid("The path is longer than 2048 bytes.".into()));
        }
        let mut out = String::with_capacity(raw.len());
        for byte in raw.bytes() {
            if byte.is_ascii_alphanumeric() || b"/._~%?=&-".contains(&byte) {
                out.push(char::from(byte));
            } else {
                out.push_str(&format!("%{byte:02X}"));
            }
        }
        Ok(Self(out))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The request itself is wrong.
    Invalid(String),
    /// The node could not answer. The text says why and what to do.
    Unavailable(String),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(text) | Self::Unavailable(text) => f.write_str(text),
        }
    }
}

impl std::error::Error for SourceError {}

/// One configured node.
pub enum Source {
    Demo(demo::DemoNode),
    Ssh(Arc<Remote>),
    /// This computer.
    Local(Arc<Remote>),
}

impl Source {
    /// Runs a read command and returns its JSON output.
    pub async fn query(&self, command: &ReadCommand) -> Result<String, SourceError> {
        match self {
            Self::Demo(node) => node.query(command),
            Self::Ssh(node) | Self::Local(node) => node.query(command).await,
        }
    }
}
