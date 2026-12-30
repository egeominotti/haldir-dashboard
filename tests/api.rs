#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use haldir_dashboard::actions::engine::Engine;
use haldir_dashboard::api::{App, Sources, router};
use haldir_dashboard::config;
use haldir_dashboard::model::{Ban, Layer, Link, ThreatEvent, Verdict, now_ms};
use haldir_dashboard::nodes::Nodes;
use haldir_dashboard::query::{self, Rank};
use haldir_dashboard::session::Session;
use haldir_dashboard::source::{SafeUri, Source, demo};
use haldir_dashboard::state::{Fleet, MAX_EVENTS};
use haldir_dashboard::trapped;
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;

const HOST: &str = "127.0.0.1:7420";

fn app() -> App {
    let fleet = Fleet::new(true);
    demo::fill(&fleet);
    let sources: HashMap<_, _> =
        demo::DemoNode::all().map(|(id, n)| (id.to_owned(), Arc::new(Source::Demo(n)))).collect();
    let session = Arc::new(Session::new(7420).unwrap());
    let engine = Arc::new(Engine::new(fleet.clone(), None));
    App { fleet, session, sources: Arc::new(Sources::new(sources)), engine, nodes: None }
}

/// The cookie and the token, as `cookie|token`.
fn cookie(app: &App) -> String {
    let link = app.session.link();
    let pass = app.session.redeem(link.split_once("#code=").unwrap().1).unwrap();
    format!("{}|{}", pass.cookie.split(';').next().unwrap(), pass.token)
}

async fn get(router: &Router, path: &str, cookie: &str) -> (StatusCode, Value) {
    let (cookie, token) = cookie.split_once('|').unwrap_or((cookie, ""));
    let request = Request::get(path).header("host", HOST).header("cookie", cookie);
    let request = request.header("x-haldir-token", token).body(Body::empty()).unwrap();
    read(router, request).await
}

async fn read(router: &Router, request: Request<Body>) -> (StatusCode, Value) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

async fn post(router: &Router, path: &str, cookie: &str, body: Value) -> (StatusCode, Value) {
    let (cookie, token) = cookie.split_once('|').unwrap_or((cookie, ""));
    let request = Request::post(path)
        .header("x-haldir-token", token)
        .header("host", HOST)
        .header("origin", format!("http://{HOST}"))
        .header("cookie", cookie)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    read(router, request).await
}

fn event(ts: u64, actor: &str) -> ThreatEvent {
    let actor: Arc<str> = Arc::from(actor);
    ThreatEvent {
        id: 0,
        ts,
        node: Arc::from("aurora"),
        verdict: Verdict::Trapped,
        ip: Some(Arc::clone(&actor)),
        actor,
        class: Arc::from("scanner"),
        layer: Layer::Waf,
        kind: Arc::from("syntactic_sqli"),
        path: None,
        offense: None,
        canary: None,
        count: 1,
        method: None,
        clue: None,
    }
}

#[tokio::test]
async fn only_the_printed_link_opens_the_dashboard() {
    let app = app();
    let router = router(app.clone());
    assert_eq!(get(&router, "/api/bans", "").await.0, StatusCode::UNAUTHORIZED);
    let code = app.session.link().split_once("#code=").unwrap().1.to_owned();
    let open = || {
        Request::post("/api/session")
            .header("host", HOST)
            .header("origin", format!("http://{HOST}"))
            .header("content-type", "application/json")
            .body(Body::from(json!({ "code": code }).to_string()))
            .unwrap()
    };
    let (status, body) = read(&router, open()).await;
    assert_eq!((status, body["token"].as_str().map(str::len)), (StatusCode::OK, Some(48)));
    assert_eq!(read(&router, open()).await.0, StatusCode::FORBIDDEN, "a code works once");
    assert_eq!(get(&router, "/api/bans", &cookie(&app)).await.0, StatusCode::OK);
}

