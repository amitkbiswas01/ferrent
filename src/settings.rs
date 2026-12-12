//! Persistent user settings, stored as JSON in the XDG config directory.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

pub const APP_ID: &str = "ferrent";
pub const APP_NAME: &str = "Ferrent";

/// Default port for the local control API / web UI.
pub const DEFAULT_RPC_PORT: u16 = 9095;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    // --- Downloading ---
    pub download_dir: PathBuf,
    /// Start torrents as soon as they are added.
    pub start_added_torrents: bool,
    /// Show the "add torrent" dialog (folder + file selection) when adding from the GUI.
    pub show_add_dialog: bool,
    /// Delete a local .torrent file once its torrent is added. The "add"
    /// dialog can change this for each torrent.
    pub delete_torrent_files: bool,
    /// Automatically add .torrent files that appear in `watch_dir`.
    pub watch_dir_enabled: bool,
    pub watch_dir: PathBuf,
    /// Limit how many torrents download at the same time; the rest wait in the queue.
    pub download_queue_enabled: bool,
    pub download_queue_size: usize,

    // --- Seeding ---
    /// Stop seeding when the upload/download ratio reaches `ratio_limit`.
    pub ratio_limit_enabled: bool,
    pub ratio_limit: f64,
    /// Stop seeding when nothing was uploaded for this many minutes.
    pub idle_seeding_limit_enabled: bool,
    pub idle_seeding_limit_minutes: u32,

    // --- Speed (KiB/s) ---
    pub speed_limit_down_enabled: bool,
    pub speed_limit_down: u32,
    pub speed_limit_up_enabled: bool,
    pub speed_limit_up: u32,
    /// "Turtle mode": alternative speed limits.
    pub alt_speed_enabled: bool,
    pub alt_speed_down: u32,
    pub alt_speed_up: u32,
    /// Turn alternative speed limits on and off on a schedule.
    pub alt_speed_schedule_enabled: bool,
    /// Minutes after local midnight.
    pub alt_speed_begin: u32,
    pub alt_speed_end: u32,
    /// Bitmask of days, Sunday = 1, Monday = 2, ... Saturday = 64.
    pub alt_speed_days: u8,

    // --- Network (applied on restart) ---
    pub peer_port: u16,
    pub utp_enabled: bool,
    pub upnp_enabled: bool,
    pub dht_enabled: bool,
    pub lsd_enabled: bool,
    pub peer_limit_per_torrent: usize,
    pub blocklist_enabled: bool,
    pub blocklist_url: String,

    // --- Remote control / web UI ---
    pub rpc_port: u16,
    /// Listen on all interfaces instead of only 127.0.0.1.
    pub rpc_remote_access: bool,
    pub rpc_username: String,
    pub rpc_password: String,

    // --- Desktop ---
    pub notify_on_complete: bool,
    pub notify_on_add: bool,
    /// Ask GitHub for a newer release when the GUI starts.
    pub check_for_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let download_dir = dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            watch_dir: download_dir.clone(),
            download_dir,
            start_added_torrents: true,
            show_add_dialog: true,
            delete_torrent_files: false,
            watch_dir_enabled: false,
            download_queue_enabled: true,
            download_queue_size: 5,

            ratio_limit_enabled: false,
            ratio_limit: 2.0,
            idle_seeding_limit_enabled: false,
            idle_seeding_limit_minutes: 30,

            speed_limit_down_enabled: false,
            speed_limit_down: 1000,
            speed_limit_up_enabled: false,
            speed_limit_up: 200,
            alt_speed_enabled: false,
            alt_speed_down: 100,
            alt_speed_up: 20,
            alt_speed_schedule_enabled: false,
            alt_speed_begin: 9 * 60,
            alt_speed_end: 17 * 60,
            alt_speed_days: 0b0111_1111,

            peer_port: 51413,
            utp_enabled: true,
            upnp_enabled: true,
            dht_enabled: true,
            lsd_enabled: true,
            peer_limit_per_torrent: 60,
            blocklist_enabled: false,
            blocklist_url: String::new(),

            rpc_port: DEFAULT_RPC_PORT,
            rpc_remote_access: false,
            rpc_username: String::new(),
            rpc_password: String::new(),

            notify_on_complete: true,
            notify_on_add: false,
            check_for_updates: false,
        }
    }
}

