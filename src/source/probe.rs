//! Reads what rarely changes about Haldir on a node: version, mode, addresses, service.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use serde::Deserialize;

use super::discover::Installation;
use super::failure::Failure;
use super::shell::{Output, RunAs, Shell, quote};
use crate::config::NodeConfig;
use crate::model::{Disk, now_ms};
use crate::parse;

pub(super) const LIMIT: Duration = Duration::from_secs(20);
pub const SERVICE: &str = "haldir";
const DEFAULT_ADMIN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9090);
/// Between the parts of the output. Long enough not to appear in a configuration by chance.
const PART: &str = "#haldir-dashboard-part";
/// Finds where the audit log is, for the disk it is on.
const LOG_PATH: &str = r#"s/^[[:space:]]*audit_jsonl_path[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub version: Option<String>,
    pub supported: bool,
    /// `None` when the file has a mistake where this is.
    pub mode: Option<String>,
    pub shadow: Option<bool>,
    pub admin: SocketAddr,
    /// `None` when Haldir does not write an audit log.
    pub audit: Option<String>,
    pub peer_urls: Vec<String>,
    /// Networks Haldir never stops.
    pub allowlist: Vec<String>,
    /// Tetragon policies that end programs. Empty when the file does not name them.
    pub kills: Vec<String>,
    pub service_since: Option<u64>,
    /// Another number for each time Haldir started: when that was, or its process.
    pub run: Option<u64>,
    /// The same only for the same process on the same server.
    pub same: Option<String>,
    pub dead_letters: Option<u64>,
    /// Seconds between its clock and the one here, and the same only when they are far apart.
    pub clock: Option<i64>,
    pub clock_ahead: Option<i64>,
    /// Where the file has a mistake: Haldir goes on with what it had, and could not start again.
    pub broken: Option<String>,
    /// The file changed and Haldir works with what it had.
    pub unread: bool,
    /// Room left where the audit log is.
    pub disk: Option<Disk>,
    /// Times systemd started it again by itself, since it was last started by hand.
    pub restarts: Option<u32>,
}

/// Clocks this close are the same.
const SAME_CLOCK: i64 = 60;

