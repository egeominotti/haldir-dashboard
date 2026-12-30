//! Messages really sent with `curl` to a receiver on this computer.
#![allow(clippy::unwrap_used)]

mod support;

use std::path::Path;
use std::process::Command;
use std::time::Duration;

use haldir_dashboard::config;
use haldir_dashboard::watch::alert::{Alert, Problem};
use haldir_dashboard::watch::outbox::{Memory, Message};
use haldir_dashboard::watch::webhook::{Outcome, Service, Webhook, body};
use serde_json::json;
use support::receiver::Receiver;
use support::temp_dir;

const SECRET: &str = "T0SECRET1/B0SECRET2/tokenSECRET3";

fn webhook(url: &str) -> Webhook {
    serde_json::from_value(json!(url)).unwrap()
}

fn lost(node: &str, why: &str) -> Message {
    let alert = Alert::Lost {
        node: node.into(),
        problem: Problem::Unreachable,
        why: why.into(),
        since: 0,
        only: false,
    };
    Message::new(&alert, 200_000)
}

#[test]
fn only_encrypted_or_local_addresses_are_accepted() {
    for good in [
        "https://hooks.slack.com/services/a/b",
        "http://127.0.0.1:9/x",
        "http://localhost/x",
        "http://[::1]:9/x",
    ] {
        assert_eq!(webhook(good).check(), Ok(()), "{good}");
    }
    for bad in [
        "",
        "hooks.slack.com/x",
        "http://hooks.slack.com/x",
        "http://127.0.0.1@example.org/x",
        "http://127.0.0.1.example.org/x",
        "http://127.0.0.1:80@example.org/",
        "https://",
        "file:///etc/passwd",
        "https://a/b\nurl = \"file:///etc/passwd\"",
        "https://a/\" --output /tmp/x",
        "https://a/b\\c",
        "HTTPS",
    ] {
        let why = webhook(bad).check().unwrap_err();
        assert!(bad.len() < 6 || !why.contains(bad), "{why}");
    }
}

#[test]
fn services_are_recognised_by_their_address() {
    for (url, service) in [
        ("https://hooks.slack.com/services/a/b/c", Service::Slack),
        ("https://discord.com/api/webhooks/1/x", Service::Discord),
        ("https://canary.discord.com/api/webhooks/1/x", Service::Discord),
        ("https://notdiscord.com/api/webhooks/1/x", Service::Other),
        ("https://example.org/hooks.slack.com/services", Service::Other),
        ("https://hooks.slack.com.example.org/services", Service::Other),
        ("http://[::1]:8080/x", Service::Other),
    ] {
        assert_eq!(webhook(url).service(), service, "{url}");
    }
}

