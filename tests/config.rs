#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;

use haldir_dashboard::config::{self, AlertChanges, Host, NodeConfig, RemotePath, UnitName, UserName};
use haldir_dashboard::setup;
use tempfile::TempDir;

fn host(name: &str) -> Host {
    Host::parse(name).unwrap()
}

#[test]
fn no_file_means_no_nodes_and_adding_creates_a_private_one() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(".haldir/dashboard.toml");
    assert_eq!(config::load(&path).unwrap().nodes, []);
    config::add(&path, &[host("aurora"), host("borea"), host("aurora")]).unwrap();
    let nodes = config::load(&path).unwrap().nodes;
    assert_eq!(nodes, [NodeConfig::new(host("aurora")), NodeConfig::new(host("borea"))]);
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "no temporary file is left");
}

#[test]
fn what_a_person_wrote_is_kept() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("dashboard.toml");
    let written = "# my fleet\nssh_config = \"/tmp/other\"\n[[nodes]]\nhost = \"aurora\" # main\nconfig = \"/srv/h.toml\"\nuser = \"trap\"";
    fs::write(&path, written).unwrap();
    let config = config::add(&path, &[host("aurora"), host("borea")]).unwrap();
    assert!(fs::read_to_string(&path).unwrap().starts_with(written));
    assert_eq!(config, config::load(&path).unwrap());
    assert_eq!(config.nodes[0].config, Some(RemotePath::parse("/srv/h.toml").unwrap()));
    assert_eq!(config.nodes[0].user, Some(UserName::parse("trap").unwrap()));
    assert_eq!(config.nodes[1], NodeConfig::new(host("borea")));
}

#[test]
fn a_file_with_a_mistake_is_explained_and_never_overwritten() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("dashboard.toml");
    for (text, says) in [
        ("[[nodes]\nhost = 1", "line 1"),
        ("[[nodes]]\nhots = \"aurora\"", "hots"),
        ("[[nodes]]\nhost = \"-oProxyCommand=reboot\"", "cannot be used as a host"),
        ("[[nodes]]\nhost = \"a\"\n[[nodes]]\nhost = \"a\"", "listed twice"),
        ("[[nodes]]\nhost = \"a\"\nconfig = \"haldir.toml\"", "absolute path"),
    ] {
        fs::write(&path, text).unwrap();
        let error = config::load(&path).unwrap_err();
        assert!(error.contains("dashboard.toml") && error.contains(says), "{error}");
        assert_eq!(config::add(&path, &[host("borea")]).unwrap_err(), error);
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    // Valid, but a table cannot be appended to it.
    let inline = "nodes = [{ host = \"aurora\" }]\n";
    fs::write(&path, inline).unwrap();
    assert!(config::add(&path, &[host("borea")]).unwrap_err().contains("[[nodes]]"));
    assert_eq!(fs::read_to_string(&path).unwrap(), inline);
}

#[test]
fn an_unreadable_file_is_not_an_empty_one() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("dashboard.toml");
    fs::create_dir(&path).unwrap();
    assert!(config::load(&path).unwrap_err().starts_with("Cannot read"));
    assert!(config::add(&path, &[host("borea")]).is_err());
}

#[test]
fn a_host_is_never_an_option_or_a_command() {
    for bad in
        ["", "-oProxyCommand=x", "a b", "a;b", "$(a)", "a`b`", "a\nb", "*", "!a", "a'b", "é", "a%h", "a/b"]
    {
        assert!(Host::parse(bad).is_err(), "{bad:?}");
    }
    for good in ["aurora", "web-1.example", "203.0.113.5", "_x"] {
        assert!(Host::parse(good).is_ok(), "{good}");
    }
    assert!(UserName::parse("-u").is_err() && UserName::parse("a b").is_err());
}

#[test]
fn only_concrete_aliases_are_offered() {
    let home = TempDir::new().unwrap();
    let ssh = home.path().join(".ssh");
    fs::create_dir_all(ssh.join("conf.d")).unwrap();
    fs::write(
        ssh.join("config"),
        "Include conf.d/*.conf ~/extra\n\
         # Host commented\n\
         Host aurora borea *.example !cobalto web?\n  HostName 203.0.113.5\n\
         host=delta\n\
         \tHOST \"eco\" # faro\n\
         Match host giada\n  User root\n\
         Host *\n  ServerAliveInterval 5\n\
         Host aurora -oops\n\
         Include config\n",
    )
    .unwrap();
    fs::write(ssh.join("conf.d/20.conf"), "Host second\n").unwrap();
    fs::write(ssh.join("conf.d/10.conf"), "Host first\n").unwrap();
    fs::write(ssh.join("conf.d/.hidden.conf"), "Host hidden\n").unwrap();
    fs::write(ssh.join("conf.d/other.txt"), "Host other\n").unwrap();
    fs::write(home.path().join("extra"), "Host third\n").unwrap();
    let mut hosts = setup::hosts(home.path(), None);
    hosts.retain(|h| h != "localhost");
    assert_eq!(hosts, ["first", "second", "third", "aurora", "borea", "delta", "eco"]);

    let other = home.path().join("other_config");
    fs::write(&other, "Host elsewhere\nInclude conf.d/10.conf\n").unwrap();
    let mut hosts = setup::hosts(home.path(), Some(&other));
    hosts.retain(|h| h != "localhost");
    assert_eq!(hosts, ["elsewhere", "first"]);
    assert!(setup::hosts(&home.path().join("nobody"), None).iter().all(|h| h == "localhost"));
}

