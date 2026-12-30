//! What is left on this computer after a connection. Needs no Haldir.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use support::{Dashboard, Sshd, temp_dir};

fn running(pattern: &str) -> usize {
    let out = Command::new("pgrep").args(["-f", pattern]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).lines().count()
}

fn configure(home: &Path) {
    fs::create_dir_all(home.join(".haldir")).unwrap();
    let text = format!("ssh_config = \"{}/ssh_config\"\n[[nodes]]\nhost = \"aurora\"\n", home.display());
    fs::write(home.join(".haldir/dashboard.toml"), text).unwrap();
}

/// `nc` goes on after its input ends, for as long as the server says nothing. ssh ends it, but not when
/// ssh itself is killed.
#[tokio::test(flavor = "multi_thread")]
async fn a_proxy_command_ends_with_its_connection() {
    if !Path::new("/usr/bin/nc").exists() {
        println!("skipped: there is no nc");
        return;
    }
    let dir = temp_dir();
    let sshd = Sshd::start(dir.path());
    let config = dir.path().join("ssh_config");
    let proxy = format!("  ProxyCommand /usr/bin/nc 127.0.0.1 {}\n", sshd.port);
    let text =
        fs::read_to_string(&config).unwrap().replacen("Host aurora\n", &format!("Host aurora\n{proxy}"), 1);
    fs::write(&config, text).unwrap();
    configure(dir.path());
    let proxies = format!("nc 127.0.0.1 {}$", sshd.port);
    let dashboard = Dashboard::open(dir.path()).await;
    let end = Instant::now() + Duration::from_secs(10);
    while running(&proxies) == 0 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(running(&proxies), 1);
    sshd.freeze();
    dashboard.nodes.close().await;
    let end = Instant::now() + Duration::from_secs(3);
    while running(&proxies) > 0 && Instant::now() < end {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let left = running(&proxies);
    sshd.thaw();
    assert_eq!(left, 0);
}
