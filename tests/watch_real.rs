//! `haldir-dashboard watch` from end to end: the real program, a real Haldir behind a real sshd,
//! and a receiver on this computer. Services and notifications are stand-ins that note how they
//! were called, so nothing is installed or shown.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use haldir_dashboard::model::now_ms;
use haldir_dashboard::watch::decide::Limits;
use haldir_dashboard::watch::service::Manager;
use support::receiver::Receiver;
use support::{Haldir, Sshd, configure, free_port, haldir_bin, temp_dir};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// Appends to the settings, as a person would.
fn append(home: &Path, text: &str) {
    let path = home.join(".haldir/dashboard.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = fs::OpenOptions::new().create(true).append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

async fn next(receiver: &Receiver, what: &str) -> serde_json::Value {
    let end = Instant::now() + Duration::from_secs(40);
    while receiver.count() == 0 {
        assert!(Instant::now() < end, "never: {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let mut got = receiver.take();
    assert_eq!(got.len(), 1, "one message for {what}");
    got.remove(0).body
}

const LIMITS: Limits = Limits { grace: 6_000, steady: 2_000 };

fn start(home: &Path) -> (oneshot::Sender<()>, JoinHandle<Result<(), String>>) {
    let (stop, stopped) = oneshot::channel::<()>();
    let home = home.to_path_buf();
    (stop, tokio::spawn(async move { haldir_dashboard::watch::run(&home, LIMITS, stopped).await }))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_real_node_that_stops_and_returns_is_told_once_each() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let home = dir.path();
    let mut haldir = Haldir::start(&bin, home);
    let mut sshd = Sshd::start(home);
    configure(home, "aurora", &haldir);
    let receiver = Receiver::start();
    append(home, &format!("[alerts]\nwebhook = \"{}\"\n", receiver.url("hook")));

    let (stop, task) = start(home);
    tokio::time::sleep(Duration::from_secs(8)).await;
    assert_eq!(receiver.count(), 0, "a healthy node is silent");
    let second = haldir_dashboard::watch::run(home, LIMITS, std::future::pending::<()>()).await;
    assert!(second.unwrap_err().contains("already running"));
    haldir.stop();
    let stopped = next(&receiver, "Haldir stopped").await;
    assert_eq!(
        (stopped["kind"].as_str(), stopped["node"].as_str()),
        (Some("haldir_stopped"), Some("aurora"))
    );
    sshd.stop();
    assert_eq!(next(&receiver, "server gone").await["kind"], "node_unreachable");

    // A new watcher knows what the old one said.
    let _ = stop.send(());
    task.await.unwrap().unwrap();
    let left = fs::read_dir(home.join(".haldir/run")).unwrap().flatten();
    assert_eq!(left.filter(|e| e.path().is_dir()).count(), 0, "its connections are gone");
    let (stop, task) = start(home);
    tokio::time::sleep(Duration::from_secs(8)).await;
    let again: Vec<_> = receiver.take().into_iter().map(|got| got.body).collect();
    assert!(again.is_empty(), "no repeats after a restart: {again:?}");
    sshd.restart();
    haldir.restart();
    let back = next(&receiver, "back").await;
    assert_eq!(back["kind"], "node_back");
    assert!(back["text"].as_str().unwrap().contains("Nobody was watching for part"));
    let _ = stop.send(());
    task.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn new_settings_are_used_without_a_restart() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let home = dir.path();
    let mut haldir = Haldir::start(&bin, home);
    let _sshd = Sshd::start(home);
    configure(home, "aurora", &haldir);
    // It starts before there is somewhere to send, and waits.
    let (stop, task) = start(home);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let receiver = Receiver::start();
    append(home, &format!("[alerts]\nwebhook = \"{}\"\n", receiver.url("hook")));
    tokio::time::sleep(Duration::from_secs(7)).await;
    haldir.stop();
    assert_eq!(next(&receiver, "stopped").await["kind"], "haldir_stopped");
    let _ = stop.send(());
    task.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mistake_in_the_settings_does_not_end_the_watch() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let home = dir.path();
    let mut haldir = Haldir::start(&bin, home);
    let _sshd = Sshd::start(home);
    configure(home, "aurora", &haldir);
    let receiver = Receiver::start();
    append(home, &format!("[alerts]\nwebhook = \"{}\"\n", receiver.url("hook")));
    let (stop, task) = start(home);
    tokio::time::sleep(Duration::from_secs(6)).await;
    let file = home.join(".haldir/dashboard.toml");
    let good = fs::read_to_string(&file).unwrap();
    append(home, "desktop = perhaps\n");
    let told = next(&receiver, "a mistake").await;
    assert_eq!((told["kind"].as_str(), told["node"].as_str()), (Some("settings_broken"), None));
    haldir.stop();
    assert_eq!(next(&receiver, "stopped").await["kind"], "haldir_stopped", "it still watches");
    fs::write(&file, good).unwrap();
    haldir.restart();
    assert_eq!(next(&receiver, "back").await["kind"], "node_back");
    let _ = stop.send(());
    task.await.unwrap().unwrap();
}

/// Programs that only write down their arguments.
fn stand_ins(dir: &Path) -> PathBuf {
    let bin = dir.join("stand ins & more");
    fs::create_dir_all(&bin).unwrap();
    for name in ["osascript", "notify-send", "launchctl", "systemctl"] {
        let script = format!(
            "#!/bin/sh\n[ ! -e '{0}/fail' ] || {{ echo 'not today' >&2; exit 5; }}\nfor a in {name} \"$@\"; do \
             printf '%s|' \"$a\"; done >>'{0}/calls'\necho >>'{0}/calls'\n",
            dir.display()
        );
        fs::write(bin.join(name), script).unwrap();
        fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

fn program(home: &Path, bin: &Path, args: &[&str]) -> Output {
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let mut command = Command::new(env!("CARGO_BIN_EXE_haldir-dashboard"));
    command.arg("watch").args(args).env("HOME", home).env("PATH", path).env_remove("XDG_CONFIG_HOME");
    command.stdin(Stdio::null()).output().unwrap()
}

fn said(output: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr))
}

#[test]
fn the_test_message_says_what_failed() {
    let dir = temp_dir();
    let (home, bin) = (dir.path(), stand_ins(dir.path()));
    let nowhere = program(home, &bin, &["--test"]);
    assert!(!nowhere.status.success() && said(&nowhere).contains("[alerts]"));

    let receiver = Receiver::start();
    append(home, &format!("[alerts]\ndesktop = true\nwebhook = \"{}\"\n", receiver.url("SECRETHOOK")));
    let good = program(home, &bin, &["--test"]);
    assert!(good.status.success(), "{}", said(&good));
    assert_eq!(said(&good), "a webhook: sent\nthis desktop: sent\n");
    assert!(receiver.take()[0].body["text"].as_str().unwrap().contains("This is a test"));
    let calls = fs::read_to_string(home.join("calls")).unwrap();
    assert!(calls.contains("|Haldir|This is a test"), "{calls}");

    receiver.answer(404, "no_service", Duration::ZERO);
    fs::write(home.join("fail"), "").unwrap();
    let bad = program(home, &bin, &["--test"]);
    assert_eq!(bad.status.code(), Some(1));
    let text = said(&bad);
    assert!(text.contains("a webhook: not sent, it answered 404: no_service"), "{text}");
    assert!(text.contains("this desktop: not sent") && text.contains("not today"), "{text}");
    assert!(!text.contains("SECRETHOOK"));
    assert!(!program(home, &bin, &["--tset"]).status.success());
}

#[test]
fn the_service_is_installed_replaced_and_removed_without_sudo() {
    let dir = temp_dir();
    let home = dir.path().join("a <home> & 100%");
    fs::create_dir_all(&home).unwrap();
    let bin = stand_ins(dir.path());
    let refused = program(&home, &bin, &["--install"]);
    assert!(!refused.status.success() && said(&refused).contains("no nodes"), "{}", said(&refused));
    // This computer, so that nothing is contacted.
    append(&home, "[[nodes]]\nhost = \"localhost\"\n");
    assert!(said(&program(&home, &bin, &["--install"])).contains("nowhere to send"));
    append(&home, "[alerts]\ndesktop = true\n");
    // The program runs without XDG_CONFIG_HOME, which this test may have.
    let file = Manager::here().file(&home);
    let file = match cfg!(target_os = "macos") {
        true => file,
        false => home.join(".config/systemd/user").join(file.file_name().unwrap()),
    };
    assert!(!file.exists() && !dir.path().join("calls").exists(), "nothing happens before it can work");

    for _ in 0..2 {
        let done = program(&home, &bin, &["--install"]);
        assert!(done.status.success(), "{}", said(&done));
        assert!(said(&done).contains(file.to_str().unwrap()));
        // There is no Haldir here, and it says so before the first alert is missed.
        assert!(said(&done).contains("localhost: cannot be watched. There is no"), "{}", said(&done));
    }
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.contains("stand ins &amp; more") || text.contains("stand ins & more"));
    if cfg!(target_os = "macos") {
        let lint = Command::new("plutil").arg("-lint").arg(&file).output().unwrap();
        assert!(lint.status.success(), "{}", said(&lint));
        let read = |key: &str| {
            let out = Command::new("plutil").args(["-extract", key, "raw", "-o", "-"]).arg(&file).output();
            String::from_utf8(out.unwrap().stdout).unwrap().trim().to_owned()
        };
        assert_eq!(read("ProgramArguments.0"), env!("CARGO_BIN_EXE_haldir-dashboard"));
        assert_eq!(read("ProgramArguments.1"), "watch");
        assert_eq!(read("StandardOutPath"), format!("{}/.haldir/watch.log", home.display()));
        let calls = fs::read_to_string(dir.path().join("calls")).unwrap();
        assert!(calls.contains("launchctl|bootout|gui/") && calls.contains("launchctl|bootstrap|gui/"));
    }
    let others = fs::read_dir(file.parent().unwrap()).unwrap().count();
    assert_eq!(others, 1, "no temporary file is left");

    // Whatever the service manager says, one that still watches is not called gone.
    let lock = fs::File::create(home.join(".haldir/watch.lock")).unwrap();
    lock.lock().unwrap();
    let stays = program(&home, &bin, &["--uninstall"]);
    assert!(
        !stays.status.success() && said(&stays).contains("still run on this computer"),
        "{}",
        said(&stays)
    );
    drop(lock);
    assert!(program(&home, &bin, &["--install"]).status.success());
    if cfg!(target_os = "linux") {
        fs::write(dir.path().join("fail"), "").unwrap();
        let alone = program(&home, &bin, &["--uninstall"]);
        assert!(!alone.status.success() && said(&alone).contains("nothing was removed"), "{}", said(&alone));
        assert!(file.exists());
        fs::remove_file(dir.path().join("fail")).unwrap();
    }
    let gone = program(&home, &bin, &["--uninstall"]);
    assert!(gone.status.success() && !file.exists());
    assert!(home.join(".haldir/dashboard.toml").exists());
    let again = program(&home, &bin, &["--uninstall"]);
    assert!(again.status.success() && said(&again).contains("not installed"));

    fs::write(dir.path().join("fail"), "").unwrap();
    let failed = program(&home, &bin, &["--install"]);
    assert!(!failed.status.success() && said(&failed).contains("not today"), "{}", said(&failed));
}

#[test]
fn a_systemd_unit_keeps_unusual_paths_intact() {
    // Tried with systemd 252. It takes `$$` for two of them here, and nothing makes it accept a quote.
    let unit = Manager::Systemd.render("/home/a b/100%/$x/haldir-dashboard", "/home/a b", "/usr/bin:/o\"p");
    assert!(unit.contains("ExecStart=\"/home/a b/100%%/$x/haldir-dashboard\" watch\n"), "{unit}");
    for (path, can) in
        [("/home/a b/$x%/h", true), ("/o'neill/h", false), ("/a\"b/h", false), ("/a\\b/h", false)]
    {
        assert_eq!(Manager::Systemd.can_start(path), can, "{path}");
        assert!(Manager::Launchd.can_start(path));
    }
    assert!(unit.contains("Environment=\"PATH=/usr/bin:/o\\\"p\"\n"));
}

/// The program with one message to send, about a node that nobody listens for.
fn with_a_message(home: &Path, receiver: &Receiver) {
    fs::write(
        home.join("ssh_config"),
        format!("Host aurora\n  HostName 127.0.0.1\n  Port {}\n", free_port()),
    )
    .unwrap();
    append(
        home,
        &format!(
            "ssh_config = \"{}/ssh_config\"\n[[nodes]]\nhost = \"aurora\"\n[alerts]\nwebhook = \"{}\"\n",
            home.display(),
            receiver.url("hook")
        ),
    );
    let waiting = serde_json::json!({ "waiting": [
        { "at": now_ms(), "kind": "node_back", "node": "aurora", "text": "aurora is back." }
    ] });
    fs::write(home.join(".haldir/alerts.json"), waiting.to_string()).unwrap();
}

/// In a group of its own, as a shell starts it.
fn in_background(home: &Path) -> Child {
    let mut command = Command::new("sh");
    // As `nohup` starts it. The shell becomes the program, with the same number.
    command.args(["-c", "trap '' HUP; exec \"$0\" watch", env!("CARGO_BIN_EXE_haldir-dashboard")]);
    command.env("HOME", home).process_group(0);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
}

fn signal(name: &str, target: &str) {
    assert!(Command::new("kill").args([name, "--", target]).status().unwrap().success());
}

fn arrives(receiver: &Receiver) {
    let end = Instant::now() + Duration::from_secs(20);
    while receiver.count() == 0 {
        assert!(Instant::now() < end, "never sent");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_message_on_its_way_is_not_sent_again_after_ctrl_c() {
    let dir = temp_dir();
    let receiver = Receiver::start();
    receiver.answer(200, "ok", Duration::from_secs(2));
    with_a_message(dir.path(), &receiver);
    let mut child = in_background(dir.path());
    arrives(&receiver);
    // A terminal tells everybody, also the program that sends.
    signal("-INT", &format!("-{}", child.id()));
    assert!(child.wait().unwrap().success());
    let left = fs::read_to_string(dir.path().join(".haldir/alerts.json")).unwrap();
    assert!(left.contains("\"waiting\":[]"), "{left}");
}

#[test]
fn it_goes_on_when_the_terminal_closes_if_it_was_started_with_nohup() {
    let dir = temp_dir();
    let receiver = Receiver::start();
    with_a_message(dir.path(), &receiver);
    let mut child = in_background(dir.path());
    arrives(&receiver);
    signal("-HUP", &child.id().to_string());
    std::thread::sleep(Duration::from_secs(3));
    let ended = child.try_wait().unwrap();
    signal("-TERM", &child.id().to_string());
    assert!(ended.is_none() && child.wait().unwrap().success(), "{ended:?}");
}

/// To see whether alerts run, the page tries to take what the program holds.
#[tokio::test(flavor = "multi_thread")]
async fn a_look_from_the_page_does_not_stop_it_from_starting() {
    let dir = temp_dir();
    fs::create_dir_all(dir.path().join(".haldir")).unwrap();
    let look = fs::File::create(dir.path().join(".haldir/watch.lock")).unwrap();
    look.lock().unwrap();
    let page = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        drop(look);
    });
    haldir_dashboard::watch::run(dir.path(), LIMITS, std::future::ready(())).await.unwrap();
    page.join().unwrap();
}
