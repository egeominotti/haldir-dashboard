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
            if !state.starts_with("working") || Instant::now() > end {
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
    // It says how it went, and only then gives up its turn.
    let end = Instant::now() + Duration::from_secs(10);
    while fs::symlink_metadata(node.dir.join("haldir.toml.haldir-dashboard")).is_ok() {
        assert!(Instant::now() < end, "its turn never ended");
        std::thread::sleep(Duration::from_millis(20));
    }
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
    let files = fs::read_dir(&node.dir).unwrap().map(|f| f.unwrap().path());
    let copies = files.filter(|f| f.extension().is_some_and(|e| e == "bak")).count();
    assert_eq!(copies, 1, "a copy of a file that never changed");
    fs::remove_dir_all(&node.dir).unwrap();
}

/// The order fails for both files, and nobody says whether Haldir read one: its counters have to tell.
#[test]
fn a_service_that_refuses_to_reload_has_not_failed() {
    let node = Node::new("shut");
    fs::write(node.dir.join("haldir.toml.shut"), "").unwrap();
    let id = random_hex().unwrap();
    let work = Work::Configure { old: "v = 1\n", new: "v = 2\n", how: Apply::Reload };
    node.sh(&launch(&node.ready, &work, &id));
    assert_eq!(node.end(&id), "unsure");
    let said = node.sh(&ask(&node.ready, &id)).1;
    assert!(said.contains("could not be told to read its file again: no way in"), "{said}");
    assert_eq!(node.text(), "v = 1\n");
    fs::remove_dir_all(&node.dir).unwrap();
}

/// From 0.3.15 the service asks Haldir how the reload went, and fails when Haldir refused the file or
/// did not answer in time. The log knows more than that.
#[test]
fn a_reload_that_fails_is_judged_by_the_log() {
    let node = Node::new("answer");
    let log = node.dir.join("log");
    let program = |name: &str, text: &str| {
        fs::write(node.dir.join(name), format!("#!/bin/sh\n{text}\n")).unwrap();
    };
    program(
        "journalctl",
        &format!(
            "a=$*\ncase $a in *show-cursor*) echo \"-- cursor: $(wc -l < '{0}' | tr -d ' ')\";;\n\
             *after-cursor=*) n=${{a#*after-cursor=}}; tail -n +$((${{n%% *}} + 1)) '{0}';; esac",
            log.display()
        ),
    );
    let reload = |new: &str, log_line: &str| {
        fs::write(&log, "INFO hot-reloaded haldir configuration\n").unwrap();
        fs::write(node.dir.join("reloads"), "").unwrap();
        program(
            "systemctl",
            &format!(
                "[ \"$1\" = reload ] || exit 0\n\
                 cat \"$CONF\" >> '{dir}/reloads'\n\
                 if grep -q 'v = 1' \"$CONF\"; then echo 'hot-reloaded haldir configuration' >> '{dir}/log'; exit 0; fi\n\
                 {log_line}\n\
                 echo 'Job for haldir.service failed because the control process exited with error code.' >&2\n\
                 echo 'See \"systemctl status haldir.service\" and \"journalctl -xeu haldir.service\" for details.' >&2\n\
                 exit 1",
                dir = node.dir.display()
            ),
        );
        let id = random_hex().unwrap();
        let work = Work::Configure { old: "v = 1\n", new, how: Apply::Reload };
        assert_eq!(node.sh(&launch(&node.ready, &work, &id)).0, Some(0));
        let state = node.end(&id);
        let said = node.sh(&ask(&node.ready, &id)).1;
        (state, node.text(), said, fs::read_to_string(node.dir.join("reloads")).unwrap())
    };
    let rejected = r#"echo '{"message":"SIGHUP reload rejected; continuing","error":"no such certificate"}' >> "$(dirname "$CONF")/log""#;
    let (state, text, said, _) = reload("v = 2\n", rejected);
    assert!(state == "back" && text == "v = 1\n" && said.contains("no such certificate"), "{state} {said}");

    // Nobody knows whether Haldir has the new one, so it must read the one from before again.
    let (state, text, said, reloads) = reload("v = 2\n", ":");
    assert_eq!((text.as_str(), reloads.as_str()), ("v = 1\n", "v = 2\nv = 1\n"));
    assert!(state == "back" && said.contains("Job for haldir.service failed"), "{state} {said}");

    // It took the file, only too slowly for the service.
    let taken = "echo 'hot-reloaded haldir configuration' >> \"$(dirname \"$CONF\")/log\"";
    let (state, text, ..) = reload("v = 2\n", taken);
    assert_eq!((state.as_str(), text.as_str()), ("done", "v = 2\n"));
    fs::remove_dir_all(&node.dir).unwrap();
}

