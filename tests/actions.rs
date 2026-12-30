//! Actions end to end: prepared, confirmed once, run and recorded.
#![allow(clippy::unwrap_used)]

mod support;

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use haldir_dashboard::actions::engine::Engine;
use haldir_dashboard::actions::{Action, Outcome, Status};
use haldir_dashboard::keys::{Keys, Member};
use haldir_dashboard::model::Link;
use haldir_dashboard::source::apply::Apply;
use haldir_dashboard::source::file::Digest;
use haldir_dashboard::source::{Source, demo};
use haldir_dashboard::state::Fleet;
use serde_json::{Value, json};
use support::{Dashboard, Haldir, Sshd, configure, haldir_bin, temp_dir};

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

fn demo_desk(home: Option<&Path>) -> (Fleet, Desk) {
    let fleet = Fleet::new(true);
    demo::fill(&fleet);
    let sources = demo::DemoNode::all().map(|(id, n)| (id.to_owned(), Arc::new(Source::Demo(n)))).collect();
    let engine = Arc::new(Engine::new(fleet.clone(), home));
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

/// A mesh peer that observes takes note of a block and does not follow it.
#[tokio::test]
async fn a_block_says_which_peer_does_not_stop_anybody() {
    let (fleet, desk) = demo_desk(None);
    let warned = async || {
        let plan = desk.plan(&["delta"], json!({"do": "ban", "target": "198.51.100.1", "secs": 600})).await;
        plan["steps"][0]["warnings"].to_string().contains("aurora only observes")
    };
    assert!(!warned().await);
    fleet.update_node("aurora", |n| n.shadow = Some(true));
    assert!(warned().await);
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
    let file = dir.path().join(".haldir/dashboard-actions.jsonl");
    let (_, desk) = demo_desk(Some(dir.path()));
    let out = desk.run(&["delta"], json!({"do": "new_canary", "kind": "route"})).await;
    let bait = out[0].bait.clone().unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert_eq!(text.lines().count(), 2);
    assert!(!text.contains(&bait));
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    // A line cut by a crash is ignored.
    fs::write(&file, format!("{text}{{\"ts\":1,\"ti")).unwrap();
    let (_, later) = demo_desk(Some(dir.path()));
    let seen = later.engine.activity();
    assert_eq!((seen.len(), seen[0].status), (1, Status::Done));
}

#[tokio::test]
async fn what_cannot_be_recorded_does_not_run() {
    let dir = temp_dir();
    fs::write(dir.path().join("file"), "").unwrap();
    let (fleet, desk) = demo_desk(Some(&dir.path().join("file")));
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
    // Said before anybody confirms, with the line and without what is written there.
    let plan = json!({"do": "configure", "text": bad, "base": Digest::of(&now)});
    let plan = desk.plan(&["localhost"], plan).await;
    let why = plan["steps"][0]["problem"].as_str().unwrap();
    assert!(why.contains("would refuse it: line 1:"), "{why}");
    // And again on the node, which has the last word.
    let node = desk.sources["localhost"].remote().unwrap();
    let why = node.configure(&now, &bad, Apply::Reload, false).await.err().unwrap().text();
    assert!(why.contains("refused it: line 1:") && why.ends_with("Nothing was touched"), "{why}");
    let why = node.configure("something else", &bad, Apply::Reload, false).await.err().unwrap().text();
    assert!(why.contains("changed in the meantime"), "{why}");
    assert_eq!(fs::read_to_string(&haldir.config).unwrap(), now);
    let stale =
        desk.plan(&["localhost"], json!({"do": "configure", "text": now, "base": Digest::of("x")})).await;
    assert!(stale["steps"][0]["problem"].as_str().unwrap().contains("changed since"));
    let restart = desk.plan(&["localhost"], json!({"do": "restart"})).await;
    assert!(restart["steps"][0]["problem"].as_str().unwrap().contains("systemd"));
    assert_eq!(old.lines().count(), now.lines().count());
}

/// Stands in for a systemd that runs this Haldir. Every restart leaves a line in `starts`, and while
/// there is a file `stopping` next to it the old one is still ending.
fn systemctl(bin: &Path, haldir: &Haldir, starts: &Path, restart: &str) -> String {
    format!(
        "state() {{ if [ -e {stopping} ]; then echo ActiveState=deactivating; echo SubState=stop-sigterm; echo Job=7\n\
           else echo ActiveState=active; echo SubState=running; fi; }}\n\
         case \"$*\" in\n\
         restart*) {restart};;\n\
         *ExecMainStartTimestampMonotonic*) echo ExecMainStartTimestampMonotonic=$(wc -l < {starts}); state;;\n\
         *ExecStart*) echo LoadState=loaded; echo \"User=$(id -un)\"\n\
           echo 'ExecStart={{ path={bin} ; argv[]={bin} run --config {config} ; }}';;\n\
         *SubState*) state;;\n\
         esac",
        stopping = starts.with_file_name("stopping").display(),
        starts = starts.display(),
        bin = bin.display(),
        config = haldir.config.display()
    )
}

/// A `sudo` that lets everybody do everything.
const SUDO: &str = "while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"";

/// Waits for a file that a script of the node leaves when it gets there.
async fn appears(file: &Path) {
    let end = Instant::now() + Duration::from_secs(30);
    while !fs::metadata(file).is_ok_and(|m| m.len() > 0) {
        assert!(Instant::now() < end, "{} never came", file.display());
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A node behind the sshd that is running.
async fn far_desk(dir: &Path, haldir: &Haldir) -> (Dashboard, Desk) {
    configure(dir, "aurora", haldir);
    let dashboard = Dashboard::open(dir).await;
    dashboard.live("aurora").await;
    let source = dashboard.source("aurora").await;
    let engine = Arc::new(Engine::new(dashboard.fleet.clone(), None));
    (dashboard, Desk { engine, sources: HashMap::from([("aurora".to_owned(), source)]) })
}

/// Nobody knows yet that the connection is dead when the change is confirmed.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_confirmed_on_a_silent_connection_waits_for_the_node() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let mut sshd = Sshd::start(dir.path());
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let plan = desk.plan(&["aurora"], json!({"do": "observe"})).await;
    sshd.freeze();
    let engine = Arc::clone(&desk.engine);
    let running = tokio::spawn(async move { engine.run(plan["id"].as_str().unwrap()).await.unwrap() });
    dashboard.wait("aurora", "away", 40, |n| n.link != Link::Live).await;
    sshd.stop();
    sshd.restart();
    let out = running.await.unwrap().remove(0);
    assert!(out.status == Status::Done && out.text.starts_with("Active now."), "{}", out.text);
    assert!(fs::read_to_string(&haldir.config).unwrap().contains("shadow_mode = true"));
    dashboard.nodes.close().await;
}

/// Nobody can tell what a node did that never came back, except when it was not asked for anything.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_stays_silent_was_not_touched() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let sshd = Sshd::start(dir.path());
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let plan = desk.plan(&["aurora"], json!({"do": "observe"})).await;
    let before = fs::read_to_string(&haldir.config).unwrap();
    sshd.freeze();
    let out = desk.engine.run(plan["id"].as_str().unwrap()).await.unwrap().remove(0);
    assert_eq!((out.status, &*out.text), (Status::Failed, "The node does not answer. Nothing was done."));
    // Also when what was sent into the silence arrives in the end.
    sshd.thaw();
    dashboard.live("aurora").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(fs::read_to_string(&haldir.config).unwrap(), before);
    dashboard.nodes.close().await;
}

/// Haldir took the block and ended before anybody could read its list.
#[tokio::test(flavor = "multi_thread")]
async fn a_block_nobody_can_look_up_is_not_called_inactive() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    configure(dir.path(), "localhost", &haldir);
    let (slow, taken) = (dir.path().join("slow-haldir"), dir.path().join("taken"));
    let script = format!(
        "#!/bin/sh\ncase \"$*\" in *ban-cidr*) {bin} \"$@\"; c=$?; touch {taken}; sleep 2; exit $c;; esac\n\
         exec {bin} \"$@\"\n",
        bin = bin.display(),
        taken = taken.display()
    );
    fs::write(&slow, script).unwrap();
    fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).unwrap();
    let settings = dir.path().join(".haldir/dashboard.toml");
    let text = fs::read_to_string(&settings).unwrap();
    let real = fs::canonicalize(&bin).unwrap();
    fs::write(&settings, text.replace(real.to_str().unwrap(), slow.to_str().unwrap())).unwrap();

    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;
    let source = dashboard.source("localhost").await;
    let engine = Arc::new(Engine::new(dashboard.fleet.clone(), None));
    let desk = Desk { engine, sources: HashMap::from([("localhost".to_owned(), source)]) };
    let action = json!({"do": "ban", "target": "198.51.100.7", "secs": 600});
    let running = tokio::spawn(async move { desk.ends("localhost", action, Status::Unconfirmed).await });
    let end = Instant::now() + Duration::from_secs(20);
    while !taken.exists() {
        assert!(Instant::now() < end && !running.is_finished(), "Haldir never got the block");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    haldir.stop();
    let said = running.await.unwrap();
    assert!(said.starts_with("The block is saved. Whether it is active is not known"), "{said}");
    dashboard.nodes.close().await;
}

