//! Turns what a Haldir node prints into model types. Everything here is attacker-influenced text.

use std::net::IpAddr;
use std::sync::Arc;

use serde::Deserialize;

use crate::model::{Ban, Layer, ThreatEvent, Verdict};

const MAX_TEXT: usize = 512;

/// Fields of an `audit.jsonl` line used here. Unknown fields are ignored on purpose:
/// later Haldir versions add some.
#[derive(Deserialize)]
struct AuditLine<'a> {
    #[serde(borrow)]
    timestamp: std::borrow::Cow<'a, str>,
    event_kind: Option<String>,
    event: Option<String>,
    client_ip: Option<String>,
    actor: Option<String>,
    workload: Option<String>,
    session_fp: Option<String>,
    actor_class: Option<String>,
    offense_count: Option<u32>,
    canary_kind: Option<String>,
    canary_id: Option<String>,
    action_kind: Option<String>,
    decision: Option<String>,
    reason: Option<String>,
    path: Option<String>,
    route: Option<String>,
    waf_kind: Option<String>,
    waf_mode: Option<String>,
    service: Option<String>,
    detail: Option<String>,
    signal: Option<String>,
    #[serde(default)]
    shadow_mode: bool,
}

/// Parses one log line. Returns `None` for lines that do not describe a threat, including
/// `enforcement_audit_only`, which repeats an event already logged.
pub fn audit_line(node: &str, line: &str) -> Option<ThreatEvent> {
    let l: AuditLine<'_> = serde_json::from_str(line).ok()?;
    let ts = rfc3339_ms(&l.timestamp)?;
    let (verdict, layer, kind) = match (l.event_kind.as_deref(), l.event.as_deref()) {
        (Some("security_audit"), _) => security_audit(&l)?,
        (_, Some("waf_detection")) => {
            let verdict = match l.waf_mode.as_deref() {
                Some("block") => Verdict::Dropped,
                Some("detect") => Verdict::Seen,
                _ => Verdict::Trapped,
            };
            (verdict, Layer::Waf, l.waf_kind.as_deref().unwrap_or("waf_detection"))
        }
        (_, Some("internal_api_decoy" | "wp_users_decoy")) => {
            (Verdict::Trapped, Layer::ApiDecoy, l.event.as_deref()?)
        }
        (_, Some("ssh_lateral_movement")) => {
            (Verdict::Trapped, Layer::Ssh, l.signal.as_deref().unwrap_or("lateral_movement"))
        }
        (_, Some("decoy_service_interaction")) => {
            (Verdict::Trapped, Layer::DecoyService, l.service.as_deref().unwrap_or("decoy_service"))
        }
        (_, Some("response_dlp_triggered")) => (Verdict::Dropped, Layer::Waf, "response_leak"),
        _ => return None,
    };
    let verdict = if l.shadow_mode && verdict.is_threat() { Verdict::Seen } else { verdict };
    // Lateral movement names its actor instead of its address; it is usually an address too.
    let ip = l
        .client_ip
        .as_deref()
        .or(l.actor.as_deref())
        .and_then(|raw| raw.parse::<IpAddr>().ok())
        .map(|ip| Arc::<str>::from(ip.to_canonical().to_string()));
    let actor = ip.clone().or_else(|| {
        let other = l.workload.as_deref().or(l.actor.as_deref()).or(l.session_fp.as_deref())?;
        Some(Arc::from(clean(other, 128)))
    });
    Some(ThreatEvent {
        id: 0,
        ts,
        node: Arc::from(node),
        verdict,
        actor: actor.unwrap_or_else(|| Arc::from("unknown")),
        ip,
        class: Arc::from(clean(l.actor_class.as_deref().unwrap_or("unknown"), 32)),
        layer,
        kind: Arc::from(clean(kind, 64)),
        path: l
            .path
            .as_deref()
            .or(l.route.as_deref())
            .or(l.detail.as_deref())
            .map(|p| Arc::from(clean(p, MAX_TEXT))),
        offense: l.offense_count,
        canary: l.canary_id.as_deref().map(|c| Arc::from(clean(c, 32))),
    })
}

