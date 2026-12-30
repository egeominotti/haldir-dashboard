//! What can go wrong in the middle of an action, with a real Haldir. The outcome shown must be
//! what the node ended up with.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use haldir_dashboard::actions::engine::Engine;
use haldir_dashboard::actions::{Action, Outcome, Status};
use haldir_dashboard::source::Source;
use serde_json::{Value, json};
use support::{Dashboard, Haldir, Sshd, configure, haldir_bin, temp_dir};
use tokio::time::sleep;

const ALLOW: &str = "203.0.113.7";

async fn run(dashboard: &Dashboard, source: &Arc<Source>, id: &str, action: Value) -> Outcome {
    // Each engine is a dashboard of its own: only the node can keep two of them apart.
    let engine = Arc::new(Engine::new(dashboard.fleet.clone(), None));
    let action: Action = serde_json::from_value(action).unwrap();
    let plan = engine.prepare(action, vec![(id.to_owned(), Arc::clone(source))]).await.unwrap();
    engine.run(plan["id"].as_str().unwrap()).await.unwrap().remove(0)
}

/// A node over ssh where writing to disk is slow.
fn slow_disk(dir: &Path, seconds: u32) -> Sshd {
    let mut sshd = Sshd::start(dir);
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("sync"), format!("#!/bin/sh\nsleep {seconds}\n")).unwrap();
    fs::set_permissions(bin.join("sync"), fs::Permissions::from_mode(0o755)).unwrap();
    let config = dir.join("sshd_config");
    let text = fs::read_to_string(&config).unwrap();
    let path = format!("SetEnv PATH={}:/usr/bin:/bin:/usr/sbin:/sbin\n", bin.display());
    fs::write(&config, text + &path).unwrap();
    sshd.restart();
    sshd
}

