//! What is worth a message, and what it says. Time is a number here, so hours take no time.
#![allow(clippy::unwrap_used)]

use haldir_dashboard::watch::alert::{Alert, Problem, spell};
use haldir_dashboard::watch::decide::{Decider, Seen};
use haldir_dashboard::watch::intruder::Sign;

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
            ..Seen::default()
        };
        let nodes = names.iter().map(node).collect();
        let mut watch = Self { decider: Decider::default(), now: 1_000_000_000, nodes };
        assert_eq!(watch.pass(5 * MIN), [], "healthy nodes are silent");
        watch
    }

    fn set(&mut self, name: &str, problem: Option<Problem>) {
        self.nodes.iter_mut().filter(|n| n.node == name || name == "*").for_each(|n| n.problem = problem);
    }

    fn clock(&mut self, node: usize, ahead: i64) {
        let node = &mut self.nodes[node];
        (node.clock, node.clock_ahead) = (Some(ahead), Some(ahead).filter(|ahead| ahead.abs() > 60));
    }

    fn restart(&mut self) {
        self.decider = serde_json::from_str(&serde_json::to_string(&self.decider).unwrap()).unwrap();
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
    assert!(said[1].starts_with("Haldir does not answer on delta, for 3 minutes now."));
    assert_eq!(said.len(), 2);
    w.set("*", None);
    assert_eq!(w.kinds(5 * MIN), ["node_back", "node_back"]);
}

/// This computer always reaches itself, which says nothing about its network.
#[test]
fn a_node_on_this_computer_does_not_hide_that_it_is_offline() {
    let mut w = Watch::new(&["a", "b", "localhost"]);
    w.nodes[2].local = true;
    w.set("a", Some(Unreachable));
    w.set("b", Some(Unreachable));
    let told = w.pass(10 * MIN);
    assert_eq!(told.iter().map(Alert::kind).collect::<Vec<_>>(), ["all_nodes_unreachable"]);
    let text = told[0].text(w.now);
    assert!(text.starts_with("a and b have been") && !text.contains("already lost"), "{text}");
    w.set("*", None);
    assert_eq!(w.kinds(10 * MIN), ["nodes_back"]);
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
            ..Seen::default()
        };
        let alerts = decider.tick(1_000_000 + i as u64 * 2000, &[seen]);
        told.extend(alerts.iter().map(|a| (i, a.kind())));
    }
    let letters: Vec<_> =
        told.iter().filter(|(_, k)| *k != "certificate_expiring").map(|(i, _)| *i).collect();
    let days: Vec<_> = told.iter().filter(|(_, k)| *k == "certificate_expiring").map(|(i, _)| *i).collect();
    assert_eq!((letters, days), (vec![0, 3, 5], vec![0, 4]));
}

#[test]
fn what_the_kernel_saw_is_told_apart_from_decoys() {
    let mut w = Watch::new(&["a"]);
    let sign = |at, what: &str| Sign { at, who: "inside a".into(), what: what.into(), inside: true };
    assert!(w.kinds(1).is_empty());
    w.nodes[0].signs =
        vec![sign(w.now, "a program try to become root"), sign(w.now, "a program open a guarded file")];
    w.nodes[0].signs.push(sign(w.now + 1, "a program try to become root"));
    let told = w.pass(MIN);
    assert_eq!(told.iter().map(Alert::kind).collect::<Vec<_>>(), ["inside_server"]);
    let text = told[0].text(w.now);
    assert!(text.contains("a program try to become root and a program open a guarded file"), "{text}");
    assert!(w.kinds(MIN).is_empty(), "told once");
    // One program can be normal on a site. It must not hide the next one.
    w.nodes[0].signs = vec![sign(w.now, "a program of a site start another one (php → /usr/bin/curl)")];
    let told: Vec<_> = (0..15).flat_map(|_| w.kinds(MIN)).collect();
    assert_eq!(told, ["inside_server"]);
}

