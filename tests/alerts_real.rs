//! Every alert that the README promises, from a real Haldir behind a real sshd to a receiver on this
//! computer. What a test cannot break for real, such as a disk or a certificate, is changed in what the
//! node prints.
#![allow(clippy::unwrap_used)]

mod support;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use haldir_dashboard::model::now_ms;
use haldir_dashboard::parse::rfc3339;
use haldir_dashboard::watch::decide::Limits;
use support::receiver::Receiver;
use support::{Haldir, Sshd, configure, haldir_bin, temp_dir};

const LIMITS: Limits = Limits { grace: 6_000, steady: 2_000 };

/// What arrived, by kind. Nothing here may come twice.
struct Inbox<'a> {
    receiver: &'a Receiver,
    texts: BTreeMap<String, String>,
}

impl Inbox<'_> {
    /// Waits for exactly these.
    async fn expect(&mut self, kinds: &[&str]) {
        let end = Instant::now() + Duration::from_secs(100);
        let mut left: Vec<&str> = kinds.to_vec();
        while !left.is_empty() {
            assert!(Instant::now() < end, "never: {left:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
            for got in self.receiver.take() {
                let (kind, text) = (got.body["kind"].as_str().unwrap(), got.body["text"].as_str().unwrap());
                let at = left.iter().position(|k| *k == kind);
                assert!(at.is_some(), "nobody asked for {kind}: {text}, while waiting for {left:?}");
                left.remove(at.unwrap());
                self.texts.insert(kind.to_owned(), text.to_owned());
            }
        }
    }

    fn says(&self, kind: &str, what: &str) {
        assert!(self.texts[kind].contains(what), "{}", self.texts[kind]);
    }
}

