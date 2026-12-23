//! Reusable Monochrome Glass UI widgets shared across `mono` suite utilities,
//! including the built-in in-app auto-updater badge, modal dialog, and settings row.

use egui::{
    Align, Align2, Color32, FontFamily, FontId, Frame, Id, Layout, Margin, Order, Pos2, Rect,
    RichText, Rounding, Sense, Stroke, Vec2,
};

use crate::theme::{
    BAR_EMPTY, BG_CANVAS, BG_CARD, BG_HOVER, BG_SURFACE, BORDER_STRONG, BORDER_SUBTLE, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY,
};
use crate::updater::{open_url, UpdateInfo, UpdatePhase, UpdaterHandle};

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

/// Legacy top-bar update pill (`↑ vX.Y.Z`) that opens the GitHub Release URL directly.
/// Preserved for backwards compatibility; prefer `update_badge_interactive` + `update_modal_overlay`.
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

/// Interactive top-bar pill for the in-app auto-updater.
/// Shows `↑ vX.Y.Z` when available, `↓ 45%` while downloading in background,
/// `↻ vX.Y.Z` when ready to restart, and opens the Monochrome Glass update modal on click.
pub fn update_badge_interactive(
    ui: &mut egui::Ui,
    updater: &UpdaterHandle,
    is_ru: bool,
    height: f32,
) {
    let snap = updater.snapshot();
    if snap.disabled_by_env {
        return;
    }

    let (label, tip, accent_fill) = match &snap.phase {
        UpdatePhase::Available => {
            if snap.is_snoozed() {
                return;
            }
            let Some(ref info) = snap.info else {
                return;
            };
            if !info.is_newer {
                return;
            }
            let tip = if is_ru {
                format!("Доступно обновление {} — нажмите, чтобы установить", info.latest_tag)
            } else {
                format!("Update {} available — click to install", info.latest_tag)
            };
            (format!("↑ {}", info.latest_tag), tip, false)
        }
        UpdatePhase::Downloading {
            downloaded, total, ..
        } => {
            let pct = if *total > 0 {
                ((*downloaded as f64 / *total as f64) * 100.0).clamp(0.0, 100.0) as u32
            } else {
                0
            };
            let tip = if is_ru {
                "Идёт загрузка обновления — нажмите для подробностей".into()
            } else {
                "Downloading update — click for details".into()
            };
            (format!("↓ {}%", pct), tip, false)
        }
        UpdatePhase::Verifying => {
            let tip = if is_ru {
                "Проверка целостности SHA-256…".into()
            } else {
                "Verifying SHA-256 integrity…".into()
            };
            ("SHA…".into(), tip, false)
        }
        UpdatePhase::ReadyToRestart { .. } => {
            let tag = snap
                .info
                .as_ref()
                .map(|i| i.latest_tag.as_str())
                .unwrap_or("update");
            let tip = if is_ru {
                "Обновление готово — нажмите, чтобы перезапустить".into()
            } else {
                "Update ready — click to restart and apply".into()
            };
            (format!("↻ {}", tag), tip, true)
        }
        UpdatePhase::Error(err) if snap.has_actionable_update() || snap.last_check_manual => {
            let tip = err.user_message(is_ru);
            ("!".into(), tip, false)
        }
        _ => return,
    };

    let (fill, text_col, stroke_col) = if accent_fill {
        (TEXT_PRIMARY, BG_CANVAS, TEXT_PRIMARY)
    } else {
        (BG_SURFACE, TEXT_PRIMARY, BORDER_STRONG)
    };

    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::new(10.5, FontFamily::Monospace))
            .strong()
            .color(text_col),
    )
    .fill(fill)
    .stroke(Stroke::new(1.0_f32, stroke_col))
    .rounding(Rounding::same(6.0))
    .min_size(Vec2::new(0.0, height));

    if ui.add(btn).on_hover_text(tip).clicked() {
        updater.open_modal();
    }
}

