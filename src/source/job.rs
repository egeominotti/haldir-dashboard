//! Changes that a node carries through by itself. Once one has started it needs neither the
//! connection nor the dashboard: when Haldir does not run with what is new, what was there before
//! comes back.

use std::time::Duration;

use tokio::time::{Instant, sleep};

use super::act::complaint;
use super::apply::Apply;
use super::remote::{Ready, Remote};
use super::shell::{LIMITED, quote};
use super::trouble::{AWAY, LOOK, Trouble};
use crate::model::now_ms;
use crate::session::random_hex;

pub(super) const CHANGED: i32 = 3;
pub(super) const REFUSED: i32 = 5;
/// Someone else is changing the file, or it took too long. Nothing was replaced.
pub(super) const BUSY: i32 = 6;
/// Seconds to wait for another change to end.
const PATIENCE: u32 = 25;
/// The same for a question, which has to be answered before the connection gives up on it.
const SHORT_PATIENCE: u32 = 10;
/// Seconds after which a script no longer starts its job. Shorter than the dashboard waits.
const DEADLINE: u32 = 20;
/// Older copies of the configuration are deleted: they can hold old secrets.
const BACKUPS: u32 = 20;

const GOES_ON: &str = "The node finishes by itself: if Haldir does not run with the change, it goes back";

/// How a job ended on the node.
#[derive(Debug)]
pub(super) enum End {
    Done,
    /// It did not work, and what was there before is running again.
    Back(String),
    /// It did not work, and Haldir does not run with what was there before either.
    Down(String),
    /// It did not work, and what was there before could not be put back.
    Stuck(String),
    /// What was there before is back, and nobody knows which of the two Haldir works with.
    Unsure(String),
    /// Nothing was touched.
    Untouched(String),
}

/// What a job left behind, besides how it ended.
pub(super) struct Report {
    pub end: End,
    /// Where the configuration from before is kept. After going back: what somebody else saved while
    /// Haldir tried the new one.
    pub backup: Option<String>,
}

