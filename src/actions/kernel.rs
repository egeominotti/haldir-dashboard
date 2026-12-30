//! The part of a plan that lets the kernel watch the programs of a site, through Tetragon.

use serde::Serialize;
use serde_json::json;

use super::form::{self, Values};
use super::plan::{Problem, Step, sentence};
use crate::kernel::IN_MEMORY;
use crate::model::{Layer, NodeView, now_ms};
use crate::parse;
use crate::source::kernel::{REPORTS, STOPS, Tetragon, Watch, programs, runs_anything};
use crate::source::remote::Remote;
use crate::source::tetragon::{Room, VERSION};
use crate::source::{ReadCommand, Source};
use crate::watch::alert::spell;

/// Policies whose reports Haldir keeps, and those after which it blocks who caused them.
const LISTS: [(&str, &str); 2] =
    [("tetragon.detect_policies", REPORTS), ("tetragon.sigkill_policies", STOPS)];
const DAY: u64 = 86_400;
/// The setting for the log Haldir reads.
const LOG: &str = "tetragon.json_log_path";

/// What the page shows about a node.
#[derive(Debug, Default, Serialize)]
pub struct Kernel {
    mode: Option<Watch>,
    file: bool,
    /// Tetragon does not run, and what it loaded still works in the kernel.
    stuck: bool,
    /// Why no policy can be loaded.
    problem: Option<String>,
    /// The policy works, and nobody hears it.
    deaf: Option<String>,
    /// Tetragon is not there, and can be installed.
    install: bool,
    /// It came from here, and can be taken away.
    remove: bool,
}

pub async fn look(source: &Source) -> Result<Kernel, String> {
    let Some(node) = source.remote() else {
        let problem = Some("This is a demo. Connect a node that has Tetragon.".into());
        return Ok(Kernel { problem, ..Kernel::default() });
    };
    let values = source.read_config().await.ok().and_then(|text| form::values(&text).ok());
    let reads = values.as_ref().and_then(|v| text(v, LOG));
    let now = node.tetragon(reads).await.map_err(|why| sentence(why.text()))?;
    if now.missing {
        let room = node.room_for_tetragon(false).await.map_err(|why| sentence(why.text()))?;
        return Ok(missing(&now, room));
    }
    let (stuck, remove) = (now.stuck, stays(&now).is_none());
    let Some(values) = values else {
        let (mode, file, problem) = (now.mode, now.file, now.problem);
        return Ok(Kernel { mode, file, stuck, problem, remove, ..Kernel::default() });
    };
    let shut = shut(&values, &now);
    let deaf = now.mode.filter(|mode| shut || !wanted(&values, &now, *mode).is_empty()).map(|_| {
        "Haldir does not hear it, so you do not see what it does. Load it again to put that right.".to_owned()
    });
    let problem = now.problem.or(now.log.closed.filter(|_| shut));
    Ok(Kernel { mode: now.mode, file: now.file, stuck, problem, deaf, install: false, remove })
}

/// What the page says when Tetragon is not there, or only a part of it.
fn missing(now: &Tetragon, room: Room) -> Kernel {
    let why = if now.file {
        "Tetragon, the program that watches it, is not here, but a policy from here is. Take that away first."
    } else if now.half {
        "Only a part of Tetragon, the program that watches it, is here: its installation or its removal was interrupted. Do it again."
    } else {
        "Tetragon, the program that watches it, is not here."
    };
    let install = room.problem.is_none() && comes(now).is_none();
    let problem = room.problem.or_else(|| Some(why.into()));
    let remove = stays(now).is_none();
    Kernel { file: now.file, stuck: now.stuck, problem, install, remove, ..Kernel::default() }
}

/// Why Tetragon cannot be installed over what is there.
fn comes(now: &Tetragon) -> Option<String> {
    if !now.missing {
        return Some(now.problem.clone().unwrap_or_else(|| "Tetragon is already here.".into()));
    }
    now.file.then(|| "A policy from here is still there, and would work at once. Take it away first.".into())
}

