//! Dialogs: add torrent, add magnet, remove, create torrent, about.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use eframe::egui::{self, RichText};

use super::{App, FolderTarget, Msg, Spawner};
use crate::engine::{AddOptions, Engine, Preview, Source};
use crate::format;
use crate::settings::{APP_NAME, Settings};

#[derive(Default)]
pub struct Dialogs {
    pub magnet: Option<String>,
    adds: Vec<AddDialog>,
    next_add_id: u64,
    pub remove: Option<RemoveDialog>,
    create: Option<CreateDialog>,
    pub about: bool,
}

struct AddDialog {
    id: u64,
    source: Source,
    label: String,
    preview: Option<Result<Preview, String>>,
    task: Option<tokio::task::AbortHandle>,
    dir: String,
    wanted: Vec<bool>,
    start: bool,
    /// Whether the source is a local .torrent file, which can be deleted.
    is_file: bool,
    delete_file: bool,
    opened: Instant,
}

pub struct RemoveDialog {
    pub ids: Vec<usize>,
    pub names: Vec<String>,
    pub delete_data: bool,
}

struct CreateDialog {
    path: String,
    trackers: String,
    piece_kib: u32,
    output: String,
    seed: bool,
    busy: bool,
    result: Option<Result<String, String>>,
}

impl Dialogs {
    pub fn any_open(&self) -> bool {
        self.magnet.is_some()
            || !self.adds.is_empty()
            || self.remove.is_some()
            || self.create.is_some()
            || self.about
    }

    pub fn open_add(&mut self, sp: &Spawner, engine: &Arc<Engine>, source: Source, s: &Settings) {
        let id = self.next_add_id;
        self.next_add_id += 1;
        let label = match &source {
            Source::Uri(u) => u.clone(),
            Source::Bytes(_) => "torrent file".into(),
        };
        let is_file = source.local_torrent_file().is_some();
        let engine = engine.clone();
        let src = source.clone();
        let task = sp.spawn(async move {
            Msg::Preview(id, engine.preview(src).await.map_err(|e| format!("{e:#}")))
        });
        self.adds.push(AddDialog {
            id,
            source,
            label,
            preview: None,
            task: Some(task),
            dir: s.download_dir.display().to_string(),
            wanted: Vec::new(),
            start: s.start_added_torrents,
            is_file,
            delete_file: s.delete_torrent_files,
            opened: Instant::now(),
        });
    }

    pub fn set_preview(&mut self, id: u64, res: Result<Preview, String>) {
        if let Some(d) = self.adds.iter_mut().find(|d| d.id == id) {
            if let Ok(p) = &res {
                d.wanted = vec![true; p.files.len()];
            }
            d.task = None;
            d.preview = Some(res);
        }
    }

    pub fn set_add_folder(&mut self, id: u64, path: PathBuf) {
        if let Some(d) = self.adds.iter_mut().find(|d| d.id == id) {
            d.dir = path.display().to_string();
        }
    }

    pub fn open_create(&mut self) {
        self.create = Some(CreateDialog {
            path: String::new(),
            trackers: String::new(),
            piece_kib: 0,
            output: String::new(),
            seed: true,
            busy: false,
            result: None,
        });
    }

    pub fn set_create_path(&mut self, p: PathBuf, s: &Settings) {
        if let Some(c) = self.create.as_mut() {
            c.path = p.display().to_string();
            if c.output.is_empty() {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "new".into());
                c.output = s
                    .download_dir
                    .join(format!("{name}.torrent"))
                    .display()
                    .to_string();
            }
        }
    }

    pub fn set_create_output(&mut self, p: PathBuf) {
        if let Some(c) = self.create.as_mut() {
            c.output = p.display().to_string();
        }
    }

    pub fn set_created(&mut self, res: Result<String, String>) {
        if let Some(c) = self.create.as_mut() {
            c.busy = false;
            c.result = Some(res);
        }
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    magnet_dialog(app, ctx);
    add_dialogs(app, ctx);
    remove_dialog(app, ctx);
    create_dialog(app, ctx);
    about_dialog(app, ctx);
}

