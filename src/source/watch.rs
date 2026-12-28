//! Keeps one node connected and its part of the fleet up to date, for as long as the dashboard
//! runs.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Notify;
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

use super::ReadCommand;
use super::admin::{Admin, Endpoint};
use super::discover::{Installation, discover};
use super::failure::Failure;
use super::follow::{BUDGET, Step, Tail};
use super::peers::{Mesh, PeerStatus};
use super::probe::{Facts, facts};
use super::remote::{Ready, Remote};
use super::shell::Shell;
use super::ssh::{Connection, Ssh};
use super::taken::{Reloads, Taken};
use crate::config::NodeConfig;
use crate::model::{Link, NodeView, now_ms};
use crate::state::{Fleet, by_its_clock};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LAST_PAUSE: Duration = Duration::from_secs(60);
const EVENTS_EVERY: Duration = Duration::from_secs(1);
const NAMES_EVERY: Duration = Duration::from_secs(5);
/// Facts are read again after naming the peers this many times: once a minute.
const FACTS_EVERY: u32 = 12;
/// Peers that did not answer are looked for again after this many rounds of facts.
const PEERS_EVERY: u32 = 5;

/// Facts that cannot be read this many times in a row are no longer true.
const FACTS_MISSED: u32 = 2;

/// A connection that lasted this long was a good one: the next pause starts small again.
const LASTING_MS: u64 = 30_000;

/// Runs until something goes wrong.
pub(super) type Forever = Result<Infallible, Failure>;

pub struct Watcher {
    pub remote: Arc<Remote>,
    pub fleet: Fleet,
    pub ssh: Arc<Ssh>,
    pub mesh: Arc<Mesh>,
    pub restarts: Mutex<Restarts>,
    /// Until when the database of the node was asked, in milliseconds here.
    pub recalled: AtomicU64,
    /// What Haldir there works with, kept from one connection to the next.
    pub taken: Mutex<Option<Taken>>,
}

/// How often Haldir was started again by itself, from a counter that is read about once a minute.
#[derive(Default)]
pub struct Restarts(VecDeque<(u64, u32)>);

impl Restarts {
    const HOUR_MS: u64 = 3_600_000;
    const UNSEEN_MS: u64 = 600_000;

    /// Takes the counter as it is now and returns how much it grew in the last hour.
    fn in_an_hour(&mut self, now: u64, count: Option<u32>) -> u32 {
        let Some(count) = count else { return 0 };
        // Nobody looked for a while: when it grew is not known.
        if self.0.back().is_some_and(|(at, _)| now.abs_diff(*at) > Self::UNSEEN_MS) {
            self.0.clear();
        }
        if self.0.back().is_some_and(|(_, last)| count < *last) {
            // Started by hand, which sets the counter back.
            self.0.clear();
            self.0.push_back((now, 0));
        }
        self.0.push_back((now, count));
        // The last one before the hour tells where it began.
        while self.0.get(1).is_some_and(|(at, _)| now.saturating_sub(*at) >= Self::HOUR_MS) {
            self.0.pop_front();
        }
        self.0.front().map_or(0, |(_, first)| count.saturating_sub(*first))
    }
}

/// A node is live when its past is known and Haldir answers.
pub(super) struct Signs {
    pub caught_up: AtomicBool,
    pub answering: AtomicBool,
    /// Its service is active, as far as was seen since it last answered.
    pub running: AtomicBool,
    /// How often the kernel saw something, as far as Haldir counted. What it saw is in the database.
    /// `u64::MAX` before the first look.
    pub trips: AtomicU64,
    pub trip: Notify,
}

impl Default for Signs {
    fn default() -> Self {
        let no = || AtomicBool::new(false);
        let (trips, trip) = (AtomicU64::new(u64::MAX), Notify::new());
        Self { caught_up: no(), answering: no(), running: no(), trips, trip }
    }
}

impl Watcher {
    pub async fn run(self) {
        let mut tail = Tail::new(self.remote.id());
        let mut pause = FIRST_PAUSE;
        loop {
            let began = now_ms();
            let signs = Signs::default();
            let Err(failure) = self.session(&mut tail, &signs).await;
            self.remote.set(Err(failure.text.clone()));
            self.show(&failure);
            if now_ms().saturating_sub(began) > LASTING_MS {
                pause = FIRST_PAUSE;
            }
            let asked = tokio::select! {
                () = rest(failure.person.unwrap_or(pause)) => false,
                () = self.remote.retry.notified() => true,
                // What only a person can solve does not pass sooner because an action waits.
                () = self.remote.needed.notified(), if failure.person.is_none() => true,
            };
            if asked {
                self.fleet.update_node(self.remote.id(), |n| n.link = Link::Connecting);
                pause = FIRST_PAUSE;
            }
            pause = (pause * 2).min(LAST_PAUSE);
        }
    }

