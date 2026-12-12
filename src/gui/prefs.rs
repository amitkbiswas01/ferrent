//! Preferences window.

use std::path::PathBuf;

use eframe::egui::{self, RichText};

use super::{App, FolderTarget, Msg};
use crate::settings::Settings;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Downloading,
    Seeding,
    Speed,
    Network,
    Remote,
    Desktop,
}

pub struct PrefsState {
    s: Settings,
    original: Settings,
    tab: Tab,
}

impl PrefsState {
    pub fn new(s: Settings) -> Self {
        Self {
            original: s.clone(),
            s,
            tab: Tab::Downloading,
        }
    }

    pub fn set_folder(&mut self, target: FolderTarget, path: PathBuf) {
        match target {
            FolderTarget::DownloadDir => self.s.download_dir = path,
            FolderTarget::WatchDir => self.s.watch_dir = path,
            FolderTarget::AddDialog(_) => {}
        }
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(p) = app.prefs.as_mut() else {
        return;
    };
    let mut open = true;
    let mut save = false;
    let mut cancel = false;
    let mut pick: Option<(FolderTarget, PathBuf)> = None;

    egui::Window::new("Preferences")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                for (t, label) in [
                    (Tab::Downloading, "Downloading"),
                    (Tab::Seeding, "Seeding"),
                    (Tab::Speed, "Speed"),
                    (Tab::Network, "Network"),
                    (Tab::Remote, "Remote"),
                    (Tab::Desktop, "Desktop"),
                ] {
                    ui.selectable_value(&mut p.tab, t, label);
                }
            });
            ui.separator();
            let s = &mut p.s;
            match p.tab {
                Tab::Downloading => {
                    folder_row(ui, "Save to:", &mut s.download_dir, || {
                        pick = Some((FolderTarget::DownloadDir, PathBuf::new()));
                    });
                    ui.checkbox(&mut s.start_added_torrents, "Start torrents when added");
                    ui.checkbox(
                        &mut s.show_add_dialog,
                        "Show the options dialog when adding (choose folder and files)",
                    );
                    ui.checkbox(&mut s.delete_torrent_files, "Delete .torrent files after adding them");
                    ui.add_space(6.0);
                    ui.checkbox(&mut s.watch_dir_enabled, "Automatically add .torrent files from a folder");
                    ui.add_enabled_ui(s.watch_dir_enabled, |ui| {
                        folder_row(ui, "Watch folder:", &mut s.watch_dir, || {
                            pick = Some((FolderTarget::WatchDir, PathBuf::new()));
                        });
                        let note = if s.delete_torrent_files {
                            "Added files are deleted."
                        } else {
                            "Added files are renamed to *.torrent.added."
                        };
                        ui.label(RichText::new(note).weak().small());
                    });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.download_queue_enabled, "Download at most");
                        ui.add_enabled(
                            s.download_queue_enabled,
                            egui::DragValue::new(&mut s.download_queue_size).range(1..=100),
                        );
                        ui.label("torrents at once; the rest wait in the queue");
                    });
                }
                Tab::Seeding => {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.ratio_limit_enabled, "Stop seeding at ratio");
                        ui.add_enabled(
                            s.ratio_limit_enabled,
                            egui::DragValue::new(&mut s.ratio_limit)
                                .range(0.1..=100.0)
                                .speed(0.05)
                                .fixed_decimals(2),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut s.idle_seeding_limit_enabled, "Stop seeding if idle for");
                        ui.add_enabled(
                            s.idle_seeding_limit_enabled,
                            egui::DragValue::new(&mut s.idle_seeding_limit_minutes)
                                .range(1..=10_000)
                                .suffix(" min"),
                        );
                    });
                    ui.label(
                        RichText::new("Each torrent can override the ratio in its Options tab.")
                            .weak()
                            .small(),
                    );
                }
                Tab::Speed => {
                    ui.label(RichText::new("Speed limits").strong());
                    limit_row(ui, "Download", &mut s.speed_limit_down_enabled, &mut s.speed_limit_down);
                    limit_row(ui, "Upload", &mut s.speed_limit_up_enabled, &mut s.speed_limit_up);
                    ui.add_space(8.0);
                    ui.label(RichText::new("🐢 Alternative speed limits").strong());
                    ui.label(
                        RichText::new("Override the normal limits, e.g. while you need the bandwidth.")
                            .weak()
                            .small(),
                    );
                    egui::Grid::new("alt-grid").num_columns(2).show(ui, |ui| {
                        ui.label("Download:");
                        ui.add(egui::DragValue::new(&mut s.alt_speed_down).range(1..=1_000_000).suffix(" KiB/s"));
                        ui.end_row();
                        ui.label("Upload:");
                        ui.add(egui::DragValue::new(&mut s.alt_speed_up).range(1..=1_000_000).suffix(" KiB/s"));
                        ui.end_row();
                    });
                    ui.checkbox(&mut s.alt_speed_schedule_enabled, "Turn on automatically on a schedule");
                    ui.add_enabled_ui(s.alt_speed_schedule_enabled, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("From");
                            time_input(ui, "begin", &mut s.alt_speed_begin);
                            ui.label("to");
                            time_input(ui, "end", &mut s.alt_speed_end);
                        });
                        ui.horizontal(|ui| {
                            for (i, d) in ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"].iter().enumerate() {
                                let mut on = s.alt_speed_days & (1 << i) != 0;
                                if ui.checkbox(&mut on, *d).changed() {
                                    s.alt_speed_days ^= 1 << i;
                                }
                            }
                        });
                    });
                }
                Tab::Network => {
                    ui.horizontal(|ui| {
                        ui.label("Incoming port:");
                        ui.add(egui::DragValue::new(&mut s.peer_port).range(1024..=65535));
                    });
                    ui.checkbox(&mut s.upnp_enabled, "Forward the port with UPnP");
                    ui.checkbox(&mut s.utp_enabled, "Enable µTP (UDP transport)");
                    ui.checkbox(&mut s.dht_enabled, "Use DHT to find peers");
                    ui.checkbox(&mut s.lsd_enabled, "Use local peer discovery (LAN)");
                    ui.horizontal(|ui| {
                        ui.label("Max peers per torrent:");
                        ui.add(egui::DragValue::new(&mut s.peer_limit_per_torrent).range(1..=1000));
                    });
                    ui.add_space(6.0);
                    ui.checkbox(&mut s.blocklist_enabled, "Block IPs from a blocklist");
                    ui.add_enabled(
                        s.blocklist_enabled,
                        egui::TextEdit::singleline(&mut s.blocklist_url)
                            .hint_text("https://… (P2P format: name:first-last, plain or .gz)")
                            .desired_width(f32::INFINITY),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Network settings take effect after restarting the app.")
                            .color(ui.visuals().warn_fg_color),
                    );
                }
                Tab::Remote => {
                    ui.label(
                        "The web UI and command-line tool talk to the app through this port.",
                    );
                    ui.horizontal(|ui| {
                        ui.label("Port:");
                        ui.add(egui::DragValue::new(&mut s.rpc_port).range(1024..=65535));
                        let url = format!("http://127.0.0.1:{}/", s.rpc_port);
                        if ui.link("Open web UI").clicked() {
                            super::open_external(&url);
                        }
                    });
                    ui.checkbox(&mut s.rpc_remote_access, "Allow access from other computers");
                    egui::Grid::new("auth-grid").num_columns(2).show(ui, |ui| {
                        ui.label("Username:");
                        ui.add(egui::TextEdit::singleline(&mut s.rpc_username).desired_width(200.0));
                        ui.end_row();
                        ui.label("Password:");
                        ui.add(
                            egui::TextEdit::singleline(&mut s.rpc_password)
                                .password(true)
                                .desired_width(200.0),
                        );
                        ui.end_row();
                    });
                    if s.rpc_remote_access && s.rpc_password.is_empty() {
                        ui.label(
                            RichText::new(
                                "Set a password to allow access from other computers. Without one, the web UI stays local-only.",
                            )
                            .color(ui.visuals().error_fg_color),
                        );
                    }
                    ui.label(
                        RichText::new(
                            "Without a password, only your own programs on this computer can connect. \
                             The password is sent unencrypted (HTTP); allow remote access only on trusted networks.",
                        )
                        .weak()
                        .small(),
                    );
                    ui.label(
                        RichText::new("Port and remote-access changes take effect after restarting the app.")
                            .color(ui.visuals().warn_fg_color),
                    );
                }
                Tab::Desktop => {
                    ui.checkbox(&mut s.notify_on_complete, "Notify when a download completes");
                    ui.checkbox(&mut s.notify_on_add, "Notify when a torrent is added");
                    ui.add_space(6.0);
                    ui.checkbox(&mut s.check_for_updates, "Check for updates when Ferrent starts");
                    ui.label(
                        RichText::new("Asks github.com for the latest release. You can also check from ☰ → Check for updates.")
                            .weak()
                            .small(),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(
                            "To open magnet links from your browser with this app, run:\n  ferrent install-desktop",
                        )
                        .weak(),
                    );
                }
            }
            ui.add_space(8.0);
            ui.separator();
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(p.s != p.original, egui::Button::new("Save"))
                    .clicked()
                {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });

    if let Some((target, _)) = pick {
        let start = match target {
            FolderTarget::WatchDir => p.s.watch_dir.clone(),
            _ => p.s.download_dir.clone(),
        };
        app.sp.blocking(move || {
            rfd::FileDialog::new()
                .set_directory(start)
                .pick_folder()
                .map(|path| Msg::Folder(target, path))
        });
    }
    if save {
        let s = p.s.clone();
        if let Err(e) = std::fs::create_dir_all(&s.download_dir) {
            app.toast(format!("Cannot use download folder: {e}"), true);
            return;
        }
        match app.engine.update_settings(s) {
            Ok(()) => {
                app.prefs = None;
                app.toast("Preferences saved", false);
                app.last_refresh = None;
            }
            Err(e) => app.toast(format!("Could not save preferences: {e:#}"), true),
        }
    } else if cancel || !open {
        app.prefs = None;
    }
}

