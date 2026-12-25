//! Neutral Studio theme tokens, shared Dark/Light theme configuration,
//! subsetted Golos Text + IBM Plex Mono typography, and frameless resize helper.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use egui::{
    Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Id, ResizeDirection,
    Rounding, Stroke, ViewportCommand,
};
use serde::{Deserialize, Serialize};

// ─────────────────────────────────────────────────────────────────────────────
// Legacy Monochrome Glass constants (kept for backwards compatibility until
// all suite utilities migrate to `ThemeTokens`).
// ─────────────────────────────────────────────────────────────────────────────
pub const BG_CANVAS: Color32 = Color32::from_rgb(18, 18, 18); // #121212
pub const BG_CARD: Color32 = Color32::from_rgb(25, 25, 25); // #191919
pub const BG_SURFACE: Color32 = Color32::from_rgb(34, 34, 34); // #222222
pub const BG_HOVER: Color32 = Color32::from_rgb(42, 42, 42);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(43, 43, 43); // #2B2B2B
pub const BORDER_STRONG: Color32 = Color32::from_rgb(58, 58, 58); // #3A3A3A
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(237, 237, 237); // #EDEDED
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(168, 168, 168);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(138, 138, 138); // #8A8A8A
pub const BAR_EMPTY: Color32 = Color32::from_rgb(34, 34, 34);

// ─────────────────────────────────────────────────────────────────────────────
// Embedded subsetted typography (Golos Text 400/600 + IBM Plex Mono 400/500)
// ─────────────────────────────────────────────────────────────────────────────
const GOLOS_REGULAR: &[u8] = include_bytes!("../assets/fonts/GolosText-Regular.ttf");
const GOLOS_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/GolosText-SemiBold.ttf");
const PLEX_MONO_REGULAR: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Regular.ttf");
const PLEX_MONO_MEDIUM: &[u8] = include_bytes!("../assets/fonts/IBMPlexMono-Medium.ttf");

pub const FAMILY_UI_SEMIBOLD: &str = "golos_semibold";
pub const FAMILY_MONO_MEDIUM: &str = "plex_mono_medium";

pub fn font_ui(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

pub fn font_ui_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_UI_SEMIBOLD.into()))
}

pub fn font_mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

pub fn font_mono_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(FAMILY_MONO_MEDIUM.into()))
}

// ─────────────────────────────────────────────────────────────────────────────
// Neutral Studio ThemeConfig & ThemeTokens
// ─────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

impl ThemeMode {
    pub fn is_dark(self) -> bool {
        matches!(self, ThemeMode::Dark)
    }

    pub fn toggle(self) -> Self {
        match self {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        }
    }
}

/// Persisted theme configuration shared across all `mono` utilities at
/// `%LOCALAPPDATA%\mono\theme.json`. Future-ready for custom accent & presets
/// without exposing UI clutter now.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub mode: ThemeMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub custom_accent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
}

pub fn shared_theme_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("mono").join("theme.json")
    } else {
        PathBuf::from("mono_theme.json")
    }
}

impl ThemeConfig {
    pub fn load() -> Self {
        let path = shared_theme_path();
        if let Ok(raw) = fs::read_to_string(&path) {
            let trimmed = raw.trim_start_matches('\u{feff}');
            if let Ok(cfg) = serde_json::from_str::<ThemeConfig>(trimmed) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = shared_theme_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = crate::win::atomic_write(&path, json.as_bytes());
        }
    }

    pub fn tokens(&self) -> ThemeTokens {
        ThemeTokens::from_config(self)
    }
}

/// Single source of truth for Neutral Studio colors and geometry across all
/// `mono` apps. Zero hardcoded colors in widgets: read everything from here.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeTokens {
    pub is_dark: bool,
    pub bg: Color32,
    pub surface: Color32,
    pub elevated: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub accent_fg: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub danger: Color32,
    pub radius_window: f32,
    pub radius_card: f32,
    pub radius_control: f32,
    pub radius_kbd: f32,
}