/// Ready-to-drop settings card row for manual update checking ("Check for updates").
pub fn update_settings_row(ui: &mut egui::Ui, updater: &UpdaterHandle, is_ru: bool) {
    let snap = updater.snapshot();

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new(if is_ru {
                    "Обновления приложения"
                } else {
                    "Application updates"
                })
                .size(13.0)
                .color(TEXT_PRIMARY),
            );

            let sub = if snap.disabled_by_env {
                if is_ru {
                    "Отключено через MONO_UPDATER_DISABLE".into()
                } else {
                    "Disabled via MONO_UPDATER_DISABLE".into()
                }
            } else {
                match &snap.phase {
                    UpdatePhase::Checking => {
                        if is_ru {
                            "Проверка обновлений…".into()
                        } else {
                            "Checking for updates…".into()
                        }
                    }
                    UpdatePhase::UpToDate => {
                        if is_ru {
                            format!("Установлена последняя версия (v{})", updater.current_version())
                        } else {
                            format!("You're up to date (v{})", updater.current_version())
                        }
                    }
                    UpdatePhase::Available => {
                        let tag = snap
                            .info
                            .as_ref()
                            .map(|i| i.latest_tag.as_str())
                            .unwrap_or("");
                        if is_ru {
                            format!("Доступна новая версия {}", tag)
                        } else {
                            format!("New version {} available", tag)
                        }
                    }
                    UpdatePhase::Downloading {
                        downloaded, total, ..
                    } => {
                        let pct = if *total > 0 {
                            ((*downloaded as f64 / *total as f64) * 100.0).clamp(0.0, 100.0) as u32
                        } else {
                            0
                        };
                        if is_ru {
                            format!("Скачивание обновления: {}%", pct)
                        } else {
                            format!("Downloading update: {}%", pct)
                        }
                    }
                    UpdatePhase::Verifying => {
                        if is_ru {
                            "Проверка SHA-256…".into()
                        } else {
                            "Verifying SHA-256…".into()
                        }
                    }
                    UpdatePhase::ReadyToRestart { .. } => {
                        if is_ru {
                            "Обновление скачано — готово к перезапуску".into()
                        } else {
                            "Update downloaded — ready to restart".into()
                        }
                    }
                    UpdatePhase::Error(err) => err.user_message(is_ru),
                    _ => format!("v{}", updater.current_version()),
                }
            };

            ui.label(
                RichText::new(sub)
                    .font(FontId::new(11.0, FontFamily::Monospace))
                    .color(TEXT_MUTED),
            );
        });

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let show_open = matches!(
                snap.phase,
                UpdatePhase::Available
                    | UpdatePhase::Downloading { .. }
                    | UpdatePhase::Verifying
                    | UpdatePhase::ReadyToRestart { .. }
            );

            if show_open {
                let lbl = match snap.phase {
                    UpdatePhase::ReadyToRestart { .. } => {
                        if is_ru {
                            "Перезапустить"
                        } else {
                            "Restart"
                        }
                    }
                    _ => {
                        if is_ru {
                            "Открыть"
                        } else {
                            "Open"
                        }
                    }
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(lbl).size(12.0).color(BG_CANVAS).strong())
                            .fill(TEXT_PRIMARY)
                            .rounding(Rounding::same(7.0))
                            .min_size(Vec2::new(0.0, 28.0)),
                    )
                    .clicked()
                {
                    updater.open_modal();
                }
            } else {
                let busy = snap.checking || snap.disabled_by_env;
                let lbl = if snap.checking {
                    if is_ru {
                        "Проверка…"
                    } else {
                        "Checking…"
                    }
                } else if is_ru {
                    "Проверить обновления"
                } else {
                    "Check for updates"
                };
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(RichText::new(lbl).size(12.0).color(TEXT_PRIMARY))
                            .fill(BG_SURFACE)
                            .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                            .rounding(Rounding::same(7.0))
                            .min_size(Vec2::new(0.0, 28.0)),
                    )
                    .clicked()
                {
                    updater.check_now();
                }
            }
        });
    });
}

