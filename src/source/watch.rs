//! Keeps one node connected and its part of the fleet up to date, for as long as the dashboard
//! runs.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::{MissedTickBehavior, interval, sleep, timeout};

use super::ReadCommand;
use super::admin::Endpoint;
use super::discover::{Installation, discover};
use super::failure::Failure;
use super::follow::{BUDGET, Step, Tail};
use super::peers::{Mesh, PeerStatus};
use super::probe::{Facts, facts};
use super::remote::{Ready, Remote};
use super::shell::Shell;
use super::ssh::{Connection, Ssh};
use crate::config::NodeConfig;
use crate::model::{Link, now_ms};
use crate::state::Fleet;

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LAST_PAUSE: Duration = Duration::from_secs(60);
const EVENTS_EVERY: Duration = Duration::from_secs(1);
const NAMES_EVERY: Duration = Duration::from_secs(5);
/// Facts are read again after naming the peers this many times: once a minute.
const FACTS_EVERY: u32 = 12;
/// Peers that did not answer are looked for again after this many rounds of facts.
const PEERS_EVERY: u32 = 5;

/// A connection that lasted this long was a good one: the next pause starts small again.
const LASTING_MS: u64 = 30_000;

/// Runs until something goes wrong.
pub(super) type Forever = Result<Infallible, Failure>;

pub struct Watcher {
    pub remote: Arc<Remote>,
    pub fleet: Fleet,
    pub ssh: Arc<Ssh>,
    pub mesh: Arc<Mesh>,
}

/// A node is live when its past is known and Haldir answers.
#[derive(Default)]
pub(super) struct Signs {
    pub caught_up: AtomicBool,
    pub answering: AtomicBool,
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
            tokio::select! {
                () = until(now_ms() + millis(failure.person.unwrap_or(pause))) => {}
                () = self.remote.retry.notified() => {
                    self.fleet.update_node(self.remote.id(), |n| n.link = Link::Connecting);
                    pause = FIRST_PAUSE;
                }
            }
            pause = (pause * 2).min(LAST_PAUSE);
        }
    }

    fn show(&self, failure: &Failure) {
        self.fleet.update_node(self.remote.id(), |n| {
            n.stopped = false;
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
        self.show_facts(&first);
        let ready = |endpoint| Ok(Ready { shell: shell.clone(), at: at.clone(), endpoint });
        self.remote.set(ready(None));
        let (endpoint, said) = match connection {
            Some(c) => (Endpoint::Unix(c.forward(first.admin).await?), Some(c.said())),
            None => (Endpoint::Tcp(first.admin), None),
        };
        self.remote.set(ready(Some(endpoint.clone())));
        tokio::select! {
            result = self.follow(&shell, &at, first.audit.as_deref(), tail, signs) => result,
            result = self.poll(endpoint, said, signs) => result,
            result = self.refresh(&shell, &at, &first) => result,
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
                // From now on nothing is known, also if there was a log before.
                n.history_from = None;
            });
            return std::future::pending().await;
        };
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
            Step::CaughtUp { from, events } => {
                let mut start = from;
                self.fleet.update_node(id, |n| {
                    n.live_events = true;
                    // The fleet may have moved it, to make room for newer events.
                    start = from.or(n.history_from).or_else(|| Some(now_ms()));
                    n.history_from = start;
                });
                if !events.is_empty() {
                    self.fleet.load_history(id, start, events);
                }
                signs.caught_up.store(true, Relaxed);
                self.look_alive(signs, None);
            }
        }
    }

    pub(super) fn look_alive(&self, signs: &Signs, note: Option<&str>) {
        if signs.caught_up.load(Relaxed) && signs.answering.load(Relaxed) {
            self.fleet.update_node(self.remote.id(), |n| {
                n.stopped = false;
                n.link = Link::Live;
                n.last_seen = Some(now_ms());
                n.error = note.map(Into::into);
            });
        }
    }

    fn show_facts(&self, facts: &Facts) {
        self.fleet.update_node(self.remote.id(), |n| {
            n.version.clone_from(&facts.version);
            n.supported = facts.supported;
            n.mode = Some(facts.mode.clone());
            n.shadow = Some(facts.shadow);
            n.allowlist.clone_from(&facts.allowlist);
            n.service_since = facts.service_since;
            n.dead_letters = facts.dead_letters;
        });
    }

    /// Facts about once a minute, and who the peers are.
    async fn refresh(&self, shell: &Shell, at: &Installation, first: &Facts) -> Forever {
        let id = self.remote.id();
        let mut now = first.clone();
        let mut known = HashMap::new();
        for round in 0_u32.. {
            let unknown = now.peer_urls.iter().any(|url| !known.contains_key(url));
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
                tokio::select! {
                    () = sleep(NAMES_EVERY) => {}
                    () = self.remote.changed.notified() => break,
                }
            }
            // A failure here is noticed sooner by those who read all the time.
            if let Ok(facts) = facts(shell, at, &self.remote.node).await {
                if facts.admin != first.admin || facts.audit != first.audit {
                    let text = format!("Haldir on `{id}` changed its configuration. Connecting again.");
                    return Err(Failure::passing(text));
                }
                self.show_facts(&facts);
                now = facts;
            }
        }
        std::future::pending().await
    }
}

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

/// Waits for a time of day. Timers stop while a computer sleeps, but clocks do not, so a pause
/// that ended meanwhile ends on waking.
async fn until(at: u64) {
    while now_ms() < at {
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
