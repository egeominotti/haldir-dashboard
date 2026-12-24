//! Actions end to end: prepared, confirmed once, run and recorded.
#![allow(clippy::unwrap_used)]

mod support;

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;

use haldir_dashboard::actions::engine::Engine;
use haldir_dashboard::actions::{Action, Outcome, Status};
use haldir_dashboard::source::file::Digest;
use haldir_dashboard::source::{Source, demo};
use haldir_dashboard::state::Fleet;
use serde_json::{Value, json};
use support::{Dashboard, Haldir, configure, haldir_bin, temp_dir};

struct Desk {
    engine: Arc<Engine>,
    sources: HashMap<String, Arc<Source>>,
}

impl Desk {
    async fn plan(&self, nodes: &[&str], action: Value) -> Value {
        let action: Action = serde_json::from_value(action).unwrap();
        let nodes = nodes.iter().map(|n| ((*n).to_owned(), Arc::clone(&self.sources[*n]))).collect();
        self.engine.prepare(action, nodes).await.unwrap()
    }

    async fn run(&self, nodes: &[&str], action: Value) -> Vec<Outcome> {
        let plan = self.plan(nodes, action).await;
        self.engine.run(plan["id"].as_str().unwrap()).await.unwrap()
    }

    /// Runs on one node and expects this ending.
    async fn ends(&self, node: &str, action: Value, status: Status) -> String {
        let mut out = self.run(&[node], action.clone()).await;
        assert_eq!(out.len(), 1, "{action} did not run");
        let out = out.remove(0);
        assert_eq!(out.status, status, "{action}: {}", out.text);
        out.text
    }
}

fn demo_desk(record: Option<&Path>) -> (Fleet, Desk) {
    let fleet = Fleet::new(true);
    demo::fill(&fleet);
    let sources = demo::DemoNode::all().map(|(id, n)| (id.to_owned(), Arc::new(Source::Demo(n)))).collect();
    let engine = Arc::new(Engine::new(fleet.clone(), record.map(Path::to_owned)));
    (fleet, Desk { engine, sources })
}

#[tokio::test]
async fn a_confirmation_works_once_and_nothing_runs_before_it() {
    let (fleet, desk) = demo_desk(None);
    let has = |target: &str| fleet.bans("delta").iter().any(|b| b.target == target);
    let plan = desk.plan(&["delta"], json!({"do": "ban", "target": "198.51.100.0/24", "secs": 600})).await;
    assert!(!has("198.51.100.0/24"));
    let id = plan["id"].as_str().unwrap();
    assert_eq!(desk.engine.run(id).await.unwrap()[0].status, Status::Done);
    assert!(has("198.51.100.0/24"));
    assert!(desk.engine.run(id).await.is_err());
    assert!(desk.engine.run("made up").await.is_err());
}

#[tokio::test]
async fn a_node_that_does_not_answer_is_left_out_and_said() {
    let (_, desk) = demo_desk(None);
    let action = json!({"do": "ban", "target": "198.51.100.1", "secs": 600});
    let plan = desk.plan(&["delta", "borea"], action.clone()).await;
    assert!(plan["steps"][0]["problem"].is_null() && plan["steps"][1]["problem"].is_string());
    let ended = desk.run(&["delta", "borea"], action).await;
    let ended: Vec<_> = ended.iter().map(|o| (o.node.as_str(), o.status)).collect();
    assert_eq!(ended, [("delta", Status::Done), ("borea", Status::Skipped)]);
}

#[tokio::test]
async fn a_false_alarm_ends_with_an_exemption_that_later_blocks_respect() {
    let (fleet, desk) = demo_desk(None);
    let target = "198.51.100.9";
    desk.ends("delta", json!({"do": "ban", "target": target, "secs": 600}), Status::Done).await;
    desk.ends("delta", json!({"do": "allow", "target": target}), Status::Done).await;
    assert!(!fleet.bans("delta").iter().any(|b| b.target.starts_with(target)));
    let again = desk.plan(&["delta"], json!({"do": "ban", "target": target, "secs": 600})).await;
    assert!(again["steps"][0]["problem"].as_str().unwrap().contains("never blocked"));
    desk.ends("delta", json!({"do": "disallow", "target": target}), Status::Done).await;
    desk.ends("delta", json!({"do": "ban", "target": target, "secs": 600}), Status::Done).await;
}

