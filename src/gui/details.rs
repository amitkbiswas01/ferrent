//! Details panel for the selected torrent: General, Files, Peers, Trackers, Options.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use egui_extras::{Column, TableBuilder};

use super::theme::{self, Fill};
use super::{App, cell, open_external};
use crate::engine::{RatioMode, TorrentDetails};
use crate::format;
use crate::trackers::TrackerState;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    General,
    Files,
    Peers,
    Trackers,
    Options,
}

#[derive(Default)]
pub struct DetailsState {
    tab: Tab,
    data: Option<TorrentDetails>,
    error: Option<String>,
    for_id: Option<usize>,
    fetched: Option<Instant>,
    /// Previous byte counters per peer, to compute speeds.
    peer_prev: HashMap<String, (u64, u64, Instant)>,
    peer_speed: HashMap<String, (u64, u64)>,
    custom_ratio: f64,
}

impl DetailsState {
    fn refresh(&mut self, app_engine: &crate::engine::Engine, id: usize) {
        if self.for_id != Some(id) {
            self.peer_prev.clear();
            self.peer_speed.clear();
            self.data = None;
        }
        match app_engine.details(id) {
            Ok(d) => {
                let now = Instant::now();
                let mut speeds = HashMap::new();
                for p in &d.peers {
                    if let Some((down, up, at)) = self.peer_prev.get(&p.addr) {
                        let secs = now.duration_since(*at).as_secs_f64().max(0.1);
                        speeds.insert(
                            p.addr.clone(),
                            (
                                (p.downloaded.saturating_sub(*down) as f64 / secs) as u64,
                                (p.uploaded.saturating_sub(*up) as f64 / secs) as u64,
                            ),
                        );
                    }
                }
                self.peer_prev = d
                    .peers
                    .iter()
                    .map(|p| (p.addr.clone(), (p.downloaded, p.uploaded, now)))
                    .collect();
                self.peer_speed = speeds;
                if self.for_id != Some(id) {
                    self.custom_ratio = match d.ratio_mode {
                        RatioMode::Custom(r) => r,
                        _ => 2.0,
                    };
                }
                self.data = Some(d);
                self.error = None;
            }
            Err(e) => {
                self.data = None;
                self.error = Some(format!("{e:#}"));
            }
        }
        self.for_id = Some(id);
        self.fetched = Some(Instant::now());
    }
}

pub fn show(app: &mut App, ui: &mut egui::Ui, id: usize) {
    let stale = app.details.for_id != Some(id)
        || app
            .details
            .fetched
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(1000));
    if stale {
        let engine = app.engine.clone();
        app.details.refresh(&engine, id);
    }

    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let tabs = [
            (Tab::General, "General"),
            (Tab::Files, "Files"),
            (Tab::Peers, "Peers"),
            (Tab::Trackers, "Trackers"),
            (Tab::Options, "Options"),
        ];
        for (t, label) in tabs {
            ui.selectable_value(&mut app.details.tab, t, label);
        }
    });
    ui.separator();

    let Some(d) = app.details.data.clone() else {
        if let Some(e) = &app.details.error {
            ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
        }
        return;
    };
    match app.details.tab {
        Tab::General => general(app, ui, &d),
        Tab::Files => files(app, ui, &d, id),
        Tab::Peers => peers(app, ui, &d),
        Tab::Trackers => trackers(ui, &d),
        Tab::Options => options(app, ui, &d, id),
    }
}

