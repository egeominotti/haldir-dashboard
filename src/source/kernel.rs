//! Gives Tetragon the policy Haldir makes for the programs of a server, and lets Haldir hear what
//! it reports. The order matters: the policy is tried, then Haldir listens, and only then the policy
//! stays. So a change that ends halfway never leaves a kernel that stops programs and tells nobody.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::time::{Instant, sleep};

use super::act::{Ended, LIMIT, Ran, complaint};
use super::job::BUSY;
use super::remote::Remote;
use super::shell::{LIMITED, quote};
use super::tetragon::OURS;
use super::trouble::{AWAY, Trouble, again, eventually};
use crate::actions::Status;
use crate::actions::plan::Work;
use crate::parse::{Metrics, clean};
use crate::session::random_hex;

pub const REPORTS: &str = "haldir-anti-rce";
pub const STOPS: &str = "haldir-anti-rce-enforce";
pub(super) const FILE: &str = "haldir-dashboard.yaml";
/// What a check says when the change was not made, and will not be.
pub(super) const NO: i32 = 1;
/// A script that somebody stopped on the node, and one that was killed.
const STOPPED: i32 = 143;
/// Tetragon can take a while to start with many policies.
const LONG: Duration = Duration::from_secs(150);

/// What the kernel does with a program that a site should never start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Watch {
    Report,
    Stop,
    Off,
}

impl Watch {
    pub const fn policy(self) -> &'static str {
        if matches!(self, Self::Stop) { STOPS } else { REPORTS }
    }
}

/// How things are with Tetragon on a node.
#[derive(Debug, Default)]
pub struct Tetragon {
    /// What the policy from here does, when it is loaded.
    pub mode: Option<Watch>,
    /// Its file is there, also when Tetragon does not run.
    pub file: bool,
    /// For how many seconds that file has been there.
    pub age: Option<u64>,
    /// Why no policy can be loaded.
    pub problem: Option<String>,
    /// There is no service of that name.
    pub missing: bool,
    /// The dashboard installed it, and it is as it was.
    pub ours: bool,
    /// The dashboard installed it, and somebody updated or changed it.
    pub changed: bool,
    /// Only a part of it is there: the installation was interrupted.
    pub half: bool,
    /// It does not run, and what it loaded still works in the kernel.
    pub stuck: bool,
    /// Policies in its directory that are not from here.
    pub others: Vec<String>,
    pub log: Log,
    /// Policies without a file: they are gone when Tetragon starts again.
    pub by_hand: Vec<String>,
    /// Policies switched off by hand: they are on again when Tetragon starts again.
    pub off: Vec<String>,
    /// Tetragon keeps what is loaded while it runs, so it would have the policy twice.
    persists: bool,
    dir: String,
    /// Recognises the present file.
    sum: String,
}

/// What Tetragon writes for Haldir.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Log {
    /// As Tetragon calls it. Empty when it writes none.
    pub path: String,
    /// Without links in its directory.
    pub real: String,
    /// Haldir can read it, also after it is rotated.
    pub open: bool,
    /// Why it cannot be opened to Haldir.
    pub closed: Option<String>,
    /// The file Haldir reads is this one, also when it has another name there.
    pub heard: bool,
}

/// A change that was looked at and can be made.
#[derive(Debug, Clone)]
pub struct Load {
    pub watch: Watch,
    text: String,
    dir: String,
    sum: String,
    /// The log Haldir listens to, when it does not use the socket.
    log: Option<String>,
    /// The log has to be opened to Haldir first.
    open: bool,
    /// Tetragon starts again with the policy, or it would have it twice.
    restart: bool,
}

/// A policy Haldir made for a node.
pub struct Made {
    pub text: String,
    /// Haldir found programs of a site, and did not take its list of usual ones.
    pub found: bool,
    /// It saw the programs of every user.
    pub whole: bool,
}

/// How the log was before it was opened to Haldir: lines for a script.
type Before = String;

impl Tetragon {
    /// `heard` when Haldir reads the log and not the socket.
    pub fn load(&self, watch: Watch, text: String, heard: bool) -> Load {
        let open = heard && !self.log.open;
        Load {
            watch,
            text,
            dir: self.dir.clone(),
            sum: self.sum.clone(),
            log: heard.then(|| self.log.real.clone()),
            open: open && watch != Watch::Off,
            restart: self.persists && watch != Watch::Off,
        }
    }
}

impl Load {
    pub const fn opens(&self) -> bool {
        self.open
    }

    pub const fn restarts(&self) -> bool {
        self.open || self.restart
    }
}

impl Remote {
    /// Whether Tetragon is there, and what it has from here. `reads` is the log Haldir is set to
    /// read. Nothing changes.
    pub async fn tetragon(&self, reads: Option<&str>) -> Result<Tetragon, Trouble> {
        let at = self.at()?;
        if !at.service {
            let problem = Some("Haldir does not run as a systemd service here.".into());
            return Ok(Tetragon { problem, ..Tetragon::default() });
        }
        let ran = again!(self.look(&state(at.user(), reads.unwrap_or_default())).await)?;
        match ran.code {
            0 => Ok(read(&ran.text)),
            BUSY => Err("someone else is changing this node".into()),
            _ => Err(ran.reason().into()),
        }
    }

    /// The policy for the programs that are here. Only root sees the programs of every user.
    pub async fn kernel_policy(&self, enforce: bool) -> Result<Made, Trouble> {
        const MARK: &str = "#haldir-dashboard-usual";
        const PARTLY: &str = "# Made without root: programs of other users can be missing.";
        let at = self.at()?;
        let mode = if enforce { "enforce" } else { "detect" };
        let make = |how: &str| format!("limited 25 $as \"$b\" tetragon emit-rce-policy {how}--mode {mode}");
        // `root` runs only what nobody else can replace.
        let script = format!(
            r#"{LIMITED}cd /
b=$(readlink -f {binary}) as= f=
if [ "$(id -u)" = 0 ]; then
  f=$b
  while [ -n "$f" ] && [ -z "$(find "$f" -maxdepth 0 \( ! -user root -o -perm /022 \))" ]; do
    [ "$f" != / ] || break
    f=$(dirname "$f")
  done
  [ "$f" = / ] || as="runuser -u "{user}" --"
fi
[ "$f" = / ] && [ -z "$as" ] || echo '{PARTLY}'
{own} || exit 1
echo '{MARK}'
{usual}"#,
            binary = quote(at.binary.as_str()),
            user = quote(at.user()),
            own = make("--auto-detect "),
            usual = make(""),
        );
        let ran = match self.look(&script).await {
            Err(Trouble::Refused(_)) => again!(self.script(&at.run_as, &script, LIMIT).await)?,
            other => other?,
        };
        let (found, usual) = ran.text.split_once(MARK).filter(|_| ran.ok()).ok_or_else(|| ran.reason())?;
        if programs(found).is_empty() {
            return Err("Haldir made no policy".into());
        }
        // Without programs Haldir takes a list of usual ones.
        Ok(Made {
            text: format!("{}\n", found.trim_end()),
            found: programs(found) != programs(usual),
            whole: !found.contains(PARTLY),
        })
    }

