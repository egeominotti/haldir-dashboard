//! A real Haldir behind stand-ins for systemd that do what its own unit says.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use haldir_dashboard::source::Source;
use haldir_dashboard::source::apply::Apply;
use haldir_dashboard::source::trouble::Trouble;
use support::{Dashboard, Haldir, Sshd, configure, haldir_bin, temp_dir, version};

const SUDO: &str = "while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"";
const RUNUSER: &str = "shift 3; exec \"$@\"";

fn patch(version: &str) -> u32 {
    version.rsplit('.').next().and_then(|p| p.parse().ok()).unwrap()
}

/// Runs Haldir, starts it again when it ends, and keeps what it says as a journal.
struct Service {
    around: Child,
    pid: PathBuf,
    haldir: Haldir,
    bin: PathBuf,
}

impl Service {
    /// The program is a copy: some changes replace it.
    fn start(dir: &Path, change: impl Fn(String) -> String) -> Option<Self> {
        let bin = dir.join("haldir");
        fs::copy(haldir_bin()?, &bin).unwrap();
        let mut haldir = Haldir::start(&bin, dir);
        haldir.stop();
        let text = fs::read_to_string(&haldir.config).unwrap();
        fs::write(&haldir.config, change(text)).unwrap();
        let (pid, log) = (dir.join("pid"), dir.join("journal"));
        let script = format!(
            "while :; do '{}' run --quiet --config '{}' >> '{}' 2>&1 & echo $! > '{}'; wait; done",
            bin.display(),
            haldir.config.display(),
            log.display(),
            pid.display()
        );
        let mut command = Command::new("/bin/sh");
        let around = command.args(["-c", &script]).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        Some(Self { around: around.unwrap(), pid, haldir, bin })
    }

    /// The unit of the installer: from 0.3.14 `haldir reload` waits for the answer of Haldir, and
    /// before that a signal was sent and nothing more.
    fn programs(&self) -> [(&'static str, String); 4] {
        let (bin, config, pid) = (self.bin.display(), self.haldir.config.display(), self.pid.display());
        let log = self.pid.with_file_name("journal");
        let log = log.display();
        let reload = if patch(&version(&self.bin)) >= 14 {
            format!("MAINPID=$p {bin} reload --config {config} --pid $p >> {log} 2>&1")
        } else {
            "kill -HUP $p".to_owned()
        };
        let systemctl = format!(
            "p=$(cat {pid})\n\
             case \"$*\" in\n\
             reload*) {reload} || {{\n\
               echo 'haldir.service: Control process exited, code=exited, status=1/FAILURE' >> {log}\n\
               echo 'Reload failed for haldir.service - Haldir.' >> {log}\n\
               echo 'Job for haldir.service failed because the control process exited with error code.' >&2\n\
               echo 'See \"systemctl status haldir.service\" and \"journalctl -xeu haldir.service\" for details.' >&2\n\
               exit 1; }};;\n\
             restart*) kill $p; while [ \"$(cat {pid})\" = $p ]; do sleep 0.1; done;;\n\
             *CanReload*) echo CanReload=yes;;\n\
             *ExecStart*) echo LoadState=loaded; echo \"User=$(id -un)\"\n\
               echo 'ExecStart={{ path={bin} ; argv[]={bin} run --config {config} ; }}';;\n\
             *SubState*) echo ActiveState=active; echo SubState=running;;\n\
             esac"
        );
        let journalctl = format!(
            "after=0\n\
             for a; do case $a in\n\
               --show-cursor) echo \"-- cursor: $(($(wc -l < {log})))\"; exit;;\n\
               --after-cursor=*) after=${{a#*=}};;\n\
             esac; done\n\
             tail -n +$((after + 1)) {log} | tail -n 80"
        );
        [
            ("systemctl", systemctl),
            ("journalctl", journalctl),
            ("sudo", SUDO.to_owned()),
            ("runuser", RUNUSER.to_owned()),
        ]
    }

    async fn watched(&self, dir: &Path) -> (Sshd, Dashboard, Arc<Source>) {
        let mut sshd = Sshd::start(dir);
        let programs = self.programs();
        sshd.programs(&programs.each_ref().map(|(name, text)| (*name, text.as_str())));
        configure(dir, "aurora", &self.haldir);
        let dashboard = Dashboard::open(dir).await;
        dashboard.live("aurora").await;
        let source = dashboard.source("aurora").await;
        (sshd, dashboard, source)
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.around.kill();
        let _ = self.around.wait();
        let pid = fs::read_to_string(&self.pid).unwrap_or_default();
        let _ = Command::new("kill").args(["-9", pid.trim()]).stderr(Stdio::null()).status();
    }
}

/// `validate-config` takes the file, and only the running Haldir finds that a key is not there.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_the_running_haldir_refuses_is_told_with_its_reason() {
    let dir = temp_dir();
    let Some(service) = Service::start(dir.path(), |text| text) else { return };
    let (_sshd, dashboard, source) = service.watched(dir.path()).await;
    let node = source.remote().unwrap();
    let old = node.read_config().await.map_err(|why| why.text()).unwrap();
    let new = old.replacen("[http]\n", "[http]\npeer_ml_dsa_verify_keys = [\"/nope.pub\"]\n", 1);
    assert_ne!(old, new);

