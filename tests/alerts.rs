//! What is worth a message, and what it says. Time is a number here, so hours take no time.
#![allow(clippy::unwrap_used)]

use haldir_dashboard::watch::alert::{Alert, Problem, spell};
use haldir_dashboard::watch::decide::{Decider, Seen};

const MIN: u64 = 60;

/// Nodes that look the way the test says, observed every two seconds.
struct Watch {
    decider: Decider,
    now: u64,
    nodes: Vec<Seen>,
}

impl Watch {
    fn new(names: &[&str]) -> Self {
        let node = |name: &&str| Seen {
            node: (*name).into(),
            problem: None,
            why: String::new(),
            dead_letters: Some(0),
            shadow: Some(false),
            certificate_days: Some(300),
        };
        let nodes = names.iter().map(node).collect();
        let mut watch = Self { decider: Decider::default(), now: 1_000_000_000, nodes };
        assert_eq!(watch.pass(5 * MIN), [], "healthy nodes are silent");
        watch
    }

    fn set(&mut self, name: &str, problem: Option<Problem>) {
        self.nodes.iter_mut().filter(|n| n.node == name || name == "*").for_each(|n| n.problem = problem);
    }

    fn pass(&mut self, seconds: u64) -> Vec<Alert> {
        let mut out = Vec::new();
        for _ in 0..seconds / 2 {
            self.now += 2_000;
            out.extend(self.decider.tick(self.now, &self.nodes));
        }
        out
    }

    fn texts(&mut self, seconds: u64) -> Vec<String> {
        let mut out = Vec::new();
        for _ in 0..seconds / 2 {
            let alerts = self.pass(2);
            out.extend(alerts.iter().map(|a| a.text(self.now)));
        }
        out
    }

    fn kinds(&mut self, seconds: u64) -> Vec<&'static str> {
        self.pass(seconds).iter().map(Alert::kind).collect()
    }
}

use Problem::{Refused, Stopped, Unreachable};

#[test]
fn a_lost_node_is_announced_once_and_so_is_its_return() {
    let mut w = Watch::new(&["aurora", "delta"]);
    w.set("aurora", Some(Unreachable));
    assert_eq!(w.pass(3 * MIN - 2), []);
    w.nodes[0].why = "`aurora` cannot be reached: Operation timed out. Trying again.".into();
    assert_eq!(
        w.texts(4),
        ["aurora has been unreachable for 3 minutes. `aurora` cannot be reached: Operation timed out."]
    );
    assert_eq!(w.pass(300 * MIN), [], "no repeats");
    w.set("aurora", None);
    assert_eq!(w.pass(MIN - 2), [], "not back until it stays");
    assert_eq!(w.texts(4 * MIN), ["aurora is back. It was away for 5 hours 3 minutes."]);
}

#[test]
fn a_stopped_haldir_is_not_an_unreachable_server() {
    let mut w = Watch::new(&["aurora", "delta"]);
    w.set("*", Some(Stopped));
    assert_eq!(w.kinds(4 * MIN), ["haldir_stopped", "haldir_stopped"], "never blamed on this computer");
    // Then the server goes too.
    w.set("aurora", Some(Unreachable));
    assert_eq!(w.kinds(10 * MIN), ["node_unreachable"]);
    w.set("delta", Some(Refused));
    assert_eq!(w.kinds(10 * MIN), ["node_refused"]);
}

#[test]
fn short_trouble_is_silent_and_a_restless_node_speaks_once() {
    let mut w = Watch::new(&["aurora", "delta"]);
    for _ in 0..20 {
        w.set("aurora", Some(Stopped));
        assert_eq!(w.pass(40), []);
        w.set("aurora", None);
        assert_eq!(w.pass(2 * MIN), []);
    }
    let mut said = Vec::new();
    for _ in 0..60 {
        w.set("aurora", Some(Unreachable));
        said.extend(w.kinds(40));
        w.set("aurora", None);
        said.extend(w.kinds(20));
    }
    assert_eq!(said, ["node_unreachable"]);
    assert_eq!(w.kinds(5 * MIN), ["node_back"]);
}

