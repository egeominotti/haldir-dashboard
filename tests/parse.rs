#![allow(clippy::unwrap_used)]

use haldir_dashboard::model::{Layer, ThreatEvent, Verdict};
use haldir_dashboard::parse;

const AUDIT: &str = include_str!("fixtures/audit.jsonl");

fn events() -> Vec<ThreatEvent> {
    AUDIT.lines().filter_map(|l| parse::audit_line("n", l)).collect()
}

fn line_with(needle: &str) -> &'static str {
    AUDIT.lines().find(|l| l.contains(needle)).unwrap()
}

#[test]
fn a_real_log_gives_one_event_per_threat() {
    assert_eq!(AUDIT.lines().count(), 12);
    let got: Vec<_> =
        events().iter().map(|e| (e.actor.to_string(), e.layer, e.kind.to_string(), e.verdict)).collect();
    let want = [
        ("203.0.113.77", Layer::Exploit, "webshell_probe", Verdict::Trapped),
        ("203.0.113.140", Layer::Waf, "syntactic_sqli", Verdict::Trapped),
        ("203.0.113.141", Layer::Waf, "syntactic_xss", Verdict::Trapped),
        ("203.0.113.142", Layer::Exploit, "log4shell_jndi", Verdict::Trapped),
        ("198.51.100.23", Layer::Canary, "route", Verdict::Dropped),
        ("2001:db8:4c::9", Layer::ApiDecoy, "internal_api_decoy", Verdict::Trapped),
    ];
    assert_eq!(got, want.map(|(a, l, k, v)| (a.to_owned(), l, k.to_owned(), v)));
    assert_eq!(events()[1].path.as_deref(), Some("/search"));
    assert_eq!(events()[0].path, None, "v0.3.6 does not log a path here, so none is invented");
}

#[test]
fn observing_nodes_never_claim_to_stop_anything() {
    for needle in ["syntactic_sqli", "hard_canary_tripped"] {
        let line = line_with(needle).replace("\"shadow_mode\":false", "\"shadow_mode\":true");
        assert_eq!(parse::audit_line("n", &line).unwrap().verdict, Verdict::Seen);
    }
}

#[test]
fn allowlisted_traffic_is_not_a_threat() {
    let line = line_with("hard_canary_tripped").replace("deny_blocked", "allowlisted");
    let event = parse::audit_line("n", &line).unwrap();
    assert_eq!(event.verdict, Verdict::Allowed);
    assert!(!event.verdict.is_threat());
}

#[test]
fn other_event_shapes_are_read() {
    let base = r#"{"timestamp":"2026-12-24T13:20:48Z","event":"EVENT"}"#;
    let read = |event: &str| parse::audit_line("n", &base.replace("EVENT", event)).unwrap();
    let ssh = read(r#"ssh_lateral_movement","signal":"ssh_pivot","actor":"203.0.113.9"#);
    assert_eq!((ssh.layer, &*ssh.kind, ssh.ip.as_deref()), (Layer::Ssh, "ssh_pivot", Some("203.0.113.9")));
    let redis = read(
        r#"decoy_service_interaction","service":"redis","detail":"cmd:CONFIG","client_ip":"::ffff:203.0.113.9"#,
    );
    assert_eq!((redis.layer, &*redis.kind, &*redis.actor), (Layer::DecoyService, "redis", "203.0.113.9"));
    assert_eq!(redis.path.as_deref(), Some("cmd:CONFIG"));
    assert_eq!(read("response_dlp_triggered").verdict, Verdict::Dropped);
}

#[test]
fn hostile_text_stays_readable_and_harmless() {
    let path = r#"/\u001b[31m<img src=x onerror=alert(1)>\u202Egpj\u0000"#;
    let line = line_with("syntactic_sqli").replace("/search", path);
    let event = parse::audit_line("n", &line).unwrap();
    assert_eq!(event.path.as_deref(), Some("/[31m<img src=x onerror=alert(1)>gpj"));
    assert_eq!(parse::clean(&"a".repeat(600), 512).chars().count(), 513);
}

#[test]
fn half_lines_and_rubbish_are_ignored() {
    let whole = line_with("syntactic_sqli");
    for cut in [0, 1, whole.len() / 2, whole.len() - 1] {
        assert_eq!(parse::audit_line("n", &whole[..cut]), None);
    }
    assert_eq!(parse::audit_line("n", "null"), None);
    assert_eq!(parse::audit_line("n", &whole.replace("2026-12-24T", "2026-99-24T")), None);
}

#[test]
fn time_is_read_as_utc() {
    assert_eq!(parse::rfc3339_ms("2026-12-24T13:20:48.062139Z"), Some(1_798_118_448_062));
    assert_eq!(parse::rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse::rfc3339_ms("2028-02-29T00:00:00.5Z"), Some(1_835_395_200_500));
}

#[test]
fn missing_metrics_are_unknown_not_zero() {
    let standalone = parse::metrics(include_str!("fixtures/metrics.txt"));
    assert_eq!(standalone.allowed_total, None);
    assert_eq!(standalone.landlock, Some(false));
    let proxied = parse::metrics(
        "haldir_check_decisions_total{decision=\"allow\"} 2622\nhaldir_check_decisions_total{decision=\"tarpit\"} 4\n",
    );
    assert_eq!(proxied.allowed_total, Some(2622));
    let maze = "haldir_tarpit_sink_steps_total{mode=\"stealth\",stage=\"camo_echo\"} 7\nhaldir_tarpit_sink_steps_total{mode=\"stealth\",stage=\"progress\"} 1\n";
    assert_eq!(parse::metrics(maze).maze_pages, Some(8));
}

#[test]
fn bans_are_read() {
    let bans = parse::bans("n", include_str!("fixtures/bans.json")).unwrap();
    assert_eq!(bans.len(), 5);
    assert_eq!((bans[4].target.as_str(), bans[4].verdict), ("198.51.100.23", Verdict::Dropped));
    let forever = r#"{"bans":[{"kind":"cidr","target":"2001:db8::/64","verdict":"drop","expires_at_ms":0}]}"#;
    assert_eq!(parse::bans("n", forever).unwrap()[0].expires, None);
}

#[test]
fn a_blocked_session_is_found_by_its_address() {
    let text = r#"{"bans":[{"kind":"session","target":"2001:db8::9 (session:6e68a3aa)","verdict":"tarpit","expires_at_ms":5}]}"#;
    let ban = parse::bans("n", text).unwrap().remove(0);
    assert_eq!((ban.target.as_str(), ban.session.as_deref()), ("2001:db8::9", Some("6e68a3aa")));
}
