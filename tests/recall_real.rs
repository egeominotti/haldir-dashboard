//! What only Haldir's database knows, from a real one.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use haldir_dashboard::model::{Layer, Link, ThreatEvent, Verdict};
use haldir_dashboard::query::{self, EventFilter};
use support::{Dashboard, Haldir, Sshd, configure, haldir_bin, temp_dir};

fn ask(bin: &Path, haldir: &Haldir, args: &[&str]) -> String {
    let out = Command::new(bin).args(args).arg("--config").arg(&haldir.config).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// Waits for events of this kind, and then for whether more of them come.
async fn settled(dashboard: &Dashboard, wanted: impl Fn(&ThreatEvent) -> bool) -> Vec<ThreatEvent> {
    let find = || {
        let all = EventFilter { limit: 100_000, ..EventFilter::default() };
        let mut found = query::events(&dashboard.fleet, &all).events;
        found.retain(&wanted);
        found
    };
    for _ in 0..200 {
        if !find().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    find()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ban_by_hand_is_not_lost_behind_thousands_of_attacks() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    let text = fs::read_to_string(&haldir.config).unwrap();
    fs::write(&haldir.config, text.replace("audit_max_bytes = 6000", "audit_max_bytes = 60000000")).unwrap();
    haldir.restart();
    configure(dir.path(), "localhost", &haldir);
    haldir.attack(1);
    tokio::time::sleep(Duration::from_secs(1)).await;
    ask(&bin, &haldir, &["bans", "ban-cidr", "198.51.100.0/24"]);
    std::thread::scope(|scope| {
        for part in 0..24 {
            let haldir = &haldir;
            scope.spawn(move || {
                for n in 0..230 {
                    haldir.visit("/x?q=1%27%20OR%201=1--", &format!("10.{part}.{}.{}", n / 200, n % 200 + 1));
                }
            });
        }
    });
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;
    assert_eq!(settled(&dashboard, |e| e.layer == Layer::Operator).await.len(), 1);
    assert!(dashboard.fleet.event_count() > 5_400, "{}", dashboard.fleet.event_count());
    dashboard.nodes.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decoy_key_used_while_the_log_cannot_be_read_is_shown_once() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    let made = ask(&bin, &haldir, &["canary", "generate", "--kind", "aws-key"]);
    let key = made.get(made.find("AKIA").unwrap()..).unwrap().get(..20).unwrap();
    haldir.reload_and_wait();
    haldir.attack(1);
    let mut sshd = Sshd::start(dir.path());
    configure(dir.path(), "aurora", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("aurora").await;
    let log = dir.path().join("data/audit.jsonl");
    let allow = |mode| fs::set_permissions(&log, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o000);
    if fs::File::open(&log).is_ok() {
        return; // root reads everything
    }
    // A file that is open can still be read, so this starts with a new connection.
    let mut again = async || {
        sshd.stop();
        dashboard.wait("aurora", "away", 20, |n| n.link == Link::Stale).await;
        sshd.restart();
        dashboard.wait("aurora", "blind", 20, |n| n.link == Link::Live && n.log_refused).await;
    };
    again().await;

    let mut stream = TcpStream::connect(("127.0.0.1", haldir.http())).unwrap();
    write!(
        stream,
        "GET /y HTTP/1.1\r\nHost: t\r\nX-Forwarded-For: 203.0.113.51\r\n\
         Authorization: AWS4-HMAC-SHA256 Credential={key}/20260101/us-east-1/s3/aws4_request\r\n\r\n"
    )
    .unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = stream.read(&mut [0; 1]);

    // A new connection asks the database at once.
    again().await;
    let is_key = |e: &ThreatEvent| &*e.actor == "203.0.113.51" && e.layer == Layer::Canary;
    let told = settled(&dashboard, is_key).await;
    assert_eq!(told.len(), 1, "{told:?}");

    allow(0o600);
    dashboard.wait("aurora", "readable", 20, |n| !n.log_refused && n.live_events).await;
    let logged = settled(&dashboard, is_key).await;
    assert_eq!(logged.len(), 1, "{logged:?}");
    assert_eq!(logged[0].id, told[0].id);
    dashboard.nodes.close().await;
}

/// Haldir calls all of them blocked. Only what a policy of the node ends is stopped.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_program_that_the_kernel_ended_is_told_as_stopped() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    let log = dir.path().join("tetragon.log");
    fs::write(&log, "").unwrap();
    let text = fs::read_to_string(&haldir.config).unwrap();
    let (off, on) =
        ("[tetragon]\nenabled = false", "[tetragon]\nenabled = true\nsigkill_policies = [\"mine\"]");
    assert!(text.contains(off));
    let text = text.replace(off, &format!("{on}\njson_log_path = \"{}\"", log.display()));
    fs::write(&haldir.config, text).unwrap();
    haldir.restart();
    configure(dir.path(), "localhost", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;

    let line = |pod: &str, node: &str, what: &str| {
        let now = haldir_dashboard::parse::rfc3339(haldir_dashboard::model::now_ms());
        let process = format!(r#"{{"exec_id":"a:2","pid":42,"uid":0,"binary":"/usr/bin/cat"{pod}}}"#);
        format!(
            r#"{{"process_kprobe":{{"process":{process},{what}}},"node_name":"{node}","cluster_name":"c","time":"{now}"}}"#
        )
    };
    let opened = r#""function_name":"security_file_open","args":[{"file_arg":{"path":"/etc/haldir-canary/key"}}],"action":"KPROBE_ACTION_POST","policy_name":"haldir-canary-monitor""#;
    let ended = r#""function_name":"__x64_sys_memfd_create","args":[],"action":"KPROBE_ACTION_SIGKILL","policy_name":"mine""#;
    let mut file = fs::File::options().append(true).open(&log).unwrap();
    writeln!(file, "{}", line(r#","pod":{"namespace":"shop","name":"web-1"}"#, "one", opened)).unwrap();
    writeln!(file, "{}", line(r#","pod":{"namespace":"shop","name":"web-2"}"#, "one", ended)).unwrap();
    writeln!(file, "{}", line("", "two", opened)).unwrap();
    let found = settled(&dashboard, |e| e.layer == Layer::Kernel).await;
    let mut told: Vec<_> = found.iter().map(|e| (&*e.actor, &*e.kind, e.verdict)).collect();
    told.sort_by_key(|t| t.0);
    let want = if ask_version(&bin).contains("0.3.6") {
        // It says neither what happened nor which policy it was, so nobody can tell.
        ["inside two", "pod:shop/web-1", "pod:shop/web-2"].map(|who| (who, "kernel_trip", Verdict::Seen))
    } else {
        [
            ("inside two", "kernel_file", Verdict::Seen),
            ("pod:shop/web-1", "kernel_file", Verdict::Seen),
            ("pod:shop/web-2", "kernel_memory", Verdict::Dropped),
        ]
    };
    assert_eq!(told, want);
    assert!(found.iter().all(|e| haldir_dashboard::watch::intruder::sign(e).is_some()), "{found:?}");

    // The order to cut it off is found at the container that it is about, and blocks nothing.
    let ordered = || {
        let bans = dashboard.fleet.bans("localhost");
        bans.into_iter().find(|b| b.kind == "workload" && b.target == "pod:shop/web-1")
    };
    for _ in 0..200 {
        if ordered().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(ordered().map(|b| b.verdict), Some(Verdict::Seen));
    assert_eq!(dashboard.fleet.nodes()[0].bans, Some(0));
    dashboard.nodes.close().await;
}

fn ask_version(bin: &Path) -> String {
    String::from_utf8(Command::new(bin).arg("--version").output().unwrap().stdout).unwrap()
}