#[tokio::test]
async fn other_sites_and_names_are_refused_even_with_the_cookie() {
    let app = app();
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let send = |method: &str, host: &str, origin: Option<&str>| {
        let mut r = Request::builder()
            .method(method)
            .uri("/api/bans")
            .header("host", host)
            .header("cookie", cookie.split('|').next().unwrap())
            .header("x-haldir-token", cookie.split('|').next_back().unwrap());
        if let Some(origin) = origin {
            r = r.header("origin", origin);
        }
        read(&router, r.body(Body::empty()).unwrap())
    };
    assert_eq!(send("GET", "evil.test", None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(send("GET", HOST, Some("https://evil.test")).await.0, StatusCode::FORBIDDEN);
    assert_eq!(send("GET", HOST, Some("http://127.0.0.1:9999")).await.0, StatusCode::FORBIDDEN);
    assert_eq!(send("POST", HOST, None).await.0, StatusCode::FORBIDDEN);
    assert_eq!(send("GET", HOST, Some("http://127.0.0.1:7420")).await.0, StatusCode::OK);
}

#[tokio::test]
async fn charts_agree_with_each_other() {
    let app = app();
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let to = now_ms();
    let from = to - 86_400_000;
    let (_, series) = get(&router, &format!("/api/series?from={from}&to={to}&buckets=96"), &cookie).await;
    let (_, flow) = get(&router, &format!("/api/flow?from={from}&to={to}"), &cookie).await;
    let sum = |v: &Value| v.as_array().unwrap().iter().map(|n| n.as_u64().unwrap()).sum::<u64>();
    let in_series: u64 = series["nodes"]
        .as_object()
        .unwrap()
        .values()
        .map(|n| sum(&n["trapped"]) + sum(&n["dropped"]) + sum(&n["seen"]))
        .sum();
    let in_flow: u64 = flow.as_array().unwrap().iter().map(|l| l["count"].as_u64().unwrap()).sum();
    assert!(in_flow > 1_000);
    assert_eq!(in_series, in_flow);
    assert_eq!(series["nodes"].as_object().unwrap().len(), 7);
    let silent = series["nodes"]["borea"]["covered"][1].as_u64().unwrap();
    assert!(silent < to, "a silent node is only covered until it was last seen");
}

#[tokio::test]
async fn attackers_are_ranked_and_timed_per_node() {
    let fleet = Fleet::new(false);
    let on = |ts: u64, actor: &str, node: &str| ThreatEvent { node: Arc::from(node), ..event(ts, actor) };
    fleet.push_events(vec![
        on(1_000, "203.0.113.1", "aurora"),
        on(1_050, "203.0.113.1", "delta"),
        on(1_100, "203.0.113.1", "aurora"),
        on(1_300, "203.0.113.1", "aurora"),
        on(2_000, "203.0.113.2", "aurora"),
    ]);
    let all = query::attackers(&fleet, 0, 9_000, None, Rank::Events, 10);
    assert_eq!((all.total, &*all.attackers[0].actor), (2, "203.0.113.1"));
    let gaps: Vec<u64> = all.attackers[0].gaps.iter().map(|g| g.0).collect();
    assert_eq!(gaps, [100, 200], "a visit to another node is not a pause");
    assert_eq!(all.attackers[0].median_gap_ms, Some(150));
    assert_eq!(all.attackers[0].nodes.get("aurora"), Some(&3));
    let recent = query::attackers(&fleet, 0, 9_000, None, Rank::Recent, 1);
    assert_eq!((recent.total, &*recent.attackers[0].actor), (2, "203.0.113.2"));
    assert_eq!(query::attackers(&fleet, 0, 9_000, Some("delta"), Rank::Nodes, 10).total, 1);
}

#[test]
fn the_trap_lists_only_who_is_inside_now() {
    let fleet = Fleet::new(false);
    for node in ["aurora", "delta"] {
        fleet.add_node(node);
        fleet.update_node(node, |n| n.link = Link::Live);
    }
    let soon = now_ms() + 60_000;
    let ban = |node: &str, target: &str, verdict, expires| Ban {
        node: Arc::from(node),
        session: None,
        kind: "ip".into(),
        target: target.into(),
        verdict,
        expires,
    };
    fleet.push_events(vec![
        event(1, "203.0.113.1"),
        ThreatEvent { verdict: Verdict::Dropped, layer: Layer::Canary, ..event(2, "203.0.113.1") },
        event(3, "203.0.113.2"),
    ]);
    fleet.set_bans(
        "aurora",
        vec![
            ban("aurora", "203.0.113.1", Verdict::Trapped, Some(soon)),
            ban("aurora", "203.0.113.2", Verdict::Dropped, Some(soon)),
            ban("aurora", "203.0.113.3", Verdict::Trapped, Some(1)),
            ban("aurora", "203.0.113.4", Verdict::Trapped, None),
        ],
    );
    fleet.set_bans("delta", vec![ban("delta", "203.0.113.1", Verdict::Trapped, Some(soon))]);
    let got = trapped::trapped(&fleet);
    let names: Vec<&str> = got.agents.iter().map(|a| a.actor.as_str()).collect();
    assert_eq!(names, ["203.0.113.1", "203.0.113.4"], "dropped and expired bans are not in the trap");
    assert_eq!(got.agents[0].places.len(), 2);
    assert_eq!(got.agents[0].caught.as_ref().map(|e| e.ts), Some(1), "a drop is not what trapped it");
    assert_eq!(got.agents[0].layers, [Layer::Canary, Layer::Waf]);
    assert!(got.agents[1].caught.is_none(), "caught before our history starts");
    fleet.update_node("delta", |n| n.link = Link::Stale);
    assert_eq!(trapped::trapped(&fleet).missing, [Arc::from("delta")]);
}

#[tokio::test]
async fn bad_questions_get_a_sentence() {
    let app = app();
    let (router, cookie) = (router(app.clone()), cookie(&app));
    for path in [
        "/api/series?from=0&to=10&buckets=0",
        "/api/series?from=0&to=10&buckets=9999",
        "/api/flow?from=10&to=10",
    ] {
        let (status, body) = get(&router, path, &cookie).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{path}");
        assert!(body["error"].as_str().unwrap().ends_with('.'));
    }
    assert_eq!(get(&router, "/api/nodes/nope/doctor", &cookie).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&router, "/api/nodes/borea/doctor", &cookie).await.0, StatusCode::BAD_GATEWAY);
}

#[tokio::test]
async fn paging_walks_every_event_once() {
    let app = app();
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let (mut seen, mut before) = (Vec::new(), String::new());
    loop {
        let (_, page) = get(&router, &format!("/api/events?limit=500{before}"), &cookie).await;
        let ids: Vec<u64> =
            page["events"].as_array().unwrap().iter().map(|e| e["id"].as_u64().unwrap()).collect();
        before = format!("&before={}", ids.last().unwrap());
        seen.extend(ids);
        if page["more"] == json!(false) {
            break;
        }
    }
    let total = seen.len();
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), total);
    assert_eq!(total, app.fleet.event_count());
}