/// Why the Tetragon that is there cannot be taken away.
fn stays(now: &Tetragon) -> Option<&'static str> {
    if now.changed {
        Some(
            "This Tetragon was updated or changed since the dashboard installed it, so it stays. The \
             `uninstall.sh` in its own archive takes it away.",
        )
    } else if now.missing && !now.ours {
        Some("Tetragon is not here.")
    } else if !now.ours {
        Some("The Tetragon here was not installed by this dashboard, so it stays.")
    } else if now.file {
        Some("The policy from here is still loaded. Take it away first.")
    } else {
        None
    }
}

/// What policies of somebody else do as soon as Tetragon runs.
fn at_once(now: &Tetragon) -> Option<String> {
    let names = now.others.join(", ");
    (!names.is_empty())
        .then(|| format!("Policies that are already there work at once, and can stop programs: {names}."))
}

fn text<'a>(values: &'a Values, name: &str) -> Option<&'a str> {
    values.get(name).and_then(|v| v.as_str()).filter(|v| !v.is_empty())
}

/// Haldir listens to the socket of Tetragon, not to its log.
fn has_socket(values: &Values) -> bool {
    text(values, "tetragon.grpc_endpoint").is_some()
}

/// Haldir needs the log, and may not read it.
fn shut(values: &Values, now: &Tetragon) -> bool {
    !has_socket(values) && !now.log.open
}

/// The settings Haldir needs to hear a policy.
fn wanted(values: &Values, now: &Tetragon, watch: Watch) -> Values {
    let mut changes = Values::new();
    if values.get("tetragon.enabled").and_then(serde_json::Value::as_bool) != Some(true) {
        changes.insert("tetragon.enabled".into(), json!(true));
    }
    if !has_socket(values) && !now.log.heard {
        changes.insert(LOG.into(), json!(now.log.path));
    }
    for (name, policy) in LISTS {
        let Some(list) = values.get(name).and_then(|v| v.as_array()) else { continue };
        if policy == watch.policy() && !list.contains(&json!(policy)) {
            let longer: Vec<_> = list.iter().cloned().chain([json!(policy)]).collect();
            changes.insert(name.into(), json!(longer));
        }
    }
    changes
}

impl Step {
    pub(super) async fn tetragon(&mut self, install: bool) -> Result<(), Problem> {
        let source = std::sync::Arc::clone(&self.source);
        let Some(node) = source.remote() else {
            return Err("This is a demo. Nothing can be installed on it.".into());
        };
        let now = node.tetragon(None).await.map_err(|why| sentence(why.text()))?;
        if !install {
            if let Some(why) = stays(&now) {
                return Err(why.into());
            }
            self.says(if now.others.is_empty() {
                "Tetragon stops, and its program is deleted. So are its settings, unless somebody changed them."
            } else {
                "Tetragon stops, and its program is deleted. Its settings stay, because policies of somebody else are among them."
            });
            self.says(
                "What it has written stays in /var/log/tetragon. The settings of Haldir stay as they are.",
            );
            let ends: Vec<_> = now.others.into_iter().chain(now.by_hand).collect();
            if !ends.is_empty() {
                self.warns(format!("Policies that are not from here stop working too: {}.", ends.join(", ")));
            }
            return Ok(());
        }
        if let Some(why) = comes(&now) {
            return Err(why);
        }
        let room = node.room_for_tetragon(true).await.map_err(|why| sentence(why.text()))?;
        if let Some(problem) = room.problem {
            return Err(problem);
        }
        self.says(format!("The node downloads Tetragon {VERSION} from github.com, 90 MB, and checks that it is exactly the archive this dashboard knows."));
        self.says("It goes in /usr/local, 310 MB, with its settings in /etc/tetragon. It starts now, and with the server.");
        self.says("It uses 100 to 200 MB of memory and opens no port.");
        if let Some(what) = at_once(&now) {
            self.warns(what);
        } else {
            self.says("It stops nothing: that takes a policy, which you choose afterwards.");
        }
        self.says("It writes every program that starts on the server, with its command line, in /var/log/tetragon, and deletes old parts.");
        self.says(if room.log {
            "There is a log from before. Who can read that one can read the new lines too."
        } else {
            "Only root can read that, until you load a policy: then Haldir can too."
        });
        self.says("If it does not start, everything is taken away again.");
        self.warns(
            "Tetragon is a program of the Cilium project, not of Haldir, and has full power over the server.",
        );
        self.warns("It does not update itself. For a newer one, take it away and install it again with a newer dashboard.");
        if let Some(memory) = room.tight {
            self.warns(format!("Only {memory} MB of memory are free on this server."));
        }
        Ok(())
    }