/// Two tabs prepared the same step back. The second yes must not undo the first one.
#[test]
fn a_second_step_back_does_not_return_to_where_it_began() {
    let node = Node::new("twice");
    let program = |name: &str, version: &str| {
        let text =
            format!("#!/bin/sh\n[ \"$1\" != --version ] || {{ echo haldir {version}; exit; }}\n{HALDIR}\n");
        fs::write(node.dir.join(name), text).unwrap();
        fs::set_permissions(node.dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
    };
    program("haldir", "0.3.18");
    program("haldir.prev", "0.3.17");
    let version = |name: &str| node.sh(&format!("'{}' --version", node.dir.join(name).display())).1;
    let back = || {
        let id = random_hex().unwrap();
        assert_eq!(node.sh(&launch(&node.ready, &Work::Rollback("0.3.17"), &id)).0, Some(0));
        (node.end(&id), node.sh(&ask(&node.ready, &id)).1)
    };
    assert_eq!(back().0, "done");
    assert_eq!((&*version("haldir"), &*version("haldir.prev")), ("haldir 0.3.17\n", "haldir 0.3.18\n"));
    let (state, said) = back();
    assert_eq!((&*version("haldir"), &*state), ("haldir 0.3.17\n", "refused"), "{said}");
    fs::remove_dir_all(&node.dir).unwrap();
}

/// Somebody else saves the file while Haldir tries the new one, for example to repair it.
#[test]
fn going_back_does_not_lose_what_somebody_saved_meanwhile() {
    let node = Node::new("editor");
    let systemctl = "case $1 in\n\
        restart) ! grep -q broken \"$CONF\" || echo 'v = 3 # by hand, broken' > \"$CONF\";;\n\
        show) ! grep -q broken \"$CONF\" || echo SubState=auto-restart;;\n\
        esac";
    fs::write(node.dir.join("systemctl"), format!("#!/bin/sh\n{systemctl}\n")).unwrap();
    let id = random_hex().unwrap();
    assert_eq!(node.change("v = 1\n", "v = 'broken'\n", &id), Some(0));
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("back", "v = 1\n"));
    let files = fs::read_dir(&node.dir).unwrap().map(|f| f.unwrap().path());
    let kept: Vec<_> = files.filter(|f| fs::read_to_string(f).unwrap().contains("by hand")).collect();
    assert!(kept.iter().any(|f| f.extension().is_some_and(|e| e == "bak")), "{kept:?}");
    let said = node.sh(&ask(&node.ready, &id)).1;
    assert!(said.contains("-edited.bak"), "{said}");
    fs::remove_dir_all(&node.dir).unwrap();
}

/// The directory was closed, or the copy taken away, while Haldir tried the new file.
#[test]
fn a_file_that_cannot_come_back_is_not_called_back() {
    let node = Node::new("stuck");
    let systemctl = "case $1 in\n\
        restart) rm -f \"$CONF\".*.bak;;\n\
        show) [ -e \"$CONF.once\" ] || { : > \"$CONF.once\"; echo SubState=auto-restart; };;\n\
        esac";
    fs::write(node.dir.join("systemctl"), format!("#!/bin/sh\n{systemctl}\n")).unwrap();
    let id = random_hex().unwrap();
    assert_eq!(node.change("v = 1\n", "v = 2\n", &id), Some(0));
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("stuck", "v = 2\n"));
    fs::remove_dir_all(&node.dir).unwrap();
}

