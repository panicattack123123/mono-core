//! Reusable Neutral Studio UI widgets shared across `mono` suite utilities,
//! including the built-in in-app auto-updater badge, modal dialog, and settings row.
//! Zero hardcoded palette colors: every widget reads active `ThemeTokens` from `ctx`.

use egui::{
    Align, Align2, Color32, FontFamily, FontId, Frame, Id, Layout, Margin, Order, Rect, RichText,
    Rounding, Sense, Stroke, Vec2,
};

use crate::theme::{active_tokens, ThemeTokens};
use crate::updater::{open_url, UpdateInfo, UpdatePhase, UpdaterHandle};

/// Standard Neutral Studio container (`surface`, `1px border`, `radius_card = 6px`).
pub fn mono_card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
    let t = active_tokens(ui.ctx());
    Frame::none()
        .fill(t.surface)
        .stroke(Stroke::new(1.0_f32, t.border))
        .rounding(Rounding::same(t.radius_card))
        .inner_margin(Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

/// Compact monospace tag / `<kbd>` chip (`radius_kbd = 4px`).
pub fn mini_tag(ui: &mut egui::Ui, text: &str) {
    let t = active_tokens(ui.ctx());
    Frame::none()
        .fill(t.elevated)
        .stroke(Stroke::new(1.0_f32, t.border))
        .rounding(Rounding::same(t.radius_kbd))
        .inner_margin(Margin::symmetric(5.0, 1.5))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(FontId::new(10.0, FontFamily::Monospace))
                    .color(t.muted),
            );
        });
}

/// Legacy top-bar update button (`↑ vX.Y.Z`) opening the GitHub Release URL directly.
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
    let t = active_tokens(ui.ctx());
    let btn = egui::Button::new(
        RichText::new(format!("↑ {}", info.latest_tag))
            .font(FontId::new(10.5, FontFamily::Monospace))
            .color(t.warn),
    )
    .fill(t.surface)
    .stroke(Stroke::new(1.0_f32, t.border_strong))
    .rounding(Rounding::same(t.radius_control))
    .min_size(Vec2::new(0.0, height));
    if ui.add(btn).on_hover_text(tooltip).clicked() {
        open_url(&info.release_url);
    }
}

/// Interactive pill for the in-app auto-updater.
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
    let t = active_tokens(ui.ctx());

    let (label, tip, emphasis) = match &snap.phase {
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
            (format!("↑ {}", info.latest_tag), tip, 1u8)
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
            (format!("↓ {}%", pct), tip, 0u8)
        }
        UpdatePhase::Verifying => {
            let tip = if is_ru {
                "Проверка целостности SHA-256…".into()
            } else {
                "Verifying SHA-256 integrity…".into()
            };
            ("SHA…".into(), tip, 0u8)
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
            (format!("↻ {}", tag), tip, 2u8)
        }
        UpdatePhase::Error(err) if snap.has_actionable_update() || snap.last_check_manual => {
            let tip = err.user_message(is_ru);
            ("!".into(), tip, 3u8)
        }
        _ => return,
    };

    let (fill, text_col, stroke_col) = match emphasis {
        2 => (t.accent, t.accent_fg, t.accent),
        1 => (t.elevated, t.warn, t.border_strong),
        3 => (t.elevated, t.danger, t.danger),
        _ => (t.surface, t.text, t.border_strong),
    };

    let btn = egui::Button::new(
        RichText::new(label)
            .font(FontId::new(10.5, FontFamily::Monospace))
            .color(text_col),
    )
    .fill(fill)
    .stroke(Stroke::new(1.0_f32, stroke_col))
    .rounding(Rounding::same(t.radius_control))
    .min_size(Vec2::new(0.0, height));

    if ui.add(btn).on_hover_text(tip).clicked() {
        updater.open_modal();
    }
}