    let why = node.configure(&old, &new, Apply::Reload, false).await.map_err(|why| why.text()).unwrap_err();
    assert!(why.starts_with("Haldir refused it: ") && why.contains("`/nope.pub`"), "{why}");
    assert!(why.ends_with("The previous configuration is back and running"), "{why}");
    assert_eq!(fs::read_to_string(&service.haldir.config).unwrap(), old);

    // Written by hand, and then only read again.
    fs::write(&service.haldir.config, &new).unwrap();
    let why = node.reload().await.map_err(|why| why.text()).unwrap_err();
    assert!(why.starts_with("Haldir refused the configuration while loading it: "), "{why}");
    assert!(why.contains("`/nope.pub`"), "{why}");

    fs::write(&service.haldir.config, &old).unwrap();
    node.reload().await.map_err(|why| why.text()).unwrap();
    let new = old.replacen("shadow_mode = false", "shadow_mode = true", 1);
    let done = node.configure(&old, &new, Apply::Reload, true).await.map_err(|why| why.text()).unwrap();
    assert!(done.1.starts_with("Active now."), "{}", done.1);
    dashboard.nodes.close().await;
}

/// From 0.3.9 a Haldir that offers no counters does not say which version is running.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_version_without_counters_is_done() {
    let dir = temp_dir();
    let off = |text: String| text.replace("metrics_enabled = true", "metrics_enabled = false");
    let Some(service) = Service::start(dir.path(), off) else { return };
    fs::copy(&service.bin, service.bin.with_extension("prev")).unwrap();
    let (_sshd, dashboard, source) = service.watched(dir.path()).await;
    let node = source.remote().unwrap();
    let (_, to) = node.other_version(false).await.map_err(|why| why.text()).unwrap();
    let done = node.change_version(&to, false).await.map_err(|why| why.text()).unwrap();
    assert_eq!(done.1, format!("Haldir {} is running.", version(&service.bin)));
    dashboard.nodes.close().await;
}

/// The first order reaches Haldir and nobody hears so, the next `lost` ones do not reach it.
async fn silent_change(lost: u32) -> (String, String, bool) {
    let dir = temp_dir();
    let Some(service) = Service::start(dir.path(), |text| text) else { return Default::default() };
    let (_sshd, dashboard, source) = service.watched(dir.path()).await;
    let programs = service.programs();
    let count = dir.path().join("orders");
    let systemctl = format!(
        "case \"$*\" in reload*)\n\
           echo >> {count}; n=$(($(wc -l < {count})))\n\
           [ $n != 1 ] || {{ kill -HUP $(cat {pid}); sleep 2; }}\n\
           [ $n -gt $((1 + {lost})) ] || {{ echo 'Connection timed out' >&2; exit 1; }};;\n\
         esac\n{}",
        programs[0].1,
        count = count.display(),
        pid = service.pid.display()
    );
    for (name, text) in [("systemctl", systemctl.as_str()), ("journalctl", "exit 1")] {
        fs::write(dir.path().join("programs").join(name), format!("#!/bin/sh\n{text}\n")).unwrap();
    }
    let node = source.remote().unwrap();
    let old = node.read_config().await.map_err(|why| why.text()).unwrap();
    let new = old.replacen("shadow_mode = false", "shadow_mode = true", 1);
    assert_ne!(old, new);
    let why = node.configure(&old, &new, Apply::Reload, true).await.unwrap_err();
    let lost = matches!(why, Trouble::Lost(_));
    dashboard.nodes.close().await;
    (why.text(), fs::read_to_string(&service.haldir.config).unwrap().replace(&old, "old"), lost)
}

/// Haldir works with the new file while the old one is back: "Nothing was touched" would be wrong.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_file_that_was_taken_in_silence_is_not_forgotten() {
    if haldir_bin().is_none() {
        return;
    }
    let (why, file, lost) = silent_change(1).await;
    assert!(why.ends_with("The previous configuration is back and running") && !lost, "{why}");
    assert_eq!(file, "old");
    let (why, file, lost) = silent_change(9).await;
    assert!(why.ends_with("but Haldir may still work with the new one") && lost, "{why}");
    assert_eq!(file, "old");
}
