//! This computer as a node, with a real Haldir and no ssh.
#![allow(clippy::unwrap_used)]

mod support;

use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use haldir_dashboard::actions::{catalogue, form, toml_edit};
use haldir_dashboard::source::{Header, Method, ReadCommand, Request, SafeText, SafeUri};
use support::{Dashboard, Haldir, configure, haldir_bin, recent, temp_dir, version};

fn patch(version: &str) -> u32 {
    version.rsplit('.').next().and_then(|p| p.parse().ok()).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn this_computer_is_watched_and_answers() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    configure(dir.path(), "localhost", &haldir);
    (0..5).for_each(|n| haldir.attack(n));

    let dashboard = Dashboard::open(dir.path()).await;
    let view = dashboard.live("localhost").await;
    let version = version(&bin);
    assert_eq!((view.version.as_deref(), view.supported), (Some(&*version), true));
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
    assert_eq!(ask(ReadCommand::Mesh).await.unwrap()["local_version"], version);
    assert_eq!(ask(ReadCommand::DeadLetters).await.unwrap(), serde_json::json!([]));
    assert!(ask(ReadCommand::Report { hours: 24, rows: 100 }).await.unwrap()["timelines"].is_array());
    let uri = SafeUri::parse("/a?q=1' OR 1=1--; $(reboot)").unwrap();
    let mut request = Request::new(uri.clone());
    request.ip = Some("2001:db8::9".parse().unwrap());
    let answer = ask(ReadCommand::Check(Box::new(request))).await.unwrap();
    assert_eq!(
        (answer["uri"].as_str(), answer["client_ip"].as_str()),
        (Some(uri.as_str()), Some("2001:db8::9"))
    );
    // Whatever is typed arrives as it is, and nothing of it runs.
    let ran = dir.path().join("ran");
    let nasty =
        format!("-x' ; touch {0}; $(touch {0}) `touch {0}` \"\n{{{{7*7}}}} ' OR 1=1 --", ran.display());
    let text = |raw: &str| SafeText::try_from(raw.to_owned()).unwrap();
    let mut request = Request::new(SafeUri::parse("/login").unwrap());
    request.method = Method::Post;
    request.headers = vec![Header::try_from(format!("X-A: {}", nasty.replace('\n', " "))).unwrap()];
    request.body = Some(text(&nasty));
    let answer = ask(ReadCommand::Check(Box::new(request))).await.unwrap();
    assert_ne!(answer["decision"], "allow", "{answer}");
    assert!(!ran.exists());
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

/// The form offers what Haldir really has: a file with every default is accepted, and so is every
/// choice in the list.
#[tokio::test(flavor = "multi_thread")]
async fn the_catalogue_matches_the_real_program() {
    let Some(bin) = haldir_bin() else { return };
    let dir = temp_dir();
    let haldir = Haldir::start(&bin, dir.path());
    configure(dir.path(), "localhost", &haldir);
    let dashboard = Dashboard::open(dir.path()).await;
    dashboard.live("localhost").await;
    let source = dashboard.source("localhost").await;
    let node = source.remote().unwrap();
    let ours = patch(&version(&bin));
    let known = || catalogue::all().iter().filter(|s| s.since.as_deref().is_none_or(|v| patch(v) <= ours));
    let defaults = known().filter_map(|s| Some((s.name.clone(), s.default.clone()?))).collect();
    let all = form::set("", &defaults).unwrap();
    node.check_config(&all).await.map_err(|why| why.text()).unwrap();
    assert!(toml_edit::needs_restart("", &all).unwrap().is_empty());
    for setting in known().filter(|s| s.name != "enforce.alert_format") {
        for choice in setting.choices.iter().flatten() {
            let text = form::set(&all, &[(setting.name.clone(), choice.as_str().into())].into()).unwrap();
            let taken = node.check_config(&text).await.map_err(|why| why.text());
            // A choice can need another setting, but it is never unknown.
            assert!(!taken.is_err_and(|why| why.contains("unknown variant")), "{} = {choice}", setting.name);
        }
    }
    let wrong = node.check_config("mode = \"standalone\"\nnonsense = 1\n").await;
    assert_eq!(wrong.map_err(|why| why.text()), Err("line 2: unknown field `nonsense`".to_owned()));
}

/// Haldir names what it knows when it meets something it does not know.
#[test]
fn no_setting_of_the_real_program_is_missing() {
    let Some(bin) = haldir_bin() else { return };
    let file = temp_dir();
    let file = file.path().join("haldir.toml");
    let keys = |section: &str| -> BTreeSet<String> {
        fs::write(&file, format!("{section}\nnonsense = 1\n")).unwrap();
        let out = Command::new(&bin).args(["validate-config", "--config"]).arg(&file).output().unwrap();
        let said = String::from_utf8(out.stderr).unwrap();
        let (_, known) = said.split_once("unknown field `nonsense`, expected ").expect(&said);
        known.split('`').skip(1).step_by(2).map(str::to_owned).collect()
    };
    let ours = patch(&version(&bin));
    let known = catalogue::all().iter().filter(|s| s.since.as_deref().is_none_or(|v| patch(v) <= ours));
    let known: BTreeSet<String> = known.map(|s| s.name.clone()).collect();
    let sections: BTreeSet<&str> = known.iter().filter_map(|name| Some(name.split_once('.')?.0)).collect();
    let mut real = BTreeSet::new();
    for key in keys("") {
        if sections.contains(&*key) {
            real.extend(keys(&format!("[{key}]")).into_iter().map(|name| format!("{key}.{name}")));
        } else {
            real.insert(key);
        }
    }
    assert_eq!(known.symmetric_difference(&real).collect::<Vec<_>>(), Vec::<&String>::new());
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
