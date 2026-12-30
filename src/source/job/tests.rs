//! The scripts really run, with stand-ins for Haldir and for systemd.

use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use super::*;
use crate::config::{RemotePath, UnitName};
use crate::source::discover::Installation;
use crate::source::shell::RunAs;

/// Does not run with a file that says `broken`.
const HALDIR: &str =
    "for f; do :; done\n[ \"$1\" != status ] || grep -q broken \"$f\" || echo '{\"online\": true}'";
const SYSTEMCTL: &str = "case $1 in\n\
    restart) ! grep -q broken \"$CONF\" || sleep 2;;\n\
    show) ! grep -q broken \"$CONF\" || echo SubState=auto-restart; [ ! -e \"$CONF.plain\" ] || echo CanReload=no;;\n\
    reload) [ ! -e \"$CONF.plain\" ] && { [ ! -e \"$CONF.shut\" ] || { echo 'no way in' >&2; false; }; };;\n\
    esac";
/// Reads `$$` as one `$`, as systemd does.
const SYSTEMD_RUN: &str = "while case $1 in --*) true;; *) false;; esac; do shift; done\n\
    n=$#\n\
    while [ $n -gt 0 ]; do\n\
      a=$(printf %s \"$1\" | sed 's/[$][$]/$/g'); shift; set -- \"$@\" \"$a\"; n=$((n - 1))\n\
    done\n\
    nohup \"$@\" >/dev/null 2>&1 </dev/null &";

struct Node {
    dir: PathBuf,
    config: PathBuf,
    ready: Ready,
}

impl Node {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("haldir job {name} {}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let journal = "case \"$*\" in *show-cursor*) ;; *) echo 'error: broken value';; esac";
        let programs = [
            ("haldir", HALDIR),
            ("systemctl", SYSTEMCTL),
            ("systemd-run", SYSTEMD_RUN),
            ("journalctl", journal),
        ];
        for (program, text) in programs {
            fs::write(dir.join(program), format!("#!/bin/sh\n{text}\n")).unwrap();
            fs::set_permissions(dir.join(program), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let config = dir.join("haldir.toml");
        fs::write(&config, "v = 1\n").unwrap();
        let path = |p: &Path| RemotePath::parse(p.to_str().unwrap()).unwrap();
        let at = Installation {
            binary: path(&dir.join("haldir")),
            config: path(&config),
            dir: path(&dir),
            run_as: RunAs::Myself,
            manage_as: RunAs::Myself,
            service: true,
            unit: UnitName::parse("haldir").unwrap(),
            variables: false,
            login: String::new(),
            from: None,
        };
        let ready = Ready { shell: crate::source::shell::Shell::Local, at, endpoint: None };
        Self { dir, config, ready }
    }

    fn sh(&self, script: &str) -> (Option<i32>, String) {
        let path = format!("{}:{}", self.dir.display(), std::env::var("PATH").unwrap());
        let mut command = Command::new("sh");
        let ran = command.args(["-c", script]).env("PATH", path).env("CONF", &self.config).output().unwrap();
        (ran.status.code(), String::from_utf8_lossy(&ran.stdout).into_owned())
    }

    fn change(&self, old: &str, new: &str, id: &str) -> Option<i32> {
        self.sh(&launch(&self.ready, &Work::Configure { old, new, how: Apply::Restart }, id)).0
    }

    fn end(&self, id: &str) -> String {
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            let said = self.sh(&ask(&self.ready, id)).1;
            let state = said.lines().next().unwrap_or_default().to_owned();
            if state != "working" || Instant::now() > end {
                // After `nothing` it says since when the server runs.
                return state.split(' ').next().unwrap_or_default().to_owned();
            }
        }
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.config).unwrap()
    }

    /// What tells one file from another with the same text.
    fn number(&self) -> u64 {
        fs::metadata(&self.config).unwrap().ino()
    }
}

/// Another change that holds the lock: a shell, as on a real node.
struct Holder(Child, PathBuf);

impl Holder {
    fn new(node: &Node) -> Self {
        let shell = Command::new("sh").args(["-c", "while :; do sleep 0.1; done"]).spawn().unwrap();
        let lock = node.dir.join("haldir.toml.haldir-dashboard");
        symlink(shell.id().to_string(), &lock).unwrap();
        Self(shell, lock)
    }

    fn ends(mut self) {
        fs::remove_file(&self.1).unwrap();
        self.0.kill().unwrap();
        self.0.wait().unwrap();
    }
}