/// Reads the facts as the user that runs Haldir.
pub async fn facts(shell: &Shell, at: &Installation, node: &NodeConfig) -> Result<Facts, Failure> {
    let host = node.host.as_str();
    let (config, binary) = (quote(at.config.as_str()), quote(at.binary.as_str()));
    // Which Haldir it is comes first. If it starts again meanwhile, it is another one the next time; with
    // the new one and the old file it would seem not to have read a change that it started with.
    let script = format!(
        "cd {} 2>/dev/null\n\
         TZ=UTC LC_ALL=C systemctl show {} -p ActiveState -p ActiveEnterTimestamp -p NRestarts 2>/dev/null\n\
         pid=$(pgrep -o -f -- {} 2>/dev/null)\n\
         echo \"pid=$pid\"\n\
         echo \"began=$(sed 's/.*) //' \"/proc/$pid/stat\" 2>/dev/null | cut -d ' ' -f 20)\"\n\
         echo \"boot=$(cat /proc/sys/kernel/random/boot_id 2>/dev/null)\"\n\
         echo \"name=$(uname -n)\"\n\
         echo; echo '{PART}'\ncat {config} || exit\n\
         echo; echo '{PART}'\n{binary} --version\n\
         echo; echo '{PART}'\n{binary} status --json --config {config}\n\
         echo; echo '{PART}'\n\
         date +now=%s\n\
         log=$(sed -n '{LOG_PATH}' {config})\n\
         [ -z \"$log\" ] || echo \"disk=$(LC_ALL=C df -Pk \"$log\" 2>/dev/null | tail -n 1)\"",
        quote(at.dir.as_str()),
        quote(at.unit.as_str()),
        quote(&process(at.config.as_str())),
    );
    let output = shell.run(&at.run_as, &script, LIMIT).await;
    let output = output.map_err(|why| Failure::passing(format!("`{host}` did not answer: {why}.")))?;
    if output.lost {
        return Err(Failure::passing(format!("`{host}` did not answer: the connection was lost.")));
    }
    if !output.started {
        return Err(not_allowed(&output, at, host));
    }
    let mut parts = output.text.split(PART);
    let (service, toml) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    let (Some(version), Some(status), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Failure::person(format!(
            "The configuration of Haldir on `{host}` cannot be read: {}.",
            parse::clean(output.reason(), 200)
        )));
    };
    // Its lines are counted.
    let toml = toml.strip_prefix('\n').unwrap_or(toml);
    let File { config, admin, left_out, knows_mode } = read_config(toml);
    let status = serde_json::from_str::<Status>(status).ok();
    // Haldir knows more mistakes than can be seen from here, such as a setting with a wrong name.
    let refused = status.is_none().then(|| output.error.split_once("configuration error")).flatten();
    let line = refused
        .and_then(|(_, why)| why.split_once(" at line ")?.1.split([',', '\n', ' ']).next()?.parse().ok());
    let is_sure = knows_mode
        && !line.and_then(|line: usize| toml.lines().nth(line.checked_sub(1)?)).is_some_and(says_mode);
    let line = line.or(left_out.first().copied());
    let broken = match (line, refused) {
        (Some(line), _) => Some(format!("line {line}")),
        (None, Some(_)) => Some("a line that Haldir does not accept".to_owned()),
        (None, None) => None,
    };
    let version = version.trim().strip_prefix("haldir ").map(|v| parse::clean(v.trim(), 32));
    let shadow = config.shadow_mode.unwrap_or(config.mode != "standalone");
    let service_since = service_since(service);
    let clock = clock(rest, now_ms());
    let pid = service.lines().find_map(|l| l.strip_prefix("pid=")?.parse().ok());
    Ok(Facts {
        supported: version.as_deref().is_some_and(|v| v.starts_with("0.3.")),
        version,
        mode: is_sure.then(|| parse::clean(&config.mode, 32)),
        shadow: is_sure.then_some(shadow),
        admin,
        audit: config.observability.audit_jsonl_path.map(|path| {
            let base = at.dir.as_str().trim_end_matches('/');
            if path.starts_with('/') { path } else { format!("{base}/{path}") }
        }),
        peer_urls: config.enforce.peer_urls,
        allowlist: config.allowlist_cidrs.iter().map(|net| parse::clean(net, 64)).collect(),
        kills: config.tetragon.sigkill_policies.iter().map(|name| parse::clean(name, 64)).collect(),
        service_since,
        run: service_since.or(pid),
        same: identity(service),
        clock,
        clock_ahead: clock.filter(|ahead| ahead.abs() > SAME_CLOCK),
        dead_letters: status.map(|s| s.outbox_dead_letter),
        broken,
        unread: false,
        disk: rest.lines().find_map(|l| disk(l.strip_prefix("disk=")?)),
        restarts: service.lines().find_map(|l| l.strip_prefix("NRestarts=")?.parse().ok()),
    })
}

fn not_allowed(output: &Output, at: &Installation, host: &str) -> Failure {
    let reason = parse::clean(output.reason(), 200);
    match &at.run_as {
        RunAs::Sudo(user) => Failure::person(format!(
            "Reading Haldir's files on `{host}` needs the user `{user}`, and sudo said: {reason}. Log in as root, \
             or run `sudo visudo` there and add `{login} ALL=({user}) NOPASSWD: ALL`.",
            user = user.as_str(),
            login = at.login
        )),
        RunAs::Runuser(user) => {
            Failure::person(format!("`runuser -u {}` does not work on `{host}`: {reason}.", user.as_str()))
        }
        RunAs::Myself => Failure::person(format!("Commands do not run on `{host}`: {reason}.")),
    }
}

/// Only what the dashboard needs: the rest of the file is dropped at once.
#[derive(Deserialize)]
#[serde(default)]
struct HaldirToml {
    mode: String,
    shadow_mode: Option<bool>,
    allowlist_cidrs: Vec<String>,
    http: HttpPart,
    observability: ObservabilityPart,
    enforce: EnforcePart,
    tetragon: TetragonPart,
}