impl Settings {
    /// Settings that only take effect after restarting the engine.
    pub fn restart_required_vs(&self, other: &Settings) -> bool {
        self.peer_port != other.peer_port
            || self.utp_enabled != other.utp_enabled
            || self.upnp_enabled != other.upnp_enabled
            || self.dht_enabled != other.dht_enabled
            || self.lsd_enabled != other.lsd_enabled
            || self.peer_limit_per_torrent != other.peer_limit_per_torrent
            || self.blocklist_enabled != other.blocklist_enabled
            || self.blocklist_url != other.blocklist_url
            || self.rpc_port != other.rpc_port
            || self.rpc_remote_access != other.rpc_remote_access
    }

    pub fn load() -> anyhow::Result<Self> {
        let path = paths::settings_file();
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .with_context(|| format!("error parsing {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("error reading {}", path.display())),
        }
    }

    pub fn save(&self) -> anyhow::Result<()> {
        write_json_atomic(&paths::settings_file(), self)
    }

    /// Whether the alternative-speed schedule is active at the given local time.
    pub fn alt_schedule_active_at(&self, weekday_from_sunday: u32, minute_of_day: u32) -> bool {
        let (begin, end) = (self.alt_speed_begin, self.alt_speed_end);
        let day_bit = |d: u32| self.alt_speed_days & (1 << (d % 7)) != 0;
        if begin == end {
            return false;
        }
        if begin < end {
            day_bit(weekday_from_sunday) && minute_of_day >= begin && minute_of_day < end
        } else {
            // Window crosses midnight: the part after midnight belongs to the previous day.
            (minute_of_day >= begin && day_bit(weekday_from_sunday))
                || (minute_of_day < end && day_bit(weekday_from_sunday + 6))
        }
    }
}

/// Create a folder (and missing parents) that only the owner can open.
/// Folders that already exist keep their permissions.
pub fn create_private_dir(path: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
        .with_context(|| format!("error creating {}", path.display()))
}

/// Write JSON to a temp file and rename, so a crash never leaves a half-written file.
///
/// Files are readable only by the owner (they may hold the web UI password),
/// and a new parent folder is created likewise.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    if let Some(parent) = path.parent() {
        create_private_dir(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    let data = serde_json::to_vec_pretty(value)?;
    let _ = std::fs::remove_file(&tmp);
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .with_context(|| format!("error writing {}", tmp.display()))?;
    f.write_all(&data)
        .and_then(|()| f.sync_all())
        .with_context(|| format!("error writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("error renaming to {}", path.display()))?;
    Ok(())
}

pub mod paths {
    use super::APP_ID;
    use std::path::PathBuf;

    pub fn config_dir() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from(".config"))
            .join(APP_ID)
    }

    pub fn data_dir() -> PathBuf {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from(".local/share"))
            .join(APP_ID)
    }

    pub fn settings_file() -> PathBuf {
        config_dir().join("settings.json")
    }

    /// librqbit's session database (torrent list + fast-resume data).
    pub fn session_dir() -> PathBuf {
        data_dir().join("session")
    }

    /// Our own per-torrent bookkeeping (queue position, ratio, dates...).
    pub fn extras_file() -> PathBuf {
        data_dir().join("torrents.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_files_are_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("settings-test-{}", std::process::id()));
        let path = dir.join("sub/settings.json");
        write_json_atomic(&path, &Settings::default()).unwrap();
        write_json_atomic(&path, &Settings::default()).unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn schedule_same_day_window() {
        let s = Settings {
            alt_speed_begin: 9 * 60,
            alt_speed_end: 17 * 60,
            alt_speed_days: 0b0011_1110, // Mon-Fri
            ..Default::default()
        };
        assert!(s.alt_schedule_active_at(1, 10 * 60)); // Monday 10:00
        assert!(!s.alt_schedule_active_at(1, 8 * 60)); // Monday 08:00
        assert!(!s.alt_schedule_active_at(0, 10 * 60)); // Sunday
        assert!(!s.alt_schedule_active_at(5, 17 * 60)); // Friday 17:00 is the end
    }

    #[test]
    fn schedule_overnight_window() {
        let s = Settings {
            alt_speed_begin: 22 * 60,
            alt_speed_end: 6 * 60,
            alt_speed_days: 0b0000_0010, // Monday only
            ..Default::default()
        };
        assert!(s.alt_schedule_active_at(1, 23 * 60)); // Monday 23:00
        assert!(s.alt_schedule_active_at(2, 5 * 60)); // Tuesday 05:00, started Monday
        assert!(!s.alt_schedule_active_at(2, 23 * 60)); // Tuesday night not selected
        assert!(!s.alt_schedule_active_at(1, 5 * 60)); // Monday 05:00 belongs to Sunday
    }
}