fn magnet_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(text) = app.dialogs.magnet.as_mut() else {
        return;
    };
    let mut open = true;
    let mut submit = false;
    let mut cancel = false;
    egui::Window::new("Add magnet link or URL")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(520.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, -60.0])
        .show(ctx, |ui| {
            ui.label("Paste one or more magnet links, .torrent URLs or info hashes:");
            let resp = ui.add(
                egui::TextEdit::multiline(text)
                    .hint_text("magnet:?xt=urn:btih:…")
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            resp.request_focus();
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!text.trim().is_empty(), egui::Button::new("Add"))
                    .clicked()
                {
                    submit = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
    if submit {
        let items: Vec<Source> = text
            .split_whitespace()
            .map(|s| Source::Uri(s.to_owned()))
            .collect();
        app.dialogs.magnet = None;
        app.open_sources(items);
    } else if cancel || !open {
        app.dialogs.magnet = None;
    }
}

fn add_dialogs(app: &mut App, ctx: &egui::Context) {
    let mut close: Vec<u64> = Vec::new();
    let mut confirm: Vec<(Source, AddOptions)> = Vec::new();
    let mut pick_folder: Option<(u64, String)> = None;

    for d in app.dialogs.adds.iter_mut() {
        let mut open = true;
        let title = match &d.preview {
            Some(Ok(p)) => format!("Add “{}”", p.name),
            _ => "Add torrent".to_string(),
        };
        egui::Window::new(title)
            .id(egui::Id::unique(("add-dialog", d.id)))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(600.0)
            .default_height(420.0)
            .show(ctx, |ui| match &d.preview {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        let magnet =
                            matches!(&d.source, Source::Uri(u) if u.starts_with("magnet:"));
                        ui.label(if magnet {
                            format!(
                                "Getting the file list from peers… {}s",
                                d.opened.elapsed().as_secs()
                            )
                        } else {
                            "Reading torrent…".into()
                        });
                    });
                    ui.add(egui::Label::new(RichText::new(&d.label).weak().small()).truncate());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button("Add without choosing files")
                            .on_hover_text("Add now; the file list arrives in the background")
                            .clicked()
                        {
                            if let Some(t) = d.task.take() {
                                t.abort();
                            }
                            confirm.push((
                                d.source.clone(),
                                AddOptions {
                                    download_dir: Some(PathBuf::from(&d.dir)),
                                    paused: Some(!d.start),
                                    delete_torrent_file: Some(d.delete_file),
                                    ..Default::default()
                                },
                            ));
                            close.push(d.id);
                        }
                        if ui.button("Cancel").clicked() {
                            close.push(d.id);
                        }
                    });
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs(1));
                }
                Some(Err(e)) => {
                    ui.label(
                        RichText::new(format!("Could not read torrent: {e}"))
                            .color(ui.visuals().error_fg_color),
                    );
                    ui.add(egui::Label::new(RichText::new(&d.label).weak().small()).truncate());
                    if ui.button("Close").clicked() {
                        close.push(d.id);
                    }
                }
                Some(Ok(p)) => {
                    if p.already_added {
                        ui.label(
                            RichText::new("This torrent is already in the list.")
                                .color(ui.visuals().warn_fg_color),
                        );
                    }
                    ui.horizontal(|ui| {
                        ui.label("Save to:");
                        ui.add(
                            egui::TextEdit::singleline(&mut d.dir)
                                .desired_width(ui.available_width() - 90.0),
                        );
                        if ui.button("Browse…").clicked() {
                            pick_folder = Some((d.id, d.dir.clone()));
                        }
                    });
                    let selected_size: u64 = p
                        .files
                        .iter()
                        .zip(&d.wanted)
                        .filter(|(_, w)| **w)
                        .map(|(f, _)| f.1)
                        .sum();
                    ui.horizontal(|ui| {
                        ui.label(format!(
                            "{} files · {} of {} selected",
                            p.files.len(),
                            format::size(selected_size),
                            format::size(p.total_size)
                        ));
                        if p.files.len() > 1 {
                            if ui.small_button("All").clicked() {
                                d.wanted.iter_mut().for_each(|w| *w = true);
                            }
                            if ui.small_button("None").clicked() {
                                d.wanted.iter_mut().for_each(|w| *w = false);
                            }
                        }
                    });
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(ui.available_height() - 70.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                for (i, (path, size)) in p.files.iter().enumerate() {
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut d.wanted[i], "");
                                        ui.add(egui::Label::new(path).truncate());
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.label(RichText::new(format::size(*size)).weak());
                                            },
                                        );
                                    });
                                }
                            });
                    });
                    ui.checkbox(&mut d.start, "Start when added");
                    if d.is_file {
                        ui.checkbox(&mut d.delete_file, "Delete the .torrent file after adding");
                    }
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let any = d.wanted.iter().any(|w| *w);
                        let ok = any && !p.already_added && !d.dir.trim().is_empty();
                        if ui.add_enabled(ok, egui::Button::new("Add")).clicked() {
                            let only: Vec<usize> = d
                                .wanted
                                .iter()
                                .enumerate()
                                .filter(|(_, w)| **w)
                                .map(|(i, _)| i)
                                .collect();
                            let all = only.len() == d.wanted.len();
                            // A local file is added by its path, so the engine
                            // can delete it once the add succeeded.
                            let source = if d.is_file {
                                d.source.clone()
                            } else {
                                Source::Bytes(p.torrent_bytes.clone())
                            };
                            confirm.push((
                                source,
                                AddOptions {
                                    download_dir: Some(PathBuf::from(d.dir.trim())),
                                    only_files: (!all).then_some(only),
                                    paused: Some(!d.start),
                                    initial_peers: p.seen_peers.clone(),
                                    delete_torrent_file: Some(d.delete_file),
                                },
                            ));
                            close.push(d.id);
                        }
                        if ui.button("Cancel").clicked() {
                            close.push(d.id);
                        }
                    });
                }
            });
        if !open {
            close.push(d.id);
        }
    }

    for id in &close {
        if let Some(d) = app.dialogs.adds.iter_mut().find(|d| d.id == *id)
            && let Some(t) = d.task.take()
        {
            t.abort();
        }
    }
    app.dialogs.adds.retain(|d| !close.contains(&d.id));

    for (source, opts) in confirm {
        let magnet_pending = matches!(&source, Source::Uri(_));
        if magnet_pending {
            let _g = app.sp.enter();
            app.engine.add_in_background(source, opts);
            app.last_refresh = None;
        } else {
            let engine = app.engine.clone();
            app.sp
                .run(async move { engine.add(source, opts).await.map(drop) });
        }
    }
    if let Some((id, dir)) = pick_folder {
        app.sp.blocking(move || {
            rfd::FileDialog::new()
                .set_title("Choose download folder")
                .set_directory(dir)
                .pick_folder()
                .map(|p| Msg::Folder(FolderTarget::AddDialog(id), p))
        });
    }
}