impl Default for ThemeTokens {
    fn default() -> Self {
        Self::dark()
    }
}

impl ThemeTokens {
    /// Neutral Studio — Dark (default).
    pub const fn dark() -> Self {
        let accent = Color32::from_rgb(0xED, 0xED, 0xED); // #EDEDED
        Self {
            is_dark: true,
            bg: Color32::from_rgb(0x12, 0x12, 0x12),            // #121212
            surface: Color32::from_rgb(0x19, 0x19, 0x19),       // #191919
            elevated: Color32::from_rgb(0x22, 0x22, 0x22),      // #222222
            border: Color32::from_rgb(0x2B, 0x2B, 0x2B),        // #2B2B2B
            border_strong: Color32::from_rgb(0x3A, 0x3A, 0x3A), // #3A3A3A
            text: Color32::from_rgb(0xED, 0xED, 0xED),          // #EDEDED
            muted: Color32::from_rgb(0x8A, 0x8A, 0x8A),         // #8A8A8A
            accent,
            accent_fg: Color32::from_rgb(0x12, 0x12, 0x12),
            ok: Color32::from_rgb(0x3B, 0xA5, 0x6C),            // #3BA56C
            warn: Color32::from_rgb(0xD4, 0x9B, 0x35),          // #D49B35
            danger: Color32::from_rgb(0xD4, 0x5B, 0x5B),        // #D45B5B
            radius_window: 8.0,
            radius_card: 6.0,
            radius_control: 6.0,
            radius_kbd: 4.0,
        }
    }

    /// Neutral Studio — Light (purpose-built, not an inversion).
    pub const fn light() -> Self {
        let accent = Color32::from_rgb(0x17, 0x17, 0x17); // #171717
        Self {
            is_dark: false,
            bg: Color32::from_rgb(0xF6, 0xF6, 0xF6),            // #F6F6F6
            surface: Color32::from_rgb(0xFF, 0xFF, 0xFF),       // #FFFFFF
            elevated: Color32::from_rgb(0xEC, 0xEC, 0xEC),      // #ECECEC
            border: Color32::from_rgb(0xDC, 0xDC, 0xDC),        // #DCDCDC
            border_strong: Color32::from_rgb(0xC4, 0xC4, 0xC4), // #C4C4C4
            text: Color32::from_rgb(0x17, 0x17, 0x17),          // #171717
            muted: Color32::from_rgb(0x6B, 0x6B, 0x6B),         // #6B6B6B
            accent,
            accent_fg: Color32::from_rgb(0xFA, 0xFA, 0xFA),
            ok: Color32::from_rgb(0x25, 0x7D, 0x4E),            // #257D4E
            warn: Color32::from_rgb(0x9E, 0x6E, 0x14),          // #9E6E14
            danger: Color32::from_rgb(0xB5, 0x3B, 0x3B),        // #B53B3B
            radius_window: 8.0,
            radius_card: 6.0,
            radius_control: 6.0,
            radius_kbd: 4.0,
        }
    }

    pub fn from_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }

    pub fn from_config(cfg: &ThemeConfig) -> Self {
        let mut t = Self::from_mode(cfg.mode);
        if let Some(ref hex) = cfg.custom_accent {
            if let Some(col) = parse_hex_color(hex) {
                t.accent = col;
                t.accent_fg = contrast_fg(col);
            }
        } else {
            t.accent_fg = contrast_fg(t.accent);
        }
        t
    }

    /// Normalized clear color for `eframe::App::clear_color` (prevents white flash).
    pub fn clear_color(&self) -> [f32; 4] {
        self.bg.to_normalized_gamma_f32()
    }

    /// Windows DWM `COLORREF` (`0x00BBGGRR`) for `DWMWA_BORDER_COLOR`.
    pub fn border_colorref(&self) -> u32 {
        crate::win::rgb_to_colorref(self.border.r(), self.border.g(), self.border.b())
    }
}