/// Settings row for manual update checking ("Check for updates").
pub fn update_settings_row(ui: &mut egui::Ui, updater: &UpdaterHandle, is_ru: bool) {
    let snap = updater.snapshot();
    let t = active_tokens(ui.ctx());

    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new(if is_ru {
                    "Обновления приложения"
                } else {
                    "Application updates"
                })
                .size(12.5)
                .color(t.text),
            );

            let (sub, sub_col) = if snap.disabled_by_env {
                (
                    if is_ru {
                        "Отключено через MONO_UPDATER_DISABLE".into()
                    } else {
                        "Disabled via MONO_UPDATER_DISABLE".into()
                    },
                    t.muted,
                )
            } else {
                match &snap.phase {
                    UpdatePhase::Checking => (
                        if is_ru {
                            "Проверка обновлений…".into()
                        } else {
                            "Checking for updates…".into()
                        },
                        t.muted,
                    ),
                    UpdatePhase::UpToDate => (
                        if is_ru {
                            format!("Актуальная версия (v{})", updater.current_version())
                        } else {
                            format!("Up to date (v{})", updater.current_version())
                        },
                        t.ok,
                    ),
                    UpdatePhase::Available => {
                        let tag = snap
                            .info
                            .as_ref()
                            .map(|i| i.latest_tag.as_str())
                            .unwrap_or("");
                        (
                            if is_ru {
                                format!("Доступна {}", tag)
                            } else {
                                format!("Available {}", tag)
                            },
                            t.warn,
                        )
                    }
                    UpdatePhase::Downloading {
                        downloaded, total, ..
                    } => {
                        let pct = if *total > 0 {
                            ((*downloaded as f64 / *total as f64) * 100.0).clamp(0.0, 100.0) as u32
                        } else {
                            0
                        };
                        (
                            if is_ru {
                                format!("Загрузка: {}%", pct)
                            } else {
                                format!("Downloading: {}%", pct)
                            },
                            t.muted,
                        )
                    }
                    UpdatePhase::Verifying => (
                        if is_ru {
                            "Проверка SHA-256…".into()
                        } else {
                            "Verifying SHA-256…".into()
                        },
                        t.muted,
                    ),
                    UpdatePhase::ReadyToRestart { .. } => (
                        if is_ru {
                            "Готово к перезапуску".into()
                        } else {
                            "Ready to restart".into()
                        },
                        t.ok,
                    ),
                    UpdatePhase::Error(err) => (err.user_message(is_ru), t.danger),
                    _ => (format!("v{}", updater.current_version()), t.muted),
                }
            };

            ui.label(
                RichText::new(sub)
                    .font(FontId::new(10.5, FontFamily::Monospace))
                    .color(sub_col),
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
                        egui::Button::new(RichText::new(lbl).size(11.5).color(t.accent_fg))
                            .fill(t.accent)
                            .stroke(Stroke::NONE)
                            .rounding(Rounding::same(t.radius_control))
                            .min_size(Vec2::new(0.0, 26.0)),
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
                    "Проверить"
                } else {
                    "Check"
                };
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(RichText::new(lbl).size(11.5).color(t.text))
                            .fill(t.elevated)
                            .stroke(Stroke::new(1.0_f32, t.border))
                            .rounding(Rounding::same(t.radius_control))
                            .min_size(Vec2::new(0.0, 26.0)),
                    )
                    .clicked()
                {
                    updater.check_now();
                }
            }
        });
    });
}