#[test]
fn two_changes_at_once_take_turns() {
    let node = Node::new("turns");
    let (a, b) = (random_hex().unwrap(), random_hex().unwrap());
    assert_eq!(node.change("v = 1\n", "v = 'broken'\n", &a), Some(0));
    let lock = fs::read_link(node.dir.join("haldir.toml.haldir-dashboard")).unwrap();
    assert!(lock.to_str().unwrap().parse::<u32>().is_ok(), "{}", lock.display());
    assert!(node.text().contains("broken") || node.text().contains("v = 1"));
    // It waits until the first one went back, and then finds the file it knows.
    assert_eq!(node.change("v = 1\n", "v = 2\n", &b), Some(0));
    assert_eq!((node.end(&a).as_str(), node.end(&b).as_str()), ("back", "done"));
    assert_eq!(node.text(), "v = 2\n");
    let left = fs::read_dir(&node.dir).unwrap().filter_map(|f| f.unwrap().file_name().into_string().ok());
    let left: Vec<_> = left.filter(|f| f.starts_with("haldir.toml") && !f.ends_with(".bak")).collect();
    assert_eq!(left, ["haldir.toml"]);
    fs::remove_dir_all(&node.dir).unwrap();
}

#[test]
fn a_change_that_waits_says_so() {
    let node = Node::new("waits");
    let (other, id) = (Holder::new(&node), random_hex().unwrap());
    std::thread::scope(|scope| {
        let change = scope.spawn(|| node.change("v = 1\n", "v = 2\n", &id));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(node.sh(&ask(&node.ready, &id)).1.trim(), "working");
        other.ends();
        assert_eq!(change.join().unwrap(), Some(0));
    });
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("done", "v = 2\n"));
    assert_eq!(node.end(&random_hex().unwrap()), "nothing", "a change that never came");
    fs::remove_dir_all(&node.dir).unwrap();
}

/// It was sent into a connection that had died, and arrives after its sender was told that nothing
/// happened.
#[test]
fn a_change_that_comes_too_late_does_not_start() {
    let node = Node::new("late");
    let id = random_hex().unwrap();
    assert_eq!(node.end(&id), "nothing");
    assert_eq!(node.change("v = 1\n", "v = 2\n", &id), Some(BUSY));
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("nothing", "v = 1\n"));

    // The same while it waits for its turn.
    let (other, id) = (Holder::new(&node), random_hex().unwrap());
    std::thread::scope(|scope| {
        let change = scope.spawn(|| node.change("v = 1\n", "v = 2\n", &id));
        std::thread::sleep(Duration::from_millis(500));
        node.sh(&format!("{}echo nothing > \"$r\"", place(&id)));
        other.ends();
        assert_eq!(change.join().unwrap(), Some(BUSY));
    });
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("nothing", "v = 1\n"));
    fs::remove_dir_all(&node.dir).unwrap();
}

#[test]
fn a_server_that_started_since_forgot_the_change() {
    assert!(is_newer("30", 31_000) && !is_newer("30", 30_000) && !is_newer("9000", 31_000));
    assert!(!is_newer("", 31_000), "only Linux says since when it runs");
}

/// The first line that says how a change is doing has no room: nobody else is to blame.
#[test]
fn a_place_without_room_is_not_called_busy() {
    let (node, id) = (Node::new("full"), random_hex().unwrap());
    let work = Work::Configure { old: "v = 1\n", new: "v = 2\n", how: Apply::Restart };
    node.sh(&format!("{}: > \"$r\"", place(&id)));
    let (code, said) = node.sh(&format!("exec 2>&1\n{}", launch(&node.ready, &work, &id)));
    assert!(code == Some(4) && said.contains("nothing can be written in"), "{code:?} {said}");
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("nothing", "v = 1\n"));
    fs::remove_dir_all(&node.dir).unwrap();
}

/// Copies are named by the clock of the node, and the present one must outlive the others.
#[test]
fn a_clock_that_is_behind_does_not_lose_the_copy() {
    let node = Node::new("clock");
    for n in 10..40 {
        fs::write(node.dir.join(format!("haldir.toml.209901{n}-000000.bak")), "").unwrap();
    }
    let id = random_hex().unwrap();
    assert_eq!(node.change("v = 1\n", "v = 2\n", &id), Some(0));
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("done", "v = 2\n"));
    let files = fs::read_dir(&node.dir).unwrap().map(|f| f.unwrap().path());
    let copies: Vec<_> = files.filter(|f| f.extension().is_some_and(|e| e == "bak")).collect();
    assert_eq!(copies.len(), 21);
    assert_eq!(copies.iter().filter(|f| fs::read_to_string(f).unwrap() == "v = 1\n").count(), 1);
    fs::remove_dir_all(&node.dir).unwrap();
}

