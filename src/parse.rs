//! Turns what a Haldir node prints into model types. Everything here is attacker-influenced text.

use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;

use serde::Deserialize;

use crate::kernel::{place, trip, workload};
use crate::model::{Ban, Layer, ThreatEvent, Verdict};

const MAX_TEXT: usize = 512;

/// Fields of an `audit.jsonl` line used here. Unknown fields are ignored on purpose:
/// later Haldir versions add some.
#[derive(Default, Deserialize)]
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
    waf_count: Option<u32>,
    waf_fingerprint: Option<String>,
    dlp_mode: Option<String>,
    leak_kind: Option<String>,
    method: Option<String>,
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
            (by_mode(l.waf_mode.as_deref()), Layer::Waf, l.waf_kind.as_deref().unwrap_or("waf_detection"))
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
        // Without a mode it is an older Haldir, which only knew how to stop the answer.
        (_, Some("response_dlp_triggered")) => {
            (by_mode(l.dlp_mode.as_deref().or(Some("block"))), Layer::Waf, "response_leak")
        }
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
        count: l.waf_count.unwrap_or(1).max(1),
        method: l.method.as_deref().map(|m| Arc::from(clean(m, 16))),
        clue: l.leak_kind.as_deref().or(l.waf_fingerprint.as_deref()).map(|c| Arc::from(clean(c, 64))),
    })
}

/// What `haldir report --format json` tells of single events.
pub fn report(node: &str, text: &str) -> Vec<ThreatEvent> {
    told(node, text, &[]).events
}

/// A report has the newest rows, up to a number that who asks for it chooses.
#[derive(Default)]
pub struct Report {
    pub events: Vec<ThreatEvent>,
    /// All of them, also those that are no threat.
    pub rows: usize,
    /// Time of the oldest row.
    pub start: Option<u64>,
}

/// `kills`: the policies that end programs, by the file of the node.
pub fn told(node: &str, text: &str, kills: &[String]) -> Report {
    #[derive(Deserialize)]
    struct Whole {
        timelines: Vec<Timeline>,
    }
    #[derive(Deserialize)]
    struct Timeline {
        actor: String,
        actor_class: Option<String>,
        steps: Vec<Told>,
    }
    #[derive(Deserialize)]
    struct Told {
        timestamp_ms: u64,
        decision: String,
        containment: String,
        canary_kind: Option<String>,
        reason: String,
        #[serde(default)]
        shadow_mode: bool,
    }
    let node: Arc<str> = Arc::from(node);
    let Ok(whole) = serde_json::from_str::<Whole>(text) else { return Report::default() };
    let mut report = Report::default();
    for Timeline { actor, actor_class, steps } in whole.timelines {
        // `sess:192.0.2.1:85142c` is a visitor told apart from others behind the same address.
        let session = actor.strip_prefix("sess:").and_then(|rest| rest.rsplit_once(':'));
        let address = session.map_or(actor.as_str(), |(address, _)| address);
        let ip = address.parse::<IpAddr>().ok().map(|ip| Arc::<str>::from(ip.to_canonical().to_string()));
        let server = place(&actor);
        let actor = ip.clone().unwrap_or_else(|| Arc::from(server.unwrap_or_else(|| clean(&actor, 128))));
        let class: Arc<str> = Arc::from(clean(actor_class.as_deref().unwrap_or("unknown"), 32));
        for told in steps {
            report.rows += 1;
            report.start = Some(report.start.map_or(told.timestamp_ms, |start| start.min(told.timestamp_ms)));
            let hit = told.decision == "deny_blocked" || told.reason.starts_with("shadow_kernel_canary");
            let line = AuditLine {
                decision: Some(told.decision),
                canary_kind: told.canary_kind,
                reason: Some(told.reason),
                ..AuditLine::default()
            };
            let Some((verdict, layer, kind)) = security_audit(&line) else { continue };
            let verdict = match (verdict, told.containment.as_str()) {
                (Verdict::Allowed, _) => continue,
                _ if told.shadow_mode => Verdict::Seen,
                (_, "blocked") => Verdict::Dropped,
                (_, "monitored" | "pass_through") => Verdict::Seen,
                _ => Verdict::Trapped,
            };
            let trip = (layer == Layer::Kernel).then(|| trip(line.reason.as_deref().unwrap_or_default()));
            let verdict = match &trip {
                Some(trip) if trip.stopped(hit, kills) => Verdict::Dropped,
                // "Blocked" is only what Haldir ordered: no part of it cuts off a container or a server.
                Some(_) => Verdict::Seen,
                None => verdict,
            };
            let (what, rule, times) = trip.map_or((None, None, 1), |t| (t.what, t.rule, t.times));
            report.events.push(ThreatEvent {
                id: 0,
                ts: told.timestamp_ms,
                node: Arc::clone(&node),
                verdict,
                ip: ip.clone(),
                actor: Arc::clone(&actor),
                class: Arc::clone(&class),
                layer,
                kind: Arc::from(clean(kind, 64)),
                path: what.map(Arc::from),
                offense: None,
                canary: None,
                // A person decided it: nobody was attacking at that moment.
                count: if layer == Layer::Operator { 0 } else { times },
                method: None,
                clue: rule.map(Arc::from),
            });
        }
    }
    report
}

