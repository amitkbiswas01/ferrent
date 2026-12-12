//! Ferrent's look: matte black and white with no accent color, in a light
//! and a dark variant. "System" follows the desktop's light/dark preference,
//! read from the freedesktop settings portal (winit cannot see it on Linux).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use eframe::egui::{
    self, Color32, CornerRadius, Shadow, Stroke, Theme, Visuals, style::WidgetVisuals,
};
use serde::{Deserialize, Serialize};
use tracing::debug;

/// What the theme button chose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Choice {
    #[default]
    System,
    Light,
    Dark,
}

impl Choice {
    pub const ALL: [Choice; 3] = [Choice::System, Choice::Light, Choice::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Choice::System => "Match system",
            Choice::Light => "Light",
            Choice::Dark => "Dark",
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Choice::System => "💻",
            Choice::Light => "☀",
            Choice::Dark => "🌙",
        }
    }
}

/// The desktop's preference as last read from the portal.
const UNKNOWN: u8 = 0;
const DARK: u8 = 1;
const LIGHT: u8 = 2;

pub struct ThemeState {
    pub choice: Choice,
    system: Arc<AtomicU8>,
    applied: Option<Theme>,
}

impl ThemeState {
    /// Install both palettes and start watching the system preference.
    pub fn new(ctx: &egui::Context, rt: &tokio::runtime::Handle, choice: Choice) -> Self {
        ctx.set_visuals_of(Theme::Dark, dark());
        ctx.set_visuals_of(Theme::Light, light());
        ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(8.0, 5.0);
            style.spacing.button_padding = egui::vec2(8.0, 4.0);
        });
        let system = Arc::new(AtomicU8::new(UNKNOWN));
        rt.spawn(watch_system(system.clone(), ctx.clone()));
        Self {
            choice,
            system,
            applied: None,
        }
    }

    /// The theme to show now.
    fn wanted(&self, ctx: &egui::Context) -> Theme {
        match self.choice {
            Choice::Light => Theme::Light,
            Choice::Dark => Theme::Dark,
            Choice::System => match self.system.load(Ordering::Relaxed) {
                LIGHT => Theme::Light,
                DARK => Theme::Dark,
                _ => ctx.system_theme().unwrap_or(Theme::Dark),
            },
        }
    }

    /// Call once per frame; switches palettes when the wanted theme changed.
    pub fn update(&mut self, ctx: &egui::Context) {
        let theme = self.wanted(ctx);
        if self.applied != Some(theme) {
            ctx.set_theme(theme);
            self.applied = Some(theme);
        }
    }
}