#[tokio::test]
async fn dangerous_blocks_are_pointed_out() {
    let (_, desk) = demo_desk(None);
    let warnings = async |target: &str| {
        let plan = desk.plan(&["delta"], json!({"do": "ban", "target": target, "secs": 600})).await;
        plan["steps"][0]["warnings"].to_string()
    };
    assert!(warnings("127.0.0.1").await.contains("trusted proxy"));
    assert!(warnings("10.1.2.3").await.contains("private address"));
    assert!(warnings("203.0.0.0/8").await.contains("very large"));
    assert_eq!(warnings("203.0.113.9").await, "[]");
}

#[tokio::test]
async fn activity_is_private_survives_a_restart_and_never_holds_a_decoy() {
    let dir = temp_dir();
    let file = dir.path().join("record/actions.jsonl");
    let (_, desk) = demo_desk(Some(&file));
    let out = desk.run(&["delta"], json!({"do": "new_canary", "kind": "route"})).await;
    let bait = out[0].bait.clone().unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(!text.contains(&bait));
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    // A line cut by a crash is ignored.
    fs::write(&file, format!("{text}{{\"ts\":1,\"ti")).unwrap();
    let (_, later) = demo_desk(Some(&file));
    let seen = later.engine.activity();
    assert_eq!((seen.len(), seen[0].status), (1, Status::Done));
}

#[tokio::test]
async fn what_cannot_be_recorded_does_not_run() {
    let dir = temp_dir();
    fs::write(dir.path().join("file"), "").unwrap();
    let (fleet, desk) = demo_desk(Some(&dir.path().join("file/actions.jsonl")));
    let action = json!({"do": "ban", "target": "198.51.100.3", "secs": 600});
    let why = desk.ends("delta", action, Status::Failed).await;
    assert!(why.contains("cannot be recorded"), "{why}");
    assert!(!fleet.bans("delta").iter().any(|b| b.target.starts_with("198.51.100.3")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_haldir_obeys_and_keeps_its_file_when_it_refuses_a_change() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    configure(dir.path(), "localhost", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;
    let source = dashboard.source("localhost").await;
    let engine = Arc::new(Engine::new(dashboard.fleet.clone(), None));
    let desk = Desk { engine, sources: HashMap::from([("localhost".to_owned(), source)]) };
    let run = async |action: Value, status| desk.ends("localhost", action, status).await;
    let old = fs::read_to_string(&haldir.config).unwrap();

    run(json!({"do": "ban", "target": "198.51.100.7", "secs": 600}), Status::Done).await;
    run(json!({"do": "lift", "target": "198.51.100.7"}), Status::Done).await;
    run(json!({"do": "ban", "target": "198.51.100.0/24", "secs": 600}), Status::Done).await;
    let why = run(json!({"do": "lift", "target": "198.51.100.7"}), Status::Failed).await;
    assert!(why.contains("198.51.100.0/24"), "{why}");
    run(json!({"do": "allow", "target": "198.51.100.7"}), Status::Done).await;
    assert!(fs::read_to_string(&haldir.config).unwrap().contains("198.51.100.7/32"));
    run(json!({"do": "disallow", "target": "198.51.100.7"}), Status::Done).await;
    run(json!({"do": "lift", "target": "198.51.100.0/24"}), Status::Done).await;

    let now = fs::read_to_string(&haldir.config).unwrap();
    let bad = format!(
        "inline_decision_timeout_ms = \"never\"\n{}",
        now.replace("inline_decision_timeout_ms", "# was")
    );
    run(json!({"do": "configure", "text": bad, "base": Digest::of(&now)}), Status::Failed).await;
    assert_eq!(fs::read_to_string(&haldir.config).unwrap(), now);
    let stale =
        desk.plan(&["localhost"], json!({"do": "configure", "text": now, "base": Digest::of("x")})).await;
    assert!(stale["steps"][0]["problem"].as_str().unwrap().contains("changed since"));
    let restart = desk.plan(&["localhost"], json!({"do": "restart"})).await;
    assert!(restart["steps"][0]["problem"].as_str().unwrap().contains("systemd"));
    assert_eq!(old.lines().count(), now.lines().count());
}