#[test]
fn losing_everything_at_once_points_at_this_computer() {
    let mut w = Watch::new(&["aurora", "borea", "delta"]);
    w.set("borea", Some(Unreachable));
    assert_eq!(w.kinds(10 * MIN), ["node_unreachable"]);
    // The rest within a minute of each other, as timeouts are not all equal.
    w.set("aurora", Some(Unreachable));
    assert_eq!(w.pass(50), []);
    w.set("delta", Some(Unreachable));
    let said = w.texts(20 * MIN);
    assert_eq!(said.len(), 1);
    assert!(said[0].starts_with("aurora and delta have been unreachable for 3 minutes."));
    assert!(said[0].contains("this computer may be offline") && said[0].contains("Another one"));
    w.set("aurora", None);
    w.set("delta", None);
    assert_eq!(w.texts(5 * MIN), ["aurora and delta answer again after 20 minutes."]);
    w.set("borea", None);
    assert_eq!(w.kinds(5 * MIN), ["node_back"]);
}

#[test]
fn a_server_that_does_not_return_with_the_network_is_named() {
    let mut w = Watch::new(&["aurora", "borea", "delta"]);
    w.set("*", Some(Unreachable));
    assert_eq!(w.kinds(10 * MIN), ["all_nodes_unreachable"]);
    w.set("aurora", None);
    w.set("delta", Some(Stopped));
    let said = w.texts(10 * MIN);
    assert_eq!(said[0], "aurora answers again after 10 minutes, but borea and delta still do not.");
    assert!(said[1].starts_with("Haldir is down on delta, for 3 minutes now."));
    assert_eq!(said.len(), 2);
    w.set("*", None);
    assert_eq!(w.kinds(5 * MIN), ["node_back", "node_back"]);
}

#[test]
fn nodes_lost_apart_are_not_blamed_on_this_computer() {
    let mut w = Watch::new(&["aurora", "delta"]);
    w.set("aurora", Some(Unreachable));
    assert_eq!(w.pass(2 * MIN), []);
    w.set("delta", Some(Unreachable));
    assert_eq!(w.kinds(10 * MIN), ["node_unreachable", "node_unreachable"]);
    let mut one = Watch::new(&["aurora"]);
    one.set("aurora", Some(Unreachable));
    let said = one.texts(4 * MIN);
    assert!(said[0].ends_with("this computer may be the one offline."), "{said:?}");
}

#[test]
fn sleeping_is_not_an_outage() {
    let mut w = Watch::new(&["aurora", "delta"]);
    // The lid closes; on waking the connections are gone and take a while to return.
    w.now += 8 * 3_600_000;
    w.set("*", Some(Unreachable));
    assert_eq!(w.pass(2 * MIN), []);
    w.set("*", None);
    assert_eq!(w.pass(5 * MIN), []);
    // Asleep in the middle of trouble.
    w.set("aurora", Some(Unreachable));
    assert_eq!(w.pass(2 * MIN), []);
    w.now += 3_600_000;
    assert_eq!(w.pass(2 * MIN), []);
    assert_eq!(w.texts(2 * MIN), ["aurora has been unreachable for 3 minutes."]);
    w.now += 3_600_000;
    w.set("aurora", None);
    let said = w.texts(5 * MIN);
    assert!(said[0].contains("Nobody was watching for part of that time"), "{said:?}");
    // A clock set back is no reason to speak or to stay silent forever.
    w.now -= 7_200_000;
    assert_eq!(w.pass(MIN), []);
    w.set("delta", Some(Stopped));
    assert_eq!(w.kinds(4 * MIN), ["haldir_stopped"]);
}

#[test]
fn a_restart_repeats_nothing() {
    let mut w = Watch::new(&["aurora", "delta"]);
    w.set("aurora", Some(Unreachable));
    w.nodes[1].dead_letters = Some(2);
    w.nodes[1].certificate_days = Some(9);
    assert_eq!(w.kinds(4 * MIN), ["deliveries_failed", "certificate_expiring", "node_unreachable"]);
    let saved = serde_json::to_string(&w.decider).unwrap();
    w.decider = serde_json::from_str(&saved).unwrap();
    // Everything connects again first.
    w.set("delta", Some(Unreachable));
    assert_eq!(w.pass(6), []);
    w.set("delta", None);
    assert_eq!(w.pass(30 * MIN), []);
    w.set("aurora", None);
    assert_eq!(w.kinds(5 * MIN), ["node_back"]);
    // Something else in the file is not a reason to stop.
    assert!(serde_json::from_str::<Decider>("{\"nodes\":{\"a\":{}},\"new\":1}").is_ok());
}

