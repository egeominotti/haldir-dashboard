//! Two ways an action goes wrong. They must never be told as one: after a lost connection the
//! action may well have happened.

use std::time::Duration;

use super::act::{LIMIT, Ran};
use super::remote::{Ready, Remote};
use super::shell::{RunAs, quote};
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
        // From the first failure: one try alone can take long.
        let mut end: Option<tokio::time::Instant> = None;
        loop {
            match $try {
                Err(Trouble::Lost(_))
                    if tokio::time::Instant::now()
                        < *end.get_or_insert_with(|| tokio::time::Instant::now() + AWAY) =>
                {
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
    /// The open connection. Whoever waits for it makes it come back sooner.
    pub(super) fn open(&self) -> Result<Ready, Trouble> {
        self.ready().map_err(|_| {
            self.hurry();
            Trouble::Lost("the connection was lost".into())
        })
    }

    /// Whether the node answers now, or as soon as its connection is back. Nothing changes. Asked as
    /// the login itself: one that may not use `sudo` can still do what Haldir does.
    pub async fn answers(&self) -> bool {
        let asked = again!(self.script(&RunAs::Myself, ":", LIMIT).await);
        !matches!(asked, Err(Trouble::Lost(_)))
    }

    /// Runs a script once.
    pub async fn script(&self, run_as: &RunAs, script: &str, limit: Duration) -> Result<Ran, Trouble> {
        const END: &str = "#haldir-dashboard-ended";
        let lost = || Trouble::Lost("the connection was lost".into());
        let ready = self.open()?;
        let whole = format!("(\n{script}\n)\nended=$?\necho\necho \"{END} $ended\"");
        let output = ready.shell.run(run_as, &whole, limit).await.map_err(Trouble::Lost)?;
        if !output.started {
            let reason = clean(output.reason(), 200);
            return Err(match run_as {
                _ if output.lost => lost(),
                RunAs::Sudo(user) => format!("sudo to `{}` was refused: {reason}", user.as_str()).into(),
                _ => reason.into(),
            });
        }
        let (text, code) = output.text.rsplit_once(END).ok_or_else(lost)?;
        let code = code.trim().parse().map_err(|_| lost())?;
        Ok(Ran { code, text: text.trim_end_matches('\n').to_owned(), error: output.error })
    }

    /// `haldir <arguments>` as the user that runs Haldir.
    pub(super) fn command(&self, arguments: &str) -> Result<(RunAs, String), Trouble> {
        let at = self.open()?.at;
        let config = quote(at.config.as_str());
        Ok(at.as_service(at.haldir(&format!("{arguments} --config {config}"))))
    }
}