    pub(super) async fn kernel(&mut self, watch: Watch, view: &NodeView) -> Result<(), Problem> {
        let source = std::sync::Arc::clone(&self.source);
        let Some(node) = source.remote() else {
            return Err("This is a demo. Connect a node that has Tetragon.".into());
        };
        let settings = if watch == Watch::Off { None } else { Some(self.settings().await?) };
        let values = settings.as_ref().map(|s| form::values(&s.text)).transpose()?.unwrap_or_default();
        let now = node.tetragon(text(&values, LOG)).await.map_err(|why| sentence(why.text()))?;
        let Some(settings) = settings else {
            if !now.file && !now.stuck {
                return Err("No policy was loaded from here.".into());
            }
            if now.stuck {
                self.says("Tetragon does not run, but what it loaded still works in the kernel. That is taken away.");
                if now.file {
                    self.says("The file of the policy is deleted.");
                }
                if !now.others.is_empty() {
                    self.warns(format!(
                        "The same goes for policies that are not from here, until Tetragon runs again: {}.",
                        now.others.join(", ")
                    ));
                }
            } else {
                self.says("Tetragon forgets the policy, and its file is deleted.");
            }
            self.says("The settings of Haldir stay as they are, and it may still read the log of Tetragon.");
            self.kernel = Some(now.load(watch, String::new(), false));
            return Ok(());
        };
        if let Some(problem) = now.problem {
            return Err(problem);
        }
        if let Some(closed) = now.log.closed.clone().filter(|_| shut(&values, &now)) {
            return Err(closed);
        }
        let made = node.kernel_policy(watch == Watch::Stop).await.map_err(|why| sentence(why.text()))?;
        let policy = made.text;
        let names = named(&policy);
        if made.found {
            self.says(format!("Haldir makes a policy for the programs it finds here: {names}."));
        } else {
            self.says(format!("Haldir makes a policy for the usual programs: {names}."));
            self.warns("Haldir found no program of a site running here. If yours is not in that list, the policy does not see it.");
        }
        if !made.whole {
            self.warns("Others than root can replace the program of Haldir on this node, so root does not run it. Programs of other users can be missing from that list.");
        }
        let shared: Vec<_> = programs(&policy).into_iter().filter(|p| runs_anything(p)).collect();
        if !shared.is_empty() {
            let shared = parse::clean(&shared.join(", "), 300);
            self.warns(format!("Not only the site counts, but everything that runs with {shared} here: scheduled jobs, tools and scripts of other users too."));
        }
        self.says("It is tried first. If Tetragon does not take it, everything stays as it is.");
        match watch {
            Watch::Stop => self.stops(node, &now, view, &values).await,
            _ => self.says("When one of them starts a shell, reads passwords or tries to become root, you see it here. Nothing is stopped."),
        }
        if watch == Watch::Stop && policy.contains("npm, yarn, pnpm and pm2 start a") {
            self.warns("Node.js starts through npm, yarn, pnpm or pm2 here, or does not run now. The kernel does not end the shells it starts, because a normal start needs them, and you do not see them here. To change that, start the service as `node server.js` and load the policy again.");
        }
        if now.mode == Some(watch) {
            self.says("One is loaded already. This one takes its place.");
        }

        let changes = wanted(&values, &now, watch);
        if let Some(other) = text(&values, LOG)
            && changes.contains_key(LOG)
        {
            self.says(format!(
                "Haldir reads {other} now. It will read {}, where Tetragon writes.",
                now.log.path
            ));
        }
        let load = now.load(watch, policy, !has_socket(&values));
        if load.opens() {
            self.says("Haldir may read the log of Tetragon from now on.");
            self.warns("That log holds the command lines of every program on the server.");
        }
        if load.restarts() {
            self.says("Tetragon starts again, and sees nothing for a few seconds.");
            if !now.by_hand.is_empty() {
                self.warns(format!(
                    "Policies loaded by hand, without a file, are lost when Tetragon starts again: {}.",
                    now.by_hand.join(", ")
                ));
            }
            if !now.off.is_empty() {
                self.warns(format!(
                    "Policies switched off by hand are on again when Tetragon starts again: {}.",
                    now.off.join(", ")
                ));
            }
        }
        self.says("Do this again after an update of Haldir, or when the server gets another web program: the policy does not change by itself.");
        if !changes.is_empty() {
            let new = form::set(&settings.text, &changes)?;
            self.edit(&settings, new).await?;
        }
        self.kernel = Some(load);
        Ok(())
    }