#[test]
fn memory_is_bounded_and_keeps_the_newest() {
    let fleet = Fleet::new(false);
    fleet.add_node("aurora");
    fleet.load_history("aurora", Some(0), (0..60_000).map(|i| event(i, "203.0.113.1")).collect());
    let kept = fleet.event_count();
    assert!((MAX_EVENTS - MAX_EVENTS / 20..=MAX_EVENTS).contains(&kept), "{kept}");
    let snapshot = fleet.snapshot();
    assert_eq!(snapshot.events[0].ts, 59_999);
    let from = Some(60_000 - kept as u64);
    assert_eq!(snapshot.nodes[0].history_from, from, "dropped events are no longer covered");
}

#[test]
fn late_events_are_put_in_order() {
    let fleet = Fleet::new(false);
    fleet.add_node("aurora");
    for ts in [30, 10, 20] {
        fleet.push_events(vec![event(ts, "203.0.113.1")]);
    }
    let times: Vec<u64> = fleet.snapshot().events.iter().map(|e| e.ts).collect();
    assert_eq!(times, [30, 20, 10]);
}

#[test]
fn request_paths_cannot_escape_into_a_command() {
    let uri = SafeUri::parse("/a?q=1' OR 1=1;$(reboot)`x`\n|&\"\\").unwrap();
    assert_eq!(uri.as_str(), "/a?q=1%27%20OR%201=1%3B%24%28reboot%29%60x%60%0A%7C&%22%5C");
    assert!(SafeUri::parse("reboot").is_err());
    assert!(SafeUri::parse(&format!("/{}", "a".repeat(2048))).is_err());
}

