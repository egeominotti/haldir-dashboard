//! A node behind a real sshd on loopback, with a real Haldir. Nothing here touches `~/.ssh`.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use haldir_dashboard::config::{self, Host, NodeConfig};
use haldir_dashboard::model::Link;
use haldir_dashboard::source::ReadCommand;
use support::{Dashboard, Haldir, Sshd, configure, haldir_bin, temp_dir, version};

fn numbers(to: usize) -> Vec<usize> {
    (0..to).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_connection_comes_back_without_losing_or_repeating_events() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    let mut sshd = Sshd::start(dir.path());
    configure(dir.path(), "aurora", &haldir);
    (0..5).for_each(|n| haldir.attack(n));

    let dashboard = Dashboard::open(dir.path()).await;
    let first = dashboard.live("aurora").await;
    assert_eq!(
        (first.version.as_deref(), first.mode.as_deref()),
        (Some(&*version(&bin)), Some("standalone"))
    );
    assert_eq!(dashboard.attacks(5).await, numbers(5), "what happened before is loaded");
    haldir.attack(5);
    assert_eq!(dashboard.attacks(6).await, numbers(6));
    dashboard.wait("aurora", "listing bans", 10, |n| n.bans == Some(6)).await;
    let doctor = dashboard.ask("aurora", ReadCommand::Doctor).await.unwrap();
    assert!(doctor["checks"].as_array().unwrap().len() > 3);

    sshd.stop();
    let stale = dashboard.wait("aurora", "stale", 20, |n| n.link == Link::Stale).await;
    assert!(stale.error.unwrap().ends_with("Trying again."));
    assert!(dashboard.ask("aurora", ReadCommand::Doctor).await.is_err());
    // Enough to rotate the log several times while nobody reads it.
    (6..60).for_each(|n| haldir.attack(n));
    sshd.restart();
    let back = dashboard.live("aurora").await;
    assert_eq!(dashboard.attacks(60).await, numbers(60), "each event exactly once");
    assert_eq!(back.history_from, first.history_from, "nothing is missing");
    (60..70).for_each(|n| haldir.attack(n));
    assert_eq!(dashboard.attacks(70).await, numbers(70));

    // Haldir stops while ssh still works.
    haldir.stop();
    let stopped = dashboard.wait("aurora", "stale", 20, |n| n.link == Link::Stale).await;
    assert!(stopped.error.unwrap().contains("systemctl status haldir"));
    haldir.restart();
    assert_eq!(dashboard.live("aurora").await.error, None);
    haldir.attack(70);
    assert_eq!(dashboard.attacks(71).await, numbers(71));
    dashboard.nodes.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_haldir_that_hangs_is_not_an_unreachable_server() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let _sshd = Sshd::start(dir.path());
    configure(dir.path(), "aurora", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("aurora").await;
    haldir.freeze(true);
    let view = dashboard.wait("aurora", "hanging", 40, |n| n.stopped).await;
    assert!(view.error.unwrap().starts_with("Haldir runs on `aurora` and does not answer. Look at"));
    haldir.freeze(false);
    assert!(!dashboard.live("aurora").await.stopped);
    dashboard.nodes.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mistake_in_its_configuration_does_not_hide_a_node() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    let _sshd = Sshd::start(dir.path());
    configure(dir.path(), "aurora", &haldir);
    haldir.attack(0);
    let good = fs::read_to_string(&haldir.config).unwrap();
    let line = good.lines().count() + 1;
    for mistake in ["[storage", "nonsense = 3", "x = \"open"] {
        fs::write(&haldir.config, format!("{}\n{mistake}\n", good.trim_end())).unwrap();
        let dashboard = Dashboard::open(dir.path()).await;
        let view = dashboard.live("aurora").await;
        assert_eq!(view.broken, Some(format!("line {line}")), "{mistake}");
        assert_eq!(view.mode.as_deref(), Some("standalone"));
        assert!(view.disk.is_some_and(|d| d.free > 0) && view.live_events);
        dashboard.attacks(1).await;
        // The way out is the page itself.
        let source = dashboard.source("aurora").await;
        assert!(source.read_config().await.unwrap().contains(mistake));
        haldir.stop();
        let view = dashboard.wait("aurora", "stopped", 20, |n| n.stopped).await;
        assert!(view.error.unwrap().contains(&format!("a mistake: line {line}. Repair it first.")));
        dashboard.nodes.close().await;
        fs::write(&haldir.config, &good).unwrap();
        haldir.restart();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_needs_a_person_says_what_to_do() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let sshd = Sshd::start(dir.path());
    configure(dir.path(), "aurora", &haldir);
    let problem = async |says: &[&str]| {
        let began = Instant::now();
        let dashboard = Dashboard::open(dir.path()).await;
        let view = dashboard.wait("aurora", "an error", 20, |n| n.link == Link::Error).await;
        let text = view.error.unwrap();
        assert!(says.iter().all(|s| text.contains(s)), "{text}");
        assert!(began.elapsed() < Duration::from_secs(10), "it must not hang");
        let probe = dashboard.nodes.probe("aurora").await.unwrap();
        assert_eq!((probe.ok, probe.error), (false, Some(text)));
        dashboard.nodes.close().await;
    };
    let key = dir.path().join("id");
    let key = key.to_str().unwrap();

    sshd.known_hosts("");
    problem(&["not a known host yet", "ssh -F ", " aurora`"]).await;
    let other = fs::read_to_string(dir.path().join("id.pub")).unwrap();
    sshd.known_hosts(&format!("[127.0.0.1]:{} {other}", sshd.port));
    problem(&["changed", &format!("known_hosts -R '[127.0.0.1]:{}'`", sshd.port)]).await;
    sshd.trust();

    let lock = |old: &str, new: &str| {
        let status = Command::new("ssh-keygen").args(["-q", "-p", "-P", old, "-N", new, "-f", key]).status();
        assert!(status.unwrap().success());
    };
    lock("", "a passphrase");
    problem(&["locked by a passphrase", &format!("`ssh-add {key}`")]).await;
    lock("a passphrase", "");
    let allowed = dir.path().join("authorized_keys");
    fs::write(&allowed, "").unwrap();
    problem(&["refused the login"]).await;
    fs::write(&allowed, &other).unwrap();

    let toml = dir.path().join(".haldir/dashboard.toml");
    let good = fs::read_to_string(&toml).unwrap();
    fs::write(&toml, good.replace("haldir.toml", "missing.toml")).unwrap();
    problem(&["configuration of Haldir on `aurora` cannot be read", "No such file"]).await;
    fs::write(&toml, good + "user = \"nobody-here\"\n").unwrap();
    // As root this is `runuser`, otherwise `sudo`; both say who is missing.
    problem(&["nobody-here", "`aurora`"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_is_added_without_a_restart() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let _sshd = Sshd::start(dir.path());
    configure(dir.path(), "aurora", &haldir);
    let toml = dir.path().join(".haldir/dashboard.toml");
    let whole = fs::read_to_string(&toml).unwrap();
    // The user already wrote where Haldir is, under a name ssh does not know yet.
    fs::write(&toml, whole.replace("aurora", "later")).unwrap();
    let dashboard = Dashboard::open(dir.path()).await;
    assert_eq!(dashboard.nodes.hosts().last().map(String::as_str), Some("aurora"));
    let probe = dashboard.nodes.probe("aurora").await.unwrap();
    // A computer can have a Haldir of its own, as a service.
    let here = Command::new("systemctl").args(["show", "haldir", "-p", "LoadState"]).output();
    if !here.is_ok_and(|said| said.stdout.starts_with(b"LoadState=loaded")) {
        assert!(probe.error.unwrap().contains("no `haldir` service"));
    }
    assert!(dashboard.nodes.probe("-oProxyCommand=x").await.is_err());

    let config = dir.path().join("ssh_config");
    let text = fs::read_to_string(&config).unwrap();
    fs::write(&config, text.replace("Host aurora", "Host aurora later")).unwrap();
    let probe = dashboard.nodes.probe("later").await.unwrap();
    assert_eq!(
        (probe.ok, probe.version.as_deref(), probe.shadow),
        (true, Some(&*version(&bin)), Some(false))
    );
    assert!(dashboard.nodes.add(&["aurora".into(), "later".into()]).await.is_ok());
    dashboard.wait("later", "live", 10, |n| n.link == Link::Live).await;
    dashboard.wait("aurora", "an error", 10, |n| n.link == Link::Error).await;
    assert!(fs::read_to_string(&toml).unwrap().ends_with("[[nodes]]\nhost = \"aurora\"\n"));
    assert_eq!(fs::metadata(&toml).unwrap().permissions().mode() & 0o777, 0o600);

    // `aurora` learns where Haldir is, and `later` goes away with all it brought.
    let node = config::load(&toml).unwrap().nodes.into_iter().find(|n| n.host.as_str() == "later").unwrap();
    let moved = NodeConfig { host: Host::parse("aurora").unwrap(), ..node };
    assert!(dashboard.nodes.update(&moved).await.is_ok());
    dashboard.wait("aurora", "live", 10, |n| n.link == Link::Live).await;
    let count = connections(dir.path());
    assert!(dashboard.nodes.remove("later").await.is_ok() && dashboard.nodes.remove("-x").await.is_err());
    assert!(!dashboard.fleet.has_node("later") && dashboard.fleet.has_node("aurora"));
    assert_eq!(config::load(&toml).unwrap().nodes, [moved]);
    wait("the connection of a removed node closes", || connections(dir.path()) < count);
}

struct Program(Child);

impl Program {
    fn start(home: &Path) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_haldir-dashboard"));
        command.args(["--no-open", "--port", "0"]).env("HOME", home).stdout(Stdio::null());
        Self(command.spawn().unwrap())
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Control sockets below the directory of running dashboards.
fn sockets(home: &Path) -> Vec<PathBuf> {
    let dirs = fs::read_dir(home.join(".haldir/run")).into_iter().flatten().flatten();
    let files = dirs.flat_map(|d| fs::read_dir(d.path()).into_iter().flatten().flatten());
    files.map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == "ctl")).collect()
}

/// ssh processes using a socket below this directory.
fn connections(home: &Path) -> usize {
    let out =
        Command::new("pgrep").args(["-f", &format!("{}/.haldir/run/.* -N -T", home.display())]).output();
    String::from_utf8_lossy(&out.unwrap().stdout).lines().count()
}

fn wait(what: &str, ok: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    while !ok() {
        assert!(Instant::now() < end, "never: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_crash_leaves_nothing_behind_for_long() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let home = dir.path();
    let haldir = Haldir::start(&bin, home);
    let _sshd = Sshd::start(home);
    configure(home, "aurora", &haldir);

    let mut crashed = Program::start(home);
    wait("connected", || sockets(home).len() == 1);
    let left = sockets(home);
    crashed.0.kill().unwrap();
    crashed.0.wait().unwrap();
    assert_eq!((sockets(home), connections(home)), (left.clone(), 1), "a killed dashboard cannot clean up");

    let mut second = Program::start(home);
    wait("connected again", || sockets(home).iter().any(|s| *s != left[0]));
    wait("the old connection is gone", || connections(home) == 1 && !left[0].exists());
    // Another one running at the same time is not a leftover.
    let kept = sockets(home);
    let _third = Program::start(home);
    wait("both connected", || connections(home) == 2);
    assert!(kept[0].exists());

    let pid = second.0.id().to_string();
    assert!(Command::new("kill").arg(&pid).status().unwrap().success());
    assert!(second.0.wait().unwrap().success(), "a polite kill is a normal end");
    wait("its connection is closed", || connections(home) == 1);
    assert!(!kept[0].parent().unwrap().exists());
}

#[test]
fn a_broken_configuration_stops_the_program_with_a_sentence() {
    let dir = temp_dir();
    fs::create_dir(dir.path().join(".haldir")).unwrap();
    let toml = dir.path().join(".haldir/dashboard.toml");
    fs::write(&toml, "nodes = 3").unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_haldir-dashboard"));
    let out = command.args(["--no-open", "--port", "0"]).env("HOME", dir.path()).output().unwrap();
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("dashboard.toml has a mistake"), "{text}");
    assert_eq!(fs::read_to_string(&toml).unwrap(), "nodes = 3");
}
