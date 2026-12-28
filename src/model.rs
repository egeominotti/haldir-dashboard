//! Types shared with the browser. `ui/src/lib/types.ts` mirrors this file.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

/// How a request ended. Observing nodes detect without stopping, so they only ever say `Seen`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Allowed,
    Seen,
    Trapped,
    Dropped,
}

impl Verdict {
    /// Allowlisted traffic is recorded by Haldir but is not a threat.
    pub const fn is_threat(self) -> bool {
        !matches!(self, Self::Allowed)
    }
}

/// Part of Haldir that recognised the threat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer {
    Canary,
    Exploit,
    Waf,
    ApiDecoy,
    Ssh,
    DecoyService,
    Kernel,
    Sentinel,
    Peer,
    Operator,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ThreatEvent {
    /// Assigned by the fleet on arrival; zero until then.
    pub id: u64,
    pub ts: u64,
    pub node: Arc<str>,
    pub verdict: Verdict,
    pub ip: Option<Arc<str>>,
    /// The address when there is one, otherwise the workload or session.
    pub actor: Arc<str>,
    pub class: Arc<str>,
    pub layer: Layer,
    pub kind: Arc<str>,
    /// Requested path or, for a fake service, what was asked of it.
    pub path: Option<Arc<str>>,
    pub offense: Option<u32>,
    pub canary: Option<Arc<str>>,
    /// Requests behind it: Haldir writes one line for a burst it only watches.
    pub count: u32,
    pub method: Option<Arc<str>>,
    /// What gave it away: the pattern found, or the kind of secret that leaked.
    pub clue: Option<Arc<str>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Link {
    Connecting,
    Live,
    Stale,
    Error,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub trapped: u32,
    pub dropped: u32,
    pub seen: u32,
}

impl Counts {
    pub const fn add(&mut self, verdict: Verdict, count: u32) {
        let total = match verdict {
            Verdict::Allowed => return,
            Verdict::Seen => &mut self.seen,
            Verdict::Trapped => &mut self.trapped,
            Verdict::Dropped => &mut self.dropped,
        };
        *total = total.saturating_add(count);
    }
}

/// Everything known about a node. `None` means "not known", which the interface never shows as 0.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeView {
    pub id: Arc<str>,
    pub link: Link,
    pub error: Option<String>,
    pub last_seen: Option<u64>,
    pub version: Option<String>,
    pub mode: Option<String>,
    pub shadow: Option<bool>,
    pub supported: bool,
    /// The server answers and Haldir does not.
    pub stopped: bool,
    /// Then: its program runs all the same.
    pub hangs: bool,
    pub service_since: Option<u64>,
    pub landlock: Option<bool>,
    pub dead_letters: Option<u64>,
    pub bans: Option<usize>,
    pub allowed_total: Option<u64>,
    pub refused_total: Option<u64>,
    /// Counters of Haldir that should be zero and are not.
    pub trouble: BTreeMap<&'static str, u64>,
    pub maze_pages: Option<u64>,
    pub live_events: bool,
    /// Its event log is there and may not be read.
    pub log_refused: bool,
    /// Since when, if it could be read before.
    #[serde(skip)]
    pub blind_since: Option<u64>,
    /// Start of the event history read from this node.
    pub history_from: Option<u64>,
    /// Seconds its clock is ahead of this computer, when it is enough to matter. Negative when behind.
    pub clock_ahead: Option<i64>,
    /// The same, however little it is.
    #[serde(skip)]
    pub clock: Option<i64>,
    /// Two nodes with the same one are the same Haldir, under two names.
    pub same: Option<String>,
    pub peers: Vec<String>,
    /// Networks it never stops.
    pub allowlist: Vec<String>,
    pub hour: Counts,
    /// Where its configuration has a mistake, such as `line 12`. Haldir goes on with the previous one.
    pub broken: Option<String>,
    /// Its configuration changed, and it still works with the previous one.
    pub unread: bool,
    /// Room left where its audit log is.
    pub disk: Option<Disk>,
    /// Times Haldir ended by itself and was started again, in the last hour.
    pub crashes: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Disk {
    /// In bytes.
    pub free: u64,
    pub low: bool,
}

impl NodeView {
    pub fn new(id: &str) -> Self {
        Self {
            id: Arc::from(id),
            link: Link::Connecting,
            error: None,
            last_seen: None,
            version: None,
            mode: None,
            shadow: None,
            supported: true,
            stopped: false,
            hangs: false,
            service_since: None,
            landlock: None,
            dead_letters: None,
            bans: None,
            allowed_total: None,
            refused_total: None,
            trouble: BTreeMap::new(),
            maze_pages: None,
            live_events: false,
            log_refused: false,
            blind_since: None,
            history_from: None,
            clock_ahead: None,
            clock: None,
            same: None,
            peers: Vec::new(),
            allowlist: Vec::new(),
            hour: Counts::default(),
            broken: None,
            unread: false,
            disk: None,
            crashes: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ban {
    pub node: Arc<str>,
    pub kind: String,
    pub target: String,
    /// Set when only one browser at that address is stopped, not everyone there.
    pub session: Option<String>,
    pub verdict: Verdict,
    /// `None` for a permanent ban.
    pub expires: Option<u64>,
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