#[test]
fn a_lock_from_before_a_restart_of_the_server_holds_nobody() {
    if !Path::new("/proc/self/comm").exists() {
        return; // Only Linux says what a process is.
    }
    let node = Node::new("reboot");
    // Its number belongs to another program by now.
    symlink(std::process::id().to_string(), node.dir.join("haldir.toml.haldir-dashboard")).unwrap();
    let (id, began) = (random_hex().unwrap(), Instant::now());
    assert_eq!(node.change("v = 1\n", "v = 2\n", &id), Some(0));
    assert!(began.elapsed() < Duration::from_secs(10));
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("done", "v = 2\n"));
    fs::remove_dir_all(&node.dir).unwrap();
}

#[test]
fn a_place_that_cannot_be_written_is_not_called_busy() {
    let node = Node::new("closed");
    fs::set_permissions(&node.dir, fs::Permissions::from_mode(0o555)).unwrap();
    let began = Instant::now();
    let work = Work::Configure { old: "v = 1\n", new: "v = 2\n", how: Apply::Restart };
    let script = launch(&node.ready, &work, &random_hex().unwrap());
    let (code, said) = node.sh(&format!("exec 2>&1\n{script}"));
    fs::set_permissions(&node.dir, fs::Permissions::from_mode(0o755)).unwrap();
    // Nothing is closed to root.
    if code != Some(0) {
        assert!(code == Some(4) && said.contains("nothing can be written next to"), "{code:?} {said}");
        assert!(began.elapsed() < Duration::from_secs(10));
    }
    fs::remove_dir_all(&node.dir).unwrap();
}

/// A service written by hand often lacks `ExecReload`. Haldir itself can still be told.
#[test]
fn a_service_that_cannot_reload_is_told_by_a_signal() {
    let node = Node::new("plain");
    fs::write(node.dir.join("haldir.toml.plain"), "").unwrap();
    let told = node.dir.join("told");
    let script = format!("trap 'echo x >> \"{}\"' HUP; while :; do sleep 0.1; done", told.display());
    let mut command = Command::new("sh");
    let config = node.config.to_str().unwrap();
    let mut haldir = command.args(["-c", &script, "haldir", "run", "--config", config]).spawn().unwrap();
    let id = random_hex().unwrap();
    let work = Work::Configure { old: "v = 1\n", new: "v = 2\n", how: Apply::Reload };
    let code = node.sh(&launch(&node.ready, &work, &id)).0;
    let ended = (code, node.end(&id), node.text(), fs::read_to_string(&told).unwrap_or_default());
    haldir.kill().unwrap();
    haldir.wait().unwrap();
    assert_eq!(ended, (Some(0), "done".into(), "v = 2\n".into(), "x\n".into()));

    // Nobody to tell: said before the file changes.
    let id = random_hex().unwrap();
    let work = Work::Configure { old: "v = 2\n", new: "v = 3\n", how: Apply::Reload };
    let file = node.number();
    node.sh(&launch(&node.ready, &work, &id));
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("refused", "v = 2\n"));
    assert_eq!(node.number(), file, "it was changed and put back");
    fs::remove_dir_all(&node.dir).unwrap();
}

/// Haldir still works with the file from before, so nothing went wrong with it.
#[test]
fn a_service_that_refuses_to_reload_has_not_failed() {
    let node = Node::new("shut");
    fs::write(node.dir.join("haldir.toml.shut"), "").unwrap();
    let id = random_hex().unwrap();
    let work = Work::Configure { old: "v = 1\n", new: "v = 2\n", how: Apply::Reload };
    node.sh(&launch(&node.ready, &work, &id));
    assert_eq!(node.end(&id), "refused");
    let said = node.sh(&ask(&node.ready, &id)).1;
    assert!(said.contains("could not be told to read its file again: no way in"), "{said}");
    assert_eq!(node.text(), "v = 1\n");
    fs::remove_dir_all(&node.dir).unwrap();
}