/// Full Monochrome Glass in-app update modal overlay.
/// Call once per frame at the end of `eframe::App::update`.
/// When the user confirms restart and the binary swap succeeds, `on_restart_ready` is invoked
/// so the host app can persist its config/state and close cleanly.
pub fn update_modal_overlay(
    ctx: &egui::Context,
    updater: &UpdaterHandle,
    app_name: &str,
    is_ru: bool,
    on_restart_ready: impl FnOnce(),
) {
    let snap = updater.snapshot();
    if !snap.modal_open {
        return;
    }

    let mandatory = snap
        .info
        .as_ref()
        .map(|i| i.is_newer && i.mandatory)
        .unwrap_or(false);

    // Keep repainting smoothly while downloading or verifying
    if matches!(
        snap.phase,
        UpdatePhase::Downloading { .. } | UpdatePhase::Verifying | UpdatePhase::Checking
    ) {
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
    }

    // Dimmed backdrop covering the whole window
    let screen = ctx.screen_rect();
    egui::Area::new(Id::new("mono_updater_backdrop"))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(0, 0, 0, 170));
            if resp.clicked() && !mandatory {
                updater.close_modal();
            }
        });

    let mut restart_triggered = false;

    egui::Area::new(Id::new("mono_updater_modal"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            let modal_w = (screen.width() - 48.0).clamp(320.0, 440.0);
            let frame_resp = Frame::none()
                .fill(BG_CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                .rounding(Rounding::same(13.0))
                .inner_margin(Margin::symmetric(18.0, 16.0))
                .show(ui, |ui| {
                    ui.set_width(modal_w);

                    // ── Header ──
                    ui.horizontal(|ui| {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                        ui.painter()
                            .circle_filled(dot_rect.center(), 3.5, TEXT_PRIMARY);

                        let title = if mandatory {
                            if is_ru {
                                format!("Обязательное обновление {}", app_name)
                            } else {
                                format!("Required {} update", app_name)
                            }
                        } else if is_ru {
                            format!("Обновление {}", app_name)
                        } else {
                            format!("{} Update", app_name)
                        };
                        ui.label(
                            RichText::new(title)
                                .font(FontId::new(14.5, FontFamily::Monospace))
                                .strong()
                                .color(TEXT_PRIMARY),
                        );

                        if !mandatory {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let close_btn = egui::Button::new(
                                    RichText::new("×").size(15.0).color(TEXT_MUTED),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .rounding(Rounding::same(6.0))
                                .min_size(Vec2::splat(24.0));
                                if ui.add(close_btn).clicked() {
                                    updater.close_modal();
                                }
                            });
                        }
                    });

                    ui.add_space(10.0);

                    // ── Version & Metadata Pill ──
                    if let Some(ref info) = snap.info {
                        Frame::none()
                            .fill(BG_SURFACE)
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::symmetric(12.0, 8.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("v{}", updater.current_version()))
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(TEXT_MUTED),
                                    );
                                    ui.label(
                                        RichText::new("→")
                                            .font(FontId::new(12.0, FontFamily::Monospace))
                                            .color(TEXT_SECONDARY),
                                    );
                                    ui.label(
                                        RichText::new(&info.latest_tag)
                                            .font(FontId::new(12.5, FontFamily::Monospace))
                                            .strong()
                                            .color(TEXT_PRIMARY),
                                    );

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if info.size > 0 {
                                            ui.label(
                                                RichText::new(format_bytes_mb(info.size))
                                                    .font(FontId::new(11.0, FontFamily::Monospace))
                                                    .color(TEXT_MUTED),
                                            );
                                        }
                                        if let Some(ref date) = info.published_at {
                                            ui.label(
                                                RichText::new(date)
                                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                                    .color(TEXT_MUTED),
                                            );
                                        }
                                    });
                                });
                            });
                    }

                    // ── Body by Phase ──
                    ui.add_space(12.0);
                    match &snap.phase {
                        UpdatePhase::Checking => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(if is_ru {
                                        "Проверяем последнюю версию…"
                                    } else {
                                        "Checking latest release…"
                                    })
                                    .size(12.5)
                                    .color(TEXT_SECONDARY),
                                );
                            });
                        }
                        UpdatePhase::UpToDate => {
                            ui.label(
                                RichText::new(if is_ru {
                                    format!(
                                        "Установлена актуальная версия v{}.",
                                        updater.current_version()
                                    )
                                } else {
                                    format!(
                                        "You already have the latest version (v{}).",
                                        updater.current_version()
                                    )
                                })
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                            );
                            ui.add_space(14.0);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if modal_secondary_btn(ui, if is_ru { "Закрыть" } else { "Close" })
                                    .clicked()
                                {
                                    updater.close_modal();
                                }
                            });
                        }
                        UpdatePhase::Available => {
                            if let Some(ref info) = snap.info {
                                render_changelog_box(ui, &info.changelog, is_ru);
                                ui.add_space(14.0);

                                ui.horizontal(|ui| {
                                    if modal_primary_btn(
                                        ui,
                                        if is_ru {
                                            "Обновить сейчас"
                                        } else {
                                            "Update now"
                                        },
                                    )
                                    .clicked()
                                    {
                                        updater.start_download();
                                    }

                                    if !mandatory {
                                        if modal_secondary_btn(
                                            ui,
                                            if is_ru { "Позже" } else { "Later" },
                                        )
                                        .on_hover_text(if is_ru {
                                            "Скрыть напоминание на 24 часа"
                                        } else {
                                            "Hide reminder for 24 hours"
                                        })
                                        .clicked()
                                        {
                                            updater.snooze_24h();
                                        }
                                    }

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let link = egui::Button::new(
                                            RichText::new("GitHub ↗")
                                                .font(FontId::new(11.0, FontFamily::Monospace))
                                                .color(TEXT_MUTED),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE);
                                        if ui.add(link).clicked() {
                                            open_url(&info.release_url);
                                        }
                                    });
                                });
                            }
                        }
                        UpdatePhase::Downloading {
                            downloaded,
                            total,
                            speed_bps,
                        } => {
                            let frac = if *total > 0 {
                                (*downloaded as f32 / *total as f32).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let pct = (frac * 100.0).round() as u32;

                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(if is_ru {
                                        format!("Загрузка… {}%", pct)
                                    } else {
                                        format!("Downloading… {}%", pct)
                                    })
                                    .size(12.5)
                                    .color(TEXT_PRIMARY),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let speed_str = format_speed(*speed_bps);
                                    let size_str = if *total > 0 {
                                        format!(
                                            "{} / {} · {}",
                                            format_bytes_mb(*downloaded),
                                            format_bytes_mb(*total),
                                            speed_str
                                        )
                                    } else {
                                        format!("{} · {}", format_bytes_mb(*downloaded), speed_str)
                                    };
                                    ui.label(
                                        RichText::new(size_str)
                                            .font(FontId::new(11.0, FontFamily::Monospace))
                                            .color(TEXT_MUTED),
                                    );
                                });
                            });

                            ui.add_space(8.0);
                            draw_mono_progress_bar(ui, frac);
                            ui.add_space(14.0);

                            ui.horizontal(|ui| {
                                if modal_secondary_btn(
                                    ui,
                                    if is_ru { "Отмена" } else { "Cancel" },
                                )
                                .clicked()
                                {
                                    updater.cancel_download();
                                }
                                if !mandatory {
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if modal_secondary_btn(
                                            ui,
                                            if is_ru {
                                                "Свернуть в фон"
                                            } else {
                                                "Hide to background"
                                            },
                                        )
                                        .clicked()
                                        {
                                            updater.close_modal();
                                        }
                                    });
                                }
                            });
                        }
                        UpdatePhase::Verifying => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(if is_ru {
                                        "Проверка целостности файла (SHA-256)…"
                                    } else {
                                        "Verifying file integrity (SHA-256)…"
                                    })
                                    .size(12.5)
                                    .color(TEXT_PRIMARY),
                                );
                            });
                            ui.add_space(8.0);
                            draw_mono_progress_bar(ui, 1.0);
                        }
                        UpdatePhase::ReadyToRestart {
                            needs_uac,
                            verified_sha256,
                            ..
                        } => {
                            let status = if *verified_sha256 {
                                if is_ru {
                                    "Файл скачан и прошёл проверку SHA-256. Настройки и данные сохранятся."
                                } else {
                                    "Update downloaded and verified (SHA-256). Settings and data will be preserved."
                                }
                            } else if is_ru {
                                "Файл скачан и готов к установке. Настройки и данные сохранятся."
                            } else {
                                "Update downloaded and ready to install. Settings and data will be preserved."
                            };
                            ui.label(RichText::new(status).size(12.5).color(TEXT_SECONDARY));

                            if *needs_uac {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(if is_ru {
                                        "Потребуется подтверждение прав администратора (UAC)."
                                    } else {
                                        "Administrator permission (UAC) will be requested."
                                    })
                                    .size(11.5)
                                    .color(TEXT_MUTED),
                                );
                            }

                            ui.add_space(14.0);
                            ui.horizontal(|ui| {
                                if modal_primary_btn(
                                    ui,
                                    if is_ru {
                                        "Перезапустить и обновить"
                                    } else {
                                        "Restart & Update"
                                    },
                                )
                                .clicked()
                                {
                                    if updater.apply_and_restart().is_ok() {
                                        restart_triggered = true;
                                    }
                                }

                                if !mandatory {
                                    if modal_secondary_btn(
                                        ui,
                                        if is_ru { "Позже" } else { "Later" },
                                    )
                                    .clicked()
                                    {
                                        updater.close_modal();
                                    }
                                }
                            });
                        }
                        UpdatePhase::Applying => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(if is_ru {
                                        "Устанавливаем обновление и перезапускаем…"
                                    } else {
                                        "Applying update and restarting…"
                                    })
                                    .size(12.5)
                                    .color(TEXT_PRIMARY),
                                );
                            });
                        }
                        UpdatePhase::Error(err) => {
                            Frame::none()
                                .fill(Color32::from_rgb(24, 18, 20))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(72, 42, 46)))
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::symmetric(12.0, 10.0))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(err.user_message(is_ru))
                                            .size(12.5)
                                            .color(TEXT_PRIMARY),
                                    );
                                });

                            ui.add_space(14.0);
                            let manual_url = snap
                                .info
                                .as_ref()
                                .map(|i| i.release_url.clone())
                                .unwrap_or_else(|| {
                                    format!("https://github.com/{}/releases/latest", updater.repo())
                                });

                            ui.horizontal(|ui| {
                                if modal_primary_btn(
                                    ui,
                                    if is_ru { "Повторить" } else { "Retry" },
                                )
                                .clicked()
                                {
                                    if snap.has_actionable_update() {
                                        updater.start_download();
                                    } else {
                                        updater.check_now();
                                    }
                                }

                                if modal_secondary_btn(
                                    ui,
                                    if is_ru {
                                        "Скачать вручную ↗"
                                    } else {
                                        "Download manually ↗"
                                    },
                                )
                                .clicked()
                                {
                                    open_url(&manual_url);
                                }
                            });
                        }
                        UpdatePhase::Idle => {
                            updater.close_modal();
                        }
                    }
                });

            // Subtle Monochrome Glass top highlight line inside rounded modal border
            let r = frame_resp.response.rect;
            ui.painter().line_segment(
                [Pos2::new(r.left() + 14.0, r.top() + 1.0), Pos2::new(r.right() - 14.0, r.top() + 1.0)],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 18)),
            );
        });

    if restart_triggered {
        on_restart_ready();
    }
}

