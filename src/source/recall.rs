//! Haldir's log does not tell everything. A bait key typed in the fake SSH, a trip seen by the
//! kernel and a ban by hand are only in its database, and so is how a fake service ended a visit.
//! `haldir report` reads that database.

use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::PoisonError;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until};

use super::taken::Taken;
use super::watch::{Forever, Signs, Watcher, millis};
use super::{ROWS, ReadCommand};
use crate::model::now_ms;
use crate::parse;
use crate::state::by_its_clock;

/// The log is read every second: after this long, what it tells is already here.
const SETTLE: Duration = Duration::from_secs(5);
/// A program that is stopped again and again must not become work for the node: between two looks
/// for what the kernel saw, longer each time.
const PAUSE: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(60);
/// After a while without an answer the last hour is not enough any more.
const TOO_LONG: u64 = 45 * 60_000;
/// The most rows of a report that fit in an answer. A whole day of a node under attack can have more.
const MOST: u32 = 35_000;
/// A question that is too much for a node is asked again after more and more rounds.
const MOST_ROUNDS: u32 = 15;

/// The log is read on from where it stopped, however long ago. So much of the database is asked for.
fn hours_since(last: u64, now: u64) -> u32 {
    const DAY: u64 = 24;
    let away = if last == 0 { 0 } else { now.saturating_sub(last) / 3_600_000 + 2 };
    u32::try_from(away.clamp(DAY, 7 * DAY)).unwrap_or(24)
}

/// When in each minute it is the turn of this node.
fn turn(id: &str) -> Duration {
    let mut hash = DefaultHasher::new();
    id.hash(&mut hash);
    Duration::from_millis(hash.finish() % millis(EVERY))
}

impl Watcher {
    pub(super) async fn recall(&self, signs: &Signs) -> Forever {
        while !signs.caught_up.load(Relaxed) {
            sleep(Duration::from_secs(1)).await;
        }
        sleep(SETTLE).await;
        // A node that cannot answer this is watched as before.
        let mut told = self.catch_up().await;
        let (mut pause, mut last) = (PAUSE, Instant::now());
        let (mut skip, mut left) = (0, 0);
        // Not all nodes at once: during an attack each of these answers takes tens of megabytes.
        let mut tick = interval_at(last + turn(self.remote.id()), EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    let now = now_ms();
                    let last = self.recalled.load(Relaxed);
                    told = told && now.saturating_sub(last) < TOO_LONG;
                    if !told && left == 0 {
                        told = self.catch_up().await;
                        skip = if told { 0 } else { (skip * 2 + 1).min(MOST_ROUNDS) };
                        left = skip;
                    } else if told {
                        if self.threats(1, last).await {
                            self.recalled.store(now, Relaxed);
                        }
                    } else {
                        left -= 1;
                        self.threats(1, now - millis(EVERY)).await;
                    }
                }
                () = async { sleep_until(last + pause).await; signs.trip.notified().await } => {
                    sleep(SETTLE).await;
                    pause = if last.elapsed() > LONGEST * 2 { PAUSE } else { (pause * 2).min(LONGEST) };
                    if self.remember(&ReadCommand::Kernel { hours: 1 }).await.is_none() {
                        signs.trip.notify_one();
                    }
                    last = Instant::now();
                }
            }
        }
    }

    async fn catch_up(&self) -> bool {
        let (now, last) = (now_ms(), self.recalled.load(Relaxed));
        let hours = hours_since(last, now);
        let threats = self.threats(hours, last).await;
        let told = self.remember(&ReadCommand::Kernel { hours }).await.is_some() && threats;
        if told {
            self.recalled.store(now, Relaxed);
        }
        told
    }

    /// What is new `since` that time here, among the last hours.
    async fn threats(&self, hours: u32, since: u64) -> bool {
        let ask = |rows| ReadCommand::Report { hours, rows };
        let Some(told) = self.remember(&ask(ROWS)).await else { return false };
        let whole = told.rows < ROWS as usize;
        let since = by_its_clock(since, self.ahead()).saturating_sub(millis(EVERY));
        if whole || told.start.is_some_and(|start| start < since) {
            return true;
        }
        self.remember(&ask(MOST)).await.is_some()
    }

    async fn remember(&self, command: &ReadCommand) -> Option<parse::Report> {
        let id = self.remote.id();
        let text = self.remote.query(command).await.ok()?;
        // By the clock of the node, which wrote these times.
        let before = by_its_clock(now_ms(), self.ahead()).saturating_sub(millis(SETTLE));
        let taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let kills = taken.as_ref().map(Taken::kills).unwrap_or_default();
        drop(taken);
        let mut told = parse::told(id, &text, &kills);
        told.events.retain(|e| e.ts < before);
        self.fleet.recall(id, std::mem::take(&mut told.events));
        Some(told)
    }

    fn ahead(&self) -> Option<i64> {
        let id = self.remote.id();
        self.fleet.nodes().iter().find(|n| &*n.id == id).and_then(|n| n.clock_ahead)
    }
}

#[cfg(test)]
mod tests {
    use super::hours_since;

    #[test]
    fn a_weekend_away_is_asked_for_whole() {
        const HOUR: u64 = 3_600_000;
        let now = 1_000 * HOUR;
        assert_eq!(hours_since(0, now), 24, "the first time");
        assert_eq!(hours_since(now - HOUR, now), 24);
        assert_eq!(hours_since(now - 60 * HOUR, now), 62);
        assert_eq!(hours_since(now - 900 * HOUR, now), 168);
    }
}