#[test]
fn a_node_can_leave_or_move() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("dashboard.toml");
    let written = "# mine\n[[nodes]]\nhost = \"aurora\" # main\nuser = \"trap\"\n\n[[nodes]]\nhost = \"borea\"\n\n[alerts]\ndesktop = true\n";
    fs::write(&path, written).unwrap();
    let config = Some(RemotePath::parse("/srv/h.toml").unwrap());
    let moved = NodeConfig { config, ..NodeConfig::new(host("aurora")) };
    assert_eq!(config::update(&path, &moved).unwrap().nodes[0], moved);
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text, written.replace("user = \"trap\"", "config = \"/srv/h.toml\""));
    assert!(config::update(&path, &NodeConfig::new(host("cirrus"))).is_err());

    let left = config::remove(&path, &host("aurora")).unwrap();
    assert_eq!(left.nodes, [NodeConfig::new(host("borea"))]);
    assert!(left.alerts.desktop);
    assert!(config::remove(&path, &host("borea")).unwrap().nodes.is_empty());
    config::add(&path, &[host("delta")]).unwrap();
    assert_eq!(config::load(&path).unwrap().nodes.len(), 1);
}

/// What a person wrote around the settings is theirs.
#[test]
fn comments_and_line_ends_outlive_every_change() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("dashboard.toml");
    let before = "# Our fleet\n# Ask Anna first\n\n# the web server\n[[nodes]]\nhost = \"aurora\"\nservice = \"haldir\" # \
                  not the usual one\n\n# the database\n[[nodes]]\nhost = \"borea\"\n\n# at night too\n[alerts]\n# on \
                  this Mac\ndesktop = true # and nowhere else\n";
    for ends in ["\n", "\r\n"] {
        let on_disk = |text: &str| text.replace('\n', ends);
        fs::write(&path, on_disk(before)).unwrap();
        let mut node = NodeConfig::new(host("aurora"));
        node.service = Some(UnitName::parse("other").unwrap());
        config::update(&path, &node).unwrap();
        config::set_alerts(&path, &AlertChanges { desktop: Some(false), ..Default::default() }).unwrap();
        let changed = before.replace("\"haldir\"", "\"other\"").replace("= true", "= false");
        assert_eq!(fs::read_to_string(&path).unwrap(), on_disk(&changed));
        config::remove(&path, &host("aurora")).unwrap();
        let (_, rest) = changed.split_once("# the database").unwrap();
        let left = format!("# Our fleet\n# Ask Anna first\n\n# the database{rest}");
        assert_eq!(fs::read_to_string(&path).unwrap(), on_disk(&left));
        config::add(&path, &[host("cirrus")]).unwrap();
        let more = format!("{left}\n[[nodes]]\nhost = \"cirrus\"\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), on_disk(&more));
    }
    fs::write(&path, "# Our fleet\n[[nodes]]\nhost = \"aurora\"\n").unwrap();
    config::remove(&path, &host("aurora")).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "# Our fleet\n\n");
}

#[test]
fn alerts_are_set_without_showing_the_address() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(".haldir/dashboard.toml");
    let secret = "https://hooks.slack.com/services/T0/B0/hidden";
    let set = |webhook: Option<&str>, desktop: bool| {
        let (webhook, desktop) = (webhook.map(str::to_owned), Some(desktop));
        config::set_alerts(&path, &AlertChanges { webhook, desktop, ..Default::default() })
    };
    assert!(set(Some(secret), false).unwrap().alerts.webhook.is_some());
    let kept = set(None, true).unwrap().alerts;
    assert!(kept.webhook.is_some() && kept.desktop);
    let wrong = set(Some("http://example.org/hidden"), true).unwrap_err();
    assert_eq!(wrong, "The `webhook` address must start with https://.", "the file has no mistake");
    assert!(fs::read_to_string(&path).unwrap().contains(secret), "a refused address changes nothing");
    let versions =
        |on| config::set_alerts(&path, &AlertChanges { versions: on, ..Default::default() }).unwrap().alerts;
    assert!(!versions(None).versions && versions(Some(true)).versions, "only for who asks for it");
    let kept = versions(None);
    assert!(kept.versions && kept.attacks && kept.desktop && kept.webhook.is_some(), "the rest stays");
    assert!(!set(Some(" "), false).unwrap().alerts.any());
    assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
}

/// Taken out by hand, or from another dashboard, while the page still shows it.
#[test]
fn a_node_that_is_not_in_the_file_any_more_can_leave() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("dashboard.toml");
    for text in ["# nobody\n", "[[nodes]]\nhost = \"borea\"\n", "nodes = [{ host = \"borea\" }]\n"] {
        fs::write(&path, text).unwrap();
        config::remove(&path, &host("aurora")).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }
    fs::remove_file(&path).unwrap();
    config::remove(&path, &host("aurora")).unwrap();
    assert!(!path.exists(), "nothing to write down");
}

/// Two dashboards can run at the same time, each with its own page.
#[test]
fn changes_from_two_dashboards_do_not_undo_each_other() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join(".haldir/dashboard.toml");
    std::thread::scope(|scope| {
        for name in ["a", "b", "c", "d"] {
            let path = &path;
            scope.spawn(move || {
                for n in 0..10 {
                    config::add(path, &[host(&format!("{name}{n}"))]).unwrap();
                    let desktop = Some(n % 2 == 0);
                    config::set_alerts(path, &AlertChanges { desktop, ..Default::default() }).unwrap();
                }
            });
        }
    });
    assert_eq!(config::load(&path).unwrap().nodes.len(), 40);
}
