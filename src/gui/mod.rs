//! Desktop GUI, built with egui/eframe (pure Rust, no GTK/Qt).
//!
//! Layout follows Transmission: toolbar on top, filters on the left, torrent list
//! in the middle, details for the selected torrent at the bottom, status bar last.

mod details;
mod dialogs;
mod prefs;
mod theme;
mod updater;

use std::collections::BTreeSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Key, Modifiers, RichText};
use egui_extras::{Column, TableBuilder};
use serde::{Deserialize, Serialize};

use crate::engine::{
    AddOptions, Engine, Preview, QueueMove, SessionInfo, Source, Status, TorrentRow,
};
use crate::format;
use crate::settings::{APP_ID, APP_NAME};

const REFRESH: Duration = Duration::from_millis(1000);
const TOAST_SECS: u64 = 6;

const ICON_PNG: &[u8] = include_bytes!("../../assets/icon.png");

pub fn run(
    engine: Arc<Engine>,
    rt: tokio::runtime::Handle,
    initial: Vec<Source>,
) -> anyhow::Result<()> {
    engine.attach_gui();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(APP_NAME)
        .with_app_id(APP_ID);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(ICON_PNG) {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport: viewport
            .with_inner_size([1120.0, 700.0])
            .with_min_inner_size([640.0, 420.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        APP_ID,
        options,
        Box::new(move |cc| Ok(Box::new(App::new(cc, engine, rt, initial)))),
    )
    .map_err(|e| anyhow::anyhow!("could not open the window: {e}"))
}

/// Results coming back from background tasks and file dialogs.
pub(crate) enum Msg {
    Refresh,
    Error(String),
    Preview(u64, Result<Preview, String>),
    OpenFiles(Vec<PathBuf>),
    Folder(FolderTarget, PathBuf),
    CreatePath(PathBuf),
    CreateSave(PathBuf),
    Created(Result<String, String>),
    Update(updater::UpdateMsg),
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum FolderTarget {
    AddDialog(u64),
    DownloadDir,
    WatchDir,
}

/// Runs work off the UI thread and reports back through [`Msg`].
#[derive(Clone)]
pub(crate) struct Spawner {
    rt: tokio::runtime::Handle,
    tx: Sender<Msg>,
    ctx: egui::Context,
}

impl Spawner {
    /// Run an engine operation; errors become toasts, success refreshes the list.
    pub fn run<F>(&self, fut: F)
    where
        F: Future<Output = anyhow::Result<()>> + Send + 'static,
    {
        let sp = self.clone();
        self.rt.spawn(async move {
            sp.send(match fut.await {
                Ok(()) => Msg::Refresh,
                Err(e) => Msg::Error(format!("{e:#}")),
            });
        });
    }

    pub fn spawn<F>(&self, fut: F) -> tokio::task::AbortHandle
    where
        F: Future<Output = Msg> + Send + 'static,
    {
        let sp = self.clone();
        self.rt
            .spawn(async move { sp.send(fut.await) })
            .abort_handle()
    }

    /// Run a blocking call (file dialogs) on its own thread.
    pub fn blocking<F>(&self, f: F)
    where
        F: FnOnce() -> Option<Msg> + Send + 'static,
    {
        let sp = self.clone();
        std::thread::spawn(move || {
            if let Some(m) = f() {
                sp.send(m);
            }
        });
    }

    pub fn send(&self, m: Msg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }

    /// Enter the engine's runtime, for engine calls that spawn tasks.
    pub fn enter(&self) -> tokio::runtime::EnterGuard<'_> {
        self.rt.enter()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Filter {
    All,
    Active,
    Downloading,
    Seeding,
    Paused,
    Complete,
    Errors,
}

impl Filter {
    const ALL: [Filter; 7] = [
        Filter::All,
        Filter::Active,
        Filter::Downloading,
        Filter::Seeding,
        Filter::Paused,
        Filter::Complete,
        Filter::Errors,
    ];

    fn icon(self) -> &'static str {
        match self {
            Filter::All => "☰",
            Filter::Active => "▶",
            Filter::Downloading => "⬇",
            Filter::Seeding => "⬆",
            Filter::Paused => "⏸",
            Filter::Complete => "✔",
            Filter::Errors => "⚠",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Active => "Active",
            Filter::Downloading => "Downloading",
            Filter::Seeding => "Seeding",
            Filter::Paused => "Paused",
            Filter::Complete => "Complete",
            Filter::Errors => "Errors",
        }
    }

    fn matches(self, r: &TorrentRow) -> bool {
        match self {
            Filter::All => true,
            Filter::Active => {
                r.down_bps > 0
                    || r.up_bps > 0
                    || matches!(r.status, Status::Checking | Status::Metadata)
            }
            Filter::Downloading => matches!(
                r.status,
                Status::Downloading | Status::Queued | Status::Metadata | Status::Checking
            ),
            Filter::Seeding => r.status == Status::Seeding,
            Filter::Paused => matches!(r.status, Status::Stopped | Status::Finished),
            Filter::Complete => r.total_bytes > 0 && r.have_bytes >= r.total_bytes,
            Filter::Errors => r.status == Status::Error,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum SortKey {
    Queue,
    Name,
    Size,
    Progress,
    Status,
    Down,
    Up,
    Eta,
    Ratio,
    Peers,
    Added,
}

const COLUMNS: [(SortKey, &str); 11] = [
    (SortKey::Queue, "#"),
    (SortKey::Name, "Name"),
    (SortKey::Size, "Size"),
    (SortKey::Progress, "Progress"),
    (SortKey::Status, "Status"),
    (SortKey::Down, "Down"),
    (SortKey::Up, "Up"),
    (SortKey::Eta, "ETA"),
    (SortKey::Ratio, "Ratio"),
    (SortKey::Peers, "Peers"),
    (SortKey::Added, "Added"),
];

#[derive(Serialize, Deserialize)]
struct UiState {
    filter: Filter,
    sort: SortKey,
    sort_asc: bool,
    #[serde(default)]
    theme: theme::Choice,
}

struct Toast {
    text: String,
    error: bool,
    at: Instant,
}

/// What a context-menu or toolbar click asked for.
#[derive(Clone, Copy)]
enum ListAction {
    Start,
    StartNow,
    Stop,
    Verify,
    Remove,
    OpenFolder,
    CopyMagnet,
    Queue(QueueMove),
}

pub struct App {
    engine: Arc<Engine>,
    sp: Spawner,
    rx: Receiver<Msg>,
    rows: Vec<TorrentRow>,
    session: SessionInfo,
    last_refresh: Option<Instant>,
    /// Selected torrents, by info hash (stable across re-checks and restarts).
    selected: BTreeSet<String>,
    anchor: Option<String>,
    filter: Filter,
    search: String,
    sort: SortKey,
    sort_asc: bool,
    details: details::DetailsState,
    dialogs: dialogs::Dialogs,
    prefs: Option<prefs::PrefsState>,
    toasts: Vec<Toast>,
    logo: Option<egui::TextureHandle>,
    updater: updater::Updater,
    theme: theme::ThemeState,
}

impl App {
    fn new(
        cc: &eframe::CreationContext<'_>,
        engine: Arc<Engine>,
        rt: tokio::runtime::Handle,
        initial: Vec<Source>,
    ) -> Self {
        let logo = eframe::icon_data::from_png_bytes(ICON_PNG)
            .ok()
            .map(|icon| {
                let image = egui::ColorImage::from_rgba_unmultiplied(
                    [icon.width as usize, icon.height as usize],
                    &theme::grayscale(&icon.rgba),
                );
                cc.egui_ctx
                    .load_texture("logo", image, egui::TextureOptions::LINEAR)
            });
        let state: Option<UiState> = cc
            .storage
            .and_then(|s| eframe::get_value(s, eframe::APP_KEY));
        let theme = theme::ThemeState::new(
            &cc.egui_ctx,
            &rt,
            state.as_ref().map(|s| s.theme).unwrap_or_default(),
        );
        let (tx, rx) = channel();
        let mut app = Self {
            engine,
            sp: Spawner {
                rt,
                tx,
                ctx: cc.egui_ctx.clone(),
            },
            rx,
            rows: Vec::new(),
            session: SessionInfo::default(),
            last_refresh: None,
            selected: BTreeSet::new(),
            anchor: None,
            filter: state.as_ref().map_or(Filter::All, |s| s.filter),
            search: String::new(),
            sort: state.as_ref().map_or(SortKey::Queue, |s| s.sort),
            sort_asc: state.as_ref().is_none_or(|s| s.sort_asc),
            details: Default::default(),
            dialogs: Default::default(),
            prefs: None,
            toasts: Vec::new(),
            logo,
            updater: Default::default(),
            theme,
        };
        if app.engine.settings().check_for_updates {
            app.updater.check(&app.sp, false);
        }
        app.open_sources(initial);
        app
    }

    // -----------------------------------------------------------------------
    // State
    // -----------------------------------------------------------------------

    fn refresh(&mut self) {
        self.rows = self.engine.torrents();
        self.session = self.engine.session_info();
        self.last_refresh = Some(Instant::now());
        let known: BTreeSet<&String> = self.rows.iter().map(|r| &r.info_hash).collect();
        self.selected.retain(|h| known.contains(h));
    }

    fn toast(&mut self, text: impl Into<String>, error: bool) {
        self.toasts.push(Toast {
            text: text.into(),
            error,
            at: Instant::now(),
        });
        if self.toasts.len() > 5 {
            self.toasts.remove(0);
        }
    }

    fn selected_rows(&self) -> Vec<&TorrentRow> {
        self.rows
            .iter()
            .filter(|r| self.selected.contains(&r.info_hash))
            .collect()
    }

    fn selected_ids(&self) -> Vec<usize> {
        self.selected_rows().iter().filter_map(|r| r.id).collect()
    }

    fn visible_rows(&self) -> Vec<TorrentRow> {
        let needle = self.search.trim().to_lowercase();
        let mut v: Vec<TorrentRow> = self
            .rows
            .iter()
            .filter(|r| self.filter.matches(r))
            .filter(|r| needle.is_empty() || r.name.to_lowercase().contains(&needle))
            .cloned()
            .collect();
        let key = self.sort;
        v.sort_by(|a, b| {
            use std::cmp::Ordering;
            let f = |x: f64, y: f64| x.partial_cmp(&y).unwrap_or(Ordering::Equal);
            let o = match key {
                SortKey::Queue => a.queue_pos.cmp(&b.queue_pos),
                SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKey::Size => a.total_bytes.cmp(&b.total_bytes),
                SortKey::Progress => f(a.progress, b.progress),
                SortKey::Status => a.status.label().cmp(b.status.label()),
                SortKey::Down => a.down_bps.cmp(&b.down_bps),
                SortKey::Up => a.up_bps.cmp(&b.up_bps),
                SortKey::Eta => a
                    .eta_secs
                    .unwrap_or(u64::MAX)
                    .cmp(&b.eta_secs.unwrap_or(u64::MAX)),
                SortKey::Ratio => f(a.ratio, b.ratio),
                SortKey::Peers => a.peers.cmp(&b.peers),
                SortKey::Added => a.added.cmp(&b.added),
            };
            o.then_with(|| a.queue_pos.cmp(&b.queue_pos))
        });
        if !self.sort_asc {
            v.reverse();
        }
        v
    }

    // -----------------------------------------------------------------------
    // Adding torrents
    // -----------------------------------------------------------------------

    /// Add torrents, through the "add" dialog when that setting is on.
    fn open_sources(&mut self, sources: Vec<Source>) {
        if sources.is_empty() {
            return;
        }
        let settings = self.engine.settings();
        for src in sources {
            if settings.show_add_dialog {
                self.dialogs
                    .open_add(&self.sp, &self.engine, src, &settings);
            } else {
                let _g = self.sp.enter();
                self.engine.add_in_background(src, AddOptions::default());
            }
        }
        self.last_refresh = None;
    }

    fn pick_torrent_files(&self) {
        self.sp.blocking(|| {
            rfd::FileDialog::new()
                .set_title("Open torrent files")
                .add_filter("Torrent files", &["torrent"])
                .pick_files()
                .map(Msg::OpenFiles)
        });
    }

    // -----------------------------------------------------------------------
    // Actions on the selection
    // -----------------------------------------------------------------------

    fn do_action(&mut self, action: ListAction) {
        let ids = self.selected_ids();
        let engine = self.engine.clone();
        match action {
            ListAction::Start => self.sp.run(async move { engine.start(&ids, false).await }),
            ListAction::StartNow => self.sp.run(async move { engine.start(&ids, true).await }),
            ListAction::Stop => self.sp.run(async move { engine.stop(&ids).await }),
            ListAction::Verify => self.sp.run(async move {
                for id in ids {
                    engine.verify(id).await?;
                }
                Ok(())
            }),
            ListAction::Queue(mv) => self
                .sp
                .run(async move { engine.move_in_queue(&ids, mv).await }),
            ListAction::Remove => self.ask_remove(),
            ListAction::OpenFolder => {
                for r in self.selected_rows() {
                    open_external(&r.download_dir);
                }
            }
            ListAction::CopyMagnet => {
                let links: Vec<String> = self
                    .selected_rows()
                    .iter()
                    .map(|r| crate::engine::magnet_link(&r.info_hash, &r.name, &[]))
                    .collect();
                if !links.is_empty() {
                    self.sp.ctx.copy_text(links.join("\n"));
                    self.toast("Magnet link copied", false);
                }
            }
        }
    }

    fn ask_remove(&mut self) {
        let rows = self.selected_rows();
        // Magnet links still fetching metadata are cancelled right away.
        let pending: Vec<String> = rows
            .iter()
            .filter(|r| r.id.is_none())
            .map(|r| r.info_hash.clone())
            .collect();
        for h in pending {
            self.engine.cancel_pending(&h);
        }
        let rows = self.selected_rows();
        let ids: Vec<usize> = rows.iter().filter_map(|r| r.id).collect();
        if ids.is_empty() {
            self.last_refresh = None;
            return;
        }
        self.dialogs.remove = Some(dialogs::RemoveDialog {
            names: rows
                .iter()
                .filter(|r| r.id.is_some())
                .map(|r| r.name.clone())
                .collect(),
            ids,
            delete_data: false,
        });
    }

    // -----------------------------------------------------------------------
    // Event handling
    // -----------------------------------------------------------------------

    fn process_messages(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Refresh => self.last_refresh = None,
                Msg::Error(e) => {
                    self.toast(e, true);
                    self.last_refresh = None;
                }
                Msg::Preview(id, res) => self.dialogs.set_preview(id, res),
                Msg::OpenFiles(files) => {
                    self.open_sources(
                        files
                            .into_iter()
                            .map(|p| Source::Uri(p.display().to_string()))
                            .collect(),
                    );
                }
                Msg::Folder(target, path) => match target {
                    FolderTarget::AddDialog(id) => self.dialogs.set_add_folder(id, path),
                    FolderTarget::DownloadDir | FolderTarget::WatchDir => {
                        if let Some(p) = self.prefs.as_mut() {
                            p.set_folder(target, path);
                        }
                    }
                },
                Msg::CreatePath(p) => self.dialogs.set_create_path(p, &self.engine.settings()),
                Msg::CreateSave(p) => self.dialogs.set_create_output(p),
                Msg::Created(res) => self.dialogs.set_created(res),
                Msg::Update(m) => self.updater.handle(m, &self.sp),
            }
        }
    }

    fn poll_engine(&mut self, ctx: &egui::Context) {
        if self.engine.take_focus_request() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        let inbox = self.engine.take_gui_inbox();
        if !inbox.is_empty() {
            self.open_sources(inbox.into_iter().map(Source::Uri).collect());
        }
        for m in self.engine.take_messages() {
            self.toast(m, true);
        }
        if self.last_refresh.is_none_or(|t| t.elapsed() >= REFRESH) {
            self.refresh();
        }
    }

    fn handle_input(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .collect()
        });
        if !dropped.is_empty() {
            self.open_sources(
                dropped
                    .into_iter()
                    .map(|p| Source::Uri(p.display().to_string()))
                    .collect(),
            );
        }

        let modal_open = self.dialogs.any_open() || self.prefs.is_some();
        let typing = ctx.text_edit_focused();

        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
            self.pick_torrent_files();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::U)) {
            self.dialogs.magnet = Some(String::new());
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Q)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if typing || modal_open {
            return;
        }

        let pasted: Vec<String> = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::Paste(s) => Some(s.clone()),
                    _ => None,
                })
                .collect()
        });
        let items: Vec<Source> = pasted
            .iter()
            .flat_map(|p| p.split_whitespace())
            .filter(|s| looks_like_torrent(s))
            .map(|s| Source::Uri(s.to_owned()))
            .collect();
        if !items.is_empty() {
            self.open_sources(items);
        }

        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            self.selected = self
                .visible_rows()
                .into_iter()
                .map(|r| r.info_hash)
                .collect();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Delete))
            && !self.selected.is_empty()
        {
            self.ask_remove();
        }
    }

    fn click_row(&mut self, visible: &[TorrentRow], index: usize, mods: Modifiers) {
        let hash = visible[index].info_hash.clone();
        if mods.shift {
            let anchor_idx = self
                .anchor
                .as_ref()
                .and_then(|a| visible.iter().position(|r| &r.info_hash == a))
                .unwrap_or(index);
            let (lo, hi) = (anchor_idx.min(index), anchor_idx.max(index));
            if !mods.command {
                self.selected.clear();
            }
            for r in &visible[lo..=hi] {
                self.selected.insert(r.info_hash.clone());
            }
        } else if mods.command {
            if !self.selected.remove(&hash) {
                self.selected.insert(hash.clone());
            }
            self.anchor = Some(hash);
        } else {
            self.selected.clear();
            self.selected.insert(hash.clone());
            self.anchor = Some(hash);
        }
    }

    // -----------------------------------------------------------------------
    // Panels
    // -----------------------------------------------------------------------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui
                .button("➕ Open")
                .on_hover_text("Add .torrent files (Ctrl+O)")
                .clicked()
            {
                self.pick_torrent_files();
            }
            if ui
                .button("🔗 Magnet")
                .on_hover_text("Add a magnet link or URL (Ctrl+U)")
                .clicked()
            {
                self.dialogs.magnet = Some(String::new());
            }
            ui.separator();
            let has = !self.selected_ids().is_empty();
            let mut action = None;
            if ui
                .add_enabled(has, egui::Button::new("▶ Start"))
                .on_hover_text("Start selected torrents")
                .clicked()
            {
                action = Some(ListAction::Start);
            }
            if ui
                .add_enabled(has, egui::Button::new("⏸ Stop"))
                .on_hover_text("Stop selected torrents")
                .clicked()
            {
                action = Some(ListAction::Stop);
            }
            if ui
                .add_enabled(!self.selected.is_empty(), egui::Button::new("🗑 Remove"))
                .on_hover_text("Remove selected torrents (Delete)")
                .clicked()
            {
                action = Some(ListAction::Remove);
            }
            ui.separator();
            if ui
                .add_enabled(has, egui::Button::new("⬆"))
                .on_hover_text("Move up in queue")
                .clicked()
            {
                action = Some(ListAction::Queue(QueueMove::Up));
            }
            if ui
                .add_enabled(has, egui::Button::new("⬇"))
                .on_hover_text("Move down in queue")
                .clicked()
            {
                action = Some(ListAction::Queue(QueueMove::Down));
            }
            if let Some(a) = action {
                self.do_action(a);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.menu_button("☰", |ui| {
                    if ui.button("Start all").clicked() {
                        let e = self.engine.clone();
                        self.sp.run(async move { e.start_all().await });
                        ui.close();
                    }
                    if ui.button("Stop all").clicked() {
                        let e = self.engine.clone();
                        self.sp.run(async move { e.stop_all().await });
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Create torrent…").clicked() {
                        self.dialogs.open_create();
                        ui.close();
                    }
                    if ui.button("Preferences…").clicked() {
                        self.prefs = Some(prefs::PrefsState::new(self.engine.settings()));
                        ui.close();
                    }
                    if ui.button("Open web UI").clicked() {
                        open_external(&format!(
                            "http://127.0.0.1:{}/",
                            self.engine.settings().rpc_port
                        ));
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Check for updates…").clicked() {
                        self.updater.check(&self.sp, true);
                        ui.close();
                    }
                    if ui.button("About").clicked() {
                        self.dialogs.about = true;
                        ui.close();
                    }
                    if ui.button("Quit").clicked() {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
                if ui.button("⚙").on_hover_text("Preferences").clicked() {
                    self.prefs = Some(prefs::PrefsState::new(self.engine.settings()));
                }
                ui.menu_button(self.theme.choice.icon(), |ui| {
                    for c in theme::Choice::ALL {
                        let label = format!("{}  {}", c.icon(), c.label());
                        if ui.selectable_label(self.theme.choice == c, label).clicked() {
                            self.theme.choice = c;
                            ui.close();
                        }
                    }
                })
                .response
                .on_hover_text("Theme");
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("🔍 Filter by name")
                        .desired_width(200.0),
                );
            });
        });
        ui.add_space(2.0);
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        for f in Filter::ALL {
            let n = self.rows.iter().filter(|r| f.matches(r)).count();
            let selected = self.filter == f;
            let (rect, resp) = ui
                .allocate_exact_size(egui::vec2(ui.available_width(), 28.0), egui::Sense::click());
            let v = ui.visuals();
            let (fill, text) = if selected {
                (v.selection.bg_fill, v.selection.stroke.color)
            } else if resp.hovered() {
                (v.widgets.hovered.weak_bg_fill, v.text_color())
            } else {
                (Color32::TRANSPARENT, v.text_color())
            };
            let count_color = if selected { text } else { v.weak_text_color() };
            let painter = ui.painter();
            painter.rect_filled(rect, 6.0, fill);
            painter.text(
                rect.left_center() + egui::vec2(10.0, 0.0),
                egui::Align2::LEFT_CENTER,
                format!("{}  {}", f.icon(), f.label()),
                egui::FontId::proportional(14.0),
                text,
            );
            painter.text(
                rect.right_center() - egui::vec2(10.0, 0.0),
                egui::Align2::RIGHT_CENTER,
                n.to_string(),
                egui::FontId::proportional(12.5),
                count_color,
            );
            if resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.filter = f;
            }
            ui.add_space(2.0);
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let s = self.session.clone();
            ui.label(format!("⬇ {}", format::speed_always(s.down_bps)))
                .on_hover_text("Total download speed");
            ui.label(format!("⬆ {}", format::speed_always(s.up_bps)))
                .on_hover_text("Total upload speed");
            ui.separator();
            let mut alt = s.alt_speed_enabled;
            if ui
                .toggle_value(&mut alt, "🐢 Alt speed")
                .on_hover_text("Alternative speed limits (set in Preferences → Speed)")
                .clicked()
            {
                if let Err(e) = self.engine.set_alt_speed(alt) {
                    self.toast(format!("{e:#}"), true);
                }
                self.last_refresh = None;
            }
            ui.separator();
            ui.label(format!("{} torrents, {} active", s.torrents, s.active));
            if let Some(p) = s.listen_port {
                ui.separator();
                ui.label(format!("Port {p}"));
            }
            if let Some(n) = s.dht_nodes {
                ui.separator();
                ui.label(format!("DHT {n} nodes"));
            }
            if s.restart_required {
                ui.separator();
                ui.label(
                    RichText::new("Restart to apply network settings")
                        .color(ui.visuals().warn_fg_color),
                );
            }
            if let Some(v) = self.updater.installed_version() {
                ui.separator();
                if ui.link(format!("Restart to use {APP_NAME} {v}")).clicked() {
                    self.updater.open = true;
                }
            } else if let Some(r) = &self.updater.available {
                ui.separator();
                if ui
                    .link(format!("⬆ {APP_NAME} {} is available", r.version))
                    .clicked()
                {
                    self.updater.show_available();
                }
            }
        });
    }

    fn torrent_table(&mut self, ui: &mut egui::Ui) {
        let visible = self.visible_rows();
        if visible.is_empty() {
            self.empty_state(ui);
            return;
        }

        let mut clicked: Option<(usize, Modifiers)> = None;
        let mut double: Option<usize> = None;
        let mut right: Option<usize> = None;
        let mut action: Option<ListAction> = None;
        let mods = ui.input(|i| i.modifiers);
        let selected = &self.selected;
        let (sort, sort_asc) = (&mut self.sort, &mut self.sort_asc);

        let cols = visible_columns(ui.available_width(), ui.spacing().item_spacing.x);
        let mut table = TableBuilder::new(ui)
            // A new id when columns hide or show, so saved widths stay matched.
            .id_salt(("torrents", cols.len()))
            .striped(false)
            .resizable(true)
            .sense(egui::Sense::click())
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
        for &key in &cols {
            let (width, min) = column_width(key);
            table = table.column(match key {
                SortKey::Queue => Column::exact(width),
                SortKey::Name => Column::remainder().at_least(min).clip(true),
                _ => Column::initial(width).at_least(min).clip(true),
            });
        }
        table
            .header(24.0, |mut header| {
                for &key in &cols {
                    let label = column_label(key);
                    header.col(|ui| {
                        let arrow = if *sort == key {
                            if *sort_asc { " ⏶" } else { " ⏷" }
                        } else {
                            ""
                        };
                        if ui
                            .add(
                                egui::Button::selectable(*sort == key, format!("{label}{arrow}"))
                                    .frame(false),
                            )
                            .clicked()
                        {
                            if *sort == key {
                                *sort_asc = !*sort_asc;
                            } else {
                                *sort = key;
                                *sort_asc = !matches!(
                                    key,
                                    SortKey::Down
                                        | SortKey::Up
                                        | SortKey::Ratio
                                        | SortKey::Peers
                                        | SortKey::Added
                                );
                            }
                        }
                    });
                }
            })
            .body(|body| {
                body.rows(30.0, visible.len(), |mut row| {
                    let i = row.index();
                    let r = &visible[i];
                    row.set_selected(selected.contains(&r.info_hash));
                    // The visible part of the row, for painting its rule.
                    let mut clip = egui::Rect::NOTHING;
                    for &key in &cols {
                        row.col(|ui| {
                            clip = clip.union(ui.clip_rect());
                            draw_cell(ui, key, r);
                        });
                    }

                    let resp = row.response();
                    progress_rule(&resp, clip, r);
                    if resp.clicked() {
                        clicked = Some((i, mods));
                    }
                    if resp.double_clicked() {
                        double = Some(i);
                    }
                    if resp.secondary_clicked() {
                        right = Some(i);
                    }
                    resp.context_menu(|ui| {
                        let mut pick = |ui: &mut egui::Ui, label: &str, a: ListAction| {
                            if ui.button(label).clicked() {
                                action = Some(a);
                                ui.close();
                            }
                        };
                        pick(ui, "▶ Start", ListAction::Start);
                        pick(ui, "⏩ Start now (skip queue)", ListAction::StartNow);
                        pick(ui, "⏸ Stop", ListAction::Stop);
                        ui.separator();
                        pick(ui, "📂 Open folder", ListAction::OpenFolder);
                        pick(ui, "🔗 Copy magnet link", ListAction::CopyMagnet);
                        pick(ui, "✔ Verify local data", ListAction::Verify);
                        ui.separator();
                        ui.menu_button("Queue", |ui| {
                            pick(ui, "Move to top", ListAction::Queue(QueueMove::Top));
                            pick(ui, "Move up", ListAction::Queue(QueueMove::Up));
                            pick(ui, "Move down", ListAction::Queue(QueueMove::Down));
                            pick(ui, "Move to bottom", ListAction::Queue(QueueMove::Bottom));
                        });
                        ui.separator();
                        pick(ui, "🗑 Remove…", ListAction::Remove);
                    });
                });
            });

        if let Some((i, m)) = clicked {
            self.click_row(&visible, i, m);
        }
        if let Some(i) = right
            && !self.selected.contains(&visible[i].info_hash)
        {
            self.click_row(&visible, i, Modifiers::NONE);
        }
        if let Some(i) = double {
            open_external(&visible[i].download_dir);
        }
        if let Some(a) = action {
            self.do_action(a);
        }
    }

    fn empty_state(&mut self, ui: &mut egui::Ui) {
        let first_run = self.rows.is_empty();
        let height = if first_run { 230.0 } else { 60.0 };
        ui.add_space(((ui.available_height() - height) / 2.0).max(12.0));
        ui.vertical_centered(|ui| {
            if !first_run {
                ui.label(
                    RichText::new("No torrents match this filter.")
                        .size(15.0)
                        .weak(),
                );
                if !self.search.is_empty() && ui.link("Clear the search").clicked() {
                    self.search.clear();
                }
                return;
            }
            if let Some(logo) = &self.logo {
                ui.add(egui::Image::new(logo).fit_to_exact_size(egui::vec2(72.0, 72.0)));
                ui.add_space(10.0);
            }
            ui.label(RichText::new("No torrents yet").size(18.0).strong());
            ui.add_space(4.0);
            ui.label(
                RichText::new("Drop .torrent files here, or paste a magnet link with Ctrl+V.")
                    .weak(),
            );
            ui.add_space(12.0);
            // Center the two buttons as one row.
            let width = 330.0_f32.min(ui.available_width());
            ui.allocate_ui_with_layout(
                egui::vec2(width, 30.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    if ui.button("➕ Open torrent file…").clicked() {
                        self.pick_torrent_files();
                    }
                    if ui.button("🔗 Add magnet link…").clicked() {
                        self.dialogs.magnet = Some(String::new());
                    }
                },
            );
        });
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| {
            t.at.elapsed() < Duration::from_secs(if t.error { TOAST_SECS * 2 } else { TOAST_SECS })
        });
        if self.toasts.is_empty() {
            return;
        }
        let mut dismiss = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, [-14.0, -40.0])
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.set_max_width(420.0);
                for (i, t) in self.toasts.iter().enumerate() {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let text = RichText::new(&t.text);
                            ui.label(if t.error {
                                text.color(ui.visuals().error_fg_color)
                            } else {
                                text
                            });
                            if ui.small_button("✖").clicked() {
                                dismiss = Some(i);
                            }
                        });
                    });
                }
            });
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn drop_overlay(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.raw.hovered_files.is_empty()) {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("drop"),
        ));
        let rect = ctx.content_rect();
        painter.rect_filled(rect, 0.0, Color32::from_black_alpha(160));
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Drop to add torrents",
            egui::FontId::proportional(24.0),
            Color32::WHITE,
        );
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.theme.update(&ctx);
        self.process_messages();
        self.poll_engine(&ctx);
        self.handle_input(&ctx);

        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));

        let single = {
            let rows = self.selected_rows();
            (rows.len() == 1).then(|| rows[0].id).flatten()
        };
        if let Some(id) = single {
            egui::Panel::bottom("details")
                .resizable(true)
                .default_size(270.0)
                .min_size(140.0)
                .show(ui, |ui| details::show(self, ui, id));
        }
        egui::Panel::left("filters")
            .resizable(true)
            .default_size(160.0)
            .min_size(120.0)
            .show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default().show(ui, |ui| self.torrent_table(ui));

        dialogs::show(self, &ctx);
        updater::show(self, &ctx);
        prefs::show(self, &ctx);
        self.show_toasts(&ctx);
        self.drop_overlay(&ctx);
        ctx.request_repaint_after(REFRESH);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(
            storage,
            eframe::APP_KEY,
            &UiState {
                filter: self.filter,
                sort: self.sort,
                sort_asc: self.sort_asc,
                theme: self.theme.choice,
            },
        );
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// A non-selectable, truncating label, so clicks go to the table row.
fn cell(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>) -> egui::Response {
    ui.add(egui::Label::new(text).selectable(false).truncate())
}

