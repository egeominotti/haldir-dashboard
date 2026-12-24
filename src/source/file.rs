//! Replaces `haldir.toml` in one step, after Haldir itself accepted the new one.

use std::fmt;
use std::hash::{DefaultHasher, Hash, Hasher};

use serde::{Deserialize, Serialize};

use super::remote::Ready;
use super::shell::{RunAs, quote};

/// Recognises a text the browser has seen before. Not a secret and not a signature: the node
/// compares the whole text again before replacing it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Digest(String);

impl Digest {
    pub fn of(text: &str) -> Self {
        let mut hasher = DefaultHasher::new();
        text.hash(&mut hasher);
        Self(format!("{:016x}", hasher.finish()))
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

pub(super) const CHANGED: i32 = 3;
pub(super) const REFUSED: i32 = 5;
/// Someone else is changing the file, or it took too long. Nothing was replaced.
pub(super) const BUSY: i32 = 6;
/// Seconds to wait for another change to end: longer than the longest one.
const PATIENCE: u32 = 25;
/// Seconds after which a script no longer replaces the file. Shorter than the dashboard waits.
const DEADLINE: u32 = 20;

/// `haldir` as the user that runs it, from the shell that manages it.
fn as_service(ready: &Ready) -> String {
    let binary = quote(ready.at.binary.as_str());
    match &ready.at.run_as {
        RunAs::Runuser(user) | RunAs::Sudo(user) if ready.at.run_as != ready.at.manage_as => {
            format!("runuser -u {} -- {binary}", user.as_str())
        }
        _ => binary,
    }
}

/// Finds the file and waits its turn: another dashboard may be changing it. The lock is a link to
/// the number of the process that holds it, so one left behind by a crash is recognised.
fn turn(ready: &Ready) -> String {
    format!(
        "f=$(readlink -f {config}) && [ -f \"$f\" ] || exit 4\n\
         l=\"$f.haldir-dashboard\"\n\
         n=0\n\
         until ln -s $$ \"$l\" 2>/dev/null; do\n\
           p=$(readlink \"$l\") || p=\n\
           if [ -n \"$p\" ] && ! kill -0 \"$p\" 2>/dev/null; then rm -f \"$l\"; continue; fi\n\
           n=$((n + 1)); [ $n -lt {PATIENCE} ] || exit {BUSY}\n\
           sleep 1\n\
         done\n\
         t=\n\
         trap '[ -z \"$t\" ] || rm -f \"$t\"; rm -f \"$l\"' EXIT\n\
         trap 'exit {BUSY}' HUP INT TERM PIPE\n\
         start=$(date +%s)\n\
         umask 077\n",
        config = quote(ready.at.config.as_str()),
    )
}

/// Writes `text` next to the file with a name nobody can guess, then moves it in place. The copy
/// keeps owner and permissions. Too late means that the dashboard already gave up on this.
fn put(text: &str, was: &str) -> String {
    format!(
        "printf %s {text} | cmp -s - \"$t\" || exit 4\n\
         sync \"$t\" 2>/dev/null\n\
         printf %s {was} | cmp -s - \"$f\" || exit {CHANGED}\n\
         [ $(($(date +%s) - start)) -lt {DEADLINE} ] || exit {BUSY}\n\
         mv -f \"$t\" \"$f\" || exit 4\n\
         t=\n",
        text = quote(text),
        was = quote(was),
    )
}

fn copy(text: &str) -> String {
    format!(
        "t=$(mktemp \"$f.XXXXXX\") && cp -p \"$f\" \"$t\" && printf %s {} > \"$t\" || exit 4\n",
        quote(text)
    )
}

/// Prints the path of the backup.
pub(super) fn replace(ready: &Ready, old: &str, new: &str) -> String {
    format!(
        "{turn}printf %s {old} | cmp -s - \"$f\" || exit {CHANGED}\n\
         {copy}cd {dir} 2>/dev/null\n\
         {haldir} validate-config --config \"$t\" >/dev/null || exit {REFUSED}\n\
         b=\"$f.$(date -u +%Y%m%d-%H%M%S).bak\"\n\
         cp -p \"$f\" \"$b\" || exit 4\n\
         {put}printf %s \"$b\"",
        turn = turn(ready),
        copy = copy(new),
        put = put(new, old),
        dir = quote(ready.at.dir.as_str()),
        haldir = as_service(ready),
        old = quote(old),
    )
}

/// Puts `old` back, only over what the dashboard wrote. Safe to run twice.
pub(super) fn restore(ready: &Ready, old: &str, new: &str) -> String {
    format!(
        "{turn}printf %s {old} | cmp -s - \"$f\" && exit 0\n\
         printf %s {new} | cmp -s - \"$f\" || exit {CHANGED}\n\
         {copy}{put}",
        turn = turn(ready),
        copy = copy(old),
        put = put(old, new),
        old = quote(old),
        new = quote(new),
    )
}

/// The file once nobody is writing it any more.
pub(super) fn settled(ready: &Ready) -> String {
    format!("{}cat \"$f\" && printf '#'", turn(ready))
}