fn security_audit<'a>(l: &'a AuditLine<'_>) -> Option<(Verdict, Layer, &'a str)> {
    let decision = l.decision.as_deref().unwrap_or("");
    let raw = l.reason.as_deref().unwrap_or("");
    let allowed = decision == "allowlisted" || raw.starts_with("allowlisted_");
    let reason = raw.trim_start_matches("allowlisted_").trim_start_matches("shadow_");
    let action = l.action_kind.as_deref().unwrap_or("");
    let verdict = if allowed {
        Verdict::Allowed
    } else if action.starts_with("drop")
        || action.starts_with("revoke")
        || action.starts_with("isolate")
        || matches!(decision, "deny_blocked" | "revoke_and_block")
    {
        Verdict::Dropped
    } else {
        Verdict::Trapped
    };
    let (prefix, rest) = reason.split_once(':').unwrap_or((reason, ""));
    let named = if rest.is_empty() { prefix } else { rest };
    let has = |needle: &str| reason.contains(needle);
    // Same precedence as Haldir's own correlator.
    let (layer, kind) = if has("tetragon") || has("kernel") || has("kprobe") {
        (Layer::Kernel, named)
    } else if prefix.starts_with("peer_") || decision.starts_with("peer_") {
        (Layer::Peer, prefix)
    } else if prefix == "operator_ban_cidr" {
        (Layer::Operator, prefix)
    } else {
        match prefix {
            "decoy_service" => (Layer::DecoyService, named),
            "internal_api" => (Layer::ApiDecoy, named),
            "edge_sentinel" => (Layer::Sentinel, "behaviour"),
            "exploit_trap" => (Layer::Exploit, named),
            "zero_rule_waf" | "waf_detection" | "waf_alert" => {
                (Layer::Waf, rest.split(':').next().filter(|k| !k.is_empty()).unwrap_or(prefix))
            }
            "response_dlp" => (Layer::Waf, "response_leak"),
            _ if has("lateral_movement") || has("ssh") || has("shell_command") => (Layer::Ssh, named),
            _ if l.canary_kind.as_deref() == Some("ssh_pub_key") => (Layer::Ssh, "ssh_pub_key"),
            _ => (Layer::Canary, l.canary_kind.as_deref().unwrap_or(named)),
        }
    };
    (!kind.is_empty()).then_some((verdict, layer, kind))
}

/// Keeps what a person can read. Control characters could drive a terminal, and direction or
/// zero-width marks could make one address look like another.
pub fn clean(text: &str, max: usize) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
    };
    let mut out: String = text.chars().filter(|c| !hidden(*c)).take(max).collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

/// `2026-12-24T13:20:48.062139Z` to milliseconds. Haldir always logs UTC in this shape.
pub fn rfc3339_ms(text: &str) -> Option<u64> {
    let body = text.strip_suffix('Z')?;
    let (date, time) = body.split_once('T')?;
    let mut d = date.split('-').map(str::parse::<i64>);
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let (hms, frac) = time.split_once('.').unwrap_or((time, ""));
    let mut t = hms.split(':').map(str::parse::<i64>);
    let (h, min, s) = (t.next()?.ok()?, t.next()?.ok()?, t.next()?.ok()?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || h > 23 || min > 59 || s > 60 {
        return None;
    }
    let ms = format!("{:0<3}", frac.get(..frac.len().min(3))?).parse::<i64>().ok()?;
    // Days from civil date (Howard Hinnant).
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    u64::try_from(((days * 24 + h) * 60 + min) * 60_000 + s * 1000 + ms).ok()
}

/// The few metrics the interface needs. Absent counters stay `None`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub allowed_total: Option<u64>,
    pub landlock: Option<bool>,
    pub dead_letters: Option<u64>,
    /// Pages of the maze served to trapped visitors. Haldir counts them without saying to whom.
    pub maze_pages: Option<u64>,
    pub reloads: Option<u64>,
    pub reloads_refused: Option<u64>,
}

pub fn metrics(text: &str) -> Metrics {
    let mut m = Metrics::default();
    for line in text.lines().filter(|l| !l.starts_with('#')) {
        let Some((name, value)) = line.rsplit_once(' ') else {
            continue;
        };
        let Ok(value) = value.parse::<f64>() else {
            continue;
        };
        if !value.is_finite() || value < 0.0 {
            continue;
        }
        let count = value as u64;
        if name.starts_with("haldir_check_decisions_total{") && name.contains("decision=\"allow\"") {
            *m.allowed_total.get_or_insert(0) += count;
        } else if name == "haldir_landlock_enforced" {
            m.landlock = Some(value > 0.0);
        } else if name == "haldir_config_reloads_total" {
            m.reloads = Some(count);
        } else if name == "haldir_config_reload_failed_total" {
            m.reloads_refused = Some(count);
        } else if name.starts_with("haldir_tarpit_sink_steps_total") {
            *m.maze_pages.get_or_insert(0) += count;
        } else if name.starts_with("haldir_outbox_dead_letter_total") {
            *m.dead_letters.get_or_insert(0) += count;
        }
    }
    m
}

/// Reads `GET /_haldir/admin/bans`, which `haldir bans list --json` prints in the same shape.
pub fn bans(node: &str, text: &str) -> Result<Vec<Ban>, serde_json::Error> {
    #[derive(Deserialize)]
    struct Body {
        bans: Vec<Entry>,
    }
    #[derive(Deserialize)]
    struct Entry {
        kind: String,
        target: String,
        verdict: String,
        expires_at_ms: u64,
    }
    let node: Arc<str> = Arc::from(node);
    let body: Body = serde_json::from_str(text)?;
    let ban = |e: Entry| {
        // `192.0.2.1 (session:6e68a3aa)`
        let (target, session) = match e.target.split_once(" (session:") {
            Some((ip, rest)) if e.kind == "session" => (ip, Some(clean(rest.trim_end_matches(')'), 32))),
            _ => (&*e.target, None),
        };
        Ban {
            node: Arc::clone(&node),
            kind: clean(&e.kind, 32),
            target: clean(target, 256),
            session,
            verdict: if e.verdict == "tarpit" { Verdict::Trapped } else { Verdict::Dropped },
            expires: (e.expires_at_ms > 0).then_some(e.expires_at_ms),
        }
    };
    Ok(body.bans.into_iter().map(ban).collect())
}
