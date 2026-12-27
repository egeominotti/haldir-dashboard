//! Reads what rarely changes about Haldir on a node: version, mode, addresses, service.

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
    pub mode: String,
    pub shadow: bool,
    pub admin: SocketAddr,
    /// `None` when Haldir does not write an audit log.
    pub audit: Option<String>,
    pub peer_urls: Vec<String>,
    /// Networks Haldir never stops.
    pub allowlist: Vec<String>,
    pub service_since: Option<u64>,
    pub dead_letters: Option<u64>,
    /// Seconds between its clock and the one here, when they are far apart.
    pub clock_ahead: Option<i64>,
    /// Where the file has a mistake: Haldir goes on with what it had, and could not start again.
    pub broken: Option<String>,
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
    let script = format!(
        "cd {} 2>/dev/null\ncat {config} || exit\n\
         echo; echo '{PART}'\n{binary} --version\n\
         echo; echo '{PART}'\n{binary} status --json --config {config}\n\
         echo; echo '{PART}'\n\
         TZ=UTC LC_ALL=C systemctl show {} -p ActiveState -p ActiveEnterTimestamp -p NRestarts 2>/dev/null\n\
         date +now=%s\n\
         log=$(sed -n '{LOG_PATH}' {config})\n\
         [ -z \"$log\" ] || echo \"disk=$(LC_ALL=C df -Pk \"$log\" 2>/dev/null | tail -n 1)\"",
        quote(at.dir.as_str()),
        quote(at.unit.as_str()),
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
    let toml = parts.next().unwrap_or_default();
    let (Some(version), Some(status), Some(service)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(Failure::person(format!(
            "The configuration of Haldir on `{host}` cannot be read: {}.",
            parse::clean(output.reason(), 200)
        )));
    };
    let (config, admin, mistake) = read_config(toml);
    let status = serde_json::from_str::<Status>(status).ok();
    // Haldir knows more mistakes than can be seen from here, such as a setting with a wrong name.
    let refused = status.is_none().then(|| output.error.split_once("configuration error")).flatten();
    let line = refused
        .and_then(|(_, why)| why.split_once(" at line ")?.1.split([',', '\n', ' ']).next()?.parse().ok());
    let broken = match (line.or(mistake), refused) {
        (Some(line), _) => Some(format!("line {line}")),
        (None, Some(_)) => Some("a line that Haldir does not accept".to_owned()),
        (None, None) => None,
    };
    let version = version.trim().strip_prefix("haldir ").map(|v| parse::clean(v.trim(), 32));
    let shadow = config.shadow_mode.unwrap_or(config.mode != "standalone");
    Ok(Facts {
        supported: version.as_deref().is_some_and(|v| v.starts_with("0.3.")),
        version,
        mode: parse::clean(&config.mode, 32),
        shadow,
        admin,
        audit: config.observability.audit_jsonl_path.map(|path| {
            let base = at.dir.as_str().trim_end_matches('/');
            if path.starts_with('/') { path } else { format!("{base}/{path}") }
        }),
        peer_urls: config.enforce.peer_urls,
        allowlist: config.allowlist_cidrs.iter().map(|net| parse::clean(net, 64)).collect(),
        service_since: service_since(service),
        clock_ahead: clock_ahead(service, now_ms()),
        dead_letters: status.map(|s| s.outbox_dead_letter),
        broken,
        disk: service.lines().find_map(|l| disk(l.strip_prefix("disk=")?)),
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

#[derive(Deserialize)]
struct Status {
    outbox_dead_letter: u64,
}

/// Reads what can be read, and tells the line of the first mistake. A file with a mistake must not
/// hide the node: this is when somebody has to get in and repair it.
fn read_config(text: &str) -> (HaldirToml, SocketAddr, Option<usize>) {
    const MISTAKES: usize = 50;
    let mut lines: Vec<&str> = text.lines().collect();
    let mut first = None;
    let mut config = HaldirToml::default();
    for _ in 0..MISTAKES {
        let text = lines.join("\n");
        let at = match toml::from_str(&text) {
            Ok(good) => {
                config = good;
                break;
            }
            Err(err) => err.span().and_then(|s| text.get(..s.start)).map(|t| t.matches('\n').count()),
        };
        // Without this line the rest may still make sense.
        let Some(line) = at.and_then(|at| lines.get_mut(at)).filter(|line| !line.is_empty()) else {
            first = first.or(Some(1));
            break;
        };
        *line = "";
        first = first.or(at.map(|at| at + 1));
    }
    let raw = config.http.admin_listen_addr.as_deref().unwrap_or_default();
    let mut admin = raw.trim().replace("localhost:", "127.0.0.1:").parse().unwrap_or(DEFAULT_ADMIN);
    if admin.ip().is_unspecified() {
        let v4 = admin.is_ipv4();
        admin.set_ip(if v4 { Ipv4Addr::LOCALHOST.into() } else { Ipv6Addr::LOCALHOST.into() });
    }
    (config, admin, first)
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

fn clock_ahead(text: &str, here: u64) -> Option<i64> {
    let there: i64 = text.lines().find_map(|l| l.strip_prefix("now="))?.trim().parse().ok()?;
    let ahead = there - i64::try_from(here / 1000).ok()?;
    (ahead.abs() > SAME_CLOCK).then_some(ahead)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haldir_defaults_are_applied() {
        let (config, admin, mistake) = read_config("mode = \"inline\"\n[waf]\nenabled = true\n");
        assert_eq!((config.mode.as_str(), config.shadow_mode, admin), ("inline", None, DEFAULT_ADMIN));
        assert_eq!(mistake, None);
        let admin =
            |addr: &str| read_config(&format!("[http]\nadmin_listen_addr = \"{addr}\"")).1.to_string();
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
            let (config, admin, mistake) = read_config(&bad);
            assert_eq!(mistake, Some(line), "{bad}");
            assert_eq!(config.observability.audit_jsonl_path.as_deref(), Some("/a"), "{bad}");
            assert!(admin.port() == 9999 || line == 2, "{bad}");
        }
        assert_eq!(read_config(&"x\n".repeat(200)).2, Some(1), "it gives up at some point");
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
        let at = |now: &str| clock_ahead(&format!("ActiveState=active\nnow={now}\n"), 1_000_000_000);
        assert_eq!((at("1000030"), at("1010800"), at("996400")), (None, Some(10_800), Some(-3_600)));
        assert_eq!((at("soon"), clock_ahead("", 5)), (None, None));
    }
}