#[tokio::test]
async fn a_demo_has_nothing_to_set_up() {
    let app = app();
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let (_, hosts) = get(&router, "/api/setup/hosts", &cookie).await;
    assert_eq!((&hosts["hosts"], hosts["configured"].as_array().unwrap().len()), (&json!([]), 7));
    let (status, body) = post(&router, "/api/setup/probe", &cookie, json!({ "host": "aurora" })).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body["error"].as_str().unwrap().contains("--demo"));
}

#[tokio::test]
async fn setup_refuses_bad_hosts_and_never_touches_a_file_it_cannot_read() {
    let home = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(home.path().join(".haldir")).unwrap();
    let mut app = app();
    let nodes = Nodes::open(home.path(), app.fleet.clone(), Arc::clone(&app.sources)).await.unwrap();
    app.nodes = Some(Arc::new(nodes));
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let add = |host: &str| post(&router, "/api/setup/nodes", &cookie, json!({ "hosts": [host] }));
    let toml = home.path().join(".haldir/dashboard.toml");
    for bad in ["-oProxyCommand=reboot", "a b", "$(reboot)", ""] {
        assert_eq!(add(bad).await.0, StatusCode::BAD_REQUEST);
        let probe = post(&router, "/api/setup/probe", &cookie, json!({ "host": bad })).await;
        assert_eq!(probe.0, StatusCode::BAD_REQUEST);
    }
    assert!(!toml.exists());
    std::fs::write(&toml, "[[nodes]\n").unwrap();
    let (status, body) = add("later").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], json!(config::load(&toml).unwrap_err()));
    assert_eq!(std::fs::read_to_string(&toml).unwrap(), "[[nodes]\n");
    // The page must not take it for an empty list.
    let (_, setup) = get(&router, "/api/setup/hosts", &cookie).await;
    assert_eq!((&setup["problem"], &setup["nodes"]), (&body["error"], &json!([])));
    std::fs::write(&toml, "[[nodes]]\nhost = \"aurora\"\n").unwrap();
    let (_, setup) = get(&router, "/api/setup/hosts", &cookie).await;
    assert_eq!((&setup["problem"], &setup["nodes"][0]["host"]), (&Value::Null, &json!("aurora")));
}

/// Without it a page could not tell a fleet where nothing happens from a program that hangs.
#[tokio::test]
async fn a_quiet_stream_still_gives_signs_of_life() {
    let app = app();
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let (cookie, token) = cookie.split_once('|').unwrap();
    let request = Request::get("/api/stream").header("host", HOST).header("cookie", cookie);
    let request = request.header("x-haldir-token", token).body(Body::empty()).unwrap();
    let mut body = router.oneshot(request).await.unwrap().into_body();
    let mut next = async || {
        let frame = tokio::time::timeout(Duration::from_secs(8), body.frame()).await.expect("silence");
        String::from_utf8(frame.unwrap().unwrap().into_data().unwrap().to_vec()).unwrap()
    };
    assert!(next().await.starts_with("event: snapshot\n"));
    assert!(next().await.starts_with("event: beat\n"));
    app.fleet.update_node("delta", |n| n.crashes = 1);
    app.fleet.publish_nodes();
    assert!(next().await.starts_with("event: nodes\n"));
}

#[tokio::test]
async fn a_cookie_seen_on_another_port_opens_nothing() {
    let app = app();
    let (router, pass) = (router(app.clone()), cookie(&app));
    let (cookie, token) = pass.split_once('|').unwrap();
    let status = async |path: &str, cookie: &str| {
        let request = Request::get(path).header("host", HOST).header("cookie", cookie).body(Body::empty());
        router.clone().oneshot(request.unwrap()).await.unwrap().status()
    };
    assert_eq!(status("/api/bans", cookie).await, StatusCode::UNAUTHORIZED);
    assert_eq!(status("/api/stream", cookie).await, StatusCode::UNAUTHORIZED);
    assert_eq!(status(&format!("/api/stream?token={token}"), "").await, StatusCode::UNAUTHORIZED);
    assert_eq!(status(&format!("/api/bans?token={token}"), cookie).await, StatusCode::UNAUTHORIZED);
    assert_eq!(status(&format!("/api/stream?token={token}"), cookie).await, StatusCode::OK);
}