#[test]
fn an_intruder_is_told_once_and_visitors_are_not() {
    let mut w = Watch::new(&["a", "b"]);
    let sign = |at, who: &str| Sign { at, who: who.into(), what: "a decoy AWS key".into(), inside: false };
    // From before the first look: old news.
    w.nodes[0].signs = vec![sign(5, "203.0.113.1")];
    assert_eq!(w.texts(MIN), [""; 0]);
    w.nodes[0].signs.push(sign(w.now, "203.0.113.2"));
    let texts = w.texts(MIN);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].starts_with("203.0.113.2 used a decoy AWS key on a."), "{}", texts[0]);
    // More of them in the next minutes come in one message.
    for n in 3..6 {
        w.nodes[0].signs.push(sign(w.now, &format!("203.0.113.{n}")));
        w.nodes[0].signs.push(sign(w.now + 1, "203.0.113.2"));
        assert_eq!(w.texts(MIN), [""; 0]);
    }
    let texts = w.texts(10 * MIN);
    assert_eq!(texts.len(), 1, "{texts:?}");
    assert!(texts[0].contains("203.0.113.3 (a decoy AWS key), 203.0.113.4"), "{}", texts[0]);
    assert!(!texts[0].contains("113.2 "));
    // A restart does not repeat them.
    let saved = serde_json::to_string(&w.decider).unwrap();
    w.decider = serde_json::from_str(&saved).unwrap();
    assert_eq!(w.texts(20 * MIN), [""; 0]);
}

#[test]
fn a_sign_that_stays_in_memory_is_not_told_again() {
    const DAY: u64 = 24 * 60 * MIN;
    let mut w = Watch::new(&["a"]);
    let sign = |at, who: String| Sign { at, who, what: "a decoy AWS key".into(), inside: false };
    w.nodes[0].signs = vec![sign(w.now, "203.0.113.2".into())];
    assert_eq!(w.kinds(MIN).len(), 1);
    // One look a minute is enough here: a watch that looks less often thinks it slept.
    let mut later = |minutes: u64| {
        (0..minutes).map(|_| (w.now += 60_000, w.decider.tick(w.now, &w.nodes)).1.len()).sum::<usize>()
    };
    assert_eq!(later(10 * DAY / MIN), 0);
    // The same address with the same decoy, a week later, is news.
    w.nodes[0].signs = vec![sign(w.now, "203.0.113.2".into())];
    assert_eq!(w.kinds(MIN).len(), 1);
    // More of them than are remembered.
    w.nodes[0].signs = (0..2_500).map(|n| sign(w.now + n, format!("2001:db8::{n}"))).collect();
    let told = w.pass(120 * MIN);
    assert_eq!(told.len(), 1, "{}", told.len());
}

#[test]
fn a_node_added_later_does_not_tell_its_past() {
    let mut w = Watch::new(&["a"]);
    let mut b = w.nodes[0].clone();
    b.node = "b".into();
    b.signs = vec![Sign {
        at: w.now - 60_000,
        who: "203.0.113.2".into(),
        what: "a decoy AWS key".into(),
        inside: false,
    }];
    w.nodes.push(b);
    assert_eq!(w.kinds(20 * MIN), [""; 0]);
    w.nodes[1].signs[0].at = w.now;
    assert_eq!(w.kinds(MIN), ["intruder"]);
}

#[test]
fn a_problem_that_lasts_is_not_saved_at_every_look() {
    let mut w = Watch::new(&["a"]);
    w.nodes[0].disk_low = Some(45 << 20);
    w.pass(MIN);
    let mut saved = std::collections::BTreeSet::new();
    for _ in 0..150 {
        w.pass(2);
        saved.insert(serde_json::to_string(&w.decider).unwrap());
    }
    assert!(saved.len() <= 6, "{} in five minutes", saved.len());
}

#[test]
fn a_node_that_answers_can_still_be_in_trouble() {
    let mut w = Watch::new(&["a"]);
    w.nodes[0].crashes = 2;
    assert_eq!(w.kinds(5 * MIN), [""; 0], "two can be an update and a mistake");
    w.nodes[0].crashes = 3;
    assert_eq!(w.kinds(5 * MIN), ["haldir_restarting"]);
    w.nodes[0].crashes = 40;
    assert_eq!(w.kinds(5 * MIN), [""; 0]);
    w.nodes[0].crashes = 0;
    w.nodes[0].disk_low = Some(45 << 20);
    let texts = w.texts(MIN);
    assert!(texts.len() == 1 && texts[0].contains("nearly full: 45 MB left"), "{texts:?}");
    // It comes and goes around the limit.
    for _ in 0..5 {
        w.nodes[0].disk_low = None;
        assert_eq!(w.kinds(5 * MIN), [""; 0]);
        w.nodes[0].disk_low = Some(44 << 20);
        assert_eq!(w.kinds(5 * MIN), [""; 0]);
    }
    w.nodes[0].disk_low = None;
    assert_eq!(w.kinds(61 * MIN), [""; 0]);
    w.nodes[0].disk_low = Some(43 << 20);
    assert_eq!(w.kinds(MIN), ["disk_low"], "after a good hour it is news again");
}