fn general(app: &mut App, ui: &mut egui::Ui, d: &TorrentDetails) {
    let r = &d.row;
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.columns(2, |cols| {
                egui::Grid::new("general-left")
                    .num_columns(2)
                    .spacing([16.0, 4.0])
                    .show(&mut cols[0], |ui| {
                        kv(ui, "Name", &r.name);
                        let mut status = r.status.label().to_string();
                        if let Some(e) = &r.error {
                            status = format!("{status}: {e}");
                        }
                        kv(ui, "Status", &status);
                        if let Some(e) = &r.tracker_error {
                            kv(ui, "Tracker error", e);
                        }
                        kv(
                            ui,
                            "Have",
                            &format!(
                                "{} of {} ({})",
                                format::size(r.have_bytes),
                                format::size(r.total_bytes),
                                format::percent(r.progress)
                            ),
                        );
                        kv(ui, "Uploaded", &format::size(r.uploaded_bytes));
                        kv(ui, "Ratio", &format::ratio(r.ratio));
                        kv(
                            ui,
                            "Speed",
                            &format!(
                                "⬇ {}   ⬆ {}",
                                format::speed_always(r.down_bps),
                                format::speed_always(r.up_bps)
                            ),
                        );
                        kv(ui, "Time left", &format::eta(r.eta_secs));
                        kv(
                            ui,
                            "Peers",
                            &format!(
                                "{} connected, {} seeds, {} known",
                                r.peers, r.seeds, r.peers_known
                            ),
                        );
                    });
                egui::Grid::new("general-right")
                    .num_columns(2)
                    .spacing([16.0, 4.0])
                    .show(&mut cols[1], |ui| {
                        ui.label(RichText::new("Location").weak());
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(&r.download_dir).truncate());
                            if ui.small_button("📂").on_hover_text("Open folder").clicked() {
                                open_external(&r.download_dir);
                            }
                        });
                        ui.end_row();
                        ui.label(RichText::new("Info hash").weak());
                        ui.horizontal(|ui| {
                            ui.monospace(&r.info_hash);
                            if ui.small_button("📋").on_hover_text("Copy").clicked() {
                                ui.ctx().copy_text(r.info_hash.clone());
                            }
                        });
                        ui.end_row();
                        ui.label(RichText::new("Magnet").weak());
                        if ui.small_button("📋 Copy magnet link").clicked() {
                            ui.ctx().copy_text(d.magnet.clone());
                            app.toast("Magnet link copied", false);
                        }
                        ui.end_row();
                        if d.piece_count > 0 {
                            kv(
                                ui,
                                "Pieces",
                                &format!(
                                    "{} × {}",
                                    d.piece_count,
                                    format::size(u64::from(d.piece_size))
                                ),
                            );
                        }
                        if let Some(c) = &d.comment {
                            kv(ui, "Comment", c);
                        }
                        if let Some(c) = &d.created_by {
                            kv(ui, "Created by", c);
                        }
                        if let Some(t) = d.creation_date {
                            kv(ui, "Created on", &format::date(t));
                        }
                        kv(ui, "Added", &format::date(r.added));
                        if let Some(t) = r.done_date {
                            kv(ui, "Completed", &format::date(t));
                        }
                    });
            });
        });
}

fn kv(ui: &mut egui::Ui, k: &str, v: &str) {
    ui.label(RichText::new(k).weak());
    ui.add(egui::Label::new(v).wrap());
    ui.end_row();
}

fn files(app: &mut App, ui: &mut egui::Ui, d: &TorrentDetails, id: usize) {
    let mut new_wanted: Option<HashSet<usize>> = None;
    let current: HashSet<usize> = d
        .files
        .iter()
        .filter(|f| f.wanted)
        .map(|f| f.index)
        .collect();
    let all: HashSet<usize> = d.files.iter().map(|f| f.index).collect();

    ui.horizontal(|ui| {
        ui.label(format!(
            "{} files, {} selected",
            d.files.len(),
            current.len()
        ));
        if ui.small_button("Select all").clicked() {
            new_wanted = Some(all.clone());
        }
    });

    let mut open: Option<String> = None;
    TableBuilder::new(ui)
        .id_salt("files")
        .striped(true)
        .resizable(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::exact(26.0))
        .column(Column::initial(420.0).at_least(120.0).clip(true))
        .column(Column::initial(80.0))
        .column(Column::remainder().at_least(80.0))
        .header(20.0, |mut h| {
            h.col(|_| {});
            h.col(|ui| {
                ui.strong("Name");
            });
            h.col(|ui| {
                ui.strong("Size");
            });
            h.col(|ui| {
                ui.strong("Progress");
            });
        })
        .body(|body| {
            body.rows(22.0, d.files.len(), |mut row| {
                let f = &d.files[row.index()];
                row.col(|ui| {
                    let mut w = f.wanted;
                    if ui
                        .checkbox(&mut w, "")
                        .on_hover_text("Download this file")
                        .changed()
                    {
                        let mut set = current.clone();
                        if w {
                            set.insert(f.index);
                        } else {
                            set.remove(&f.index);
                        }
                        new_wanted = Some(set);
                    }
                });
                row.col(|ui| {
                    let resp = ui.add(
                        egui::Label::new(&f.path)
                            .truncate()
                            .sense(egui::Sense::click()),
                    );
                    if resp.double_clicked() {
                        open = Some(f.path.clone());
                    }
                    resp.on_hover_text("Double-click to open");
                });
                row.col(|ui| {
                    cell(ui, format::size(f.size));
                });
                row.col(|ui| {
                    let p = if f.size == 0 {
                        1.0
                    } else {
                        f.have as f64 / f.size as f64
                    };
                    let kind = if p >= 1.0 {
                        Fill::Seeding
                    } else if f.wanted {
                        Fill::Busy
                    } else {
                        Fill::Idle
                    };
                    theme::meter(ui, p as f32, kind);
                });
            });
        });

    if let Some(rel) = open {
        let path = std::path::Path::new(&d.row.download_dir).join(rel);
        if path.exists() {
            open_external(&path.display().to_string());
        } else {
            app.toast("File not downloaded yet", false);
        }
    }
    if let Some(set) = new_wanted {
        let engine = app.engine.clone();
        app.sp
            .run(async move { engine.set_wanted_files(id, &set).await });
        app.details.fetched = None;
    }
}