    fn show(&self, failure: &Failure) {
        self.fleet.update_node(self.remote.id(), |n| {
            (n.stopped, n.hangs) = (false, false);
            n.link = match (failure.person, n.last_seen) {
                (Some(_), _) => Link::Error,
                (None, Some(_)) => Link::Stale,
                (None, None) => Link::Connecting,
            };
            n.error = Some(failure.text.clone());
        });
    }

    async fn session(&self, tail: &mut Tail, signs: &Signs) -> Forever {
        if self.remote.node.is_local() {
            return self.watch(Shell::Local, tail, signs, None).await;
        }
        let (connection, mut ending) = self.ssh.connect(&self.remote.node.host).await?;
        let work = self.watch(connection.shell(), tail, signs, Some(&connection));
        let Err(failure) = tokio::select! {
            failure = ending.wait() => return Err(failure),
            result = work => result,
        };
        // When the connection is what broke, ssh knows the reason better.
        Err(timeout(Duration::from_secs(1), ending.wait()).await.unwrap_or(failure))
    }

    async fn watch(
        &self,
        shell: Shell,
        tail: &mut Tail,
        signs: &Signs,
        connection: Option<&Connection>,
    ) -> Forever {
        let node = &self.remote.node;
        let at = discover(&shell, node).await?;
        let first = facts(&shell, &at, node).await?;
        let first = self.show_facts(first, Reloads::Unknown, signs);
        let ready = |endpoint| Ok(Ready { shell: shell.clone(), at: at.clone(), endpoint });
        self.remote.set(ready(None));
        let (endpoint, said) = match connection {
            Some(c) => (Endpoint::Unix(c.forward(first.admin).await?), Some(c.said())),
            None => (Endpoint::Tcp(first.admin), None),
        };
        self.remote.set(ready(Some(endpoint.clone())));
        tokio::select! {
            result = self.follow(&shell, &at, first.audit.as_deref(), tail, signs) => result,
            result = self.poll(&shell, endpoint.clone(), said, signs) => result,
            result = self.refresh(&shell, &at, endpoint, &first, signs) => result,
            result = self.recall(signs) => result,
            failure = sleeping() => Err(failure),
        }
    }

    async fn follow(
        &self,
        shell: &Shell,
        at: &Installation,
        log: Option<&str>,
        tail: &mut Tail,
        signs: &Signs,
    ) -> Forever {
        let id = self.remote.id();
        let Some(log) = log else {
            signs.caught_up.store(true, Relaxed);
            self.fleet.update_node(id, |n| {
                n.live_events = false;
                n.log_refused = false;
                // From now on nothing is known, also if there was a log before.
                n.history_from = None;
            });
            return std::future::pending().await;
        };
        loop {
            self.read_log(shell, at, log, tail, signs).await?;
        }
    }