#[test]
fn text_from_servers_cannot_call_people_or_format() {
    let message = lost("aurora", "<!channel> @everyone <@U1> [a](https://evil.example) **b** `c` &amp;");
    let slack = body(Service::Slack, &message, 200_000).to_string();
    assert!(!slack.contains('<') && slack.contains("&lt;!channel&gt;") && slack.contains("&amp;amp;"));
    let discord = body(Service::Discord, &message, 200_000);
    let text = discord["content"].as_str().unwrap();
    assert!(text.contains("\\@everyone") && text.contains("\\*\\*b") && text.contains("\\[a\\]"), "{text}");
    assert_eq!(discord["allowed_mentions"], json!({ "parse": [] }));
    let other = body(Service::Other, &message, 200_000);
    assert_eq!((other["kind"].as_str(), other["node"].as_str()), (Some("node_unreachable"), Some("aurora")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_arrives_whole_and_its_address_stays_private() {
    let receiver = Receiver::start();
    receiver.answer(200, "ok", Duration::from_millis(1500));
    let hook = webhook(&receiver.url(SECRET));
    let nasty =
        "@/etc/passwd \" \\ \" --output /tmp/x\nurl = \"file:///etc/passwd\" ünï \u{1f600} $(id) `id`";
    let message = lost("aurora", nasty);
    let sending = tokio::spawn({
        let (hook, message) = (hook.clone(), message.clone());
        async move { hook.send(&message, 200_000).await }
    });
    tokio::time::sleep(Duration::from_millis(700)).await;
    let list = Command::new("ps").args(["-axww", "-o", "command"]).output().unwrap();
    // Other programs of this computer may well talk about the same words.
    let list = String::from_utf8_lossy(&list.stdout);
    let list = list.lines().filter(|l| l.starts_with("curl ")).collect::<Vec<_>>().join("\n");
    assert!(list.contains("curl -q -K -"), "curl was still running");
    assert!(!list.contains("SECRET") && !list.contains("aurora has been"), "nothing private in the list");
    assert_eq!(sending.await.unwrap(), Outcome::Sent);
    let got = receiver.take();
    assert_eq!(got.len(), 1);
    assert!(got[0].head.starts_with(&format!("POST /{SECRET} HTTP/1.1")));
    assert!(got[0].head.to_lowercase().contains("content-type: application/json"));
    assert_eq!(got[0].body, body(Service::Other, &message, 200_000));
    assert!(!format!("{hook:?}").contains("SECRET"));
}

#[tokio::test(flavor = "multi_thread")]
async fn failures_are_explained_without_the_address() {
    let receiver = Receiver::start();
    let hook = webhook(&receiver.url(SECRET));
    let message = lost("aurora", "");
    for (code, wait) in [(404, true), (429, true), (503, true), (400, false), (302, true)] {
        receiver.answer(code, &format!("no such hook {SECRET}"), Duration::ZERO);
        let outcome = hook.send(&message, 0).await;
        let (Outcome::Later(why) | Outcome::Refused(why)) = &outcome else { panic!("{code}: {outcome:?}") };
        assert!(why.contains(&code.to_string()) && !why.contains("SECRET"), "{why}");
        assert_eq!(matches!(outcome, Outcome::Later(_)), wait, "{code}");
    }
    assert_eq!(receiver.take().len(), 5, "a redirect is not followed");
    drop(receiver);
    let Outcome::Later(why) = hook.send(&message, 0).await else { panic!("nobody listens") };
    assert!(!why.contains("SECRET") && why.to_lowercase().contains("connect"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_wait_for_the_network_in_order_and_across_restarts() {
    let dir = temp_dir();
    let file = dir.path().join("alerts.json");
    let port = support::free_port();
    let hook = webhook(&format!("http://127.0.0.1:{port}/{SECRET}"));
    let mut memory = Memory::load(&file);
    let mut now = 200_000;
    memory.push(lost("aurora", ""));
    memory.push(lost("delta", ""));
    assert!(memory.deliver(&hook, now).await.unwrap().contains("so it waits"));
    assert_eq!(memory.deliver(&hook, now + 5_000).await, None, "not at every turn");
    assert_eq!(memory.save(), None);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("SECRET"));

    let mut memory = Memory::load(&file);
    let receiver = Receiver::on(port);
    now += 600_000;
    memory.deliver(&hook, now).await;
    memory.deliver(&hook, now).await;
    assert_eq!(memory.deliver(&hook, now).await, None);
    let texts: Vec<String> =
        receiver.take().iter().map(|r| r.body["text"].as_str().unwrap().to_owned()).collect();
    assert_eq!(texts.len(), 2);
    assert!(texts[0].starts_with("10 minutes ago: aurora") && texts[1].contains("delta"), "{texts:?}");
    assert_eq!(memory.save(), None);
    assert!(!std::fs::read_to_string(&file).unwrap().contains("aurora has"));
}

#[tokio::test(flavor = "multi_thread")]
async fn nobody_is_left_to_think_that_every_message_arrived() {
    let dir = temp_dir();
    let receiver = Receiver::start();
    let hook = webhook(&receiver.url(SECRET));
    let mut memory = Memory::load(&dir.path().join("alerts.json"));
    (0..103).for_each(|n| memory.push(lost(&format!("n{n}"), "")));
    assert_eq!((memory.waiting(), memory.save()), (100, None));
    let mut memory = Memory::load(&dir.path().join("alerts.json"));
    memory.deliver(&hook, 200_000).await;
    memory.deliver(&hook, 200_000).await;
    let got = receiver.take();
    assert_eq!(got[0].body["kind"], "messages_dropped");
    assert!(got[0].body["text"].as_str().unwrap().starts_with("3 older messages"));
    assert_eq!((got[1].body["node"].as_str(), memory.waiting()), (Some("n3"), 99));
}

#[test]
fn a_file_that_cannot_be_saved_is_told_once() {
    let dir = temp_dir();
    let place = dir.path().join("place");
    std::fs::write(&place, "a file, and not a directory").unwrap();
    let mut memory = Memory::load(&place.join("alerts.json"));
    memory.push(lost("aurora", ""));
    assert!(memory.save().unwrap().contains("cannot save"));
    assert_eq!((memory.save(), memory.save()), (None, None));
    std::fs::remove_file(&place).unwrap();
    assert_eq!(memory.save(), None);
    std::fs::remove_dir_all(&place).unwrap();
    std::fs::write(&place, "").unwrap();
    memory.push(lost("delta", ""));
    assert!(memory.save().is_some(), "again, because it had worked in between");
}

#[tokio::test(flavor = "multi_thread")]
async fn who_takes_a_message_and_says_nothing_is_not_taken_for_unreachable() {
    let receiver = Receiver::start();
    receiver.answer(200, "ok", Duration::from_secs(22));
    let outcome = webhook(&receiver.url("x")).send(&lost("aurora", ""), 0).await;
    assert!(matches!(outcome, Outcome::Unanswered(_)), "{outcome:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_of_its_own_is_not_named() {
    let hook = webhook("https://alerts.private-name.invalid/x");
    let Outcome::Later(why) = hook.send(&lost("aurora", ""), 0).await else { panic!("nobody is there") };
    assert!(!why.contains("private-name") && why.contains("(its host)"), "{why}");
}

#[test]
fn a_mistake_in_the_settings_does_not_show_the_address() {
    let dir = temp_dir();
    let path = dir.path().join("dashboard.toml");
    let load = |path: &Path, text: &str| {
        std::fs::write(path, text).unwrap();
        config::load(path)
    };
    for text in [
        format!("[alerts]\nwebhook = \"https://hooks.slack.com/{SECRET}"),
        format!("[alerts]\nwebhook = https://hooks.slack.com/{SECRET}"),
        format!("[alerts]\nwebhook = \"hooks.slack.com/{SECRET}\""),
        format!("[alerts]\nwebhook = [\"https://hooks.slack.com/{SECRET}\"]"),
        format!("[alerts]\ndesktop = \"https://hooks.slack.com/{SECRET}\""),
        format!("[alerts]\nwebhok = \"https://hooks.slack.com/{SECRET}\""),
        format!("[alerts]\nwebhook = \"http://hooks.slack.com/{SECRET}\""),
    ] {
        let why = load(&path, &text).unwrap_err();
        assert!(!why.contains("SECRET") && why.contains("webhook"), "{why}");
    }
    let good =
        load(&path, "[[nodes]]\nhost = \"a\"\n[alerts]\nwebhook = \"https://example.org/x\"\n").unwrap();
    assert!(good.alerts.any() && !good.alerts.desktop);
    let more = config::add(&path, &[config::Host::parse("b").unwrap()]).unwrap();
    assert_eq!((more.nodes.len(), more.alerts), (2, good.alerts));
}
