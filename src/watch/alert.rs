//! What an alert says.

use serde::{Deserialize, Serialize};

use super::decide::FAR_CLOCK;
use crate::parse::clean;

/// Longest text of one message. Discord refuses more than 2000 characters.
const MAX_TEXT: usize = 900;

/// Why a node does not answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    /// The connection fails.
    Unreachable,
    /// The server answers, Haldir does not.
    Stopped,
    /// The server answers, but does not let the dashboard in or show what it needs.
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alert {
    Lost {
        node: String,
        problem: Problem,
        why: String,
        since: u64,
        only: bool,
    },
    Back {
        node: String,
        away: u64,
        blind: bool,
    },
    /// `others` were already known to be lost.
    AllLost {
        nodes: Vec<String>,
        others: usize,
        since: u64,
    },
    FoundAgain {
        back: Vec<String>,
        missing: Vec<String>,
        away: u64,
        blind: bool,
    },
    Undelivered {
        node: String,
        count: u64,
    },
    Observing {
        node: String,
    },
    Enforcing {
        node: String,
    },
    Certificate {
        node: String,
        days: i64,
    },
    /// Who did what, one line for each.
    Intruder {
        node: String,
        who: Vec<(String, String)>,
    },
    /// The kernel saw what a site never does by itself.
    Inside {
        node: String,
        what: Vec<String>,
    },
    Burst {
        node: String,
        hour: u32,
        usual: u32,
    },
    /// Haldir ends by itself again and again.
    Restarting {
        node: String,
        times: u32,
    },
    DiskLow {
        node: String,
        free: u64,
    },
    /// Seconds ahead of this computer, or behind it when negative.
    Clock {
        node: String,
        ahead: i64,
        mesh: bool,
    },
    /// Most nodes say the same, so it is this computer.
    OwnClock {
        ahead: i64,
    },
    NewVersion {
        version: String,
        nodes: Vec<String>,
    },
    /// The event log is there and may not be read.
    Blind {
        node: String,
    },
    /// Haldir goes on, but could not start again.
    BrokenConfig {
        node: String,
        at: String,
    },
    /// The settings of the alerts themselves.
    BrokenSettings {
        why: String,
    },
}