    /// Whether a report on the last hours reaches back to all of them. Haldir looks at its newest
    /// `REACH` events, and keeps `kept` of them.
    pub async fn remembers(&self, hours: u64, kept: u64) -> Result<bool, Trouble> {
        const REACH: u64 = 50_000;
        let at = self.at()?;
        let line = format!(
            "report --config {} --format json --since-hours {hours} --limit {REACH} | grep -m 1 '\"total_events\"'",
            quote(at.config.as_str())
        );
        let (run_as, script) = at.as_service(at.haldir(&line));
        let ran = again!(self.script(&run_as, &script, LIMIT).await)?;
        let count: String = ran.text.chars().filter(char::is_ascii_digit).collect();
        let count: u64 = count.parse().map_err(|_| ran.reason())?;
        Ok(count < if kept == 0 { REACH } else { REACH.min(kept) })
    }

    pub async fn watch_kernel(&self, load: &Load, work: &Work) -> Result<Ended, Trouble> {
        if load.watch == Watch::Off {
            self.settle(&take_away(load), &is_so(load), LONG).await?;
            return Ok((Status::Done, "The policy is gone.".into()));
        }
        let at = self.at()?;
        let user = at.user();
        // Leaves nothing behind, so it can run again.
        let tried = again!(self.away(&try_out(load), LONG).await)?;
        if !tried.ok() {
            return Err(format!("{}. Nothing was changed", tried.reason()).into());
        }
        let mut opened = None;
        if load.open {
            let ended = self.settle(&open(load, user), &is_open(load, user), LONG).await;
            opened = ended.map_err(gone).map(|b| b.filter(|b| !b.is_empty()))?;
        }
        let mut new = None;
        if let Work::Edit { .. } = work {
            match self.set_up(work, false).await {
                Ok(_) => new = Some(work),
                Err(Trouble::Refused(why)) => return Err(self.undo(why, load, opened, None).await),
                Err(lost) => return Err(gone(lost)),
            }
        }
        match self.settle(&put(load, user), &is_so(load), LONG).await {
            Ok(_) => {}
            Err(Trouble::Refused(why)) => return Err(self.undo(why, load, opened, new).await),
            Err(lost) => return Err(lost),
        }
        let what = if load.watch == Watch::Stop { "stops" } else { "reports" };
        let why = match self.hears(load).await {
            Some(true) => {
                return Ok((
                    Status::Done,
                    format!("The kernel {what} what programs of a site should never do."),
                ));
            }
            Some(false) => {
                "nothing from Tetragon reached Haldir in 30 seconds, so you may not see what it does. Restart Haldir: \
                 while it runs, it cannot open a directory that was made after its start. If that does not help, \
                 its log says more."
            }
            None => {
                "Haldir does not show its counters, so nobody can tell from here whether it hears Tetragon."
            }
        };
        Ok((Status::Unconfirmed, format!("The policy is loaded, but {why}")))
    }

    /// Gives Haldir the settings to hear Tetragon, or those from before.
    async fn set_up(&self, work: &Work, back: bool) -> Result<(), Trouble> {
        let Work::Edit { old, new, how, shadow } = work else { return Ok(()) };
        let (from, to) = if back { (new, old) } else { (old, new) };
        self.configure(from, to, *how, *shadow).await.map(|_| ())
    }

    async fn undo(&self, why: String, load: &Load, log: Option<Before>, set: Option<&Work>) -> Trouble {
        let mut why = why.replace("Nothing was touched", "The configuration of Haldir was not touched");
        if !matches!(self.away(&recover(load), LIMIT).await, Ok(ran) if ran.ok()) {
            why += ". The file of the policy may still be there, and works when Tetragon starts again";
        }
        if let Some(work) = set {
            why += &match self.set_up(work, true).await {
                Ok(()) => ". The configuration of Haldir is back as it was".to_owned(),
                Err(again) => format!(". The configuration of Haldir stays changed: {}", again.text()),
            };
        }
        if let Some(before) = log {
            why += match self.away(&close(load, &before), LONG).await {
                Ok(ran) if ran.ok() => ". The log of Tetragon is closed to it again",
                _ => ". Haldir may still read the log of Tetragon",
            };
        }
        Trouble::Refused(why)
    }

    /// Runs a script that goes on without the connection. When that is lost, `check` tells how it
    /// ended: it waits for the script, and one that arrives after a no does nothing. Returns what
    /// the script said, if anybody heard it.
    pub(super) async fn settle(
        &self,
        script: &str,
        check: &str,
        limit: Duration,
    ) -> Result<Option<String>, Trouble> {
        let id = random_hex().map_err(|_| "this computer cannot make random numbers")?;
        let late = format!("late=/run/haldir-dashboard-not-{id}\n");
        match self.away(&format!("{late}{script}"), limit).await {
            Ok(ran) if ran.ok() => Ok(Some(ran.text)),
            // It puts back what it can, but nobody knows how far it came.
            Ok(ran) if was_ended(&ran) => {
                let why = if ran.error.trim().is_empty() {
                    "it was ended on the node before it was done".to_owned()
                } else {
                    ran.reason()
                };
                match again!(self.manage(&format!("{late}{check}"), LIMIT).await)? {
                    now if now.ok() => Ok(None),
                    now if now.code == NO => Err(why.into()),
                    _ => Err(Trouble::Lost(why)),
                }
            }
            Ok(ran) => Err(ran.reason().into()),
            Err(Trouble::Lost(why)) => {
                // It may just have begun.
                sleep(Duration::from_secs(3)).await;
                let check = format!("{late}{check}");
                let end = Instant::now() + limit;
                while Instant::now() < end {
                    match again!(self.manage(&check, LIMIT).await) {
                        Ok(ran) if ran.ok() => return Ok(None),
                        Ok(ran) if ran.code == NO => {
                            return Err(
                                "the connection was lost, and the node did not make the change".into()
                            );
                        }
                        // Only a clear no may undo what may be there.
                        Ok(_) | Err(Trouble::Refused(_)) => sleep(Duration::from_secs(2)).await,
                        Err(lost) => return Err(lost),
                    }
                }
                Err(Trouble::Lost(why))
            }
            Err(why) => Err(why),
        }
    }

    /// As a service of its own: neither the end of the login nor `sudo` ends it. For systemd a service
    /// that somebody stopped has ended well, so the script itself has to say that it has not.
    pub(super) async fn away(&self, script: &str, limit: Duration) -> Result<Ran, Trouble> {
        self.manage(&service(script), limit).await
    }

    /// Whether what a policy reports arrives at Haldir, which counts it. `None` when it cannot be known.
    async fn hears(&self, load: &Load) -> Option<bool> {
        let before = self.counters_before().await.ok()?;
        // Its metrics can be off.
        if before == Metrics::default() {
            return None;
        }
        let before = before.kernel.unwrap_or(0);
        Some(eventually!(Duration::from_secs(30), {
            let _ = self.away(&show_up(load), LIMIT).await;
            let now = self.counters().await.map_or(before, |now| now.kernel.unwrap_or(0));
            // Haldir keeps this count, also when it starts again.
            now > 0 && now != before
        }))
    }
}