/// Computes high-contrast foreground text color (`#121212` or `#FAFAFA`) for a given
/// accent background using WCAG 2.1 relative luminance.
pub fn contrast_fg(bg: Color32) -> Color32 {
    fn linearize(c: u8) -> f32 {
        let s = c as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    }
    let lum = 0.2126 * linearize(bg.r()) + 0.7152 * linearize(bg.g()) + 0.0722 * linearize(bg.b());
    if lum > 0.34 {
        Color32::from_rgb(0x12, 0x12, 0x12)
    } else {
        Color32::from_rgb(0xFA, 0xFA, 0xFA)
    }
}

pub fn parse_hex_color(hex: &str) -> Option<Color32> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

const ACTIVE_TOKENS_ID: &str = "mono_core_active_theme_tokens";

/// Reads the currently active `ThemeTokens` stored on `ctx` (defaults to Neutral Studio Dark).
pub fn active_tokens(ctx: &egui::Context) -> ThemeTokens {
    ctx.data(|d| d.get_temp::<ThemeTokens>(Id::new(ACTIVE_TOKENS_ID)))
        .unwrap_or_else(ThemeTokens::dark)
}

/// Installs the subsetted `Golos Text` (400/600) and `IBM Plex Mono` (400/500) fonts
/// bundled in `mono-core`.
pub fn install_suite_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "golos_regular".to_owned(),
        FontData::from_static(GOLOS_REGULAR),
    );
    fonts.font_data.insert(
        "golos_semibold".to_owned(),
        FontData::from_static(GOLOS_SEMIBOLD),
    );
    fonts.font_data.insert(
        "plex_mono_regular".to_owned(),
        FontData::from_static(PLEX_MONO_REGULAR),
    );
    fonts.font_data.insert(
        "plex_mono_medium".to_owned(),
        FontData::from_static(PLEX_MONO_MEDIUM),
    );

    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "golos_regular".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "plex_mono_regular".to_owned());

    fonts.families.insert(
        FontFamily::Name(FAMILY_UI_SEMIBOLD.into()),
        vec!["golos_semibold".to_owned(), "golos_regular".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Name(FAMILY_MONO_MEDIUM.into()),
        vec!["plex_mono_medium".to_owned(), "plex_mono_regular".to_owned()],
    );

    ctx.set_fonts(fonts);
}

/// Applies `ThemeTokens` to `ctx` visuals and stores them in `ctx` temp memory
/// so all shared `mono_core::widgets` stay automatically synchronized.
pub fn apply_theme(ctx: &egui::Context, tokens: &ThemeTokens) {
    ctx.data_mut(|d| d.insert_temp(Id::new(ACTIVE_TOKENS_ID), *tokens));

    let mut visuals = if tokens.is_dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.window_fill = tokens.bg;
    visuals.panel_fill = tokens.bg;
    visuals.extreme_bg_color = tokens.surface;
    visuals.faint_bg_color = tokens.elevated;
    visuals.override_text_color = Some(tokens.text);

    visuals.widgets.noninteractive.bg_fill = tokens.surface;
    visuals.widgets.noninteractive.weak_bg_fill = tokens.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, tokens.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, tokens.muted);
    visuals.widgets.noninteractive.rounding = Rounding::same(tokens.radius_control);

    visuals.widgets.inactive.bg_fill = tokens.surface;
    visuals.widgets.inactive.weak_bg_fill = tokens.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, tokens.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, tokens.text);
    visuals.widgets.inactive.rounding = Rounding::same(tokens.radius_control);

    visuals.widgets.hovered.bg_fill = tokens.elevated;
    visuals.widgets.hovered.weak_bg_fill = tokens.elevated;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, tokens.border_strong);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, tokens.text);
    visuals.widgets.hovered.rounding = Rounding::same(tokens.radius_control);
    visuals.widgets.hovered.expansion = 0.0;

    visuals.widgets.active.bg_fill = tokens.elevated;
    visuals.widgets.active.weak_bg_fill = tokens.elevated;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, tokens.border_strong);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, tokens.text);
    visuals.widgets.active.rounding = Rounding::same(tokens.radius_control);
    visuals.widgets.active.expansion = 0.0;

    visuals.selection.bg_fill = tokens.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, tokens.accent_fg);
    visuals.window_rounding = Rounding::same(tokens.radius_window);
    visuals.window_stroke = Stroke::new(1.0_f32, tokens.border);
    visuals.popup_shadow = egui::epaint::Shadow::NONE;
    visuals.window_shadow = egui::epaint::Shadow::NONE;

    ctx.set_visuals(visuals);
}