pub(super) enum Work<'a> {
    Configure { old: &'a str, new: &'a str, how: Apply },
    Update(&'a str),
    Rollback(&'a str),
}

impl Remote {
    /// Runs a job to its end, through any lost connection.
    pub(super) async fn carry(&self, ready: &Ready, work: &Work<'_>) -> Result<Report, Trouble> {
        let id = random_hex().map_err(|_| "this computer cannot make random numbers")?;
        let limit = match work {
            Work::Configure { .. } => Duration::from_secs(150),
            Work::Update(_) | Work::Rollback(_) => Duration::from_secs(420),
        };
        let untouched = |why: &str| Report { end: End::Untouched(why.into()), backup: None };
        let mut started = false;
        let sent = now_ms();
        match self.manage(&launch(ready, work, &id), Duration::from_secs(60)).await {
            Ok(ran) => match ran.code {
                0 => started = true,
                CHANGED => return Ok(untouched("the configuration on the node changed in the meantime")),
                REFUSED => return Ok(untouched(&format!("Haldir refused it: {}", ran.reason()))),
                BUSY => {
                    let why = "someone else is changing this node, or it is too slow";
                    return Ok(untouched(why));
                }
                _ => {
                    return Ok(untouched(&format!(
                        "the node could not prepare the change: {}",
                        ran.reason()
                    )));
                }
            },
            // The node may have started it all the same, and says so when it is back.
            Err(Trouble::Lost(_)) => {}
            Err(why) => return Err(why),
        }
        let end = Instant::now() + limit;
        let mut unclear: Option<Instant> = None;
        while Instant::now() < end {
            let said = match self.look(&ask(ready, &id)).await {
                Ok(ran) if ran.ok() => ran.text,
                // Another dashboard has its turn, so nobody knows yet.
                Ok(ran) if ran.code == BUSY => continue,
                Err(Trouble::Lost(why)) => return Err(Trouble::Lost(format!("{why}. {GOES_ON}"))),
                // The job goes on, whatever one question ran into.
                other => {
                    if unclear.get_or_insert_with(Instant::now).elapsed() > AWAY {
                        let why = other.map_or_else(Trouble::text, |ran| ran.reason());
                        let text = format!("the node does not say how the change ended: {why}. {GOES_ON}");
                        return Err(Trouble::Lost(text));
                    }
                    sleep(LOOK).await;
                    continue;
                }
            };
            unclear = None;
            let mut parts = said.splitn(3, '\n');
            let state = parts.next().unwrap_or_default().trim();
            let (state, running) = state.split_once(' ').unwrap_or((state, ""));
            let backup = parts.next().map(str::trim).filter(|b| !b.is_empty()).map(str::to_owned);
            let log = parts.next().unwrap_or_default();
            let why = || complaint(log).unwrap_or_else(|| "its log does not say why".into());
            let end = match state {
                "done" => End::Done,
                "back" => End::Back(why()),
                "down" => End::Down(why()),
                "stuck" => End::Stuck(why()),
                "unsure" => End::Unsure(why()),
                "changed" => End::Untouched("the configuration on the node changed in the meantime".into()),
                "refused" => End::Untouched(why()),
                "nothing" if started || is_newer(running, now_ms().saturating_sub(sent)) => {
                    let why = "the node forgot how the change ended, as after a restart of the server";
                    return Err(Trouble::Lost(why.into()));
                }
                "gone" => {
                    let why = "the change was interrupted on the node, so nobody knows how far it came";
                    return Err(Trouble::Lost(why.into()));
                }
                "nothing" => End::Untouched("the connection was lost before the node got the change".into()),
                _ => {
                    sleep(LOOK).await;
                    continue;
                }
            };
            return Ok(Report { end, backup });
        }
        Err(Trouble::Lost("the node is still busy with it".into()))
    }
}

/// Whether the server started after the change was sent, which erases what a job said.
fn is_newer(running_secs: &str, sent_ms_ago: u64) -> bool {
    running_secs.parse::<u64>().is_ok_and(|secs| secs * 1000 < sent_ms_ago)
}

/// `haldir` as the user that runs it, from the shell that manages it.
fn as_service(ready: &Ready) -> String {
    let binary = quote(ready.at.binary.as_str());
    if ready.at.run_as == ready.at.manage_as {
        binary
    } else {
        format!("runuser -u {} -- {binary}", quote(ready.at.user()))
    }
}

/// Where jobs say how they are doing: a directory in memory that only its owner can read.
fn place(id: &str) -> String {
    format!(
        "umask 077\n\
         d=/run/haldir-dashboard\n\
         mkdir $d 2>/dev/null\n\
         if [ -L $d ] || [ ! -d $d ] || [ ! -O $d ]; then\n\
           d=/tmp/haldir-dashboard-job-$(id -u)\n\
           mkdir $d 2>/dev/null\n\
           [ ! -L $d ] && [ -O $d ] || {{ echo 'no private place for the change' >&2; exit 4; }}\n\
         fi\n\
         r=$d/{id}\n"
    )
}

/// Finds the file and waits its turn: another dashboard may be changing it. The lock is a link to
/// the number of the process that holds it, so one left behind by a crash is recognised. After a
/// restart of the server that number can belong to anybody, but who holds it is always a shell. Its
/// date would not tell: a clock can jump. The same form as in 0.1.0, which may be in use on another
/// computer.
fn turn(ready: &Ready, patience: u32) -> String {
    format!(
        "f=$(readlink -f {config}) && [ -f \"$f\" ] || exit 4\n\
         l=\"$f.haldir-dashboard\"\n\
         held() {{\n\
           kill -0 \"$1\" 2>/dev/null || [ -d \"/proc/$1\" ] || return 1\n\
           case $(cat \"/proc/$1/comm\" 2>/dev/null) in ''|sh) ;; *) return 1;; esac\n\
         }}\n\
         closed() {{ echo \"nothing can be written next to $f\" >&2; exit 4; }}\n\
         n=0 free=0\n\
         until ln -s $$ \"$l\" 2>/dev/null; do\n\
           p=$(readlink \"$l\") || p=\n\
           if [ -z \"$p\" ]; then\n\
             free=$((free + 1)); [ $free -lt 4 ] || closed\n\
           elif ! held \"$p\"; then\n\
             [ \"$(readlink \"$l\")\" != \"$p\" ] || rm -f \"$l\" 2>/dev/null || closed\n\
             continue\n\
           fi\n\
           n=$((n + 1)); [ $n -lt {patience} ] || exit {BUSY}\n\
           sleep 1\n\
         done\n",
        config = quote(ready.at.config.as_str()),
    )
}

/// Prepares everything, starts the job and hands the lock over to it. The job is a file: systemd
/// reads the `$` in a command line in its own way. From its first line on the node can say that a
/// change is on its way, also while it waits for its turn. One that arrives after the node said
/// `nothing` does nothing.
fn launch(ready: &Ready, work: &Work<'_>, id: &str) -> String {
    let (prepare, body) = match work {
        Work::Configure { old, new, how } => (copies(ready, old, new), configure(ready, *how)),
        Work::Update(to) => ("t= b=\n".to_owned(), update(ready, to)),
        Work::Rollback(to) => ("t= b=\n".to_owned(), rollback(ready, to)),
    };
    let job = quote(&format!("{}{body}", common(ready)));
    format!(
        "{place}find \"$d\" -type f -mmin +60 -exec rm -f {{}} + 2>/dev/null\n\
         start=$(date +%s)\n\
         t= b= mine= late=\n\
         (set -C; echo \"waiting $$\" > \"$r\") 2>/dev/null || {{\n\
           [ \"$(head -n 1 \"$r\" 2>/dev/null)\" != nothing ] || exit {BUSY}\n\
           rm -f \"$r\"; echo \"nothing can be written in $d\" >&2; exit 4\n\
         }}\n\
         trap 'if [ -z \"$mine\" ] || [ \"$(readlink \"$l\")\" = $$ ]; then\n\
           [ -n \"$late\" ] || rm -f \"$r\" \"$r.job\" \"$r.of\"\n\
           [ -z \"$t\" ] || rm -f \"$t\"\n\
           [ -z \"$b\" ] || rm -f \"$b\"\n\
           [ -z \"$mine\" ] || rm -f \"$l\"\n\
         fi' EXIT\n\
         trap 'exit {BUSY}' HUP INT TERM PIPE\n\
         {turn}\
         mine=1\n\
         [ \"$(head -n 1 \"$r\")\" = \"waiting $$\" ] || {{ late=1; exit {BUSY}; }}\n\
         {prepare}\
         [ $(($(date +%s) - start)) -lt {DEADLINE} ] || exit {BUSY}\n\
         printf '%s\\n' \"$f\" \"$l\" \"$t\" \"$b\" > \"$r.of\" && printf %s {job} > \"$r.job\" || exit 4\n\
         set -- sh \"$r.job\" \"$r\" $$\n\
         ({away}nohup \"$@\") >/dev/null 2>&1 </dev/null &\n\
         n=0\n\
         while [ \"$(readlink \"$l\")\" = $$ ]; do\n\
           n=$((n + 1)); [ $n -lt 100 ] || {{ echo 'the change did not start' >&2; exit 4; }}\n\
           sleep 0.1\n\
         done",
        place = place(id),
        turn = turn(ready, PATIENCE),
        // A service manager keeps it alive even where logging out ends everything.
        away = if ready.at.service {
            format!("systemd-run --quiet --collect --no-ask-password --unit=haldir-dashboard-{id} \"$@\" || ")
        } else {
            String::new()
        },
    )
}

/// Asks how a job is doing, and waits a little for news. `nothing` is final, and comes with the
/// seconds since the server started. `gone` is a job that somebody ended before it could say more.
fn ask(ready: &Ready, id: &str) -> String {
    format!(
        "{place}n=0\n\
         while :; do\n\
           s=$(head -n 1 \"$r\" 2>/dev/null)\n\
           case $s in\n\
             'working '*) kill -0 \"${{s#working }}\" 2>/dev/null || break;;\n\
             'waiting '*) kill -0 \"${{s#waiting }}\" 2>/dev/null || break;;\n\
             ''|nothing) break;;\n\
             *) cat \"$r\"; exit 0;;\n\
           esac\n\
           n=$((n + 1)); [ $n -lt 40 ] || {{ echo working; exit 0; }}\n\
           sleep 0.25\n\
         done\n\
         {turn}trap 'rm -f \"$l\"' EXIT\n\
         case $(head -n 1 \"$r\" 2>/dev/null) in\n\
           ''|waiting*|nothing)\n\
             echo nothing > \"$r\" && echo \"nothing $(cut -d. -f1 /proc/uptime 2>/dev/null)\";;\n\
           'working '*) echo gone;;\n\
           *) cat \"$r\";;\n\
         esac",
        place = place(id),
        turn = turn(ready, SHORT_PATIENCE),
    )
}

/// The new text next to the file under a name nobody can guess, accepted by Haldir, and a copy
/// of the present one. Both keep owner, permissions and what the system noted about the file, such
/// as the label that lets a confined Haldir read it.
fn copies(ready: &Ready, old: &str, new: &str) -> String {
    let (old, new) = (quote(old), quote(new));
    format!(
        "printf %s {old} | cmp -s - \"$f\" || exit {CHANGED}\n\
         t=$(mktemp \"$f.XXXXXX\") && cp -a \"$f\" \"$t\" && printf %s {new} > \"$t\" || exit 4\n\
         printf %s {new} | cmp -s - \"$t\" || {{ echo 'the disk is full' >&2; exit 4; }}\n\
         (cd {dir} 2>/dev/null; {haldir} validate-config --config \"$t\" >/dev/null) || exit {REFUSED}\n\
         sync \"$t\" 2>/dev/null\n\
         s=$(date -u +%Y%m%d-%H%M%S)\n\
         o=\"$f.$s.bak\"\n\
         n=1\n\
         while [ -e \"$o\" ]; do n=$((n + 1)); o=\"$f.$s-$n.bak\"; done\n\
         b=$o\n\
         cp -a \"$f\" \"$b\" && printf %s {old} | cmp -s - \"$b\" || exit 4\n\
         n='[0-9][0-9][0-9][0-9]'\n\
         set -- \"$f\".$n$n-$n[0-9][0-9]*.bak\n\
         while [ $# -gt {BACKUPS} ]; do [ \"$1\" = \"$b\" ] || rm -f \"$1\"; shift; done\n",
        dir = quote(ready.at.dir.as_str()),
        haldir = as_service(ready),
    )
}

/// What every job can do. It stops at once if the script that started it is gone.
fn common(ready: &Ready) -> String {
    let unit = quote(ready.at.unit.as_str());
    format!(
        "umask 077\n\
         r=$1\n\
         {{ IFS= read -r f && IFS= read -r l && IFS= read -r t && IFS= read -r b; }} < \"$r.of\" || exit 0\n\
         [ \"$(readlink \"$l\")\" = \"$2\" ] || exit 0\n\
         ln -s $$ \"$l.$$\" && mv -f \"$l.$$\" \"$l\" || exit 0\n\
         rm -f \"$r.job\" \"$r.of\"\n\
         trap 'rm -f \"$l\"; [ -z \"$t\" ] || rm -f \"$t\"' EXIT\n\
         trap '' HUP PIPE\n\
         tell() {{ {{ echo \"$1\"; echo \"$b\"; printf '%s\\n' \"$2\"; }} > \"$r.new\" && mv -f \"$r.new\" \"$r\"; }}\n\
         tell \"working $$\" ''\n\
         {LIMITED}\
         haldir() {{ (cd {dir} 2>/dev/null; limited 10 {haldir} \"$@\"); }}\n\
         mark() {{ c=$(journalctl -u {unit} -n 0 --show-cursor 2>/dev/null | sed -n 's/^-- cursor: //p'); }}\n\
         heard() {{ journalctl -u {unit} ${{c:+--after-cursor=\"$c\"}} -n 80 -o cat --no-pager 2>/dev/null; }}\n\
         up() {{\n\
           n=0 end=$(($(date +%s) + 25))\n\
           while :; do\n\
             case $(systemctl show {unit} -p ActiveState -p SubState) in\n\
               *SubState=auto-restart*|*ActiveState=failed*) return 1;;\n\
             esac\n\
             case $(haldir status --json --config {config} 2>/dev/null) in\n\
               *'\"online\": true'*|*'\"online\":true'*) n=$((n + 1));;\n\
               *) n=0;;\n\
             esac\n\
             [ $n -lt 2 ] || return 0\n\
             if [ $n = 1 ]; then sleep 2; else [ $(date +%s) -lt $end ] || return 1; sleep 0.5; fi\n\
           done\n\
         }}\n\
         begin() {{ mark; systemctl reset-failed {unit} 2>/dev/null; systemctl restart {unit} && up; }}\n",
        dir = quote(ready.at.dir.as_str()),
        haldir = as_service(ready),
        config = quote(ready.at.config.as_str()),
    )
}

fn configure(ready: &Ready, how: Apply) -> String {
    // Asked before anything changes: a Haldir that nobody can signal never stopped running.
    const KNOWN: &str = "if deaf; then w=$(one 2>&1) || untouched refused \"$w\"; fi\n";
    // Haldir says in its log whether it took the file. From 0.3.14 the order to reload also fails when
    // Haldir refuses the file or does not answer in time: then too the log knows better.
    const LISTEN: &str = "n=0\n\
        while [ $n -lt 12 ]; do\n\
          case $(heard) in\n\
            *'reload rejected'*|*'the daemon refused'*) fails=; return 1;;\n\
            *'hot-reloaded haldir'*|*'hot-reloaded policy'*) fails=; return 0;;\n\
          esac\n\
          n=$((n + 1)); sleep 0.25\n\
        done\n\
        case $fails in 'Job for '*)\n\
          said=$(heard | sed -n 's/^error: //p' | tail -n 1)\n\
          fails=${said:-$fails};;\n\
        esac\n";
    let take = match how {
        Apply::Restart => "take() { begin; }\n".to_owned(),
        Apply::Reload => format!(
            "{}take() {{\nmark\nif fails=$(wake 2>&1); then fails=; else fails=${{fails:-it gave no reason}}; fi\n{}\
             [ -z \"$fails\" ]\n}}\n{KNOWN}",
            wake(ready),
            if ready.at.service { LISTEN } else { "" },
        ),
    };
    // The way back is a rename: it works on a full disk too. Haldir reads that file as well, because it
    // may have taken the new one without saying so. What somebody else saved meanwhile stays under
    // another name. When Haldir said no to the new one, it still works with the old one, even if the second
    // order does not reach it.
    format!(
        "fails=\n\
         untouched() {{ rm -f \"$b\"; b=; tell \"$1\" \"$2\"; exit; }}\n\
         {take}\
         cmp -s \"$b\" \"$f\" || untouched changed ''\n\
         put=$(cksum < \"$t\")\n\
         mv -f \"$t\" \"$f\" || untouched refused 'error: the file cannot be replaced'\n\
         t=\n\
         if take; then tell done ''; exit; fi\n\
         w=$(heard) why=${{fails#error: }}\n\
         [ -z \"$why\" ] || w=\"$w\nerror: $why\"\n\
         e=\n\
         if [ -f \"$f\" ] && [ \"$(cksum < \"$f\")\" != \"$put\" ]; then\n\
           e=\"${{b%.bak}}-edited.bak\"\n\
           ln -f \"$f\" \"$e\" 2>/dev/null || cp -a \"$f\" \"$e\"\n\
         fi\n\
         mv -f \"$b\" \"$f\" || {{ [ -f \"$b\" ] || b=; tell stuck \"$w\"; exit; }}\n\
         b=$e\n\
         if take; then tell back \"$w\"\n\
         elif [ -z \"$why\" ]; then if [ -n \"$fails\" ]; then tell back \"$w\"; else tell down \"$w\"; fi\n\
         else tell unsure \"error: Haldir could not be told to read its file again: $why\"; fi"
    )
}

/// `$k` is the present program under another name, which costs no space. The path can be a link,
/// and an update replaces what it leads to.
fn keep(ready: &Ready) -> String {
    format!(
        "p=$(readlink -f {binary}) && [ -f \"$p\" ] || {{ tell refused 'error: the program is not there'; exit; }}\n\
         k=\"$p.haldir-dashboard\"\n\
         trap 'rm -f \"$l\" \"$k\" \"$k.prev\" \"$k.new\"' EXIT\n\
         ln -f \"$p\" \"$k\" 2>/dev/null || cp -a \"$p\" \"$k\" || {{ tell refused 'error: the present program cannot be kept'; exit; }}\n",
        binary = quote(ready.at.binary.as_str()),
    )
}

/// Going back restores the previous program too: the updater puts the present one in its place.
fn update(ready: &Ready, to: &str) -> String {
    format!(
        "{keep}\
         [ ! -f \"$p.prev\" ] || cp -a \"$p.prev\" \"$k.prev\" || {{ tell refused 'error: the previous program cannot be kept'; exit; }}\n\
         back() {{ cmp -s \"$k\" \"$p\" || mv -f \"$k\" \"$p\"; if [ -f \"$k.prev\" ]; then mv -f \"$k.prev\" \"$p.prev\"; else rm -f \"$p.prev\"; fi; }}\n\
         w=$(limited 300 \"$p\" update --version {to} --json 2>&1)\n\
         c=$?\n\
         if [ $c != 0 ]; then\n\
           [ $c != 124 ] || w='error: the download took more than five minutes'\n\
           back\n\
           tell refused \"$w\"; exit\n\
         fi\n\
         if begin; then tell done ''; exit; fi\n\
         w=$(heard)\n\
         back\n\
         if begin; then tell back \"$w\"; else tell down \"$w\"; fi",
        keep = keep(ready),
        to = quote(to),
    )
}

/// The program that is replaced becomes the previous one, so that this can be undone too. For the
/// same reason it must still be the version in the plan: another step back leads forward again.
fn rollback(ready: &Ready, to: &str) -> String {
    format!(
        "{keep}\
         v=$(limited 10 \"$p.prev\" --version 2>/dev/null)\n\
         v=${{v#haldir }}\n\
         [ \"${{v#v}}\" = {to} ] || {{ tell refused 'error: the previous version on the node is another one by now'; exit; }}\n\
         cp -a \"$p.prev\" \"$k.new\" && mv -f \"$k.new\" \"$p\" || {{ tell refused 'error: the previous program cannot be copied'; exit; }}\n\
         if begin; then\n\
           ! limited 10 \"$k\" --version >/dev/null 2>&1 || mv -f \"$k\" \"$p.prev\"\n\
           tell done ''; exit\n\
         fi\n\
         w=$(heard)\n\
         mv -f \"$k\" \"$p\"\n\
         if begin; then tell back \"$w\"; else tell down \"$w\"; fi",
        keep = keep(ready),
        to = quote(to),
    )
}

/// `haldir reload` signals the first Haldir it finds, which can be another one. This one is told
/// by its configuration. Of `sudo haldir run` and what it started only the last is Haldir. Busybox
/// has a `ps` with fewer options, which shows every process as it is.
fn one(ready: &Ready) -> String {
    format!(
        "one() {{\n\
           set -- $({{ ps -axo pid=,ppid=,args= 2>/dev/null || ps -o pid,ppid,args; }} | H={} awk '\n\
             index($0, ENVIRON[\"H\"]) && / run / && !index($0, \"ENVIRON\") {{ own[$1]; up[$2] }}\n\
             END {{ for (p in own) if (!(p in up)) print p }}')\n\
           [ $# = 1 ] || {{ echo 'error: it is not clear which process is this Haldir, so reload it by hand' >&2; return 1; }}\n\
           kill -0 \"$1\" 2>/dev/null || {{ echo 'error: this login may not signal Haldir, so reload it by hand' >&2; return 1; }}\n\
           echo \"$1\"\n\
         }}\n",
        quote(ready.at.config.as_str())
    )
}

/// `wake` makes Haldir read its file again. A service written by hand often says nothing about how
/// (it is `deaf`), and without a service nobody does: then Haldir gets the signal itself.
pub(super) fn wake(ready: &Ready) -> String {
    let unit = quote(ready.at.unit.as_str());
    let deaf = if ready.at.service {
        format!("case $(systemctl show {unit} -p CanReload) in *=no*) ;; *) return 1;; esac")
    } else {
        ":".to_owned()
    };
    format!(
        "{}deaf() {{ {deaf}; }}\n\
         wake() {{ if deaf; then set -- \"$(one)\" && [ -n \"$1\" ] && kill -HUP \"$1\"; else systemctl reload {unit}; fi; }}\n",
        one(ready)
    )
}

#[cfg(test)]
mod tests;