fn column_label(key: SortKey) -> &'static str {
    COLUMNS.iter().find(|c| c.0 == key).map_or("", |c| c.1)
}

/// Default and minimum width of a column; the Name column takes the rest.
fn column_width(key: SortKey) -> (f32, f32) {
    match key {
        SortKey::Queue => (30.0, 30.0),
        SortKey::Name => (180.0, 120.0),
        SortKey::Size => (70.0, 50.0),
        SortKey::Progress => (64.0, 48.0),
        SortKey::Status => (96.0, 60.0),
        SortKey::Down => (76.0, 40.0),
        SortKey::Up => (76.0, 40.0),
        SortKey::Eta => (58.0, 40.0),
        SortKey::Ratio => (46.0, 36.0),
        SortKey::Peers => (52.0, 36.0),
        SortKey::Added => (112.0, 60.0),
    }
}

/// Columns to show in a table this wide. Less important columns go first
/// when the window is narrow.
fn visible_columns(width: f32, spacing: f32) -> Vec<SortKey> {
    const DROP_ORDER: [SortKey; 6] = [
        SortKey::Added,
        SortKey::Peers,
        SortKey::Ratio,
        SortKey::Up,
        SortKey::Eta,
        SortKey::Size,
    ];
    let mut cols: Vec<SortKey> = COLUMNS.iter().map(|c| c.0).collect();
    let needed = |cols: &[SortKey]| {
        cols.iter().map(|&k| column_width(k).0).sum::<f32>() + spacing * cols.len() as f32
    };
    for key in DROP_ORDER {
        if needed(&cols) <= width {
            break;
        }
        cols.retain(|&c| c != key);
    }
    cols
}

