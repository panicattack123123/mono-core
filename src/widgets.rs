//! Reusable monochrome UI widgets shared across `mono` suite utilities.

use egui::{Align2, FontFamily, FontId, Frame, Id, Margin, RichText, Rounding, Stroke, Vec2};

use crate::theme::{
    BG_CANVAS, BG_CARD, BG_SURFACE, BORDER_STRONG, BORDER_SUBTLE, TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::updater::{open_url, UpdateInfo};

/// Standard rounded Monochrome Glass card container.
pub fn mono_card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    Frame::none()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .rounding(Rounding::same(11.0))
        .inner_margin(Margin::symmetric(14.0, 12.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

/// Compact monospace tag pill.
pub fn mini_tag(ui: &mut egui::Ui, text: &str) {
    Frame::none()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
        .rounding(Rounding::same(4.0))
        .inner_margin(Margin::symmetric(5.0, 1.0))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(FontId::new(9.5, FontFamily::Monospace))
                    .color(TEXT_SECONDARY),
            );
        });
}

/// Quiet Option B top-bar update pill (`↑ vX.Y.Z`). Opens GitHub Release URL on click.
pub fn update_badge_button(
    ui: &mut egui::Ui,
    info: &UpdateInfo,
    skipped_tag: &str,
    tooltip: &str,
    height: f32,
) {
    if !info.is_newer || info.latest_tag == skipped_tag {
        return;
    }
    let btn = egui::Button::new(
        RichText::new(format!("↑ {}", info.latest_tag))
            .font(FontId::new(10.5, FontFamily::Monospace))
            .color(TEXT_PRIMARY),
    )
    .fill(BG_SURFACE)
    .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
    .rounding(Rounding::same(6.0))
    .min_size(Vec2::new(0.0, height));
    if ui.add(btn).on_hover_text(tooltip).clicked() {
        open_url(&info.release_url);
    }
}

/// Bottom-right anchored toast overlay (safe against window resize).
pub fn toast_overlay(ctx: &egui::Context, id: &str, msg: &str) {
    egui::Area::new(Id::new(id))
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -14.0))
        .show(ctx, |ui| {
            Frame::none()
                .fill(TEXT_PRIMARY)
                .rounding(Rounding::same(7.0))
                .inner_margin(Margin::symmetric(12.0, 6.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(msg)
                                .font(FontId::new(11.5, FontFamily::Proportional))
                                .color(BG_CANVAS),
                        )
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                });
        });
}