fn ask(bin: &Path, haldir: &Haldir, args: &[&str]) -> String {
    let out = Command::new(bin).args(args).arg("--config").arg(&haldir.config).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// The real program, with the values in `dir` in place of some of its own.
fn altered(bin: &Path, dir: &Path) {
    let (bin, d) = (bin.display(), dir.display());
    let script = format!(
        "#!/bin/sh\ncase \"$1 $2\" in\n\
         'peer status') '{bin}' \"$@\" | sed \"s/\\(\\\"local_cert_days_remaining\\\": *\\)null/\\1$(cat {d}/days)/\" ;;\n\
         'update --check') echo '{{\"action\":\"check\",\"status\":\"update_available\",\"current_version\":\"0.3.1\",\
         \"target_version\":\"0.3.999\",\"update_available\":true}}' ;;\n\
         'status --json') '{bin}' \"$@\" | sed \"s/\\(\\\"outbox_dead_letter\\\": *\\)0/\\1$(cat {d}/letters)/\" ;;\n\
         *) exec '{bin}' \"$@\" ;;\nesac\n"
    );
    let path = dir.join("haldir");
    fs::write(&path, script).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn use_key(haldir: &Haldir, key: &str) {
    let mut stream = TcpStream::connect(("127.0.0.1", haldir.http())).unwrap();
    write!(
        stream,
        "GET /y HTTP/1.1\r\nHost: t\r\nX-Forwarded-For: 198.51.100.7\r\n\
         Authorization: AWS4-HMAC-SHA256 Credential={key}/20260101/us-east-1/s3/aws4_request\r\n\r\n"
    )
    .unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let _ = stream.read(&mut [0; 1]);
}

fn edit(path: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(path).unwrap();
    assert!(text.contains(from), "{from} is not in {text}");
    fs::write(path, text.replacen(from, to, 1)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn every_promised_alert_arrives_once() {
    let Some(bin) = haldir_bin() else { return };
    let bin = fs::canonicalize(bin).unwrap();
    let dir = temp_dir();
    let home = dir.path();
    let put = |name: &str, value: &str| fs::write(home.join(name), value).unwrap();
    for (name, value) in
        [("days", "5"), ("letters", "0"), ("restarts", "0"), ("free", "90000000"), ("ahead", "0")]
    {
        put(name, value);
    }
    let mut haldir = Haldir::start(&bin, home);
    let made = ask(&bin, &haldir, &["canary", "generate", "--kind", "aws-key"]);
    let key = made.get(made.find("AKIA").unwrap()..).unwrap().get(..20).unwrap().to_owned();
    let tetragon = home.join("tetragon.log");
    fs::write(&tetragon, "").unwrap();
    let on = format!("[tetragon]\nenabled = true\njson_log_path = \"{}\"", tetragon.display());
    edit(&haldir.config, "[tetragon]\nenabled = false", &on);
    edit(&haldir.config, "audit_max_bytes = 6000", "audit_max_bytes = 60000000");
    haldir.restart();

    // Many attacks now, and one of the same ten hours ago.
    for n in 0..230 {
        haldir.attack(n);
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let log = home.join("data/audit.jsonl");
    let first = fs::read_to_string(&log).unwrap().lines().next().unwrap().to_owned();
    let time = first.split('"').nth(3).unwrap().to_owned();
    fs::write(home.join("data/audit.jsonl.1"), first.replace(&time, &rfc3339(now_ms() - 36_000_000)) + "\n")
        .unwrap();

    let mut sshd = Sshd::start(home);
    let d = home.display();
    let systemctl = format!(
        "echo ActiveState=active\necho 'ActiveEnterTimestamp=Thu 2026-12-24 13:20:43 UTC'\necho NRestarts=$(cat {d}/restarts)"
    );
    let df = format!("echo header\necho \"/dev/x 100000000 1 $(cat {d}/free) 99% /\"");
    let date = format!("echo asked > {d}/asked\necho now=$(($(/bin/date +%s) + $(cat {d}/ahead)))");
    // One server under two names is known by this on Linux. Here they have to pass for two.
    let uname = "[ \"$1\" = -n ] || exec /usr/bin/uname \"$@\"";
    sshd.programs(&[("systemctl", &systemctl), ("df", &df), ("date", &date), ("uname", uname)]);
    altered(&bin, home);
    configure(home, "aurora", &haldir);
    let settings = home.join(".haldir/dashboard.toml");
    edit(&settings, &format!("binary = \"{}\"", bin.display()), &format!("binary = \"{d}/haldir\""));
    let node = fs::read_to_string(&settings).unwrap();
    let node = node.get(node.find("[[nodes]]").unwrap()..).unwrap().to_owned();
    let receiver = Receiver::start();
    let alerts = format!("[alerts]\nversions = true\nwebhook = \"{}\"\n", receiver.url("hook"));
    fs::write(&settings, fs::read_to_string(&settings).unwrap() + &alerts).unwrap();

    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::spawn({
        let home = home.to_path_buf();
        async move { haldir_dashboard::watch::run(&home, LIMITS, stopped).await }
    });
    let mut inbox = Inbox { receiver: &receiver, texts: BTreeMap::new() };
    inbox.expect(&["certificate_expiring", "new_version", "attack_burst"]).await;
    inbox.says("certificate_expiring", "in 5 days");
    inbox.says("new_version", "Haldir 0.3.999 is out. aurora has");
    inbox.says("attack_burst", "aurora recorded 230 threats");

    // The kernel sees an intruder, and the rest is wrong with a node that still answers.
    let process = r#"{"exec_id":"a:2","pid":42,"uid":0,"binary":"/usr/bin/cat"}"#;
    let opened = r#""function_name":"security_file_open","args":[{"file_arg":{"path":"/etc/haldir-canary/key"}}],"action":"KPROBE_ACTION_POST","policy_name":"haldir-canary-monitor""#;
    let line = format!(
        r#"{{"process_kprobe":{{"process":{process},{opened}}},"node_name":"aurora","time":"{}"}}"#,
        rfc3339(now_ms())
    );
    writeln!(fs::File::options().append(true).open(&tetragon).unwrap(), "{line}").unwrap();
    edit(&haldir.config, "shadow_mode = false", "shadow_mode = true");
    haldir.reload_and_wait();
    for (name, value) in [("letters", "4"), ("restarts", "3"), ("free", "1000")] {
        put(name, value);
    }
    let told = ["inside_server", "node_observing", "deliveries_failed", "haldir_restarting", "disk_low"];
    inbox.expect(&told).await;
    inbox.says("inside_server", "a program open a guarded file (cat → /etc/haldir-canary/key)");
    inbox.says("deliveries_failed", "gave up on 4 deliveries");
    let good = fs::read_to_string(&haldir.config).unwrap();
    fs::write(&haldir.config, format!("nonsense = = 1\n{good}")).unwrap();
    put("ahead", "7200");
    inbox.expect(&["clock_wrong", "configuration_broken"]).await;
    inbox.says("clock_wrong", "2 hours ahead");
    inbox.says("configuration_broken", "line 1.");
    fs::write(&haldir.config, &good).unwrap();
    put("ahead", "0");

    // Down in each way.
    haldir.freeze(true);
    inbox.expect(&["haldir_stopped"]).await;
    inbox.says("haldir_stopped", "The server itself does");
    haldir.freeze(false);
    inbox.expect(&["node_back"]).await;
    sshd.known_hosts("");
    sshd.restart();
    inbox.expect(&["node_refused"]).await;
    sshd.trust();

    // The same server under a second name. The settings are read again, and so are both.
    let ssh = home.join("ssh_config");
    edit(&ssh, "Host aurora", "Host aurora borea");
    fs::set_permissions(&log, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads everything.
    let is_blind = fs::File::open(&log).is_err();
    edit(&settings, "[alerts]", &format!("{}[alerts]", node.replace("aurora", "borea")));
    let mut told = vec!["node_back", "certificate_expiring", "disk_low", "deliveries_failed"];
    told.extend(["log_unreadable"; 2].iter().filter(|_| is_blind));
    inbox.expect(&told).await;
    fs::set_permissions(&log, fs::Permissions::from_mode(0o600)).unwrap();
    use_key(&haldir, &key);
    // From `borea`: for `aurora` ten minutes have to pass.
    inbox.expect(&["intruder", "attack_burst"]).await;
    inbox.says("intruder", "198.51.100.7 used a decoy AWS key on borea");
    // Both are asked for their clock once a minute, almost together. Between the two, only one of them
    // would seem wrong for longer than this test waits.
    let age = || fs::metadata(home.join("asked")).unwrap().modified().unwrap().elapsed().unwrap();
    while !(5..45).contains(&age().as_secs()) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    put("ahead", "3600");
    inbox.expect(&["own_clock_wrong"]).await;
    inbox.says("own_clock_wrong", "1 hour behind");
    sshd.stop();
    inbox.expect(&["all_nodes_unreachable"]).await;
    inbox.says("all_nodes_unreachable", "aurora and borea have been");
    sshd.restart();
    inbox.expect(&["nodes_back"]).await;
    let _ = stop.send(());
    task.await.unwrap().unwrap();
}
