//! Whose clock is wrong: that of a node, or the one here.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::decide::Seen;

/// Seconds between two clocks that say the same, give or take the time it takes to ask.
const CLOSE: i64 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Here {
    /// No other computer answers.
    Unknown,
    Right,
    /// By so many seconds the others are ahead.
    Wrong(i64),
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Clocks {
    /// How far ahead the others are, since the clock here was found to be wrong.
    wrong: Option<i64>,
}

impl Clocks {
    /// The clock here is wrong when most of the others, and at least two, are away from it by the same
    /// time. It stays wrong while that is what most of those that still answer say.
    pub fn look(&mut self, seen: &[Seen]) -> Here {
        let far = seen.iter().filter(|s| !s.local && s.problem.is_none());
        // One Haldir under two names is one witness.
        let all: BTreeMap<&str, (i64, bool)> = far
            .filter_map(|s| Some((s.same.as_deref().unwrap_or(&s.node), (s.clock?, s.clock_ahead.is_some()))))
            .collect();
        if all.is_empty() {
            return Here::Unknown;
        }
        let agree = |ahead: i64| all.values().filter(|(other, _)| (other - ahead).abs() <= CLOSE).count();
        let most = |ahead: &i64| agree(*ahead) * 2 > all.len();
        let said = all.values().filter(|(_, matters)| *matters).map(|(ahead, _)| *ahead);
        let found = said.max_by_key(|ahead| agree(*ahead)).filter(|ahead| agree(*ahead) > 1 && most(ahead));
        self.wrong = found.or_else(|| self.wrong.filter(most));
        self.wrong.map_or(Here::Right, Here::Wrong)
    }
}
