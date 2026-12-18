//! The torrent engine.
//!
//! Wraps a librqbit [`Session`] (which does the BitTorrent protocol work: trackers,
//! DHT, PEX, magnet links, uTP, UPnP) and adds Transmission-style behaviour on top:
//! a download queue, seed ratio and idle limits, an alternative-speed schedule,
//! a watch folder, and per-torrent statistics that survive restarts.
//!
//! The GUI and the CLI (through [`crate::control`]) both go through this one type.

use std::collections::{HashMap, HashSet};
use std::net::{Ipv6Addr, SocketAddr};
use std::num::NonZeroU32;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use anyhow::{Context, anyhow, bail};
use librqbit::api::TorrentIdOrHash;
use librqbit::http_api_types::PeerStatsFilter;
use librqbit::limits::LimitsConfig;
use librqbit::{
    AddTorrent, AddTorrentOptions, AddTorrentResponse, Api, CreateTorrentOptions, DhtSessionConfig,
    ListenerMode, ListenerOptions, ManagedTorrent, Session, SessionOptions,
    SessionPersistenceConfig, TorrentStatsState,
};
use serde::{Deserialize, Serialize};
use tracing::{debug, info, warn};

use crate::settings::{self, Settings, paths};
use crate::trackers::{self, TrackerState};

type Handle = Arc<ManagedTorrent>;

const TICK: Duration = Duration::from_secs(1);
const SAVE_EVERY: Duration = Duration::from_secs(30);
const WATCH_EVERY_TICKS: u64 = 5;
const MAX_MESSAGES: usize = 50;

// ---------------------------------------------------------------------------
// Public data types (also the JSON shapes of the web API)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Waiting for metadata from peers (magnet link).
    Metadata,
    /// Checking existing data on disk.
    Checking,
    Downloading,
    Seeding,
    /// Waiting for a free download slot.
    Queued,
    /// Stopped by the user before finishing.
    Stopped,
    /// Complete and not seeding.
    Finished,
    Error,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Metadata => "Fetching metadata",
            Status::Checking => "Checking",
            Status::Downloading => "Downloading",
            Status::Seeding => "Seeding",
            Status::Queued => "Queued",
            Status::Stopped => "Stopped",
            Status::Finished => "Finished",
            Status::Error => "Error",
        }
    }

    pub fn is_active(self) -> bool {
        matches!(
            self,
            Status::Downloading | Status::Seeding | Status::Checking | Status::Metadata
        )
    }
}

/// Per-torrent seed ratio rule.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case", tag = "mode", content = "value")]
pub enum RatioMode {
    /// Use the global setting.
    #[default]
    Global,
    /// Seed forever.
    Unlimited,
    /// Stop at this ratio.
    Custom(f64),
}