/// Convenience startup call: installs subsetted fonts and applies Neutral Studio theme.
pub fn init_suite_theme(ctx: &egui::Context, cfg: &ThemeConfig) -> ThemeTokens {
    install_suite_fonts(ctx);
    let tokens = cfg.tokens();
    apply_theme(ctx, &tokens);
    tokens
}

/// Lightweight mtime watcher for `%LOCALAPPDATA%\mono\theme.json` so all apps
/// live-sync Dark/Light changes made in `mono.`.
pub struct ThemeSync {
    pub config: ThemeConfig,
    pub tokens: ThemeTokens,
    last_mtime: Option<SystemTime>,
    last_check: Instant,
}

/// Polls `%LOCALAPPDATA%\mono\theme.json` on show (instant) and at most every 2s while visible.
impl ThemeSync {
    pub fn load_and_apply(ctx: &egui::Context) -> Self {
        let config = ThemeConfig::load();
        let tokens = init_suite_theme(ctx, &config);
        let last_mtime = fs::metadata(shared_theme_path())
            .ok()
            .and_then(|m| m.modified().ok());
        Self {
            config,
            tokens,
            last_mtime,
            last_check: Instant::now(),
        }
    }

    pub fn set_mode(&mut self, ctx: &egui::Context, hwnd: isize, mode: ThemeMode) {
        if self.config.mode == mode {
            return;
        }
        self.config.mode = mode;
        self.config.save();
        self.tokens = self.config.tokens();
        self.last_mtime = fs::metadata(shared_theme_path())
            .ok()
            .and_then(|m| m.modified().ok());
        apply_theme(ctx, &self.tokens);
        crate::win::apply_dwm_style_for_theme(hwnd, self.tokens.is_dark, self.tokens.border_colorref());
    }

    /// Forces an immediate mtime check (e.g. right when a window becomes visible).
    pub fn sync_now(&mut self, ctx: &egui::Context, hwnd: isize) -> bool {
        self.last_check = Instant::now();
        self.check_and_reload(ctx, hwnd)
    }

    /// Polls `theme.json` at most once every 2 seconds while visible; returns `true` if theme changed.
    pub fn poll(&mut self, ctx: &egui::Context, hwnd: isize) -> bool {
        if self.last_check.elapsed() < Duration::from_secs(2) {
            return false;
        }
        self.last_check = Instant::now();
        self.check_and_reload(ctx, hwnd)
    }

    fn check_and_reload(&mut self, ctx: &egui::Context, hwnd: isize) -> bool {
        let mtime = fs::metadata(shared_theme_path())
            .ok()
            .and_then(|m| m.modified().ok());
        if mtime == self.last_mtime {
            return false;
        }
        self.last_mtime = mtime;
        let fresh = ThemeConfig::load();
        if fresh != self.config {
            self.config = fresh;
            self.tokens = self.config.tokens();
            apply_theme(ctx, &self.tokens);
            crate::win::apply_dwm_style_for_theme(
                hwnd,
                self.tokens.is_dark,
                self.tokens.border_colorref(),
            );
            return true;
        }
        false
    }
}

