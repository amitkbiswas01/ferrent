//! The "Software update" dialog: check, download, verify and install a newer
//! release (see [`crate::update`]).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui::{self, RichText};
use tracing::debug;

use super::{App, Msg, Spawner, open_external};
use crate::format;
use crate::settings::APP_NAME;
use crate::update::{self, CURRENT_VERSION, Release};

#[derive(Default)]
pub struct Updater {
    pub open: bool,
    state: State,
    /// A newer release found by a check, for the status bar.
    pub available: Option<Release>,
    can_install: bool,
    task: Option<tokio::task::AbortHandle>,
}

#[derive(Default)]
enum State {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    Downloading(Release, Arc<AtomicU64>),
    Installing(Release),
    Installed(Release),
    Failed(String),
}

pub(crate) enum UpdateMsg {
    Checked {
        result: Result<Release, String>,
        manual: bool,
    },
    Downloaded(Release, Result<PathBuf, String>),
    Installed(Release, Result<(), String>),
}

enum Action {
    Close,
    Download(Release),
    CancelDownload(Release),
    OpenPage(String),
    Retry,
    Restart,
}

impl Updater {
    fn busy(&self) -> bool {
        matches!(
            self.state,
            State::Checking | State::Downloading(..) | State::Installing(_)
        )
    }

    /// Look for a newer release. A manual check opens the dialog and also
    /// reports "up to date" and errors; a background one stays quiet.
    pub fn check(&mut self, sp: &Spawner, manual: bool) {
        if manual {
            self.open = true;
        }
        if self.busy() || matches!(self.state, State::Installed(_)) {
            return;
        }
        if manual {
            self.state = State::Checking;
        }
        self.task = Some(sp.spawn(async move {
            let result = update::check().await.map_err(|e| format!("{e:#}"));
            Msg::Update(UpdateMsg::Checked { result, manual })
        }));
    }

    /// Open the dialog for the release shown in the status bar.
    pub fn show_available(&mut self) {
        self.open = true;
        if !self.busy()
            && !matches!(self.state, State::Installed(_))
            && let Some(r) = self.available.clone()
        {
            self.state = State::Available(r);
        }
    }

    pub fn installed_version(&self) -> Option<&str> {
        match &self.state {
            State::Installed(r) => Some(&r.version),
            _ => None,
        }
    }

    pub fn handle(&mut self, msg: UpdateMsg, sp: &Spawner) {
        match msg {
            UpdateMsg::Checked { result, manual } => {
                self.task = None;
                self.can_install = update::can_install();
                match result {
                    Ok(r) if r.is_newer() => {
                        self.available = Some(r.clone());
                        if manual || matches!(self.state, State::Idle) {
                            self.state = State::Available(r);
                        }
                    }
                    Ok(_) => {
                        self.available = None;
                        if manual {
                            self.state = State::UpToDate;
                        }
                    }
                    Err(e) if manual => self.state = State::Failed(e),
                    Err(e) => debug!("update check failed: {e}"),
                }
            }
            UpdateMsg::Downloaded(r, Ok(path)) => {
                self.task = None;
                self.state = State::Installing(r.clone());
                sp.blocking(move || {
                    let res = update::install(&path).map_err(|e| format!("{e:#}"));
                    Some(Msg::Update(UpdateMsg::Installed(r, res)))
                });
            }
            UpdateMsg::Downloaded(_, Err(e)) => {
                self.task = None;
                self.state = State::Failed(e);
            }
            UpdateMsg::Installed(r, Ok(())) => {
                self.available = None;
                self.open = true;
                self.state = State::Installed(r);
            }
            UpdateMsg::Installed(_, Err(e)) => {
                self.open = true;
                self.state = State::Failed(e);
            }
        }
    }