/// Between two tries the dashboard waits longer and longer, but not while an action needs the node.
#[tokio::test(flavor = "multi_thread")]
async fn an_action_that_waits_does_not_sit_out_a_long_pause() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let mut sshd = Sshd::start(dir.path());
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let plan = desk.plan(&["aurora"], json!({"do": "ban", "target": "198.51.100.7", "secs": 600})).await;
    sshd.freeze();
    let engine = Arc::clone(&desk.engine);
    let running = tokio::spawn(async move { engine.run(plan["id"].as_str().unwrap()).await.unwrap() });
    dashboard.wait("aurora", "away", 40, |n| n.link != Link::Live).await;
    sshd.stop();
    // Tries after 1, 2, 4 and 8 seconds find nobody. The next one would come 16 seconds later.
    tokio::time::sleep(Duration::from_secs(17)).await;
    sshd.restart();
    let back = Instant::now();
    let out = running.await.unwrap().remove(0);
    assert_eq!((out.status, &*out.text), (Status::Done, "198.51.100.7 is blocked."));
    assert!(back.elapsed() < Duration::from_secs(10), "only after {:?}", back.elapsed());
    dashboard.nodes.close().await;
}

/// Such a login cannot restart Haldir or change its file, but it can do what Haldir itself does.
#[tokio::test(flavor = "multi_thread")]
async fn a_login_without_sudo_still_blocks_and_unblocks() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let mut sshd = Sshd::start(dir.path());
    let sudo = "echo 'sudo: a password is required' >&2; exit 1";
    let systemctl = systemctl(&bin, &haldir, &dir.path().join("starts"), "true");
    sshd.programs(&[("systemctl", &systemctl), ("sudo", sudo)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let ban = json!({"do": "ban", "target": "198.51.100.7", "secs": 600});
    assert_eq!(desk.ends("aurora", ban, Status::Done).await, "198.51.100.7 is blocked.");
    desk.ends("aurora", json!({"do": "lift", "target": "198.51.100.7"}), Status::Done).await;
    dashboard.nodes.close().await;
}

/// The order arrived, and then nobody heard how it ended.
#[tokio::test(flavor = "multi_thread")]
async fn a_restart_during_which_the_connection_was_lost_is_not_told_as_failed() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let starts = dir.path().join("starts");
    fs::write(&starts, "").unwrap();
    let systemctl = systemctl(&bin, &haldir, &starts, &format!("echo x >> {}; sleep 20", starts.display()));
    let mut sshd = Sshd::start(dir.path());
    sshd.programs(&[("systemctl", &systemctl), ("sudo", SUDO)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;

    let running =
        tokio::spawn(async move { desk.ends("aurora", json!({"do": "restart"}), Status::Done).await });
    appears(&starts).await;
    // Silence, and not an end: the node counts as away before the order comes back.
    sshd.freeze();
    dashboard.wait("aurora", "away", 40, |n| n.link != Link::Live).await;
    sshd.stop();
    sshd.restart();
    assert_eq!(running.await.unwrap(), "It is running again.");
    assert_eq!(fs::read_to_string(&starts).unwrap(), "x\n", "ordered once");
    dashboard.nodes.close().await;
}

/// systemd waits for a program that hangs, by itself for 90 seconds, before it ends it.
#[tokio::test(flavor = "multi_thread")]
async fn a_haldir_that_takes_long_to_stop_is_waited_for() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let (starts, stopping) = (dir.path().join("starts"), dir.path().join("stopping"));
    fs::write(&starts, "").unwrap();
    let mut sshd = Sshd::start(dir.path());
    let restart = format!("echo x > {}; sleep 60", stopping.display());
    sshd.programs(&[("systemctl", &systemctl(&bin, &haldir, &starts, &restart)), ("sudo", SUDO)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    haldir.freeze(true);
    let restart = json!({"do": "restart"});
    let running = tokio::spawn(async move { desk.ends("aurora", restart, Status::Done).await });
    appears(&stopping).await;
    // The order came through, and the connection that carried it ends.
    sshd.stop();
    sshd.restart();
    tokio::time::sleep(Duration::from_secs(50)).await;
    assert!(!running.is_finished(), "given up on while it was still stopping");
    haldir.freeze(false);
    fs::write(&starts, "x\n").unwrap();
    fs::remove_file(&stopping).unwrap();
    assert_eq!(running.await.unwrap(), "It is running again.");
    dashboard.nodes.close().await;
}

/// The order left, and nothing shows that it arrived. It can still be on its way.
#[tokio::test(flavor = "multi_thread")]
async fn an_order_that_may_still_arrive_is_not_called_undone() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let (starts, ordered) = (dir.path().join("starts"), dir.path().join("ordered"));
    fs::write(&starts, "").unwrap();
    let mut sshd = Sshd::start(dir.path());
    let restart = format!("echo x > {}; sleep 60", ordered.display());
    sshd.programs(&[("systemctl", &systemctl(&bin, &haldir, &starts, &restart)), ("sudo", SUDO)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let restart = json!({"do": "restart"});
    let running = tokio::spawn(async move { desk.ends("aurora", restart, Status::Unconfirmed).await });
    appears(&ordered).await;
    sshd.stop();
    sshd.restart();
    let said = running.await.unwrap();
    assert!(said.starts_with("The connection was lost, and Haldir has not started again so far."), "{said}");
    dashboard.nodes.close().await;
}

/// Many servers complain about their own name at every `sudo`. That is not a refusal.
#[tokio::test(flavor = "multi_thread")]
async fn a_warning_of_sudo_on_a_lost_connection_is_not_a_refusal() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let (starts, ordered) = (dir.path().join("starts"), dir.path().join("ordered"));
    fs::write(&starts, "").unwrap();
    let mut sshd = Sshd::start(dir.path());
    // The order meets a slow server: the warning is out, and `sh` begins after the connection ended.
    let sudo = format!(
        "while [ \"$1\" != -- ]; do shift; done; shift\n\
         echo 'sudo: unable to resolve host aurora: Name or service not known' >&2\n\
         cat > {dir}/in.$$\n\
         if grep -q 'systemctl restart' {dir}/in.$$; then\n\
           ( ( sleep 3; sh < {dir}/in.$$ ) >/dev/null 2>&1 </dev/null & )\n\
           echo x > {ordered}; sleep 60; exit\n\
         fi\n\
         exec \"$@\" < {dir}/in.$$",
        dir = dir.path().display(),
        ordered = ordered.display()
    );
    let restart = format!("echo x >> {}", starts.display());
    sshd.programs(&[("systemctl", &systemctl(&bin, &haldir, &starts, &restart)), ("sudo", &sudo)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let restart = json!({"do": "restart"});
    let running = tokio::spawn(async move { desk.ends("aurora", restart, Status::Done).await });
    appears(&ordered).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    sshd.stop();
    sshd.restart();
    assert_eq!(running.await.unwrap(), "It is running again.");
    dashboard.nodes.close().await;
}

/// What the login shell says about a missing `sudo` is an answer, whatever its words are.
#[tokio::test(flavor = "multi_thread")]
async fn a_server_without_sudo_says_no_at_once() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let starts = dir.path().join("starts");
    fs::write(&starts, "").unwrap();
    let before = fs::read_to_string(&haldir.config).unwrap();
    let mut sshd = Sshd::start(dir.path());
    let sudo = "echo 'zsh:1: command not found: sudo' >&2; exit 127";
    sshd.programs(&[("systemctl", &systemctl(&bin, &haldir, &starts, "true")), ("sudo", sudo)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let began = Instant::now();
    // What can be known before the yes is said before it.
    for (action, status) in
        [("restart", Status::Skipped), ("reload", Status::Skipped), ("observe", Status::Skipped)]
    {
        let why = desk.ends("aurora", json!({"do": action}), status).await;
        assert!(why.contains("command not found: sudo"), "{action}: {why}");
    }
    assert!(began.elapsed() < Duration::from_secs(20), "it took {:?}", began.elapsed());
    assert_eq!(fs::read_to_string(&haldir.config).unwrap(), before);
    dashboard.nodes.close().await;
}

/// A server that sees many refused logins in a row blocks this computer.
#[tokio::test(flavor = "multi_thread")]
async fn an_action_that_waits_does_not_repeat_a_refused_login() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let mut sshd = Sshd::start(dir.path());
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let plan = desk.plan(&["aurora"], json!({"do": "ban", "target": "198.51.100.7", "secs": 600})).await;
    sshd.freeze();
    let engine = Arc::clone(&desk.engine);
    let running = tokio::spawn(async move { engine.run(plan["id"].as_str().unwrap()).await.unwrap() });
    dashboard.wait("aurora", "away", 40, |n| n.link != Link::Live).await;
    sshd.stop();
    fs::write(dir.path().join("authorized_keys"), "").unwrap();
    sshd.restart();
    let out = running.await.unwrap().remove(0);
    assert_eq!((out.status, &*out.text), (Status::Failed, "The node does not answer. Nothing was done."));
    assert_eq!(sshd.refused(), 1);
    dashboard.nodes.close().await;
}

/// Later actions on the node wait for this one, unblocking too.
#[tokio::test(flavor = "multi_thread")]
async fn a_haldir_that_answers_now_and_then_does_not_hold_an_action_for_ever() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let starts = dir.path().join("starts");
    fs::write(&starts, "").unwrap();
    let mut sshd = Sshd::start(dir.path());
    // It says it told Haldir, and did not.
    sshd.programs(&[("systemctl", &systemctl(&bin, &haldir, &starts, "true")), ("sudo", SUDO)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let reload = json!({"do": "reload"});
    let running = tokio::spawn(async move { desk.run(&["aurora"], reload).await.remove(0) });
    tokio::time::sleep(Duration::from_secs(3)).await;
    let began = Instant::now();
    while !running.is_finished() {
        assert!(began.elapsed() < Duration::from_secs(90), "it never ends");
        for (frozen, secs) in [(true, 12), (false, 7)] {
            haldir.freeze(frozen);
            tokio::time::sleep(Duration::from_secs(secs)).await;
        }
    }
    let out = running.await.unwrap();
    assert_eq!(out.status, Status::Unconfirmed, "{}", out.text);
    dashboard.nodes.close().await;
}

/// A server under load answers a question with an error now and then. The order was given by then.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_that_fails_after_a_restart_is_asked_again() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let (starts, slow) = (dir.path().join("starts"), dir.path().join("slow"));
    fs::write(&starts, "").unwrap();
    let mut sshd = Sshd::start(dir.path());
    let restart = format!("echo x >> {}; touch {}", starts.display(), slow.display());
    let systemctl = format!(
        "case \"$*\" in show*Job*) if rm {} 2>/dev/null; then\n\
           echo 'Failed to get properties: Connection timed out' >&2; exit 1; fi;; esac\n{}",
        slow.display(),
        systemctl(&bin, &haldir, &starts, &restart)
    );
    sshd.programs(&[("systemctl", &systemctl), ("sudo", SUDO)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let said = desk.ends("aurora", json!({"do": "restart"}), Status::Done).await;
    assert_eq!(said, "It is running again.");
    assert!(!slow.exists(), "the question never failed");
    dashboard.nodes.close().await;
}

/// The change goes on by itself: one question that is refused meanwhile says nothing about it. The
/// service here has no way to reload, so Haldir itself gets the signal.
#[tokio::test(flavor = "multi_thread")]
async fn a_question_refused_during_a_change_does_not_fail_it() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let (starts, no) = (dir.path().join("starts"), dir.path().join("no"));
    fs::write(&starts, "").unwrap();
    fs::write(&no, "").unwrap();
    let systemctl = format!(
        "case \"$*\" in *CanReload*) echo CanReload=no; exit;; reload*) exit 1;; esac\n{}",
        systemctl(&bin, &haldir, &starts, "true")
    );
    // Says no once, to who asks how the change goes.
    let sudo = format!(
        "while [ \"$1\" != -- ]; do shift; done; shift\n\
         i={dir}/in.$$; cat > $i\n\
         if grep -q 'echo nothing' $i && rm {no} 2>/dev/null; then echo 'sudo: try later' >&2; exit 1; fi\n\
         exec \"$@\" < $i",
        dir = dir.path().display(),
        no = no.display()
    );
    let mut sshd = Sshd::start(dir.path());
    let runuser = "shift 3; exec \"$@\"";
    sshd.programs(&[("systemctl", &systemctl), ("sudo", &sudo), ("runuser", runuser)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let said = desk.ends("aurora", json!({"do": "observe"}), Status::Done).await;
    assert!(said.starts_with("Active now."), "{said}");
    assert!(!no.exists(), "the question never failed");
    assert!(fs::read_to_string(&haldir.config).unwrap().contains("shadow_mode = true"));
    desk.ends("aurora", json!({"do": "reload"}), Status::Done).await;
    dashboard.nodes.close().await;
}

/// Haldir reads its whole file, whatever it is told to read it for.
#[tokio::test(flavor = "multi_thread")]
async fn a_decoy_does_not_start_to_enforce_in_silence() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let text = fs::read_to_string(&haldir.config).unwrap();
    fs::write(&haldir.config, text.replace("shadow_mode = false", "shadow_mode = true")).unwrap();
    haldir.reload();
    let _sshd = Sshd::start(dir.path());
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    dashboard.wait("aurora", "observing", 20, |n| n.shadow == Some(true)).await;
    // Asked once more after a connection: from here on only the file changes.
    tokio::time::sleep(Duration::from_secs(3)).await;
    // Somebody wrote this for later.
    fs::write(&haldir.config, &text).unwrap();
    let decoy = json!({"do": "new_canary", "kind": "route"});
    let warnings = desk.plan(&["aurora"], decoy.clone()).await["steps"][0]["warnings"].to_string();
    assert!(warnings.contains("It only observes now. With this it starts to stop"), "{warnings}");
    let ban = json!({"do": "ban", "target": "203.0.113.7", "secs": 900});
    let warnings = desk.plan(&["aurora"], ban).await["steps"][0]["warnings"].to_string();
    assert!(!warnings.contains("With this it"), "{warnings}");

    let out = desk.run(&["aurora"], decoy).await;
    assert_eq!(out[0].status, Status::Done, "{}", out[0].text);
    // Long before the next look, which takes a minute.
    dashboard.wait("aurora", "enforcing", 10, |n| n.shadow == Some(false) && !n.unread).await;
    dashboard.nodes.close().await;
}

/// After a break-in a node has to go at once, whatever is wrong with its certificate here. The others
/// must refuse that certificate, so without its number they say what is missing.
#[tokio::test(flavor = "multi_thread")]
async fn a_node_leaves_the_mesh_also_when_its_certificate_is_damaged() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let text = fs::read_to_string(&haldir.config).unwrap();
    let peer = |n: u8| format!("\"https://192.0.2.{n}:9092/_haldir/ingest/peer-sync\"");
    let urls = format!("[enforce]\npeer_urls = [{}, {}]\n", peer(3), peer(4));
    fs::write(&haldir.config, text.replacen("[enforce]\n", &urls, 1)).unwrap();
    let programs = dir.path().join(".haldir/bin");
    fs::create_dir_all(&programs).unwrap();
    std::os::unix::fs::symlink(fs::canonicalize(&bin).unwrap(), programs.join("haldir")).unwrap();
    let member = |node: &str, n: u8| {
        serde_json::from_value::<Member>(json!({"node": node, "address": format!("192.0.2.{n}")})).unwrap()
    };
    Keys::new(dir.path()).make(&[member("aurora", 2), member("cirrus", 3)]).await.unwrap();
    for name in ["aurora", "cirrus"] {
        fs::write(dir.path().join(format!(".haldir/mesh/{name}.crt")), "damaged").unwrap();
    }
    let _sshd = Sshd::start(dir.path());
    let (dashboard, mut desk) = far_desk(dir.path(), &haldir).await;
    desk.engine = Arc::new(Engine::new(dashboard.fleet.clone(), Some(dir.path())));
    let step = async |node: &str, n: u8| {
        let action = json!({"do": "unlink", "node": node, "address": format!("192.0.2.{n}")});
        desk.plan(&["aurora"], action).await["steps"][0].clone()
    };
    let leaves = step("aurora", 2).await;
    let says = leaves.to_string();
    assert!(says.contains("It leaves the mesh") && !says.contains("the number of"), "{says}");
    let stays = step("cirrus", 3).await;
    assert!(stays["problem"].as_str().unwrap().contains("annot read the number of"), "{stays}");
    dashboard.nodes.close().await;
}

/// The service of Haldir 0.3.15 and later asks Haldir how the reload went, and fails when it did not
/// take the file. What systemd says about that only names the log.
#[tokio::test(flavor = "multi_thread")]
async fn a_reload_that_haldir_refuses_is_told_in_its_own_words() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let starts = dir.path().join("starts");
    fs::write(&starts, "").unwrap();
    let systemctl = format!(
        "case \"$*\" in reload*)\n\
           {bin} reload --config {config} --pid $(pgrep -f 'run --quiet --config {config}') >/dev/null 2>&1 && exit 0\n\
           echo 'Job for haldir.service failed because the control process exited with error code.' >&2\n\
           echo 'See \"systemctl status haldir.service\" and \"journalctl -xeu haldir.service\" for details.' >&2\n\
           exit 1;; esac\n{}",
        systemctl(&bin, &haldir, &starts, "true"),
        bin = bin.display(),
        config = haldir.config.display(),
    );
    let journalctl = format!("cat {}", haldir.config.with_extension("said").display());
    let mut sshd = Sshd::start(dir.path());
    sshd.programs(&[("systemctl", &systemctl), ("journalctl", &journalctl), ("sudo", SUDO)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    desk.ends("aurora", json!({"do": "reload"}), Status::Done).await;
    fs::rename(dir.path().join("data/haldir-node.key"), dir.path().join("data/away.key")).unwrap();
    let said = desk.ends("aurora", json!({"do": "reload"}), Status::Failed).await;
    assert!(said.contains("missing canary secret"), "{said}");
    dashboard.nodes.close().await;
}

/// Somebody saved a mistake between the plan and the yes, or while other nodes had their turn. A Haldir
/// that runs must not be stopped for a file it cannot start with.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_broke_after_the_plan_does_not_stop_haldir() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let starts = dir.path().join("starts");
    fs::write(&starts, "").unwrap();
    let restart = format!("echo x >> {}", starts.display());
    let mut sshd = Sshd::start(dir.path());
    sshd.programs(&[("systemctl", &systemctl(&bin, &haldir, &starts, &restart)), ("sudo", SUDO)]);
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let plan = desk.plan(&["aurora"], json!({"do": "restart"})).await;
    assert!(plan["steps"][0]["problem"].is_null(), "{plan}");
    let text = fs::read_to_string(&haldir.config).unwrap();
    fs::write(&haldir.config, format!("nonsense = 1\n{text}")).unwrap();
    let out = desk.engine.run(plan["id"].as_str().unwrap()).await.unwrap().remove(0);
    assert_eq!(fs::read_to_string(&starts).unwrap(), "", "it was restarted: {}", out.text);
    assert!(out.status == Status::Failed && out.text.contains("line 1: unknown field"), "{}", out.text);
    assert!(out.text.ends_with("Nothing was done."), "{}", out.text);
    dashboard.nodes.close().await;
}

/// The address this dashboard comes from must not end behind the firewall of a node.
#[tokio::test(flavor = "multi_thread")]
async fn a_firewall_does_not_cut_off_this_dashboard() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let starts = dir.path().join("starts");
    fs::write(&starts, "").unwrap();
    let mut sshd = Sshd::start(dir.path());
    sshd.programs(&[("systemctl", &systemctl(&bin, &haldir, &starts, "true")), ("sudo", SUDO)]);
    let text = fs::read_to_string(&haldir.config).unwrap();
    let walls = text.replace("firewall_backend = \"none\"", "firewall_backend = \"pf\"");
    let walls = walls.replace("firewall_dry_run = true", "firewall_dry_run = false");
    let mine = walls.replace("allowlist_cidrs = []", "allowlist_cidrs = [\"127.0.0.1/32\"]");
    assert!(mine.contains("127.0.0.1/32") && walls.contains("dry_run = false") && walls.contains("\"pf\""));
    let (dashboard, desk) = far_desk(dir.path(), &haldir).await;
    let problem = async |config: &str, version: &str, action: Value| {
        fs::write(&haldir.config, config).unwrap();
        dashboard.fleet.update_node("aurora", |n| (n.unread, n.version) = (true, Some(version.into())));
        let step = desk.plan(&["aurora"], action).await["steps"][0].take();
        step["problem"].as_str().unwrap_or_default().to_owned()
    };

    // Before 0.3.8 the firewall got the whole network, whoever was never blocked inside it.
    let ban = json!({"do": "ban", "target": "127.0.0.0/8", "secs": 600});
    assert!(problem(&walls, "0.3.18", ban.clone()).await.contains("would cut the connection"));
    assert_eq!(problem(&mine, "0.3.18", ban.clone()).await, "");
    let why = problem(&mine, "0.3.7", ban).await;
    assert!(why.contains("would cut the connection") && why.contains("0.3.8"), "{why}");

    // Somebody turned the firewall on in the file, and Haldir has not read it yet.
    let blocked = || {
        let ban = haldir_dashboard::model::Ban {
            node: Arc::from("aurora"),
            session: None,
            kind: "cidr".into(),
            target: "127.0.0.0/8".into(),
            verdict: haldir_dashboard::model::Verdict::Dropped,
            expires: None,
        };
        dashboard.fleet.set_bans("aurora", vec![ban]);
    };
    blocked();
    let why = problem(&walls, "0.3.18", json!({"do": "restart"})).await;
    assert!(why.contains("would cut the connection"), "{why}");
    blocked();
    assert_eq!(problem(&mine, "0.3.18", json!({"do": "restart"})).await, "");
    blocked();
    assert_eq!(problem(&text, "0.3.18", json!({"do": "restart"})).await, "");
    // There "never block" does not help, so nobody is told to do what they are doing.
    blocked();
    let why = problem(&walls, "0.3.7", json!({"do": "allow", "target": "127.0.0.1"})).await;
    assert!(why.contains("Unblock it first") && !why.contains("never block 127.0.0.1"), "{why}");
    dashboard.nodes.close().await;
}