fn peers(app: &mut App, ui: &mut egui::Ui, d: &TorrentDetails) {
    if d.peers.is_empty() {
        ui.label(RichText::new("No connected peers.").weak());
        return;
    }
    let speeds = &app.details.peer_speed;
    TableBuilder::new(ui)
        .id_salt("peers")
        .striped(true)
        .resizable(true)
        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
        .column(Column::initial(200.0).clip(true))
        .column(Column::initial(170.0).clip(true))
        .column(Column::initial(70.0))
        .column(Column::initial(90.0))
        .column(Column::initial(90.0))
        .column(Column::initial(90.0))
        .column(Column::remainder().at_least(80.0))
        .header(20.0, |mut h| {
            for t in [
                "Address",
                "Client",
                "Via",
                "Down",
                "Up",
                "Downloaded",
                "Uploaded",
            ] {
                h.col(|ui| {
                    ui.strong(t);
                });
            }
        })
        .body(|body| {
            body.rows(20.0, d.peers.len(), |mut row| {
                let p = &d.peers[row.index()];
                let (down, up) = speeds.get(&p.addr).copied().unwrap_or((0, 0));
                row.col(|ui| {
                    cell(ui, p.addr.as_str());
                });
                row.col(|ui| {
                    cell(ui, p.client.clone().unwrap_or_default());
                });
                row.col(|ui| {
                    cell(ui, p.transport.to_uppercase());
                });
                row.col(|ui| {
                    cell(ui, format::speed(down));
                });
                row.col(|ui| {
                    cell(ui, format::speed(up));
                });
                row.col(|ui| {
                    cell(ui, format::size(p.downloaded));
                });
                row.col(|ui| {
                    cell(ui, format::size(p.uploaded));
                });
            });
        });
}

fn trackers(ui: &mut egui::Ui, d: &TorrentDetails) {
    if d.trackers.is_empty() {
        ui.label(
            RichText::new("No trackers. Peers are found through DHT, PEX and local discovery.")
                .weak(),
        );
        return;
    }
    egui::ScrollArea::vertical()
        .auto_shrink(false)
        .show(ui, |ui| {
            for t in &d.trackers {
                ui.horizontal(|ui| {
                    ui.monospace(&t.url);
                    if ui.small_button("📋").on_hover_text("Copy").clicked() {
                        ui.ctx().copy_text(t.url.clone());
                    }
                });
                let text = match &t.state {
                    None => RichText::new("Not in use").weak(),
                    Some(TrackerState::Contacting) => {
                        RichText::new("Waiting for an answer…").weak()
                    }
                    Some(TrackerState::Working { at }) => {
                        RichText::new(format!("Working, last answer {}", format::date(*at))).weak()
                    }
                    Some(TrackerState::Failed { at, error }) => {
                        RichText::new(format!("Error at {}: {error}", format::date(*at)))
                            .color(ui.visuals().error_fg_color)
                    }
                };
                ui.add(egui::Label::new(text).wrap());
                ui.add_space(6.0);
            }
        });
}

fn options(app: &mut App, ui: &mut egui::Ui, d: &TorrentDetails, id: usize) {
    let settings = app.engine.settings();
    let mut mode = d.ratio_mode;
    let mut changed = false;

    ui.label(RichText::new("Seeding").strong());
    let global = if settings.ratio_limit_enabled {
        format!(
            "Use global setting (stop at ratio {:.2})",
            settings.ratio_limit
        )
    } else {
        "Use global setting (seed forever)".to_string()
    };
    changed |= ui
        .radio_value(&mut mode, RatioMode::Global, global)
        .changed();
    changed |= ui
        .radio_value(&mut mode, RatioMode::Unlimited, "Seed regardless of ratio")
        .changed();
    ui.horizontal(|ui| {
        let custom = matches!(mode, RatioMode::Custom(_));
        if ui.radio(custom, "Stop seeding at ratio").clicked() && !custom {
            mode = RatioMode::Custom(app.details.custom_ratio);
            changed = true;
        }
        let resp = ui.add(
            egui::DragValue::new(&mut app.details.custom_ratio)
                .range(0.1..=100.0)
                .speed(0.05)
                .fixed_decimals(2),
        );
        if resp.changed() && custom {
            mode = RatioMode::Custom(app.details.custom_ratio);
            changed = true;
        }
    });
    if changed {
        if let Err(e) = app.engine.set_ratio_mode(id, mode) {
            app.toast(format!("{e:#}"), true);
        }
        app.details.fetched = None;
    }

    ui.add_space(8.0);
    ui.label(RichText::new("Queue").strong());
    ui.horizontal(|ui| {
        ui.label(format!("Position {}", d.row.queue_pos));
        if ui
            .button("⏩ Start now")
            .on_hover_text("Start, ignoring the download queue")
            .clicked()
        {
            let e = app.engine.clone();
            app.sp.run(async move { e.start(&[id], true).await });
        }
    });

    ui.add_space(8.0);
    ui.label(RichText::new("Data").strong());
    if ui
        .button("✔ Verify local data")
        .on_hover_text("Re-check downloaded pieces against the torrent's hashes")
        .clicked()
    {
        let e = app.engine.clone();
        app.sp.run(async move { e.verify(id).await.map(drop) });
    }
}