    async fn stops(&mut self, node: &Remote, now: &Tetragon, view: &NodeView, values: &Values) {
        self.says("When one of them starts a shell, reads passwords or tries to become root, the kernel ends it at once. You see it here.");
        self.warns("Some sites do that in normal use. PHP that sends mail through sendmail, or uses exec() or system(), stops working.");
        if view.shadow == Some(true) {
            self.warns("This node only observes, but the kernel ends those programs all the same.");
        }
        match (now.mode, now.age) {
            (Some(Watch::Report), Some(age)) => {
                let day = node.query(&ReadCommand::Kernel { hours: 24 }).await;
                // By the clock of the node, which wrote these times.
                let there =
                    now_ms().saturating_add_signed(view.clock_ahead.unwrap_or(0).saturating_mul(1000));
                let from = there.saturating_sub(age.min(DAY) * 1000);
                let count = day.ok().map(|text| would_end(&parse::report(node.id(), &text), from));
                let kept = values.get("storage.max_event_rows").and_then(serde_json::Value::as_u64);
                let hours = age.min(DAY).div_ceil(3600).max(1);
                let whole = node.remembers(hours, kept.unwrap_or(0)).await.unwrap_or(false);
                self.warns(so_far(age, count, whole));
            }
            (None, _) => self.warns(
                "Let it only report for a few busy days first: what is reported is what would be ended.",
            ),
            _ => {}
        }
    }
}

fn would_end(events: &[crate::model::ThreatEvent], from: u64) -> u32 {
    let seen = events.iter().filter(|e| e.ts >= from && e.layer == Layer::Kernel);
    seen.filter(|e| *e.kind != *IN_MEMORY && e.clue.as_deref() == Some(REPORTS)).map(|e| e.count).sum()
}

/// What the policy that only reports has shown until now. When not the `whole` time can be read
/// back, there can be more.
fn so_far(age: u64, count: Option<u32>, whole: bool) -> String {
    let Some(count) = count else {
        return "What the kernel reported until now cannot be read. Look at the Threats screen first.".into();
    };
    let (when, more) = if age < DAY {
        let since = format!("The kernel has only reported for {}. In that time", spell(age.max(60) * 1000));
        (since, " Let it do so for a few busy days first.")
    } else {
        ("In the last day".to_owned(), "")
    };
    match count {
        0 if !whole => "So much happened on this server that Haldir cannot look back at all of it. What the kernel would have ended is not known. Look at the Threats screen first.".into(),
        0 => format!("{when} it saw nothing it would have ended.{more}"),
        n => {
            let least = if whole { "" } else { "at least " };
            let times = if n == 1 { format!("{least}once") } else { format!("{least}{n} times") };
            format!("{when} it saw {times} what it would have ended. Look at it on the Threats screen first.")
        }
    }
}