/// The programs a policy is about. Haldir has one list for servers, and others for what it treats
/// in another way, such as Python.
pub fn programs(policy: &str) -> Vec<&str> {
    let mut names = Vec::new();
    for list in policy.split("matchBinaries:").skip(1).filter_map(|rest| rest.split_once("values:")) {
        let paths = list.1.lines().skip(1).map_while(|l| l.trim().strip_prefix("- "));
        for name in paths.filter_map(|p| p.trim_matches(['"', '\'']).rsplit('/').next()) {
            if !name.is_empty() && !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// The connection went away before the policy was loaded: that much is certain.
fn gone(why: Trouble) -> Trouble {
    match why {
        Trouble::Lost(why) => Trouble::Refused(format!(
            "{}. The policy was not loaded. Haldir may read the log of Tetragon from now on. Do this again when \
             the node is back",
            why.trim_end_matches('.')
        )),
        refused @ Trouble::Refused(_) => refused,
    }
}

/// Runs scripts of anybody, not only a site.
pub fn runs_anything(program: &str) -> bool {
    let name = program.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
    matches!(name, "python" | "ruby" | "node" | "nodejs" | "java" | "dotnet" | "beam.smp")
}

/// `setting <name> <default>`: what Tetragon really uses. It says so when it starts; if that is no
/// longer in the journal, its command line and its files are read.
pub(super) const SETTING: &str = r#"PATH=$PATH:/usr/local/sbin:/usr/local/bin
e=/etc/tetragon
settings() {
  P=$(systemctl show tetragon -p MainPID | sed 's/.*=//')
  all=$(journalctl "_SYSTEMD_INVOCATION_ID=$(systemctl show tetragon -p InvocationID | sed 's/.*=//')" -o cat --no-pager 2>/dev/null | head -n 60 2>/dev/null | grep -m 1 'config settings')
}
flag() { tr '\0' '\n' 2>/dev/null < "/proc/$P/cmdline" | sed -n "s/^--$1=//p; /^--$1\$/{n;p;}" | tail -n 1; }
setting() {
  if [ -n "$all" ]; then v=$(printf '%s\n' "$all" | sed -n "s/.*[ []$1:\([^] ]*\).*/\1/p")
  else
    v=$(flag "$1")
    [ -n "$v" ] || v=$(cat "$e/tetragon.conf.d/$1" 2>/dev/null)
    [ -n "$v" ] || v=$(sed -n "s/^$1: *//p" "$e/tetragon.yaml" 2>/dev/null | sed "s/ *#.*//; s/^[\"']//; s/[\"'] *\$//")
  fi
  echo "${v:-$2}"
}
# Haldir can read the files Tetragon will make, too.
lasts() { case $(setting export-file-perm 600) in *[4-7]?|*[4-7]) return 0;; esac; return 1; }
settings
"#;

/// Whether it did not end by itself. A script says why it fails, and one that was killed cannot:
/// then only a look at the node tells how far it came.
fn was_ended(ran: &Ran) -> bool {
    !ran.ok() && (ran.code == STOPPED || complaint(&ran.error).is_none())
}

/// A script that is stopped says so, also while it is silencing a command. Before that it calls
/// `stopped`, where it can put back what it has changed so far.
fn service(script: &str) -> String {
    const END: &str = "HALDIR_DASHBOARD_SCRIPT";
    format!(
        "systemd-run --quiet --collect --wait --pipe --no-ask-password sh <<'{END}'\n\
         {{\nexec </dev/null 8>&2\n\
         stopped() {{ :; }}\n\
         trap 'trap \"\" TERM INT; echo \"error: it was stopped on the node\" >&8; stopped; exit 143' TERM INT\n\
         {script}\nexit\n}}\n{END}"
    )
}

/// Only one at a time. Readers wait for who changes something. Only root can open the file: whoever
/// can read it can hold it.
pub(super) fn lock(how: &str, patience: u32, or: &str) -> String {
    format!(
        "k=/run/haldir-dashboard-kernel.lock\n(umask 077; : >> $k) && chmod 600 $k && exec 9>$k && flock {how} -w {patience} 9 || {or}\n"
    )
}

fn state(user: &str, reads: &str) -> String {
    format!(
        r#"{LIMITED}[ "$(id -u)" = 0 ] || {{ echo root=no; exit 0; }}
{lock}{SETTING}{OURS}systemctl show tetragon -p LoadState -p ActiveState
echo "came=$(came)"
echo "starts=$(systemctl is-enabled tetragon 2>/dev/null)"
systemctl -q is-active tetragon || lives || ! pinned || echo pinned=yes
d=$(setting tracing-policy-dir $e/tetragon.tp.d)
echo "dir=$d"
p=$d/{FILE}
[ ! -f "$p" ] || echo "ours=$(($(date +%s) - $(stat -c %Y "$p")))"
echo "sum=$(cksum 2>/dev/null < "$p")"
[ "$(setting persist-grpc-policies false)" != true ] || echo persists=yes
for f in "$d"/*; do [ "$f" = "$p" ] || [ ! -f "$f" ] || echo "other=$(basename "$f")"; done
command -v tetra >/dev/null || {{ echo tetra=no; exit 0; }}
l=$(setting export-filename)
if [ -n "$l" ]; then
  echo "log=$l"
  u={user} s=$(readlink -f "$(dirname "$l")")
  [ ! -L "$l" ] || echo link=yes
  l=$s/$(basename "$l")
  echo "real=$l"
  r={reads}
  [ -z "$r" ] || [ "$(readlink -f "$r")" != "$(readlink -f "$l")" ] || echo heard=yes
  [ ! "$(dirname "$r")" -ef "$s" ] || [ "$(basename "$r")" != "$(basename "$l")" ] || echo heard=yes
  if [ "$(id -u "$u")" = 0 ]; then echo open=yes
  elif runuser -u "$u" -- test -r "$l" 2>/dev/null && lasts; then echo open=yes; fi
  case $s in */tetragon) echo own=yes;; esac
  ! runuser -u "$u" -- test -r "$l" 2>/dev/null || echo now=yes
  [ -z "$(flag export-file-perm)" ] || echo fixed=yes
  for g in $(stat -L -c %G "$s" "$l"); do [ "$g" = root ] || [ "$g" = "$(id -gn "$u")" ] || echo "group=$g"; done
fi
files() {{ for f in "$d"/* "$d"/.[!.]* "$(setting tracing-policy)"; do [ "$f" = "$p" ] || [ ! -f "$f" ] || echo "$f"; done; }}
has() {{ files | while IFS= read -r f; do ! sed 's/^ *#.*//' "$f" 2>/dev/null | grep -qE "(^|[ {{,\"'])name[\"']?: *[\"']?$1[\"']? *([,}}#].*)?\$" || echo "$f"; done; }}
for n in {REPORTS} {STOPS}; do has $n | sed 's/^/theirs=/'; done
list=$(limited 15 tetra tracingpolicy list 2>/dev/null) || {{ echo list=no; exit 0; }}
printf '%s\n' "$list" | awk 'NR > 1 {{ print $2, / enabled / ? "on" : "off" }}' | while read -r n on; do
  echo "policy=$n $on"
  case $n in {REPORTS}|{STOPS}) ;; *)
    if [ -z "$(has "$n")" ]; then echo "byhand=$n"; elif [ $on = off ]; then echo "off=$n"; fi;;
  esac