/// One row of the torrent list.
#[derive(Clone, Debug, Serialize)]
pub struct TorrentRow {
    /// Engine id. `None` for magnet links still waiting for metadata.
    pub id: Option<usize>,
    pub info_hash: String,
    pub name: String,
    pub status: Status,
    pub error: Option<String>,
    /// Set while a download has no peers and all its trackers are failing.
    pub tracker_error: Option<String>,
    /// 0.0 ..= 1.0 of the selected files (or of the data check while checking).
    pub progress: f64,
    pub have_bytes: u64,
    /// Size of the selected files.
    pub total_bytes: u64,
    pub uploaded_bytes: u64,
    pub ratio: f64,
    pub down_bps: u64,
    pub up_bps: u64,
    pub eta_secs: Option<u64>,
    pub peers: u32,
    pub seeds: u32,
    pub peers_known: u32,
    pub queue_pos: u64,
    pub added: i64,
    pub done_date: Option<i64>,
    pub download_dir: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct FileRow {
    pub index: usize,
    pub path: String,
    pub size: u64,
    pub have: u64,
    pub wanted: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct TrackerRow {
    pub url: String,
    /// `None` while the torrent does not announce to this tracker.
    pub state: Option<TrackerState>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PeerRow {
    pub addr: String,
    pub client: Option<String>,
    pub state: String,
    pub transport: String,
    pub downloaded: u64,
    pub uploaded: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct TorrentDetails {
    pub row: TorrentRow,
    pub magnet: String,
    pub comment: Option<String>,
    pub created_by: Option<String>,
    pub creation_date: Option<i64>,
    pub piece_count: u32,
    pub piece_size: u32,
    pub files: Vec<FileRow>,
    pub trackers: Vec<TrackerRow>,
    pub peers: Vec<PeerRow>,
    pub ratio_mode: RatioMode,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SessionInfo {
    pub version: String,
    pub down_bps: u64,
    pub up_bps: u64,
    pub alt_speed_enabled: bool,
    pub torrents: usize,
    pub active: usize,
    pub listen_port: Option<u16>,
    pub dht_nodes: Option<usize>,
    pub restart_required: bool,
    pub uptime_secs: u64,
    pub download_dir: String,
}

/// Where a torrent comes from.
#[derive(Clone, Debug)]
pub enum Source {
    /// A magnet link, http(s) URL to a .torrent, bare info hash, or local file path.
    Uri(String),
    /// Contents of a .torrent file.
    Bytes(Vec<u8>),
}

impl Source {
    fn display_name(&self) -> String {
        match self {
            Source::Uri(u) => {
                if let Ok(m) = librqbit::Magnet::parse(u)
                    && let Some(name) = m.name
                {
                    return name;
                }
                u.chars().take(80).collect()
            }
            Source::Bytes(_) => "torrent file".into(),
        }
    }

    /// The local .torrent file this source points to, if it is one.
    pub fn local_torrent_file(&self) -> Option<PathBuf> {
        let Source::Uri(u) = self else {
            return None;
        };
        let u = u.trim();
        let path = Path::new(u.strip_prefix("file://").unwrap_or(u));
        let is_torrent = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("torrent"));
        (path.is_absolute() && is_torrent).then(|| path.to_path_buf())
    }

    fn is_magnet(&self) -> bool {
        matches!(self, Source::Uri(u) if u.starts_with("magnet:") || (u.len() == 40 && u.chars().all(|c| c.is_ascii_hexdigit())))
    }
}

#[derive(Clone, Debug, Default)]
pub struct AddOptions {
    /// Download folder; the default from settings when `None`.
    pub download_dir: Option<PathBuf>,
    /// Indices of files to download; all when `None`.
    pub only_files: Option<Vec<usize>>,
    /// Start paused; follows the "start added torrents" setting when `None`.
    pub paused: Option<bool>,
    pub initial_peers: Vec<SocketAddr>,
    /// Delete the .torrent file once the torrent is added; follows the
    /// "delete .torrent files" setting when `None`. Only applies when the
    /// source is a local file path.
    pub delete_torrent_file: Option<bool>,
}

/// What the "add torrent" dialog shows before the torrent is added.
#[derive(Clone, Debug)]
pub struct Preview {
    pub name: String,
    pub info_hash: String,
    pub files: Vec<(String, u64)>,
    pub total_size: u64,
    pub torrent_bytes: Vec<u8>,
    pub seen_peers: Vec<SocketAddr>,
    pub already_added: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueueMove {
    Top,
    Up,
    Down,
    Bottom,
}

// ---------------------------------------------------------------------------
// Internal bookkeeping
// ---------------------------------------------------------------------------

/// Data we keep per torrent in addition to librqbit's own session database.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
struct Extra {
    added: i64,
    done_date: Option<i64>,
    /// The user stopped this torrent (or it reached its seed limit).
    stopped: bool,
    /// Started with "Start now": ignores the download queue.
    force_start: bool,
    queue_pos: u64,
    /// Uploaded bytes over the torrent's lifetime (librqbit counts per run only).
    uploaded_ever: u64,
    ratio_mode: RatioMode,
    #[serde(skip)]
    rt: Runtime,
}

impl Default for Extra {
    fn default() -> Self {
        Self {
            added: unix_now(),
            done_date: None,
            stopped: false,
            force_start: false,
            queue_pos: 0,
            uploaded_ever: 0,
            ratio_mode: RatioMode::Global,
            rt: Runtime::default(),
        }
    }
}

#[derive(Clone, Debug, Default)]
struct Runtime {
    last_uploaded: Option<u64>,
    last_activity: Option<Instant>,
    queued: bool,
    was_finished: Option<bool>,
}

struct PendingAdd {
    key: u64,
    name: String,
    info_hash: String,
    abort: tokio::task::AbortHandle,
}

pub struct Engine {
    session: Arc<Session>,
    api: Api,
    settings: RwLock<Settings>,
    extras: Mutex<HashMap<String, Extra>>,
    extras_dirty: AtomicBool,
    pending: Mutex<Vec<PendingAdd>>,
    next_pending_key: std::sync::atomic::AtomicU64,
    messages: Mutex<Vec<String>>,
    restart_required: AtomicBool,
    focus_requested: AtomicBool,
    schedule_state: Mutex<Option<bool>>,
    watch_seen: Mutex<HashSet<PathBuf>>,
    /// Items handed over by another launch of the app; `None` when no GUI runs.
    gui_inbox: Mutex<Option<Vec<String>>>,
    started: Instant,
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn hash_of(h: &ManagedTorrent) -> String {
    h.info_hash().as_string()
}

fn kib_limit(enabled: bool, kib: u32) -> Option<NonZeroU32> {
    if !enabled {
        return None;
    }
    NonZeroU32::new(kib.saturating_mul(1024))
}

/// librqbit puts multi-file torrents in a sub-folder named after the torrent when
/// it picks the folder itself. Do the same when we pick the folder explicitly.
/// Refuse torrents whose top-level file or folder could take over the user's
/// account: hidden names (".bashrc", ".config", ...), and "bin" when
/// downloading straight into the home folder, since many distributions put
/// ~/bin on the PATH.
fn check_top_level_name(p: &Preview, dir: &Path) -> anyhow::Result<()> {
    let top = if p.files.len() < 2 {
        p.files.first().map(|f| f.0.as_str()).unwrap_or(&p.name)
    } else {
        &p.name
    };
    if top.starts_with('.') {
        bail!("refusing to add \"{top}\": its name starts with a dot (a hidden file)");
    }
    let is_home = dirs::home_dir().is_some_and(|h| same_dir(&h, dir));
    if is_home && top == "bin" {
        bail!("refusing to add \"bin\" to your home folder; choose another download folder");
    }
    Ok(())
}

fn same_dir(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn subfolder_for(name: &str, file_count: usize, info_hash: &str) -> Option<PathBuf> {
    if file_count < 2 {
        return None;
    }
    let p = PathBuf::from(name);
    let safe = !name.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)));
    Some(if safe { p } else { PathBuf::from(info_hash) })
}

impl Engine {
    /// Start the BitTorrent session and the background maintenance loop.
    pub async fn launch(settings: Settings) -> anyhow::Result<Arc<Engine>> {
        std::fs::create_dir_all(&settings.download_dir).with_context(|| {
            format!(
                "error creating download folder {}",
                settings.download_dir.display()
            )
        })?;
        settings::create_private_dir(&paths::session_dir())?;
        if let Err(e) = librqbit::try_increase_nofile_limit() {
            debug!("could not raise open-file limit: {e:#}");
        }

        let session = match Session::new_with_opts(
            settings.download_dir.clone(),
            session_options(&settings, settings.peer_port),
        )
        .await
        {
            Ok(s) => s,
            Err(e) => {
                warn!(
                    "could not start on port {} ({e:#}); retrying with a random port",
                    settings.peer_port
                );
                Session::new_with_opts(settings.download_dir.clone(), session_options(&settings, 0))
                    .await
                    .context("error starting BitTorrent session")?
            }
        };
        info!(
            listen = ?session.listen_addr(),
            "BitTorrent session started"
        );

        let extras: HashMap<String, Extra> = match std::fs::read(paths::extras_file()) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|e| {
                warn!(
                    "ignoring unreadable {}: {e}",
                    paths::extras_file().display()
                );
                HashMap::new()
            }),
            Err(_) => HashMap::new(),
        };

        let engine = Arc::new(Engine {
            api: Api::new(session.clone(), None),
            session,
            settings: RwLock::new(settings),
            extras: Mutex::new(extras),
            extras_dirty: AtomicBool::new(false),
            pending: Mutex::new(Vec::new()),
            next_pending_key: Default::default(),
            messages: Mutex::new(Vec::new()),
            restart_required: AtomicBool::new(false),
            focus_requested: AtomicBool::new(false),
            schedule_state: Mutex::new(None),
            watch_seen: Mutex::new(HashSet::new()),
            gui_inbox: Mutex::new(None),
            started: Instant::now(),
        });
        engine.apply_speed_limits();

        let e = engine.clone();
        tokio::spawn(async move { e.run_loop().await });
        Ok(engine)
    }

    /// Save state and stop the session.
    pub async fn shutdown(&self) {
        self.save_extras();
        self.session.stop().await;
    }

    // -----------------------------------------------------------------------
    // Settings
    // -----------------------------------------------------------------------

    pub fn settings(&self) -> Settings {
        self.settings.read().unwrap().clone()
    }

    pub fn update_settings(&self, new: Settings) -> anyhow::Result<()> {
        {
            let mut cur = self.settings.write().unwrap();
            if cur.restart_required_vs(&new) {
                self.restart_required.store(true, Ordering::Relaxed);
            }
            if cur.alt_speed_schedule_enabled != new.alt_speed_schedule_enabled
                || cur.alt_speed_begin != new.alt_speed_begin
                || cur.alt_speed_end != new.alt_speed_end
                || cur.alt_speed_days != new.alt_speed_days
            {
                *self.schedule_state.lock().unwrap() = None;
            }
            *cur = new.clone();
        }
        self.apply_speed_limits();
        new.save()
    }

    pub fn set_alt_speed(&self, enabled: bool) -> anyhow::Result<()> {
        let mut s = self.settings();
        s.alt_speed_enabled = enabled;
        self.update_settings(s)
    }

    fn apply_speed_limits(&self) {
        let s = self.settings.read().unwrap();
        let (down, up) = if s.alt_speed_enabled {
            (
                kib_limit(true, s.alt_speed_down),
                kib_limit(true, s.alt_speed_up),
            )
        } else {
            (
                kib_limit(s.speed_limit_down_enabled, s.speed_limit_down),
                kib_limit(s.speed_limit_up_enabled, s.speed_limit_up),
            )
        };
        let rl = &self.session.ratelimits;
        if rl.get_download_bps() != down {
            rl.set_download_bps(down);
        }
        if rl.get_upload_bps() != up {
            rl.set_upload_bps(up);
        }
    }

    // -----------------------------------------------------------------------
    // UI helpers
    // -----------------------------------------------------------------------

    /// Ask the GUI (if any) to bring its window to the front.
    pub fn request_focus(&self) {
        self.focus_requested.store(true, Ordering::Relaxed);
    }

    pub fn take_focus_request(&self) -> bool {
        self.focus_requested.swap(false, Ordering::Relaxed)
    }

    /// Called by the GUI so that forwarded items go to its "add" dialog.
    pub fn attach_gui(&self) {
        *self.gui_inbox.lock().unwrap() = Some(Vec::new());
    }

    /// Give items to the GUI. Returns them back when no GUI is attached.
    pub fn offer_to_gui(&self, uris: Vec<String>) -> Result<(), Vec<String>> {
        match self.gui_inbox.lock().unwrap().as_mut() {
            Some(inbox) => {
                inbox.extend(uris);
                self.request_focus();
                Ok(())
            }
            None => Err(uris),
        }
    }

    pub fn take_gui_inbox(&self) -> Vec<String> {
        self.gui_inbox
            .lock()
            .unwrap()
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub fn push_message(&self, msg: impl Into<String>) {
        let msg = msg.into();
        warn!("{msg}");
        let mut m = self.messages.lock().unwrap();
        m.push(msg);
        let len = m.len();
        if len > MAX_MESSAGES {
            m.drain(..len - MAX_MESSAGES);
        }
    }

    pub fn take_messages(&self) -> Vec<String> {
        std::mem::take(&mut *self.messages.lock().unwrap())
    }

    // -----------------------------------------------------------------------
    // Queries
    // -----------------------------------------------------------------------

    fn handles(&self) -> Vec<(usize, Handle)> {
        self.session
            .with_torrents(|it| it.map(|(id, h)| (id, h.clone())).collect())
    }

    fn handle(&self, id: usize) -> anyhow::Result<Handle> {
        self.session
            .get(TorrentIdOrHash::Id(id))
            .ok_or_else(|| anyhow!("no torrent with id {id}"))
    }

    pub fn session_info(&self) -> SessionInfo {
        let stats = self.session.stats_snapshot();
        let rows = self.torrents();
        SessionInfo {
            version: env!("CARGO_PKG_VERSION").into(),
            down_bps: stats.download_speed.as_bytes(),
            up_bps: stats.upload_speed.as_bytes(),
            alt_speed_enabled: self.settings.read().unwrap().alt_speed_enabled,
            torrents: rows.len(),
            active: rows.iter().filter(|r| r.status.is_active()).count(),
            listen_port: self.session.announce_port(),
            dht_nodes: self
                .session
                .get_dht()
                .map(|d| d.stats().routing_table_size + d.stats().routing_table_size_v6),
            restart_required: self.restart_required.load(Ordering::Relaxed),
            uptime_secs: self.started.elapsed().as_secs(),
            download_dir: self
                .settings
                .read()
                .unwrap()
                .download_dir
                .display()
                .to_string(),
        }
    }

    /// All torrents, including magnet links still fetching metadata.
    pub fn torrents(&self) -> Vec<TorrentRow> {
        let handles = self.handles();
        let extras = self.extras.lock().unwrap();
        let mut rows: Vec<TorrentRow> = handles
            .iter()
            .map(|(id, h)| make_row(*id, h, extras.get(&hash_of(h))))
            .collect();
        drop(extras);
        rows.sort_by_key(|r| (r.queue_pos, r.id));
        let default_dir = self
            .settings
            .read()
            .unwrap()
            .download_dir
            .display()
            .to_string();
        for p in self.pending.lock().unwrap().iter() {
            rows.push(TorrentRow {
                id: None,
                info_hash: p.info_hash.clone(),
                name: p.name.clone(),
                status: Status::Metadata,
                error: None,
                tracker_error: None,
                progress: 0.0,
                have_bytes: 0,
                total_bytes: 0,
                uploaded_bytes: 0,
                ratio: 0.0,
                down_bps: 0,
                up_bps: 0,
                eta_secs: None,
                peers: 0,
                seeds: 0,
                peers_known: 0,
                queue_pos: u64::MAX,
                added: unix_now(),
                done_date: None,
                download_dir: default_dir.clone(),
            });
        }
        rows
    }

    pub fn details(&self, id: usize) -> anyhow::Result<TorrentDetails> {
        let h = self.handle(id)?;
        let extra = self.extras.lock().unwrap().get(&hash_of(&h)).cloned();
        let row = make_row(id, &h, extra.as_ref());
        let stats = h.stats();
        let only_files: Option<HashSet<usize>> = h.only_files().map(|v| v.into_iter().collect());

        let (files, piece_count, piece_size, comment, created_by, creation_date) = h
            .with_metadata(|m| {
                let files = m
                    .file_infos
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| !f.attrs.padding)
                    .map(|(i, f)| FileRow {
                        index: i,
                        path: f.relative_filename.display().to_string(),
                        size: f.len,
                        have: stats.file_progress.get(i).copied().unwrap_or(0),
                        wanted: only_files.as_ref().is_none_or(|s| s.contains(&i)),
                    })
                    .collect::<Vec<_>>();
                let lengths = m.info.lengths();
                let (mut comment, mut created_by, mut creation_date) = (None, None, None);
                if let Ok(t) = librqbit::torrent_from_bytes(&m.torrent_bytes) {
                    let s = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
                    comment = t.comment.as_ref().map(|b| s(b.as_ref()));
                    created_by = t.created_by.as_ref().map(|b| s(b.as_ref()));
                    creation_date = t.creation_date.map(|d| d as i64);
                }
                (
                    files,
                    lengths.total_pieces(),
                    lengths.default_piece_length(),
                    comment,
                    created_by,
                    creation_date,
                )
            })
            .unwrap_or_default();

        let mut trackers: Vec<String> = h.shared().trackers.iter().map(|u| u.to_string()).collect();
        trackers.sort();
        let mut tracker_states = trackers::states(&row.info_hash);

        let peers = match self
            .api
            .api_peer_stats(TorrentIdOrHash::Id(id), PeerStatsFilter::default())
        {
            Ok(snap) => {
                let mut v: Vec<PeerRow> = snap
                    .peers
                    .iter()
                    .map(|(addr, p)| PeerRow {
                        addr: addr.clone(),
                        client: p.client_name.clone(),
                        state: p.state.to_string(),
                        transport: serde_json::to_value(p.conn_kind)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_default(),
                        downloaded: p.counters.fetched_bytes,
                        uploaded: p.counters.uploaded_bytes,
                    })
                    .collect();
                v.sort_by_key(|p| std::cmp::Reverse(p.downloaded + p.uploaded));
                v
            }
            Err(_) => Vec::new(),
        };

        Ok(TorrentDetails {
            magnet: magnet_link(&row.info_hash, &row.name, &trackers),
            comment: comment.filter(|c| !c.is_empty()),
            created_by: created_by.filter(|c| !c.is_empty()),
            creation_date,
            piece_count,
            piece_size,
            files,
            trackers: trackers
                .into_iter()
                .map(|url| TrackerRow {
                    state: tracker_states.remove(&url),
                    url,
                })
                .collect(),
            peers,
            ratio_mode: extra.map(|e| e.ratio_mode).unwrap_or_default(),
            row,
        })
    }

    // -----------------------------------------------------------------------
    // Adding torrents
    // -----------------------------------------------------------------------

    fn is_managed(&self, info_hash: &str) -> bool {
        self.handles().iter().any(|(_, h)| hash_of(h) == info_hash)
    }

    /// Read a torrent's file list without adding it. For magnet links this
    /// fetches the metadata from peers, which can take a while.
    pub async fn preview(&self, source: Source) -> anyhow::Result<Preview> {
        let add = to_add_torrent(&source)?;
        let resp = self
            .session
            .add_torrent(
                add,
                Some(AddTorrentOptions {
                    list_only: true,
                    ..Default::default()
                }),
            )
            .await?;
        let AddTorrentResponse::ListOnly(r) = resp else {
            bail!("unexpected response from session");
        };
        let info_hash = r.info_hash.as_string();
        let name = r
            .info
            .name()
            .map(|n| n.into_owned())
            .unwrap_or_else(|| info_hash.clone());
        let files: Vec<(String, u64)> = r
            .info
            .iter_file_details()
            .map(|fd| (fd.filename.to_pathbuf().display().to_string(), fd.len))
            .collect();
        Ok(Preview {
            total_size: files.iter().map(|f| f.1).sum(),
            already_added: self.is_managed(&info_hash),
            name,
            info_hash,
            files,
            torrent_bytes: r.torrent_bytes.to_vec(),
            seen_peers: r.seen_peers,
        })
    }

    /// Add a torrent and wait until it is in the session. For magnet links this
    /// waits for metadata; see [`Engine::add_in_background`].
    pub async fn add(self: &Arc<Self>, source: Source, opts: AddOptions) -> anyhow::Result<usize> {
        let settings = self.settings();
        let dir = opts
            .download_dir
            .clone()
            .unwrap_or_else(|| settings.download_dir.clone());
        let paused = opts.paused.unwrap_or(!settings.start_added_torrents);
        let delete_file = source.local_torrent_file().filter(|_| {
            opts.delete_torrent_file
                .unwrap_or(settings.delete_torrent_files)
        });

        // Read the file list first: it decides the sub-folder (librqbit only
        // picks one itself for its default folder) and lets us refuse unsafe
        // names before anything touches the disk. For magnet links this fetches
        // the metadata; the add below then starts from the fetched bytes.
        let p = self.preview(source).await?;
        check_top_level_name(&p, &dir)?;
        let output_folder = match subfolder_for(&p.name, p.files.len(), &p.info_hash) {
            Some(sub) => dir.join(sub),
            None => dir.clone(),
        };
        let source = Source::Bytes(p.torrent_bytes);
        let output_folder = Some(output_folder.to_string_lossy().into_owned());
        let mut initial_peers = p.seen_peers;
        initial_peers.extend(opts.initial_peers.iter().copied());

        // Respect the download queue: start paused when there is no free slot;
        // the maintenance loop starts it later.
        let queue_full = !paused && settings.download_queue_enabled && {
            let rows = self.torrents();
            rows.iter()
                .filter(|r| matches!(r.status, Status::Downloading | Status::Checking))
                .count()
                >= settings.download_queue_size
        };

        let add = to_add_torrent(&source)?;
        let resp = self
            .session
            .add_torrent(
                add,
                Some(AddTorrentOptions {
                    paused: paused || queue_full,
                    overwrite: true,
                    only_files: opts.only_files.clone(),
                    output_folder,
                    initial_peers: (!initial_peers.is_empty()).then_some(initial_peers),
                    ..Default::default()
                }),
            )
            .await?;
        let (id, handle) = match resp {
            AddTorrentResponse::Added(id, h) => (id, h),
            AddTorrentResponse::AlreadyManaged(_, h) => {
                bail!(
                    "\"{}\" is already in the list",
                    h.name().unwrap_or_else(|| hash_of(&h))
                )
            }
            AddTorrentResponse::ListOnly(_) => bail!("unexpected list-only response"),
        };
        {
            let mut extras = self.extras.lock().unwrap();
            let pos = extras.values().map(|e| e.queue_pos).max().unwrap_or(0) + 1;
            let e = extras.entry(hash_of(&handle)).or_default();
            *e = Extra {
                queue_pos: pos,
                stopped: paused,
                rt: Runtime {
                    queued: queue_full,
                    ..Default::default()
                },
                ..Default::default()
            };
        }
        self.save_extras();
        // Only now that the torrent is in the session (which keeps its own
        // copy) is the original file no longer needed.
        if let Some(path) = delete_file {
            match std::fs::remove_file(&path) {
                Ok(()) => info!(?path, "deleted torrent file"),
                Err(e) => self.push_message(format!(
                    "Added, but could not delete {}: {e}",
                    path.display()
                )),
            }
        }
        if settings.notify_on_add {
            notify("Torrent added", &handle.name().unwrap_or_default());
        }
        info!(id, name = ?handle.name(), "added torrent");
        Ok(id)
    }

    /// Add without waiting. Magnet links show up as "Fetching metadata" rows
    /// until their metadata arrives. Errors go to the message list.
    pub fn add_in_background(self: &Arc<Self>, source: Source, opts: AddOptions) {
        let name = source.display_name();
        let info_hash = match &source {
            Source::Uri(u) => librqbit::Magnet::parse(u)
                .ok()
                .and_then(|m| m.as_id20())
                .map(|h| h.as_string())
                .unwrap_or_default(),
            Source::Bytes(_) => String::new(),
        };
        let is_magnet = source.is_magnet();
        let key = self.next_pending_key.fetch_add(1, Ordering::Relaxed);
        let row_name = if name.starts_with("magnet:") || name.len() == 40 {
            source_name_fallback(&info_hash, key)
        } else {
            name.clone()
        };
        let engine = self.clone();
        // Hold the lock while spawning so the task cannot remove its pending
        // entry before it was inserted.
        let mut pending = self.pending.lock().unwrap();
        let task = tokio::spawn(async move {
            let res = engine.add(source, opts).await;
            engine.pending.lock().unwrap().retain(|p| p.key != key);
            if let Err(e) = res {
                engine.push_message(format!("Could not add {name}: {e:#}"));
            }
        });
        if is_magnet {
            pending.push(PendingAdd {
                key,
                name: row_name,
                info_hash,
                abort: task.abort_handle(),
            });
        }
    }

    /// Cancel a magnet link that is still fetching metadata.
    pub fn cancel_pending(&self, info_hash: &str) {
        self.pending.lock().unwrap().retain(|p| {
            if p.info_hash == info_hash {
                p.abort.abort();
                false
            } else {
                true
            }
        });
    }

    // -----------------------------------------------------------------------
    // Torrent actions
    // -----------------------------------------------------------------------

    pub async fn stop(&self, ids: &[usize]) -> anyhow::Result<()> {
        for &id in ids {
            let h = self.handle(id)?;
            if let Some(e) = self.extras.lock().unwrap().get_mut(&hash_of(&h)) {
                e.stopped = true;
                e.force_start = false;
                e.rt.queued = false;
            }
            if !h.is_paused() {
                self.session.pause(&h).await.ok();
            }
        }
        self.save_extras();
        Ok(())
    }

    /// Start torrents. With `now`, they skip the download queue.
    pub async fn start(&self, ids: &[usize], now: bool) -> anyhow::Result<()> {
        for &id in ids {
            let h = self.handle(id)?;
            let in_error = matches!(h.stats().state, TorrentStatsState::Error);
            {
                let mut extras = self.extras.lock().unwrap();
                let e = extras.entry(hash_of(&h)).or_default();
                e.stopped = false;
                e.force_start = now;
                e.rt.last_activity = Some(Instant::now());
            }
            if in_error {
                // Restart after an error (e.g. a missing disk that is back now).
                self.session.unpause(&h).await?;
            }
        }
        self.save_extras();
        self.enforce_queue().await;
        Ok(())
    }

    pub async fn start_all(&self) -> anyhow::Result<()> {
        let ids: Vec<usize> = self.handles().into_iter().map(|(id, _)| id).collect();
        self.start(&ids, false).await
    }

    pub async fn stop_all(&self) -> anyhow::Result<()> {
        let ids: Vec<usize> = self.handles().into_iter().map(|(id, _)| id).collect();
        self.stop(&ids).await
    }

    pub async fn remove(&self, ids: &[usize], delete_data: bool) -> anyhow::Result<()> {
        for &id in ids {
            let h = self.handle(id)?;
            let key = hash_of(&h);
            self.session
                .delete(TorrentIdOrHash::Id(id), delete_data)
                .await
                .with_context(|| format!("error removing torrent {id}"))?;
            self.extras.lock().unwrap().remove(&key);
        }
        self.save_extras();
        Ok(())
    }

    /// Re-check the downloaded data against the piece hashes.
    pub async fn verify(self: &Arc<Self>, id: usize) -> anyhow::Result<usize> {
        let h = self.handle(id)?;
        let torrent_bytes = h
            .with_metadata(|m| m.torrent_bytes.to_vec())
            .context("torrent has no metadata yet")?;
        let output_folder = h.output_folder().to_string_lossy().into_owned();
        let only_files = h.only_files();
        let paused = h.is_paused();
        let key = hash_of(&h);
        let extra = self.extras.lock().unwrap().get(&key).cloned();

        self.session.delete(TorrentIdOrHash::Id(id), false).await?;
        let resp = self
            .session
            .add_torrent(
                AddTorrent::from_bytes(torrent_bytes),
                Some(AddTorrentOptions {
                    paused,
                    overwrite: true,
                    only_files,
                    output_folder: Some(output_folder),
                    // Keep the same id so the GUI selection and CLI ids stay valid.
                    preferred_id: Some(id),
                    ..Default::default()
                }),
            )
            .await?;
        let new_id = match resp {
            AddTorrentResponse::Added(id, _) | AddTorrentResponse::AlreadyManaged(id, _) => id,
            AddTorrentResponse::ListOnly(_) => bail!("unexpected list-only response"),
        };
        if let Some(mut e) = extra {
            e.rt = Runtime::default();
            self.extras.lock().unwrap().insert(key, e);
        }
        self.save_extras();
        Ok(new_id)
    }

    /// Choose which files to download.
    pub async fn set_wanted_files(&self, id: usize, wanted: &HashSet<usize>) -> anyhow::Result<()> {
        if wanted.is_empty() {
            bail!("select at least one file; stop the torrent to download nothing");
        }
        let h = self.handle(id)?;
        self.session.update_only_files(&h, wanted).await
    }

    pub fn set_ratio_mode(&self, id: usize, mode: RatioMode) -> anyhow::Result<()> {
        let h = self.handle(id)?;
        self.extras
            .lock()
            .unwrap()
            .entry(hash_of(&h))
            .or_default()
            .ratio_mode = mode;
        self.save_extras();
        Ok(())
    }

    pub async fn move_in_queue(&self, ids: &[usize], mv: QueueMove) -> anyhow::Result<()> {
        let selected: HashSet<String> = ids
            .iter()
            .filter_map(|id| self.handle(*id).ok())
            .map(|h| hash_of(&h))
            .collect();
        {
            let mut extras = self.extras.lock().unwrap();
            let mut order: Vec<(String, u64)> = extras
                .iter()
                .map(|(k, e)| (k.clone(), e.queue_pos))
                .collect();
            order.sort_by_key(|(_, p)| *p);
            let mut keys: Vec<String> = order.into_iter().map(|(k, _)| k).collect();
            match mv {
                QueueMove::Top | QueueMove::Bottom => {
                    let (sel, rest): (Vec<String>, Vec<String>) =
                        keys.into_iter().partition(|k| selected.contains(k));
                    keys = if mv == QueueMove::Top {
                        sel.into_iter().chain(rest).collect()
                    } else {
                        rest.into_iter().chain(sel).collect()
                    };
                }
                QueueMove::Up => {
                    for i in 1..keys.len() {
                        if selected.contains(&keys[i]) && !selected.contains(&keys[i - 1]) {
                            keys.swap(i, i - 1);
                        }
                    }
                }
                QueueMove::Down => {
                    for i in (0..keys.len().saturating_sub(1)).rev() {
                        if selected.contains(&keys[i]) && !selected.contains(&keys[i + 1]) {
                            keys.swap(i, i + 1);
                        }
                    }
                }
            }
            for (pos, k) in keys.iter().enumerate() {
                if let Some(e) = extras.get_mut(k) {
                    e.queue_pos = pos as u64 + 1;
                }
            }
        }
        self.save_extras();
        self.enforce_queue().await;
        Ok(())
    }

    /// Create a .torrent file. With `seed`, also add it to the session to seed.
    pub async fn create_torrent(
        &self,
        path: &Path,
        trackers: Vec<String>,
        piece_size: Option<u32>,
        output: &Path,
        seed: bool,
    ) -> anyhow::Result<String> {
        let opts = CreateTorrentOptions {
            name: None,
            trackers,
            piece_length: piece_size,
        };
        let result = if seed {
            let (r, _handle) = self
                .session
                .create_and_serve_torrent(path, opts)
                .await
                .map_err(|e| anyhow!("{e}"))?;
            r
        } else {
            create_torrent_file(path, opts).await?
        };
        let bytes = result.as_bytes()?;
        std::fs::write(output, &bytes)
            .with_context(|| format!("error writing {}", output.display()))?;
        Ok(result.as_magnet().to_string())
    }

    // -----------------------------------------------------------------------
    // Background maintenance
    // -----------------------------------------------------------------------

    async fn run_loop(self: Arc<Self>) {
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_save = Instant::now();
        let mut ticks: u64 = 0;
        loop {
            interval.tick().await;
            ticks += 1;
            self.update_schedule();
            self.apply_speed_limits();
            self.update_accounting().await;
            self.enforce_queue().await;
            if ticks % WATCH_EVERY_TICKS == 1 {
                self.scan_watch_dir();
            }
            if last_save.elapsed() >= SAVE_EVERY && self.extras_dirty.load(Ordering::Relaxed) {
                self.save_extras();
                last_save = Instant::now();
            }
        }
    }

    fn update_schedule(&self) {
        let (enabled, active) = {
            let s = self.settings.read().unwrap();
            if !s.alt_speed_schedule_enabled {
                (false, false)
            } else {
                use chrono::{Datelike, Timelike};
                let now = chrono::Local::now();
                let active = s.alt_schedule_active_at(
                    now.weekday().num_days_from_sunday(),
                    now.hour() * 60 + now.minute(),
                );
                (true, active)
            }
        };
        let mut state = self.schedule_state.lock().unwrap();
        if !enabled {
            *state = None;
            return;
        }
        // Only switch at schedule boundaries, so a manual toggle sticks until the next one.
        if *state != Some(active) {
            *state = Some(active);
            drop(state);
            if let Err(e) = self.set_alt_speed(active) {
                warn!("error saving settings: {e:#}");
            }
        }
    }

    /// Track lifetime upload, completion, and seed limits.
    async fn update_accounting(&self) {
        let settings = self.settings();
        let now = Instant::now();
        let mut completed = Vec::new();
        let mut to_stop = Vec::new();
        {
            let handles = self.handles();
            let mut extras = self.extras.lock().unwrap();
            let mut max_pos = extras.values().map(|e| e.queue_pos).max().unwrap_or(0);
            for (_, h) in &handles {
                let st = h.stats();
                let e = extras.entry(hash_of(h)).or_insert_with(|| {
                    max_pos += 1;
                    Extra {
                        queue_pos: max_pos,
                        stopped: h.is_paused(),
                        ..Default::default()
                    }
                });

                // librqbit's upload counter restarts with every pause/resume.
                if let Some(last) = e.rt.last_uploaded {
                    let delta = st
                        .uploaded_bytes
                        .checked_sub(last)
                        .unwrap_or(st.uploaded_bytes);
                    if delta > 0 {
                        e.uploaded_ever += delta;
                        e.rt.last_activity = Some(now);
                        self.extras_dirty.store(true, Ordering::Relaxed);
                    }
                }
                e.rt.last_uploaded = Some(st.uploaded_bytes);

                let settled = matches!(
                    st.state,
                    TorrentStatsState::Live | TorrentStatsState::Paused
                );
                if settled {
                    if st.finished && e.rt.was_finished == Some(false) {
                        e.done_date = Some(unix_now());
                        e.force_start = false;
                        completed.push(h.name().unwrap_or_default());
                        self.extras_dirty.store(true, Ordering::Relaxed);
                    }
                    if st.finished && e.done_date.is_none() {
                        e.done_date = Some(unix_now());
                    }
                    e.rt.was_finished = Some(st.finished);
                }

                // Seed limits.
                if st.finished && !e.stopped && matches!(st.state, TorrentStatsState::Live) {
                    let limit = match e.ratio_mode {
                        RatioMode::Global => {
                            settings.ratio_limit_enabled.then_some(settings.ratio_limit)
                        }
                        RatioMode::Unlimited => None,
                        RatioMode::Custom(r) => Some(r),
                    };
                    let ratio = ratio_of(e.uploaded_ever, st.progress_bytes);
                    let idle = settings.idle_seeding_limit_enabled
                        && now.duration_since(*e.rt.last_activity.get_or_insert(now))
                            >= Duration::from_secs(
                                u64::from(settings.idle_seeding_limit_minutes) * 60,
                            );
                    if limit.is_some_and(|l| ratio >= l) || idle {
                        e.stopped = true;
                        to_stop.push(h.clone());
                        self.extras_dirty.store(true, Ordering::Relaxed);
                    }
                }
            }
        }
        for h in to_stop {
            info!(name = ?h.name(), "seed limit reached, stopping");
            self.session.pause(&h).await.ok();
        }
        if settings.notify_on_complete {
            for name in completed {
                notify("Download complete", &name);
            }
        }
    }

    /// Start and stop torrents so that the user's intent and the download queue hold.
    async fn enforce_queue(&self) {
        let settings = self.settings();
        let handles = self.handles();
        let mut to_pause = Vec::new();
        let mut to_resume = Vec::new();
        {
            let mut extras = self.extras.lock().unwrap();
            let mut candidates: Vec<(u64, Handle)> = Vec::new();
            let mut busy_slots = 0usize;
            for (_, h) in &handles {
                let Some(e) = extras.get_mut(&hash_of(h)) else {
                    continue;
                };
                let st = h.stats();
                match st.state {
                    TorrentStatsState::Error => {
                        e.rt.queued = false;
                    }
                    TorrentStatsState::Initializing { paused } => {
                        if !paused && !e.force_start && !e.stopped {
                            busy_slots += 1;
                        }
                    }
                    TorrentStatsState::Live | TorrentStatsState::Paused => {
                        let live = matches!(st.state, TorrentStatsState::Live);
                        if e.stopped {
                            e.rt.queued = false;
                            if live {
                                to_pause.push(h.clone());
                            }
                        } else if st.finished || e.force_start {
                            e.rt.queued = false;
                            if !live {
                                to_resume.push(h.clone());
                            }
                        } else {
                            candidates.push((e.queue_pos, h.clone()));
                        }
                    }
                }
            }
            candidates.sort_by_key(|(pos, _)| *pos);
            let slots = if settings.download_queue_enabled {
                settings.download_queue_size.saturating_sub(busy_slots)
            } else {
                usize::MAX
            };
            for (i, (_, h)) in candidates.into_iter().enumerate() {
                let live = !h.is_paused();
                let e = extras.get_mut(&hash_of(&h)).expect("checked above");
                if i < slots {
                    e.rt.queued = false;
                    if !live {
                        to_resume.push(h);
                    }
                } else {
                    e.rt.queued = true;
                    if live {
                        to_pause.push(h);
                    }
                }
            }
        }
        for h in to_pause {
            if let Err(e) = self.session.pause(&h).await {
                debug!("pause failed: {e:#}");
            }
        }
        for h in to_resume {
            if let Err(e) = self.session.unpause(&h).await {
                debug!("resume failed: {e:#}");
            }
        }
    }

    /// Add new .torrent files from the watch folder, then rename them to
    /// *.added, or delete them when the "delete .torrent files" setting is on.
    fn scan_watch_dir(self: &Arc<Self>) {
        let (enabled, dir, delete) = {
            let s = self.settings.read().unwrap();
            (
                s.watch_dir_enabled,
                s.watch_dir.clone(),
                s.delete_torrent_files,
            )
        };
        if !enabled {
            return;
        }
        // Forget files that are gone, so a new file with the same name is
        // picked up. A file that failed to add stays and is not retried.
        self.watch_seen.lock().unwrap().retain(|p| p.exists());
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_torrent = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("torrent"));
            if !is_torrent || !path.is_file() {
                continue;
            }
            if !self.watch_seen.lock().unwrap().insert(path.clone()) {
                continue;
            }
            // Add by path so the engine deletes the file only once the add
            // succeeded; a file that fails to add is left alone.
            if delete && let Some(p) = path.to_str() {
                info!(?path, "adding torrent from watch folder");
                self.add_in_background(
                    Source::Uri(p.to_owned()),
                    AddOptions {
                        delete_torrent_file: Some(true),
                        ..Default::default()
                    },
                );
                continue;
            }
            match std::fs::read(&path) {
                Ok(bytes) => {
                    info!(?path, "adding torrent from watch folder");
                    self.add_in_background(Source::Bytes(bytes), AddOptions::default());
                    let mut added = path.clone().into_os_string();
                    added.push(".added");
                    if let Err(e) = std::fs::rename(&path, &added) {
                        debug!(?path, "could not rename watched file: {e}");
                    }
                }
                Err(e) => warn!(?path, "could not read watched file: {e}"),
            }
        }
    }