#[test]
fn a_mistake_repaired_quickly_is_not_told() {
    let mut w = Watch::new(&["a"]);
    let broken = Some("line 12".to_owned());
    w.nodes[0].broken.clone_from(&broken);
    assert_eq!(w.kinds(2 * MIN), [""; 0]);
    w.nodes[0].broken = None;
    assert_eq!(w.kinds(2 * MIN), [""; 0]);
    w.nodes[0].broken = broken;
    w.nodes[0].log_refused = true;
    let texts = w.texts(4 * MIN);
    assert_eq!(texts.len(), 2, "{texts:?}");
    assert!(texts[0].starts_with("The event log of a cannot be read"), "{}", texts[0]);
    assert!(texts[1].starts_with("The configuration of a has a mistake: line 12."), "{}", texts[1]);
}

#[test]
fn a_burst_is_measured_against_what_is_usual() {
    let mut w = Watch::new(&["a"]);
    (w.nodes[0].hour, w.nodes[0].usual) = (5_000, None);
    assert_eq!(w.kinds(MIN), [""; 0], "nobody knows yet what is usual");
    (w.nodes[0].hour, w.nodes[0].usual) = (190, Some(1));
    assert_eq!(w.kinds(MIN), [""; 0], "too few to matter");
    (w.nodes[0].hour, w.nodes[0].usual) = (5_000, Some(600));
    assert_eq!(w.kinds(MIN), [""; 0], "a busy node");
    (w.nodes[0].hour, w.nodes[0].usual) = (5_000, Some(120));
    let texts = w.texts(MIN);
    assert_eq!(texts, ["a recorded 5000 threats in the last hour. Usually it is about 120."]);
}

#[test]
fn a_wrong_clock_is_told_once_it_lasts() {
    let mut w = Watch::new(&["a", "b"]);
    w.clock(0, -7200);
    assert_eq!(w.kinds(2 * MIN), [""; 0], "one odd answer is no news");
    let texts = w.texts(5 * MIN);
    assert!(texts.len() == 1 && texts[0].contains("clock of a is 2 hours behind"), "{texts:?}");
    assert!(!texts[0].contains("mesh"), "{texts:?}");
    assert_eq!(w.kinds(30 * MIN), [""; 0]);
    w.clock(0, 0);
    assert_eq!(w.kinds(61 * MIN), [""; 0]);
    w.clock(0, 3600);
    w.nodes[0].mesh = true;
    let texts = w.texts(5 * MIN);
    assert!(
        texts.len() == 1 && texts[0].contains("1 hour ahead") && texts[0].contains("refuse"),
        "{texts:?}"
    );
}

#[test]
fn when_every_clock_is_wrong_it_is_the_one_here() {
    let mut w = Watch::new(&["a", "b", "c"]);
    [3600, 3598, 3601].iter().enumerate().for_each(|(n, ahead)| w.clock(n, *ahead));
    let texts = w.texts(10 * MIN);
    assert!(texts.len() == 1 && texts[0].contains("this computer is 1 hour behind"), "{texts:?}");
    // Two are right again: the third one is wrong by itself.
    w.clock(0, 0);
    w.clock(1, 2);
    assert_eq!(w.kinds(10 * MIN), ["clock_wrong"]);

    // Wrong by different times, each is wrong by itself.
    let mut w = Watch::new(&["a", "b"]);
    w.clock(0, 3600);
    w.clock(1, -3600);
    assert_eq!(w.kinds(10 * MIN), ["clock_wrong", "clock_wrong"]);
}

#[test]
fn a_new_version_is_told_once_for_all_nodes() {
    let mut w = Watch::new(&["a", "b", "c"]);
    w.nodes[0].newer = Some("0.3.9".into());
    w.nodes[2].newer = Some("0.3.9".into());
    let texts = w.texts(MIN);
    assert!(texts.len() == 1 && texts[0].starts_with("Haldir 0.3.9 is out. a and c have"), "{texts:?}");
    // Also after a restart of the program, and while the nodes are updated one by one.
    w.restart();
    w.nodes[0].newer = None;
    assert_eq!(w.kinds(30 * MIN), [""; 0]);
    w.nodes[2].newer = Some("0.4.0".into());
    let texts = w.texts(MIN);
    assert!(texts.len() == 1 && texts[0].contains("0.4.0 is out. c has"), "{texts:?}");
    // A release that was taken back.
    w.nodes[2].newer = Some("0.3.9".into());
    assert_eq!(w.kinds(30 * MIN), [""; 0]);
}