done
exit 0"#,
        lock = lock("-s", 8, &format!("exit {BUSY}")),
        user = quote(user),
        reads = quote(reads),
    )
}

fn read(said: &str) -> Tetragon {
    let all = |key: &str| -> Vec<&str> {
        let found = said.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('='));
        found.map(str::trim).filter(|v| !v.is_empty()).collect()
    };
    let one = |key: &str| all(key).first().copied();
    let names = |key: &str| all(key).iter().map(|n| clean(n, 64)).collect::<Vec<_>>();
    let policies = all("policy");
    let mode = [(STOPS, Watch::Stop), (REPORTS, Watch::Report)]
        .into_iter()
        .find_map(|(name, watch)| policies.contains(&&*format!("{name} on")).then_some(watch));
    let stray =
        [STOPS, REPORTS].into_iter().find(|name| policies.iter().any(|p| p.split(' ').next() == Some(name)));
    let file = one("ours").is_some();
    let half = one("came") == Some("half");
    let stuck = one("pinned").is_some();
    let problem = if one("root") == Some("no") {
        Some("Policies for the kernel need root, or a login that may use sudo without a password.".into())
    } else if one("LoadState") == Some("masked") {
        Some(
            "The service `tetragon` is blocked on this server. `systemctl unmask tetragon` allows it again."
                .into(),
        )
    } else if half {
        Some(
            "Only a part of Tetragon is here: its installation or its removal was interrupted. Do it again, in \
             Config under Kernel."
                .into(),
        )
    } else if one("LoadState") != Some("loaded") {
        Some(
            "Tetragon, the program that watches the kernel, is not on this server. Install it first, in Config \
             under Kernel."
                .into(),
        )
    } else if one("ActiveState") != Some("active") {
        Some(if one("starts") == Some("disabled") {
            "Tetragon is switched off. `systemctl enable --now tetragon` on the node starts it.".into()
        } else {
            "Tetragon does not run. `journalctl -u tetragon` on the node says why.".into()
        })
    } else if one("tetra") == Some("no") {
        Some("The command `tetra`, which comes with Tetragon, is not there.".into())
    } else if one("list") == Some("no") {
        Some("Tetragon runs, but does not answer. `journalctl -u tetragon` on the node can say why.".into())
    } else if let Some(path) = one("theirs") {
        Some(format!("A policy of Haldir is already in {}. Take that file away first.", clean(path, 200)))
    } else {
        stray.filter(|_| !file).map(|name| {
            format!(
                "The policy {name} is already loaded, but not from here. Take it away with \
                 `tetra tracingpolicy delete`, or start Tetragon again."
            )
        })
    };
    let path = clean(one("log").unwrap_or_default(), 300);
    let open = one("open").is_some();
    let closed = if path.is_empty() {
        Some("Tetragon does not write a log, so Haldir cannot hear it. Set its `export-filename`.".to_owned())
    } else if open {
        None
    } else if one("now").is_some() && (one("link").is_some() || one("group").is_some()) {
        Some(format!(
            "Haldir can read {path} now, but not the next file Tetragon makes. Set `export-file-perm` of Tetragon to \
             640 and start it again."
        ))
    } else if one("link").is_some() {
        Some(format!(
            "Haldir may not read {path}, which is a link. Let the user of Haldir read the file it leads to."
        ))
    } else if let Some(group) = one("group") {
        let group = clean(group, 64);
        Some(format!(
            "Haldir may not read {path}, and others can through the group `{group}`. Add the user of Haldir to that \
             group, set `export-file-perm` of Tetragon to 640, and start both again."
        ))
    } else if one("own").is_none() {
        Some(format!(
            "Haldir may not read {path}, and other programs may use that directory too. Give the log of Tetragon a \
             directory of its own, called `tetragon`."
        ))
    } else if one("fixed").is_some() {
        Some(
            "Tetragon is started with an `--export-file-perm` that closes its log to Haldir. Take it out of the \
             service, or set it to 640."
                .into(),
        )
    } else {
        None
    };
    Tetragon {
        mode: mode.filter(|_| file),
        file,
        missing: half || one("LoadState") == Some("not-found"),
        ours: half || one("came") == Some("whole"),
        changed: one("came") == Some("changed"),
        half,
        stuck,
        others: names("other"),
        age: one("ours").and_then(|v| v.parse().ok()),
        problem,
        log: Log {
            path,
            real: one("real").unwrap_or_default().to_owned(),
            open,
            closed,
            heard: one("heard").is_some(),
        },
        by_hand: names("byhand"),
        off: names("off"),
        persists: one("persists").is_some(),
        dir: one("dir").unwrap_or_default().to_owned(),
        sum: one("sum").unwrap_or_default().to_owned(),
    }
}

const POLICY: &str = r#"policy() { limited 30 tetra tracingpolicy "$@"; }
is() { policy list 2>/dev/null | awk -v n="$1" -v on="$2" '$2 == n && (!on || / enabled /) { f = 1 } END { exit !f }'; }
"#;

/// `$w` is a private directory beside the one of the policies: Tetragon reads every file in that
/// one, and a rename works on a full disk too.
fn common(load: &Load) -> String {
    format!(
        r#"umask 022
trap '' HUP PIPE
{LIMITED}fail() {{ echo "error: $1" >&2; exit 1; }}
{lock}{SETTING}[ -z "$late" ] || [ ! -e "$late" ] || fail 'this came too late'
find /run -maxdepth 1 -name 'haldir-dashboard-not-*' -mmin +60 -exec rm -f {{}} + 2>/dev/null
d={dir}
p=$d/{FILE}
mkdir -p "$d" || fail 'the policy cannot be written'
rm -rf "$(dirname "$d")"/.haldir-dashboard.??????
w=$(mktemp -d "$(dirname "$d")/.haldir-dashboard.XXXXXX") || fail 'the policy cannot be written'
trap 'rm -rf "$w"' EXIT
{POLICY}forget() {{ {{ policy delete --domain static "$1"; policy delete "$1"; }} >/dev/null 2>&1; }}
unload() {{ for n in {REPORTS} {STOPS}; do ! is $n 0 || forget $n; done; }}
answers() {{ policy list >/dev/null 2>&1; }}
"#,
        lock = lock("", 20, "fail 'someone else is changing this node'"),
        dir = quote(&load.dir),
    )
}

