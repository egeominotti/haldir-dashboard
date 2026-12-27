//! A real Haldir and a real sshd, both temporary, on loopback and on free ports.
#![allow(dead_code, clippy::unwrap_used, clippy::panic)]

pub mod receiver;

use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use haldir_dashboard::api::Sources;
use haldir_dashboard::model::{Link, NodeView, ThreatEvent, now_ms};
use haldir_dashboard::nodes::Nodes;
use haldir_dashboard::query::{self, EventFilter};
use haldir_dashboard::source::{ReadCommand, Source, SourceError};
use haldir_dashboard::state::Fleet;
use tempfile::TempDir;

/// The program to test against, or `None` after saying why the test does nothing.
pub fn haldir_bin() -> Option<PathBuf> {
    let found = std::env::var_os("HALDIR_BIN").map(PathBuf::from).filter(|p| p.is_file());
    if found.is_none() {
        println!("skipped: set HALDIR_BIN to a Haldir 0.3 program to run this test");
    }
    found
}

/// What it says of itself, such as `0.3.8`.
pub fn version(bin: &Path) -> String {
    let out = Command::new(bin).arg("--version").output().unwrap();
    String::from_utf8(out.stdout).unwrap().trim().trim_start_matches("haldir ").to_owned()
}

/// Short, because socket paths are limited.
pub fn temp_dir() -> TempDir {
    tempfile::Builder::new().prefix("hd").tempdir_in("/tmp").unwrap()
}

/// Below the ports that systems give to outgoing connections, or one of those could take it before
/// the program that needs it starts.
///
/// It only knocks. On macOS a socket that listens, even for a moment, can pass to a program another
/// test starts just then, and that program would keep the port.
pub fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = std::process::id().wrapping_mul(97).wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
        let port = 20_000 + u16::try_from(n % 12_000).unwrap();
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
}

fn run(program: &str, args: &[&str]) {
    let out = Command::new(program).args(args).output().unwrap();
    assert!(out.status.success(), "{program}: {}", String::from_utf8_lossy(&out.stderr));
}

/// A program, first, and all that it started.
fn family(pid: u32) -> Vec<u32> {
    let mut all = vec![pid];
    let mut at = 0;
    while let Some(pid) = all.get(at) {
        let out = Command::new("pgrep").args(["-P", &pid.to_string()]).output().unwrap();
        all.extend(String::from_utf8_lossy(&out.stdout).lines().filter_map(|l| l.parse::<u32>().ok()));
        at += 1;
    }
    all
}