/// Neutral Studio in-app update modal overlay (adapts to Dark/Light and compact popovers).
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

    let t = active_tokens(ctx);
    let mandatory = snap
        .info
        .as_ref()
        .map(|i| i.is_newer && i.mandatory)
        .unwrap_or(false);

    if matches!(
        snap.phase,
        UpdatePhase::Downloading { .. } | UpdatePhase::Verifying | UpdatePhase::Checking
    ) {
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
    }

    let screen = ctx.screen_rect();
    let backdrop_alpha = if t.is_dark { 150 } else { 75 };
    egui::Area::new(Id::new("mono_updater_backdrop"))
        .order(Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(
                rect,
                0.0,
                Color32::from_rgba_unmultiplied(0, 0, 0, backdrop_alpha),
            );
            if resp.clicked() && !mandatory {
                updater.close_modal();
            }
        });

    let mut restart_triggered = false;

    egui::Area::new(Id::new("mono_updater_modal"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            let modal_w = (screen.width() - 28.0).clamp(280.0, 420.0);
            Frame::none()
                .fill(t.surface)
                .stroke(Stroke::new(1.0_f32, t.border_strong))
                .rounding(Rounding::same(t.radius_window))
                .inner_margin(Margin::symmetric(16.0, 14.0))
                .show(ui, |ui| {
                    ui.set_width(modal_w);

                    // ── Header ──
                    ui.horizontal(|ui| {
                        let title = if mandatory {
                            if is_ru {
                                format!("Обязательное обновление {}", app_name)
                            } else {
                                format!("Required {} update", app_name)
                            }
                        } else if is_ru {
                            format!("Обновление {}", app_name)
                        } else {
                            format!("{} update", app_name)
                        };
                        ui.label(
                            RichText::new(title)
                                .font(FontId::new(13.5, FontFamily::Monospace))
                                .color(t.text),
                        );

                        if !mandatory {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let close_btn = egui::Button::new(
                                    RichText::new("×").size(15.0).color(t.muted),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .rounding(Rounding::same(t.radius_control))
                                .min_size(Vec2::splat(22.0));
                                if ui.add(close_btn).clicked() {
                                    updater.close_modal();
                                }
                            });
                        }
                    });

                    ui.add_space(10.0);

                    // ── Version metadata row ──
                    if let Some(ref info) = snap.info {
                        Frame::none()
                            .fill(t.elevated)
                            .stroke(Stroke::new(1.0_f32, t.border))
                            .rounding(Rounding::same(t.radius_card))
                            .inner_margin(Margin::symmetric(10.0, 7.0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("v{}", updater.current_version()))
                                            .font(FontId::new(11.5, FontFamily::Monospace))
                                            .color(t.muted),
                                    );
                                    ui.label(
                                        RichText::new("→")
                                            .font(FontId::new(11.5, FontFamily::Monospace))
                                            .color(t.muted),
                                    );
                                    ui.label(
                                        RichText::new(&info.latest_tag)
                                            .font(FontId::new(11.5, FontFamily::Monospace))
                                            .color(t.text),
                                    );

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if info.size > 0 {
                                            ui.label(
                                                RichText::new(format_bytes_mb(info.size))
                                                    .font(FontId::new(10.5, FontFamily::Monospace))
                                                    .color(t.muted),
                                            );
                                        }
                                        if let Some(ref date) = info.published_at {
                                            ui.label(
                                                RichText::new(date)
                                                    .font(FontId::new(10.0, FontFamily::Monospace))
                                                    .color(t.muted),
                                            );
                                        }
                                    });
                                });
                            });
                    }

                    // ── Body by Phase ──
                    ui.add_space(10.0);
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
                                    .size(12.0)
                                    .color(t.muted),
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
                                .size(12.0)
                                .color(t.muted),
                            );
                            ui.add_space(12.0);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if modal_secondary_btn(
                                    ui,
                                    &t,
                                    if is_ru { "Закрыть" } else { "Close" },
                                )
                                .clicked()
                                {
                                    updater.close_modal();
                                }
                            });
                        }
                        UpdatePhase::Available => {
                            if let Some(ref info) = snap.info {
                                render_changelog_box(ui, &t, &info.changelog, is_ru);
                                ui.add_space(12.0);

                                ui.horizontal(|ui| {
                                    if modal_primary_btn(
                                        ui,
                                        &t,
                                        if is_ru {
                                            "Обновить"
                                        } else {
                                            "Update now"
                                        },
                                    )
                                    .clicked()
                                    {
                                        updater.start_download();
                                    }

                                    if !mandatory
                                        && modal_secondary_btn(
                                            ui,
                                            &t,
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

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let link = egui::Button::new(
                                            RichText::new("GitHub ↗")
                                                .font(FontId::new(10.5, FontFamily::Monospace))
                                                .color(t.muted),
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
                                    .size(12.0)
                                    .color(t.text),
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
                                            .font(FontId::new(10.5, FontFamily::Monospace))
                                            .color(t.muted),
                                    );
                                });
                            });

                            ui.add_space(8.0);
                            draw_mono_progress_bar(ui, &t, frac);
                            ui.add_space(12.0);

                            ui.horizontal(|ui| {
                                if modal_secondary_btn(
                                    ui,
                                    &t,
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
                                            &t,
                                            if is_ru { "В фон" } else { "Background" },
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
                                        "Проверка SHA-256…"
                                    } else {
                                        "Verifying SHA-256…"
                                    })
                                    .size(12.0)
                                    .color(t.text),
                                );
                            });
                            ui.add_space(8.0);
                            draw_mono_progress_bar(ui, &t, 1.0);
                        }
                        UpdatePhase::ReadyToRestart {
                            needs_uac,
                            verified_sha256,
                            ..
                        } => {
                            let status = if *verified_sha256 {
                                if is_ru {
                                    "Файл скачан и прошёл проверку SHA-256. Настройки сохранятся."
                                } else {
                                    "Downloaded and verified (SHA-256). Settings will be preserved."
                                }
                            } else if is_ru {
                                "Файл скачан и готов к установке. Настройки сохранятся."
                            } else {
                                "Downloaded and ready to install. Settings will be preserved."
                            };
                            ui.label(RichText::new(status).size(12.0).color(t.muted));

                            if *needs_uac {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(if is_ru {
                                        "Потребуется подтверждение UAC."
                                    } else {
                                        "Administrator permission (UAC) will be requested."
                                    })
                                    .size(11.0)
                                    .color(t.warn),
                                );
                            }

                            ui.add_space(12.0);
                            ui.horizontal(|ui| {
                                if modal_primary_btn(
                                    ui,
                                    &t,
                                    if is_ru {
                                        "Перезапустить"
                                    } else {
                                        "Restart & Update"
                                    },
                                )
                                .clicked()
                                    && updater.apply_and_restart().is_ok()
                                {
                                    restart_triggered = true;
                                }

                                if !mandatory
                                    && modal_secondary_btn(
                                        ui,
                                        &t,
                                        if is_ru { "Позже" } else { "Later" },
                                    )
                                    .clicked()
                                {
                                    updater.close_modal();
                                }
                            });
                        }
                        UpdatePhase::Applying => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(
                                    RichText::new(if is_ru {
                                        "Устанавливаем и перезапускаем…"
                                    } else {
                                        "Applying and restarting…"
                                    })
                                    .size(12.0)
                                    .color(t.text),
                                );
                            });
                        }
                        UpdatePhase::Error(err) => {
                            Frame::none()
                                .fill(t.elevated)
                                .stroke(Stroke::new(1.0_f32, t.danger))
                                .rounding(Rounding::same(t.radius_card))
                                .inner_margin(Margin::symmetric(10.0, 8.0))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(err.user_message(is_ru))
                                            .size(12.0)
                                            .color(t.text),
                                    );
                                });

                            ui.add_space(12.0);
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
                                    &t,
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
                                    &t,
                                    if is_ru { "Вручную ↗" } else { "Manual ↗" },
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
        });

    if restart_triggered {
        on_restart_ready();
    }
}