impl Alert {
    /// For programs that receive the plain JSON.
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Lost { problem: Problem::Unreachable, .. } => "node_unreachable",
            Self::Lost { problem: Problem::Stopped, .. } => "haldir_stopped",
            Self::Lost { problem: Problem::Refused, .. } => "node_refused",
            Self::Back { .. } => "node_back",
            Self::AllLost { .. } => "all_nodes_unreachable",
            Self::FoundAgain { .. } => "nodes_back",
            Self::Undelivered { .. } => "deliveries_failed",
            Self::Observing { .. } => "node_observing",
            Self::Enforcing { .. } => "node_enforcing",
            Self::Certificate { .. } => "certificate_expiring",
            Self::Intruder { .. } => "intruder",
            Self::Inside { .. } => "inside_server",
            Self::Burst { .. } => "attack_burst",
            Self::Restarting { .. } => "haldir_restarting",
            Self::DiskLow { .. } => "disk_low",
            Self::Clock { .. } => "clock_wrong",
            Self::OwnClock { .. } => "own_clock_wrong",
            Self::NewVersion { .. } => "new_version",
            Self::Blind { .. } => "log_unreadable",
            Self::BrokenConfig { .. } => "configuration_broken",
            Self::BrokenSettings { .. } => "settings_broken",
        }
    }

    /// `None` when it is about more than one.
    pub fn node(&self) -> Option<&str> {
        match self {
            Self::AllLost { .. }
            | Self::FoundAgain { .. }
            | Self::OwnClock { .. }
            | Self::NewVersion { .. }
            | Self::BrokenSettings { .. } => None,
            Self::Lost { node, .. }
            | Self::Back { node, .. }
            | Self::Undelivered { node, .. }
            | Self::Observing { node }
            | Self::Enforcing { node }
            | Self::Certificate { node, .. }
            | Self::Intruder { node, .. }
            | Self::Inside { node, .. }
            | Self::Burst { node, .. }
            | Self::Restarting { node, .. }
            | Self::DiskLow { node, .. }
            | Self::Clock { node, .. }
            | Self::Blind { node }
            | Self::BrokenConfig { node, .. } => Some(node),
        }
    }

    pub fn text(&self, now: u64) -> String {
        let past = |since: &u64| spell(now.saturating_sub(*since));
        let unseen = |blind: &bool| {
            if *blind { " Nobody was watching for part of that time, so it may be less." } else { "" }
        };
        let text = match self {
            Self::Lost { node, problem, why, since, only } => {
                let why = why.trim_end_matches(" Trying again.");
                let what = match problem {
                    Problem::Unreachable => format!("{node} has been unreachable for {}. {why}", past(since)),
                    Problem::Stopped => {
                        // The node says the same first, then how to look.
                        let look = why.find("Look at ").and_then(|at| why.get(at..)).unwrap_or(why);
                        let past = past(since);
                        format!(
                            "Haldir does not answer on {node}, for {past} now. The server itself does. {look}"
                        )
                    }
                    Problem::Refused => {
                        format!("{node} answers but cannot be watched, for {} now. {why}", past(since))
                    }
                };
                let alone = *only && *problem == Problem::Unreachable;
                let hint = " It is the only node watched, so this computer may be the one offline.";
                format!("{what}{}", if alone { hint } else { "" })
            }
            Self::Back { node, away, blind } => {
                format!("{node} is back. It was away for {}.{}", spell(*away), unseen(blind))
            }
            Self::AllLost { nodes, others, since } => {
                let known = match others {
                    0 => String::new(),
                    1 => " Another one was already lost before.".into(),
                    n => format!(" {n} others were already lost before."),
                };
                format!(
                    "{} have been unreachable for {}. They were lost together, so this computer may be \
                     offline rather than the servers.{known}",
                    list(nodes),
                    past(since)
                )
            }
            Self::FoundAgain { back, missing, away, blind } => {
                let (away, unseen) = (spell(*away), unseen(blind));
                match (back.is_empty(), missing.is_empty()) {
                    (false, true) => format!(
                        "{} {} again after {away}.{unseen}",
                        list(back),
                        if back.len() == 1 { "answers" } else { "answer" }
                    ),
                    (true, _) => format!("The network works again, but {} cannot be watched.", list(missing)),
                    (false, false) => format!(
                        "{} {} again after {away}, but {} still {} not.{unseen}",
                        list(back),
                        if back.len() == 1 { "answers" } else { "answer" },
                        list(missing),
                        if missing.len() == 1 { "does" } else { "do" }
                    ),
                }
            }
            Self::Undelivered { node, count } => {
                let what = if *count == 1 { "delivery" } else { "deliveries" };
                format!(
                    "{node} gave up on {count} {what}: a ban did not reach a firewall, a peer or another \
                     destination. `haldir bans dead-letters` on the node says which."
                )
            }
            Self::Observing { node } => {
                format!(
                    "{node} changed from enforcing to observing. New threats get through now; blocks that are already there stay."
                )
            }
            Self::Enforcing { node } => format!("{node} is enforcing again."),
            Self::Certificate { node, days } => {
                let when = match days {
                    ..0 => "has expired".to_owned(),
                    0 => "expires today".to_owned(),
                    1 => "expires in 1 day".to_owned(),
                    _ => format!("expires in {days} days"),
                };
                format!("The mesh certificate of {node} {when}. Without it the node leaves the mesh.")
            }
            Self::Intruder { node, who } => match who.as_slice() {
                [(who, what)] => format!(
                    "{who} used {what} on {node}. Nobody comes across it by chance: look at what else they did."
                ),
                all => {
                    let each: Vec<String> = all.iter().map(|(who, what)| format!("{who} ({what})")).collect();
                    format!(
                        "On {node} decoys were used that nobody comes across by chance: {}. Look at what else \
                         they did.",
                        list(&each)
                    )
                }
            },
            Self::Inside { node, what } => format!(
                "The kernel of {node} saw {}. Somebody may be inside the server: look at what happened there.",
                list(what)
            ),
            Self::Burst { node, hour, usual } => {
                format!("{node} recorded {hour} threats in the last hour. Usually it is about {usual}.")
            }
            Self::Restarting { node, times } => format!(
                "Haldir on {node} ended by itself and was started again {times} times in the last hour. \
                 `journalctl -u haldir` on the node says why, or the name its service has there."
            ),
            Self::DiskLow { node, free } => format!(
                "The disk of {node} is nearly full: {} MB left. Without room Haldir records nothing.",
                free >> 20
            ),
            Self::Clock { node, ahead, mesh } => format!(
                "The clock of {node} is {} compared to this computer. Its threats show up at the wrong time.{} `timedatectl` on the node \
                 says whether something keeps it right.",
                apart(*ahead),
                if *mesh && ahead.unsigned_abs() > FAR_CLOCK {
                    " In the mesh, the others refuse its blocks."
                } else {
                    ""
                }
            ),
            Self::OwnClock { ahead } => format!(
                "The clock of this computer is {} compared to your nodes, so it is most likely the one that is \
                 wrong. Until it is right, threats show up at the wrong time.",
                apart(*ahead)
            ),
            Self::NewVersion { version, nodes } => format!(
                "Haldir {version} is out. {} {} an older one. You can update from the dashboard.",
                list(nodes),
                if nodes.len() == 1 { "has" } else { "have" }
            ),
            Self::Blind { node } => format!(
                "The event log of {node} cannot be read. Haldir goes on as before, but you do not see what \
                 it finds."
            ),
            Self::BrokenConfig { node, at } => {
                format!(
                    "The configuration of {node} has a mistake: {at}. Haldir goes on with the previous one, but \
                     could not start again."
                )
            }
            Self::BrokenSettings { why } => {
                format!(
                    "The settings of these alerts have a mistake, so the previous ones stay in use. {why}"
                )
            }
        };
        clean(text.trim_end(), MAX_TEXT)
    }
}