/// From 0.3.14 the unit reloads with `haldir reload`, which waits for the answer of Haldir and fails
/// when it was no, or when it got none. What it says goes to the same log. Words of 0.3.18.
const WAITS_FOR_AN_ANSWER: &str = "say() { echo \"$1\" >> \"$CONF.log\"; }\n\
    fails() {\n\
      say \"error: $1\"\n\
      say 'haldir.service: Control process exited, code=exited, status=1/FAILURE'\n\
      say 'Reload failed for haldir.service - Haldir.'\n\
      echo 'Job for haldir.service failed because the control process exited with error code.' >&2\n\
      echo 'See \"systemctl status haldir.service\" and \"journalctl -xeu haldir.service\" for details.' >&2\n\
      exit 1\n\
    }\n\
    [ \"$1\" = reload ] || exit 0\n\
    if grep -q nope \"$CONF\"; then\n\
      why='failed to read ML-DSA-65 public key `/nope.pub`: No such file or directory (os error 2)'\n\
      say '{\"level\":\"WARN\",\"message\":\"config reload failed; keeping active configuration\",\"error\":\"'\"$why\"'\"}'\n\
      say '{\"level\":\"WARN\",\"message\":\"SIGHUP reload rejected; continuing with active config\",\"error\":\"'\"$why\"'\"}'\n\
      fails \"the daemon refused \\`$CONF\\` and keeps its old configuration; its log has the reason: journalctl -u haldir\"\n\
    fi\n\
    cp \"$CONF\" \"$CONF.read\"\n\
    [ -e \"$CONF.quiet\" ] || say '{\"level\":\"INFO\",\"message\":\"hot-reloaded haldir configuration\"}'\n\
    ! grep -q deaf \"$CONF\" || fails \"sent SIGHUP (kill -HUP), but it is unknown whether the daemon applied \\`$CONF\\`: \\\n\
    connect 127.0.0.1:9099 failed: Connection refused (os error 61); see journalctl -u haldir\"";
/// A place in the log is the number of its lines.
const LOG: &str = "after=0\n\
    for a; do case $a in\n\
      --show-cursor) echo \"-- cursor: $(cat \"$CONF.log\" 2>/dev/null | wc -l | tr -d ' ')\"; exit;;\n\
      --after-cursor=*) after=${a#*=};;\n\
    esac; done\n\
    tail -n +$((after + 1)) \"$CONF.log\"";

/// How a change ends with that unit: the word, the reason, the file and what Haldir read last.
fn reloaded_by_command(name: &str, new: &str, quiet: bool) -> (String, Option<String>, String, String) {
    let node = Node::new(name);
    for (program, text) in [("systemctl", WAITS_FOR_AN_ANSWER), ("journalctl", LOG)] {
        fs::write(node.dir.join(program), format!("#!/bin/sh\n{text}\n")).unwrap();
    }
    fs::write(node.dir.join("haldir.toml.read"), "v = 1\n").unwrap();
    if quiet {
        fs::write(node.dir.join("haldir.toml.quiet"), "").unwrap();
    }
    let id = random_hex().unwrap();
    let work = Work::Configure { old: "v = 1\n", new, how: Apply::Reload };
    node.sh(&launch(&node.ready, &work, &id));
    let end = node.end(&id);
    let said = node.sh(&ask(&node.ready, &id)).1;
    let read = fs::read_to_string(node.dir.join("haldir.toml.read")).unwrap();
    let text = node.text();
    fs::remove_dir_all(&node.dir).unwrap();
    (end, complaint(&said), text, read)
}

#[test]
fn a_refusal_that_the_unit_reports_too_keeps_its_reason() {
    let (end, why, text, read) = reloaded_by_command("refusal", "v = 'nope'\n", false);
    assert_eq!((end.as_str(), text.as_str(), read.as_str()), ("back", "v = 1\n", "v = 1\n"), "{why:?}");
    assert!(why.as_ref().unwrap().contains("public key `/nope.pub`"), "{why:?}");
}

#[test]
fn a_reload_that_got_no_answer_but_worked_is_done() {
    let (end, why, text, read) = reloaded_by_command("unanswered", "v = 'deaf'\n", false);
    assert_eq!(
        (end.as_str(), text.as_str(), read.as_str()),
        ("done", "v = 'deaf'\n", "v = 'deaf'\n"),
        "{why:?}"
    );
}

/// With `log_level = "error"` nobody can tell. The file goes back, and Haldir must follow it.
#[test]
fn haldir_and_its_file_agree_after_a_reload_that_nobody_can_judge() {
    let (end, why, text, read) = reloaded_by_command("unjudged", "v = 'deaf'\n", true);
    assert_eq!((end.as_str(), text.as_str(), read.as_str()), ("back", "v = 1\n", "v = 1\n"), "{why:?}");
    assert!(why.as_ref().unwrap().contains("unknown whether the daemon applied"), "{why:?}");
}