#[test]
fn a_change_that_was_killed_is_not_called_busy() {
    let (node, id) = (Node::new("killed"), random_hex().unwrap());
    assert_eq!(node.change("v = 1\n", "v = 'broken'\n", &id), Some(0));
    let lock = fs::read_link(node.dir.join("haldir.toml.haldir-dashboard")).unwrap();
    assert!(Command::new("kill").args(["-9", lock.to_str().unwrap()]).status().unwrap().success());
    let began = Instant::now();
    assert_eq!(node.end(&id), "gone");
    assert!(began.elapsed() < Duration::from_secs(10));
    fs::remove_dir_all(&node.dir).unwrap();
}

/// Such as the label that lets a confined Haldir read its file.
#[test]
fn what_the_system_noted_about_the_file_stays() {
    let node = Node::new("notes");
    let note = |args: &[&str]| Command::new(args[0]).args(&args[1..]).arg(&node.config).output();
    let is_set = note(&["setfattr", "-n", "user.note", "-v", "ours"]).is_ok_and(|out| out.status.success());
    if is_set {
        let id = random_hex().unwrap();
        assert_eq!(node.change("v = 1\n", "v = 2\n", &id), Some(0));
        assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("done", "v = 2\n"));
        let kept = note(&["getfattr", "-n", "user.note"]).unwrap();
        assert!(String::from_utf8_lossy(&kept.stdout).contains("ours"), "{kept:?}");
    }
    fs::remove_dir_all(&node.dir).unwrap();
}

/// Alpine has the `ps` of Busybox.
#[test]
fn haldir_is_found_where_ps_knows_few_options() {
    let node = Node::new("ps");
    let ps = "#!/bin/sh\n[ \"$1\" = -o ] || { echo 'ps: unrecognized option: x' >&2; exit 1; }\n\
        PATH=/bin:/usr/bin exec ps -axo pid,ppid,args\n";
    fs::write(node.dir.join("ps"), ps).unwrap();
    fs::set_permissions(node.dir.join("ps"), fs::Permissions::from_mode(0o755)).unwrap();
    let config = node.config.to_str().unwrap();
    let script = ["-c", "while :; do sleep 0.1; done", "haldir", "run", "--config", config];
    let mut haldir = Command::new("sh").args(script).spawn().unwrap();
    let (code, said) = node.sh(&format!("{}one", one(&node.ready)));
    let id = haldir.id().to_string();
    haldir.kill().unwrap();
    haldir.wait().unwrap();
    assert_eq!((code, said.trim()), (Some(0), &*id));
    fs::remove_dir_all(&node.dir).unwrap();
}

/// The updater keeps the present version as the previous one, and then the new one does not start.
#[test]
fn an_update_that_goes_back_leaves_no_step_back_to_the_same_version() {
    let node = Node::new("update");
    let new = "[ \"$1\" != --version ] || { echo haldir 0.3.19; exit; }; [ \"$1\" != status ]";
    let old = format!(
        "if [ \"$1\" = update ]; then\n\
           cp \"$0\" \"$0.tmp\" && mv \"$0.tmp\" \"$0.prev\"\n\
           printf '#!/bin/sh\\n%s\\n' '{new}' > \"$0.tmp\"; chmod 755 \"$0.tmp\"; mv \"$0.tmp\" \"$0\"; exit\n\
         fi\n{HALDIR}"
    );
    let program = node.dir.join("haldir");
    fs::write(&program, format!("#!/bin/sh\n{old}\n")).unwrap();
    let systemctl = "[ \"$1\" != show ] || ! \"$(dirname \"$CONF\")/haldir\" --version | grep -q 0.3.19 || echo SubState=auto-restart";
    fs::write(node.dir.join("systemctl"), format!("#!/bin/sh\n{systemctl}\n")).unwrap();
    let before = fs::read_to_string(&program).unwrap();
    for prev in [None, Some("older")] {
        let file = node.dir.join("haldir.prev");
        if let Some(text) = prev {
            fs::write(&file, text).unwrap();
        }
        let id = random_hex().unwrap();
        assert_eq!(node.sh(&launch(&node.ready, &Work::Update("0.3.19"), &id)).0, Some(0));
        assert_eq!(node.end(&id), "back");
        assert_eq!(fs::read_to_string(&program).unwrap(), before);
        assert_eq!(fs::read_to_string(&file).ok().as_deref(), prev);
    }
    fs::remove_dir_all(&node.dir).unwrap();
}