#[tokio::test]
async fn the_form_changes_the_text_and_leaves_the_rest() {
    let app = app();
    let cookie = cookie(&app);
    let router = router(app);
    let (_, all) = get(&router, "/api/settings", &cookie).await;
    assert!(all.as_array().unwrap().iter().any(|s| s["name"] == "waf.rate_limit_rpm"));
    let (_, file) = get(&router, "/api/nodes/delta/config", &cookie).await;
    assert!(file["base"].is_string() && file["values"].is_object());

    let text = "# mine\n[waf]\nrate_limit_rpm = 60 # slow\n";
    let changes = json!({"waf.rate_limit_rpm": 90});
    let body = json!({"text": text, "changes": changes});
    let (status, new) = post(&router, "/api/config/edit", &cookie, body).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(new["text"], text.replace("60", "90"));
    assert_eq!(new["values"]["waf.rate_limit_rpm"], 90);
    // A file with a mistake comes back as it is, with the reason.
    let (_, broken) = post(&router, "/api/config/edit", &cookie, json!({"text": "[waf\n"})).await;
    assert!(broken["values"].is_null() && broken["problem"].is_string());
}

#[tokio::test]
async fn threats_are_exported_as_a_sheet_and_as_json() {
    let app = app();
    let cookie = cookie(&app);
    let router = router(app);
    let from = now_ms() - 3_600_000;
    let (pass, token) = cookie.split_once('|').unwrap();
    let ask = |format: &str| {
        Request::get(format!("/api/events/export?format={format}&from={from}&verdict=trapped"))
            .header("host", HOST)
            .header("cookie", pass)
            .header("x-haldir-token", token)
            .body(Body::empty())
            .unwrap()
    };
    let response = router.clone().oneshot(ask("csv")).await.unwrap();
    assert!(response.headers()["content-type"].to_str().unwrap().starts_with("text/csv"));
    let text = String::from_utf8(response.into_body().collect().await.unwrap().to_bytes().to_vec()).unwrap();
    let (status, list) = read(&router, ask("json")).await;
    assert_eq!(status, StatusCode::OK);
    let list = list.as_array().unwrap();
    assert!(!list.is_empty() && list.iter().all(|e| e["verdict"] == "trapped"));
    assert_eq!(text.lines().count(), list.len() + 1);
}

