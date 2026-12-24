//! This computer as a node, with a real Haldir and no ssh.
#![allow(clippy::unwrap_used)]

mod support;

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
