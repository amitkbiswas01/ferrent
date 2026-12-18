mod control;
mod desktop;
mod engine;
mod format;
mod gui;
mod settings;
mod trackers;
mod update;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tracing::{error, warn};
use tracing_subscriber::{Layer, layer::SubscriberExt, util::SubscriberInitExt};

use crate::control::{Action, Client, Request};
use crate::engine::{Engine, Source};
use crate::settings::Settings;

#[derive(Parser)]
#[command(
    name = "ferrent",
    version,
    about = "BitTorrent client with a desktop window and a command line",
    args_conflicts_with_subcommands = true
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,

    /// .torrent files or magnet links to add. Opens the GUI, or hands them to
    /// the instance that is already running.
    items: Vec<String>,
}

#[derive(Subcommand)]
enum Command {
    /// Run without a window. Control it with the commands below.
    Daemon,
    /// Add .torrent files, magnet links or URLs to the running instance.
    Add {
        #[arg(required = true)]
        items: Vec<String>,
        /// Add without starting.
        #[arg(long)]
        paused: bool,
    },
    /// List torrents in the running instance.
    List,
    /// Show transfer speeds and session status.
    Status,
    /// Start torrents (ids from `list`, or `all`).
    Start {
        #[arg(required = true)]
        ids: Vec<String>,
        /// Ignore the download queue.
        #[arg(long)]
        now: bool,
    },
    /// Stop torrents (ids from `list`, or `all`).
    Stop {
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// Remove torrents from the list.
    Remove {
        #[arg(required = true)]
        ids: Vec<String>,
        /// Also delete the downloaded files.
        #[arg(long)]
        delete_data: bool,
    },
    /// Re-check downloaded data against the torrent's hashes.
    Verify {
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// Turn alternative ("turtle") speed limits on or off.
    AltSpeed {
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Create a .torrent file from a file or folder.
    Create {
        path: PathBuf,
        /// Tracker announce URL (repeatable).
        #[arg(short, long = "tracker")]
        trackers: Vec<String>,
        /// Where to write the .torrent file. Default: <name>.torrent in the current folder.
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Piece size in KiB (power of two). Picked automatically if not given.
        #[arg(long)]
        piece_size_kib: Option<u32>,
    },
    /// Add a menu entry and register as the handler for magnet links and .torrent files.
    InstallDesktop,
}

fn main() {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "ferrent=info,librqbit=warn,warn".into());
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer().with_filter(filter))
        .with(trackers::layer())
        .init();

    if let Err(e) = run() {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let settings = Settings::load().unwrap_or_else(|e| {
        warn!("{e:#}; using default settings");
        Settings::default()
    });
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("engine")
        .build()?;

    match cli.command {
        None => run_gui(rt, settings, cli.items),
        Some(Command::Daemon) => rt.block_on(run_daemon(settings)),
        Some(Command::Create {
            path,
            trackers,
            output,
            piece_size_kib,
        }) => {
            let output = output.unwrap_or_else(|| {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "new".into());
                PathBuf::from(format!("{name}.torrent"))
            });
            let magnet = rt.block_on(engine::create_torrent_offline(
                &path,
                trackers,
                piece_size_kib.map(|k| k * 1024),
                &output,
            ))?;
            println!("Created {}", output.display());
            println!("{magnet}");
            Ok(())
        }
        Some(Command::InstallDesktop) => desktop::install(),
        Some(cmd) => rt.block_on(run_command(cmd)),
    }
}

/// Desktop GUI. If another instance is already running, hand it the items instead.
fn run_gui(
    rt: tokio::runtime::Runtime,
    settings: Settings,
    items: Vec<String>,
) -> anyhow::Result<()> {
    let client = Client::new()?;
    if rt.block_on(client.is_running()) {
        rt.block_on(async {
            if items.is_empty() {
                client.request(&Request::Focus).await.map(drop)
            } else {
                client.forward_to_gui(&items).await
            }
        })?;
        return Ok(());
    }

    let engine = rt.block_on(Engine::launch(settings))?;
    spawn_control(&rt, &engine);
    let initial: Vec<Source> = items.into_iter().map(Source::Uri).collect();
    let result = gui::run(engine.clone(), rt.handle().clone(), initial);
    rt.block_on(engine.shutdown());
    rt.shutdown_timeout(std::time::Duration::from_secs(3));
    result?;
    update::restart_if_requested()
}

async fn run_daemon(settings: Settings) -> anyhow::Result<()> {
    // Take the socket first: it also tells whether another instance runs.
    let listener = control::listen().await?;
    let engine = Engine::launch(settings).await?;
    println!("Running. Control it with `ferrent list`, `ferrent add` and so on (Ctrl+C to stop).");

    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    tokio::select! {
        () = control::serve(engine.clone(), listener) => {}
        _ = tokio::signal::ctrl_c() => {}
        _ = sigterm.recv() => {}
    }
    println!("Stopping...");
    engine.shutdown().await;
    Ok(())
}

fn spawn_control(rt: &tokio::runtime::Runtime, engine: &Arc<Engine>) {
    let engine = engine.clone();
    rt.spawn(async move {
        match control::listen().await {
            Ok(listener) => control::serve(engine, listener).await,
            Err(e) => {
                error!("control socket: {e:#}");
                engine.push_message(format!(
                    "The ferrent command and opening links in this window will not work: {e:#}"
                ));
            }
        }
    });
}

async fn run_command(cmd: Command) -> anyhow::Result<()> {
    let c = Client::new()?;
    match cmd {
        Command::Add { items, paused } => {
            c.add(&items, paused.then_some(true)).await?;
            println!("Added {} item(s).", items.len());
        }
        Command::List => print_list(&c.request(&Request::List).await?)?,
        Command::Status => {
            let s = c.request(&Request::Session).await?;
            let n = |k: &str| s.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
            print_lines(&format!(
                "Down {}  Up {}  Torrents {} ({} active)  Alt speed {}  Port {}  DHT nodes {}",
                format::speed_always(n("down_bps")),
                format::speed_always(n("up_bps")),
                n("torrents"),
                n("active"),
                if s["alt_speed_enabled"].as_bool() == Some(true) {
                    "on"
                } else {
                    "off"
                },
                s["listen_port"],
                s["dht_nodes"],
            ))?;
        }
        Command::Start { ids, now } => {
            c.action(&ids, if now { Action::StartNow } else { Action::Start })
                .await?
        }
        Command::Stop { ids } => c.action(&ids, Action::Stop).await?,
        Command::Remove { ids, delete_data } => {
            c.action(
                &ids,
                if delete_data {
                    Action::RemoveData
                } else {
                    Action::Remove
                },
            )
            .await?
        }
        Command::Verify { ids } => c.action(&ids, Action::Verify).await?,
        Command::AltSpeed { state } => {
            c.request(&Request::AltSpeed {
                enabled: state == "on",
            })
            .await?;
        }
        Command::Daemon | Command::Create { .. } | Command::InstallDesktop => unreachable!(),
    }
    Ok(())
}

/// Print to stdout. A reader that stops early (`ferrent list | head`) is not
/// an error.
fn print_lines(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    match writeln!(std::io::stdout(), "{text}") {
        Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
        r => r,
    }
}

fn print_list(v: &serde_json::Value) -> std::io::Result<()> {
    let rows = v.as_array().cloned().unwrap_or_default();
    let mut out = format!(
        "{:>4}  {:>6}  {:>9}  {:<17}  {:>11}  {:>11}  {:>6}  Name",
        "ID", "Done", "Size", "Status", "Down", "Up", "Ratio"
    );
    for r in rows {
        let id = r["id"]
            .as_u64()
            .map(|i| i.to_string())
            .unwrap_or("-".into());
        let status: crate::engine::Status =
            serde_json::from_value(r["status"].clone()).unwrap_or(crate::engine::Status::Error);
        let u = |k: &str| r[k].as_u64().unwrap_or(0);
        out.push_str(&format!(
            "\n{:>4}  {:>6}  {:>9}  {:<17}  {:>11}  {:>11}  {:>6}  {}",
            id,
            format::percent(r["progress"].as_f64().unwrap_or(0.0)),
            format::size(u("total_bytes")),
            status.label(),
            format::speed(u("down_bps")),
            format::speed(u("up_bps")),
            format::ratio(r["ratio"].as_f64().unwrap_or(f64::INFINITY)),
            printable(r["name"].as_str().unwrap_or("")),
        ));
        if let Some(e) = r["tracker_error"].as_str() {
            out.push_str(&format!("\n{:>4}  Tracker error: {}", "", printable(e)));
        }
    }
    print_lines(&out)
}

/// Torrent names come from strangers: drop control characters so a name can
/// not send escape sequences to the terminal.
fn printable(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// Make relative paths absolute so another process can open them.
pub fn absolutize(item: &str) -> String {
    let p = std::path::Path::new(item);
    if p.exists() {
        std::fs::canonicalize(p)
            .map(|p| p.display().to_string())
            .with_context(|| item.to_string())
            .unwrap_or_else(|_| item.to_string())
    } else {
        item.to_string()
    }
}
