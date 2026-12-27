//! Haldir's log does not tell everything. A bait key typed in the fake SSH, a trip seen by the
//! kernel and a ban by hand are only in its database, and so is how a fake service ended a visit.
//! `haldir report` reads that database.

use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

use tokio::time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until};

use super::ReadCommand;
use super::watch::{Forever, Signs, Watcher};
use crate::model::now_ms;
use crate::parse;

/// The log is read every second: after this long, what it tells is already here.
const SETTLE: Duration = Duration::from_secs(5);
/// A program that is stopped again and again must not become work for the node: between two looks
/// for what the kernel saw, longer each time.
const PAUSE: Duration = Duration::from_secs(10);
const LONGEST: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(60);

impl Watcher {
    pub(super) async fn recall(&self, signs: &Signs) -> Forever {
        while !signs.caught_up.load(Relaxed) {
            sleep(Duration::from_secs(1)).await;
        }
        sleep(SETTLE).await;
        // A node that cannot answer this is watched as before.
        self.remember(&ReadCommand::Report { hours: 24 }).await;
        self.remember(&ReadCommand::Kernel { hours: 24 }).await;
        let (mut pause, mut last) = (PAUSE, Instant::now());
        let mut tick = interval_at(last + EVERY, EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => { self.remember(&ReadCommand::Report { hours: 1 }).await; }
                () = async { sleep_until(last + pause).await; signs.trip.notified().await } => {
                    sleep(SETTLE).await;
                    pause = if last.elapsed() > LONGEST * 2 { PAUSE } else { (pause * 2).min(LONGEST) };
                    if !self.remember(&ReadCommand::Kernel { hours: 1 }).await {
                        signs.trip.notify_one();
                    }
                    last = Instant::now();
                }
            }
        }
    }

    async fn remember(&self, command: &ReadCommand) -> bool {
        let id = self.remote.id();
        let Ok(text) = self.remote.query(command).await else { return false };
        // By the clock of the node, which wrote these times.
        let ahead = self.fleet.nodes().iter().find(|n| &*n.id == id).and_then(|n| n.clock_ahead);
        let there = now_ms().saturating_add_signed(ahead.unwrap_or(0).saturating_mul(1000));
        let before = there.saturating_sub(super::watch::millis(SETTLE));
        let mut told = parse::report(id, &text);
        told.retain(|e| e.ts < before);
        self.fleet.recall(id, told);
        true
    }
}
