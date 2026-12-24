//! Reads what rarely changes about Haldir on a node: version, mode, addresses, service.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use serde::Deserialize;

use super::discover::Installation;
use super::failure::Failure;
use super::shell::{Output, RunAs, Shell, quote};
use crate::config::NodeConfig;
use crate::parse;

pub(super) const LIMIT: Duration = Duration::from_secs(20);
pub const SERVICE: &str = "haldir";
const DEFAULT_ADMIN: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 9090);
/// Between the parts of the output. Long enough not to appear in a configuration by chance.
const PART: &str = "#haldir-dashboard-part";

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
}

/// Reads the facts as the user that runs Haldir.
pub async fn facts(shell: &Shell, at: &Installation, node: &NodeConfig) -> Result<Facts, Failure> {
    let host = node.host.as_str();
    let (config, binary) = (quote(at.config.as_str()), quote(at.binary.as_str()));
    let script = format!(
        "cd {} 2>/dev/null\ncat {config} || exit\n\
         echo; echo '{PART}'\n{binary} --version\n\
         echo; echo '{PART}'\n{binary} status --json --config {config}\n\
         echo; echo '{PART}'\n\
         TZ=UTC LC_ALL=C systemctl show {SERVICE} -p ActiveState -p ActiveEnterTimestamp 2>/dev/null",
        quote(at.dir.as_str()),
    );
    let output = shell.run(&at.run_as, &script, LIMIT).await;
    let output = output.map_err(|why| Failure::passing(format!("`{host}` did not answer: {why}.")))?;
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
    let (config, admin) = read_config(toml).map_err(|why| {
        Failure::person(format!("The configuration of Haldir on `{host}` cannot be used: {why}."))
    })?;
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
        dead_letters: serde_json::from_str::<Status>(status).ok().map(|s| s.outbox_dead_letter),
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

fn read_config(text: &str) -> Result<(HaldirToml, SocketAddr), String> {
    // The error of the parser quotes the file, which may hold something private.
    let config: HaldirToml = toml::from_str(text).map_err(|_| "it is not valid".to_owned())?;
    let Some(raw) = config.http.admin_listen_addr.as_deref() else {
        return Ok((config, DEFAULT_ADMIN));
    };
    let address = raw.trim().replace("localhost:", "127.0.0.1:").parse::<SocketAddr>();
    let mut admin = address.map_err(|_| format!("`{}` is not an address", parse::clean(raw, 64)))?;
    if admin.ip().is_unspecified() {
        let v4 = admin.is_ipv4();
        admin.set_ip(if v4 { Ipv4Addr::LOCALHOST.into() } else { Ipv6Addr::LOCALHOST.into() });
    }
    Ok((config, admin))
}

/// `ActiveEnterTimestamp=Thu 2026-12-24 13:20:43 UTC`, only while the service is active.
fn service_since(text: &str) -> Option<u64> {
    text.lines().find(|l| *l == "ActiveState=active")?;
    let value = text.lines().find_map(|l| l.strip_prefix("ActiveEnterTimestamp="))?;
    let mut words = value.split(' ').skip(1);
    parse::rfc3339_ms(&format!("{}T{}Z", words.next()?, words.next()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn haldir_defaults_are_applied() {
        let (config, admin) = read_config("mode = \"inline\"\n[waf]\nenabled = true\n").unwrap();
        assert_eq!((config.mode.as_str(), config.shadow_mode, admin), ("inline", None, DEFAULT_ADMIN));
        let admin = |addr: &str| read_config(&format!("[http]\nadmin_listen_addr = \"{addr}\"")).map(|c| c.1);
        assert_eq!(admin("0.0.0.0:9999").unwrap().to_string(), "127.0.0.1:9999");
        assert_eq!(admin("[::]:9999").unwrap().to_string(), "[::1]:9999");
        assert_eq!(admin("localhost:9999").unwrap().to_string(), "127.0.0.1:9999");
        assert!(admin("nonsense").is_err());
        assert!(!read_config("token = \"hidden").err().unwrap().contains("hidden"));
    }

    #[test]
    fn a_stopped_service_has_no_start_time() {
        let text = "\nActiveState=active\nActiveEnterTimestamp=Thu 2026-12-24 13:20:43 UTC\n";
        assert_eq!(service_since(text), Some(1_798_118_443_000));
        assert_eq!(service_since(&text.replace("=active", "=failed")), None);
        assert_eq!(service_since(""), None);
    }
}
