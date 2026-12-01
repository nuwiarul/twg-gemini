use bevy_egui::egui;

use crate::{
    branding,
    net::updater::{AppUpdaterBridge, UpdateCommand, update_check_server_url},
    state::{AppScreen, AppState, AppUpdatePhase},
    ui::app_icon::draw_app_brand_icon,
};

pub fn draw_update_screen(
    viewport_ui: &mut egui::Ui,
    state: &mut AppState,
    updater: &AppUpdaterBridge,
) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(egui::Color32::from_rgb(10, 15, 24)))
        .show(viewport_ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("app_update_page_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        let top_pad = if branding::has_logos() {
                            (ui.available_height() * 0.11).max(24.0)
                        } else {
                            (ui.available_height() * 0.18).max(36.0)
                        };
                        ui.add_space(top_pad);

                        if branding::draw_brand_logos_centered(ui, 60.0, 20.0) {
                            ui.add_space(14.0);
                        }

                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(17, 24, 39))
                            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(51, 65, 85)))
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::same(28))
                            .show(ui, |ui| {
                                ui.set_max_width(450.0);
                                ui.set_min_width(370.0);

                                // Header
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                    draw_app_brand_icon(ui, 44.0);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            egui::RichText::new(
                                                branding::app_title().to_uppercase(),
                                            )
                                            .size(19.0)
                                            .strong()
                                            .color(egui::Color32::from_rgb(56, 189, 248)),
                                        );
                                        if let Some(org) = branding::org_name() {
                                            ui.label(
                                                egui::RichText::new(org)
                                                    .size(12.5)
                                                    .strong()
                                                    .color(egui::Color32::from_rgb(253, 224, 71)),
                                            );
                                            if let Some(sub) = branding::org_subtitle() {
                                                ui.label(
                                                    egui::RichText::new(sub)
                                                        .size(11.0)
                                                        .color(egui::Color32::from_rgb(
                                                            148, 163, 184,
                                                        )),
                                                );
                                            }
                                        }
                                    });
                                });

                                ui.add_space(18.0);
                                ui.separator();
                                ui.add_space(14.0);

                                let current_ver = branding::app_version();

                                match &state.app_update.phase {
                                    AppUpdatePhase::Checking => {
                                        ui.horizontal(|ui| {
                                            ui.spinner();
                                            ui.add_space(6.0);
                                            ui.label(
                                                egui::RichText::new(
                                                    "Memeriksa pembaruan aplikasi di Server Publik...",
                                                )
                                                .size(13.0)
                                                .strong()
                                                .color(egui::Color32::from_rgb(186, 230, 253)),
                                            );
                                        });
                                        ui.add_space(8.0);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Versi terpasang saat ini: v{current_ver}"
                                            ))
                                            .size(11.5)
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                        );
                                    }

                                    AppUpdatePhase::Downloading
                                    | AppUpdatePhase::Verifying
                                    | AppUpdatePhase::Installing
                                    | AppUpdatePhase::Restarting => {
                                        let target_ver = state
                                            .app_update
                                            .latest_info
                                            .as_ref()
                                            .map(|i| i.version.as_str())
                                            .unwrap_or("terbaru");

                                        ui.label(
                                            egui::RichText::new("PEMBARUAN APLIKASI TERSEDIA")
                                                .size(13.5)
                                                .strong()
                                                .color(egui::Color32::from_rgb(253, 224, 71)),
                                        );
                                        ui.add_space(4.0);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Versi saat ini: v{current_ver}   ->   Versi terbaru: v{target_ver}"
                                            ))
                                            .size(12.0)
                                            .color(egui::Color32::from_rgb(226, 232, 240)),
                                        );

                                        if let Some(info) = &state.app_update.latest_info
                                            && !info.notes.trim().is_empty()
                                        {
                                            ui.add_space(10.0);
                                            egui::Frame::new()
                                                .fill(egui::Color32::from_rgb(24, 33, 50))
                                                .stroke(egui::Stroke::new(
                                                    1.0,
                                                    egui::Color32::from_rgb(38, 52, 74),
                                                ))
                                                .corner_radius(6.0)
                                                .inner_margin(egui::Margin::same(10))
                                                .show(ui, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.label(
                                                        egui::RichText::new("Catatan Rilis:")
                                                            .size(11.0)
                                                            .strong()
                                                            .color(egui::Color32::from_rgb(
                                                                125, 211, 252,
                                                            )),
                                                    );
                                                    ui.add_space(3.0);
                                                    ui.label(
                                                        egui::RichText::new(info.notes.trim())
                                                            .size(11.0)
                                                            .color(egui::Color32::from_rgb(
                                                                203, 213, 225,
                                                            )),
                                                    );
                                                });
                                        }

                                        ui.add_space(14.0);
                                        let total = state.app_update.total_bytes;
                                        let dl = state.app_update.downloaded_bytes;
                                        let frac = match state.app_update.phase {
                                            AppUpdatePhase::Downloading => {
                                                if total > 0 {
                                                    (dl as f32 / total as f32).clamp(0.0, 1.0)
                                                } else {
                                                    0.0
                                                }
                                            }
                                            AppUpdatePhase::Verifying
                                            | AppUpdatePhase::Installing
                                            | AppUpdatePhase::Restarting => 1.0,
                                            _ => 0.0,
                                        };
                                        let status_label = match state.app_update.phase {
                                            AppUpdatePhase::Downloading => {
                                                if total > 0 {
                                                    format!(
                                                        "Mengunduh {:.1} / {:.1} MB ({:.0}%)",
                                                        dl as f64 / (1024.0 * 1024.0),
                                                        total as f64 / (1024.0 * 1024.0),
                                                        frac * 100.0
                                                    )
                                                } else {
                                                    format!(
                                                        "Mengunduh {:.1} MB...",
                                                        dl as f64 / (1024.0 * 1024.0)
                                                    )
                                                }
                                            }
                                            AppUpdatePhase::Verifying => {
                                                "Memverifikasi integritas SHA-256...".to_string()
                                            }
                                            AppUpdatePhase::Installing => {
                                                "Memasang pembaruan aplikasi...".to_string()
                                            }
                                            AppUpdatePhase::Restarting => {
                                                "Pembaruan selesai! Memulai ulang aplikasi..."
                                                    .to_string()
                                            }
                                            _ => String::new(),
                                        };

                                        let bar_w = ui.available_width().max(200.0);
                                        ui.add(
                                            egui::ProgressBar::new(frac)
                                                .desired_width(bar_w)
                                                .animate(matches!(
                                                    state.app_update.phase,
                                                    AppUpdatePhase::Downloading
                                                        | AppUpdatePhase::Verifying
                                                        | AppUpdatePhase::Installing
                                                ))
                                                .text(status_label),
                                        );

                                        ui.add_space(10.0);
                                        ui.label(
                                            egui::RichText::new(
                                                "Mohon tunggu hingga pembaruan selesai. Aplikasi akan otomatis dimulai ulang.",
                                            )
                                            .size(10.5)
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                        );
                                    }

                                    AppUpdatePhase::Failed { message } => {
                                        let err_text = message.clone();
                                        ui.label(
                                            egui::RichText::new("PEMBARUAN GAGAL / TIDAK TERSEDIA")
                                                .size(13.0)
                                                .strong()
                                                .color(egui::Color32::from_rgb(248, 113, 113)),
                                        );
                                        ui.add_space(8.0);
                                        egui::Frame::new()
                                            .fill(egui::Color32::from_rgba_unmultiplied(
                                                127, 29, 29, 45,
                                            ))
                                            .stroke(egui::Stroke::new(
                                                1.0,
                                                egui::Color32::from_rgba_unmultiplied(
                                                    248, 113, 113, 120,
                                                ),
                                            ))
                                            .corner_radius(6.0)
                                            .inner_margin(egui::Margin::same(10))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(
                                                    egui::RichText::new(&err_text)
                                                        .size(11.5)
                                                        .color(egui::Color32::from_rgb(
                                                            254, 202, 202,
                                                        )),
                                                );
                                            });

                                        ui.add_space(10.0);
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "Anda tetap diperbolehkan melanjutkan menggunakan versi saat ini (v{current_ver})."
                                            ))
                                            .size(11.0)
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                        );

                                        ui.add_space(14.0);
                                        let mut do_retry = false;
                                        let mut do_continue = false;
                                        let btn_w = ((ui.available_width() - 8.0) * 0.5).max(120.0);
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing.x = 8.0;
                                            if ui
                                                .add_sized(
                                                    [btn_w, 34.0],
                                                    egui::Button::new(
                                                        egui::RichText::new("Coba Lagi")
                                                            .strong()
                                                            .color(egui::Color32::WHITE),
                                                    )
                                                    .fill(egui::Color32::from_rgb(14, 116, 144)),
                                                )
                                                .clicked()
                                            {
                                                do_retry = true;
                                            }
                                            if ui
                                                .add_sized(
                                                    [btn_w, 34.0],
                                                    egui::Button::new(
                                                        egui::RichText::new("Lanjut ke Aplikasi")
                                                            .strong()
                                                            .color(egui::Color32::WHITE),
                                                    )
                                                    .fill(egui::Color32::from_rgb(51, 65, 85)),
                                                )
                                                .clicked()
                                            {
                                                do_continue = true;
                                            }
                                        });

                                        if do_retry {
                                            if let Some((srv_url, hide_url)) =
                                                update_check_server_url(&state.server_url)
                                            {
                                                state.app_update.phase = AppUpdatePhase::Checking;
                                                state.app_update.downloaded_bytes = 0;
                                                state.app_update.total_bytes = 0;
                                                updater.send(UpdateCommand::CheckAndInstall {
                                                    server_url: srv_url,
                                                    current_version: branding::app_version()
                                                        .to_string(),
                                                    brand_slug: branding::brand_slug().to_string(),
                                                    staging_dir: state
                                                        .app_update
                                                        .staging_dir
                                                        .clone(),
                                                    hide_url,
                                                });
                                            } else {
                                                state.screen = AppScreen::Login;
                                            }
                                        } else if do_continue {
                                            state.app_update.phase = AppUpdatePhase::Idle;
                                            state.screen = AppScreen::Login;
                                        }
                                    }

                                    AppUpdatePhase::Idle => {
                                        // Shouldn't stay here; advance immediately to Login
                                        state.screen = AppScreen::Login;
                                    }
                                }
                            });

                        ui.add_space(24.0);
                    });
                });
        });
}