#[tokio::test]
async fn texts_and_questions_about_a_node_need_that_node() {
    let app = app();
    let cookie = cookie(&app);
    let router = router(app);
    for path in ["report?hours=24", "bait?site=nginx", "kernel-policy", "deliveries", "config", "doctor"] {
        let (status, body) = get(&router, &format!("/api/nodes/nobody/{path}"), &cookie).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert!(body["error"].is_string());
    }
    let (status, _) = get(&router, "/api/nodes/delta/bait?site=nginx", &cookie).await;
    assert_eq!(status, StatusCode::OK);
    for wrong in ["bait?site=x;id", "report?hours=999999999"] {
        let (status, _) = get(&router, &format!("/api/nodes/delta/{wrong}"), &cookie).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{wrong}");
    }
    // A demo has no file of nodes: nothing to connect again, no mesh to start.
    let (status, _) = post(&router, "/api/nodes/delta/connect", &cookie, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(get(&router, "/api/mesh/start", &cookie).await.0, StatusCode::OK);
}

/// Browsers send cookies to every port of this computer, so those of other programs come along.
#[tokio::test]
async fn a_cookie_of_another_program_does_not_lock_the_page() {
    let app = app();
    let (router, pass) = (router(app.clone()), cookie(&app));
    let (cookie, token) = pass.split_once('|').unwrap();
    let all = format!("city=Forl\u{ec}; {cookie}").into_bytes();
    let request = Request::get("/api/bans").header("host", HOST).header("x-haldir-token", token);
    let request = request.header("cookie", all).body(Body::empty()).unwrap();
    assert_eq!(read(&router, request).await.0, StatusCode::OK);
}

/// Browsers leave the usual port out of `Host` and `Origin`.
#[tokio::test]
async fn the_link_works_on_the_usual_port_of_the_web() {
    let app = App { session: Arc::new(Session::new(80).unwrap()), ..app() };
    let router = router(app);
    let ask = async |host: &str, origin: &str| {
        let request = Request::get("/").header("host", host).header("origin", origin);
        router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap().status()
    };
    assert_ne!(ask("127.0.0.1", "http://127.0.0.1").await, StatusCode::FORBIDDEN);
    assert_ne!(ask("localhost:80", "http://localhost:80").await, StatusCode::FORBIDDEN);
    assert_eq!(ask("evil.test", "http://127.0.0.1").await, StatusCode::FORBIDDEN);
    assert_eq!(ask("127.0.0.1", "http://evil.test").await, StatusCode::FORBIDDEN);
}

/// The program itself, with a home of its own and nothing to connect to.
struct Running {
    child: std::process::Child,
    _home: tempfile::TempDir,
}

impl Running {
    fn start(before: &str) -> Self {
        let home = tempfile::TempDir::new().unwrap();
        let line = format!("{before} exec \"$0\" --demo --no-open --port 0");
        let mut child = std::process::Command::new("sh")
            .args(["-c", &line, env!("CARGO_BIN_EXE_haldir-dashboard")])
            .env("HOME", home.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = String::new();
        let out = child.stdout.as_mut().unwrap();
        std::io::BufRead::read_line(&mut std::io::BufReader::new(out), &mut said).unwrap();
        assert!(said.contains("#code="), "{said}");
        Self { child, _home: home }
    }

    /// Whether it ended within a moment of this signal.
    fn ends_on(&mut self, signal: &str) -> bool {
        // It listens for signals right after it says that it runs.
        std::thread::sleep(Duration::from_secs(1));
        let pid = self.child.id().to_string();
        assert!(std::process::Command::new("kill").args([signal, &pid]).status().unwrap().success());
        (0..30).any(|_| {
            std::thread::sleep(Duration::from_millis(100));
            self.child.try_wait().unwrap().is_some_and(|status| status.success())
        })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn a_closed_terminal_ends_it_unless_it_was_started_with_nohup() {
    assert!(Running::start("").ends_on("-HUP"));
    let mut kept = Running::start("trap '' HUP;");
    assert!(!kept.ends_on("-HUP"));
    assert!(kept.ends_on("-TERM"));
}

#[tokio::test]
async fn campaigns_come_without_the_rest_of_the_report() {
    let app = app();
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let (status, all) = get(&router, "/api/campaigns", &cookie).await;
    let all = all.as_array().unwrap();
    assert_eq!((status, all.len()), (StatusCode::OK, demo::DemoNode::all().count()));
    assert!(all.iter().filter(|one| one["ok"] == true).all(|one| one["data"].is_array()), "{all:?}");
    assert!(all.iter().any(|one| one["ok"] == true));
}

/// What it did can be long out of memory.
#[tokio::test]
async fn whoever_is_still_blocked_is_found_without_events() {
    let app = app();
    let ban = |target: &str, expires| Ban {
        node: Arc::from("aurora"),
        kind: "workload".into(),
        target: target.into(),
        session: None,
        verdict: Verdict::Seen,
        expires: Some(expires),
    };
    app.fleet.set_bans("aurora", vec![ban("pod:shop/web", now_ms() + 60_000), ban("pod:shop/old", 1)]);
    let (router, cookie) = (router(app.clone()), cookie(&app));
    let (status, one) = get(&router, "/api/actors?id=pod:shop/web", &cookie).await;
    assert_eq!(
        (status, one["count"].as_u64(), one["bans"].as_array().unwrap().len()),
        (StatusCode::OK, Some(0), 1)
    );
    assert_eq!(get(&router, "/api/actors?id=pod:shop/old", &cookie).await.0, StatusCode::NOT_FOUND);
}
