//! Local control channel: how the `ferrent` command line, a second launch of
//! the app, and `ferrent daemon` talk to the running instance.
//!
//! It is a Unix socket, `control.sock`, in a folder only this user can open
//! (`$XDG_RUNTIME_DIR/ferrent/`). Browsers cannot reach Unix sockets and other
//! users cannot open the folder, so there is no network port to protect. The
//! server also checks that each connection comes from this user.
//!
//! Protocol: the client sends one [`Request`] as a line of JSON; the server
//! answers with one line, `{"ok":true,"data":...}` or
//! `{"ok":false,"error":"..."}`, and closes the connection.

use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tracing::{info, warn};

use crate::engine::{AddOptions, Engine, Source};
use crate::settings::APP_ID;

/// Longest request accepted, in bytes.
const MAX_REQUEST: u64 = 1024 * 1024;
/// How long a client may take to send its request.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "kebab-case")]
pub enum Request {
    /// Speeds and counts, as [`crate::engine::SessionInfo`].
    Session,
    /// All torrents, as a list of [`crate::engine::TorrentRow`].
    List,
    /// Magnet links, http(s) URLs, info hashes, or absolute paths of local
    /// .torrent files.
    Add {
        items: Vec<String>,
        #[serde(default)]
        paused: Option<bool>,
        /// From a second launch of the app: let the window show its "add"
        /// dialog instead of adding directly.
        #[serde(default)]
        interactive: bool,
    },
    /// `ids: None` means every torrent.
    Action {
        ids: Option<Vec<usize>>,
        action: Action,
    },
    AltSpeed {
        enabled: bool,
    },
    /// Bring the window to the front.
    Focus,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Action {
    Start,
    StartNow,
    Stop,
    Remove,
    RemoveData,
    Verify,
}

fn my_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The socket's folder, created if needed. Refused unless it belongs to this
/// user and nobody else can open it.
fn socket_dir() -> anyhow::Result<PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(base) if base.is_absolute() => base.join(APP_ID),
        // No runtime folder (rare): fall back to a per-user folder in /tmp.
        _ => std::env::temp_dir().join(format!("{APP_ID}-{}", my_uid())),
    };
    private_dir(&dir, my_uid())?;
    Ok(dir)
}

fn private_dir(dir: &Path, uid: u32) -> anyhow::Result<()> {
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("cannot create {}", dir.display())),
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        bail!(
            "{} must be a folder that only you can open; remove it and try again",
            dir.display()
        );
    }
    Ok(())
}

pub fn socket_path() -> anyhow::Result<PathBuf> {
    Ok(socket_dir()?.join("control.sock"))
}

// ---------- server ----------