/// `2 hours ahead`, `5 minutes behind`.
fn apart(ahead: i64) -> String {
    let way = if ahead > 0 { "ahead" } else { "behind" };
    format!("{} {way}", spell(ahead.unsigned_abs().saturating_mul(1000)))
}

/// `a, b and c`, shortened when long.
fn list(names: &[String]) -> String {
    const SHOWN: usize = 8;
    if names.len() > SHOWN + 1 {
        return format!("{} and {} more", names[..SHOWN].join(", "), names.len() - SHOWN);
    }
    match names.split_last() {
        None => "no node".into(),
        Some((last, [])) => last.clone(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// `3 minutes`, `2 hours 5 minutes`, `4 days 1 hour`.
pub fn spell(ms: u64) -> String {
    let unit = |n: u64, name: &str| format!("{n} {name}{}", if n == 1 { "" } else { "s" });
    let two = |a: u64, first: &str, b: u64, second: &str| {
        let rest = if b == 0 { String::new() } else { format!(" {}", unit(b, second)) };
        format!("{}{rest}", unit(a, first))
    };
    let (s, m, h) = (ms / 1000, ms / 60_000, ms / 3_600_000);
    match (m, h) {
        (0, _) => unit(s, "second"),
        (_, 0) => unit(m, "minute"),
        (_, 1..=47) => two(h, "hour", m % 60, "minute"),
        _ => two(h / 24, "day", h % 24, "hour"),
    }
}