/// Legacy clear color helper (defaults to Neutral Studio Dark `#121212`).
pub fn clear_color() -> [f32; 4] {
    ThemeTokens::dark().clear_color()
}

/// Legacy font + style initializer kept for compatibility with utilities not yet
/// migrated to `ThemeSync`.
pub fn configure_fonts_and_style(
    ctx: &egui::Context,
    inter_ttf: &'static [u8],
    jetbrains_mono_ttf: &'static [u8],
) {
    let mut fonts = FontDefinitions::default();
    fonts
        .font_data
        .insert("inter".to_owned(), FontData::from_static(inter_ttf));
    fonts.font_data.insert(
        "jetbrains".to_owned(),
        FontData::from_static(jetbrains_mono_ttf),
    );
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .insert(0, "inter".to_owned());
    fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "jetbrains".to_owned());
    ctx.set_fonts(fonts);
    apply_theme(ctx, &ThemeTokens::dark());
}

/// Smooth native edge & corner resizing for frameless `mono` windows.
pub fn handle_frameless_resize(ctx: &egui::Context) {
    let rect = ctx.screen_rect();
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    let border = 6.0;
    let left = pos.x < rect.left() + border;
    let right = pos.x > rect.right() - border;
    let top = pos.y < rect.top() + border;
    let bottom = pos.y > rect.bottom() - border;

    let dir = match (left, right, top, bottom) {
        (true, false, true, false) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
        (false, true, true, false) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
        (true, false, false, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
        (false, true, false, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
        (true, false, false, false) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
        (false, true, false, false) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
        (false, false, true, false) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
        (false, false, false, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
        _ => None,
    };

    if let Some((resize_dir, cursor)) = dir {
        ctx.set_cursor_icon(cursor);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_fg_picks_readable_polarity() {
        assert_eq!(contrast_fg(Color32::from_rgb(0xED, 0xED, 0xED)), Color32::from_rgb(0x12, 0x12, 0x12));
        assert_eq!(contrast_fg(Color32::from_rgb(0x17, 0x17, 0x17)), Color32::from_rgb(0xFA, 0xFA, 0xFA));
    }

    #[test]
    fn theme_config_roundtrip_and_bom_safe() {
        let cfg = ThemeConfig {
            mode: ThemeMode::Light,
            custom_accent: None,
            preset: None,
        };
        let raw = format!("\u{feff}{}", serde_json::to_string(&cfg).unwrap());
        let parsed: ThemeConfig = serde_json::from_str(raw.trim_start_matches('\u{feff}')).unwrap();
        assert_eq!(parsed, cfg);
        assert!(!parsed.tokens().is_dark);
    }

    #[test]
    fn dark_and_light_tokens_match_neutral_studio_spec() {
        let d = ThemeTokens::dark();
        assert_eq!(d.bg, Color32::from_rgb(0x12, 0x12, 0x12));
        assert_eq!(d.surface, Color32::from_rgb(0x19, 0x19, 0x19));
        assert_eq!(d.border, Color32::from_rgb(0x2B, 0x2B, 0x2B));
        assert_eq!(d.ok, Color32::from_rgb(0x3B, 0xA5, 0x6C));
        assert_eq!(d.radius_window, 8.0);
        assert_eq!(d.radius_card, 6.0);
        assert_eq!(d.radius_kbd, 4.0);

        let l = ThemeTokens::light();
        assert_eq!(l.bg, Color32::from_rgb(0xF6, 0xF6, 0xF6));
        assert_eq!(l.surface, Color32::from_rgb(0xFF, 0xFF, 0xFF));
        assert_eq!(l.border, Color32::from_rgb(0xDC, 0xDC, 0xDC));
        assert_eq!(l.ok, Color32::from_rgb(0x25, 0x7D, 0x4E));
    }
}