    fn start_download(&mut self, sp: &Spawner, r: Release) {
        let Some(pkg) = r.package.clone() else {
            return;
        };
        let done = Arc::new(AtomicU64::new(0));
        let (release, counter) = (r.clone(), done.clone());
        self.task = Some(sp.spawn(async move {
            let res = update::download(&pkg, &counter)
                .await
                .map_err(|e| format!("{e:#}"));
            Msg::Update(UpdateMsg::Downloaded(release, res))
        }));
        self.state = State::Downloading(r, done);
    }
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let u = &mut app.updater;
    if !u.open {
        return;
    }
    let installing = matches!(u.state, State::Installing(_));
    let mut open = true;
    let mut action: Option<Action> = None;
    let mut window = egui::Window::new("Software update")
        .collapsible(false)
        .resizable(false)
        .default_width(460.0)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]);
    if !installing {
        // apt is running: the dialog stays until it is done.
        window = window.open(&mut open);
    }
    window.show(ctx, |ui| {
        ui.set_min_width(420.0);
        match &u.state {
            State::Idle | State::Checking => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Checking for updates…");
                });
            }
            State::UpToDate => {
                ui.label(format!(
                    "You have the latest version of {APP_NAME} ({CURRENT_VERSION})."
                ));
                ui.add_space(6.0);
                if ui.button("Close").clicked() {
                    action = Some(Action::Close);
                }
            }
            State::Available(r) => {
                ui.heading(format!("{APP_NAME} {} is available", r.version));
                ui.label(RichText::new(format!("You have {CURRENT_VERSION}.")).weak());
                if !r.notes.is_empty() {
                    ui.add_space(4.0);
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(220.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(&r.notes).wrap());
                            });
                    });
                }
                ui.add_space(6.0);
                let installable = u.can_install && r.package.is_some();
                if !u.can_install {
                    ui.label(
                        RichText::new(
                            "This copy was not installed from the .deb package, so it cannot \
                             update itself. Get the new version from the release page.",
                        )
                        .weak(),
                    );
                } else if r.package.is_none() {
                    ui.label(
                        RichText::new("This release has no signed package for this computer.")
                            .color(ui.visuals().warn_fg_color),
                    );
                }
                ui.horizontal(|ui| {
                    if installable {
                        let size = r.package.as_ref().map_or(0, |p| p.size);
                        if ui
                            .button(format!("Download and install ({})", format::size(size)))
                            .on_hover_text(
                                "Checks the download's signature, then installs it with apt. \
                                 The system asks for your password.",
                            )
                            .clicked()
                        {
                            action = Some(Action::Download(r.clone()));
                        }
                    }
                    if ui.button("Release page").clicked() {
                        action = Some(Action::OpenPage(r.page.clone()));
                    }
                    if ui.button("Later").clicked() {
                        action = Some(Action::Close);
                    }
                });
            }
            State::Downloading(r, done) => {
                let total = r.package.as_ref().map_or(0, |p| p.size).max(1);
                let got = done.load(Ordering::Relaxed);
                ui.label(format!("Downloading {APP_NAME} {}…", r.version));
                ui.add(
                    egui::ProgressBar::new(got as f32 / total as f32).text(format!(
                        "{} of {}",
                        format::size(got),
                        format::size(total)
                    )),
                );
                ui.add_space(4.0);
                if ui.button("Cancel").clicked() {
                    action = Some(Action::CancelDownload(r.clone()));
                }
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(150));
            }
            State::Installing(r) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Installing {APP_NAME} {}…", r.version));
                });
                ui.label(RichText::new("Enter your password when the system asks for it.").weak());
            }
            State::Installed(r) => {
                ui.label(format!("{APP_NAME} {} is installed.", r.version));
                ui.label(
                    RichText::new(
                        "Restart to start using it. Transfers continue after the restart.",
                    )
                    .weak(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Restart now").clicked() {
                        action = Some(Action::Restart);
                    }
                    if ui.button("Later").clicked() {
                        action = Some(Action::Close);
                    }
                });
            }
            State::Failed(e) => {
                ui.label(
                    RichText::new(format!("Update failed: {e}")).color(ui.visuals().error_fg_color),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Try again").clicked() {
                        action = Some(Action::Retry);
                    }
                    if ui.button("Close").clicked() {
                        action = Some(Action::Close);
                    }
                });
            }
        }
    });
    if !open {
        action = Some(match &u.state {
            State::Downloading(r, _) => Action::CancelDownload(r.clone()),
            _ => Action::Close,
        });
        if let Some(Action::CancelDownload(_)) = action {
            u.open = false;
        }
    }

    match action {
        None => {}
        Some(Action::Close) => {
            u.open = false;
            if !matches!(u.state, State::Installed(_)) {
                u.state = State::Idle;
            }
        }
        Some(Action::Download(r)) => u.start_download(&app.sp, r),
        Some(Action::CancelDownload(r)) => {
            if let Some(t) = u.task.take() {
                t.abort();
            }
            u.state = State::Available(r);
        }
        Some(Action::OpenPage(url)) => open_external(&url),
        Some(Action::Retry) => {
            u.state = State::Idle;
            u.check(&app.sp, true);
        }
        Some(Action::Restart) => {
            update::request_restart();
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
}