fn folder_row(ui: &mut egui::Ui, label: &str, path: &mut PathBuf, on_browse: impl FnOnce()) {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut text = path.display().to_string();
        if ui
            .add(egui::TextEdit::singleline(&mut text).desired_width(320.0))
            .changed()
        {
            *path = PathBuf::from(text);
        }
        if ui.button("Browse…").clicked() {
            on_browse();
        }
    });
}

fn limit_row(ui: &mut egui::Ui, label: &str, enabled: &mut bool, kib: &mut u32) {
    ui.horizontal(|ui| {
        ui.checkbox(enabled, format!("{label} limit"));
        ui.add_enabled(
            *enabled,
            egui::DragValue::new(kib)
                .range(1..=1_000_000)
                .suffix(" KiB/s"),
        );
    });
}

/// Edit minutes-after-midnight as HH:MM.
fn time_input(ui: &mut egui::Ui, id: &str, minutes: &mut u32) {
    ui.push_id(id, |ui| {
        let mut h = *minutes / 60;
        let mut m = *minutes % 60;
        let a = ui.add(
            egui::DragValue::new(&mut h)
                .range(0..=23)
                .custom_formatter(|v, _| format!("{v:02}")),
        );
        ui.label(":");
        let b = ui.add(
            egui::DragValue::new(&mut m)
                .range(0..=59)
                .custom_formatter(|v, _| format!("{v:02}")),
        );
        if a.changed() || b.changed() {
            *minutes = h * 60 + m;
        }
    });
}