/// How a part of Haldir with a mode of its own ends a request.
fn by_mode(mode: Option<&str>) -> Verdict {
    match mode {
        Some("block") => Verdict::Dropped,
        Some("detect") => Verdict::Seen,
        _ => Verdict::Trapped,
    }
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
    // After these an attacker chooses the words, such as the name of a key in the fake Redis.
    let outside = matches!(
        prefix,
        "decoy_service"
            | "internal_api"
            | "edge_sentinel"
            | "response_dlp"
            | "zero_rule_waf"
            | "waf_detection"
            | "waf_alert"
            | "exploit_trap"
    );
    // Same precedence as Haldir's own correlator.
    let (layer, kind) = if !outside && (has("tetragon") || has("kernel") || has("kprobe")) {
        (Layer::Kernel, trip(reason).kind)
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
            // `waf_alert:<product>:<category>:...`: the product is not what happened.
            "waf_alert" => (Layer::Waf, rest.split(':').nth(1).filter(|k| !k.is_empty()).unwrap_or(prefix)),
            "zero_rule_waf" | "waf_detection" => {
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
            // Soft hyphen, Arabic letter mark and tags.
            || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{E0000}'..='\u{E007F}')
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

/// The way back, in whole milliseconds.
pub fn rfc3339(ms: u64) -> String {
    let (days, rest) = ((ms / 86_400_000).cast_signed(), ms % 86_400_000);
    let z = days + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, min, s) = (rest / 3_600_000, rest / 60_000 % 60, rest / 1000 % 60);
    format!("{y:04}-{m:02}-{day:02}T{h:02}:{min:02}:{s:02}.{:03}Z", rest % 1000)
}

/// Web addresses can hold a password or be one: whoever has a webhook can write to it.
pub fn without_addresses(text: &str) -> String {
    let hide = |word: &str| match word.find("://") {
        Some(at) => {
            let start = word[..at].trim_end_matches(|c: char| c.is_ascii_alphanumeric()).len();
            let end =
                word[at + 3..].find(['/', '?', '#', ')', '`', '"', '\'']).map_or(word.len(), |i| at + 3 + i);
            let host = word[at + 3..end].rsplit('@').next().unwrap_or_default();
            format!("{}{host}", &word[..start])
        }
        None => word.to_owned(),
    };
    text.split(' ').map(hide).collect::<Vec<_>>().join(" ")
}

/// The few metrics the interface needs. Absent counters stay `None`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Metrics {
    pub allowed_total: Option<u64>,
    /// Answers of `no` to a proxy, sent to the tarpit or turned away.
    pub refused_total: Option<u64>,
    /// Counters that should stay at zero, by the name Haldir gives them.
    pub trouble: BTreeMap<&'static str, u64>,
    pub landlock: Option<bool>,
    pub dead_letters: Option<u64>,
    /// Pages of the maze served to trapped visitors. Haldir counts them without saying to whom.
    pub maze_pages: Option<u64>,
    pub reloads: Option<u64>,
    pub reloads_refused: Option<u64>,
    /// What Haldir heard from Tetragon.
    pub kernel: Option<u64>,
    pub trips: Option<u64>,
}

/// Work that Haldir gave up on: requests let through without a look, or things it could not do.
const TROUBLE: [&str; 13] = [
    "haldir_inline_fail_open_total",
    "haldir_inline_shed_total",
    "haldir_inline_shed_per_ip_total",
    "haldir_http_connections_shed_total",
    "haldir_http_connections_shed_per_ip_total",
    "haldir_tarpit_shed_total",
    "haldir_ssh_sessions_shed_total",
    "haldir_persist_dropped_total",
    "haldir_sentinel_events_dropped_total",
    "haldir_ingest_auth_failed_total",
    "haldir_peer_sync_revoked_rejected_total",
    "haldir_enforcer_deliveries_total",
    "haldir_enforcer_releases_total",
];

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
        let base = name.split('{').next().unwrap_or(name);
        // Deliveries count what went well too.
        let failed = !base.starts_with("haldir_enforcer_") || name.contains("status=\"error\"");
        if let Some(known) = TROUBLE.iter().find(|n| **n == base).filter(|_| count > 0 && failed) {
            *m.trouble.entry(known).or_insert(0) += count;
        }
        if name.starts_with("haldir_check_decisions_total{") && name.contains("decision=\"allow\"") {
            *m.allowed_total.get_or_insert(0) += count;
        } else if base == "haldir_check_decisions_total" {
            *m.refused_total.get_or_insert(0) += count;
        } else if name == "haldir_landlock_enforced" {
            m.landlock = Some(value > 0.0);
        } else if name == "haldir_config_reloads_total" {
            m.reloads = Some(count);
        } else if name == "haldir_config_reload_failed_total" {
            m.reloads_refused = Some(count);
        } else if name == "haldir_tetragon_trips_total" {
            m.trips = Some(count);
        } else if base == "haldir_tetragon_events_total" {
            *m.kernel.get_or_insert(0) += count;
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
        let inside = e.kind == "workload";
        Ban {
            node: Arc::clone(&node),
            kind: clean(&e.kind, 32),
            target: if inside { workload(target) } else { clean(target, 256) },
            session,
            verdict: match e.verdict.as_str() {
                // An order that Haldir passes to its webhook. Whether anybody follows it, it does not know.
                _ if inside => Verdict::Seen,
                "tarpit" => Verdict::Trapped,
                _ => Verdict::Dropped,
            },
            expires: (e.expires_at_ms > 0).then_some(e.expires_at_ms),
        }
    };
    Ok(body.bans.into_iter().map(ban).collect())
}
