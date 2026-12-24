//! Two ways an action goes wrong. They must never be told as one: after a lost connection the
//! action may well have happened.

use std::time::Duration;

use super::act::Ran;
use super::remote::Remote;
use super::shell::{RunAs, Shell, quote};
use crate::parse::clean;

/// Asks again until it is true or the time is over.
macro_rules! eventually {
    ($within:expr, $ok:expr) => {{
        let end = tokio::time::Instant::now() + $within;
        loop {
            if $ok {
                break true;
            }
            if tokio::time::Instant::now() > end {
                break false;
            }
            tokio::time::sleep($crate::source::trouble::LOOK).await;
        }
    }};
}

/// Tries again while the connection is away: only for what can safely run twice.
macro_rules! again {
    ($try:expr) => {{
        let end = tokio::time::Instant::now() + AWAY;
        loop {
            match $try {
                Err(Trouble::Lost(_)) if tokio::time::Instant::now() < end => {
                    tokio::time::sleep($crate::source::trouble::LOOK).await
                }
                other => break other,
            }
        }
    }};
}
pub(super) use {again, eventually};

/// Between two looks at the same thing.
pub(super) const LOOK: Duration = Duration::from_millis(400);
/// How long a node may stay away before its answer is given up on.
pub(super) const AWAY: Duration = Duration::from_secs(45);

#[derive(Debug)]
pub enum Trouble {
    /// The node said no, or the action was not tried.
    Refused(String),
    /// Nobody knows how it ended.
    Lost(String),
}

impl From<String> for Trouble {
    fn from(text: String) -> Self {
        Self::Refused(text)
    }
}

impl From<&str> for Trouble {
    fn from(text: &str) -> Self {
        Self::Refused(text.into())
    }
}

impl Trouble {
    pub fn text(self) -> String {
        match self {
            Self::Refused(text) | Self::Lost(text) => text,
        }
    }
}

impl Remote {
    /// Runs a script once.
    pub async fn script(&self, run_as: &RunAs, script: &str, limit: Duration) -> Result<Ran, Trouble> {
        const END: &str = "#haldir-dashboard-ended";
        let lost = || Trouble::Lost("the connection was lost".into());
        let ready = self.ready().map_err(|_| lost())?;
        let whole = format!("(\n{script}\n)\nended=$?\necho\necho \"{END} $ended\"");
        let output = ready.shell.run(run_as, &whole, limit).await.map_err(Trouble::Lost)?;
        if !output.started {
            let reason = clean(output.reason(), 200);
            return Err(match run_as {
                RunAs::Sudo(user) if output.error.contains("sudo:") => {
                    format!("sudo to `{}` was refused: {reason}", user.as_str()).into()
                }
                _ if matches!(ready.shell, Shell::Ssh(_)) => lost(),
                _ => reason.into(),
            });
        }
        let (text, code) = output.text.rsplit_once(END).ok_or_else(lost)?;
        let code = code.trim().parse().map_err(|_| lost())?;
        Ok(Ran { code, text: text.trim_end_matches('\n').to_owned(), error: output.error })
    }

    /// `haldir <arguments>` as the user that runs Haldir.
    pub(super) fn command(&self, arguments: &str) -> Result<(RunAs, String), Trouble> {
        let at = self.ready().map_err(|_| Trouble::Lost("the connection was lost".into()))?.at;
        let script = format!(
            "cd {} 2>/dev/null\n{} {arguments} --config {}",
            quote(at.dir.as_str()),
            quote(at.binary.as_str()),
            quote(at.config.as_str())
        );
        Ok((at.run_as, script))
    }
}
