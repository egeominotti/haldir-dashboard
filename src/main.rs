use std::collections::HashMap;
use std::error::Error;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::os::unix::fs::MetadataExt as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::Duration;

use haldir_dashboard::actions::engine::Engine;
use haldir_dashboard::api::{App, Sources, router};
use haldir_dashboard::browser;
use haldir_dashboard::nodes::Nodes;
use haldir_dashboard::session::Session;
use haldir_dashboard::source::{Source, demo};
use haldir_dashboard::state::Fleet;
use haldir_dashboard::watch::{self, decide::Limits};
use haldir_dashboard::{complain, say};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

const HELP: &str = "\
Watch a Haldir fleet from your browser.

Usage: haldir-dashboard [options]

  --demo         Show an invented fleet, without connecting to anything
  --port <n>     Port on 127.0.0.1 (default 7420, 0 picks a free one)
  --no-open      Print the link without opening the browser
  --version      Print the version
  --help         Print this help

The nodes to watch are in ~/.haldir/dashboard.toml.

Usage: haldir-dashboard watch [--check | --test | --install | --uninstall]

  Stays in the background, without a page, and sends a message when a node stops
  answering or comes back, when Haldir keeps restarting, stops enforcing or cannot do
  its work, when an intruder uses a decoy and when the kernel sees one inside a server.
  Say where in ~/.haldir/dashboard.toml:

    [alerts]
    webhook = \"https://...\"    Slack, Discord, or any address that accepts JSON
    desktop = true               notifications on this computer
    attacks = false              only about the nodes, not about attackers or intruders
    versions = true              also when a new version of Haldir is out

  --check        Connect to every node once, and say which cannot be watched
  --test         Send one message now, and say what failed
  --install      Start it now and at every login, without sudo
  --uninstall    Stop it and remove it";

enum Task {
    Serve(Options),
    Watch,
    Check,
    TestAlerts,
    Install,
    Uninstall,
}

struct Options {
    demo: bool,
    port: u16,
    open: bool,
}

/// `Ok(None)` when the answer was already printed.
fn options() -> Result<Option<Task>, String> {
    let mut out = Options { demo: false, port: 7420, open: true };
    let mut args = std::env::args().skip(1).peekable();
    if args.next_if(|a| a == "watch").is_some() {
        let task = match args.next().as_deref() {
            None => Task::Watch,
            Some("--check") => Task::Check,
            Some("--test") => Task::TestAlerts,
            Some("--install") => Task::Install,
            Some("--uninstall") => Task::Uninstall,
            Some("--help" | "-h") => {
                say(HELP);
                return Ok(None);
            }
            Some(other) => return Err(format!("unknown option `watch {other}`. Try --help")),
        };
        return match args.next() {
            Some(extra) => Err(format!("unexpected `{extra}`. Try --help")),
            None => Ok(Some(task)),
        };
    }
    while let Some(arg) = args.next() {
        // `--port=7420` is the same as `--port 7420`.
        let (arg, mut value) = match arg.split_once('=') {
            Some((name, value)) if name == "--port" => (name.to_owned(), Some(value.to_owned())),
            _ => (arg, None),
        };
        match arg.as_str() {
            "--demo" => out.demo = true,
            "--no-open" => out.open = false,
            "--port" => {
                let value = value.take().or_else(|| args.next()).ok_or("--port needs a number")?;
                out.port = value.parse().map_err(|_| format!("`{value}` is not a port"))?;
            }
            "--version" | "-V" => {
                say(concat!("haldir-dashboard ", env!("CARGO_PKG_VERSION")));
                return Ok(None);
            }
            "--help" | "-h" => {
                say(HELP);
                return Ok(None);
            }
            other => return Err(format!("unknown option `{other}`. Try --help")),
        }
    }
    Ok(Some(Task::Serve(out)))
}

#[tokio::main]
async fn main() -> ExitCode {
    let task = match options() {
        Ok(Some(task)) => task,
        Ok(None) => return ExitCode::SUCCESS,
        Err(text) => {
            complain(&text);
            return ExitCode::from(2);
        }
    };
    allow_many_files();
    let done = match task {
        Task::Serve(options) => run(options).await.map(|()| true),
        other => alerts(other).await.map_err(Into::into),
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(err) => {
            complain(&err.to_string());
            ExitCode::FAILURE
        }
    }
}