#[test]
fn a_new_version_waits_a_little_for_nodes_that_do_not_answer_yet() {
    let mut w = Watch::new(&["a", "b", "c"]);
    w.nodes[0].newer = Some("0.3.9".into());
    w.set("b", Some(Problem::Unreachable));
    assert_eq!(w.kinds(MIN), [""; 0]);
    w.set("b", None);
    w.nodes[1].newer = Some("0.3.9".into());
    let texts = w.texts(MIN);
    assert!(texts.len() == 1 && texts[0].contains("a and b have"), "{texts:?}");
    w.nodes[0].newer = Some("0.4.0".into());
    w.set("c", Some(Problem::Unreachable));
    assert_eq!(w.kinds(10 * MIN), ["node_unreachable", "new_version"], "and not for ever");
}

#[test]
fn a_clock_put_right_here_is_no_fault_of_a_node() {
    for names in [&["a"][..], &["a", "b"]] {
        // It was an hour behind for some seconds, and the nodes were not asked again yet.
        let mut w = Watch::new(names);
        (0..names.len()).for_each(|n| w.clock(n, 3600));
        assert_eq!(w.kinds(20), [""; 0]);
        w.now += 3_600_000;
        assert_eq!(w.kinds(MIN), [""; 0]);
        (0..names.len()).for_each(|n| w.clock(n, 0));
        assert_eq!(w.kinds(10 * MIN), [""; 0]);
        // The same before a night asleep.
        (0..names.len()).for_each(|n| w.clock(n, 3600));
        w.pass(10);
        w.now += 8 * 3_600_000;
        assert_eq!(w.kinds(2), [""; 0]);
    }
}

#[test]
fn a_wrong_clock_here_is_not_blamed_on_who_is_left() {
    let mut w = Watch::new(&["a", "b", "c"]);
    // `c` runs on this computer under another name, or on the same hardware.
    for (n, ahead) in [(0, 3600), (1, 3598), (2, 0)] {
        w.clock(n, ahead);
    }
    assert_eq!(w.kinds(10 * MIN), ["own_clock_wrong"]);
    w.set("b", Some(Problem::Unreachable));
    w.set("c", Some(Problem::Unreachable));
    assert_eq!(w.kinds(10 * MIN).len(), 2, "both are lost, and nothing about clocks");
    // Nobody answers for hours: that does not say that the clock is right.
    w.set("*", Some(Problem::Unreachable));
    w.pass(120 * MIN);
    w.restart();
    w.set("*", None);
    let kinds = w.kinds(30 * MIN);
    assert!(kinds.iter().all(|kind| !kind.contains("clock")), "{kinds:?}");
}

#[test]
fn clocks_are_compared_to_the_second() {
    // This one is a minute off: only some of the nodes are beyond the limit.
    let mut w = Watch::new(&["a", "b"]);
    w.clock(0, 59);
    w.clock(1, 62);
    assert_eq!(w.kinds(10 * MIN), ["own_clock_wrong"]);
    // One of two is a minute off, and the other is right.
    let mut w = Watch::new(&["a", "b"]);
    w.clock(1, 62);
    w.clock(0, 1);
    assert_eq!(w.kinds(10 * MIN), ["clock_wrong"]);
}

#[test]
fn one_server_under_two_names_is_one_witness() {
    let mut w = Watch::new(&["a", "a2"]);
    for n in 0..2 {
        w.clock(n, 3600);
        w.nodes[n].same = Some("5f".into());
    }
    assert_eq!(w.kinds(10 * MIN), ["clock_wrong", "clock_wrong"]);
}

#[test]
fn a_clock_that_goes_further_away_is_told_again() {
    let mut w = Watch::new(&["a"]);
    w.nodes[0].mesh = true;
    w.clock(0, 61);
    assert_eq!(w.kinds(10 * MIN), ["clock_wrong"]);
    w.clock(0, 290);
    assert_eq!(w.kinds(10 * MIN), [""; 0]);
    w.clock(0, 1980);
    let texts = w.texts(10 * MIN);
    assert!(
        texts.len() == 1 && texts[0].contains("33 minutes ahead") && texts[0].contains("refuse"),
        "{texts:?}"
    );
    w.clock(0, 90_000);
    assert_eq!(w.kinds(10 * MIN), [""; 0]);
}

