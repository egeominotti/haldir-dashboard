//! Tells an intruder from the usual noise. Anybody finds a decoy page; a decoy key is only used by
//! somebody who looked for secrets, and what the kernel reports happens inside the server.

use crate::kernel::IN_MEMORY;
use crate::model::{Layer, ThreatEvent, Verdict};

/// One thing somebody did that is worth waking a person for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sign {
    pub at: u64,
    pub who: String,
    pub what: String,
    /// The kernel saw it happen inside the server.
    pub inside: bool,
}

pub fn sign(event: &ThreatEvent) -> Option<Sign> {
    let what = match (event.layer, &*event.kind) {
        _ if event.verdict == Verdict::Allowed => return None,
        (Layer::Canary, "aws_access_key") => "a decoy AWS key",
        (Layer::Canary, "api_key") => "a decoy API key",
        (Layer::Canary, "bearer_token") => "a decoy token",
        (Layer::Ssh, "ssh_pub_key") => "a decoy SSH key",
        // Many programs do that when they start, and then nobody stops them.
        (Layer::Kernel, IN_MEMORY) if event.verdict == Verdict::Seen => return None,
        (Layer::Kernel, "kernel_exec") => "a program of a site start another one",
        (Layer::Kernel, "kernel_file") => "a program open a guarded file",
        (Layer::Kernel, "kernel_ptrace") => "a program look into another one",
        (Layer::Kernel, "kernel_root") => "a program try to become root",
        (Layer::Kernel, "kernel_connect") => "a program of a site connect outside",
        (Layer::Kernel, IN_MEMORY) => "a program run code from memory",
        (Layer::Kernel, _) => "something its policies look for",
        _ => return None,
    };
    let inside = event.layer == Layer::Kernel;
    // One program can be normal here. Another one is news again.
    let what = match event.path.as_deref().filter(|_| inside) {
        Some(programs) => format!("{what} ({programs})"),
        None => what.to_owned(),
    };
    Some(Sign { at: event.ts, who: event.actor.to_string(), what, inside })
}