#[test]
fn a_node_says_what_changed_about_itself() {
    let mut w = Watch::new(&["aurora", "delta"]);
    w.nodes[0].dead_letters = Some(1);
    assert!(w.texts(MIN)[0].starts_with("aurora gave up on 1 delivery:"));
    w.nodes[0].dead_letters = Some(7);
    assert_eq!(w.pass(MIN), []);
    w.nodes[0].dead_letters = None;
    assert_eq!(w.pass(MIN), [], "unknown is not zero");
    w.nodes[0].dead_letters = Some(7);
    assert_eq!(w.pass(MIN), []);
    w.nodes[0].dead_letters = Some(0);
    assert_eq!(w.pass(MIN), []);
    w.nodes[0].dead_letters = Some(3);
    assert_eq!(w.kinds(MIN), ["deliveries_failed"]);

    w.nodes[0].shadow = Some(true);
    assert_eq!(w.kinds(MIN), ["node_observing"]);
    w.nodes[0].shadow = Some(false);
    assert_eq!(w.kinds(MIN), ["node_enforcing"]);

    for (days, says) in [(14, None), (13, Some("in 13 days")), (2, None), (90, None), (-1, Some("expired"))] {
        w.nodes[0].certificate_days = Some(days);
        let said = w.texts(MIN);
        assert_eq!(said.len(), usize::from(says.is_some()), "{days}: {said:?}");
        assert!(says.is_none_or(|s| said[0].contains(s)));
    }
    // A node that was always observing, or one removed from the settings, is not news.
    let mut quiet = w.nodes[1].clone();
    quiet.node = "eco".into();
    quiet.shadow = Some(true);
    w.nodes = vec![quiet];
    assert_eq!(w.pass(10 * MIN), []);
}

#[test]
fn durations_are_readable() {
    for (seconds, text) in [
        (1, "1 second"),
        (59, "59 seconds"),
        (60, "1 minute"),
        (3_600, "1 hour"),
        (7_500, "2 hours 5 minutes"),
        (90_000, "25 hours"),
        (356_400, "4 days 3 hours"),
    ] {
        assert_eq!(spell(seconds * 1000), text);
    }
}

#[test]
fn hostile_names_and_reasons_stay_short_plain_text() {
    let why = format!("\u{1b}[31m\u{202e}@everyone\n{}", "x".repeat(5_000));
    let lost = Alert::Lost { node: "aurora".into(), problem: Refused, why, since: 0, only: false };
    let text = lost.text(200_000);
    assert!(text.chars().count() <= 901 && !text.contains(|c: char| c.is_control() || c == '\u{202e}'));
}

#[test]
fn a_growing_problem_is_told_again_but_not_at_every_step() {
    let mut decider = Decider::default();
    let mut told = Vec::new();
    for (i, (letters, days)) in
        [(1, 13), (2, 13), (9, 12), (10, 0), (40, -1), (900, -2), (901, -3)].into_iter().enumerate()
    {
        let seen = Seen {
            node: "a".into(),
            problem: None,
            why: String::new(),
            dead_letters: Some(letters),
            shadow: Some(false),
            certificate_days: Some(days),
        };
        let alerts = decider.tick(1_000_000 + i as u64 * 2000, &[seen]);
        told.extend(alerts.iter().map(|a| (i, a.kind())));
    }
    let letters: Vec<_> =
        told.iter().filter(|(_, k)| *k != "certificate_expiring").map(|(i, _)| *i).collect();
    let days: Vec<_> = told.iter().filter(|(_, k)| *k == "certificate_expiring").map(|(i, _)| *i).collect();
    assert_eq!((letters, days), (vec![0, 3, 5], vec![0, 4]));
}
