//! Why a node cannot be watched, in one sentence with the command that helps.

use std::time::Duration;

use super::shell::quote;
use crate::parse::clean;

/// Problems a retry cannot solve are still retried, slowly, so that fixing them is enough.
const PERSON_RETRY: Duration = Duration::from_secs(60);
/// Slower than what tools like fail2ban count as an attack.
const LOGIN_RETRY: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub text: String,
    /// Set when somebody has to do something: how long to wait before looking again.
    pub person: Option<Duration>,
}

impl Failure {
    /// Expected to pass on its own.
    pub fn passing(text: impl Into<String>) -> Self {
        Self { text: text.into(), person: None }
    }

    pub fn person(text: impl Into<String>) -> Self {
        Self { text: text.into(), person: Some(PERSON_RETRY) }
    }

    fn login(text: String) -> Self {
        Self { text, person: Some(LOGIN_RETRY) }
    }
}

/// Reads what `ssh` said before it gave up. `ssh` is the command that reaches the node by hand, and
/// `open` tells whether the login had worked: then the end is not about the login, whatever the
/// server had written in its greeting.
pub fn from_ssh(said: &str, host: &str, ssh: &str, open: bool) -> Failure {
    if open {
        return Failure::passing(format!(
            "`{host}` cannot be reached: {}. Trying again.",
            ending(said, true)
        ));
    }
    let find = |needle: &str| said.lines().find_map(|l| l.split_once(needle).map(|(_, rest)| rest));
    let has = |needle: &str| said.contains(needle);
    if has("HOST IDENTIFICATION HAS CHANGED") {
        return changed_key(said, host, ssh);
    }
    if has("Host key verification failed") {
        return Failure::person(format!(
            "`{host}` is not a known host yet. Run `{ssh}` once and accept its key after checking it."
        ));
    }
    // With the ways to log in that are left. Without them it is a socket or a file that was denied.
    if has("Permission denied (") || has("Too many authentication failures") {
        // The server knows this key, yet the login failed: the private half could not be used.
        // A key that only the agent holds has a comment instead of a path.
        if let Some(key) = find("Server accepts key: ").and_then(key_path).filter(|k| k.starts_with('/')) {
            let key = clean(key, 256);
            return Failure::login(format!(
                "The key for `{host}` is locked by a passphrase. Run `ssh-add {}`.",
                plain_or_quoted(&key)
            ));
        }
        return Failure::login(format!(
            "`{host}` refused the login. Run `{ssh}` to see why; if it asks for a passphrase, run `ssh-add`."
        ));
    }
    let last = ending(said, false);
    let mistake = [
        "Bad configuration option",
        "bad configuration options",
        "Bad owner or permissions",
        "no argument after",
        "Too many recursive configuration includes",
    ]
    .iter()
    .any(|m| has(m));
    if mistake {
        return Failure::person(format!("ssh cannot use its configuration: {last}. Run `{ssh}` to check."));
    }
    Failure::passing(format!("`{host}` cannot be reached: {last}. Trying again."))
}

/// The line that says why, without the noise around it.
fn ending(said: &str, open: bool) -> String {
    const NOISE: [&str; 5] =
        ["debug", "Authenticated to", "Transferred:", "Bytes per second:", "stdio forwarding failed"];
    // Through a jump host the last line names nobody, and the reason came before it.
    let vague = |l: &str| l.contains("UNKNOWN port");
    let refused = |l: &str| l.contains("open failed: ");
    let reason =
        |l: &str| refused(l) || l.contains("connect to host ") || l.contains("Could not resolve hostname");
    let lines = || said.lines().rev().map(str::trim).filter(|l| !l.is_empty());
    let told = || lines().find(|l| !NOISE.iter().any(|n| l.starts_with(n)) && !vague(l) && !refused(l));
    let first = if open || !lines().any(vague) { None } else { lines().find(|l| reason(l)) };
    let line = first.or_else(told).map(|l| match l.split_once("open failed: ") {
        Some((_, why)) => {
            let why = why.trim_start_matches("connect failed: ");
            format!("the host in between says: {why}")
        }
        None => l.to_owned(),
    });
    line.map_or_else(|| "the connection ended".into(), |l| clean(l.trim_end_matches('.'), 200))
}