/// `nginx, php-fpm8.4 and 3 more`
fn named(policy: &str) -> String {
    const SHOWN: usize = 6;
    let mut names = programs(policy);
    let more = names.len().saturating_sub(SHOWN);
    names.truncate(SHOWN);
    let shown = parse::clean(&names.join(", "), 300);
    if more == 0 { shown } else { format!("{shown} and {more} more") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::kernel::Log;

    #[test]
    fn haldir_gets_the_settings_to_hear_a_policy() {
        let of = |text: &str| {
            let mut now = Tetragon::default();
            now.log = Log { path: "/a/t.log".into(), heard: text.contains("/b/t.log"), ..Log::default() };
            wanted(&form::values(text).unwrap(), &now, Watch::Stop)
        };
        assert_eq!(of("").keys().collect::<Vec<_>>(), ["tetragon.enabled", "tetragon.json_log_path"]);
        assert!(of("[tetragon]\nenabled = true\njson_log_path = \"/b/t.log\"\n").is_empty());
        assert!(of("[tetragon]\nenabled = true\ngrpc_endpoint = \"unix:///x\"\n").is_empty());
        let other = of("[tetragon]\nenabled = true\njson_log_path = \"/c\"\nsigkill_policies = [\"mine\"]\n");
        assert_eq!(other.get("tetragon.json_log_path"), Some(&json!("/a/t.log")));
        assert_eq!(other.get("tetragon.sigkill_policies"), Some(&json!(["mine", STOPS])));
    }

    #[test]
    fn only_what_came_from_here_is_offered() {
        let with = |change: &dyn Fn(&mut Tetragon)| {
            let mut now = Tetragon::default();
            change(&mut now);
            now
        };
        let gone = || with(&|now| now.missing = true);
        let page = missing(&gone(), Room::default());
        assert!(page.install && !page.remove && page.problem.unwrap().contains("not here"));
        let page =
            missing(&with(&|now| (now.missing, now.ours, now.half) = (true, true, true)), Room::default());
        assert!(page.install && page.remove && page.problem.unwrap().contains("interrupted"));
        let page = missing(&with(&|now| (now.missing, now.file) = (true, true)), Room::default());
        assert!(!page.install && page.file, "it would work at once");
        let page = missing(&with(&|now| (now.missing, now.stuck) = (true, true)), Room::default());
        assert!(page.stuck, "it can be taken out of the kernel");
        let full = Room { problem: Some("full".into()), ..Room::default() };
        let page = missing(&gone(), full);
        assert!(!page.install && page.problem.unwrap() == "full");

        assert!(comes(&Tetragon::default()).unwrap().contains("already here"));
        let why = |now: &Tetragon| stays(now).unwrap_or_default();
        assert!(why(&Tetragon::default()).contains("not installed by this dashboard"));
        assert!(why(&with(&|now| now.changed = true)).contains("uninstall.sh"));
        assert!(why(&with(&|now| (now.ours, now.file) = (true, true))).contains("still loaded"));
        assert_eq!(why(&with(&|now| now.ours = true)), "");
        let theirs = with(&|now| now.others = vec!["a.yaml".into(), "b.yaml".into()]);
        assert!(at_once(&theirs).unwrap().contains("a.yaml, b.yaml") && at_once(&gone()).is_none());
    }

    #[test]
    fn a_short_watch_is_not_called_a_day() {
        assert!(
            so_far(300, Some(0), true)
                .starts_with("The kernel has only reported for 5 minutes. In that time it saw nothing")
        );
        assert!(so_far(DAY, Some(0), true).starts_with("In the last day it saw nothing"));
        assert!(so_far(DAY, Some(2), true).contains("it saw 2 times"));
        assert!(so_far(DAY, None, true).contains("cannot be read"));
        assert!(so_far(DAY, Some(0), false).contains("not known"));
        assert!(so_far(DAY, Some(2), false).contains("at least 2 times"));
    }
}
