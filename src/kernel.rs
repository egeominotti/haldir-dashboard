//! What the kernel reports through Tetragon, as Haldir writes it in its database:
//! `kernel_canary_tripped (rule=R hook=H binary=B pid=P uid=U target=T)`. Repetitions are one line
//! that begins with `repeated=9 window_secs=60 last:`.

use crate::parse::clean;

/// Read by the kernel while a normal program starts, too. Not a sign of anything by itself.
pub const IN_MEMORY: &str = "kernel_memory";

/// Policies that end nothing, as Haldir calls them. It gives their reports the state of the server,
/// which can be blocked for something else.
const ONLY_REPORT: [&str; 5] = [
    "haldir-kernel-deception",
    "haldir-anti-rce",
    "haldir-anti-privesc",
    "haldir-planted-canaries",
    "haldir-canary-monitor",
];

/// Policies that end what they see, whatever the mode of Haldir is.
const END: [&str; 3] = ["haldir-canary-sigkill", "haldir-anti-rce-enforce", "haldir-anti-privesc-enforce"];

pub struct Trip {
    pub kind: &'static str,
    /// `php-fpm8.4 → /usr/bin/dash`
    pub what: Option<String>,
    pub rule: Option<String>,
    pub times: u32,
    /// What became of it, when the policy tells: it was ended, or only seen.
    pub ended: Option<bool>,
}

impl Trip {
    /// Whether the kernel ended the program. `kills` are the policies that do so by the file of the node,
    /// and `hit` says that Haldir took it for more than a report. 0.3.6 does not say which policy it was:
    /// then nobody can tell, and "seen only" asks a person to look.
    pub fn stopped(&self, hit: bool, kills: &[String]) -> bool {
        let of_its_own = |rule: &str| !END.contains(&rule) && kills.iter().any(|name| name == rule);
        self.ended == Some(true) || hit && self.rule.as_deref().is_some_and(of_its_own)
    }
}

pub fn trip(reason: &str) -> Trip {
    let inside = reason.split_once('(').map_or("", |(_, rest)| rest.trim_end_matches(')'));
    // Haldir takes the signs that structure this text out of every value.
    let value = |name: &str| {
        let found = inside.split(' ').find_map(|word| word.strip_prefix(name)?.strip_prefix('='));
        found.filter(|v| !v.is_empty())
    };
    let kind = match call(value("hook").unwrap_or_default()) {
        "security_bprm_check" | "sys_execve" | "sys_execveat" => "kernel_exec",
        "security_file_open" | "security_file_permission" => "kernel_file",
        "sys_memfd_create" => IN_MEMORY,
        "sys_ptrace" => "kernel_ptrace",
        "sys_setuid" => "kernel_root",
        "tcp_connect" => "kernel_connect",
        _ => "kernel_trip",
    };
    let program = value("binary").filter(|b| *b != "unknown").map(|b| b.rsplit('/').next().unwrap_or(b));
    let what = match (program, value("target")) {
        (Some(program), Some(target)) => Some(format!("{program} → {target}")),
        (one, other) => one.or(other).map(str::to_owned),
    };
    Trip {
        kind,
        what: what.map(|w| clean(&w, 256)),
        ended: match value("rule") {
            Some(rule) if ONLY_REPORT.contains(&rule) => Some(false),
            // These end everything else.
            Some(rule) if END.contains(&rule) => Some(kind != IN_MEMORY),
            _ => None,
        },
        rule: value("rule").map(|r| clean(r, 64)),
        times: value("repeated").and_then(|n| n.parse().ok()).unwrap_or(1).max(1),
    }
}

/// Tetragon says a system call as the kernel does, after the processor: `__x64_sys_ptrace`.
fn call(hook: &str) -> &str {
    let plain = hook.strip_prefix("__").and_then(|rest| rest.split_once('_')).map(|(_, call)| call);
    plain.filter(|call| call.starts_with("sys_")).unwrap_or(hook)
}

/// A server without containers is the workload `host/<its name>`.
pub fn place(workload: &str) -> Option<String> {
    let name = workload
        .trim_start_matches("pod:")
        .rsplit_once("host/")
        .filter(|(before, _)| before.is_empty() || before.ends_with('/'))?;
    (!name.1.is_empty() && !name.1.contains('/')).then(|| format!("inside {}", clean(name.1, 100)))
}

/// The name that the events of a workload have, out of the one in the list of bans:
/// `<cluster>/<namespace>/<pod>`.
pub fn workload(target: &str) -> String {
    place(target).unwrap_or_else(|| {
        let mut parts = target.rsplitn(3, '/');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(pod), Some(namespace), Some(_)) => clean(&format!("pod:{namespace}/{pod}"), 128),
            _ => clean(target, 128),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_of_the_kernel_is_readable() {
        let one = trip(
            "kernel_canary_tripped (rule=haldir-anti-rce hook=security_bprm_check binary=/usr/sbin/php-fpm8.4 pid=12 uid=0 target=/usr/bin/dash)",
        );
        assert_eq!((one.kind, one.times, one.ended), ("kernel_exec", 1, Some(false)));
        assert_eq!(one.what.as_deref(), Some("php-fpm8.4 → /usr/bin/dash"));
        assert_eq!(one.rule.as_deref(), Some("haldir-anti-rce"));
        let many = trip(
            "kernel_canary_tripped (repeated=9 window_secs=60 last: rule=r hook=__x64_sys_setuid binary=unknown pid=1)",
        );
        assert_eq!((many.kind, many.times, many.what), ("kernel_root", 9, None));
        for (hook, kind) in [
            ("__x64_sys_memfd_create", IN_MEMORY),
            ("__arm64_sys_ptrace", "kernel_ptrace"),
            ("sys_execve", "kernel_exec"),
            ("__x64_sys_openat", "kernel_trip"),
            ("__sys_x", "kernel_trip"),
        ] {
            assert_eq!(
                trip(&format!("kernel_canary_tripped (rule=r hook={hook} pid=1)")).kind,
                kind,
                "{hook}"
            );
        }
        let bare = trip("kernel_canary_tripped");
        assert_eq!((bare.kind, bare.times, bare.what, bare.rule), ("kernel_trip", 1, None, None));
    }

    #[test]
    fn a_plain_server_has_a_plain_name() {
        assert_eq!(place("pod:host/web-1").as_deref(), Some("inside web-1"));
        assert_eq!(place("unknown/host/web-1").as_deref(), Some("inside web-1"));
        assert_eq!((place("pod:shop/web-1"), place("192.0.2.1"), place("pod:myhost/a")), (None, None, None));
        assert_eq!(workload("unknown/shop/web-1"), "pod:shop/web-1");
        assert_eq!(workload("unknown/host/web-1"), "inside web-1");
        assert_eq!(workload("odd"), "odd");
    }
}