fn changed_key(said: &str, host: &str, ssh: &str) -> Failure {
    let find = |start: &str, end: &str| {
        said.lines().find_map(|l| l.trim().strip_prefix(start)?.split_once(end).map(|(name, _)| name))
    };
    let name = clean(find("Host key for ", " has changed").unwrap_or(host), 256);
    // `Offending ED25519 key in /home/me/.ssh/known_hosts:3`
    let file = said.lines().find_map(|l| {
        let (_, at) = l.trim().strip_prefix("Offending ")?.split_once(" key in ")?;
        at.rsplit_once(':').map(|(file, _)| clean(file, 1024))
    });
    let file = file.filter(|f| !f.ends_with("/.ssh/known_hosts"));
    let file = file.map(|f| format!(" -f {}", plain_or_quoted(&f))).unwrap_or_default();
    Failure::person(format!(
        "The host key of `{host}` changed, which can mean someone is in between. If you expected it, run \
         `ssh-keygen{file} -R {}` and then `{ssh}`.",
        plain_or_quoted(&name)
    ))
}

/// `/home/me/.ssh/id_ed25519 ED25519 SHA256:... agent` without what follows the path.
fn key_path(text: &str) -> Option<&str> {
    let (path, _) = text.split_once(" SHA256:")?;
    path.rsplit_once(' ').map(|(path, _)| path)
}

pub fn plain_or_quoted(text: &str) -> String {
    let plain = text.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-~@:".contains(&b));
    if plain { text.into() } else { quote(text) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(said: &str) -> Failure {
        from_ssh(said, "aurora", "ssh aurora", false)
    }

    #[test]
    fn a_changed_host_key_says_how_to_forget_the_old_one() {
        let said = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\n\
            Offending ED25519 key in /home/me/.ssh/known_hosts:3\n\
            Host key for [203.0.113.5]:2222 has changed and you have requested strict checking.\n\
            Host key verification failed.\n";
        let failure = read(said);
        assert!(failure.text.contains("`ssh-keygen -R '[203.0.113.5]:2222'`"), "{}", failure.text);
        assert!(failure.person.is_some());
        let elsewhere = read(&said.replace("/home/me/.ssh/", "/srv/my keys/"));
        assert!(elsewhere.text.contains("ssh-keygen -f '/srv/my keys/known_hosts' -R"));
    }

    #[test]
    fn a_locked_key_is_told_apart_from_a_refused_one() {
        let denied = "root@203.0.113.5: Permission denied (publickey).\n";
        let locked = format!(
            "debug1: Server accepts key: /home/me/.ssh/id_ed25519 ED25519 SHA256:abc explicit\n{denied}"
        );
        assert!(read(&locked).text.ends_with("Run `ssh-add /home/me/.ssh/id_ed25519`."));
        let agent = locked.replace("/home/me/.ssh/id_ed25519", "me@laptop");
        assert!(read(&agent).text.contains("refused the login"));
        assert!(read(denied).text.contains("refused the login"));
        assert!(read(denied).person.is_some_and(|wait| wait >= LOGIN_RETRY));
    }

    #[test]
    fn network_trouble_is_left_to_pass() {
        for said in [
            "ssh: connect to host 203.0.113.5 port 22: Operation timed out\ndebug1: x\n",
            "ssh: Could not resolve hostname aurora: nodename nor servname provided\r\n",
            "Connection closed by 203.0.113.5 port 22\n",
            // A route or a rule of this computer forbids it: nobody was asked to log in.
            "ssh: connect to host 203.0.113.5 port 22: Permission denied\r\n",
            "",
        ] {
            let failure = read(said);
            assert_eq!(failure.person, None);
            assert!(failure.text.ends_with(". Trying again."), "{}", failure.text);
            assert!(!failure.text.contains("debug1"));
        }
    }

    #[test]
    fn behind_a_jump_host_the_reason_is_still_told() {
        let end = "stdio forwarding failed\nConnection closed by UNKNOWN port 65535\n";
        for (said, reason) in [
            (
                "channel 0: open failed: connect failed: Connection refused\n",
                "between says: Connection refused",
            ),
            (
                "ssh: connect to host 203.0.113.7 port 22: Operation timed out\n",
                "port 22: Operation timed out",
            ),
            ("", "the connection ended"),
        ] {
            let failure = read(&format!("{said}{end}"));
            assert!(failure.text.contains(reason), "{}", failure.text);
            assert!(!failure.text.contains("UNKNOWN"), "{}", failure.text);
        }
    }

    #[test]
    fn a_lost_connection_is_not_a_refused_login() {
        let said = "Permission denied to all but friends of this server.\nAuthenticated to aurora.\n\
            channel 3: open failed: connect failed: Connection refused\n\
            Connection to 203.0.113.5 closed by remote host.\nTransferred: sent 1, received 2 bytes\n\
            Bytes per second: sent 107.0, received 118.7\n";
        let failure = from_ssh(said, "aurora", "ssh aurora", true);
        assert_eq!(
            failure.text,
            "`aurora` cannot be reached: Connection to 203.0.113.5 closed by remote host. Trying again."
        );
        assert_eq!(failure.person, None);
    }
}