/// Starts a server and waits until it listens. When it does not, its own words say why.
fn serve(command: &mut Command, port: u16, said: &Path) -> Child {
    let log = fs::File::create(said).unwrap();
    let mut child =
        command.stdout(log.try_clone().unwrap()).stderr(log).stdin(Stdio::null()).spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(15);
    while let Err(why) = TcpStream::connect(("127.0.0.1", port)) {
        let ended = child.try_wait().unwrap();
        assert!(
            Instant::now() < end && ended.is_none(),
            "nothing listens on {port}: {why}, {ended:?}: {}",
            fs::read_to_string(said).unwrap()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

pub struct Haldir {
    bin: PathBuf,
    pub config: PathBuf,
    http: u16,
    child: Option<Child>,
}

impl Haldir {
    /// Rotates its log after a few events, so every test meets rotated files.
    pub fn start(bin: &Path, dir: &Path) -> Self {
        let config = dir.join("haldir.toml");
        let data = dir.join("data");
        let bin_text = bin.to_str().unwrap();
        run(bin_text, &["init", "--output", config.to_str().unwrap(), "--data-dir", data.to_str().unwrap()]);
        let (http, admin, check) = (free_port(), free_port(), free_port());
        let text = fs::read_to_string(&config)
            .unwrap()
            .replace("\"127.0.0.1:8080\"", &format!("\"127.0.0.1:{http}\""))
            .replace("\"127.0.0.1:9090\"", &format!("\"127.0.0.1:{admin}\""))
            .replace("\"127.0.0.1:9091\"", &format!("\"127.0.0.1:{check}\""))
            .replace("[ssh]\nenabled = true", "[ssh]\nenabled = false")
            .replace(
                "metrics_enabled = true",
                "metrics_enabled = true\naudit_max_bytes = 6000\naudit_max_backups = 40",
            );
        fs::write(&config, text + "\n[waf]\nenabled = true\n").unwrap();
        let mut haldir = Self { bin: bin.to_path_buf(), config, http, child: None };
        haldir.restart();
        haldir
    }

    pub fn restart(&mut self) {
        self.stop();
        let mut command = Command::new(&self.bin);
        command.args(["run", "--quiet", "--config"]).arg(&self.config);
        self.child = Some(serve(&mut command, self.http, &self.config.with_extension("said")));
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    /// Hangs it, or lets it go on.
    pub fn freeze(&self, on: bool) {
        self.signal(if on { "-STOP" } else { "-CONT" });
    }

    /// Makes it read its file again.
    pub fn reload(&self) {
        self.signal("-HUP");
    }

    /// The same, and waits until it has said what it thinks of the file.
    pub fn reload_and_wait(&self) {
        let said =
            || fs::read_to_string(self.config.with_extension("said")).unwrap().matches("reload").count();
        let (before, end) = (said(), Instant::now() + Duration::from_secs(10));
        self.reload();
        while said() == before {
            assert!(Instant::now() < end, "it never read its file again");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn signal(&self, signal: &str) {
        let pid = self.child.as_ref().unwrap().id().to_string();
        assert!(Command::new("kill").args([signal, &pid]).status().unwrap().success());
    }

    pub fn http(&self) -> u16 {
        self.http
    }

    /// One attack. Its path tells it apart from the others.
    pub fn attack(&self, number: usize) {
        self.visit(&format!("/hit-{number}?q=1%27%20OR%201=1--"), &format!("203.0.113.{}", number % 250 + 1));
    }

    pub fn visit(&self, path: &str, ip: &str) {
        let mut stream = TcpStream::connect(("127.0.0.1", self.http)).unwrap();
        write!(stream, "GET {path} HTTP/1.1\r\nHost: test\r\nX-Forwarded-For: {ip}\r\n\r\n",).unwrap();
        // The answer is slow on purpose; its first byte means the request was judged.
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let _ = stream.read(&mut [0; 1]);
    }
}

impl Drop for Haldir {
    fn drop(&mut self) {
        self.stop();
    }
}

/// An sshd that lets the current user in with a key made for it.
pub struct Sshd {
    dir: PathBuf,
    pub port: u16,
    child: Option<Child>,
}

impl Sshd {
    pub fn start(dir: &Path) -> Self {
        for key in ["host_key", "id"] {
            let file = dir.join(key);
            run("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f", file.to_str().unwrap()]);
        }
        fs::copy(dir.join("id.pub"), dir.join("authorized_keys")).unwrap();
        let port = free_port();
        let d = dir.display();
        let config = dir.join("sshd_config");
        fs::write(
            &config,
            format!(
                "ListenAddress 127.0.0.1:{port}\nHostKey {d}/host_key\nPidFile none\nStrictModes no\nUsePAM no\n\
                 AuthorizedKeysFile {d}/authorized_keys\nPasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\n"
            ),
        )
        .unwrap();
        // Recent versions stop listening to an address after a few failed logins, which some
        // tests cause on purpose. Older ones do not know the option.
        let lenient = ["-o", "PerSourcePenalties=no"];
        let known = Command::new("/usr/sbin/sshd").arg("-t").arg("-f").arg(&config).args(lenient).output();
        if known.unwrap().status.success() {
            let text = fs::read_to_string(&config).unwrap();
            fs::write(&config, text + "PerSourcePenalties no\n").unwrap();
        }
        fs::write(
            dir.join("ssh_config"),
            format!(
                "Host aurora\n  HostName 127.0.0.1\n  Port {port}\n  IdentityFile {d}/id\n  IdentitiesOnly yes\n  \
                 IdentityAgent none\n  UserKnownHostsFile {d}/known_hosts\n  GlobalKnownHostsFile /dev/null\n\
                 Host *.example\n"
            ),
        )
        .unwrap();
        let mut sshd = Self { dir: dir.to_path_buf(), port, child: None };
        sshd.trust();
        sshd.restart();
        sshd
    }

    /// Puts programs of the test before those of the system, for whoever logs in.
    pub fn programs(&mut self, all: &[(&str, &str)]) {
        let dir = self.dir.join("programs");
        fs::create_dir_all(&dir).unwrap();
        for (name, script) in all {
            fs::write(dir.join(name), format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let config = self.dir.join("sshd_config");
        let text = fs::read_to_string(&config).unwrap();
        fs::write(&config, format!("{text}SetEnv PATH={}:/usr/bin:/bin:/usr/sbin:/sbin\n", dir.display()))
            .unwrap();
        self.restart();
    }

    /// Makes the server a known host.
    pub fn trust(&self) {
        let key = fs::read_to_string(self.dir.join("host_key.pub")).unwrap();
        self.known_hosts(&format!("[127.0.0.1]:{} {key}", self.port));
    }

    pub fn known_hosts(&self, text: &str) {
        fs::write(self.dir.join("known_hosts"), text).unwrap();
    }

    pub fn restart(&mut self) {
        self.stop();
        let mut command = Command::new("/usr/sbin/sshd");
        command.arg("-De").arg("-f").arg(self.dir.join("sshd_config"));
        self.child = Some(serve(&mut command, self.port, &self.dir.join("sshd.said")));
    }

    /// The server and its connections stay, but say nothing any more, as after a sleep.
    pub fn freeze(&self) {
        self.signal("-STOP");
    }

    /// They go on, and read what was sent to them meanwhile.
    pub fn thaw(&self) {
        self.signal("-CONT");
    }

    fn signal(&self, signal: &str) {
        for pid in family(self.child.as_ref().unwrap().id()) {
            let _ = Command::new("kill").args([signal, &pid.to_string()]).stderr(Stdio::null()).status();
        }
    }

    /// Logins refused so far.
    pub fn refused(&self) -> usize {
        fs::read_to_string(self.dir.join("sshd.said")).unwrap().matches("authenticating user").count()
    }

    /// Ends the server and every connection it serves.
    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let all = family(child.id());
            let _ = child.kill();
            for pid in &all[1..] {
                let _ = Command::new("kill").args(["-9", &pid.to_string()]).stderr(Stdio::null()).status();
            }
            let _ = child.wait();
        }
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Writes `dashboard.toml` for one node.
pub fn configure(home: &Path, host: &str, haldir: &Haldir) {
    let bin = fs::canonicalize(&haldir.bin).unwrap();
    fs::create_dir_all(home.join(".haldir")).unwrap();
    fs::write(
        home.join(".haldir/dashboard.toml"),
        format!(
            "ssh_config = \"{}/ssh_config\"\n[[nodes]]\nhost = \"{host}\"\nconfig = \"{}\"\nbinary = \"{}\"\n",
            home.display(),
            haldir.config.display(),
            bin.display()
        ),
    )
    .unwrap();
}

/// The dashboard without its web server.
pub struct Dashboard {
    pub fleet: Fleet,
    pub nodes: Nodes,
    sources: Arc<Sources>,
}

impl Dashboard {
    pub async fn open(home: &Path) -> Self {
        let fleet = Fleet::new(false);
        let sources = Arc::new(Sources::new(HashMap::new()));
        let nodes = Nodes::open(home, fleet.clone(), Arc::clone(&sources)).await.unwrap();
        Self { fleet, nodes, sources }
    }

    pub fn view(&self, id: &str) -> NodeView {
        self.fleet.snapshot().nodes.into_iter().find(|n| &*n.id == id).unwrap()
    }

    /// Waits for a node to be as described.
    pub async fn wait(&self, id: &str, what: &str, seconds: u64, ok: impl Fn(&NodeView) -> bool) -> NodeView {
        let end = Instant::now() + Duration::from_secs(seconds);
        loop {
            let view = self.view(id);
            if ok(&view) {
                return view;
            }
            assert!(Instant::now() < end, "never {what}: {view:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn live(&self, id: &str) -> NodeView {
        self.wait(id, "live", 30, |n| n.link == Link::Live).await
    }

    fn events(&self) -> Vec<ThreatEvent> {
        query::events(&self.fleet, &EventFilter { limit: 10_000, ..EventFilter::default() }).events
    }

    /// Numbers of the attacks received, oldest first, once there are at least `count`.
    pub async fn attacks(&self, count: usize) -> Vec<usize> {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            let numbers = |e: &ThreatEvent| e.path.as_deref()?.strip_prefix("/hit-")?.parse().ok();
            let mut found: Vec<usize> = self.events().iter().filter_map(numbers).collect();
            if found.len() >= count {
                found.sort_unstable();
                return found;
            }
            assert!(Instant::now() < end, "only {} of {count} attacks arrived", found.len());
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    pub async fn source(&self, id: &str) -> Arc<Source> {
        self.sources.read().await.get(id).cloned().unwrap()
    }

    pub async fn ask(&self, id: &str, command: ReadCommand) -> Result<serde_json::Value, SourceError> {
        let source = self.source(id).await;
        source.query(&command).await.map(|text| serde_json::from_str(&text).unwrap())
    }
}

pub fn recent(ts: Option<u64>) -> bool {
    ts.is_some_and(|ts| ts.abs_diff(now_ms()) < 60_000)
}