    /// Ends well only when it has to be run again at once.
    async fn read_log(
        &self,
        shell: &Shell,
        at: &Installation,
        log: &str,
        tail: &mut Tail,
        signs: &Signs,
    ) -> Result<(), Failure> {
        let id = self.remote.id();
        let stopped = || Failure::passing(format!("Reading the events of `{id}` stopped. Trying again."));
        let mut child = shell.spawn(&at.run_as).map_err(|_| stopped())?;
        let (Some(mut stdin), Some(mut stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(stopped());
        };
        // Nobody reads its complaints: a full pipe would block it.
        drop(child.stderr.take());
        stdin.write_all(tail.begin(log, BUDGET).as_bytes()).await.map_err(|_| stopped())?;
        let mut tick = interval(EVENTS_EVERY);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut buffer = vec![0; 64 << 10];
        loop {
            tokio::select! {
                read = stdout.read(&mut buffer) => {
                    let bytes = read.ok().and_then(|n| buffer.get(..n)).filter(|b| !b.is_empty());
                    for step in tail.feed(bytes.ok_or_else(stopped)?) {
                        if step == Step::Again {
                            return Ok(());
                        }
                        self.deliver(step, signs);
                    }
                }
                _ = tick.tick() => stdin.write_all(b"\n").await.map_err(|_| stopped())?,
            }
        }
    }

    fn deliver(&self, step: Step, signs: &Signs) {
        let id = self.remote.id();
        match step {
            Step::Live(events) => self.fleet.push_events(events),
            Step::Again => {}
            Step::Unreadable => {
                self.fleet.update_node(id, |n| {
                    n.live_events = false;
                    n.log_refused = true;
                    n.blind_since.get_or_insert(now_ms());
                });
                signs.caught_up.store(true, Relaxed);
                self.look_alive(signs, None);
            }
            Step::CaughtUp { from, events } => {
                let mut start = from;
                self.fleet.update_node(id, |n| {
                    n.live_events = true;
                    n.log_refused = false;
                    n.blind_since = None;
                    // The fleet may have moved it, to make room for newer events.
                    start = Some(beginning(from.or(n.history_from), now_ms(), n.clock_ahead));
                    n.history_from = start;
                });
                match from {
                    _ if events.is_empty() => {}
                    // The known past starts anew: some of it may have been here before.
                    Some(_) => self.fleet.read_again(id, start.unwrap_or(0), events),
                    None => self.fleet.load_history(id, start, events),
                }
                signs.caught_up.store(true, Relaxed);
                self.look_alive(signs, None);
            }
        }
    }

    pub(super) fn look_alive(&self, signs: &Signs, note: Option<&str>) {
        if signs.caught_up.load(Relaxed) && signs.answering.load(Relaxed) {
            self.fleet.update_node(self.remote.id(), |n| {
                (n.stopped, n.hangs) = (false, false);
                n.link = Link::Live;
                n.last_seen = Some(now_ms());
                n.error = note.map(Into::into);
            });
        }
    }

    /// Returns them as they are for the Haldir that runs.
    fn show_facts(&self, read: Facts, reloads: Reloads, signs: &Signs) -> Facts {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        let facts = Taken::settle(&mut taken, read, reloads);
        drop(taken);
        signs.running.store(facts.service_since.is_some(), Relaxed);
        let mut restarts = self.restarts.lock().unwrap_or_else(PoisonError::into_inner);
        let crashes = restarts.in_an_hour(now_ms(), facts.restarts);
        drop(restarts);
        self.fleet.update_node(self.remote.id(), |n| {
            n.version.clone_from(&facts.version);
            n.supported = facts.supported;
            n.mode.clone_from(&facts.mode);
            n.shadow = facts.shadow;
            n.allowlist.clone_from(&facts.allowlist);
            n.service_since = facts.service_since;
            n.same.clone_from(&facts.same);
            n.dead_letters = facts.dead_letters;
            n.clock = facts.clock;
            set_clock(n, facts.clock_ahead, now_ms());
            n.broken.clone_from(&facts.broken);
            n.unread = facts.unread;
            n.disk = facts.disk;
            n.crashes = crashes;
        });
        facts
    }

    /// Facts about once a minute, and who the peers are.
    async fn refresh(
        &self,
        shell: &Shell,
        at: &Installation,
        endpoint: Endpoint,
        first: &Facts,
        signs: &Signs,
    ) -> Forever {
        let id = self.remote.id();
        let mut admin = Admin::new(endpoint);
        let mut now = first.clone();
        let mut known = HashMap::new();
        let mut missed = 0;
        for round in 0_u32.. {
            let unknown = now.peer_urls.iter().any(|url| !known.contains_key(super::peers::base(url)));
            if round == 0 || (unknown && round.is_multiple_of(PEERS_EVERY)) {
                let answer = self.remote.query(&ReadCommand::Mesh).await.unwrap_or_default();
                if let Ok(status) = serde_json::from_str::<PeerStatus>(&answer) {
                    self.mesh.introduce(id, &status);
                    known.extend(status.identified());
                }
            }
            // Costs nothing, and a peer gets its name as soon as it is connected too.
            for _ in 0..FACTS_EVERY {
                let peers = self.mesh.names(&now.peer_urls, &known);
                self.fleet.update_node(id, |n| n.peers = peers);
                // The first ones were read before Haldir could be asked if it works with them.
                if round == 0 {
                    break;
                }
                tokio::select! {
                    () = sleep(NAMES_EVERY) => {}
                    () = self.remote.changed.notified() => break,
                }
            }
            // The rest goes on without these, so a mode that is no longer true could stay for ever.
            let reloads = admin.reloads().await;
            let facts = match facts(shell, at, &self.remote.node).await {
                Ok(facts) => facts,
                Err(failure) if missed + 1 >= FACTS_MISSED => return Err(failure),
                Err(_) => {
                    missed += 1;
                    continue;
                }
            };
            missed = 0;
            now = self.show_facts(facts, reloads, signs);
            if now.admin != first.admin || now.audit != first.audit {
                let text = format!("Haldir on `{id}` changed its configuration. Connecting again.");
                return Err(Failure::passing(text));
            }
        }
        std::future::pending().await
    }
}

/// Where the known past of a node begins: not later than its present. Its events have the time of
/// its own clock.
fn beginning(known: Option<u64>, here: u64, ahead: Option<i64>) -> u64 {
    let there = by_its_clock(here, ahead);
    known.unwrap_or(there).min(there)
}

/// A clock that was ahead and is right again must not leave a past that begins later than the present:
/// all that happens until then would seem to be from before it.
fn set_clock(node: &mut NodeView, ahead: Option<i64>, here: u64) {
    node.clock_ahead = ahead;
    node.history_from = node.history_from.map(|from| beginning(Some(from), here, ahead));
}

pub(super) fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// Timers stop while a computer sleeps, but clocks do not, so a pause that ended meanwhile ends on
/// waking. A clock can also be set back, so whichever ends first counts.
async fn rest(pause: Duration) {
    let (at, end) = (now_ms() + millis(pause), Instant::now() + pause);
    while now_ms() < at && Instant::now() < end {
        sleep(Duration::from_millis(at.saturating_sub(now_ms()).clamp(1, 1_000))).await;
    }
}

/// Ends when this computer wakes up: its connections are most likely gone, and ssh would take
/// a while to notice.
async fn sleeping() -> Failure {
    const LOOK: Duration = Duration::from_secs(5);
    loop {
        let before = now_ms();
        sleep(LOOK).await;
        if now_ms().saturating_sub(before) > millis(LOOK * 5) {
            return Failure::passing("This computer was asleep. Connecting again.");
        }
    }
}

/// Connects once, only to see what is there.
pub async fn look(node: &NodeConfig, ssh: &Ssh) -> Result<Facts, Failure> {
    let read = async |shell: Shell| {
        let at = discover(&shell, node).await?;
        facts(&shell, &at, node).await
    };
    if node.is_local() {
        return read(Shell::Local).await;
    }
    let (connection, mut ending) = ssh.connect(&node.host).await?;
    tokio::select! {
        failure = ending.wait() => Err(failure),
        facts = read(connection.shell()) => facts,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_past_begins_by_the_clock_of_the_node() {
        const HERE: u64 = 10_000_000;
        assert_eq!(beginning(None, HERE, None), HERE);
        assert_eq!(beginning(None, HERE, Some(-3600)), HERE - 3_600_000, "an empty log, a clock behind");
        assert_eq!(beginning(Some(HERE), HERE, Some(-3600)), HERE - 3_600_000);
        assert_eq!(beginning(Some(5), HERE, Some(-3600)), 5);
        assert_eq!(beginning(Some(u64::MAX), HERE, Some(-3600)), HERE - 3_600_000, "it starts now");
        assert_eq!(beginning(None, HERE, Some(3600)), HERE + 3_600_000);
        assert_eq!(beginning(Some(HERE + 5), HERE, Some(3600)), HERE + 5, "not known longer than that");
        let mut node = NodeView::new("a");
        set_clock(&mut node, Some(3600), HERE);
        assert_eq!(node.history_from, None);
        node.history_from = Some(HERE + 5);
        set_clock(&mut node, None, HERE);
        assert_eq!((node.clock_ahead, node.history_from), (None, Some(HERE)), "the clock was put right");
    }

    #[test]
    fn restarts_are_counted_for_an_hour() {
        const MINUTE: u64 = 60_000;
        let mut restarts = Restarts::default();
        let mut at = |minute: u64, count: u32| restarts.in_an_hour(minute * MINUTE, Some(count));
        assert_eq!((at(0, 7), at(1, 7), at(2, 9), at(10, 10)), (0, 0, 2, 3), "what came before is not known");
        let later: Vec<u32> = (2..10).map(|n| at(n * 9, 10)).collect();
        assert_eq!((later[0], later[5], later[7]), (3, 1, 0), "after an hour it is over");
        assert_eq!((at(690, 13), at(691, 14)), (0, 1), "a night without looking tells nothing");
        assert_eq!((at(692, 14), at(693, 14)), (1, 1));
        assert_eq!((at(694, 0), at(695, 2)), (0, 2), "started by hand");
        assert_eq!((at(696, 1), restarts.in_an_hour(697 * MINUTE, None)), (1, 0));
    }
}