    fn save_extras(&self) {
        let snapshot = self.extras.lock().unwrap().clone();
        match settings::write_json_atomic(&paths::extras_file(), &snapshot) {
            Ok(()) => self.extras_dirty.store(false, Ordering::Relaxed),
            Err(e) => warn!("error saving torrent data: {e:#}"),
        }
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn session_options(s: &Settings, port: u16) -> SessionOptions {
    SessionOptions {
        dht: s.dht_enabled.then(DhtSessionConfig::default),
        fastresume: true,
        persistence: Some(SessionPersistenceConfig::Json {
            folder: Some(paths::session_dir()),
        }),
        listen: Some(ListenerOptions {
            mode: if s.utp_enabled {
                ListenerMode::TcpAndUtp
            } else {
                ListenerMode::TcpOnly
            },
            listen_addr: (Ipv6Addr::UNSPECIFIED, port).into(),
            enable_upnp_port_forwarding: s.upnp_enabled,
            ..Default::default()
        }),
        ratelimits: LimitsConfig::default(),
        blocklist_url: (s.blocklist_enabled && !s.blocklist_url.trim().is_empty())
            .then(|| s.blocklist_url.trim().to_owned()),
        peer_limit: Some(s.peer_limit_per_torrent.max(1)),
        disable_local_service_discovery: !s.lsd_enabled,
        // Tell trackers and peers that this is Ferrent, not plain rqbit.
        client_name_and_version: Some(concat!("Ferrent/", env!("CARGO_PKG_VERSION")).to_owned()),
        peer_id: Some(librqbit::generate_azereus_style(*b"FE", own_version())),
        ..Default::default()
    }
}

fn own_version() -> (u8, u8, u8, u8) {
    let n = |s: &str| s.parse().unwrap_or(0);
    (
        n(env!("CARGO_PKG_VERSION_MAJOR")),
        n(env!("CARGO_PKG_VERSION_MINOR")),
        n(env!("CARGO_PKG_VERSION_PATCH")),
        0,
    )
}

fn to_add_torrent(source: &Source) -> anyhow::Result<AddTorrent<'_>> {
    match source {
        Source::Uri(u) => {
            let u = u.trim();
            let path = u.strip_prefix("file://").unwrap_or(u);
            if path == "-" {
                bail!("reading a torrent from standard input is not supported");
            }
            AddTorrent::from_cli_argument(path)
        }
        Source::Bytes(b) => Ok(AddTorrent::from_bytes(b.clone())),
    }
}

fn source_name_fallback(info_hash: &str, key: u64) -> String {
    if info_hash.is_empty() {
        format!("Magnet link #{key}")
    } else {
        info_hash.to_owned()
    }
}

fn ratio_of(uploaded: u64, have: u64) -> f64 {
    if have == 0 {
        if uploaded == 0 { 0.0 } else { f64::INFINITY }
    } else {
        uploaded as f64 / have as f64
    }
}

fn make_row(id: usize, h: &ManagedTorrent, extra: Option<&Extra>) -> TorrentRow {
    let st = h.stats();
    let default_extra = Extra::default();
    let e = extra.unwrap_or(&default_extra);

    let status = match st.state {
        TorrentStatsState::Initializing { .. } => Status::Checking,
        TorrentStatsState::Error => Status::Error,
        TorrentStatsState::Live if st.finished => Status::Seeding,
        TorrentStatsState::Live => Status::Downloading,
        TorrentStatsState::Paused if st.finished => Status::Finished,
        TorrentStatsState::Paused if e.rt.queued => Status::Queued,
        TorrentStatsState::Paused => Status::Stopped,
    };

    let (down_bps, up_bps, peers, seeds, peers_known) = match &st.live {
        Some(l) => {
            let p = &l.snapshot.peer_stats;
            (
                l.download_speed.as_bytes(),
                l.upload_speed.as_bytes(),
                p.live,
                p.live_seeders,
                p.seen,
            )
        }
        None => (0, 0, 0, 0, 0),
    };
    let remaining = st.total_bytes.saturating_sub(st.progress_bytes);
    let eta_secs = (status == Status::Downloading && down_bps > 0 && remaining > 0)
        .then(|| remaining / down_bps);
    let progress = if st.total_bytes == 0 {
        0.0
    } else {
        st.progress_bytes as f64 / st.total_bytes as f64
    };
    let uploaded = e.uploaded_ever.max(st.uploaded_bytes);

    TorrentRow {
        id: Some(id),
        info_hash: hash_of(h),
        name: h.name().unwrap_or_else(|| hash_of(h)),
        status,
        error: st.error.clone(),
        tracker_error: (status == Status::Downloading && peers == 0)
            .then(|| trackers::failure(&hash_of(h)))
            .flatten(),
        progress,
        have_bytes: st.progress_bytes,
        total_bytes: st.total_bytes,
        uploaded_bytes: uploaded,
        ratio: ratio_of(uploaded, st.progress_bytes),
        down_bps,
        up_bps,
        eta_secs,
        peers,
        seeds,
        peers_known,
        queue_pos: e.queue_pos,
        added: e.added,
        done_date: e.done_date,
        download_dir: h.output_folder().display().to_string(),
    }
}

pub fn magnet_link(info_hash: &str, name: &str, trackers: &[String]) -> String {
    let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
    let mut m = format!("magnet:?xt=urn:btih:{info_hash}");
    if !name.is_empty() && name != info_hash {
        m.push_str("&dn=");
        m.push_str(&enc(name));
    }
    for t in trackers {
        m.push_str("&tr=");
        m.push_str(&enc(t));
    }
    m
}

async fn create_torrent_file(
    path: &Path,
    opts: CreateTorrentOptions<'_>,
) -> anyhow::Result<librqbit::CreateTorrentResult> {
    let spawner = librqbit::spawn_utils::BlockingSpawner::new(4);
    librqbit::create_torrent(path, opts, &spawner).await
}

/// Show a desktop notification. Fails silently on systems without a notification daemon.
fn notify(summary: &str, body: &str) {
    // Notification servers may read the body as markup; torrent names are
    // chosen by strangers, so escape them.
    let body = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let summary = summary.to_owned();
    tokio::task::spawn_blocking(move || {
        let _ = notify_rust::Notification::new()
            .appname(crate::settings::APP_NAME)
            .summary(&summary)
            .body(&body)
            .icon("folder-download")
            .show();
    });
}

/// Create a .torrent without a running session (used by the CLI).
pub async fn create_torrent_offline(
    path: &Path,
    trackers: Vec<String>,
    piece_size: Option<u32>,
    output: &Path,
) -> anyhow::Result<String> {
    let result = create_torrent_file(
        path,
        CreateTorrentOptions {
            name: None,
            trackers,
            piece_length: piece_size,
        },
    )
    .await?;
    std::fs::write(output, result.as_bytes()?)
        .with_context(|| format!("error writing {}", output.display()))?;
    Ok(result.as_magnet().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn preview(name: &str, files: &[&str]) -> Preview {
        Preview {
            name: name.into(),
            info_hash: "00".repeat(20),
            files: files.iter().map(|f| (f.to_string(), 1)).collect(),
            total_size: files.len() as u64,
            torrent_bytes: Vec::new(),
            seen_peers: Vec::new(),
            already_added: false,
        }
    }

    #[test]
    fn finds_local_torrent_files() {
        let file = |u: &str| Source::Uri(u.into()).local_torrent_file();
        assert_eq!(
            file("/home/me/a.torrent"),
            Some("/home/me/a.torrent".into())
        );
        assert_eq!(
            file(" file:///tmp/B.TORRENT "),
            Some("/tmp/B.TORRENT".into())
        );
        assert_eq!(file("a.torrent"), None);
        assert_eq!(file("/home/me/notes.txt"), None);
        assert_eq!(file("https://example.org/a.torrent"), None);
        assert_eq!(
            file("magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567"),
            None
        );
        assert_eq!(Source::Bytes(vec![1]).local_torrent_file(), None);
    }

    #[test]
    fn refuses_dangerous_top_level_names() {
        let downloads = std::env::temp_dir();
        let home = dirs::home_dir().unwrap();
        assert!(check_top_level_name(&preview(".bashrc", &[".bashrc"]), &downloads).is_err());
        assert!(check_top_level_name(&preview(".config", &["a/b", "c"]), &downloads).is_err());
        assert!(check_top_level_name(&preview("album", &["a", "b"]), &downloads).is_ok());
        assert!(check_top_level_name(&preview("bin", &["ls", "cat"]), &downloads).is_ok());
        assert!(check_top_level_name(&preview("bin", &["ls", "cat"]), &home).is_err());
        assert!(check_top_level_name(&preview("movie.mkv", &["movie.mkv"]), &home).is_ok());
    }

    #[test]
    fn magnet_encoding() {
        let m = magnet_link("abc", "my file", &["udp://t.example:80/announce".into()]);
        assert_eq!(
            m,
            "magnet:?xt=urn:btih:abc&dn=my+file&tr=udp%3A%2F%2Ft.example%3A80%2Fannounce"
        );
    }

    #[test]
    fn subfolder_rules() {
        assert_eq!(subfolder_for("x", 1, "h"), None);
        assert_eq!(subfolder_for("x", 2, "h"), Some(PathBuf::from("x")));
        assert_eq!(subfolder_for("../evil", 2, "h"), Some(PathBuf::from("h")));
        assert_eq!(subfolder_for("/abs", 2, "h"), Some(PathBuf::from("h")));
    }

    #[test]
    fn ratios() {
        assert_eq!(ratio_of(0, 0), 0.0);
        assert!(ratio_of(5, 0).is_infinite());
        assert_eq!(ratio_of(50, 100), 0.5);
    }
}