#[test]
fn a_clock_that_was_ahead_does_not_silence_what_comes_after_it_is_right() {
    const DAY: u64 = 24 * 60 * MIN;
    let sign = |at, who: &str| Sign { at, who: who.into(), what: "a decoy AWS key".into(), inside: false };
    // The first look was with a clock a month ahead, compared to which the node was behind.
    let mut w = Watch::new(&["a"]);
    let old = w.now - 2 * DAY * 1000;
    w.nodes[0].signs = vec![sign(old + 60_000, "203.0.113.1")];
    w.nodes[0].disk_low = Some(45 << 20);
    assert_eq!(w.kinds(MIN), ["disk_low"]);
    w.nodes[0].disk_low = None;
    let month = 30 * DAY * 1000;
    let before = w.now;
    w.now += month;
    w.decider = Decider::default();
    w.nodes[0].signs[0].at += month;
    w.nodes[0].disk_low = Some(45 << 20);
    assert_eq!(w.kinds(5 * MIN), ["disk_low"], "what was there before the first look is not news");
    // It is put right. The node was asked for its own clock before, and is asked again within a minute.
    w.now -= month;
    assert_eq!(w.kinds(MIN), [""; 0]);
    assert!(w.now > before);
    w.restart();
    w.nodes[0].signs[0].at = old;
    w.nodes[0].signs.push(sign(w.now + 5_000, "203.0.113.2"));
    let texts = w.texts(5 * MIN);
    assert!(texts.len() == 1 && texts[0].starts_with("203.0.113.2 used"), "{texts:?}");
    // Also what was told before is over an hour later, and not in a month.
    w.nodes[0].disk_low = None;
    assert_eq!(w.kinds(70 * MIN), [""; 0]);
    w.nodes[0].disk_low = Some(45 << 20);
    assert_eq!(w.kinds(MIN), ["disk_low"]);
}

/// Some computers begin in 1970, until they hear the time from the network.
#[test]
fn a_clock_that_starts_far_behind_brings_no_old_news() {
    let mut w = Watch::new(&["a"]);
    let sign =
        |at, n: u8| Sign { at, who: format!("203.0.113.{n}"), what: "a decoy AWS key".into(), inside: false };
    w.nodes[0].signs = vec![sign(w.now - 400_000, 1), sign(w.now, 2)];
    assert_eq!(w.kinds(MIN), ["intruder"]);
    let now = w.now;
    w.restart();
    w.now = 1_000;
    assert_eq!(w.kinds(30), [""; 0]);
    w.now = now + 60_000;
    assert_eq!(w.kinds(30 * MIN), [""; 0]);
    w.nodes[0].signs.push(sign(w.now, 3));
    assert_eq!(w.kinds(MIN), ["intruder"]);
}

#[test]
fn a_clock_set_back_does_not_shorten_an_absence() {
    let mut w = Watch::new(&["a", "b"]);
    w.set("a", Some(Unreachable));
    assert_eq!(w.kinds(30 * MIN), ["node_unreachable"]);
    w.now -= 2 * 3_600_000;
    assert_eq!(w.kinds(10 * MIN), [""; 0]);
    w.set("a", None);
    let texts = w.texts(5 * MIN);
    assert!(texts[0].starts_with("a is back. It was away for 39 minutes."), "{texts:?}");
}

#[test]
fn who_turns_attacks_off_hears_no_more_of_them() {
    let sign = |at, n: u8| Sign {
        at,
        who: format!("203.0.113.{n}"),
        what: "a decoy AWS key".into(),
        inside: n.is_multiple_of(2),
    };
    let mut w = Watch::new(&["a"]);
    w.nodes[0].signs = vec![sign(w.now, 1)];
    assert_eq!(w.kinds(MIN), ["intruder"]);
    // These wait for the ten minutes to pass.
    w.nodes[0].signs.extend([sign(w.now, 2), sign(w.now, 3)]);
    assert_eq!(w.kinds(MIN), [""; 0]);
    let all = std::mem::take(&mut w.nodes[0].signs);
    w.decider.quiet = true;
    assert_eq!(w.kinds(20 * MIN), [""; 0]);
    let meanwhile = sign(w.now, 5);
    w.restart();
    w.decider.quiet = true;
    assert_eq!(w.kinds(20 * MIN), [""; 0]);
    // On again: what happened while nobody wanted to know is not news.
    w.decider.quiet = false;
    w.nodes[0].signs = all;
    w.nodes[0].signs.push(meanwhile);
    assert_eq!(w.kinds(20 * MIN), [""; 0]);
    w.nodes[0].signs.push(sign(w.now, 7));
    assert_eq!(w.texts(MIN).len(), 1);
}