/// Makes a policy that only looks for one program, starts that program, and waits until the log of
/// Tetragon tells of it.
fn show(load: &Load) -> String {
    let wait = load.log.as_ref().map_or(String::new(), |log| {
        format!(
            r#"  k=0
  until tail -c 4000000 {log} 2>/dev/null | grep '"policy_name": *"haldir-dashboard-probe"' | grep -qF "$w/"; do
    k=$((k + 1)); [ $k -lt 20 ] || return 1
    sleep 0.3; "$w/haldir-dashboard-probe" >/dev/null 2>&1
  done
"#,
            log = quote(log)
        )
    });
    format!(
        r#"show() {{
  printf '#!/bin/sh\n' > "$w/haldir-dashboard-probe" && chmod 755 "$w/haldir-dashboard-probe" || return 1
  cat > "$w/probe" <<'POLICY'
apiVersion: cilium.io/v1alpha1
kind: TracingPolicy
metadata:
  name: "haldir-dashboard-probe"
spec:
  kprobes:
    - call: "security_bprm_check"
      syscall: false
      args:
        - index: 0
          type: "linux_binprm"
      selectors:
        - matchArgs:
            - index: 0
              operator: "Postfix"
              values:
                - "/haldir-dashboard-probe"
POLICY
  forget haldir-dashboard-probe
  policy add "$w/probe" >/dev/null 2>&1 || return 1
  "$w/haldir-dashboard-probe" >/dev/null 2>&1
{wait}}}
"#
    )
}

/// Everything that can be known before anything changes.
fn try_out(load: &Load) -> String {
    format!(
        r#"{common}{show}answers || fail 'Tetragon does not answer'
{write}sed 's/^  name: .*/  name: "haldir-dashboard-try"/; s/action: Sigkill/action: Post/' "$w/new" > "$w/try"
forget haldir-dashboard-try
why=$(policy add "$w/try" 2>&1); c=$?
forget haldir-dashboard-try
[ $c = 0 ] || fail "Tetragon refused the policy. It may be too old for this kernel or for Haldir: ${{why#Error: }}"
show; c=$?
forget haldir-dashboard-probe
[ $c = 0 ] || fail 'what a policy reports does not arrive in the log of Tetragon. Look at its `export-allowlist` and `export-denylist`'
"#,
        common = common(load),
        show = show(load),
        write = write(load),
    )
}

fn show_up(load: &Load) -> String {
    format!("{}{}show; c=$?\nforget haldir-dashboard-probe\nexit $c", common(load), show(load))
}

fn write(load: &Load) -> String {
    let text = quote(load.text.trim_end());
    format!(
        "printf '%s\\n' {text} > \"$w/new\" && printf '%s\\n' {text} | cmp -s - \"$w/new\" || fail 'the disk is full'\n"
    )
}

/// Its own words, so that no policy is made or deleted. A Tetragon that does not answer is no no.
fn asking(load: &Load, what: &str) -> String {
    format!(
        "{LIMITED}{lock}{SETTING}{OURS}p={dir}/{FILE}\n\
         listed() {{ list=$(limited 15 tetra tracingpolicy list 2>/dev/null) || exit {BUSY}; }}\n\
         is() {{ printf '%s\\n' \"$list\" | awk -v n=\"$1\" '$2 == n && / enabled / {{ f = 1 }} END {{ exit !f }}'; }}\n\
         {{ {what}; }} || {{ (: > \"$late\") 2>/dev/null || exit {BUSY}; exit {NO}; }}",
        lock = lock("-s", 10, &format!("exit {BUSY}")),
        dir = quote(&load.dir),
    )
}

/// Whether the change was made, for who lost the connection.
fn is_so(load: &Load) -> String {
    if load.watch == Watch::Off {
        let gone = format!("listed; ! is {REPORTS} && ! is {STOPS}");
        // Without Tetragon there is no list, and no policy either.
        let gone = format!("if systemctl -q is-active tetragon; then {gone}; else ! pinned; fi");
        return asking(load, &format!("[ ! -f \"$p\" ] && {{ {gone}; }}"));
    }
    let text = quote(load.text.trim_end());
    asking(load, &format!("printf '%s\\n' {text} | cmp -s - \"$p\" && listed && is {}", load.watch.policy()))
}

fn is_open(load: &Load, user: &str) -> String {
    asking(load, &format!("runuser -u {} -- test -r {} && lasts", quote(user), quote(log(load))))
}

fn log(load: &Load) -> &str {
    load.log.as_deref().unwrap_or_default()
}

/// Starts Tetragon again and waits until it answers, with a policy if one is named.
pub(super) const START: &str = r#"start() {
  since=$(date +%s)
  systemctl reset-failed tetragon 2>/dev/null
  if systemctl restart tetragon; then
    n=0
    until answers && { [ -z "$1" ] || is "$1" 1; }; do
      n=$((n + 1)); [ $n -lt 40 ] || break
      case $(systemctl show tetragon -p SubState) in *auto-restart*|*failed*) n=99; break;; esac
      sleep 1
    done
    [ $n -ge 40 ] || return 0
    if [ $n = 40 ] && ! answers; then why='Tetragon runs, but does not answer'; return 1; fi
  fi
  why=$(journalctl -u tetragon --since "@$since" -n 50 -o cat --no-pager 2>/dev/null | sed -n 's/.*level=error .* error="\(.*\)"$/\1/p' | tail -n 1 | tr -d '\\"' | cut -c 1-300)
  why="Tetragon did not start again. ${why:-Its log does not say why}"
  return 1
}
"#;
/// Puts back how the log was. It needs `was`, `had` and `perm`.
const SHUT: &str = r#"shut() {
  if [ -n "$perm" ]; then printf %s "$perm" > $c; else rm -f $c; fi
  chown "${was#* }" "$s"; chmod g-s "$s"; chmod "${was%% *}" "$s"
  chown "${had#* }" "$l"; chmod "${had%% *}" "$l"
  first=$why
  start '' || fail "$first. Tetragon does not start any more, also without the change: $why"
}
"#;

fn the_log(load: &Load) -> String {
    format!(
        "{}{START}{SHUT}l={}\ns=$(dirname \"$l\") c=$e/tetragon.conf.d/export-file-perm\n",
        common(load),
        quote(log(load))
    )
}

/// Lets Haldir read the log. Tetragon reads the permissions of new files only when it starts.
fn open(load: &Load, user: &str) -> String {
    format!(
        r#"{the_log}u={user}
heard() {{ settings; lasts && runuser -u "$u" -- test -r "$l"; }}
! heard || exit 0
answers || fail 'Tetragon does not answer. Nothing was changed'
why='The log of Tetragon cannot be opened to Haldir'
g=$(id -gn "$u") && was=$(stat -c '%a %u:%g' "$s") && had=$(stat -c '%a %u:%g' "$l") && perm=$(cat $c 2>/dev/null || :) ||
  fail "$why. Nothing was changed"
stopped() {{ why='It was stopped on the node'; shut; }}
if mkdir -p "$(dirname $c)" && printf 640 > $c && chgrp "$g" "$s" "$l" && chmod g+rxs "$s" && chmod g+r "$l" && start ''; then
  if heard; then printf "was='%s'\nhad='%s'\nperm='%s'\n" "$was" "$had" "$perm"; exit 0; fi
  why='Haldir cannot read the log of Tetragon, also when its group may'
fi
shut
fail "$why. Tetragon is back as it was""#,
        the_log = the_log(load),
        user = quote(user),
    )
}

