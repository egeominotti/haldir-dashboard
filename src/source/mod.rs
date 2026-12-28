//! Where a node's data comes from.

pub mod act;
mod admin;
pub mod apply;
pub mod bans;
pub mod demo;
mod discover;
mod enrol;
pub(crate) mod failure;
pub mod file;
pub mod follow;
mod job;
pub mod kernel;
pub mod peers;
pub mod plant;
mod poll;
mod probe;
mod recall;
pub mod remote;
pub mod run_dir;
mod shell;
pub mod ssh;
mod taken;
pub mod tetragon;
pub mod text;
pub mod trouble;
pub mod version;
pub mod watch;

use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;

use remote::Remote;
use serde::Deserialize;

/// Rows of its database that are enough for a day of most nodes.
pub const ROWS: u32 = 5_000;

/// A question a node answers with a Haldir command. None of them changes anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadCommand {
    /// The last hours, from its database. Of more than so many rows it leaves out the oldest.
    Report {
        hours: u32,
        rows: u32,
    },
    /// The same, only for what happened inside the server. It looks further back, because many
    /// visitors can come in the meantime.
    Kernel {
        hours: u32,
    },
    Canaries,
    Mesh,
    Doctor,
    DeadLetters,
    Check(Box<Request>),
}

/// An invented request, to see what the rules of a node would do with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub uri: SafeUri,
    pub ip: Option<IpAddr>,
    pub method: Method,
    pub headers: Vec<Header>,
    pub body: Option<SafeText>,
    /// What the site would answer, to try the guard against leaks.
    pub answer: Option<SafeText>,
}

impl Request {
    pub const fn new(uri: SafeUri) -> Self {
        Self { uri, ip: None, method: Method::Get, headers: Vec::new(), body: None, answer: None }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Method {
    #[default]
    Get,
    Head,
    Post,
    Put,
    Patch,
    Delete,
    Options,
}

impl Method {
    const fn argument(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Options => "OPTIONS",
        }
    }
}

/// Text typed by a person that travels as one quoted argument. It has a limit, and no characters
/// that a shell or a terminal could take for something else.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct SafeText(String);

impl TryFrom<String> for SafeText {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        if text.len() > 16_384 {
            Err("a text is longer than 16 KB")
        } else if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
            Err("a text has control characters")
        } else {
            Ok(Self(text))
        }
    }
}

/// `Name: value`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Header(String);

impl TryFrom<String> for Header {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let name = text.split_once(':').map_or("", |(name, _)| name);
        let good = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b));
        if good && text.len() <= 4096 && !text.chars().any(char::is_control) {
            Ok(Self(text))
        } else {
            Err("a header is written as `Name: value`, on one line")
        }
    }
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
