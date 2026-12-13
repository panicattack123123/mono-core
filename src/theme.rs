//! Exact Monochrome Glass palette, fonts, visuals, and frameless resize helper
//! shared across all `mono` suite utilities.

use egui::{
    Color32, CursorIcon, FontData, FontDefinitions, FontFamily, ResizeDirection, Rounding, Stroke,
    ViewportCommand,
};

pub const BG_CANVAS: Color32 = Color32::from_rgb(9, 9, 11); // #09090B
pub const BG_CARD: Color32 = Color32::from_rgb(17, 17, 20); // #111114
pub const BG_SURFACE: Color32 = Color32::from_rgb(24, 24, 27); // #18181B
pub const BG_HOVER: Color32 = Color32::from_rgb(34, 34, 39); // #222227
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(34, 34, 40);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(60, 60, 70);
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(250, 250, 250); // #FAFAFA
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(161, 161, 170); // #A1A1AA
pub const TEXT_MUTED: Color32 = Color32::from_rgb(113, 113, 122); // #71717A
pub const BAR_EMPTY: Color32 = Color32::from_rgb(28, 28, 33);

/// Normalized clear color for `eframe::App::clear_color` to prevent default dark flash.
pub fn clear_color() -> [f32; 4] {
    BG_CANVAS.to_normalized_gamma_f32()
}

/// Registers Inter (proportional) and JetBrains Mono (monospace) fonts and applies
/// the Monochrome Glass dark visuals to `ctx`.
pub fn configure_fonts_and_style(
    ctx: &egui::Context,
    inter_ttf: &'static [u8],
    jetbrains_mono_ttf: &'static [u8],
) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "inter".to_owned(),
        FontData::from_static(inter_ttf).into(),
    );
    fonts.font_data.insert(
        "jetbrains".to_owned(),
        FontData::from_static(jetbrains_mono_ttf).into(),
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

    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_CANVAS;
    visuals.panel_fill = BG_CANVAS;
    visuals.extreme_bg_color = BG_CARD;
    visuals.faint_bg_color = BG_SURFACE;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_SECONDARY);
    visuals.widgets.inactive.bg_fill = BG_SURFACE;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.active.bg_fill = Color32::from_rgb(45, 45, 52);
    visuals.selection.bg_fill = Color32::from_rgb(240, 240, 245);
    visuals.selection.stroke = Stroke::new(1.0_f32, BG_CANVAS);
    visuals.window_rounding = Rounding::same(12.0);
    ctx.set_visuals(visuals);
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
