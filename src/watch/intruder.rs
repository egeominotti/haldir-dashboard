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
    let mut what = match event.path.as_deref().filter(|_| inside) {
        Some(programs) => format!("{what} ({programs})"),
        None => what.to_owned(),
    };
    let mut who = event.actor.to_string();
    if let Some(name) = event.actor.strip_prefix("pod:").filter(|_| inside).map(application) {
        what.push_str(&format!(" in the container {name}"));
        who = name;
    }
    Some(Sign { at: event.ts, who, what, inside })
}

/// `shop/web` out of `shop/web-b47cb96fc-6dmhc`. Every release and every restart gives a container
/// another name, and what is normal there would be news each time.
fn application(pod: &str) -> String {
    // The letters that Kubernetes makes these parts of.
    let made = |part: &str, of: &[u8]| part.bytes().all(|b| of.contains(&b));
    let last = |part: &str| part.len() == 5 && made(part, b"bcdfghjklmnpqrstvwxz2456789");
    let Some((name, own)) = pod.rsplit_once('-').filter(|(_, own)| last(own)) else {
        return pod.to_owned();
    };
    let release = |part: &str| (7..=10).contains(&part.len()) && made(part, b"456789bcdf");
    let when = |part: &str| part.len() >= 8 && made(part, b"0123456789");
    match name.rsplit_once('-').filter(|(_, part)| release(part) || when(part)) {
        Some((name, _)) => name.to_owned(),
        // `proxy-https` is a name that somebody chose. To tell twice is better than not at all.
        None if own.bytes().any(|b| b.is_ascii_digit()) => name.to_owned(),
        None => pod.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_container_keeps_its_name_when_it_is_made_again() {
        for (pod, name) in [
            ("shop/web-b47cb96fc-6dmhc", "shop/web"),
            ("shop/web-api-855ccb8496-vvtvv", "shop/web-api"),
            ("kube-system/tetragon-2r4bc", "kube-system/tetragon"),
            ("shop/backup-29712345-x7k2p", "shop/backup"),
            ("shop/db-0", "shop/db-0"),
            ("shop/my-nginx", "shop/my-nginx"),
            ("shop/web-front-1", "shop/web-front-1"),
            ("shop/proxy-https", "shop/proxy-https"),
            ("shop/data-mssql", "shop/data-mssql"),
            ("shop/web-7d9f8c6b54-bcdfg", "shop/web"),
        ] {
            assert_eq!(application(pod), name, "{pod}");
        }
    }

    #[test]
    fn a_sign_from_a_container_says_which_one() {
        let of = |actor: &str| {
            let step = r#"{"timestamp_ms":1,"decision":"serve_decoy","containment":"pass_through","canary_kind":null,"reason":"kernel_canary_tripped (rule=haldir-anti-rce hook=security_bprm_check binary=/usr/bin/node pid=1 uid=0 target=/bin/sh)"}"#;
            let text =
                format!(r#"{{"timelines":[{{"actor":"{actor}","actor_class":null,"steps":[{step}]}}]}}"#);
            sign(&crate::parse::report("n", &text)[0]).unwrap()
        };
        let one = of("pod:shop/web-b47cb96fc-6dmhc");
        assert_eq!(one.who, "shop/web");
        assert_eq!(
            one.what,
            "a program of a site start another one (node → /bin/sh) in the container shop/web"
        );
        assert_eq!(one, of("pod:shop/web-b47cb96fc-4fdcj"), "the same application, made again");
        assert_eq!(of("pod:host/web-1").what, "a program of a site start another one (node → /bin/sh)");
    }
}
