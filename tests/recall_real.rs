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

use haldir_dashboard::model::{Layer, Link, ThreatEvent};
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