fn render_changelog_box(ui: &mut egui::Ui, t: &ThemeTokens, changelog: &str, is_ru: bool) {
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
            .font(FontId::new(10.5, FontFamily::Monospace))
            .color(t.muted),
    );
    ui.add_space(4.0);

    Frame::none()
        .fill(t.bg)
        .stroke(Stroke::new(1.0_f32, t.border))
        .rounding(Rounding::same(t.radius_card))
        .inner_margin(Margin::symmetric(10.0, 8.0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical()
                .max_height(130.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.label(RichText::new(text).size(11.5).color(t.muted));
                });
        });
}

fn draw_mono_progress_bar(ui: &mut egui::Ui, t: &ThemeTokens, fraction: f32) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 5.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, Rounding::same(2.5), t.elevated);
    let fill_w =
        (rect.width() * fraction.clamp(0.0, 1.0)).max(if fraction > 0.0 { 4.0 } else { 0.0 });
    if fill_w > 0.0 {
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        ui.painter()
            .rect_filled(fill_rect, Rounding::same(2.5), t.accent);
    }
}

fn modal_primary_btn(ui: &mut egui::Ui, t: &ThemeTokens, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(t.accent_fg))
            .fill(t.accent)
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(t.radius_control))
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

fn modal_secondary_btn(ui: &mut egui::Ui, t: &ThemeTokens, label: &str) -> egui::Response {
    ui.add(
        egui::Button::new(RichText::new(label).size(11.5).color(t.text))
            .fill(t.elevated)
            .stroke(Stroke::new(1.0_f32, t.border_strong))
            .rounding(Rounding::same(t.radius_control))
            .min_size(Vec2::new(0.0, 28.0)),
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

/// Bottom-right anchored toast overlay reading active `ThemeTokens`.
pub fn toast_overlay(ctx: &egui::Context, id: &str, msg: &str) {
    let t = active_tokens(ctx);
    egui::Area::new(Id::new(id))
        .order(Order::Tooltip)
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-12.0, -38.0))
        .show(ctx, |ui| {
            Frame::none()
                .fill(t.accent)
                .rounding(Rounding::same(t.radius_control))
                .inner_margin(Margin::symmetric(10.0, 5.0))
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(msg)
                                .font(FontId::new(11.0, FontFamily::Proportional))
                                .color(t.accent_fg),
                        )
                        .wrap_mode(egui::TextWrapMode::Extend),
                    );
                });
        });
}
