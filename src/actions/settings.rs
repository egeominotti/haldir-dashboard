//! The few settings of `haldir.toml` that decide what an action means.

use serde::Deserialize;

use super::target::Target;
use crate::source::file::Digest;

pub struct Settings {
    pub text: String,
    pub shadow: bool,
    pub sentinel: bool,
    parsed: Parsed,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Parsed {
    mode: Option<String>,
    shadow_mode: Option<bool>,
    trusted_proxies: Vec<String>,
    sentinel: Sentinel,
    http: Http,
    enforce: Enforce,
    observability: Observability,
}

#[derive(Deserialize)]
#[serde(default)]
struct Http {
    enabled: bool,
}

impl Default for Http {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Deserialize)]
#[serde(default)]
struct Observability {
    metrics_enabled: bool,
}

impl Default for Observability {
    fn default() -> Self {
        Self { metrics_enabled: true }
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Sentinel {
    enabled: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Enforce {
    webhook_url: Option<String>,
    cloudflare_list_id: Option<String>,
    crowdsec_lapi_url: Option<String>,
    firewall_backend: Option<String>,
    /// Haldir's default is to only print the rules.
    firewall_dry_run: Option<bool>,
    ebpf_enabled: bool,
    peer_urls: Vec<String>,
    alert_webhook_url: Option<String>,
    alert_webhook_url_env: Option<String>,
}

impl Settings {
    pub fn read(text: String) -> Result<Self, String> {
        let parsed: Parsed = toml::from_str(&text).map_err(|err| {
            // Only the line number: the message quotes the file.
            let line = err.span().and_then(|s| text.get(..s.start)).map(|t| t.matches('\n').count() + 1);
            line.map_or("This is not valid TOML.".to_owned(), |n| format!("Line {n} is not valid."))
        })?;
        let standalone = parsed.mode.as_deref().unwrap_or("standalone") == "standalone";
        let shadow = parsed.shadow_mode.unwrap_or(!standalone);
        Ok(Self { shadow, sentinel: parsed.sentinel.enabled, text, parsed })
    }

    /// A file with a mistake, read only to be replaced. Nothing is known about it.
    pub fn broken(text: String) -> Self {
        Self { shadow: false, sentinel: true, text, parsed: Parsed::default() }
    }

    pub fn digest(&self) -> Digest {
        Digest::of(&self.text)
    }

    pub fn proxies(&self) -> Vec<Target> {
        self.parsed.trusted_proxies.iter().filter_map(|p| Target::parse(p).ok()).collect()
    }

    /// Without its counters nobody can tell whether Haldir took a reload.
    pub fn is_counting(&self) -> bool {
        self.parsed.observability.metrics_enabled
    }

    /// Its admin address belongs to its web part. Without that a Haldir that runs looks like one that
    /// does not.
    pub fn is_seen(&self) -> Result<(), String> {
        if self.parsed.http.enabled {
            return Ok(());
        }
        Err("With `http.enabled` off nobody can tell from here whether Haldir runs, so do this on the node itself.".into())
    }

    /// Where Haldir sends its alerts is set.
    pub fn has_alerts(&self) -> bool {
        self.parsed.enforce.alert_webhook_url.is_some() || self.parsed.enforce.alert_webhook_url_env.is_some()
    }

    /// What refuses a blocked address on the whole server, not only on its sites.
    pub fn walls(&self) -> Vec<String> {
        self.destinations().into_iter().filter(|d| d.contains("firewall") || d.contains("kernel")).collect()
    }

    /// Places that keep a block when Haldir lifts its own.
    pub fn keepers(&self) -> Vec<String> {
        self.destinations().into_iter().filter(|d| d != "a webhook" && !d.contains("mesh peer")).collect()
    }

    /// Where a block goes besides Haldir itself.
    pub fn destinations(&self) -> Vec<String> {
        let e = &self.parsed.enforce;
        let firewall =
            e.firewall_backend.as_deref().filter(|b| *b != "none" && e.firewall_dry_run == Some(false));
        let mut out = Vec::new();
        out.extend(firewall.map(|name| format!("the {name} firewall")));
        out.extend(e.ebpf_enabled.then(|| "the kernel filter (XDP)".to_owned()));
        out.extend(e.cloudflare_list_id.as_ref().map(|_| "Cloudflare".to_owned()));
        out.extend(e.crowdsec_lapi_url.as_ref().map(|_| "CrowdSec".to_owned()));
        out.extend(e.webhook_url.as_ref().map(|_| "a webhook".to_owned()));
        match e.peer_urls.len() {
            0 => {}
            1 => out.push("1 mesh peer".into()),
            n => out.push(format!("{n} mesh peers")),
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Settings {
        Settings::read(text.into()).unwrap()
    }

    #[test]
    fn haldir_observes_by_default_unless_standalone() {
        assert!(!read("").shadow && read("mode = \"inline\"").shadow);
        assert!(!read("mode = \"inline\"\nshadow_mode = false").shadow);
    }

    #[test]
    fn a_haldir_without_its_web_part_cannot_be_seen() {
        assert!(read("").is_seen().is_ok() && read("[http]\nlisten_addr = \"a\"").is_seen().is_ok());
        assert!(read("[http]\nenabled = false").is_seen().is_err());
    }

    #[test]
    fn a_dry_firewall_is_not_a_destination() {
        assert!(read("[enforce]\nfirewall_backend = \"nftables\"").destinations().is_empty());
        let on = "[enforce]\nfirewall_backend = \"nftables\"\nfirewall_dry_run = false\npeer_urls = [\"https://a.example\"]";
        assert_eq!(read(on).destinations(), ["the nftables firewall", "1 mesh peer"]);
    }

    #[test]
    fn errors_do_not_quote_the_file() {
        let why = Settings::read("a = 1\ntoken = \"hidden\n".into()).err().unwrap();
        assert_eq!(why, "Line 2 is not valid.");
    }
}
