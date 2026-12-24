use std::collections::HashMap;
use std::error::Error;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use haldir_dashboard::actions::engine::Engine;
use haldir_dashboard::api::{App, Sources, router};
use haldir_dashboard::nodes::Nodes;
use haldir_dashboard::session::Session;
use haldir_dashboard::source::{Source, demo};
use haldir_dashboard::state::Fleet;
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

The nodes to watch are in ~/.haldir/dashboard.toml.";

struct Options {
    demo: bool,
    port: u16,
    open: bool,
}

/// `Ok(None)` when the answer was already printed.
fn options() -> Result<Option<Options>, String> {
    let mut out = Options { demo: false, port: 7420, open: true };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => out.demo = true,
            "--no-open" => out.open = false,
            "--port" => {
                let value = args.next().ok_or("--port needs a number")?;
                out.port = value.parse().map_err(|_| format!("`{value}` is not a port"))?;
            }
            "--version" | "-V" => {
                println!("haldir-dashboard {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(None);
            }
            other => return Err(format!("unknown option `{other}`. Try --help")),
        }
    }
    Ok(Some(out))
}

#[tokio::main]
async fn main() -> ExitCode {
    let options = match options() {
        Ok(Some(options)) => options,
        Ok(None) => return ExitCode::SUCCESS,
        Err(text) => {
            eprintln!("haldir-dashboard: {text}");
            return ExitCode::from(2);
        }
    };
    match run(options).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("haldir-dashboard: {err}");
            ExitCode::FAILURE
        }
    }
}

async fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let listener = TcpListener::bind(("127.0.0.1", options.port)).await.map_err(|err| {
        format!("cannot use port {}: {err}. Is it already running? Try --port 0", options.port)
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
    let mut record = None;
    let nodes = if options.demo {
        None
    } else {
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
        let home = home.ok_or("HOME is not set, so ~/.haldir/dashboard.toml cannot be found")?;
        record = Some(home.join(".haldir/dashboard-actions.jsonl"));
        Some(Arc::new(Nodes::open(&home, fleet.clone(), Arc::clone(&sources)).await?))
    };
    tokio::spawn(publish(fleet.clone()));
    let link = session.link();
    println!("Haldir Dashboard is running. Open {link}\nPress Ctrl+C to stop.");
    if options.open {
        open_browser(&link);
    }
    let engine = Arc::new(Engine::new(fleet.clone(), record));
    let app = App { fleet, session, sources, engine, nodes: nodes.clone() };
    // Live streams never end on their own, so stopping does not wait for them.
    let ended = tokio::select! {
        served = axum::serve(listener, router(app)) => served,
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
    let mut hangup = signal(SignalKind::hangup())?;
    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = hangup.recv() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}

async fn publish(fleet: Fleet) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tick.tick().await;
        fleet.publish_nodes();
    }
}

/// Best effort: the link is already on screen.
fn open_browser(link: &str) {
    let program = if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    let quiet = std::process::Stdio::null;
    let _ = std::process::Command::new(program).arg(link).stdout(quiet()).stderr(quiet()).spawn();
}