/// Files next to the configuration that should not stay.
fn leftovers(haldir: &Haldir) -> Vec<String> {
    let names = fs::read_dir(haldir.config.parent().unwrap()).unwrap();
    let names = names.map(|e| e.unwrap().file_name().into_string().unwrap());
    names.filter(|n| n.starts_with("haldir.toml.") && !n.ends_with(".bak")).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_was_given_up_never_happens_later() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let _sshd = slow_disk(dir.path(), 21);
    configure(dir.path(), "aurora", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("aurora").await;
    let source = dashboard.source("aurora").await;
    let old = fs::read_to_string(&haldir.config).unwrap();
    let out = run(&dashboard, &source, "aurora", json!({"do": "allow", "target": ALLOW})).await;
    assert_eq!(out.status, Status::Failed, "{}", out.text);
    sleep(Duration::from_secs(3)).await;
    assert_eq!(fs::read_to_string(&haldir.config).unwrap(), old);
    assert_eq!(leftovers(&haldir), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_connection_that_dies_while_the_file_is_replaced() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let _sshd = slow_disk(dir.path(), 3);
    configure(dir.path(), "aurora", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("aurora").await;
    let source = dashboard.source("aurora").await;
    let master = format!("{}/.haldir/run/.* -N -T", dir.path().display());
    tokio::spawn(async move {
        sleep(Duration::from_millis(1500)).await;
        assert!(Command::new("pkill").args(["-9", "-f", &master]).status().unwrap().success());
    });
    let out = run(&dashboard, &source, "aurora", json!({"do": "allow", "target": ALLOW})).await;
    sleep(Duration::from_secs(4)).await;
    let there = fs::read_to_string(&haldir.config).unwrap().contains(ALLOW);
    let wanted = if there { Status::Done } else { Status::Unconfirmed };
    assert_eq!(out.status, wanted, "{}", out.text);
    assert_eq!(leftovers(&haldir), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_dashboards_cannot_mix_their_changes() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let _sshd = slow_disk(dir.path(), 3);
    // Who comes here has its turn, and says so.
    let turn = dir.path().join("turn");
    let sync = format!("#!/bin/sh\n: > '{}'\nsleep 3\n", turn.display());
    fs::write(dir.path().join("bin/sync"), sync).unwrap();
    configure(dir.path(), "aurora", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("aurora").await;
    let source = dashboard.source("aurora").await;
    let plan = async |target: &str| {
        let engine = Arc::new(Engine::new(dashboard.fleet.clone(), None));
        let action = serde_json::from_value(json!({"do": "allow", "target": target})).unwrap();
        let plan = engine.prepare(action, vec![("aurora".to_owned(), Arc::clone(&source))]).await.unwrap();
        (engine, plan["id"].as_str().unwrap().to_owned())
    };
    // Both read the same file.
    let ((first, one), (second, two)) = (plan(ALLOW).await, plan("198.51.100.0/24").await);
    let one = tokio::spawn(async move { first.run(&one).await.unwrap().remove(0) });
    while !turn.exists() {
        assert!(!one.is_finished(), "{}", one.await.unwrap().text);
        sleep(Duration::from_millis(50)).await;
    }
    let two = second.run(&two).await.unwrap().remove(0);
    let one = one.await.unwrap();
    let text = fs::read_to_string(&haldir.config).unwrap();
    assert_eq!((one.status, two.status), (Status::Done, Status::Failed), "{} / {}", one.text, two.text);
    assert!(text.contains(ALLOW) && !text.contains("198.51.100.0/24"));
    assert_eq!(leftovers(&haldir), [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dead_mesh_peer_does_not_keep_a_visitor_out() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    let peer = "firewall_backend = \"none\"\npeer_urls = [\"https://127.0.0.1:1\"]\npeer_secret_env = \"HALDIR_PEER_SECRET\"";
    let text = fs::read_to_string(&haldir.config).unwrap();
    fs::write(&haldir.config, text.replace("firewall_backend = \"none\"", peer)).unwrap();
    fs::write(dir.path().join("data/haldir-peer.key"), "ab".repeat(32)).unwrap();
    haldir.restart();
    configure(dir.path(), "localhost", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;
    haldir.attack(6);
    let banned =
        |fleet: &haldir_dashboard::state::Fleet| fleet.bans("localhost").iter().any(|b| b.target == ALLOW);
    dashboard.wait("localhost", "banning", 10, |_| banned(&dashboard.fleet)).await;
    let source = dashboard.source("localhost").await;
    let out =
        run(&dashboard, &source, "localhost", json!({"do": "lift", "target": ALLOW, "mesh": true})).await;
    assert_eq!(out.status, Status::Unconfirmed, "{}", out.text);
    assert!(out.text.contains("the mesh peer 127.0.0.1 (it cannot be reached)"), "{}", out.text);
    assert!(!banned(&dashboard.fleet));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exemption_counts_even_if_the_old_block_cannot_be_lifted() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    haldir.stop();
    // A secret that only the service knows: `haldir unban` is refused.
    let mut daemon = Command::new(&bin)
        .args(["run", "--quiet", "--config"])
        .arg(&haldir.config)
        .env("HALDIR_INGEST_SECRET", "0123456789abcdef0123456789abcdef")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    configure(dir.path(), "localhost", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;
    let source = dashboard.source("localhost").await;
    let out = run(&dashboard, &source, "localhost", json!({"do": "allow", "target": ALLOW})).await;
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    assert_eq!(out.status, Status::Done, "{}", out.text);
    assert!(fs::read_to_string(&haldir.config).unwrap().contains(ALLOW));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decoy_is_active_only_after_haldir_knows_it() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    configure(dir.path(), "localhost", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;
    let source = dashboard.source("localhost").await;
    let out = run(&dashboard, &source, "localhost", json!({"do": "new_canary", "kind": "route"})).await;
    assert_eq!(out.status, Status::Done, "{}", out.text);
    let path = out.bait.unwrap();
    let visit = |ip: &str| {
        haldir.visit(path.trim(), ip);
        let ip = ip.to_owned();
        let fleet = dashboard.fleet.clone();
        async move {
            sleep(Duration::from_secs(3)).await;
            fleet.bans("localhost").iter().any(|b| b.target == ip)
        }
    };
    assert!(visit("198.51.100.31").await, "the new decoy caught nobody");
    let list = dashboard.ask("localhost", haldir_dashboard::source::ReadCommand::Canaries).await.unwrap();
    let newest = list.as_array().unwrap().iter().max_by_key(|c| c["created_at_ms"].as_u64()).unwrap().clone();
    let action = json!({"do": "revoke_canary", "id": newest["id_hex"]});
    let out = run(&dashboard, &source, "localhost", action.clone()).await;
    assert_eq!(out.status, Status::Done, "{}", out.text);
    assert!(!visit("198.51.100.32").await, "the revoked decoy still catches");

    // Without counters nobody could tell, so nothing is started.
    let text = fs::read_to_string(&haldir.config).unwrap();
    fs::write(&haldir.config, text.replace("metrics_enabled = true", "metrics_enabled = false")).unwrap();
    haldir.restart();
    dashboard.live("localhost").await;
    let engine = Arc::new(Engine::new(dashboard.fleet.clone(), None));
    let action: Action = serde_json::from_value(json!({"do": "allow", "target": ALLOW})).unwrap();
    let plan = engine.prepare(action, vec![("localhost".into(), source)]).await.unwrap();
    assert!(plan["steps"][0]["problem"].as_str().unwrap().contains("metrics are off"));
}