fn draw_cell(ui: &mut egui::Ui, key: SortKey, r: &TorrentRow) {
    match key {
        SortKey::Queue => {
            let q = if r.queue_pos == u64::MAX {
                String::new()
            } else {
                r.queue_pos.to_string()
            };
            cell(ui, RichText::new(q).weak());
        }
        SortKey::Name => {
            let resp = cell(ui, r.name.as_str());
            if let Some(err) = &r.error {
                resp.on_hover_text(err);
            }
        }
        SortKey::Size => {
            cell(
                ui,
                if r.total_bytes > 0 {
                    format::size(r.total_bytes)
                } else {
                    String::new()
                },
            );
        }
        SortKey::Progress => {
            // The bar itself is the row's bottom rule (see `progress_rule`).
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if r.id.is_some() {
                    ui.label(RichText::new(format::percent(r.progress)).strong());
                }
            });
        }
        SortKey::Status => {
            let mut t = RichText::new(r.status.label());
            if matches!(r.status, Status::Downloading | Status::Error) {
                t = t.strong();
            }
            cell(ui, t);
        }
        SortKey::Down => {
            cell(ui, format::speed(r.down_bps));
        }
        SortKey::Up => {
            cell(ui, format::speed(r.up_bps));
        }
        SortKey::Eta => {
            cell(ui, format::eta(r.eta_secs));
        }
        SortKey::Ratio => {
            cell(
                ui,
                if r.id.is_some() {
                    format::ratio(r.ratio)
                } else {
                    String::new()
                },
            );
        }
        SortKey::Peers => {
            let t = if r.peers > 0 || r.peers_known > 0 {
                format!("{} / {}", r.peers, r.seeds)
            } else {
                String::new()
            };
            cell(ui, t).on_hover_text("Connected peers / connected seeds");
        }
        SortKey::Added => {
            cell(ui, RichText::new(format::date(r.added)).weak());
        }
    }
}

