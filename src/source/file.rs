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

/// Prints the path of the backup. The copy keeps owner and permissions, and lies next to the
/// original so that the last step cannot leave half a file.
pub(super) fn replace(ready: &Ready, old: &str, new: &str) -> String {
    format!(
        "f=$(readlink -f {config}) && [ -f \"$f\" ] || exit 4\n\
         t=\"$f.haldir-dashboard\"\n\
         trap 'rm -f \"$t\"' EXIT\n\
         umask 077\n\
         printf %s {old} | cmp -s - \"$f\" || exit {CHANGED}\n\
         cp -p \"$f\" \"$t\" && printf %s {new} > \"$t\" || exit 4\n\
         cd {dir} 2>/dev/null\n\
         {haldir} validate-config --config \"$t\" >/dev/null || exit {REFUSED}\n\
         b=\"$f.$(date -u +%Y%m%d-%H%M%S).bak\"\n\
         cp -p \"$f\" \"$b\" || exit 4\n\
         sync 2>/dev/null\n\
         printf %s {old} | cmp -s - \"$f\" || exit {CHANGED}\n\
         mv -f \"$t\" \"$f\" || exit 4\n\
         printf %s \"$b\"",
        config = quote(ready.at.config.as_str()),
        dir = quote(ready.at.dir.as_str()),
        haldir = as_service(ready),
        old = quote(old),
        new = quote(new),
    )
}

/// Puts the backup back, keeping the backup.
pub(super) fn restore(ready: &Ready, backup: &str) -> String {
    format!(
        "f=$(readlink -f {config}) || exit 4\n\
         t=\"$f.haldir-dashboard\"\n\
         trap 'rm -f \"$t\"' EXIT\n\
         cp -p {backup} \"$t\" && mv -f \"$t\" \"$f\"",
        config = quote(ready.at.config.as_str()),
        backup = quote(backup),
    )
}