fn remove_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(d) = app.dialogs.remove.as_mut() else {
        return;
    };
    let mut done: Option<bool> = None;
    let resp = egui::Modal::new(egui::Id::unique("remove-dialog")).show(ctx, |ui| {
        ui.set_width(420.0);
        let title = if d.names.len() == 1 {
            format!("Remove “{}”?", d.names[0])
        } else {
            format!("Remove {} torrents?", d.names.len())
        };
        ui.add(egui::Label::new(RichText::new(title).strong().size(15.0)).wrap());
        ui.add_space(6.0);
        ui.checkbox(&mut d.delete_data, "Also delete the downloaded files");
        if d.delete_data {
            ui.label(
                RichText::new("The files will be deleted from disk. This cannot be undone.")
                    .color(ui.visuals().warn_fg_color),
            );
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let label = if d.delete_data {
                "Delete files and remove"
            } else {
                "Remove"
            };
            if ui.button(label).clicked() {
                done = Some(true);
            }
            if ui.button("Cancel").clicked() {
                done = Some(false);
            }
        });
    });
    if resp.should_close() && done.is_none() {
        done = Some(false);
    }
    match done {
        Some(true) => {
            let d = app.dialogs.remove.take().expect("dialog open");
            let engine = app.engine.clone();
            app.sp
                .run(async move { engine.remove(&d.ids, d.delete_data).await });
        }
        Some(false) => app.dialogs.remove = None,
        None => {}
    }
}

