//! The scripts really run, with stand-ins for Haldir and for systemd.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::*;
use crate::config::{RemotePath, UnitName};
use crate::source::discover::Installation;

/// Does not run with a file that says `broken`.
const HALDIR: &str =
    "for f; do :; done\n[ \"$1\" != status ] || grep -q broken \"$f\" || echo '{\"online\": true}'";
const SYSTEMCTL: &str = "case $1 in\n\
    restart) ! grep -q broken \"$CONF\" || sleep 2;;\n\
    show) ! grep -q broken \"$CONF\" || echo SubState=auto-restart;;\n\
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
                return state;
            }
        }
    }

    fn text(&self) -> String {
        fs::read_to_string(&self.config).unwrap()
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
    let lock = node.dir.join("haldir.toml.haldir-dashboard");
    std::os::unix::fs::symlink(std::process::id().to_string(), &lock).unwrap();
    let id = random_hex().unwrap();
    std::thread::scope(|scope| {
        let change = scope.spawn(|| node.change("v = 1\n", "v = 2\n", &id));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(node.sh(&ask(&node.ready, &id)).1.trim(), "working");
        fs::remove_file(&lock).unwrap();
        assert_eq!(change.join().unwrap(), Some(0));
    });
    assert_eq!((node.end(&id).as_str(), node.text().as_str()), ("done", "v = 2\n"));
    assert_eq!(node.end(&random_hex().unwrap()), "nothing", "a change that never came");
    fs::remove_dir_all(&node.dir).unwrap();
}