/// Each node takes a few files, and macOS allows a program 256 unless it asks for more.
fn allow_many_files() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    const MANY: u64 = 10_240;
    let Rlimit { current, maximum } = getrlimit(Resource::Nofile);
    let wanted = maximum.map_or(MANY, |most| most.min(MANY));
    if current.is_some_and(|now| now < wanted) {
        // Without it a very large fleet does not fit, and everything else works.
        let _ = setrlimit(Resource::Nofile, Rlimit { current: Some(wanted), maximum });
    }
}

/// False when something failed and was already explained.
async fn alerts(task: Task) -> Result<bool, String> {
    let home = home()?;
    match task {
        Task::Check => return watch::check(&home).await,
        Task::TestAlerts => return watch::test(&home).await,
        Task::Install => say(&watch::install(&home)?),
        Task::Uninstall => say(&watch::service::uninstall(&home)?),
        Task::Watch | Task::Serve(_) => keep_watching(&home).await?,
    }
    Ok(true)
}

/// Goes on as the new version when the installer replaces the program.
async fn keep_watching(home: &Path) -> Result<(), String> {
    let program = std::env::current_exe().map_err(|err| format!("this program cannot be found: {err}"))?;
    let new = AtomicBool::new(false);
    let stop = async {
        tokio::select! {
            _ = stopped() => {}
            () = replaced(&program) => new.store(true, Relaxed),
        }
    };
    watch::run(home, Limits::default(), stop).await?;
    if new.load(Relaxed) {
        say("The program was updated. Starting the new one.");
        let err = std::process::Command::new(&program).arg("watch").exec();
        return Err(format!("the new version cannot start: {err}"));
    }
    Ok(())
}

async fn replaced(program: &Path) {
    let look = || std::fs::metadata(program).ok().map(|file| (file.ino(), file.mtime()));
    let first = look();
    while look().is_none_or(|now| Some(now) == first) {
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
}

fn home() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    home.ok_or_else(|| "HOME is not set, so ~/.haldir/dashboard.toml cannot be found".into())
}

async fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(("127.0.0.1", options.port)).await.map_err(|err| {
        let hint = match err.kind() {
            ErrorKind::AddrInUse => "Is it already running? Try --port 0",
            _ => "Try --port 0",
        };
        format!("cannot use port {}: {err}. {hint}", options.port)
    })?;
    let session = Arc::new(Session::new(listener.local_addr()?.port())?);
    let fleet = Fleet::new(options.demo);
    let mut sources = HashMap::new();
    if options.demo {
        sources.extend(demo::DemoNode::all().map(|(id, node)| (id.to_owned(), Arc::new(Source::Demo(node)))));
        demo::fill(&fleet);
        tokio::spawn(demo::run(fleet.clone()));
    }
    let sources = Arc::new(Sources::new(sources));
    let nodes = if options.demo {
        None
    } else {
        let home = home()?;
        Some(Arc::new(Nodes::open(&home, fleet.clone(), Arc::clone(&sources)).await?))
    };
    tokio::spawn(publish(fleet.clone()));
    let link = session.link();
    say(&format!("Haldir Dashboard is running. Open {link}\nPress Ctrl+C to stop."));
    if options.open {
        browser::open(&link);
    }
    let engine = Arc::new(Engine::new(fleet.clone(), nodes.as_ref().map(|n| n.home())));
    let app = App { fleet, session, sources, engine, nodes: nodes.clone() };
    // Live streams never end on their own, so stopping does not wait for them.
    let ended = tokio::select! {
        served = axum::serve(listener, router(app).into_make_service_with_connect_info::<SocketAddr>()) => served,
        stopped = stopped() => stopped,
    };
    if let Some(nodes) = nodes {
        nodes.close().await;
    }
    Ok(ended?)
}

/// Ctrl+C, a closed terminal or a polite `kill`.
async fn stopped() -> std::io::Result<()> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    // Listening for this one would undo what `nohup` did.
    let mut hangup = if outlives_the_terminal() { None } else { Some(signal(SignalKind::hangup())?) };
    let closed = async {
        match &mut hangup {
            Some(hangup) => hangup.recv().await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = closed => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}

/// Started with `nohup`. A program inherits which signals are ignored, so a shell that hangs up on
/// itself can tell.
fn outlives_the_terminal() -> bool {
    let shell = std::process::Command::new("sh").args(["-c", "kill -HUP $$"]).status();
    shell.is_ok_and(|status| status.success())
}

async fn publish(fleet: Fleet) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tick.tick().await;
        fleet.publish_nodes();
    }
}
