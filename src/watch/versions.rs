//! New versions of Haldir, for those who want to hear about them. The dashboard asks no other site:
//! `haldir update --check` on one of the nodes does, and changes nothing there.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::sleep;

use crate::api::Sources;
use crate::model::{Link, now_ms};
use crate::state::Fleet;

const EVERY_MS: u64 = 24 * 3_600_000;
/// When no node could tell.
const AGAIN_MS: u64 = 3_600_000;
/// Nodes asked, one after the other, until one can tell. The next time others are asked first.
const TRIES: usize = 3;

/// Kept between two runs, so that a restart is no reason to ask again.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    pub version: Option<String>,
    next: u64,
}

impl Known {
    /// Also when the clock was ahead the last time.
    const fn is_due(&self, now: u64) -> bool {
        now >= self.next || self.next - now > EVERY_MS
    }
}

pub async fn ask(fleet: &Fleet, sources: &Sources, known: &Mutex<Known>) {
    let (mut turn, mut said) = (0, None);
    loop {
        let now = now_ms();
        let mut live: Vec<_> = fleet.nodes().into_iter().filter(|n| n.link == Link::Live).collect();
        if !live.is_empty() && known.lock().unwrap_or_else(PoisonError::into_inner).is_due(now) {
            let first = turn % live.len();
            live.rotate_left(first);
            let (mut found, mut why) = (None, None);
            for node in live.iter().take(TRIES) {
                let Some(source) = sources.read().await.get(&*node.id).cloned() else { continue };
                match source.newest_version().await {
                    Ok(version) => {
                        found = Some(version);
                        break;
                    }
                    Err(reason) => why = Some(format!("{}: {}", node.id, reason.trim_end_matches('.'))),
                }
                turn = turn.wrapping_add(1);
            }
            let next = now + if found.is_some() { EVERY_MS } else { AGAIN_MS };
            let why = why.filter(|_| found.is_none());
            if why.is_some() && why != said {
                let why = why.as_deref().unwrap_or_default();
                super::say(&format!("No node could say which version of Haldir is the latest. {why}."));
            }
            said = why;
            let mut known = known.lock().unwrap_or_else(PoisonError::into_inner);
            *known = Known { version: found.or_else(|| known.version.take()), next };
        }
        sleep(Duration::from_secs(20)).await;
    }
}

/// Only for versions like `0.3.8`: of others nobody can tell which came first.
pub fn is_newer(one: &str, other: &str) -> bool {
    let numbers = |version: &str| {
        let parts: Option<Vec<u32>> = version.split('.').map(|part| part.parse().ok()).collect();
        parts.filter(|parts| parts.len() == 3)
    };
    matches!((numbers(one), numbers(other)), (Some(one), Some(other)) if one > other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(is_newer("0.3.10", "0.3.9") && is_newer("1.0.0", "0.9.9"));
        for (one, other) in [("0.3.8", "0.3.8"), ("0.3.7", "0.3.8"), ("0.4.0-rc1", "0.3.8"), ("0.4", "0.3.8")]
        {
            assert!(!is_newer(one, other), "{one} {other}");
        }
    }

    #[test]
    fn a_restart_is_no_reason_to_ask_again() {
        const NOW: u64 = 1_800_000_000_000;
        assert!(Known::default().is_due(NOW));
        let known = Known { version: None, next: NOW + EVERY_MS };
        assert!(!known.is_due(NOW) && !known.is_due(NOW + EVERY_MS - 1) && known.is_due(NOW + EVERY_MS));
        assert!(known.is_due(NOW - 1), "it was asked with a clock that was ahead");
    }
}