fn close(load: &Load, before: &str) -> String {
    let known = |line: &&str| {
        let value = line.split_once('=').map_or("", |(_, v)| v.trim_matches('\''));
        !line.is_empty() && value.chars().all(|c| c.is_ascii_digit() || " :".contains(c))
    };
    let before: Vec<&str> = before.lines().filter(known).collect();
    format!(
        "{}was= had= perm= why='The log could not be closed'\n{}\n[ -n \"$was\" ] && [ -n \"$had\" ] || exit 1\n\
         # Someone else loaded a policy in the meantime, and needs it.\n\
         [ \"$(cksum 2>/dev/null < \"$p\")\" = {} ] || exit 1\nshut\nexit 0",
        the_log(load),
        before.join("\n"),
        quote(&load.sum)
    )
}

fn put(load: &Load, user: &str) -> String {
    let heard = load.log.as_ref().map_or(String::new(), |log| {
        format!(
            "runuser -u {} -- test -r {} || fail 'the log of Tetragon was closed to Haldir in the meantime'\n",
            quote(user),
            quote(log)
        )
    });
    let name = load.watch.policy();
    let change = "mv -f \"$w/new\" \"$p\" || fail 'the policy cannot be written'\nunload\n";
    let take = if load.restart {
        format!(
            "{START}stopped() {{ back; start ''; }}\n{change}if start {name}; then exit 0; fi\nback\nfirst=$why\nstart '' || fail \"$first. It does not start \
             without the policy either: $why\"\nfail \"$first. Tetragon is back as it was\""
        )
    } else {
        // Without a new start, so that policies loaded by hand stay.
        format!(
            r#"stopped() {{ back; unload; [ ! -f "$p" ] || policy add "$p" >/dev/null 2>&1; }}
{change}if why=$(policy add "$p" 2>&1) && is {name} 1; then exit 0; fi
back
unload
then="What was there before is back"
[ ! -f "$p" ] || policy add "$p" >/dev/null 2>&1 || then="It did not take back the one from before either, so nothing is loaded until it starts again"
fail "Tetragon refused the policy: ${{why:-it does not show it}}. $then""#
        )
    };
    format!(
        r#"{common}answers || fail 'Tetragon does not answer. No policy was loaded'
[ "$(cksum 2>/dev/null < "$p")" = {sum} ] || fail 'someone changed the policy in the meantime. Theirs stays'
{heard}{write}[ ! -f "$p" ] || ln "$p" "$w/old" || fail 'the present policy cannot be kept, so it was not replaced'
! cmp -s "$w/old" "$w/new" || touch -r "$w/old" "$w/new"
was=
[ ! -f "$w/old" ] || was=1
back() {{ if [ -z "$was" ]; then rm -f "$p"; elif [ -f "$w/old" ]; then mv -f "$w/old" "$p"; fi; }}
{take}"#,
        common = common(load),
        sum = quote(&load.sum),
        write = write(load),
    )
}

/// Only an order that was killed leaves its directory. What it kept there goes back, and a policy
/// that it had just written goes: it would work when Tetragon starts again.
/// The one from before may be out of the kernel already: then it is loaded again.
fn recover(load: &Load) -> String {
    let first = if load.sum.is_empty() {
        format!("! printf '%s\\n' {} | cmp -s - \"$p\" || rm -f \"$p\"", quote(load.text.trim_end()))
    } else {
        ":".to_owned()
    };
    format!(
        r#"{LIMITED}{POLICY}{lock}d={dir}
p=$d/{FILE}
again() {{ is {REPORTS} 0 || is {STOPS} 0 || policy add "$p" >/dev/null 2>&1; }}
for w in "$(dirname "$d")"/.haldir-dashboard.??????; do
  [ -d "$w" ] || continue
  if [ "$w/old" -ef "$p" ]; then :; elif [ -f "$w/old" ]; then mv -f "$w/old" "$p" && again; elif [ ! -f "$w/new" ]; then {first}; fi || exit 1
  rm -rf "$w"
done
exit 0"#,
        lock = lock("", 20, "exit 1"),
        dir = quote(&load.dir),
    )
}

