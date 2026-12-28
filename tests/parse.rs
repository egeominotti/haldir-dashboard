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
    // As a real Haldir writes it: the decision stays what the rule wanted.
    let line = line_with("hard_canary_tripped")
        .replace("hard_canary_tripped", "allowlisted_hard_canary")
        .replace("deny_blocked", "forward_upstream");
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
    let leak = read(r#"response_dlp_triggered","dlp_mode":"detect","leak_kind":"unix_passwd"#);
    assert_eq!((leak.verdict, leak.clue.as_deref()), (Verdict::Seen, Some("unix_passwd")), "it went out");
    let burst = read(
        r#"waf_detection","waf_mode":"detect","waf_kind":"syntactic_sqli","method":"POST","waf_count":24,"x":""#,
    );
    assert_eq!((burst.count, burst.method.as_deref()), (24, Some("POST")));
    let alert = read(
        r#"","event_kind":"security_audit","decision":"tarpit","reason":"waf_alert:coraza:sqli:942100:/a"#,
    );
    assert_eq!((alert.layer, &*alert.kind, alert.count), (Layer::Waf, "sqli", 1));
}

#[test]
fn the_database_tells_what_the_log_leaves_out() {
    let step = |ts: u64, decision: &str, how: &str, reason: &str| {
        format!(
            r#"{{"timestamp_ms":{ts},"decision":"{decision}","containment":"{how}","canary_kind":null,"reason":"{reason}","shadow_mode":false}}"#
        )
    };
    let steps = [
        step(1, "deny_blocked", "blocked", "hard_canary_tripped"),
        step(2, "decoy_service", "tarpitted", "decoy_service:redis:info"),
        step(3, "deny_blocked", "blocked", "operator_ban_cidr:203.0.113.0/24"),
        step(4, "forward_upstream", "monitored", "allowlisted_hard_canary"),
    ];
    let text = format!(
        r#"{{"timelines":[{{"actor":"::ffff:203.0.113.9","actor_class":"ai_agent","steps":[{}]}}]}}"#,
        steps.join(",")
    );
    let got = parse::report("n", &text);
    let short: Vec<_> = got.iter().map(|e| (e.ts, e.layer, e.verdict, e.count)).collect();
    let want = [
        (1, Layer::Canary, Verdict::Dropped, 1),
        (2, Layer::DecoyService, Verdict::Trapped, 1),
        (3, Layer::Operator, Verdict::Dropped, 0),
    ];
    assert_eq!(short, want);
    assert_eq!((&*got[0].actor, &*got[0].class), ("203.0.113.9", "ai_agent"));
    assert!(parse::report("n", "rubbish").is_empty());

    let trip = "kernel_canary_tripped (repeated=3 window_secs=60 last: rule=haldir-anti-rce hook=security_bprm_check \
                binary=/usr/sbin/php-fpm8.4 pid=12 uid=0 target=/usr/bin/dash)";
    let text = format!(
        r#"{{"timelines":[{{"actor":"pod:host/web-1","actor_class":"unknown","steps":[{}]}}]}}"#,
        step(1, "serve_decoy", "pass_through", trip)
    );
    let [event] = &parse::report("n", &text)[..] else { panic!("one event") };
    assert_eq!((event.layer, event.verdict, event.count), (Layer::Kernel, Verdict::Seen, 3));
    assert_eq!((&*event.actor, &*event.kind), ("inside web-1", "kernel_exec"));
    assert_eq!(event.path.as_deref(), Some("php-fpm8.4 → /usr/bin/dash"));
    assert_eq!(event.clue.as_deref(), Some("haldir-anti-rce"));
    // The kernel ends a program also on a node that only observes.
    let stopped = text.replace("rule=haldir-anti-rce", "rule=haldir-anti-rce-enforce");
    let stopped = stopped.replace("\"shadow_mode\":false", "\"shadow_mode\":true");
    assert_eq!(parse::report("n", &stopped)[0].verdict, Verdict::Dropped);
    let started = stopped.replace("security_bprm_check", "__x64_sys_memfd_create");
    assert_eq!(parse::report("n", &started)[0].verdict, Verdict::Seen);

    // Haldir orders that a container that opens bait is cut off, but it does not do it itself.
    let bait = "kernel_canary_tripped (rule=haldir-canary-monitor hook=security_file_open binary=/bin/cat pid=9 uid=0 target=/srv/bait/key)";
    let opened = |actor: &str| {
        let steps = step(1, "deny_blocked", "blocked", bait);
        let text =
            format!(r#"{{"timelines":[{{"actor":"{actor}","actor_class":"unknown","steps":[{steps}]}}]}}"#);
        parse::report("n", &text)[0].verdict
    };
    assert_eq!((opened("pod:shop/web-1"), opened("pod:host/web-1")), (Verdict::Seen, Verdict::Seen));

    // The file of the node says which other policies end programs. A mere report of one is no hit.
    let by = |actor: &str, rule: &str, hook: &str, decision: &str, kills: &[&str]| {
        let reason =
            format!("kernel_canary_tripped (rule={rule} hook={hook} binary=/usr/bin/evil pid=9 uid=0)");
        let steps =
            step(1, decision, if decision == "deny_blocked" { "blocked" } else { "pass_through" }, &reason);
        let text =
            format!(r#"{{"timelines":[{{"actor":"{actor}","actor_class":"unknown","steps":[{steps}]}}]}}"#);
        let kills: Vec<String> = kills.iter().map(|k| (*k).to_owned()).collect();
        parse::told("n", &text, &kills).events[0].verdict
    };
    let (pod, exec, memory) = ("pod:shop/web-1", "security_bprm_check", "__x64_sys_memfd_create");
    assert_eq!(by(pod, "mine", exec, "deny_blocked", &["mine"]), Verdict::Dropped);
    assert_eq!(by(pod, "mine", memory, "deny_blocked", &["mine"]), Verdict::Dropped);
    assert_eq!(by(pod, "mine", exec, "deny_blocked", &["other"]), Verdict::Seen);
    assert_eq!(
        by(pod, "haldir-kernel-deception", exec, "deny_blocked", &["haldir-kernel-deception"]),
        Verdict::Dropped
    );
    assert_eq!(
        by(pod, "haldir-kernel-deception", exec, "serve_decoy", &["haldir-kernel-deception"]),
        Verdict::Seen
    );

    // Whatever an attacker writes in a request, it does not come from inside.
    let asked = "waf_detection:kernel_canary_tripped rule=haldir-anti-rce binary=/bin/sh";
    let text = format!(
        r#"{{"timelines":[{{"actor":"sess:203.0.113.9:00ff00ff00ff00ff","actor_class":"unknown","steps":[{}]}}]}}"#,
        step(1, "deny_blocked", "blocked", asked)
    );
    let [event] = &parse::report("n", &text)[..] else { panic!("one event") };
    assert_ne!(event.layer, Layer::Kernel);
    assert_eq!(&*event.actor, "203.0.113.9");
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
    assert_eq!((proxied.allowed_total, proxied.refused_total), (Some(2622), Some(4)));
    let trouble = parse::metrics(
        "haldir_enforcer_deliveries_total{enforcer=\"peer_sync\",status=\"error\"} 55\n\
         haldir_enforcer_deliveries_total{enforcer=\"local_ban\",status=\"ok\"} 18\n\
         haldir_inline_fail_open_total 0\n",
    );
    assert_eq!(trouble.trouble.into_iter().collect::<Vec<_>>(), [("haldir_enforcer_deliveries_total", 55)]);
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
    // Haldir only orders this, and its events call the container by another name.
    let order =
        r#"{"bans":[{"kind":"workload","target":"unknown/shop/web-1","verdict":"drop","expires_at_ms":9}]}"#;
    let order = parse::bans("n", order).unwrap().remove(0);
    assert_eq!((order.target.as_str(), order.verdict), ("pod:shop/web-1", Verdict::Seen));
}

#[test]
fn a_blocked_session_is_found_by_its_address() {
    let text = r#"{"bans":[{"kind":"session","target":"2001:db8::9 (session:6e68a3aa)","verdict":"tarpit","expires_at_ms":5}]}"#;
    let ban = parse::bans("n", text).unwrap().remove(0);
    assert_eq!((ban.target.as_str(), ban.session.as_deref()), ("2001:db8::9", Some("6e68a3aa")));
}

#[test]
fn dates_go_both_ways() {
    for text in [
        "1970-01-01T00:00:00.000Z",
        "2024-02-29T23:59:59.999Z",
        "2026-12-26T19:09:07.005Z",
        "2100-03-01T00:00:00.000Z",
    ] {
        assert_eq!(parse::rfc3339(parse::rfc3339_ms(text).unwrap()), text);
    }
}

#[test]
fn web_addresses_lose_their_secrets_in_any_text() {
    for (text, safe) in [
        ("webhook https://u:p@hooks.example/T1/secret returned 500", "webhook hooks.example returned 500"),
        ("error (http://hooks.example?key=secret) again", "error (hooks.example again"),
        ("“https://hooks.example/secret” was refused", "“hooks.example was refused"),
        ("è→https://hooks.example/secret", "è→hooks.example"),
        ("日本://", "日本"),
        ("://", ""),
        ("no address here", "no address here"),
    ] {
        assert_eq!(parse::without_addresses(text), safe);
    }
}