fn render_changelog_box(ui: &mut egui::Ui, changelog: &str, is_ru: bool) {
    let text = if changelog.trim().is_empty() {
        if is_ru {
            "Улучшения стабильности и исправления ошибок."
        } else {
            "Stability improvements and bug fixes."
        }
    } else {
        changelog.trim()
    };

    ui.label(
        RichText::new(if is_ru { "Что нового" } else { "What's new" })
            .font(FontId::new(11.0, FontFamily::Monospace))
            .color(TEXT_MUTED),
    );
    ui.add_space(4.0);

    Frame::none()
        .fill(Color32::from_rgb(13, 13, 16))
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .rounding(Rounding::same(8.0))
        .inner_margin(Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .max_height(140.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(text)
                            .size(12.0)
                            .color(TEXT_SECONDARY),
                    );
                });
        });
}

fn draw_mono_progress_bar(ui: &mut egui::Ui, fraction: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, Rounding::same(3.0), BAR_EMPTY);
    let fill_w = (rect.width() * fraction.clamp(0.0, 1.0)).max(if fraction > 0.0 { 4.0 } else { 0.0 });
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        ui.painter()
            .rect_filled(fill_rect, Rounding::same(3.0), TEXT_PRIMARY);
    }
}

fn modal_primary_btn(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.5).strong().color(BG_CANVAS))
            .fill(TEXT_PRIMARY)
            .rounding(Rounding::same(7.0))
            .min_size(Vec2::new(0.0, 30.0)),
    )
}

fn modal_secondary_btn(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(TEXT_PRIMARY))
            .fill(BG_HOVER)
            .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
            .rounding(Rounding::same(7.0))
            .min_size(Vec2::new(0.0, 30.0)),
    )
}

fn format_bytes_mb(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1.0 {
        format!("{:.1} MB", mb)
    } else {
        format!("{:.0} KB", (bytes as f64 / 1024.0).max(1.0))
    }
}

fn format_speed(bps: f64) -> String {
    if bps <= 0.0 {
        return "—".into();
    }
    let mbs = bps / (1024.0 * 1024.0);
    if mbs >= 1.0 {
        format!("{:.1} MB/s", mbs)
    } else {
        format!("{:.0} KB/s", (bps / 1024.0).max(1.0))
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
