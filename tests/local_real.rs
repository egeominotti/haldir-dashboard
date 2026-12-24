//! This computer as a node, with a real Haldir and no ssh.
#![allow(clippy::unwrap_used)]

mod support;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use haldir_dashboard::source::{ReadCommand, SafeUri};
use support::{Dashboard, Haldir, configure, haldir_bin, recent, temp_dir};

#[tokio::test(flavor = "multi_thread")]
async fn this_computer_is_watched_and_answers() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    configure(dir.path(), "localhost", &haldir);
    (0..5).for_each(|n| haldir.attack(n));

    let dashboard = Dashboard::open(dir.path()).await;
    let view = dashboard.live("localhost").await;
    assert_eq!((view.version.as_deref(), view.supported), (Some("0.3.6"), true));
    assert_eq!(
        (view.mode.as_deref(), view.shadow, view.live_events),
        (Some("standalone"), Some(false), true)
    );
    assert_eq!((view.dead_letters, view.error), (Some(0), None));
    assert!(recent(view.history_from));
    (5..60).for_each(|n| haldir.attack(n));
    assert_eq!(dashboard.attacks(60).await, (0..60).collect::<Vec<_>>());
    dashboard.wait("localhost", "banning", 10, |n| n.bans.is_some_and(|b| b > 50)).await;

    let ask = |command| dashboard.ask("localhost", command);
    assert_eq!(ask(ReadCommand::Doctor).await.unwrap()["checks"][0]["name"], "binary");
    assert!(ask(ReadCommand::Canaries).await.unwrap().as_array().unwrap().len() >= 3);
    assert_eq!(ask(ReadCommand::Mesh).await.unwrap()["local_version"], "0.3.6");
    assert_eq!(ask(ReadCommand::DeadLetters).await.unwrap(), serde_json::json!([]));
    assert!(ask(ReadCommand::Report).await.unwrap()["timelines"].is_array());
    let uri = SafeUri::parse("/a?q=1' OR 1=1--; $(reboot)").unwrap();
    let check = ReadCommand::Check { uri: uri.clone(), ip: Some("2001:db8::9".parse().unwrap()) };
    let answer = ask(check).await.unwrap();
    assert_eq!(
        (answer["uri"].as_str(), answer["client_ip"].as_str()),
        (Some(uri.as_str()), Some("2001:db8::9"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_version_stays_visible_but_is_not_supported() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    configure(dir.path(), "localhost", &haldir);
    let newer = dir.path().join("newer");
    let script = format!(
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 'haldir 0.4.0' && exit\nexec '{}' \"$@\"\n",
        bin.display()
    );
    fs::write(&newer, script).unwrap();
    fs::set_permissions(&newer, fs::Permissions::from_mode(0o755)).unwrap();
    let toml = dir.path().join(".haldir/dashboard.toml");
    let text = fs::read_to_string(&toml).unwrap();
    let (kept, _) = text.split_once("binary = ").unwrap();
    fs::write(&toml, format!("{kept}binary = \"{}\"\n", newer.display())).unwrap();

    let dashboard = Dashboard::open(dir.path()).await;
    let view = dashboard.live("localhost").await;
    assert_eq!((view.version.as_deref(), view.supported), (Some("0.4.0"), false));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_audit_log_nothing_is_claimed_about_the_past() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let mut haldir = Haldir::start(&bin, dir.path());
    let text = fs::read_to_string(&haldir.config).unwrap();
    fs::write(&haldir.config, text.replace("audit_jsonl_path", "# audit_jsonl_path")).unwrap();
    haldir.restart();
    configure(dir.path(), "localhost", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    let view = dashboard.live("localhost").await;
    assert_eq!((view.live_events, view.history_from), (false, None));
}