/// Each row's bottom rule is its progress bar: a full-width track that also
/// separates rows, filled in ink while the torrent works, gray otherwise.
fn progress_rule(resp: &egui::Response, clip: egui::Rect, r: &TorrentRow) {
    use theme::Fill;
    let dark = resp.ctx.theme() == egui::Theme::Dark;
    let kind = match r.status {
        Status::Downloading | Status::Error => Fill::Busy,
        Status::Seeding | Status::Finished => Fill::Seeding,
        Status::Checking | Status::Metadata => Fill::Checking,
        Status::Queued | Status::Stopped => Fill::Idle,
    };
    let rect = resp.rect;
    let painter = egui::Painter::new(resp.ctx.clone(), resp.layer_id, clip.intersect(rect));
    let track = egui::Rect::from_min_max(
        egui::pos2(rect.left(), rect.bottom() - 2.0),
        rect.right_bottom(),
    );
    painter.rect_filled(track, 0.0, theme::progress_fill(Fill::Track, dark));
    let p = if r.id.is_some() {
        r.progress.clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    if p > 0.0 {
        let mut fill = track;
        fill.set_width(track.width() * p);
        painter.rect_filled(fill, 0.0, theme::progress_fill(kind, dark));
    }
}

fn looks_like_torrent(s: &str) -> bool {
    s.starts_with("magnet:?")
        || ((s.starts_with("http://") || s.starts_with("https://")) && s.contains(".torrent"))
        || (s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit()))
        || (s.ends_with(".torrent") && std::path::Path::new(s).is_file())
}

/// Open a folder, file or URL with the desktop's default application.
pub(crate) fn open_external(target: &str) {
    let target = target.to_owned();
    std::thread::spawn(move || {
        let _ = std::process::Command::new("xdg-open")
            .arg(&target)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}