/// The bound socket. Dropping it removes the socket file.
pub struct Listener {
    inner: UnixListener,
    path: PathBuf,
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Take the control socket. Fails if another instance answers on it; a socket
/// left behind by a crashed instance is replaced.
pub async fn listen() -> anyhow::Result<Listener> {
    let path = socket_path()?;
    if path.exists() {
        if UnixStream::connect(&path).await.is_ok() {
            bail!("another instance is already running");
        }
        std::fs::remove_file(&path)
            .with_context(|| format!("cannot remove stale {}", path.display()))?;
    }
    let inner = UnixListener::bind(&path)
        .with_context(|| format!("cannot listen on {}", path.display()))?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    info!("control socket at {}", path.display());
    Ok(Listener { inner, path })
}

/// Answer requests until the task is dropped.
pub async fn serve(engine: Arc<Engine>, listener: Listener) {
    let me = my_uid();
    loop {
        let stream = match listener.inner.accept().await {
            Ok((s, _)) => s,
            Err(e) => {
                warn!("control socket: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        match stream.peer_cred() {
            Ok(c) if c.uid() == me => {}
            _ => continue, // Not this user (or unknown): drop the connection.
        }
        let engine = engine.clone();
        tokio::spawn(async move {
            if let Err(e) = handle(&engine, stream).await {
                warn!("control request: {e:#}");
            }
        });
    }
}

async fn handle(engine: &Arc<Engine>, stream: UnixStream) -> anyhow::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    let mut reader = BufReader::new(read.take(MAX_REQUEST));
    tokio::time::timeout(READ_TIMEOUT, reader.read_line(&mut line))
        .await
        .context("timed out")??;
    if line.trim().is_empty() {
        return Ok(()); // A liveness check: connect and close.
    }
    let reply = match serde_json::from_str::<Request>(&line) {
        Ok(req) => match run(engine, req).await {
            Ok(data) => json!({ "ok": true, "data": data }),
            Err(e) => json!({ "ok": false, "error": format!("{e:#}") }),
        },
        Err(e) => json!({ "ok": false, "error": format!("bad request: {e}") }),
    };
    let mut out = serde_json::to_vec(&reply)?;
    out.push(b'\n');
    write.write_all(&out).await?;
    write.shutdown().await?;
    Ok(())
}

async fn run(e: &Arc<Engine>, req: Request) -> anyhow::Result<Value> {
    match req {
        Request::Session => Ok(serde_json::to_value(e.session_info())?),
        Request::List => Ok(serde_json::to_value(e.torrents())?),
        Request::Add {
            items,
            paused,
            interactive,
        } => add(e, items, paused, interactive).await,
        Request::Action { ids, action } => {
            let ids: Vec<usize> = match ids {
                Some(ids) => ids,
                None => e.torrents().iter().filter_map(|r| r.id).collect(),
            };
            match action {
                Action::Start => e.start(&ids, false).await?,
                Action::StartNow => e.start(&ids, true).await?,
                Action::Stop => e.stop(&ids).await?,
                Action::Remove => e.remove(&ids, false).await?,
                Action::RemoveData => e.remove(&ids, true).await?,
                Action::Verify => {
                    for id in ids {
                        e.verify(id).await?;
                    }
                }
            }
            Ok(Value::Null)
        }
        Request::AltSpeed { enabled } => {
            e.set_alt_speed(enabled)?;
            Ok(Value::Null)
        }
        Request::Focus => {
            e.request_focus();
            Ok(Value::Null)
        }
    }
}

/// Local files are added before answering, so their errors reach the caller;
/// links are added in the background (a magnet link can take a while).
async fn add(
    e: &Arc<Engine>,
    items: Vec<String>,
    paused: Option<bool>,
    interactive: bool,
) -> anyhow::Result<Value> {
    let items: Vec<String> = items
        .iter()
        .map(|u| u.trim().to_owned())
        .filter(|u| !u.is_empty())
        .collect();
    if items.is_empty() {
        bail!("nothing to add");
    }
    for item in &items {
        check_item(item)?;
    }
    let items = if interactive {
        match e.offer_to_gui(items) {
            Ok(()) => return Ok(Value::Null),
            Err(items) => items,
        }
    } else {
        items
    };
    let opts = || AddOptions {
        paused,
        ..Default::default()
    };
    let mut errors = Vec::new();
    for item in items {
        let path = Path::new(item.strip_prefix("file://").unwrap_or(&item));
        if path.is_absolute() {
            if let Err(err) = e.add(Source::Uri(item.clone()), opts()).await {
                errors.push(format!("{}: {err:#}", path.display()));
            }
        } else {
            e.add_in_background(Source::Uri(item), opts());
        }
    }
    if !errors.is_empty() {
        bail!("{}", errors.join("; "));
    }
    Ok(Value::Null)
}

/// Magnet links, info hashes, http(s) URLs and absolute paths. Anything else
/// (relative paths, "-") is refused.
fn check_item(item: &str) -> anyhow::Result<()> {
    let lower = item.to_ascii_lowercase();
    let ok = lower.starts_with("magnet:")
        || lower.starts_with("http://")
        || lower.starts_with("https://")
        || (item.len() == 40 && item.chars().all(|c| c.is_ascii_hexdigit()))
        || Path::new(item.strip_prefix("file://").unwrap_or(item)).is_absolute();
    if !ok {
        bail!("not a magnet link, URL or absolute path to a .torrent file: {item}");
    }
    Ok(())
}

// ---------- client ----------

pub struct Client {
    path: PathBuf,
}

impl Client {
    pub fn new() -> anyhow::Result<Self> {
        Ok(Self {
            path: socket_path()?,
        })
    }

    /// Is an instance answering?
    pub async fn is_running(&self) -> bool {
        matches!(
            tokio::time::timeout(Duration::from_millis(800), UnixStream::connect(&self.path)).await,
            Ok(Ok(_))
        )
    }

    pub async fn request(&self, req: &Request) -> anyhow::Result<Value> {
        let stream = UnixStream::connect(&self.path).await.map_err(|_| {
            anyhow::anyhow!("no running instance found; start the app or `{APP_ID} daemon` first")
        })?;
        let (read, mut write) = stream.into_split();
        let mut out = serde_json::to_vec(req)?;
        out.push(b'\n');
        write.write_all(&out).await?;
        let mut line = String::new();
        tokio::time::timeout(
            Duration::from_secs(60),
            BufReader::new(read).read_line(&mut line),
        )
        .await
        .context("the running instance did not answer")??;
        let reply: Value = serde_json::from_str(&line).context("bad answer")?;
        if reply["ok"].as_bool() != Some(true) {
            bail!("{}", reply["error"].as_str().unwrap_or("request failed"));
        }
        Ok(reply["data"].clone())
    }

    /// Add items. Local paths are made absolute first.
    pub async fn add(&self, items: &[String], paused: Option<bool>) -> anyhow::Result<()> {
        let items = items.iter().map(|i| crate::absolutize(i)).collect();
        self.request(&Request::Add {
            items,
            paused,
            interactive: false,
        })
        .await
        .map(drop)
    }

    /// Hand items to a running window, which shows its "add" dialog for them.
    pub async fn forward_to_gui(&self, items: &[String]) -> anyhow::Result<()> {
        let items = items.iter().map(|i| crate::absolutize(i)).collect();
        self.request(&Request::Add {
            items,
            paused: None,
            interactive: true,
        })
        .await
        .map(drop)
    }

    /// `ids` are numbers from `list`, or `all`.
    pub async fn action(&self, ids: &[String], action: Action) -> anyhow::Result<()> {
        let ids = if ids.iter().any(|i| i == "all") {
            None
        } else {
            let parsed: Result<Vec<usize>, _> = ids.iter().map(|i| i.parse::<usize>()).collect();
            Some(parsed.context("ids must be numbers (see `list`) or `all`")?)
        };
        self.request(&Request::Action { ids, action })
            .await
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn item_checks() {
        assert!(check_item("magnet:?xt=urn:btih:abc").is_ok());
        assert!(check_item("https://example.org/a.torrent").is_ok());
        assert!(check_item("/home/me/a.torrent").is_ok());
        assert!(check_item("file:///home/me/a.torrent").is_ok());
        assert!(check_item("0123456789abcdef0123456789abcdef01234567").is_ok());
        assert!(check_item("-").is_err());
        assert!(check_item("a.torrent").is_err());
        assert!(check_item("../a.torrent").is_err());
    }

    #[test]
    fn socket_folder_must_be_private() {
        let base = std::env::temp_dir().join(format!("ferrent-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let fresh = base.join("fresh");
        assert!(private_dir(&fresh, my_uid()).is_ok());
        assert_eq!(std::fs::metadata(&fresh).unwrap().mode() & 0o777, 0o700);

        let open = base.join("open");
        std::fs::create_dir(&open).unwrap();
        std::fs::set_permissions(&open, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&open, my_uid()).is_err());

        assert!(private_dir(&fresh, my_uid() + 1).is_err());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn requests_round_trip() {
        let r: Request =
            serde_json::from_str(r#"{"cmd":"action","ids":null,"action":"remove-data"}"#).unwrap();
        assert!(matches!(
            r,
            Request::Action {
                ids: None,
                action: Action::RemoveData
            }
        ));
        let line = serde_json::to_string(&Request::Focus).unwrap();
        assert_eq!(line, r#"{"cmd":"focus"}"#);
    }
}