/// Poll the portal's `color-scheme` setting (1 = dark, 2 = light). Polling
/// is a tiny local D-Bus call; it keeps up when the desktop switches.
async fn watch_system(state: Arc<AtomicU8>, ctx: egui::Context) {
    let Ok(conn) = zbus::Connection::session().await else {
        debug!("no D-Bus session bus; cannot follow the system theme");
        return;
    };
    loop {
        let value = match read_color_scheme(&conn).await {
            Ok(1) => DARK,
            Ok(2) => LIGHT,
            Ok(_) => UNKNOWN,
            Err(e) => {
                debug!("cannot read the system theme: {e}");
                return;
            }
        };
        if state.swap(value, Ordering::Relaxed) != value {
            ctx.request_repaint();
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

async fn read_color_scheme(conn: &zbus::Connection) -> zbus::Result<u32> {
    use zbus::{OwnedVariant, Variant};
    let reply = conn
        .call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.freedesktop.appearance", "color-scheme"),
        )
        .await?;
    let value: OwnedVariant = reply.body().deserialize()?;
    // Some portal versions wrap the value in a second variant.
    let value: Variant = match Variant::from(value) {
        Variant::Variant(inner) => *inner,
        v => v,
    };
    Ok(u32::try_from(value).unwrap_or(0))
}

fn gray(l: u8) -> Color32 {
    Color32::from_gray(l)
}

/// Shades for one palette, darkest to lightest meaning differs per theme.
struct Palette {
    panel: u8,
    window: u8,
    field: u8,
    faint: u8,
    line: u8,
    text: u8,
    strong: u8,
    /// Buttons: idle, hovered, pressed.
    button: [u8; 3],
    border: [u8; 3],
    selection: u8,
}

fn build(mut v: Visuals, p: Palette) -> Visuals {
    v.panel_fill = gray(p.panel);
    v.window_fill = gray(p.window);
    v.extreme_bg_color = gray(p.field);
    v.faint_bg_color = gray(p.faint);
    v.window_stroke = Stroke::new(1.0, gray(p.line));
    v.hyperlink_color = gray(p.strong);
    v.warn_fg_color = gray(p.strong);
    v.error_fg_color = gray(p.strong);
    v.selection.bg_fill = gray(p.selection);
    v.selection.stroke = Stroke::new(1.0, gray(p.strong));
    v.text_cursor.stroke = Stroke::new(2.0, gray(p.strong));

    let w = &mut v.widgets;
    w.noninteractive.bg_fill = gray(p.window);
    w.noninteractive.weak_bg_fill = gray(p.window);
    w.noninteractive.bg_stroke = Stroke::new(1.0, gray(p.line));
    w.noninteractive.fg_stroke = Stroke::new(1.0, gray(p.text));
    let set = |wv: &mut WidgetVisuals, i: usize, fg: u8| {
        wv.bg_fill = gray(p.button[i]);
        wv.weak_bg_fill = gray(p.button[i]);
        wv.bg_stroke = Stroke::new(1.0, gray(p.border[i]));
        wv.fg_stroke = Stroke::new(if i == 0 { 1.0 } else { 1.5 }, gray(fg));
    };
    set(&mut w.inactive, 0, p.text);
    set(&mut w.hovered, 1, p.strong);
    set(&mut w.active, 2, p.strong);
    set(&mut w.open, 1, p.strong);

    // Tables: each row's progress rule separates rows, so no row lines, and
    // column lines only show while the pointer is on them (for resizing).
    v.table.row_stroke = Stroke::NONE;
    v.table.header_stroke = Stroke::new(1.0, gray(p.line));
    v.table.resize_stroke = Some(Stroke::new(1.0, Color32::TRANSPARENT));

    // Matte: soft, close shadows and modest corners.
    v.window_shadow = Shadow {
        offset: [0, 4],
        blur: 14,
        spread: 0,
        color: Color32::from_black_alpha(if v.dark_mode { 110 } else { 28 }),
    };
    v.popup_shadow = Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(if v.dark_mode { 90 } else { 22 }),
    };
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(6);
    v
}

fn dark() -> Visuals {
    build(
        Visuals::dark(),
        Palette {
            panel: 20,
            window: 26,
            field: 12,
            faint: 30,
            line: 44,
            text: 214,
            strong: 250,
            button: [38, 50, 62],
            border: [38, 86, 120],
            selection: 56,
        },
    )
}

fn light() -> Visuals {
    build(
        Visuals::light(),
        Palette {
            panel: 244,
            window: 250,
            field: 255,
            faint: 236,
            line: 218,
            text: 40,
            strong: 0,
            button: [232, 222, 210],
            border: [232, 170, 130],
            selection: 222,
        },
    )
}

/// Progress fills, by what the torrent is doing: ink while it works, grays
/// when it is done or waiting. `Track` is the unfilled rule.
pub fn progress_fill(kind: Fill, dark: bool) -> Color32 {
    let (busy, seeding, checking, idle, track) = if dark {
        (236, 120, 92, 74, 40)
    } else {
        (16, 140, 172, 196, 226)
    };
    gray(match kind {
        Fill::Busy => busy,
        Fill::Seeding => seeding,
        Fill::Checking => checking,
        Fill::Idle => idle,
        Fill::Track => track,
    })
}

/// A percentage followed by a thin rule filled to it: the same language as
/// the torrent list, for places that show progress inside a cell.
pub fn meter(ui: &mut egui::Ui, fraction: f32, kind: Fill) {
    let dark = ui.visuals().dark_mode;
    let fraction = fraction.clamp(0.0, 1.0);
    ui.horizontal_centered(|ui| {
        ui.add_sized(
            [46.0, ui.available_height()],
            egui::Label::new(egui::RichText::new(crate::format::percent(fraction as f64)).small()),
        );
        let (rect, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width().max(10.0), 2.0),
            egui::Sense::hover(),
        );
        let painter = ui.painter();
        painter.rect_filled(rect, 0.0, progress_fill(Fill::Track, dark));
        let mut fill = rect;
        fill.set_width(rect.width() * fraction);
        painter.rect_filled(fill, 0.0, progress_fill(kind, dark));
    });
}

#[derive(Clone, Copy)]
pub enum Fill {
    Busy,
    Seeding,
    Checking,
    Idle,
    Track,
}

/// Grayscale copy of an RGBA image, for the in-app logo.
pub fn grayscale(rgba: &[u8]) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| {
            let l = (0.299 * px[0] as f32 + 0.587 * px[1] as f32 + 0.114 * px[2] as f32) as u8;
            [l, l, l, px[3]]
        })
        .collect()
}