/// The file goes last: as long as it is there, what was interrupted can be done again.
fn take_away(load: &Load) -> String {
    format!(
        r#"{common}{OURS}runs=
if systemctl -q is-active tetragon; then runs=1; answers || fail 'Tetragon runs, but does not answer'; fi
[ "$(cksum 2>/dev/null < "$p")" = {sum} ] || fail 'someone changed the policy in the meantime'
if [ -z "$runs" ]; then
  # Here the file goes first: a Tetragon that starts again by itself would load it.
  stopped() {{ [ ! -f "$w/old" ] || mv -f "$w/old" "$p"; }}
  [ ! -f "$p" ] || mv -f "$p" "$w/old" || fail 'the policy cannot be deleted'
  if unpin; then
    # Nothing of its directories stays when Tetragon is not there.
    [ "$(systemctl show tetragon -p LoadState)" != LoadState=not-found ] || {{ rm -rf "$w"; rmdir "$d" "$(dirname "$d")" 2>/dev/null; }}
    exit 0
  fi
  stopped
  ! lives || fail 'another Tetragon runs on this server, beside the service `tetragon`, and may still hold the policy'
  fail 'what Tetragon left in the kernel cannot be taken away'
fi
unload
if answers && ! is {REPORTS} 0 && ! is {STOPS} 0; then
  rm -f "$p" && exit 0
  fail 'the policy is not loaded any more, but its file cannot be deleted'
fi
fail 'Tetragon does not let go of the policy'"#,
        common = common(load),
        sum = quote(&load.sum),
    )
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::source::tetragon::tests::Server;

    const FINE: &str = "LoadState=loaded\nActiveState=active\ndir=/etc/tetragon/tetragon.tp.d\n\
                        log=/var/log/tetragon/tetragon.log\nown=yes\n";

    fn with(more: &str) -> Tetragon {
        read(&format!("{FINE}{more}"))
    }

    #[test]
    fn the_state_of_tetragon_is_understood() {
        let bare = with("sum=");
        assert_eq!((bare.mode, bare.file, bare.problem, bare.log.closed), (None, false, None, None));
        assert!(!bare.log.open);
        let on = with("policy=haldir-anti-rce on\npolicy=mine on\nbyhand=mine\nours=17\nopen=yes\nsum=1 2");
        assert_eq!((on.mode, on.age, on.log.open), (Some(Watch::Report), Some(17), true));
        assert_eq!((on.by_hand, &*on.sum), (vec!["mine".to_owned()], "1 2"));
        assert_eq!(with("policy=haldir-anti-rce-enforce on\nours=1").mode, Some(Watch::Stop));
        let off = with("policy=haldir-anti-rce off\nours=1");
        assert_eq!((off.mode, off.problem), (None, None), "switched off by hand, it can be loaded again");
    }

    #[test]
    fn a_tetragon_from_here_is_recognized() {
        let of = |came: &str, state: &str| {
            let now = read(&format!("LoadState=loaded\nActiveState={state}\n{came}"));
            (now.ours, now.half, now.missing, now.changed)
        };
        assert_eq!(of("came=whole", "active"), (true, false, false, false));
        assert_eq!(of("came=whole", "failed"), (true, false, false, false), "its log says why");
        assert_eq!(of("came=half", "inactive"), (true, true, true, false), "interrupted halfway");
        assert_eq!(of("came=changed", "active"), (false, false, false, true), "updated by hand");
        assert_eq!(of("", "active"), (false, false, false, false), "somebody else's");
        assert_eq!(with("other=mine.yaml").others, ["mine.yaml"]);
    }

    #[test]
    fn what_stands_in_the_way_is_said() {
        let why = |said: &str| read(said).problem.unwrap_or_default();
        assert!(why("root=no").contains("root"));
        assert!(why("LoadState=not-found\nActiveState=inactive").contains("Install it first"));
        assert!(why("LoadState=loaded\nActiveState=failed").contains("does not run"));
        assert!(why("LoadState=masked\nActiveState=inactive").contains("unmask"));
        assert!(!read("LoadState=masked\nActiveState=inactive").missing, "it cannot be installed then");
        let off = "LoadState=loaded\nActiveState=inactive\nstarts=disabled";
        assert!(why(off).contains("switched off"));
        assert!(!read(off).stuck && read(&format!("{off}\npinned=yes")).stuck);
        assert!(why("LoadState=loaded\nActiveState=active\ncame=half").contains("interrupted"));
        assert!(why(&format!("{FINE}list=no")).contains("does not answer"));
        assert!(why(&format!("{FINE}theirs=/etc/tetragon/tetragon.tp.d/a.yaml")).contains("a.yaml"));
        assert!(why(&format!("{FINE}policy=haldir-anti-rce off")).contains("haldir-anti-rce is already"));
        let closed = |said: &str| read(said).log.closed.unwrap_or_default();
        assert!(closed(&FINE.replace("own=yes", "")).contains("directory of its own"));
        assert!(closed(&FINE.replace("/var/log/tetragon/tetragon.log", "")).contains("does not write a log"));
        assert!(closed(&format!("{FINE}group=adm")).contains("`adm`"));
        assert!(closed(&format!("{FINE}link=yes")).contains("a link"));
        assert!(closed(&format!("{FINE}link=yes\nnow=yes")).contains("not the next file"));
        assert!(closed(&format!("{FINE}fixed=yes")).contains("--export-file-perm"));
        assert_eq!(closed(&format!("{FINE}group=adm\nopen=yes")), "");
    }

    #[test]
    fn the_scripts_are_valid() {
        let load = |watch, heard| with("persists=yes").load(watch, "a: 'b'\nname: \"$(x)\"".into(), heard);
        let mut scripts = vec![state("it's", "/a b/'c")];
        for (watch, heard) in [(Watch::Report, true), (Watch::Stop, false), (Watch::Off, false)] {
            let load = load(watch, heard);
            scripts.extend([
                try_out(&load),
                put(&load, "haldir"),
                take_away(&load),
                is_so(&load),
                show_up(&load),
            ]);
            scripts.extend([
                open(&load, "haldir"),
                is_open(&load, "haldir"),
                close(&load, "was='750 0:0'\nhad='$(x)'"),
            ]);
        }
        for script in scripts {
            let ran = Command::new("sh").args(["-n", "-c", &script]).output().unwrap();
            assert!(ran.status.success(), "{}\n{script}", String::from_utf8_lossy(&ran.stderr));
        }
    }

    /// After a lost connection only a clear no may undo things, and then the order must not work any
    /// more when it arrives after all.
    #[test]
    fn only_a_clear_no_ends_a_change() {
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("haldir-kernel-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let at = dir.to_str().unwrap();
        let tetra = format!(
            "[ ! -e {at}/deaf ] || exit 1; echo 'ID NAME STATE'; cat {at}/loaded 2>/dev/null; exit 0"
        );
        let programs = [("flock", ":"), ("tetra", &*tetra), ("systemctl", ":"), ("journalctl", ":")];
        for (program, text) in programs {
            fs::write(dir.join(program), format!("#!/bin/sh\n{text}\n")).unwrap();
            fs::set_permissions(dir.join(program), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut load = with("").load(Watch::Report, "name: a".into(), false);
        load.dir = at.to_owned();
        let sh = |script: &str| {
            let script = format!("late={at}/late\n{}", script.replace("/run", at));
            let path = format!("{at}:{}", std::env::var("PATH").unwrap());
            Command::new("sh").args(["-c", &script]).env("PATH", path).output().unwrap()
        };
        let code = |script: &str| sh(script).status.code().unwrap();

        fs::write(dir.join(FILE), "name: a\n").unwrap();
        fs::write(dir.join("loaded"), format!("1 {REPORTS} enabled 0\n")).unwrap();
        assert_eq!(code(&is_so(&load)), 0);
        fs::write(dir.join("deaf"), "").unwrap();
        assert_eq!(code(&is_so(&load)), BUSY, "a list that cannot be read is no answer");
        assert!(!dir.join("late").exists());
        fs::remove_file(dir.join("deaf")).unwrap();
        fs::write(dir.join("loaded"), "").unwrap();
        assert_eq!(code(&is_so(&load)), NO);
        let ran = sh(&put(&load, "haldir"));
        assert!(!ran.status.success() && String::from_utf8_lossy(&ran.stderr).contains("came too late"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_order_that_was_killed_did_not_say_why() {
        let of = |code: i32, error: &str| was_ended(&Ran { code, text: String::new(), error: error.into() });
        assert!(of(1, "") && of(9, "") && of(2, "Killed\n"));
        assert!(of(STOPPED, "error: it was stopped on the node\n"));
        assert!(!of(1, "error: the disk is full\n") && !of(0, ""));
    }

    #[test]
    fn what_is_read_is_read_under_the_lock() {
        let script = state("haldir", "");
        assert!(script.find("flock").unwrap() < script.find("systemctl show").unwrap());
        assert!(script.contains("lives || ! pinned || echo pinned=yes"));
    }

    /// Tetragon died, and what it loaded goes on ending programs.
    #[test]
    fn a_policy_is_gone_only_when_the_kernel_has_let_go_of_it() {
        let server = Server::new("gone");
        server.write("sys/fs/bpf/tetragon/policy", "");
        let load = with("").load(Watch::Off, String::new(), false);
        assert!(server.run(&is_so(&load)).is_some());
        server.runs("0", "/usr/bin/tetragon");
        assert!(server.run(&take_away(&load)).unwrap().contains("another Tetragon"));
        assert!(server.0.join("sys/fs/bpf/tetragon/policy").exists(), "it may be in use");
        server.runs("65534", "/tmp/tetragon");
        assert_eq!(server.run(&take_away(&load)), None, "anybody can call a program so");
        assert!(!server.0.join("sys/fs/bpf/tetragon").exists());
        assert_eq!(server.run(&is_so(&load)), None);
        let lock = std::fs::metadata(server.0.join("run/haldir-dashboard-kernel.lock")).unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&lock.permissions()) & 0o777, 0o600);
    }

    /// Somebody stops the order on the node just when the new policy is loaded.
    #[test]
    fn a_change_that_is_stopped_halfway_is_put_back() {
        let server = Server::new("stopped");
        let at = server.0.display();
        server.program("systemd-run", "while [ \"$1\" != sh ]; do shift; done; exec \"$@\"");
        server.program("tetra", &format!(
            "cd {at}; case $2 in\n\
             list) echo 'ID NAME STATE'; cat loaded;;\n\
             add) sed -n 's/^  name: \\(.*\\)/1 \\1 enabled 0/p' \"$3\" >> loaded; [ \"$(cat stop 2>/dev/null)\" != add ] || {{ rm stop; kill -TERM $MAIN; sleep 0.3; }};;\n\
             delete) for n in \"$@\"; do :; done; grep -v \" $n \" loaded > left; mv left loaded; [ \"$(cat stop 2>/dev/null)\" != delete ] || {{ rm stop; kill -TERM $MAIN; sleep 0.3; }};;\n\
             esac; exit 0"
        ));
        let old = format!("metadata:\n  name: {STOPS}\n");
        let file = format!("etc/tetragon/tetragon.tp.d/{FILE}");
        server.write(&file, &old);
        server.write("loaded", &format!("1 {STOPS} enabled 0\n"));
        server.write("active", "");
        server.write("stop", "add");
        let sum =
            Command::new("sh").args(["-c", "cksum < \"$0\""]).arg(server.0.join(&file)).output().unwrap();
        let mut load = with("").load(Watch::Report, format!("metadata:\n  name: {REPORTS}"), false);
        load.sum = String::from_utf8(sum.stdout).unwrap().trim().to_owned();
        let order = service(&format!("export MAIN=$$\n{}", put(&load, "haldir")));
        let read = |file: &str| std::fs::read_to_string(server.0.join(file)).unwrap();
        assert!(server.run(&order).unwrap().contains("it was stopped on the node"));
        assert_eq!((read(&file), read("loaded")), (old.clone(), format!("1 {STOPS} enabled 0\n")));

        // Or killed: then nobody was there to put it back.
        for loaded in [format!("1 {STOPS} enabled 0\n"), String::new()] {
            server.write("etc/tetragon/.haldir-dashboard.abcdef/old", &old);
            server.write(&file, "new");
            server.write("loaded", &loaded);
            assert_eq!(server.run(&recover(&load)), None);
            assert_eq!((read(&file), read("loaded")), (old.clone(), format!("1 {STOPS} enabled 0\n")));
        }
        assert!(!server.0.join("etc/tetragon/.haldir-dashboard.abcdef").exists());

        assert_eq!(server.run(&order), None);
        assert!(read(&file).contains(REPORTS) && !read("loaded").contains(STOPS));
        load.sum = String::new();
        assert_eq!(server.run(&recover(&load)), None);
        assert!(server.0.join(&file).exists(), "that order ended by itself");
        std::fs::create_dir(server.0.join("etc/tetragon/.haldir-dashboard.abcdef")).unwrap();
        assert_eq!(server.run(&recover(&load)), None);
        assert!(!server.0.join(&file).exists(), "there was none before");
        server.write(&file, &old);

        // The same while it is taken away: it can be done again.
        server.write("stop", "delete");
        let sum =
            Command::new("sh").args(["-c", "cksum < \"$0\""]).arg(server.0.join(&file)).output().unwrap();
        let mut load = with("").load(Watch::Off, String::new(), false);
        load.sum = String::from_utf8(sum.stdout).unwrap().trim().to_owned();
        let order = service(&format!("export MAIN=$$\n{}", take_away(&load)));
        assert!(server.run(&order).unwrap().contains("it was stopped on the node"));
        assert!(server.0.join(&file).exists() && server.run(&is_so(&load)).is_some());
        assert_eq!(server.run(&order), None);
        assert!(!server.0.join(&file).exists() && server.run(&is_so(&load)).is_none());
    }

    /// Ended after it kept the present policy and before it replaced it. GNU `mv` refuses to put a file
    /// in the place of its own link; the one of macOS does not.
    #[test]
    fn a_policy_that_was_not_replaced_yet_needs_no_way_back() {
        let server = Server::new("same");
        let gnu = "[ ! \"$2\" -ef \"$3\" ] || { echo \"mv: they are the same file\" >&2; exit 1; }";
        server.program("mv", &format!("{gnu}; exec /bin/mv \"$@\""));
        let file = format!("etc/tetragon/tetragon.tp.d/{FILE}");
        server.write(&file, "old");
        server.write("etc/tetragon/.haldir-dashboard.abcdef/new", "new");
        let kept = server.0.join("etc/tetragon/.haldir-dashboard.abcdef/old");
        std::fs::hard_link(server.0.join(&file), &kept).unwrap();
        let mut load = with("").load(Watch::Report, "new".into(), false);
        load.sum = "1 2".into();
        assert_eq!(server.run(&recover(&load)), None);
        assert_eq!(std::fs::read_to_string(server.0.join(&file)).unwrap(), "old");
        assert!(!server.0.join("etc/tetragon/.haldir-dashboard.abcdef").exists());
    }

    #[test]
    fn the_settings_of_tetragon_are_read_as_it_says_them() {
        let said = "level=info msg=\\\"config settings\\\" config=\\\"map[bpf-dir:tetragon export-file-perm:640 \
                    export-filename:/a/b.log persist-grpc-policies:false tracing-policy: tracing-policy-dir:/p v:0]\\\"";
        let script = format!(
            "{}all=\"{said}\"\nsetting tracing-policy-dir x; setting tracing-policy none; setting export-filename x; lasts && echo lasts",
            SETTING.trim_end().trim_end_matches("settings")
        );
        let ran = Command::new("sh").args(["-c", &script]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "/p\nnone\n/a/b.log\nlasts\n");
    }

    #[test]
    fn the_programs_of_a_policy_are_named() {
        let policy = "spec:\n  kprobes:\n    - call: \"a\"\n      selectors:\n        - matchBinaries:\n            - operator: \"In\"\n              values:\n                - \"/usr/sbin/nginx\"\n                - \"/usr/sbin/php-fpm8.4\"\n          matchArgs:\n            - values:\n                - \"/tmp/\"\n";
        assert_eq!(programs(policy), ["nginx", "php-fpm8.4"]);
        assert!(programs("spec: {}").is_empty());
        let more = format!("{policy}{}", policy.replace("/usr/sbin/nginx", "/usr/bin/python3.13"));
        assert_eq!(programs(&more), ["nginx", "php-fpm8.4", "python3.13"]);
        let shared = ["python3.13", "python", "node", "ruby3.1", "java", "beam.smp"];
        assert!(shared.iter().all(|p| runs_anything(p)));
        assert!(["nginx", "php-fpm8.4", "gunicorn", "apache2"].iter().all(|p| !runs_anything(p)));
    }
}