impl Default for HaldirToml {
    fn default() -> Self {
        Self {
            mode: "standalone".into(),
            shadow_mode: None,
            allowlist_cidrs: Vec::new(),
            http: HttpPart::default(),
            observability: ObservabilityPart::default(),
            enforce: EnforcePart::default(),
            tetragon: TetragonPart::default(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct HttpPart {
    admin_listen_addr: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct ObservabilityPart {
    audit_jsonl_path: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct EnforcePart {
    peer_urls: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct TetragonPart {
    sigkill_policies: Vec<String>,
}

#[derive(Deserialize)]
struct Status {
    outbox_dead_letter: u64,
}

struct File {
    config: HaldirToml,
    admin: SocketAddr,
    /// Lines with a mistake.
    left_out: Vec<usize>,
    /// Nothing that was not read may be what says the mode.
    knows_mode: bool,
}

/// Also when the line is only half written.
fn says_mode(line: &str) -> bool {
    let name = line.split('=').next().unwrap_or_default().trim();
    line.contains("mode")
        || !name.is_empty() && ["mode", "shadow_mode"].iter().any(|all| all.starts_with(name))
}

/// Reads what can be read. A file with a mistake must not hide the node: this is when somebody has to
/// get in and repair it.
fn read_config(text: &str) -> File {
    const MISTAKES: usize = 50;
    let mut lines: Vec<&str> = text.lines().collect();
    let mut left_out = Vec::new();
    let (mut config, mut whole) = (HaldirToml::default(), false);
    let is_header = |line: &str| line.trim_start().starts_with('[');
    for _ in 0..MISTAKES {
        let text = lines.join("\n");
        let at = match toml::from_str(&text) {
            Ok(good) => {
                (config, whole) = (good, true);
                break;
            }
            Err(err) => err.span().and_then(|s| text.get(..s.start)).map(|t| t.matches('\n').count()),
        };
        // Without this line the rest may still make sense.
        let Some((at, rest)) = at.and_then(|at| Some((at, lines.get_mut(at..)?))) else { break };
        let Some((line, below)) = rest.split_first_mut().filter(|(line, _)| !line.is_empty()) else { break };
        if is_header(line) {
            // What is below belongs to it, and would look like a part of what is above.
            below.iter_mut().take_while(|line| !is_header(line)).for_each(|line| *line = "");
        }
        *line = "";
        left_out.push(at + 1);
    }
    // It stands above the first part. The lines below a broken header were left out too.
    let mut above = text.lines().zip(&lines).take_while(|(_, now)| !is_header(now));
    let knows_mode = whole && !above.any(|(was, now)| was != *now && says_mode(was));
    if !whole && left_out.is_empty() {
        left_out.push(1);
    }
    let raw = config.http.admin_listen_addr.as_deref().unwrap_or_default();
    let mut admin = raw.trim().replace("localhost:", "127.0.0.1:").parse().unwrap_or(DEFAULT_ADMIN);
    if admin.ip().is_unspecified() {
        let v4 = admin.is_ipv4();
        admin.set_ip(if v4 { Ipv4Addr::LOCALHOST.into() } else { Ipv6Addr::LOCALHOST.into() });
    }
    File { config, admin, left_out, knows_mode }
}

/// How `pgrep` finds the Haldir that works with this file. What starts it again and again, an editor or
/// `haldir top` can have the same path in their command line.
fn process(config: &str) -> String {
    let mut path = String::with_capacity(config.len());
    for c in config.chars() {
        if r"\.^$*+?()[]{}|".contains(c) {
            path.push('\\');
        }
        path.push(c);
    }
    format!("^[^ ]*haldir[^ /]* (.* )?run (.*[ =])?{path}( |$)")
}

/// The last line of `df -Pk`: device, size, used, free, share, place. The first and the last can
/// have spaces in them.
fn disk(line: &str) -> Option<Disk> {
    const KB: u64 = 1024;
    let (before, _) = line.split_once("% ")?;
    let mut words = before.split_whitespace().rev().skip(1);
    let free = words.next()?.parse::<u64>().ok()? * KB;
    let size = words.nth(1)?.parse::<u64>().ok()? * KB;
    // A fiftieth of the disk, but neither too little to work with nor more than anybody needs.
    let little = (size / 50).clamp(100 << 20, 2 << 30);
    Some(Disk { free, low: free < little })
}

/// `ActiveEnterTimestamp=Thu 2026-12-24 13:20:43 UTC`, only while the service is active.
fn service_since(text: &str) -> Option<u64> {
    text.lines().find(|l| *l == "ActiveState=active")?;
    let value = text.lines().find_map(|l| l.strip_prefix("ActiveEnterTimestamp="))?;
    let mut words = value.split(' ').skip(1);
    parse::rfc3339_ms(&format!("{}T{}Z", words.next()?, words.next()?))
}

/// Containers of one server share its `boot_id` and can have the same name and the same numbers. When a
/// process began is told in hundredths of a second.
fn identity(text: &str) -> Option<String> {
    let of = |name: &str| {
        text.lines().find_map(|l| l.strip_prefix(name)).map(str::trim).filter(|value| !value.is_empty())
    };
    let mut hash = DefaultHasher::new();
    (of("boot=")?, of("name=")?, of("pid=")?, of("began=")?).hash(&mut hash);
    Some(format!("{:016x}", hash.finish()))
}

fn clock(text: &str, here: u64) -> Option<i64> {
    let there: i64 = text.lines().find_map(|l| l.strip_prefix("now="))?.trim().parse().ok()?;
    Some(there - i64::try_from(here / 1000).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haldir_defaults_are_applied() {
        let File { config, admin, left_out, .. } = read_config("mode = \"inline\"\n[waf]\nenabled = true\n");
        assert_eq!((config.mode.as_str(), config.shadow_mode, admin), ("inline", None, DEFAULT_ADMIN));
        assert!(left_out.is_empty());
        let admin =
            |addr: &str| read_config(&format!("[http]\nadmin_listen_addr = \"{addr}\"")).admin.to_string();
        assert_eq!(admin("0.0.0.0:9999"), "127.0.0.1:9999");
        assert_eq!(admin("[::]:9999"), "[::1]:9999");
        assert_eq!(admin("localhost:9999"), "127.0.0.1:9999");
        assert_eq!(admin("nonsense"), DEFAULT_ADMIN.to_string());
    }

    #[test]
    fn a_mistake_does_not_hide_the_rest_of_the_file() {
        let good = "mode = \"inline\"\n[http]\nadmin_listen_addr = \"127.0.0.1:9999\"\n[observability]\naudit_jsonl_path = \"/a\"\n";
        for (bad, line) in [
            (good.replace("[http]", "[http"), 2),
            (good.replace("[http]\n", "[http]\ntoken = \"open\n"), 3),
            (good.replace("[observability]", "[observability]\nx = = 1\ny ="), 5),
            (good.replace("\"inline\"", "7"), 1),
        ] {
            let File { config, admin, left_out, .. } = read_config(&bad);
            assert_eq!(left_out.first(), Some(&line), "{bad}");
            assert_eq!(config.observability.audit_jsonl_path.as_deref(), Some("/a"), "{bad}");
            assert!(admin.port() == 9999 || line == 2, "{bad}");
        }
        assert_eq!(read_config(&"x\n".repeat(200)).left_out.first(), Some(&1), "it gives up at some point");
        // A part whose name cannot be read is not the part above it.
        let File { config, left_out, knows_mode, .. } =
            read_config("[enforce]\n\n[waf\nmode = \"detect\"\npeer_urls = [\"x\"]\n[observability]\n");
        assert_eq!((config.mode.as_str(), left_out, knows_mode), ("standalone", vec![3], true));
        assert!(config.enforce.peer_urls.is_empty());
        let two =
            read_config("allowlist_cidrs = [\"10.0.0.0/8\"\nmode = \"inline\nshadow_mode = tru\n").left_out;
        assert!(two.contains(&2) && two.contains(&3), "{two:?}");
    }

    #[test]
    fn one_haldir_under_two_names_is_recognized() {
        let one = "ActiveState=active\npid=812\nbegan=5520\nboot=6f1c\nname=aurora\n";
        assert!(identity(one).is_some() && identity(one) == identity(&one.replace("active", "inactive")));
        for (was, is) in [("812", "813"), ("5520", "5521"), ("6f1c", "7a2d"), ("aurora", "borea")] {
            let other = one.replace(was, is);
            assert!(identity(&other).is_some() && identity(&other) != identity(one), "{other}");
        }
        // Not Linux, or no Haldir that runs.
        assert_eq!(identity(&one.replace("6f1c", "")), None);
        assert_eq!(identity(&one.replace("812", "")), None);
    }

    #[test]
    fn a_mode_that_was_not_read_is_not_made_up() {
        let good =
            "# ours\nmode = \"inline\"\nshadow_mode = true\nallowlist_cidrs = []\n[http]\nenabled = true\n";
        for (was, bad, knows) in [
            ("# ours", "[# ours", false),
            ("shadow_mode = true", "shadow_mo", false),
            ("mode = \"inline\"", "mode = inline", false),
            ("allowlist_cidrs = []", "allowlist_cidrs = [", true),
            ("[http]", "[http", true),
        ] {
            let read = read_config(&good.replacen(was, bad, 1));
            assert_eq!(read.knows_mode, knows, "{bad}");
            assert!(!knows || read.config.mode == "inline" && read.config.shadow_mode == Some(true), "{bad}");
        }
    }

    #[test]
    fn haldir_is_told_apart_from_who_only_names_its_file() {
        let of = |line: &str| {
            let pattern = process("/etc/h (1)/a.toml");
            let mut child = std::process::Command::new("grep")
                .args(["-qE", &pattern])
                .stdin(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            std::io::Write::write_all(child.stdin.as_mut().unwrap(), line.as_bytes()).unwrap();
            drop(child.stdin.take());
            child.wait().unwrap().success()
        };
        for yes in [
            "/usr/bin/haldir run --config ",
            "haldir run --quiet --config=",
            "/opt/haldir-0.3.8 --json run -c ",
        ] {
            assert!(of(&format!("{yes}/etc/h (1)/a.toml")), "{yes}");
        }
        for no in [
            "sh -c while :; do haldir run --config ",
            "haldir top --config ",
            "vi ",
            "haldir run --config /b",
        ] {
            assert!(!of(&format!("{no}/etc/h (1)/a.toml")), "{no}");
        }
        assert!(!of("haldir run --config /etc/h (1)/a.toml.old"));
    }

    #[test]
    fn a_disk_that_is_nearly_full_is_noticed() {
        let at = |line: &str| disk(line).map(|d| (d.free >> 20, d.low));
        assert_eq!(at("/dev/sda1 30298176 5000000 25165824 17% /"), Some((24_576, false)));
        assert_eq!(at("/dev/sda1 30298176 30000000 51200 100% /var/my log"), Some((50, true)));
        assert_eq!(at("map auto home 4000000000 1 3145728 99% /x"), Some((3072, false)), "3 GB are enough");
        assert_eq!((at(""), at("none")), (None, None));
    }

    #[test]
    fn a_stopped_service_has_no_start_time() {
        let text = "\nActiveState=active\nActiveEnterTimestamp=Thu 2026-12-24 13:20:43 UTC\n";
        assert_eq!(service_since(text), Some(1_798_118_443_000));
        assert_eq!(service_since(&text.replace("=active", "=failed")), None);
        assert_eq!(service_since(""), None);
    }

    #[test]
    fn a_wrong_clock_is_noticed() {
        let at = |now: &str| clock(&format!("ActiveState=active\nnow={now}\n"), 1_000_000_000);
        assert_eq!((at("1000030"), at("1010800"), at("996400")), (Some(30), Some(10_800), Some(-3_600)));
        assert_eq!((at("soon"), clock("", 5)), (None, None));
    }
}