/// The updater puts the present version back itself, out of the only place where the previous one was.
#[test]
fn an_update_that_fails_halfway_keeps_the_step_back() {
    let node = Node::new("half");
    for halfway in ["mv \"$0.prev\" \"$0\"", ":"] {
        let id = random_hex().unwrap();
        let text = format!(
            "#!/bin/sh\nif [ \"$1\" = update ]; then\n\
               cp \"$0\" \"$0.tmp\" && mv \"$0.tmp\" \"$0.prev\" && {halfway}\n\
               echo 'error: post-install smoke check failed (rolled back)' >&2; exit 1\nfi\n{HALDIR}\n"
        );
        let (program, prev) = (node.dir.join("haldir"), node.dir.join("haldir.prev"));
        fs::write(&program, &text).unwrap();
        fs::write(&prev, "older").unwrap();
        assert_eq!(node.sh(&launch(&node.ready, &Work::Update("0.3.19"), &id)).0, Some(0));
        assert_eq!(node.end(&id), "refused");
        assert_eq!(fs::read_to_string(&program).unwrap(), text, "{halfway}");
        assert_eq!(fs::read_to_string(&prev).ok().as_deref(), Some("older"), "{halfway}");
    }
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

/// The word at the end and the reason, when both orders to read the file fail in their own way.
fn after_two_failures(name: &str, first: &str, second: &str) -> (String, Option<String>) {
    let node = Node::new(name);
    let systemctl = format!(
        "[ \"$1\" = reload ] || exit 0\n\
         say() {{ echo \"$1\" >> \"$CONF.log\"; }}\n\
         if grep -q 'v = 1' \"$CONF\"; then {second}; else {first}; fi\n\
         echo 'Job for haldir.service failed.' >&2; exit 1"
    );
    for (program, text) in [("systemctl", systemctl.as_str()), ("journalctl", LOG)] {
        fs::write(node.dir.join(program), format!("#!/bin/sh\n{text}\n")).unwrap();
    }
    let id = random_hex().unwrap();
    let work = Work::Configure { old: "v = 1\n", new: "v = 2\n", how: Apply::Reload };
    node.sh(&launch(&node.ready, &work, &id));
    let end = node.end(&id);
    let said = node.sh(&ask(&node.ready, &id)).1;
    assert_eq!(node.text(), "v = 1\n");
    fs::remove_dir_all(&node.dir).unwrap();
    (end, complaint(&said))
}

/// A Haldir that refused the new file still works with the old one, whatever the second order did.
#[test]
fn what_haldir_runs_is_told_only_when_somebody_knows() {
    let no = "say 'SIGHUP reload rejected'; say 'error: no such key'";
    let (end, why) = after_two_failures("known", no, ":");
    assert_eq!((end.as_str(), why.as_deref()), ("back", Some("no such key")));
    let (end, why) = after_two_failures("neither", no, no);
    assert_eq!((end.as_str(), why.as_deref()), ("down", Some("no such key")));
    // It may have taken the new file in silence, and then refused the old one.
    for second in [":", no] {
        assert_eq!(after_two_failures("silent", ":", second).0, "unsure", "{second}");
    }
}