fn create_dialog(app: &mut App, ctx: &egui::Context) {
    let Some(c) = app.dialogs.create.as_mut() else {
        return;
    };
    let mut open = true;
    let mut pick: Option<u8> = None; // 0 file, 1 folder, 2 save
    let mut start = false;
    egui::Window::new("Create torrent")
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(560.0)
        .show(ctx, |ui| {
            egui::Grid::new("create-grid")
                .num_columns(2)
                .spacing([10.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Source:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut c.path)
                                .desired_width(300.0)
                                .hint_text("file or folder"),
                        );
                        if ui.button("File…").clicked() {
                            pick = Some(0);
                        }
                        if ui.button("Folder…").clicked() {
                            pick = Some(1);
                        }
                    });
                    ui.end_row();
                    ui.label("Trackers:");
                    ui.add(
                        egui::TextEdit::multiline(&mut c.trackers)
                            .hint_text("One announce URL per line (optional)")
                            .desired_rows(3)
                            .desired_width(380.0),
                    );
                    ui.end_row();
                    ui.label("Piece size:");
                    egui::ComboBox::from_id_salt("piece-size")
                        .selected_text(if c.piece_kib == 0 {
                            "Automatic".to_string()
                        } else {
                            format::size(u64::from(c.piece_kib) * 1024)
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut c.piece_kib, 0, "Automatic");
                            for k in [256u32, 512, 1024, 2048, 4096, 8192, 16384] {
                                ui.selectable_value(
                                    &mut c.piece_kib,
                                    k,
                                    format::size(u64::from(k) * 1024),
                                );
                            }
                        });
                    ui.end_row();
                    ui.label("Save to:");
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut c.output)
                                .desired_width(300.0)
                                .hint_text("name.torrent"),
                        );
                        if ui.button("Browse…").clicked() {
                            pick = Some(2);
                        }
                    });
                    ui.end_row();
                });
            ui.checkbox(&mut c.seed, "Start seeding after creating");
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let ready = !c.busy && !c.path.trim().is_empty() && !c.output.trim().is_empty();
                if ui.add_enabled(ready, egui::Button::new("Create")).clicked() {
                    start = true;
                }
                if c.busy {
                    ui.spinner();
                    ui.label("Hashing pieces…");
                }
            });
            match &c.result {
                Some(Ok(magnet)) => {
                    ui.separator();
                    ui.label(
                        RichText::new("Torrent created.")
                            .color(egui::Color32::from_rgb(46, 157, 88)),
                    );
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(RichText::new(magnet).monospace().small()).truncate(),
                        );
                        if ui.small_button("📋 Copy magnet").clicked() {
                            ui.ctx().copy_text(magnet.clone());
                        }
                    });
                }
                Some(Err(e)) => {
                    ui.separator();
                    ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
                }
                None => {}
            }
        });

    if let Some(kind) = pick {
        let start_dir = app.engine.settings().download_dir;
        app.sp.blocking(move || {
            let dlg = rfd::FileDialog::new().set_directory(start_dir);
            match kind {
                0 => dlg.pick_file().map(Msg::CreatePath),
                1 => dlg.pick_folder().map(Msg::CreatePath),
                _ => dlg
                    .add_filter("Torrent files", &["torrent"])
                    .save_file()
                    .map(Msg::CreateSave),
            }
        });
    }
    if start {
        c.busy = true;
        c.result = None;
        let path = PathBuf::from(c.path.trim());
        let output = PathBuf::from(c.output.trim());
        let trackers: Vec<String> = c
            .trackers
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect();
        let piece = (c.piece_kib > 0).then(|| c.piece_kib * 1024);
        let seed = c.seed;
        let engine = app.engine.clone();
        app.sp.spawn(async move {
            Msg::Created(
                engine
                    .create_torrent(&path, trackers, piece, &output, seed)
                    .await
                    .map_err(|e| format!("{e:#}")),
            )
        });
    }
    if !open {
        app.dialogs.create = None;
    }
}

fn about_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.dialogs.about {
        return;
    }
    let mut open = true;
    egui::Window::new("About")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.heading(APP_NAME);
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.add_space(6.0);
                ui.label("A BitTorrent client for Linux, written in Rust.");
                ui.label(RichText::new("Engine: librqbit · GUI: egui").weak());
            });
        });
    if !open {
        app.dialogs.about = false;
    }
}
