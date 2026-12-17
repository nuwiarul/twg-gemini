use bevy_egui::egui;
use twg_shared::{
    group_anim::{GroupAnimMode, SequenceTriggerMode, is_group_anim, parse_group_anim_config},
    particle_anim::{
        ParticleAnimKind, is_particle_anim, parse_particle_anim_config, particle_anim_position,
    },
    pointer_anim::{is_pointer_arrow_anim, parse_pointer_arrow_config},
    route_formation::{
        RouteFormationKind, anim_bound_marker_ids, anim_is_playable, is_multi_route_anim,
        parse_multi_route_config,
    },
    shoot_anim::{
        ShootAnimKind, parse_apar_spray_config, parse_bullet_shoot_config,
        parse_stone_throw_config, parse_tear_gas_config, parse_water_cannon_config,
        shoot_anim_is_continuous, shoot_anim_kind,
    },
    spawn_hide_anim::{SpawnHideAction, is_spawn_hide_anim, parse_spawn_hide_config},
    traffic_anim::{
        TrafficLightColor, is_traffic_anim, is_traffic_flow_or_signal, is_traffic_signal_anim,
        parse_traffic_anim_config,
    },
    traffic_diversion::{is_traffic_diversion_anim, parse_traffic_diversion_config},
    traffic_queue::{
        QueueManualAction, is_traffic_gridlock_anim, is_traffic_manual_anim,
        is_traffic_queue_anim, parse_traffic_queue_config,
    },
    traffic_staging::{StagingLiveAction, is_traffic_staging_anim, parse_traffic_staging_config},
    traffic_gate::{
        GateLiveAction, GateTrafficCondition, PortConnectorMode, is_traffic_gate_anim,
        parse_traffic_gate_config,
    },
    traffic_boarding::{
        BoardingLiveAction, BoardingTargetMode, is_traffic_boarding_anim,
        parse_traffic_boarding_config,
    },
    traffic_link::{TrafficLinkMode, is_traffic_link_anim, parse_traffic_link_config},
    traffic_port::{
        PortAlertStatus, PortLiveAction, is_traffic_port_anim, parse_traffic_port_config,
    },
    traffic_corridor::{
        CorridorFlowMode, CorridorLiveAction, is_traffic_corridor_anim,
        parse_traffic_corridor_config,
    },
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    net::{
        client::ApiClientBridge,
        ws_client::{WsClientBridge, WsOutCommand},
    },
    scene::{anim_primary_focus_lnglat, play_rts::PlayRtsState, playback::route_total_length_m},
    state::{
        AnimCategory, AnimRunStatus, AppScreen, AppState, PlayPanelTab, PlaySessionMode,
        PlaybackState,
    },
    ui::{
        nav_bar::{open_tactical_skenario, trigger_load_tactical_operasis},
        spinner::{SpinnerConfig, numeric_spinner_f32_w},
        topbar::{
            broadcast_tactical_anim_cmd, broadcast_tactical_boarding_action_cmd,
            broadcast_tactical_corridor_action_cmd, broadcast_tactical_diversion_toggle_cmd, broadcast_tactical_gate_action_cmd,
            broadcast_tactical_port_action_cmd, broadcast_tactical_queue_clear_cmd,
            broadcast_tactical_queue_manual_cmd,
            broadcast_tactical_staging_action_cmd, broadcast_tactical_water_sink_cmd,
        },
    },
};
use twg_shared::ws::{TacticalCommand, WsClientMode};

/// Dedicated Animation Control Panel shown during `Play Skenario` mode while Editor panels
/// (Layers, 3D Catalog, Basic Mesh, Inspector) are temporarily hidden.
#[allow(clippy::too_many_arguments)]
pub fn draw_play_animation_panel(
    viewport_ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    playback: &mut PlaybackState,
    play_rts: &mut PlayRtsState,
    recorder: &mut crate::scene::video_recorder::VideoRecorderState,
    api: &ApiClientBridge,
    ws: &WsClientBridge,
) -> f32 {
    let is_tactical_live = state.is_tactical_live();
    let can_big_screen = is_tactical_live && state.can_control_active_big_screen();

    if state.play_panel_collapsed {
        let (w, expand) = super::draw_collapsed_side_rail(
            viewport_ui,
            "play_animation_panel_collapsed",
            true,
            if is_tactical_live { "TACT" } else { "PLAY" },
            "Buka Panel Tactical / Animasi",
            if is_tactical_live {
                egui::Color32::from_rgb(5, 150, 105)
            } else {
                egui::Color32::from_rgb(14, 116, 144)
            },
        );
        if expand {
            state.play_panel_collapsed = false;
        }
        return w;
    }

    let compact = viewport_ui.ctx().viewport_rect().width() < 1180.0;
    egui::Panel::left("play_animation_panel")
        .resizable(true)
        .default_size(if compact { 285.0 } else { 336.0 })
        .min_size(if compact { 245.0 } else { 280.0 })
        .max_size(if compact { 380.0 } else { 460.0 })
        .frame(
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(13, 21, 32))
                .stroke(egui::Stroke::new(
                    1.0,
                    if is_tactical_live {
                        egui::Color32::from_rgb(16, 185, 129)
                    } else {
                        egui::Color32::from_rgb(56, 189, 248)
                    },
                ))
                .inner_margin(egui::Margin::same(10)),
        )
        .show(viewport_ui, |ui| {
            super::audio_anim::draw_output_toggle(ui, state);
            // Header
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(if is_tactical_live {
                        "Tactical Play"
                    } else {
                        "Panel Animasi"
                    })
                    .size(14.5)
                    .strong()
                    .color(egui::Color32::WHITE),
                );
                egui::Frame::new()
                    .fill(if is_tactical_live {
                        egui::Color32::from_rgb(6, 78, 59)
                    } else {
                        egui::Color32::from_rgb(12, 74, 110)
                    })
                    .stroke(egui::Stroke::new(
                        1.0,
                        if is_tactical_live {
                            egui::Color32::from_rgb(16, 185, 129)
                        } else {
                            egui::Color32::from_rgb(56, 189, 248)
                        },
                    ))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(if is_tactical_live {
                                "TACTICAL LIVE"
                            } else {
                                "PREVIEW LOKAL"
                            })
                            .size(9.5)
                            .strong()
                            .color(if is_tactical_live {
                                egui::Color32::from_rgb(167, 243, 208)
                            } else {
                                egui::Color32::from_rgb(186, 230, 253)
                            }),
                        );
                    });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if super::draw_panel_collapse_button(
                        ui,
                        true,
                        "Minimize Panel Tactical agar peta lebih luas",
                    ) {
                        state.play_panel_collapsed = true;
                    }
                    let exit_btn = egui::Button::new(
                        egui::RichText::new("Keluar")
                            .size(11.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(185, 28, 28));
                    if ui
                        .add(exit_btn)
                        .on_hover_text(if is_tactical_live {
                            "Keluar dari Tactical Live dan kembali ke Halaman Tactical"
                        } else {
                            "Keluar dari Preview Play Skenario dan kembali ke Plot Editor"
                        })
                        .clicked()
                    {
                        playback.stop_play_test();
                        play_rts.reset_all();
                        if is_tactical_live {
                            state.play_session_mode = PlaySessionMode::LocalPreview;
                            state.screen = AppScreen::Tactical;
                            ws.send(WsOutCommand::Subscribe {
                                skenario_id: None,
                                client_mode: WsClientMode::Idle,
                            });
                            trigger_load_tactical_operasis(state, api);
                            state.status_banner = Some("Kembali ke Halaman Tactical".into());
                        } else {
                            state.status_banner = Some("Kembali ke Mode Editor".into());
                        }
                    }
                });
            });

            ui.add_space(4.0);
            if super::video_recorder_ui::VIDEO_RECORDER_UI_ENABLED {
                super::video_recorder_ui::draw_play_panel_recorder_card(ui, recorder);
                ui.add_space(4.0);
            }
            if is_tactical_live {
                let live_info = if can_big_screen {
                    "Mode Live: Animasi, RTS, Gizmo, Kamera & Load/Reload sinkron ke Layar Besar."
                } else {
                    "Mode Live: Animasi, RTS & Gizmo sinkron ke peserta lain & Layar Besar (kamera hanya lokal)."
                };
                ui.label(
                    egui::RichText::new(live_info)
                        .size(10.5)
                        .color(if can_big_screen {
                            egui::Color32::from_rgb(254, 240, 138)
                        } else {
                            egui::Color32::from_rgb(148, 163, 184)
                        }),
                );

                // Two-tab switcher in Tactical Live: [Animasi] | [Skenario]
                ui.add_space(6.0);
                ui.columns(2, |cols| {
                    let anim_active = state.tactical_page.play_panel_tab == PlayPanelTab::Animasi;
                    let sk_active = state.tactical_page.play_panel_tab == PlayPanelTab::Skenario;
                    let visible_anim_count = state
                        .anims
                        .iter()
                        .filter(|a| state.can_play_anim(a))
                        .count();
                    if cols[0]
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!("Animasi ({visible_anim_count})"))
                                    .size(11.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if anim_active {
                                egui::Color32::from_rgb(14, 116, 144)
                            } else {
                                egui::Color32::from_rgb(20, 29, 44)
                            })
                            .min_size(egui::vec2(cols[0].available_width(), 26.0)),
                        )
                        .clicked()
                    {
                        state.tactical_page.play_panel_tab = PlayPanelTab::Animasi;
                    }
                    if cols[1]
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "Skenario ({})",
                                    state.tactical_page.active_operasi_skenarios.len()
                                ))
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                            )
                            .fill(if sk_active {
                                egui::Color32::from_rgb(14, 116, 144)
                            } else {
                                egui::Color32::from_rgb(20, 29, 44)
                            })
                            .min_size(egui::vec2(cols[1].available_width(), 26.0)),
                        )
                        .clicked()
                    {
                        state.tactical_page.play_panel_tab = PlayPanelTab::Skenario;
                    }
                });
            } else {
                state.tactical_page.play_panel_tab = PlayPanelTab::Animasi;
                ui.label(
                    egui::RichText::new(
                        "Preview Lokal Plot Editor — tidak mempengaruhi aplikasi lain atau Layar Besar.",
                    )
                    .size(10.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
                );
            }
            ui.add_space(6.0);

            // Tab 2 (Tactical Live only): Skenario switcher & Reload Skenario
            if is_tactical_live && state.tactical_page.play_panel_tab == PlayPanelTab::Skenario {
                draw_tactical_skenario_tab(ui, state, playback, play_rts, api, ws);
                return;
            }

            // Master toolbar (Play Semua / Stop Semua / Speed Multiplier)
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(18, 28, 44))
                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(38, 52, 74)))
                .corner_radius(6.0)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let allowed_anims: Vec<twg_shared::models::Anim> = state
                            .anims
                            .iter()
                            .filter(|a| state.can_play_anim(a))
                            .cloned()
                            .collect();
                        let has_playable = allowed_anims
                            .iter()
                            .any(|a| anim_is_playable(a, &state.markers));
                        let play_all_btn = egui::Button::new(
                            egui::RichText::new("Play Semua")
                                .size(11.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(5, 150, 105))
                        .min_size(egui::vec2(88.0, 24.0));
                        if ui.add_enabled(has_playable, play_all_btn).clicked() {
                            playback.play_all_routes(&allowed_anims);
                            if state.is_standard_user() {
                                for a in &allowed_anims {
                                    if anim_is_playable(a, &state.markers) {
                                        broadcast_tactical_anim_cmd(
                                            state,
                                            ws,
                                            "play_anim",
                                            Some(a.id),
                                            true,
                                            playback.speed_multiplier,
                                        );
                                    }
                                }
                            } else {
                                broadcast_tactical_anim_cmd(
                                    state,
                                    ws,
                                    "play_all_anim",
                                    None,
                                    true,
                                    playback.speed_multiplier,
                                );
                            }
                        }

                        let stop_all_btn = egui::Button::new(
                            egui::RichText::new("Stop Semua")
                                .size(11.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(153, 27, 27))
                        .min_size(egui::vec2(84.0, 24.0));
                        if ui.add_enabled(has_playable, stop_all_btn).clicked() {
                            playback.stop_all_routes(&allowed_anims);
                            if state.is_standard_user() {
                                for a in &allowed_anims {
                                    broadcast_tactical_anim_cmd(
                                        state,
                                        ws,
                                        "stop_anim",
                                        Some(a.id),
                                        true,
                                        playback.speed_multiplier,
                                    );
                                }
                            } else {
                                broadcast_tactical_anim_cmd(
                                    state,
                                    ws,
                                    "stop_all_anim",
                                    None,
                                    true,
                                    playback.speed_multiplier,
                                );
                            }
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let prev_speed = playback.speed_multiplier;
                            numeric_spinner_f32_w(
                                ui,
                                "play_panel_speed_mult",
                                &mut playback.speed_multiplier,
                                78.0,
                                SpinnerConfig {
                                    min: 0.25,
                                    max: 4.0,
                                    step: 0.25,
                                    drag_speed: 0.05,
                                    decimals: 2,
                                    suffix: "x",
                                    wrap_around: false,
                                },
                            );
                            if (playback.speed_multiplier - prev_speed).abs() > 1e-4 {
                                broadcast_tactical_anim_cmd(
                                    state,
                                    ws,
                                    "set_speed",
                                    None,
                                    false,
                                    playback.speed_multiplier,
                                );
                            }
                        });
                    });

                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        let has_moves = play_rts.has_runtime_changes();
                        let reset_pos_btn = egui::Button::new(
                            egui::RichText::new("Reset Posisi")
                                .size(10.5)
                                .strong()
                                .color(if has_moves {
                                    egui::Color32::WHITE
                                } else {
                                    egui::Color32::from_rgb(100, 116, 139)
                                }),
                        )
                        .fill(if has_moves {
                            egui::Color32::from_rgb(180, 83, 9)
                        } else {
                            egui::Color32::from_rgb(24, 34, 52)
                        })
                        .min_size(egui::vec2(88.0, 22.0));
                        if ui
                            .add_enabled(has_moves, reset_pos_btn)
                            .on_hover_text(
                                "Kembalikan semua unit RTS & peralatan (Gizmo Move) ke posisi awal Plot Editor",
                            )
                            .clicked()
                        {
                            play_rts.reset_positions();
                            if state.is_tactical_live()
                                && !state.offline_preview
                                && let Some(sk) = &state.active_skenario
                            {
                                ws.send(WsOutCommand::SendCommand(TacticalCommand {
                                    operasi_id: sk.operasi_id,
                                    skenario_id: sk.id,
                                    marker_id: None,
                                    command: "reset_positions".to_string(),
                                    payload: serde_json::json!({}),
                                    save_history: false,
                                }));
                            }
                            state.status_banner = Some(
                                "Posisi unit & peralatan dikembalikan ke posisi awal Editor.".into(),
                            );
                        }

                        if !play_rts.selected_unit_ids.is_empty() {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} unit dipilih",
                                    play_rts.selected_unit_ids.len()
                                ))
                                .size(10.5)
                                .strong()
                                .color(egui::Color32::from_rgb(52, 211, 153)),
                            );
                        } else if play_rts.selected_gizmo_marker_id.is_some() {
                            ui.label(
                                egui::RichText::new("Gizmo Move")
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::from_rgb(253, 224, 71)),
                            );
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.checkbox(&mut state.trackpad_mode, "Trackpad")
                                .on_hover_text(
                                    "Mode Trackpad (MacBook / Laptop):\n\
                                     • Scroll 2 jari = Pan peta 360°\n\
                                     • Pinch 2 jari / Ctrl+Scroll = Zoom\n\
                                     • Alt/Option + Drag Kiri (atau Scroll 2 jari) = Orbit / Pitch\n\
                                     • Tap 2 jari = Klik Kanan (Gerak Formasi)\n\
                                     • Space + Drag Kiri = Pan alternatif",
                                );
                        });
                    });
                });

            ui.add_space(6.0);

            // Search bar + Reset pencarian button
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let reset_w = 50.0;
                ui.add(
                    egui::TextEdit::singleline(&mut playback.play_panel_search)
                        .hint_text("Cari animasi / unit...")
                        .desired_width((ui.available_width() - reset_w - 4.0).max(100.0)),
                );
                let has_search = !playback.play_panel_search.is_empty();
                let reset_btn = egui::Button::new(
                    egui::RichText::new("Reset")
                        .size(10.5)
                        .color(if has_search {
                            egui::Color32::WHITE
                        } else {
                            egui::Color32::from_rgb(100, 116, 139)
                        }),
                )
                .fill(if has_search {
                    egui::Color32::from_rgb(51, 65, 85)
                } else {
                    egui::Color32::from_rgb(20, 29, 44)
                })
                .min_size(egui::vec2(reset_w, 22.0));
                if ui
                    .add_enabled(has_search, reset_btn)
                    .on_hover_text("Reset pencarian (hapus kata kunci)")
                    .clicked()
                {
                    playback.play_panel_search.clear();
                }
            });

            ui.add_space(5.0);

            // Category Filter Tabs (scalable: Semua | Rute | Shoot | Particle | Spawn & Hide | Lainnya)
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                draw_cat_pill(
                    ui,
                    "Semua",
                    playback.play_panel_category.is_none(),
                    &mut playback.play_panel_category,
                    None,
                );
                for &cat in AnimCategory::ALL {
                    draw_cat_pill(
                        ui,
                        cat.label(),
                        playback.play_panel_category == Some(cat),
                        &mut playback.play_panel_category,
                        Some(cat),
                    );
                }
            });

            let mut fly_to: Option<(f64, f64)> = None;
            let mut action_play: Option<Uuid> = None;
            let mut action_pause: Option<Uuid> = None;
            let mut action_resume: Option<Uuid> = None;
            let mut action_stop: Option<Uuid> = None;
            let mut action_queue_clear: Option<Uuid> = None;
            let mut action_queue_manual: Option<(Uuid, QueueManualAction)> = None;
            let mut action_diversion_toggle: Option<(Uuid, bool)> = None;
            let mut action_corridor_live: Option<(Uuid, CorridorLiveAction)> = None;
            let mut action_staging_live: Option<(Uuid, StagingLiveAction)> = None;
            let mut action_gate_live: Option<(Uuid, GateLiveAction)> = None;
            let mut action_boarding_live: Option<(Uuid, BoardingLiveAction)> = None;
            let mut action_port_live: Option<(Uuid, PortLiveAction)> = None;

            let selected_cat = playback.play_panel_category;
            let search_query = playback.play_panel_search.trim().to_lowercase();
            let mut sorted_all: Vec<twg_shared::models::Anim> = state
                .anims
                .iter()
                .filter(|a| state.can_play_anim(a))
                .cloned()
                .collect();
            sorted_all.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.created_at.cmp(&b.created_at))
                    .then_with(|| a.id.cmp(&b.id))
            });
            let mut cat_total = 0usize;
            let filtered_anims: Vec<(usize, twg_shared::models::Anim)> = sorted_all
                .into_iter()
                .enumerate()
                .filter(|(_, a)| {
                    if !selected_cat
                        .is_none_or(|cat| AnimCategory::from_anim_type(&a.anim_type) == cat)
                    {
                        return false;
                    }
                    cat_total += 1;
                    anim_matches_play_search(a, &state.anims, &state.markers, &search_query)
                })
                .collect();

            if !search_query.is_empty() {
                ui.add_space(3.0);
                ui.label(
                    egui::RichText::new(format!(
                        "Hasil pencarian: {} dari {} animasi",
                        filtered_anims.len(),
                        cat_total
                    ))
                    .size(10.0)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
                );
            }

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .id_salt("play_panel_anims_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if let Some(cat) = selected_cat
                        && !matches!(
                            cat,
                            AnimCategory::Route
                                | AnimCategory::Shoot
                                | AnimCategory::Particle
                                | AnimCategory::SpawnHide
                                | AnimCategory::Group
                                | AnimCategory::Other
                                | AnimCategory::Audio
                                | AnimCategory::Camera
                                | AnimCategory::Environment
                        )
                    {
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(20, 29, 44))
                            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(44, 58, 82)))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.label(
                                    egui::RichText::new(format!("Kategori '{}' — Segera Hadir", cat.label()))
                                        .size(12.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(253, 230, 138)),
                                );
                                ui.add_space(4.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Kategori animasi ini disiapkan untuk tahap pengembangan berikutnya.",
                                    )
                                    .size(11.0)
                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                                );
                            });
                        return;
                    }

                    if filtered_anims.is_empty() {
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(20, 29, 44))
                            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(44, 58, 82)))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::same(12))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if !search_query.is_empty() {
                                    ui.label(
                                        egui::RichText::new("Tidak ada animasi yang cocok.")
                                            .size(12.0)
                                            .strong()
                                            .color(egui::Color32::from_rgb(226, 232, 240)),
                                    );
                                    ui.add_space(4.0);
                                    let cat_suffix = selected_cat
                                        .map(|c| format!(" pada kategori '{}'", c.label()))
                                        .unwrap_or_default();
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Kata kunci \"{}\" tidak ditemukan{cat_suffix}.",
                                            playback.play_panel_search.trim(),
                                        ))
                                        .size(11.0)
                                        .color(egui::Color32::from_rgb(148, 163, 184)),
                                    );
                                    ui.add_space(8.0);
                                    ui.horizontal(|ui| {
                                        let clear_btn = egui::Button::new(
                                            egui::RichText::new("Reset Pencarian")
                                                .size(10.5)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        )
                                        .fill(egui::Color32::from_rgb(14, 116, 144));
                                        if ui.add(clear_btn).clicked() {
                                            playback.play_panel_search.clear();
                                        }
                                        if selected_cat.is_some()
                                            && ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new("Semua Kategori")
                                                            .size(10.5)
                                                            .color(egui::Color32::from_rgb(
                                                                203, 213, 225,
                                                            )),
                                                    )
                                                    .fill(egui::Color32::from_rgb(30, 41, 59)),
                                                )
                                                .clicked()
                                        {
                                            playback.play_panel_category = None;
                                        }
                                    });
                                } else {
                                    let empty_title = if let Some(cat) = selected_cat {
                                        format!("Belum ada animasi di kategori '{}'.", cat.label())
                                    } else {
                                        "Belum ada animasi di skenario ini.".to_string()
                                    };
                                    ui.label(
                                        egui::RichText::new(empty_title)
                                            .size(12.0)
                                            .strong()
                                            .color(egui::Color32::from_rgb(226, 232, 240)),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        egui::RichText::new(
                                            "Klik 'Keluar' lalu buka tab 'Animasi' untuk membuat animasi baru.",
                                        )
                                        .size(11.0)
                                        .color(egui::Color32::from_rgb(148, 163, 184)),
                                    );
                                }
                            });
                        return;
                    }

                    for (global_idx, anim) in &filtered_anims {
                        if twg_shared::audio_anim::is_audio_anim(anim) {
                            use super::audio_anim::AudioAction;
                            match super::audio_anim::draw_play_card(ui, state, playback, anim, *global_idx) {
                                Some(AudioAction::Play) => action_play = Some(anim.id),
                                Some(AudioAction::Pause) => action_pause = Some(anim.id),
                                Some(AudioAction::Resume) => action_resume = Some(anim.id),
                                Some(AudioAction::Stop) => action_stop = Some(anim.id),
                                None => {}
                            }
                            continue;
                        }
                        if twg_shared::billboard_anim::is_billboard_anim(anim) {
                            use super::billboard_anim::BillboardPlayAction;
                            match super::billboard_anim::draw_play_card(
                                ui,
                                state,
                                playback,
                                anim,
                                *global_idx,
                                true,
                            ) {
                                Some(BillboardPlayAction::Play) => action_play = Some(anim.id),
                                Some(BillboardPlayAction::Pause) => action_pause = Some(anim.id),
                                Some(BillboardPlayAction::Resume) => action_resume = Some(anim.id),
                                Some(BillboardPlayAction::Stop) => action_stop = Some(anim.id),
                                Some(BillboardPlayAction::Focus) => {
                                    if let Some((lng, lat)) = anim_primary_focus_lnglat(
                                        anim,
                                        &state.anims,
                                        &state.markers,
                                    ) {
                                        fly_to = Some((lng, lat));
                                    }
                                }
                                None => {}
                            }
                            continue;
                        }
                        if twg_shared::camera_anim::is_camera_anim(anim) {
                            use super::camera_anim::CameraPlayAction;
                            match super::camera_anim::draw_play_card(
                                ui,
                                state,
                                playback,
                                anim,
                                *global_idx,
                                true,
                            ) {
                                Some(CameraPlayAction::Play) => action_play = Some(anim.id),
                                Some(CameraPlayAction::Pause) => action_pause = Some(anim.id),
                                Some(CameraPlayAction::Resume) => action_resume = Some(anim.id),
                                Some(CameraPlayAction::Stop) => action_stop = Some(anim.id),
                                Some(CameraPlayAction::Focus) => {
                                    if let Some((lng, lat)) = anim_primary_focus_lnglat(
                                        anim,
                                        &state.anims,
                                        &state.markers,
                                    ) {
                                        fly_to = Some((lng, lat));
                                    }
                                }
                                None => {}
                            }
                            continue;
                        }
                        if twg_shared::tactical_arrow_anim::is_tactical_arrow_anim(anim) {
                            use super::tactical_arrow_anim::TacticalArrowPlayAction;
                            match super::tactical_arrow_anim::draw_play_card(
                                ui,
                                playback,
                                anim,
                                *global_idx,
                            ) {
                                Some(TacticalArrowPlayAction::Play) => action_play = Some(anim.id),
                                Some(TacticalArrowPlayAction::Pause) => action_pause = Some(anim.id),
                                Some(TacticalArrowPlayAction::Resume) => {
                                    action_resume = Some(anim.id)
                                }
                                Some(TacticalArrowPlayAction::Stop) => action_stop = Some(anim.id),
                                Some(TacticalArrowPlayAction::Focus) => {
                                    if let Some((lng, lat)) = anim_primary_focus_lnglat(
                                        anim,
                                        &state.anims,
                                        &state.markers,
                                    ) {
                                        fly_to = Some((lng, lat));
                                    }
                                }
                                None => {}
                            }
                            continue;
                        }
                        if twg_shared::hud_banner_anim::is_hud_banner_anim(anim) {
                            use super::hud_banner_anim::HudBannerPlayAction;
                            match super::hud_banner_anim::draw_play_card(
                                ui,
                                playback,
                                anim,
                                *global_idx,
                            ) {
                                Some(HudBannerPlayAction::Play) => action_play = Some(anim.id),
                                Some(HudBannerPlayAction::Pause) => action_pause = Some(anim.id),
                                Some(HudBannerPlayAction::Resume) => action_resume = Some(anim.id),
                                Some(HudBannerPlayAction::Stop) => action_stop = Some(anim.id),
                                None => {}
                            }
                            continue;
                        }
                        if twg_shared::dialog_anim::is_dialog_anim(anim) {
                            use super::dialog_anim::DialogPlayAction;
                            match super::dialog_anim::draw_play_card(
                                ui,
                                state,
                                playback,
                                anim,
                                *global_idx,
                                true,
                            ) {
                                Some(DialogPlayAction::Play) => action_play = Some(anim.id),
                                Some(DialogPlayAction::Pause) => action_pause = Some(anim.id),
                                Some(DialogPlayAction::Resume) => action_resume = Some(anim.id),
                                Some(DialogPlayAction::Stop) => action_stop = Some(anim.id),
                                Some(DialogPlayAction::Focus) => {
                                    if let Some((lng, lat)) = anim_primary_focus_lnglat(
                                        anim,
                                        &state.anims,
                                        &state.markers,
                                    ) {
                                        fly_to = Some((lng, lat));
                                    }
                                }
                                None => {}
                            }
                            continue;
                        }
                        if twg_shared::model_action_anim::is_model_action_anim(anim) {
                            use super::model_action_anim::ModelActionPlayAction;
                            match super::model_action_anim::draw_play_card(
                                ui,
                                state,
                                playback,
                                anim,
                                *global_idx,
                                true,
                            ) {
                                Some(ModelActionPlayAction::Play) => action_play = Some(anim.id),
                                Some(ModelActionPlayAction::Pause) => action_pause = Some(anim.id),
                                Some(ModelActionPlayAction::Resume) => {
                                    action_resume = Some(anim.id)
                                }
                                Some(ModelActionPlayAction::Stop) => action_stop = Some(anim.id),
                                Some(ModelActionPlayAction::Focus) => {
                                    if let Some((lng, lat)) = anim_primary_focus_lnglat(
                                        anim,
                                        &state.anims,
                                        &state.markers,
                                    ) {
                                        fly_to = Some((lng, lat));
                                    }
                                }
                                None => {}
                            }
                            continue;
                        }
                        if twg_shared::environment_anim::is_environment_anim(anim) {
                            use super::environment_anim::EnvPlayAction;
                            match super::environment_anim::draw_play_card(
                                ui,
                                state,
                                playback,
                                anim,
                                *global_idx,
                                true,
                            ) {
                                Some(EnvPlayAction::Play) => action_play = Some(anim.id),
                                Some(EnvPlayAction::Pause) => action_pause = Some(anim.id),
                                Some(EnvPlayAction::Resume) => action_resume = Some(anim.id),
                                Some(EnvPlayAction::Stop) => action_stop = Some(anim.id),
                                Some(EnvPlayAction::Focus) => {
                                    if let Some((lng, lat)) = anim_primary_focus_lnglat(
                                        anim,
                                        &state.anims,
                                        &state.markers,
                                    ) {
                                        fly_to = Some((lng, lat));
                                    }
                                }
                                Some(EnvPlayAction::WaterSinkPlay(mid)) => {
                                    playback.trigger_water_sink(anim.id, mid);
                                    broadcast_tactical_water_sink_cmd(
                                        state,
                                        ws,
                                        "water_sink_play",
                                        anim.id,
                                        mid,
                                    );
                                }
                                Some(EnvPlayAction::WaterSinkReset(mid)) => {
                                    playback.reset_water_sink(anim.id, mid);
                                    broadcast_tactical_water_sink_cmd(
                                        state,
                                        ws,
                                        "water_sink_reset",
                                        anim.id,
                                        mid,
                                    );
                                }
                                None => {}
                            }
                            continue;
                        }
                        let shoot_kind = shoot_anim_kind(anim);
                        let is_shoot = shoot_kind.is_some();
                        let is_particle = is_particle_anim(anim);
                        let is_traffic = is_traffic_anim(anim);
                        let is_traffic_signal = is_traffic_signal_anim(anim);
                        let is_traffic_gridlock = is_traffic_gridlock_anim(anim);
                        let is_traffic_manual = is_traffic_manual_anim(anim);
                        let is_traffic_queue = is_traffic_queue_anim(anim);
                        let is_traffic_diversion = is_traffic_diversion_anim(anim);
                        let is_traffic_staging = is_traffic_staging_anim(anim);
                        let is_traffic_gate = is_traffic_gate_anim(anim);
                        let is_traffic_boarding = is_traffic_boarding_anim(anim);
                        let is_traffic_link = is_traffic_link_anim(anim);
                        let is_traffic_port = is_traffic_port_anim(anim);
                        let is_traffic_corridor = is_traffic_corridor_anim(anim);
                        let is_pointer = is_pointer_arrow_anim(anim);
                        let is_spawn_hide = is_spawn_hide_anim(anim);
                        let is_group = is_group_anim(anim);
                        let is_multi = is_multi_route_anim(anim);
                        let shoot_continuous = if is_shoot {
                            shoot_anim_is_continuous(anim)
                        } else {
                            false
                        };
                        let tr_cfg = if is_traffic || is_traffic_signal {
                            Some(parse_traffic_anim_config(anim))
                        } else {
                            None
                        };
                        let ts_live = if is_traffic_signal {
                            state.traffic_signal_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let tq_cfg = if is_traffic_queue {
                            Some(parse_traffic_queue_config(anim))
                        } else {
                            None
                        };
                        let tq_live = if is_traffic_queue {
                            state.traffic_queue_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let td_cfg = if is_traffic_diversion {
                            Some(parse_traffic_diversion_config(anim))
                        } else {
                            None
                        };
                        let td_live = if is_traffic_diversion {
                            state.traffic_diversion_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let tc_cfg = if is_traffic_corridor {
                            Some(parse_traffic_corridor_config(anim))
                        } else {
                            None
                        };
                        let tc_live = if is_traffic_corridor {
                            state.traffic_corridor_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let tst_cfg = if is_traffic_staging {
                            Some(parse_traffic_staging_config(anim))
                        } else {
                            None
                        };
                        let tst_live = if is_traffic_staging {
                            state.traffic_staging_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let tg_cfg = if is_traffic_gate {
                            Some(parse_traffic_gate_config(anim))
                        } else {
                            None
                        };
                        let tg_live = if is_traffic_gate {
                            state.traffic_gate_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let tb_cfg = if is_traffic_boarding {
                            Some(parse_traffic_boarding_config(anim))
                        } else {
                            None
                        };
                        let tb_live = if is_traffic_boarding {
                            state.traffic_boarding_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let tp_live = if is_traffic_port {
                            state.traffic_port_live_status.get(&anim.id).cloned()
                        } else {
                            None
                        };
                        let p_cfg = if is_particle {
                            Some(parse_particle_anim_config(anim))
                        } else {
                            None
                        };
                        let ptr_cfg = if is_pointer {
                            Some(parse_pointer_arrow_config(anim))
                        } else {
                            None
                        };
                        let sh_cfg = if is_spawn_hide {
                            Some(parse_spawn_hide_config(anim))
                        } else {
                            None
                        };
                        let grp_cfg = if is_group {
                            Some(parse_group_anim_config(anim))
                        } else {
                            None
                        };
                        let status = playback.track_status(anim.id);
                        let track = playback.tracks.get(&anim.id);
                        let (dist_m, total_m, progress) = if is_shoot {
                            let elapsed = track.map(|t| t.distance_m).unwrap_or(0.0);
                            if shoot_continuous {
                                let p = if status == AnimRunStatus::Playing { 1.0 } else { 0.0 };
                                (elapsed, 0.0, p)
                            } else {
                                let dur = anim.duration_sec.max(0.5);
                                (elapsed.clamp(0.0, dur), dur, (elapsed / dur).clamp(0.0, 1.0) as f32)
                            }
                        } else if let Some(ref trc) = tr_cfg {
                            let elapsed = track.map(|t| t.distance_m).unwrap_or(0.0);
                            if trc.continuous {
                                let p = if status == AnimRunStatus::Playing { 1.0 } else { 0.0 };
                                (elapsed, 0.0, p)
                            } else {
                                let dur = anim.duration_sec.max(10.0);
                                (elapsed.clamp(0.0, dur), dur, (elapsed / dur).clamp(0.0, 1.0) as f32)
                            }
                        } else if tq_cfg.is_some() || td_cfg.is_some() {
                            let elapsed = track.map(|t| t.distance_m).unwrap_or(0.0);
                            let p = if status == AnimRunStatus::Finished {
                                1.0
                            } else if status == AnimRunStatus::Playing {
                                1.0
                            } else {
                                0.0
                            };
                            (elapsed, 0.0, p)
                        } else if let Some(ref pcfg) = p_cfg {
                            let elapsed = track.map(|t| t.distance_m).unwrap_or(0.0);
                            if pcfg.continuous {
                                let p = if status == AnimRunStatus::Playing { 1.0 } else { 0.0 };
                                (elapsed, 0.0, p)
                            } else {
                                let dur = anim.duration_sec.max(0.5);
                                (elapsed.clamp(0.0, dur), dur, (elapsed / dur).clamp(0.0, 1.0) as f32)
                            }
                        } else if let Some(ref ptrc) = ptr_cfg {
                            let elapsed = track.map(|t| t.distance_m).unwrap_or(0.0);
                            if ptrc.continuous {
                                let p = if status == AnimRunStatus::Playing { 1.0 } else { 0.0 };
                                (elapsed, 0.0, p)
                            } else {
                                let dur = anim.duration_sec.max(0.5);
                                (elapsed.clamp(0.0, dur), dur, (elapsed / dur).clamp(0.0, 1.0) as f32)
                            }
                        } else if let Some(ref sh) = sh_cfg {
                            let elapsed = track.map(|t| t.distance_m).unwrap_or(0.0);
                            let dur = sh.total_duration_sec();
                            let prog = if status == AnimRunStatus::Finished {
                                1.0
                            } else if dur > 1e-4 {
                                (elapsed / dur).clamp(0.0, 1.0) as f32
                            } else if status == AnimRunStatus::Playing {
                                1.0
                            } else {
                                0.0
                            };
                            (elapsed.clamp(0.0, dur), dur, prog)
                        } else if let Some(ref grp) = grp_cfg {
                            let total_steps = grp.items.len();
                            let launched = track.map(|t| t.group_launched_count).unwrap_or(0);
                            let prog = if status == AnimRunStatus::Finished {
                                1.0
                            } else if total_steps > 0 {
                                (launched as f32 / total_steps as f32).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            (launched as f64, total_steps as f64, prog)
                        } else {
                            let total = track
                                .map(|t| t.total_length_m)
                                .filter(|&v| v > 0.0)
                                .unwrap_or_else(|| route_total_length_m(&anim.geom));
                            let dist = track
                                .map(|t| t.distance_m)
                                .unwrap_or(0.0)
                                .clamp(0.0, total.max(0.01));
                            let prog = if total > 0.01 {
                                (dist / total).clamp(0.0, 1.0) as f32
                            } else {
                                0.0
                            };
                            (dist, total, prog)
                        };

                        let bound_ids = anim_bound_marker_ids(anim);
                        let bound_names: Vec<String> = bound_ids
                            .iter()
                            .filter_map(|mid| {
                                state
                                    .markers
                                    .iter()
                                    .find(|m| m.id == *mid)
                                    .map(|m| m.name.clone())
                            })
                            .collect();
                        let can_play = anim_is_playable(anim, &state.markers);

                        let (status_txt, status_bg, status_fg, card_stroke) = match status {
                            AnimRunStatus::Stopped => {
                                if let Some(ref sh) = sh_cfg {
                                    match sh.action {
                                        SpawnHideAction::Spawn => (
                                            "TERSEMBUNYI",
                                            egui::Color32::from_rgb(38, 28, 62),
                                            egui::Color32::from_rgb(196, 181, 253),
                                            egui::Color32::from_rgb(64, 52, 98),
                                        ),
                                        SpawnHideAction::Hide => (
                                            "TERLIHAT",
                                            egui::Color32::from_rgb(30, 41, 59),
                                            egui::Color32::from_rgb(148, 163, 184),
                                            egui::Color32::from_rgb(44, 58, 82),
                                        ),
                                    }
                                } else if is_group {
                                    (
                                        "SIAP",
                                        egui::Color32::from_rgb(30, 27, 75),
                                        egui::Color32::from_rgb(165, 180, 252),
                                        egui::Color32::from_rgb(55, 48, 163),
                                    )
                                } else {
                                    (
                                        if is_shoot || is_particle || is_pointer {
                                            "STANDBY"
                                        } else {
                                            "IDLE"
                                        },
                                        egui::Color32::from_rgb(30, 41, 59),
                                        egui::Color32::from_rgb(148, 163, 184),
                                        egui::Color32::from_rgb(44, 58, 82),
                                    )
                                }
                            }
                            AnimRunStatus::Playing => {
                                if let Some(ref grp) = grp_cfg {
                                    match grp.mode {
                                        GroupAnimMode::Combine => (
                                            "BARENG",
                                            egui::Color32::from_rgb(23, 37, 84),
                                            egui::Color32::from_rgb(147, 197, 253),
                                            egui::Color32::from_rgb(59, 130, 246),
                                        ),
                                        GroupAnimMode::Sequence => (
                                            "BERURUTAN",
                                            egui::Color32::from_rgb(59, 7, 100),
                                            egui::Color32::from_rgb(216, 180, 254),
                                            egui::Color32::from_rgb(168, 85, 247),
                                        ),
                                    }
                                } else if let Some(ref sh) = sh_cfg {
                                    match sh.action {
                                        SpawnHideAction::Spawn => (
                                            "MUNCUL...",
                                            egui::Color32::from_rgb(6, 78, 59),
                                            egui::Color32::from_rgb(110, 231, 183),
                                            egui::Color32::from_rgb(16, 185, 129),
                                        ),
                                        SpawnHideAction::Hide => (
                                            "MENGHILANG...",
                                            egui::Color32::from_rgb(136, 19, 55),
                                            egui::Color32::from_rgb(253, 164, 175),
                                            egui::Color32::from_rgb(244, 63, 94),
                                        ),
                                    }
                                } else if let Some(ref pcfg) = p_cfg {
                                    match pcfg.kind {
                                        ParticleAnimKind::Fire => (
                                            "MENYALA",
                                            egui::Color32::from_rgb(124, 45, 18),
                                            egui::Color32::from_rgb(253, 186, 116),
                                            egui::Color32::from_rgb(249, 115, 22),
                                        ),
                                        ParticleAnimKind::Smoke => (
                                            "BERASAP",
                                            egui::Color32::from_rgb(51, 65, 85),
                                            egui::Color32::from_rgb(226, 232, 240),
                                            egui::Color32::from_rgb(148, 163, 184),
                                        ),
                                        ParticleAnimKind::Explosion => (
                                            "MELEDAK",
                                            egui::Color32::from_rgb(127, 29, 29),
                                            egui::Color32::from_rgb(254, 202, 202),
                                            egui::Color32::from_rgb(239, 68, 68),
                                        ),
                                    }
                                } else if is_traffic_signal {
                                    if let Some(ref live) = ts_live {
                                        if live.is_all_red {
                                            (
                                                "ALL-RED",
                                                egui::Color32::from_rgb(136, 19, 55),
                                                egui::Color32::from_rgb(253, 164, 175),
                                                egui::Color32::from_rgb(225, 29, 72),
                                            )
                                        } else {
                                            match live.active_color {
                                                TrafficLightColor::Green => (
                                                    "LAMPU HIJAU",
                                                    egui::Color32::from_rgb(6, 78, 59),
                                                    egui::Color32::from_rgb(110, 231, 183),
                                                    egui::Color32::from_rgb(16, 185, 129),
                                                ),
                                                TrafficLightColor::Yellow => (
                                                    "LAMPU KUNING",
                                                    egui::Color32::from_rgb(113, 63, 18),
                                                    egui::Color32::from_rgb(254, 240, 138),
                                                    egui::Color32::from_rgb(234, 179, 8),
                                                ),
                                                TrafficLightColor::Red => (
                                                    "LAMPU MERAH",
                                                    egui::Color32::from_rgb(136, 19, 55),
                                                    egui::Color32::from_rgb(253, 164, 175),
                                                    egui::Color32::from_rgb(225, 29, 72),
                                                ),
                                            }
                                        }
                                    } else {
                                        (
                                            "LAMPU MERAH",
                                            egui::Color32::from_rgb(136, 19, 55),
                                            egui::Color32::from_rgb(253, 164, 175),
                                            egui::Color32::from_rgb(225, 29, 72),
                                        )
                                    }
                                } else if is_traffic {
                                    (
                                        "LALU LINTAS",
                                        egui::Color32::from_rgb(120, 53, 15),
                                        egui::Color32::from_rgb(253, 230, 138),
                                        egui::Color32::from_rgb(245, 158, 11),
                                    )
                                } else if is_traffic_queue {
                                    let is_clearing =
                                        track.is_some_and(|t| t.is_queue_clearing());
                                    if is_clearing {
                                        (
                                            "MODE LANCAR",
                                            egui::Color32::from_rgb(6, 78, 59),
                                            egui::Color32::from_rgb(110, 231, 183),
                                            egui::Color32::from_rgb(16, 185, 129),
                                        )
                                    } else if is_traffic_gridlock {
                                        (
                                            "MACET TOTAL",
                                            egui::Color32::from_rgb(136, 19, 55),
                                            egui::Color32::from_rgb(253, 164, 175),
                                            egui::Color32::from_rgb(225, 29, 72),
                                        )
                                    } else if is_traffic_manual {
                                        if tq_live.as_ref().is_some_and(|s| s.is_all_stopped) {
                                            (
                                                "TAHAN SEMUA",
                                                egui::Color32::from_rgb(136, 19, 55),
                                                egui::Color32::from_rgb(253, 164, 175),
                                                egui::Color32::from_rgb(225, 29, 72),
                                            )
                                        } else {
                                            (
                                                "MANUAL AKTIF",
                                                egui::Color32::from_rgb(49, 46, 129),
                                                egui::Color32::from_rgb(199, 210, 254),
                                                egui::Color32::from_rgb(99, 102, 241),
                                            )
                                        }
                                    } else {
                                        (
                                            "URAI SIMPANG",
                                            egui::Color32::from_rgb(17, 94, 89),
                                            egui::Color32::from_rgb(153, 246, 228),
                                            egui::Color32::from_rgb(20, 184, 166),
                                        )
                                    }
                                } else if is_traffic_diversion {
                                    let is_div = td_live
                                        .as_ref()
                                        .map(|s| s.is_diverted)
                                        .unwrap_or_else(|| {
                                            td_cfg.as_ref().is_some_and(|c| c.start_diverted)
                                        });
                                    if is_div {
                                        (
                                            "DIALIHKAN",
                                            egui::Color32::from_rgb(120, 53, 15),
                                            egui::Color32::from_rgb(253, 230, 138),
                                            egui::Color32::from_rgb(245, 158, 11),
                                        )
                                    } else {
                                        (
                                            "ARUS NORMAL",
                                            egui::Color32::from_rgb(12, 74, 110),
                                            egui::Color32::from_rgb(125, 211, 252),
                                            egui::Color32::from_rgb(14, 165, 233),
                                        )
                                    }
                                } else if is_traffic_staging {
                                    if let Some(ref st) = tst_live {
                                        if st.exit_is_draining {
                                            (
                                                "GATE 7 BUKA",
                                                egui::Color32::from_rgb(6, 78, 59),
                                                egui::Color32::from_rgb(110, 231, 183),
                                                egui::Color32::from_rgb(16, 185, 129),
                                            )
                                        } else {
                                            (
                                                "GATE 7 TAHAN",
                                                egui::Color32::from_rgb(120, 53, 15),
                                                egui::Color32::from_rgb(253, 230, 138),
                                                egui::Color32::from_rgb(245, 158, 11),
                                            )
                                        }
                                    } else {
                                        (
                                            "ANTREAN BERANTAI",
                                            egui::Color32::from_rgb(88, 28, 135),
                                            egui::Color32::from_rgb(233, 213, 255),
                                            egui::Color32::from_rgb(168, 85, 247),
                                        )
                                    }
                                } else if is_traffic_gate {
                                    let cond = tg_live
                                        .as_ref()
                                        .map(|s| s.condition)
                                        .unwrap_or_else(|| {
                                            tg_cfg
                                                .as_ref()
                                                .map(|c| c.initial_condition)
                                                .unwrap_or_default()
                                        });
                                    let is_ff = tg_live.as_ref().is_some_and(|s| s.free_flow_active);
                                    if is_ff {
                                        (
                                            "FREE FLOW",
                                            egui::Color32::from_rgb(6, 78, 59),
                                            egui::Color32::from_rgb(110, 231, 183),
                                            egui::Color32::from_rgb(16, 185, 129),
                                        )
                                    } else if cond == GateTrafficCondition::Congested {
                                        (
                                            "GATE MACET",
                                            egui::Color32::from_rgb(127, 29, 29),
                                            egui::Color32::from_rgb(254, 202, 202),
                                            egui::Color32::from_rgb(239, 68, 68),
                                        )
                                    } else {
                                        (
                                            "GATE LANCAR",
                                            egui::Color32::from_rgb(6, 78, 59),
                                            egui::Color32::from_rgb(110, 231, 183),
                                            egui::Color32::from_rgb(16, 185, 129),
                                        )
                                    }
                                } else if is_traffic_corridor {
                                    let mode = tc_live
                                        .as_ref()
                                        .map(|s| s.flow_mode)
                                        .unwrap_or_else(|| {
                                            tc_cfg
                                                .as_ref()
                                                .map(|c| c.initial_flow_mode)
                                                .unwrap_or_default()
                                        });
                                    let holding_now =
                                        tc_live.as_ref().is_some_and(|s| s.is_holding_now);
                                    if mode == CorridorFlowMode::Hold {
                                        if holding_now {
                                            (
                                                "TAHAN (STOP)",
                                                egui::Color32::from_rgb(127, 29, 29),
                                                egui::Color32::from_rgb(252, 165, 165),
                                                egui::Color32::from_rgb(239, 68, 68),
                                            )
                                        } else {
                                            (
                                                "TAHAN (LEPAS)",
                                                egui::Color32::from_rgb(120, 53, 15),
                                                egui::Color32::from_rgb(253, 230, 138),
                                                egui::Color32::from_rgb(245, 158, 11),
                                            )
                                        }
                                    } else {
                                        (
                                            "LANCAR",
                                            egui::Color32::from_rgb(6, 78, 59),
                                            egui::Color32::from_rgb(110, 231, 183),
                                            egui::Color32::from_rgb(16, 185, 129),
                                        )
                                    }
                                } else if is_traffic_boarding {
                                    let is_unloading =
                                        tb_live.as_ref().is_some_and(|s| s.is_unloading);
                                    let is_open = tb_live.as_ref().is_some_and(|s| s.boarding_open);
                                    let mode = tb_cfg
                                        .as_ref()
                                        .map(|c| c.target_mode)
                                        .unwrap_or_default();
                                    if is_unloading {
                                        (
                                            "BONGKAR",
                                            egui::Color32::from_rgb(88, 28, 135),
                                            egui::Color32::from_rgb(233, 213, 255),
                                            egui::Color32::from_rgb(168, 85, 247),
                                        )
                                    } else if is_open {
                                        (
                                            if mode == BoardingTargetMode::Vessel {
                                                "MUAT / BOARDING"
                                            } else {
                                                "MASUK AREA"
                                            },
                                            egui::Color32::from_rgb(12, 74, 110),
                                            egui::Color32::from_rgb(125, 211, 252),
                                            egui::Color32::from_rgb(14, 165, 233),
                                        )
                                    } else {
                                        (
                                            if mode == BoardingTargetMode::Vessel {
                                                "GANTI KAPAL"
                                            } else {
                                                "GEDUNG PENUH"
                                            },
                                            egui::Color32::from_rgb(120, 53, 15),
                                            egui::Color32::from_rgb(253, 230, 138),
                                            egui::Color32::from_rgb(245, 158, 11),
                                        )
                                    }
                                } else if is_traffic_port {
                                    match tp_live.as_ref().map(|s| s.alert_status).unwrap_or_default() {
                                        PortAlertStatus::Hijau => (
                                            "STATUS HIJAU",
                                            egui::Color32::from_rgb(6, 78, 59),
                                            egui::Color32::from_rgb(110, 231, 183),
                                            egui::Color32::from_rgb(16, 185, 129),
                                        ),
                                        PortAlertStatus::Kuning => (
                                            "STATUS KUNING",
                                            egui::Color32::from_rgb(120, 53, 15),
                                            egui::Color32::from_rgb(253, 230, 138),
                                            egui::Color32::from_rgb(245, 158, 11),
                                        ),
                                        PortAlertStatus::Merah => (
                                            "STATUS MERAH",
                                            egui::Color32::from_rgb(127, 29, 29),
                                            egui::Color32::from_rgb(254, 202, 202),
                                            egui::Color32::from_rgb(239, 68, 68),
                                        ),
                                    }
                                } else if is_pointer {
                                    (
                                        "MENUNJUK",
                                        egui::Color32::from_rgb(113, 63, 18),
                                        egui::Color32::from_rgb(254, 240, 138),
                                        egui::Color32::from_rgb(250, 204, 21),
                                    )
                                } else if let Some(sk) = shoot_kind {
                                    match sk {
                                        ShootAnimKind::WaterCannon => (
                                            sk.playing_status_label(),
                                            egui::Color32::from_rgb(12, 74, 110),
                                            egui::Color32::from_rgb(125, 211, 252),
                                            egui::Color32::from_rgb(56, 189, 248),
                                        ),
                                        ShootAnimKind::StoneThrow => (
                                            sk.playing_status_label(),
                                            egui::Color32::from_rgb(120, 53, 15),
                                            egui::Color32::from_rgb(253, 230, 138),
                                            egui::Color32::from_rgb(245, 158, 11),
                                        ),
                                        ShootAnimKind::TearGas => (
                                            sk.playing_status_label(),
                                            egui::Color32::from_rgb(51, 65, 85),
                                            egui::Color32::from_rgb(241, 245, 249),
                                            egui::Color32::from_rgb(203, 213, 225),
                                        ),
                                        ShootAnimKind::Bullet => (
                                            sk.playing_status_label(),
                                            egui::Color32::from_rgb(127, 29, 29),
                                            egui::Color32::from_rgb(254, 202, 202),
                                            egui::Color32::from_rgb(239, 68, 68),
                                        ),
                                        ShootAnimKind::Apar => (
                                            sk.playing_status_label(),
                                            egui::Color32::from_rgb(17, 94, 89),
                                            egui::Color32::from_rgb(153, 246, 228),
                                            egui::Color32::from_rgb(20, 184, 166),
                                        ),
                                    }
                                } else {
                                    (
                                        "BERJALAN",
                                        egui::Color32::from_rgb(6, 78, 59),
                                        egui::Color32::from_rgb(110, 231, 183),
                                        egui::Color32::from_rgb(16, 185, 129),
                                    )
                                }
                            }
                            AnimRunStatus::Paused => (
                                if is_shoot
                                    || is_particle
                                    || is_traffic
                                    || is_pointer
                                    || is_spawn_hide
                                    || is_group
                                {
                                    "DIJEDA"
                                } else {
                                    "DIJEDA (IDLE)"
                                },
                                egui::Color32::from_rgb(120, 53, 15),
                                egui::Color32::from_rgb(253, 230, 138),
                                egui::Color32::from_rgb(245, 158, 11),
                            ),
                            AnimRunStatus::Finished => {
                                if let Some(ref sh) = sh_cfg {
                                    match sh.action {
                                        SpawnHideAction::Spawn => (
                                            "MUNCUL",
                                            egui::Color32::from_rgb(6, 78, 59),
                                            egui::Color32::from_rgb(167, 243, 208),
                                            egui::Color32::from_rgb(16, 185, 129),
                                        ),
                                        SpawnHideAction::Hide => (
                                            "TERSEMBUNYI",
                                            egui::Color32::from_rgb(127, 29, 29),
                                            egui::Color32::from_rgb(254, 202, 202),
                                            egui::Color32::from_rgb(244, 63, 94),
                                        ),
                                    }
                                } else {
                                    (
                                        if is_shoot || is_particle || is_pointer || is_group {
                                            "SELESAI"
                                        } else {
                                            "SELESAI (IDLE)"
                                        },
                                        egui::Color32::from_rgb(30, 58, 138),
                                        egui::Color32::from_rgb(191, 219, 254),
                                        egui::Color32::from_rgb(56, 189, 248),
                                    )
                                }
                            }
                        };

                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(20, 29, 44))
                            .stroke(egui::Stroke::new(1.2, card_stroke))
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::same(9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());

                                // Card Row 1: #Order + [TAG] + Name + Status + Go
                                ui.horizontal(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("#{}", global_idx + 1))
                                            .size(10.0)
                                            .strong()
                                            .color(egui::Color32::from_rgb(125, 211, 252)),
                                    );
                                    let (badge_txt, badge_col) = if let Some(ref pcfg) = p_cfg {
                                        match pcfg.kind {
                                            ParticleAnimKind::Fire => (
                                                "[API]",
                                                egui::Color32::from_rgb(251, 146, 60),
                                            ),
                                            ParticleAnimKind::Smoke => (
                                                "[ASAP]",
                                                egui::Color32::from_rgb(203, 213, 225),
                                            ),
                                            ParticleAnimKind::Explosion => (
                                                "[LEDAKAN]",
                                                egui::Color32::from_rgb(248, 113, 113),
                                            ),
                                        }
                                    } else if let Some(ref grp) = grp_cfg {
                                        match grp.mode {
                                            GroupAnimMode::Combine => (
                                                "[COMBINE]",
                                                egui::Color32::from_rgb(96, 165, 250),
                                            ),
                                            GroupAnimMode::Sequence => (
                                                "[SEQUENCE]",
                                                egui::Color32::from_rgb(192, 132, 252),
                                            ),
                                        }
                                    } else if let Some(ref sh) = sh_cfg {
                                        match sh.action {
                                            SpawnHideAction::Spawn => (
                                                "[SPAWN]",
                                                egui::Color32::from_rgb(52, 211, 153),
                                            ),
                                            SpawnHideAction::Hide => (
                                                "[HIDE]",
                                                egui::Color32::from_rgb(251, 113, 133),
                                            ),
                                        }
                                    } else if is_pointer {
                                        ("[PANAH 3D]", egui::Color32::from_rgb(250, 204, 21))
                                    } else if let Some(sk) = shoot_kind {
                                        match sk {
                                            ShootAnimKind::WaterCannon => (
                                                "[WATER CANNON]",
                                                egui::Color32::from_rgb(56, 189, 248),
                                            ),
                                            ShootAnimKind::StoneThrow => (
                                                "[BATU]",
                                                egui::Color32::from_rgb(251, 191, 36),
                                            ),
                                            ShootAnimKind::TearGas => (
                                                "[GAS AIR MATA]",
                                                egui::Color32::from_rgb(226, 232, 240),
                                            ),
                                            ShootAnimKind::Bullet => (
                                                "[PELURU]",
                                                egui::Color32::from_rgb(248, 113, 113),
                                            ),
                                            ShootAnimKind::Apar => (
                                                "[APAR]",
                                                egui::Color32::from_rgb(45, 212, 191),
                                            ),
                                        }
                                    } else if is_traffic_signal {
                                        ("[LAMPU MERAH]", egui::Color32::from_rgb(251, 113, 133))
                                    } else if is_traffic {
                                        ("[TRAFFIC]", egui::Color32::from_rgb(251, 191, 36))
                                    } else if is_traffic_gridlock {
                                        ("[MACET TOTAL]", egui::Color32::from_rgb(251, 113, 133))
                                    } else if is_traffic_manual {
                                        ("[SIMPANG MANUAL]", egui::Color32::from_rgb(165, 180, 252))
                                    } else if is_traffic_queue {
                                        ("[URAI SIMPANG]", egui::Color32::from_rgb(45, 212, 191))
                                    } else if is_traffic_diversion {
                                        ("[ALIH ARUS]", egui::Color32::from_rgb(56, 189, 248))
                                    } else if is_traffic_staging {
                                        if tst_cfg
                                            .as_ref()
                                            .is_some_and(|c| c.is_filter_bypass())
                                        {
                                            (
                                                "[ANTREAN FILTER]",
                                                egui::Color32::from_rgb(52, 211, 153),
                                            )
                                        } else {
                                            (
                                                "[ANTREAN BERANTAI]",
                                                egui::Color32::from_rgb(216, 180, 254),
                                            )
                                        }
                                    } else if is_traffic_gate {
                                        if tg_cfg
                                            .as_ref()
                                            .is_some_and(|c| c.is_port_ticket_layout())
                                        {
                                            (
                                                "[GATE PELABUHAN]",
                                                egui::Color32::from_rgb(244, 114, 182),
                                            )
                                        } else {
                                            ("[GATE TOL]", egui::Color32::from_rgb(250, 204, 21))
                                        }
                                    } else if is_traffic_boarding {
                                        match tb_cfg.as_ref().map(|c| c.target_mode).unwrap_or_default() {
                                            BoardingTargetMode::Vessel => (
                                                "[BOARDING KAPAL]",
                                                egui::Color32::from_rgb(56, 189, 248),
                                            ),
                                            BoardingTargetMode::Building => (
                                                "[MASUK GEDUNG]",
                                                egui::Color32::from_rgb(196, 181, 253),
                                            ),
                                        }
                                    } else if is_traffic_link {
                                        match parse_traffic_link_config(anim).mode {
                                            TrafficLinkMode::UnloadMerge => (
                                                "[HUBUNG BONGKAR]",
                                                egui::Color32::from_rgb(216, 180, 254),
                                            ),
                                            TrafficLinkMode::GateToBoarding => (
                                                "[GATE -> BOARDING]",
                                                egui::Color32::from_rgb(94, 234, 212),
                                            ),
                                        }
                                    } else if is_traffic_port {
                                        ("[PELABUHAN TERPADU]", egui::Color32::from_rgb(45, 212, 191))
                                    } else if is_traffic_corridor {
                                        ("[RUTE SALIP & TAHAN]", egui::Color32::from_rgb(56, 189, 248))
                                    } else if is_multi {
                                        if parse_multi_route_config(anim).formation
                                            == RouteFormationKind::Patwal
                                        {
                                            ("[PATWAL]", egui::Color32::from_rgb(96, 165, 250))
                                        } else {
                                            ("[FORMASI]", egui::Color32::from_rgb(56, 189, 248))
                                        }
                                    } else {
                                        ("[RUTE]", egui::Color32::from_rgb(52, 211, 153))
                                    };
                                    ui.label(
                                        egui::RichText::new(badge_txt)
                                            .size(9.5)
                                            .strong()
                                            .color(badge_col),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&anim.name)
                                                .size(12.5)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        )
                                        .truncate(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            let go_target = anim_primary_focus_lnglat(
                                                anim,
                                                &state.anims,
                                                &state.markers,
                                            );
                                            if ui
                                                .add_enabled(
                                                    go_target.is_some(),
                                                    egui::Button::new(
                                                        egui::RichText::new("Go")
                                                            .size(10.0)
                                                            .color(egui::Color32::from_rgb(
                                                                125, 211, 252,
                                                            )),
                                                    )
                                                    .small()
                                                    .frame(false),
                                                )
                                                .on_hover_text("Fokus kamera ke lokasi animasi")
                                                .clicked()
                                                && let Some((lng, lat)) = go_target
                                            {
                                                fly_to = Some((lng, lat));
                                            }
                                            egui::Frame::new()
                                                .fill(status_bg)
                                                .corner_radius(3.0)
                                                .inner_margin(egui::Margin::symmetric(5, 1))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        egui::RichText::new(status_txt)
                                                            .size(9.0)
                                                            .strong()
                                                            .color(status_fg),
                                                    );
                                                });
                                        },
                                    );
                                });

                                ui.add_space(3.0);

                                // Target 3D Marker(s) / Particle Location / Group Members info
                                if let Some(ref grp) = grp_cfg {
                                    let child_names: Vec<String> = grp
                                        .items
                                        .iter()
                                        .map(|it| {
                                            state
                                                .anims
                                                .iter()
                                                .find(|x| x.id == it.anim_id)
                                                .map(|x| x.name.clone())
                                                .unwrap_or_else(|| "(Terhapus)".to_string())
                                        })
                                        .collect();
                                    let grp_line = if child_names.is_empty() {
                                        "Belum ada animasi anggota (tambah di Mode Editor)".to_string()
                                    } else if grp.mode == GroupAnimMode::Sequence
                                        && matches!(status, AnimRunStatus::Playing | AnimRunStatus::Paused)
                                    {
                                        let launched =
                                            track.map(|t| t.group_launched_count).unwrap_or(0);
                                        let cur_idx = launched.saturating_sub(1).min(child_names.len() - 1);
                                        if launched == 0 {
                                            format!(
                                                "Menunggu jeda awal ({} langkah)...",
                                                child_names.len()
                                            )
                                        } else {
                                            format!(
                                                "Langkah {}/{}  •  Aktif: {}",
                                                launched,
                                                child_names.len(),
                                                child_names[cur_idx]
                                            )
                                        }
                                    } else {
                                        let sep = match grp.mode {
                                            GroupAnimMode::Combine => " + ",
                                            GroupAnimMode::Sequence => " -> ",
                                        };
                                        let preview = if child_names.len() <= 3 {
                                            child_names.join(sep)
                                        } else {
                                            format!(
                                                "{}{sep}{}{sep}+{} lagi",
                                                child_names[0],
                                                child_names[1],
                                                child_names.len() - 2
                                            )
                                        };
                                        format!("{} Animasi: {preview}", child_names.len())
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(grp_line).size(11.0).color(
                                                if child_names.is_empty() {
                                                    egui::Color32::from_rgb(248, 113, 113)
                                                } else {
                                                    egui::Color32::from_rgb(199, 210, 254)
                                                },
                                            ),
                                        )
                                        .truncate(),
                                    );
                                } else if let Some(ref trc) = tr_cfg {
                                    let active_lanes = trc
                                        .lanes
                                        .iter()
                                        .filter(|l| l.enabled && l.geom.len() >= 2)
                                        .count();
                                    let (info_line, info_col) = if is_traffic_signal {
                                        if let Some(ref live) = ts_live
                                            && matches!(
                                                status,
                                                AnimRunStatus::Playing | AnimRunStatus::Paused
                                            )
                                        {
                                            let (c_lbl, c_col) = if live.is_all_red {
                                                ("ALL-RED", egui::Color32::from_rgb(253, 164, 175))
                                            } else {
                                                match live.active_color {
                                                    TrafficLightColor::Green => (
                                                        "HIJAU",
                                                        egui::Color32::from_rgb(110, 231, 183),
                                                    ),
                                                    TrafficLightColor::Yellow => (
                                                        "KUNING",
                                                        egui::Color32::from_rgb(254, 240, 138),
                                                    ),
                                                    TrafficLightColor::Red => (
                                                        "MERAH",
                                                        egui::Color32::from_rgb(253, 164, 175),
                                                    ),
                                                }
                                            };
                                            (
                                                format!(
                                                    "{} ({c_lbl} {:.1}s)  •  {} kendaraan ({} berhenti)",
                                                    if live.active_phase_name.is_empty() {
                                                        "APILL"
                                                    } else {
                                                        &live.active_phase_name
                                                    },
                                                    live.remaining_sec,
                                                    live.total_vehicles,
                                                    live.stopped_vehicles
                                                ),
                                                c_col,
                                            )
                                        } else {
                                            let lights = trc
                                                .traffic_lights
                                                .iter()
                                                .filter(|l| l.enabled)
                                                .count();
                                            let phases = trc.effective_signal_phases().len();
                                            (
                                                format!(
                                                    "{active_lanes} Jalur  •  {lights} Lampu ({phases} Fase)  •  {:.0}–{:.0} km/j{}",
                                                    trc.min_speed_mps * 3.6,
                                                    trc.max_speed_mps * 3.6,
                                                    if trc.allow_overtaking {
                                                        "  •  Salip"
                                                    } else {
                                                        ""
                                                    }
                                                ),
                                                egui::Color32::from_rgb(253, 164, 175),
                                            )
                                        }
                                    } else {
                                        (
                                            format!(
                                                "{active_lanes} Jalur  •  {} Model Pool  •  {:.0}–{:.0} km/j{}",
                                                trc.vehicle_pool.len(),
                                                trc.min_speed_mps * 3.6,
                                                trc.max_speed_mps * 3.6,
                                                if trc.allow_overtaking { "  •  Salip" } else { "" }
                                            ),
                                            egui::Color32::from_rgb(253, 230, 138),
                                        )
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(info_line)
                                                .size(11.0)
                                                .color(info_col),
                                        )
                                        .truncate(),
                                    );
                                } else if let Some(ref tqc) = tq_cfg {
                                    let incomplete = tqc.incomplete_corridor_names();
                                    let (info_line, info_col) = if let Some(ref live) = tq_live
                                        && matches!(status, AnimRunStatus::Playing | AnimRunStatus::Paused)
                                    {
                                        if live.clearance_active {
                                            if is_traffic_manual {
                                                (
                                                    format!(
                                                        "LANCAR MANUAL: {}  •  Sisa {} ({} antre, {} keluar)",
                                                        live.active_corridor_name
                                                            .as_deref()
                                                            .unwrap_or("-"),
                                                        live.total_vehicles,
                                                        live.queued_vehicles,
                                                        live.clearing_vehicles
                                                    ),
                                                    egui::Color32::from_rgb(110, 231, 183),
                                                )
                                            } else {
                                                (
                                                    format!(
                                                        "MODE LANCAR  •  Sisa {} kendaraan ({} antre, {} keluar)",
                                                        live.total_vehicles,
                                                        live.queued_vehicles,
                                                        live.clearing_vehicles
                                                    ),
                                                    egui::Color32::from_rgb(110, 231, 183),
                                                )
                                            }
                                        } else if live.is_all_stopped {
                                            if is_traffic_manual {
                                                (
                                                    format!(
                                                        "TAHAN SEMUA  •  {} kendaraan antre — pilih tombol jalur untuk membuka",
                                                        live.total_vehicles
                                                    ),
                                                    egui::Color32::from_rgb(253, 164, 175),
                                                )
                                            } else {
                                                (
                                                    format!(
                                                        "MACET TOTAL  •  {} kendaraan tertahan diam — klik LANCAR untuk urai",
                                                        live.total_vehicles
                                                    ),
                                                    egui::Color32::from_rgb(253, 164, 175),
                                                )
                                            }
                                        } else if live.is_switch_pause {
                                            (
                                                format!(
                                                    "Jeda pindah -> {} ({:.1}s)  •  {} kendaraan",
                                                    live.active_corridor_name.as_deref().unwrap_or("-"),
                                                    live.remaining_turn_sec,
                                                    live.total_vehicles
                                                ),
                                                egui::Color32::from_rgb(253, 230, 138),
                                            )
                                        } else if is_traffic_manual {
                                            (
                                                format!(
                                                    "Dibuka Manual: {}  •  {} antre / {} lancar",
                                                    live.active_corridor_name.as_deref().unwrap_or("-"),
                                                    live.queued_vehicles,
                                                    live.clearing_vehicles
                                                ),
                                                egui::Color32::from_rgb(199, 210, 254),
                                            )
                                        } else {
                                            (
                                                format!(
                                                    "Giliran: {} ({:.0}s)  •  {} antre / {} lancar",
                                                    live.active_corridor_name.as_deref().unwrap_or("-"),
                                                    live.remaining_turn_sec,
                                                    live.queued_vehicles,
                                                    live.clearing_vehicles
                                                ),
                                                egui::Color32::from_rgb(153, 246, 228),
                                            )
                                        }
                                    } else if !incomplete.is_empty() {
                                        (
                                            format!(
                                                "Belum lengkap: {} belum punya Jalur Lancar!",
                                                incomplete.join(", ")
                                            ),
                                            egui::Color32::from_rgb(248, 113, 113),
                                        )
                                    } else {
                                        let active_cor = tqc
                                            .corridors
                                            .iter()
                                            .filter(|c| c.enabled && c.is_complete())
                                            .count();
                                        (
                                            if is_traffic_manual {
                                                format!(
                                                    "{active_cor} Jalur Berpasangan  •  {} Model  •  Kontrol Manual",
                                                    tqc.vehicle_pool.len(),
                                                )
                                            } else {
                                                format!(
                                                    "{active_cor} Jalur Berpasangan  •  {} Model  •  {:.0}s/giliran",
                                                    tqc.vehicle_pool.len(),
                                                    tqc.turn_duration_sec
                                                )
                                            },
                                            egui::Color32::from_rgb(153, 246, 228),
                                        )
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(info_line)
                                                .size(11.0)
                                                .color(info_col),
                                        )
                                        .truncate(),
                                    );
                                } else if let Some(ref tdc) = td_cfg {
                                    let incomplete = tdc.incomplete_corridor_labels();
                                    let (info_line, info_col) = if let Some(ref live) = td_live
                                        && matches!(status, AnimRunStatus::Playing | AnimRunStatus::Paused)
                                    {
                                        if live.is_diverted {
                                            (
                                                format!(
                                                    "DIALIHKAN -> Alternatif  •  {} pendekat / {} utama / {} alih",
                                                    live.on_approach, live.on_main, live.on_divert
                                                ),
                                                egui::Color32::from_rgb(253, 230, 138),
                                            )
                                        } else {
                                            (
                                                format!(
                                                    "NORMAL -> Jalur Utama  •  {} pendekat / {} utama / {} alih",
                                                    live.on_approach, live.on_main, live.on_divert
                                                ),
                                                egui::Color32::from_rgb(125, 211, 252),
                                            )
                                        }
                                    } else if !incomplete.is_empty() {
                                        (
                                            format!("Belum lengkap: {}", incomplete.join(", ")),
                                            egui::Color32::from_rgb(248, 113, 113),
                                        )
                                    } else {
                                        let active_cor = tdc
                                            .corridors
                                            .iter()
                                            .filter(|c| c.enabled && c.is_complete())
                                            .count();
                                        (
                                            format!(
                                                "{active_cor} Koridor Y  •  {} Model  •  {}",
                                                tdc.vehicle_pool.len(),
                                                if tdc.start_diverted {
                                                    "Mulai Dialihkan"
                                                } else {
                                                    "Mulai Normal"
                                                }
                                            ),
                                            egui::Color32::from_rgb(125, 211, 252),
                                        )
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(info_line)
                                                .size(11.0)
                                                .color(info_col),
                                        )
                                        .truncate(),
                                    );
                                } else if let Some(ref pcfg) = p_cfg {
                                    let pos_line = if !anim.geom.is_empty() {
                                        let [lng, lat, alt] = particle_anim_position(anim);
                                        format!(
                                            "{}  •  Alt {:.1} m  •  ({lat:.4}, {lng:.4})",
                                            pcfg.kind.label(),
                                            alt
                                        )
                                    } else {
                                        "Lokasi partikel belum ditentukan".to_string()
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(pos_line)
                                                .size(11.0)
                                                .color(egui::Color32::from_rgb(253, 186, 116)),
                                        )
                                        .truncate(),
                                    );
                                } else if !bound_names.is_empty() {
                                    let target_line = if sh_cfg.is_some() {
                                        let preview_names = if bound_names.len() <= 3 {
                                            bound_names.join(", ")
                                        } else {
                                            format!(
                                                "{}, {}, +{} lagi",
                                                bound_names[0],
                                                bound_names[1],
                                                bound_names.len() - 2
                                            )
                                        };
                                        format!("Target ({} Objek): {preview_names}", bound_names.len())
                                    } else if is_multi {
                                        let cfg = parse_multi_route_config(anim);
                                        let preview_names = if bound_names.len() <= 3 {
                                            bound_names.join(", ")
                                        } else {
                                            format!(
                                                "{}, {}, +{} lagi",
                                                bound_names[0],
                                                bound_names[1],
                                                bound_names.len() - 2
                                            )
                                        };
                                        format!(
                                            "{} ({} Unit): {preview_names}",
                                            cfg.formation.short_label(),
                                            bound_names.len()
                                        )
                                    } else {
                                        format!("Unit 3D: {}", bound_names[0])
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(target_line)
                                                .size(11.0)
                                                .color(egui::Color32::from_rgb(186, 230, 253)),
                                        )
                                        .truncate(),
                                    );
                                } else {
                                    ui.label(
                                        egui::RichText::new(
                                            "Unit 3D belum dipilih (ikat unit di Mode Editor)",
                                        )
                                        .size(10.5)
                                        .color(egui::Color32::from_rgb(248, 113, 113)),
                                    );
                                }

                                // Speed / distance OR Water Cannon OR Particle OR Group metadata
                                let meta_line = if let Some(ref grp) = grp_cfg {
                                    let delay_tail = if grp.initial_delay_sec > 0.001 {
                                        format!("  •  Awal {:.2}s", grp.initial_delay_sec)
                                    } else {
                                        String::new()
                                    };
                                    let play_all_tail = if grp.include_in_play_all {
                                        "  •  Play Semua"
                                    } else {
                                        ""
                                    };
                                    match grp.mode {
                                        GroupAnimMode::Combine => format!(
                                            "Mode: Jalan serentak (paralel){delay_tail}{play_all_tail}"
                                        ),
                                        GroupAnimMode::Sequence => {
                                            let trig = match grp.sequence_trigger {
                                                SequenceTriggerMode::WaitComplete => {
                                                    if grp.sequence_gap_sec > 0.001 {
                                                        format!(
                                                            "Tunggu Selesai (+{:.2}s)",
                                                            grp.sequence_gap_sec
                                                        )
                                                    } else {
                                                        "Tunggu Selesai".to_string()
                                                    }
                                                }
                                                SequenceTriggerMode::WaitDelay => {
                                                    format!("Jeda {:.2} dtk", grp.sequence_delay_sec)
                                                }
                                            };
                                            let rep_tail = if anim.replay { "  •  Repeat" } else { "" };
                                            format!("Mode: {trig}{delay_tail}{rep_tail}{play_all_tail}")
                                        }
                                    }
                                } else if let Some(ref trc) = tr_cfg {
                                    if trc.continuous {
                                        format!(
                                            "Pool: max {}/jalur (tot {})  •  Terus ({:.1}s)",
                                            trc.max_vehicles_per_lane,
                                            trc.max_total_vehicles,
                                            dist_m
                                        )
                                    } else {
                                        format!(
                                            "Pool: max {}/jalur  •  {:.1} / {:.1} dtk{}",
                                            trc.max_vehicles_per_lane,
                                            dist_m,
                                            total_m,
                                            if anim.replay { "  •  Repeat" } else { "" }
                                        )
                                    }
                                } else if let Some(ref pcfg) = p_cfg {
                                    if pcfg.continuous {
                                        format!(
                                            "Radius: {:.1} m  •  Tinggi: {:.1} m  •  Terus-menerus",
                                            pcfg.radius_m, pcfg.height_m
                                        )
                                    } else {
                                        format!(
                                            "Radius: {:.1} m  •  Tinggi: {:.1} m  •  {:.1} / {:.1} dtk{}",
                                            pcfg.radius_m,
                                            pcfg.height_m,
                                            dist_m,
                                            total_m,
                                            if anim.replay { " (Repeat)" } else { "" }
                                        )
                                    }
                                } else if let Some(ref sh) = sh_cfg {
                                    let seq_lbl = if sh.stagger_sec > 0.001 {
                                        format!("Berurutan +{:.2}s", sh.stagger_sec)
                                    } else {
                                        "Serentak".to_string()
                                    };
                                    let delay_lbl = if sh.delay_sec > 0.001 {
                                        format!("  •  Delay {:.1}s", sh.delay_sec)
                                    } else {
                                        String::new()
                                    };
                                    let play_all_lbl = if sh.include_in_play_all {
                                        "  •  Play Semua"
                                    } else {
                                        ""
                                    };
                                    format!(
                                        "Efek: {}  •  {seq_lbl}{delay_lbl}{play_all_lbl}",
                                        sh.transition.short_label()
                                    )
                                } else if let Some(ref ptrc) = ptr_cfg {
                                    let lbl_info = match ptrc.effective_label() {
                                        Some(t) => format!("Teks: \"{t}\""),
                                        None => "Tanpa teks".to_string(),
                                    };
                                    if ptrc.continuous {
                                        format!(
                                            "Skala: {:.1}x  •  {lbl_info}  •  Terus-menerus",
                                            ptrc.arrow_scale
                                        )
                                    } else {
                                        format!(
                                            "Skala: {:.1}x  •  {lbl_info}  •  {:.1} / {:.1} dtk{}",
                                            ptrc.arrow_scale,
                                            dist_m,
                                            total_m,
                                            if anim.replay { " (Repeat)" } else { "" }
                                        )
                                    }
                                } else if let Some(sk) = shoot_kind {
                                    let time_tail = if shoot_continuous {
                                        "Terus-menerus".to_string()
                                    } else {
                                        format!(
                                            "{:.1} / {:.1} dtk{}",
                                            dist_m,
                                            total_m,
                                            if anim.replay { " (Repeat)" } else { "" }
                                        )
                                    };
                                    match sk {
                                        ShootAnimKind::WaterCannon => {
                                            let wcfg = parse_water_cannon_config(anim);
                                            format!(
                                                "Jarak: {:.0} m  •  Tekanan: {:.1} bar  •  {time_tail}",
                                                wcfg.range_m, wcfg.pressure_bar
                                            )
                                        }
                                        ShootAnimKind::StoneThrow => {
                                            let scfg = parse_stone_throw_config(anim);
                                            format!(
                                                "Jarak: {:.0} m  •  Laju: {:.1}/dtk  •  {time_tail}",
                                                scfg.range_m, scfg.throw_rate_hz
                                            )
                                        }
                                        ShootAnimKind::TearGas => {
                                            let tcfg = parse_tear_gas_config(anim);
                                            format!(
                                                "Jarak: {:.0} m  •  Asap: {:.0} dtk  •  {time_tail}",
                                                tcfg.range_m, tcfg.smoke_duration_sec
                                            )
                                        }
                                        ShootAnimKind::Bullet => {
                                            let bcfg = parse_bullet_shoot_config(anim);
                                            format!(
                                                "Hilang: {:.0} m  •  Laju: {:.1}/dtk  •  {time_tail}",
                                                bcfg.max_range_m, bcfg.fire_rate_rps
                                            )
                                        }
                                        ShootAnimKind::Apar => {
                                            let acfg = parse_apar_spray_config(anim);
                                            format!(
                                                "Jarak: {:.1} m  •  Sapuan: {}  •  {time_tail}",
                                                acfg.range_m,
                                                if acfg.sweep_enabled { "Aktif" } else { "Lurus" }
                                            )
                                        }
                                    }
                                } else if let Some(ref tqc) = tq_cfg {
                                    format!(
                                        "Konvoi: {:.1} m/s  •  Lancar: {:.1} m/s  •  t = {:.1} dtk",
                                        tqc.convoy_speed_mps, tqc.clear_speed_mps, dist_m
                                    )
                                } else if let Some(ref tdc) = td_cfg {
                                    match tdc.flow_mode {
                                        twg_shared::traffic_diversion::DiversionFlowMode::Convoy => {
                                            format!(
                                                "Konvoi: {:.1} / Alih {:.1} m/s  •  t = {:.1} dtk",
                                                tdc.normal_speed_mps, tdc.divert_speed_mps, dist_m
                                            )
                                        }
                                        twg_shared::traffic_diversion::DiversionFlowMode::FreeFlow => {
                                            format!(
                                                "Arus Normal: {:.0}–{:.0} m/s{}  •  t = {:.1} dtk",
                                                tdc.min_speed_mps,
                                                tdc.max_speed_mps,
                                                if tdc.allow_overtaking { " • Salip" } else { "" },
                                                dist_m
                                            )
                                        }
                                    }
                                } else {
                                    let move_tag =
                                        twg_shared::route_formation::parse_route_move_anim_config(anim)
                                            .badge_label()
                                            .map(|b| format!("  •  {b}"))
                                            .unwrap_or_default();
                                    format!(
                                        "Speed: {:.1} m/s{move_tag}  •  Jarak: {:.1} / {:.1} m  •  Repeat: {}",
                                        anim.speed,
                                        dist_m,
                                        total_m,
                                        if anim.replay { "Aktif" } else { "Tidak" }
                                    )
                                };
                                ui.label(
                                    egui::RichText::new(meta_line)
                                        .size(10.5)
                                        .color(egui::Color32::from_rgb(148, 163, 184)),
                                );

                                ui.add_space(5.0);

                                draw_card_progress_bar(ui, status, progress);

                                ui.add_space(7.0);

                                // EXACT per-route state machine buttons:
                                // - Stopped -> [Play]
                                // - Playing -> [Pause] [Stop]
                                // - Paused  -> [Resume] [Stop]
                                // - Finished -> [Play] [Stop (Reset Awal)]
                                match status {
                                    AnimRunStatus::Stopped => {
                                        let (play_txt, play_fill) = match sh_cfg.as_ref() {
                                            Some(sh) if sh.action == SpawnHideAction::Spawn => (
                                                "Play (Munculkan)",
                                                egui::Color32::from_rgb(5, 150, 105),
                                            ),
                                            Some(_) => (
                                                "Play (Sembunyikan)",
                                                egui::Color32::from_rgb(190, 18, 60),
                                            ),
                                            None => ("Play", egui::Color32::from_rgb(5, 150, 105)),
                                        };
                                        let play_btn = egui::Button::new(
                                            egui::RichText::new(play_txt)
                                                .size(12.0)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        )
                                        .fill(if can_play {
                                            play_fill
                                        } else {
                                            egui::Color32::from_rgb(30, 41, 59)
                                        })
                                        .min_size(egui::vec2(ui.available_width(), 28.0));
                                        if ui.add_enabled(can_play, play_btn).clicked() {
                                            action_play = Some(anim.id);
                                        }
                                    }
                                    AnimRunStatus::Playing => {
                                        if is_traffic_queue {
                                            let is_clearing =
                                                track.is_some_and(|t| t.is_queue_clearing());
                                            if is_traffic_manual
                                                && let Some(ref tqc) = tq_cfg
                                            {
                                                let open_src = tq_live
                                                    .as_ref()
                                                    .and_then(|s| s.active_corridor_source_idx);
                                                let all_stopped = tq_live
                                                    .as_ref()
                                                    .is_none_or(|s| s.is_all_stopped);
                                                if !is_clearing {
                                                    ui.horizontal_wrapped(|ui| {
                                                        ui.spacing_mut().item_spacing =
                                                            egui::vec2(4.0, 4.0);
                                                        for (c_idx, cor) in
                                                            tqc.corridors.iter().enumerate()
                                                        {
                                                            if !cor.enabled || !cor.is_complete() {
                                                                continue;
                                                            }
                                                            let is_open = open_src == Some(c_idx);
                                                            let btn = egui::Button::new(
                                                                egui::RichText::new(if is_open {
                                                                    format!("{} [BUKA]", cor.name)
                                                                } else {
                                                                    format!("Buka {}", cor.name)
                                                                })
                                                                .size(10.5)
                                                                .strong()
                                                                .color(egui::Color32::WHITE),
                                                            )
                                                            .fill(if is_open {
                                                                egui::Color32::from_rgb(37, 99, 235)
                                                            } else {
                                                                egui::Color32::from_rgb(51, 65, 85)
                                                            });
                                                            if ui.add(btn).clicked() {
                                                                action_queue_manual = Some((
                                                                    anim.id,
                                                                    QueueManualAction::OpenCorridor {
                                                                        corridor_idx: c_idx,
                                                                    },
                                                                ));
                                                            }
                                                        }
                                                        let hold_btn = egui::Button::new(
                                                            egui::RichText::new("Tahan Semua")
                                                                .size(10.5)
                                                                .strong()
                                                                .color(egui::Color32::WHITE),
                                                        )
                                                        .fill(if all_stopped {
                                                            egui::Color32::from_rgb(190, 18, 60)
                                                        } else {
                                                            egui::Color32::from_rgb(71, 85, 105)
                                                        });
                                                        if ui.add(hold_btn).clicked() {
                                                            action_queue_manual = Some((
                                                                anim.id,
                                                                QueueManualAction::HoldAll,
                                                            ));
                                                        }
                                                    });
                                                    ui.add_space(4.0);
                                                }
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.spacing_mut().item_spacing =
                                                        egui::vec2(4.0, 4.0);
                                                    for (c_idx, cor) in
                                                        tqc.corridors.iter().enumerate()
                                                    {
                                                        if !cor.enabled || !cor.is_complete() {
                                                            continue;
                                                        }
                                                        let (q_cnt, tot_cnt) = tq_live
                                                            .as_ref()
                                                            .map(|s| s.corridor_counts(c_idx))
                                                            .unwrap_or((0, 0));
                                                        let is_draining =
                                                            is_clearing && open_src == Some(c_idx);
                                                        let can_click = !is_clearing || q_cnt > 0;
                                                        let label = if is_clearing && tot_cnt == 0 {
                                                            format!("{} [Habis]", cor.name)
                                                        } else if is_clearing && q_cnt == 0 {
                                                            format!(
                                                                "{} [Keluar {}]",
                                                                cor.name, tot_cnt
                                                            )
                                                        } else if is_draining {
                                                            format!(
                                                                "{} [LANCAR · {}]",
                                                                cor.name, q_cnt
                                                            )
                                                        } else if q_cnt > 0 {
                                                            format!(
                                                                "Lancar {} ({})",
                                                                cor.name, q_cnt
                                                            )
                                                        } else {
                                                            format!("Lancar {}", cor.name)
                                                        };
                                                        let fill = if !can_click {
                                                            egui::Color32::from_rgb(30, 41, 59)
                                                        } else if is_draining {
                                                            egui::Color32::from_rgb(5, 150, 105)
                                                        } else {
                                                            egui::Color32::from_rgb(6, 95, 70)
                                                        };
                                                        let btn = egui::Button::new(
                                                            egui::RichText::new(label)
                                                                .size(10.5)
                                                                .strong()
                                                                .color(if can_click {
                                                                    egui::Color32::WHITE
                                                                } else {
                                                                    egui::Color32::from_rgb(
                                                                        148, 163, 184,
                                                                    )
                                                                }),
                                                        )
                                                        .fill(fill);
                                                        if ui
                                                            .add_enabled(can_click, btn)
                                                            .on_hover_text(
                                                                "Aktifkan Mode Lancar (stop spawn) & urai khusus jalur ini secara manual",
                                                            )
                                                            .clicked()
                                                        {
                                                            action_queue_manual = Some((
                                                                anim.id,
                                                                QueueManualAction::DrainCorridor {
                                                                    corridor_idx: c_idx,
                                                                },
                                                            ));
                                                        }
                                                    }
                                                });
                                                ui.add_space(4.0);
                                            } else {
                                                let rem = tq_live
                                                    .as_ref()
                                                    .map(|s| s.total_vehicles)
                                                    .unwrap_or(0);
                                                let clear_btn = egui::Button::new(
                                                    egui::RichText::new(if is_clearing {
                                                        format!(
                                                            "Mode Lancar Aktif (Sisa {rem} kendaraan...)"
                                                        )
                                                    } else {
                                                        "LANCAR (Urai Sampai Habis)".to_string()
                                                    })
                                                    .size(11.5)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                                )
                                                .fill(if is_clearing {
                                                    egui::Color32::from_rgb(6, 78, 59)
                                                } else {
                                                    egui::Color32::from_rgb(5, 150, 105)
                                                })
                                                .min_size(egui::vec2(ui.available_width(), 28.0));
                                                if ui
                                                    .add_enabled(!is_clearing, clear_btn)
                                                    .on_hover_text(
                                                        "Stop spawn mobil baru & percepat seluruh kendaraan yang tersisa bergantian sampai habis (0 kendaraan)",
                                                    )
                                                    .clicked()
                                                {
                                                    action_queue_clear = Some(anim.id);
                                                }
                                                ui.add_space(4.0);
                                            }
                                        } else if is_traffic_corridor {
                                            let cur_mode = tc_live
                                                .as_ref()
                                                .map(|s| s.flow_mode)
                                                .unwrap_or_else(|| {
                                                    tc_cfg
                                                        .as_ref()
                                                        .map(|c| c.initial_flow_mode)
                                                        .unwrap_or_default()
                                                });
                                            ui.horizontal(|ui| {
                                                let gap = ui.spacing().item_spacing.x;
                                                let w = ((ui.available_width() - gap) * 0.5)
                                                    .floor()
                                                    .max(60.0);
                                                let is_hold = cur_mode == CorridorFlowMode::Hold;
                                                let hold_btn = egui::Button::new(
                                                    egui::RichText::new("TAHAN")
                                                        .size(11.5)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                )
                                                .fill(if is_hold {
                                                    egui::Color32::from_rgb(220, 38, 38)
                                                } else {
                                                    egui::Color32::from_rgb(51, 65, 85)
                                                })
                                                .min_size(egui::vec2(w, 28.0));
                                                if ui
                                                    .add(hold_btn)
                                                    .on_hover_text(
                                                        "Tahan kendaraan di ujung garis selama durasi Tahan lalu lepas/pindah ke Gate sesuai setting",
                                                    )
                                                    .clicked()
                                                {
                                                    action_corridor_live = Some((
                                                        anim.id,
                                                        CorridorLiveAction::SetFlowMode {
                                                            mode: CorridorFlowMode::Hold,
                                                        },
                                                    ));
                                                }
                                                let smooth_btn = egui::Button::new(
                                                    egui::RichText::new("LANCAR")
                                                        .size(11.5)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                )
                                                .fill(if !is_hold {
                                                    egui::Color32::from_rgb(5, 150, 105)
                                                } else {
                                                    egui::Color32::from_rgb(51, 65, 85)
                                                })
                                                .min_size(egui::vec2(w, 28.0));
                                                if ui
                                                    .add(smooth_btn)
                                                    .on_hover_text(
                                                        "Lepas terus kendaraan tanpa ditahan (pindah ke Gate Pelabuhan jika tersambung, atau hilang di ujung)",
                                                    )
                                                    .clicked()
                                                {
                                                    action_corridor_live = Some((
                                                        anim.id,
                                                        CorridorLiveAction::SetFlowMode {
                                                            mode: CorridorFlowMode::Smooth,
                                                        },
                                                    ));
                                                }
                                            });
                                            ui.add_space(4.0);
                                            let mut spawn_paused = tc_live
                                                .as_ref()
                                                .is_some_and(|s| s.spawn_paused);
                                            let pause_col = if spawn_paused {
                                                egui::Color32::from_rgb(251, 146, 60)
                                            } else {
                                                egui::Color32::from_rgb(203, 213, 225)
                                            };
                                            if ui
                                                .checkbox(
                                                    &mut spawn_paused,
                                                    egui::RichText::new("Stop Spawn Sementara (Kuras)")
                                                        .size(10.5)
                                                        .color(pause_col),
                                                )
                                                .on_hover_text(
                                                    "Hentikan sementara spawn kendaraan baru untuk menguras antrean di jalur ini",
                                                )
                                                .changed()
                                            {
                                                action_corridor_live = Some((
                                                    anim.id,
                                                    CorridorLiveAction::SetSpawnPaused {
                                                        paused: spawn_paused,
                                                    },
                                                ));
                                            }
                                            let mut allow_overtake = tc_live
                                                .as_ref()
                                                .map(|s| s.allow_overtaking)
                                                .unwrap_or_else(|| {
                                                    tc_cfg
                                                        .as_ref()
                                                        .map(|c| c.allow_overtaking)
                                                        .unwrap_or(true)
                                                });
                                            let overtake_col = if allow_overtake {
                                                egui::Color32::from_rgb(134, 239, 172)
                                            } else {
                                                egui::Color32::from_rgb(148, 163, 184)
                                            };
                                            if ui
                                                .checkbox(
                                                    &mut allow_overtake,
                                                    egui::RichText::new("Izinkan Menyalip")
                                                        .size(10.5)
                                                        .color(overtake_col),
                                                )
                                                .on_hover_text(
                                                    "Aktifkan/matikan izin menyalip saat Play (otomatis tetap antre rapi 1 baris saat mendekati ekor macet/tahan)",
                                                )
                                                .changed()
                                            {
                                                action_corridor_live = Some((
                                                    anim.id,
                                                    CorridorLiveAction::SetAllowOvertaking {
                                                        allow: allow_overtake,
                                                    },
                                                ));
                                            }
                                            let mut live_int = tc_live
                                                .as_ref()
                                                .map(|s| s.spawn_interval_sec as f32)
                                                .unwrap_or_else(|| {
                                                    tc_cfg
                                                        .as_ref()
                                                        .map(|c| c.spawn_interval_sec as f32)
                                                        .unwrap_or(1.6)
                                                });
                                            let prev_int = live_int;
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new("Interval Spawn:")
                                                        .size(10.0)
                                                        .color(egui::Color32::from_rgb(186, 230, 253)),
                                                )
                                                .on_hover_text(
                                                    "Perkecil nilai (mis. 0.4 dtk) agar kendaraan cepat memenuhi antrean saat mode TAHAN",
                                                );
                                                numeric_spinner_f32_w(
                                                    ui,
                                                    ("pp_tc_int", anim.id),
                                                    &mut live_int,
                                                    92.0,
                                                    SpinnerConfig {
                                                        min: 0.25,
                                                        max: 30.0,
                                                        step: 0.2,
                                                        drag_speed: 0.08,
                                                        decimals: 2,
                                                        suffix: " dtk",
                                                        wrap_around: false,
                                                    },
                                                );
                                            });
                                            if (live_int - prev_int).abs() > 1e-4 {
                                                action_corridor_live = Some((
                                                    anim.id,
                                                    CorridorLiveAction::SetSpawnInterval {
                                                        interval_sec: live_int as f64,
                                                    },
                                                ));
                                            }
                                            let mut live_min = tc_live
                                                .as_ref()
                                                .map(|s| s.min_speed_mps as f32)
                                                .unwrap_or_else(|| {
                                                    tc_cfg
                                                        .as_ref()
                                                        .map(|c| c.min_speed_mps as f32)
                                                        .unwrap_or(6.0)
                                                });
                                            let mut live_max = tc_live
                                                .as_ref()
                                                .map(|s| s.max_speed_mps as f32)
                                                .unwrap_or_else(|| {
                                                    tc_cfg
                                                        .as_ref()
                                                        .map(|c| c.max_speed_mps as f32)
                                                        .unwrap_or(13.5)
                                                });
                                            let (prev_min, prev_max) = (live_min, live_max);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new("Kec. Min:")
                                                        .size(10.0)
                                                        .color(egui::Color32::from_rgb(148, 163, 184)),
                                                );
                                                numeric_spinner_f32_w(
                                                    ui,
                                                    ("pp_tc_min", anim.id),
                                                    &mut live_min,
                                                    74.0,
                                                    SpinnerConfig {
                                                        min: 1.0,
                                                        max: 50.0,
                                                        step: 0.5,
                                                        drag_speed: 0.15,
                                                        decimals: 1,
                                                        suffix: " m/s",
                                                        wrap_around: false,
                                                    },
                                                );
                                                ui.label(
                                                    egui::RichText::new("Max:")
                                                        .size(10.0)
                                                        .color(egui::Color32::from_rgb(148, 163, 184)),
                                                );
                                                numeric_spinner_f32_w(
                                                    ui,
                                                    ("pp_tc_max", anim.id),
                                                    &mut live_max,
                                                    74.0,
                                                    SpinnerConfig {
                                                        min: 1.0,
                                                        max: 60.0,
                                                        step: 0.5,
                                                        drag_speed: 0.15,
                                                        decimals: 1,
                                                        suffix: " m/s",
                                                        wrap_around: false,
                                                    },
                                                );
                                            });
                                            if (live_min - prev_min).abs() > 1e-4
                                                || (live_max - prev_max).abs() > 1e-4
                                            {
                                                if live_max < live_min {
                                                    if (live_min - prev_min).abs() > 1e-4 {
                                                        live_max = live_min;
                                                    } else {
                                                        live_min = live_max;
                                                    }
                                                }
                                                action_corridor_live = Some((
                                                    anim.id,
                                                    CorridorLiveAction::SetSpeedRange {
                                                        min_speed_mps: live_min as f64,
                                                        max_speed_mps: live_max as f64,
                                                    },
                                                ));
                                            }
                                            if let Some(st) = &tc_live {
                                                let phase_txt = if st.flow_mode == CorridorFlowMode::Hold {
                                                    if st.is_holding_now {
                                                        format!("Ditahan ({:.1}s)", st.phase_remaining_sec)
                                                    } else {
                                                        format!("Dilepas ({:.1}s)", st.phase_remaining_sec)
                                                    }
                                                } else {
                                                    "Mengalir Lancar".to_string()
                                                };
                                                let pause_txt = if st.spawn_paused {
                                                    "  •  KURAS"
                                                } else {
                                                    ""
                                                };
                                                let dst_txt = if st.has_corridor_targets {
                                                    " -> Koridor"
                                                } else if st.external_exit_sink {
                                                    " -> Gate Pelabuhan"
                                                } else {
                                                    ""
                                                };
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{phase_txt}{pause_txt}  •  Aktif: {}  •  Keluar: {}{dst_txt}",
                                                        st.active_vehicles, st.total_exited
                                                    ))
                                                    .size(10.0)
                                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                                                );
                                            }
                                            ui.add_space(4.0);
                                        } else if is_traffic_diversion {
                                            let is_div = td_live
                                                .as_ref()
                                                .map(|s| s.is_diverted)
                                                .unwrap_or_else(|| {
                                                    td_cfg
                                                        .as_ref()
                                                        .is_some_and(|c| c.start_diverted)
                                                });
                                            let toggle_btn = egui::Button::new(
                                                egui::RichText::new(if is_div {
                                                    "NORMALKAN ARUS (Kembali ke Jalur Utama)"
                                                } else {
                                                    "ALIHKAN ARUS (Belok ke Jalur Alternatif)"
                                                })
                                                .size(11.5)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                            )
                                            .fill(if is_div {
                                                egui::Color32::from_rgb(2, 132, 199)
                                            } else {
                                                egui::Color32::from_rgb(217, 119, 6)
                                            })
                                            .min_size(egui::vec2(ui.available_width(), 28.0));
                                            if ui.add(toggle_btn).clicked() {
                                                action_diversion_toggle = Some((anim.id, !is_div));
                                            }
                                            ui.add_space(4.0);
                                        } else if is_traffic_gate {
                                            let cur_cond = tg_live
                                                .as_ref()
                                                .map(|s| s.condition)
                                                .unwrap_or_else(|| {
                                                    tg_cfg
                                                        .as_ref()
                                                        .map(|c| c.initial_condition)
                                                        .unwrap_or_default()
                                                });
                                            let is_ff = tg_live
                                                .as_ref()
                                                .is_some_and(|s| s.free_flow_active);

                                            // Live Lancar <-> Macet switch buttons
                                            ui.horizontal(|ui| {
                                                let gap = ui.spacing().item_spacing.x;
                                                let w = ((ui.available_width() - gap) * 0.5)
                                                    .floor()
                                                    .max(60.0);
                                                let smooth_active =
                                                    cur_cond == GateTrafficCondition::Smooth;
                                                let smooth_btn = egui::Button::new(
                                                    egui::RichText::new("LANCAR")
                                                        .size(11.0)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                )
                                                .fill(if smooth_active {
                                                    egui::Color32::from_rgb(5, 150, 105)
                                                } else {
                                                    egui::Color32::from_rgb(30, 41, 59)
                                                })
                                                .min_size(egui::vec2(w, 26.0));
                                                if ui.add(smooth_btn).clicked() && !smooth_active {
                                                    action_gate_live = Some((
                                                        anim.id,
                                                        GateLiveAction::SetCondition {
                                                            condition: GateTrafficCondition::Smooth,
                                                        },
                                                    ));
                                                }

                                                let cong_active =
                                                    cur_cond == GateTrafficCondition::Congested;
                                                let cong_btn = egui::Button::new(
                                                    egui::RichText::new("MACET")
                                                        .size(11.0)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                )
                                                .fill(if cong_active {
                                                    egui::Color32::from_rgb(220, 38, 38)
                                                } else {
                                                    egui::Color32::from_rgb(30, 41, 59)
                                                })
                                                .min_size(egui::vec2(w, 26.0));
                                                if ui.add(cong_btn).clicked() && !cong_active {
                                                    action_gate_live = Some((
                                                        anim.id,
                                                        GateLiveAction::SetCondition {
                                                            condition:
                                                                GateTrafficCondition::Congested,
                                                        },
                                                    ));
                                                }
                                            });
                                            ui.add_space(3.0);

                                            // Port Ticket Gate live Pink connector mode toggle (KeepEmpty vs AllowQueue)
                                            let is_port_gate = tg_cfg
                                                .as_ref()
                                                .is_some_and(|c| c.is_port_ticket_layout())
                                                || tg_live
                                                    .as_ref()
                                                    .is_some_and(|s| s.is_port_buffer_mode);
                                            if is_port_gate {
                                                let cur_pink_mode = tg_live
                                                    .as_ref()
                                                    .map(|s| s.port_connector_mode)
                                                    .unwrap_or_else(|| {
                                                        tg_cfg
                                                            .as_ref()
                                                            .map(|c| c.initial_port_connector_mode)
                                                            .unwrap_or_default()
                                                    });
                                                ui.horizontal(|ui| {
                                                    let gap = ui.spacing().item_spacing.x;
                                                    let w = ((ui.available_width() - gap) * 0.5)
                                                        .floor()
                                                        .max(60.0);
                                                    let empty_on = cur_pink_mode
                                                        == PortConnectorMode::KeepEmpty;
                                                    let empty_btn = egui::Button::new(
                                                        egui::RichText::new("PINK: KOSONG")
                                                            .size(10.0)
                                                            .strong()
                                                            .color(egui::Color32::WHITE),
                                                    )
                                                    .fill(if empty_on {
                                                        egui::Color32::from_rgb(37, 99, 235)
                                                    } else {
                                                        egui::Color32::from_rgb(30, 41, 59)
                                                    })
                                                    .min_size(egui::vec2(w, 24.0));
                                                    if ui
                                                        .add(empty_btn)
                                                        .on_hover_text(
                                                            "Tahan mobil di Buffer Zone (Biru); segera alirkan bergantian lewat Pink begitu ada gardu aktif tinggal <= batas mobil",
                                                        )
                                                        .clicked()
                                                        && !empty_on
                                                    {
                                                        action_gate_live = Some((
                                                            anim.id,
                                                            GateLiveAction::SetPortConnectorMode {
                                                                mode: PortConnectorMode::KeepEmpty,
                                                            },
                                                        ));
                                                    }

                                                    let full_on = cur_pink_mode
                                                        == PortConnectorMode::AllowQueue;
                                                    let full_btn = egui::Button::new(
                                                        egui::RichText::new("PINK: PENUH")
                                                            .size(10.0)
                                                            .strong()
                                                            .color(egui::Color32::WHITE),
                                                    )
                                                    .fill(if full_on {
                                                        egui::Color32::from_rgb(219, 39, 119)
                                                    } else {
                                                        egui::Color32::from_rgb(30, 41, 59)
                                                    })
                                                    .min_size(egui::vec2(w, 24.0));
                                                    if ui
                                                        .add(full_btn)
                                                        .on_hover_text(
                                                            "Buka penuh jalur Pink agar kendaraan bisa antre kontinu dari Gate Tiket sampai Buffer Zone",
                                                        )
                                                        .clicked()
                                                        && !full_on
                                                    {
                                                        action_gate_live = Some((
                                                            anim.id,
                                                            GateLiveAction::SetPortConnectorMode {
                                                                mode: PortConnectorMode::AllowQueue,
                                                            },
                                                        ));
                                                    }
                                                });
                                                ui.add_space(3.0);
                                            }

                                            // Emergency Free Flow toggle (all barriers lifted)
                                            let ff_btn = egui::Button::new(
                                                egui::RichText::new(if is_ff {
                                                    "MATIKAN FREE FLOW (Palang Normal)"
                                                } else {
                                                    "BUKA SEMUA PALANG (Free Flow / Urai)"
                                                })
                                                .size(10.0)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                            )
                                            .fill(if is_ff {
                                                egui::Color32::from_rgb(14, 116, 144)
                                            } else {
                                                egui::Color32::from_rgb(161, 98, 7)
                                            })
                                            .min_size(egui::vec2(ui.available_width(), 22.0));
                                            if ui.add(ff_btn).clicked() {
                                                action_gate_live = Some((
                                                    anim.id,
                                                    GateLiveAction::SetFreeFlow { active: !is_ff },
                                                ));
                                            }

                                            // Stop / Resume Spawn toggle (drain queue to 0!)
                                            let is_sp_paused = tg_live
                                                .as_ref()
                                                .is_some_and(|s| s.spawn_paused);
                                            ui.add_space(3.0);
                                            let sp_btn = egui::Button::new(
                                                egui::RichText::new(if is_sp_paused {
                                                    "RESUME SPAWN (Munculkan Mobil)"
                                                } else {
                                                    "STOP SPAWN (Kuras Antrean)"
                                                })
                                                .size(10.0)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                            )
                                            .fill(if is_sp_paused {
                                                egui::Color32::from_rgb(5, 150, 105)
                                            } else {
                                                egui::Color32::from_rgb(185, 28, 28)
                                            })
                                            .min_size(egui::vec2(ui.available_width(), 22.0));
                                            if ui.add(sp_btn).clicked() {
                                                action_gate_live = Some((
                                                    anim.id,
                                                    GateLiveAction::SetSpawnPaused {
                                                        paused: !is_sp_paused,
                                                    },
                                                ));
                                            }

                                            // Per-booth live Open/Close pills + telemetry
                                            if let Some(ref st) = tg_live {
                                                ui.add_space(3.0);
                                                ui.horizontal_wrapped(|ui| {
                                                    for b in &st.booths {
                                                        let lbl = format!(
                                                            "{} ({})",
                                                            b.name, b.queued_count
                                                        );
                                                        let b_btn = egui::Button::new(
                                                            egui::RichText::new(lbl)
                                                                .size(9.5)
                                                                .strong()
                                                                .color(egui::Color32::WHITE),
                                                        )
                                                        .fill(if b.is_open {
                                                            egui::Color32::from_rgb(6, 95, 70)
                                                        } else {
                                                            egui::Color32::from_rgb(153, 27, 27)
                                                        })
                                                        .small();
                                                        if ui
                                                            .add(b_btn)
                                                            .on_hover_text(if b.is_open {
                                                                "Klik untuk TUTUP gardu ini (palang turun merah)"
                                                            } else {
                                                                "Klik untuk BUKA kembali gardu ini"
                                                            })
                                                            .clicked()
                                                        {
                                                            action_gate_live = Some((
                                                                anim.id,
                                                                GateLiveAction::SetBoothOpen {
                                                                    booth_idx: b.source_idx,
                                                                    is_open: !b.is_open,
                                                                },
                                                            ));
                                                        }
                                                    }
                                                });
                                                let telemetry = if st.is_port_buffer_mode {
                                                    let wave_tag = if st.port_connector_mode
                                                        == PortConnectorMode::KeepEmpty
                                                    {
                                                        if st.buffer_release_wave_active {
                                                            "  [ALIRKAN PINK]"
                                                        } else {
                                                            "  [TAHAN BUFFER]"
                                                        }
                                                    } else {
                                                        "  [ANTRE PINK]"
                                                    };
                                                    format!(
                                                        "Buffer: {}  •  Pink: {}  •  Lolos: {}  •  Total: {}{}{}",
                                                        st.buffer_queued_vehicles,
                                                        st.pink_vehicles,
                                                        st.total_passed,
                                                        st.total_vehicles,
                                                        wave_tag,
                                                        if st.spawn_blocked_backpressure {
                                                            "  [SPAWN PENUH]"
                                                        } else {
                                                            ""
                                                        }
                                                    )
                                                } else {
                                                    format!(
                                                        "Antre: {}  •  Lolos Gate: {}  •  Total: {}{}",
                                                        st.queued_vehicles,
                                                        st.total_passed,
                                                        st.total_vehicles,
                                                        if st.spawn_blocked_backpressure {
                                                            "  [PENDEKAT PENUH]"
                                                        } else {
                                                            ""
                                                        }
                                                    )
                                                };
                                                ui.label(
                                                    egui::RichText::new(telemetry)
                                                        .size(9.0)
                                                        .color(egui::Color32::from_rgb(
                                                            148, 163, 184,
                                                        )),
                                                );
                                            }
                                            ui.add_space(4.0);
                                        } else if is_traffic_boarding {
                                            if let Some(ref st) = tb_live {
                                                let col = if st.is_unloading {
                                                    egui::Color32::from_rgb(216, 180, 254)
                                                } else if st.boarding_special_phase {
                                                    egui::Color32::from_rgb(253, 224, 71)
                                                } else if st.boarding_open {
                                                    egui::Color32::from_rgb(125, 211, 252)
                                                } else {
                                                    egui::Color32::from_rgb(253, 224, 71)
                                                };
                                                ui.label(
                                                    egui::RichText::new(&st.phase_label)
                                                        .size(10.0)
                                                        .strong()
                                                        .color(col),
                                                );
                                                if st.current_capacity > 0 {
                                                    let frac = (st.current_occupancy as f32
                                                        / st.current_capacity as f32)
                                                        .clamp(0.0, 1.0);
                                                    ui.add(
                                                        egui::ProgressBar::new(frac)
                                                            .desired_height(8.0)
                                                            .fill(if st.is_unloading {
                                                                egui::Color32::from_rgb(168, 85, 247)
                                                            } else if st.boarding_special_phase {
                                                                egui::Color32::from_rgb(234, 179, 8)
                                                            } else if st.boarding_open {
                                                                egui::Color32::from_rgb(14, 165, 233)
                                                            } else {
                                                                egui::Color32::from_rgb(245, 158, 11)
                                                            }),
                                                    );
                                                }
                                                let (btn_txt, btn_act, btn_col) =
                                                    match st.target_mode {
                                                        BoardingTargetMode::Vessel
                                                            if st.is_unloading =>
                                                        {
                                                            (
                                                                "Selesaikan Bongkar -> Mulai Muat",
                                                                BoardingLiveAction::FinishUnloadEarly,
                                                                egui::Color32::from_rgb(126, 34, 206),
                                                            )
                                                        }
                                                        BoardingTargetMode::Vessel => (
                                                            "Berangkatkan Kapal Sekarang",
                                                            BoardingLiveAction::ForceDepartVessel,
                                                            egui::Color32::from_rgb(14, 116, 144),
                                                        ),
                                                        BoardingTargetMode::Building => (
                                                            "Kosongkan Slot Acak Sekarang",
                                                            BoardingLiveAction::ReleaseBuildingRandom,
                                                            egui::Color32::from_rgb(109, 40, 217),
                                                        ),
                                                    };
                                                let act_btn = egui::Button::new(
                                                    egui::RichText::new(btn_txt)
                                                        .size(10.0)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                )
                                                .fill(btn_col)
                                                .min_size(egui::vec2(ui.available_width(), 22.0));
                                                if ui.add(act_btn).clicked() {
                                                    action_boarding_live = Some((anim.id, btn_act));
                                                }
                                                ui.add_space(3.0);
                                                let sp_btn = egui::Button::new(
                                                    egui::RichText::new(if st.spawn_paused {
                                                        "RESUME SPAWN (Munculkan Mobil)"
                                                    } else {
                                                        "STOP SPAWN (Kuras Antrean)"
                                                    })
                                                    .size(10.0)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                                )
                                                .fill(if st.spawn_paused {
                                                    egui::Color32::from_rgb(5, 150, 105)
                                                } else {
                                                    egui::Color32::from_rgb(185, 28, 28)
                                                })
                                                .min_size(egui::vec2(ui.available_width(), 22.0));
                                                if ui.add(sp_btn).clicked() {
                                                    action_boarding_live = Some((
                                                        anim.id,
                                                        BoardingLiveAction::SetSpawnPaused {
                                                            paused: !st.spawn_paused,
                                                        },
                                                    ));
                                                }
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "Antre: {}  •  Muat Total: {}{}{}",
                                                        st.vehicles_waiting,
                                                        st.total_boarded,
                                                        if st.target_mode == BoardingTargetMode::Vessel {
                                                            format!(
                                                                "  •  Bongkar: {}  •  Kapal: {}",
                                                                st.total_unloaded, st.vessels_departed
                                                            )
                                                        } else {
                                                            String::new()
                                                        },
                                                        if st.spawn_paused {
                                                            "  [SPAWN STOP]"
                                                        } else {
                                                            ""
                                                        }
                                                    ))
                                                    .size(9.0)
                                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                                                );
                                            }
                                            ui.add_space(4.0);
                                        } else if is_traffic_link {
                                            if let Some(st) =
                                                state.traffic_link_live_status.get(&anim.id)
                                            {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} • {} di jalur • {} lewat{}{}",
                                                        st.mode.badge(),
                                                        st.active_vehicles,
                                                        st.total_transferred,
                                                        if st.yielding_at_crossing > 0 {
                                                            format!(
                                                                " • {} antre cross",
                                                                st.yielding_at_crossing
                                                            )
                                                        } else {
                                                            String::new()
                                                        },
                                                        if st.waiting_for_slot > 0 {
                                                            format!(
                                                                " • {} tunggu Biru",
                                                                st.waiting_for_slot
                                                            )
                                                        } else {
                                                            String::new()
                                                        }
                                                    ))
                                                    .size(9.5)
                                                    .color(egui::Color32::from_rgb(153, 246, 228)),
                                                );
                                            }
                                            ui.add_space(4.0);
                                        } else if is_traffic_port {
                                            if let Some(ref st) = tp_live {
                                                ui.horizontal(|ui| {
                                                    let w3 = ((ui.available_width() - 8.0) / 3.0)
                                                        .floor()
                                                        .max(54.0);
                                                    for al in PortAlertStatus::ALL {
                                                        let active = st.alert_status == *al;
                                                        let col = match al {
                                                            PortAlertStatus::Hijau => {
                                                                egui::Color32::from_rgb(5, 150, 105)
                                                            }
                                                            PortAlertStatus::Kuning => {
                                                                egui::Color32::from_rgb(202, 138, 4)
                                                            }
                                                            PortAlertStatus::Merah => {
                                                                egui::Color32::from_rgb(185, 28, 28)
                                                            }
                                                        };
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    egui::RichText::new(
                                                                        al.short_label(),
                                                                    )
                                                                    .size(9.5)
                                                                    .strong()
                                                                    .color(egui::Color32::WHITE),
                                                                )
                                                                .fill(if active {
                                                                    col
                                                                } else {
                                                                    egui::Color32::from_rgb(
                                                                        30, 41, 59,
                                                                    )
                                                                })
                                                                .min_size(egui::vec2(w3, 21.0)),
                                                            )
                                                            .clicked()
                                                        {
                                                            action_port_live = Some((
                                                                anim.id,
                                                                PortLiveAction::SetAlertStatus {
                                                                    status: *al,
                                                                },
                                                            ));
                                                        }
                                                    }
                                                });
                                                ui.add_space(3.0);

                                                let w2 = ((ui.available_width()
                                                    - ui.spacing().item_spacing.x)
                                                    * 0.5)
                                                    .floor()
                                                    .max(60.0);
                                                ui.horizontal(|ui| {
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                egui::RichText::new(
                                                                    if st.spawn_paused {
                                                                        "RESUME SPAWN"
                                                                    } else {
                                                                        "STOP SPAWN"
                                                                    },
                                                                )
                                                                .size(9.5)
                                                                .strong()
                                                                .color(egui::Color32::WHITE),
                                                            )
                                                            .fill(if st.spawn_paused {
                                                                egui::Color32::from_rgb(5, 150, 105)
                                                            } else {
                                                                egui::Color32::from_rgb(185, 28, 28)
                                                            })
                                                            .min_size(egui::vec2(w2, 21.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        action_port_live = Some((
                                                            anim.id,
                                                            PortLiveAction::SetSpawnPaused {
                                                                paused: !st.spawn_paused,
                                                            },
                                                        ));
                                                    }
                                                    if ui
                                                        .add(
                                                            egui::Button::new(
                                                                egui::RichText::new(
                                                                    if st.weather_hold {
                                                                        "BUKA PELAYARAN"
                                                                    } else {
                                                                        "CUACA BURUK"
                                                                    },
                                                                )
                                                                .size(9.5)
                                                                .strong()
                                                                .color(egui::Color32::WHITE),
                                                            )
                                                            .fill(if st.weather_hold {
                                                                egui::Color32::from_rgb(
                                                                    14, 116, 144,
                                                                )
                                                            } else {
                                                                egui::Color32::from_rgb(71, 85, 105)
                                                            })
                                                            .min_size(egui::vec2(w2, 21.0)),
                                                        )
                                                        .clicked()
                                                    {
                                                        action_port_live = Some((
                                                            anim.id,
                                                            PortLiveAction::SetWeatherHold {
                                                                active: !st.weather_hold,
                                                            },
                                                        ));
                                                    }
                                                });
                                                ui.add_space(3.0);

                                                if ui
                                                    .add(
                                                        egui::Button::new(
                                                            egui::RichText::new(
                                                                if st.gate_free_flow {
                                                                    "GATE: FREE FLOW AKTIF (Klik Matikan)"
                                                                } else {
                                                                    "GATE: FREE FLOW (Angkat Semua Palang)"
                                                                },
                                                            )
                                                            .size(9.5)
                                                            .strong()
                                                            .color(egui::Color32::WHITE),
                                                        )
                                                        .fill(if st.gate_free_flow {
                                                            egui::Color32::from_rgb(202, 138, 4)
                                                        } else {
                                                            egui::Color32::from_rgb(51, 65, 85)
                                                        })
                                                        .min_size(egui::vec2(
                                                            ui.available_width(),
                                                            20.0,
                                                        )),
                                                    )
                                                    .clicked()
                                                {
                                                    action_port_live = Some((
                                                        anim.id,
                                                        PortLiveAction::SetGateFreeFlow {
                                                            active: !st.gate_free_flow,
                                                        },
                                                    ));
                                                }

                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "Z1:{} • Gate:{} • Dermaga:{} • Muat:{} • Bongkar:{}",
                                                        st.zone1_vehicles,
                                                        st.zone2_vehicles,
                                                        st.zone3_vehicles,
                                                        st.total_boarded,
                                                        st.total_unloaded,
                                                    ))
                                                    .size(9.0)
                                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                                                );

                                                for b in &st.berths {
                                                    ui.horizontal(|ui| {
                                                        let b_col = if !b.is_open {
                                                            egui::Color32::from_rgb(248, 113, 113)
                                                        } else if b.is_unloading {
                                                            egui::Color32::from_rgb(192, 132, 252)
                                                        } else {
                                                            egui::Color32::from_rgb(56, 189, 248)
                                                        };
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{}: {} ({}/{}) Q:{}",
                                                                b.name,
                                                                b.vessel_phase,
                                                                if b.is_unloading {
                                                                    b.unloaded_count
                                                                } else {
                                                                    b.boarded_count
                                                                },
                                                                if b.is_unloading {
                                                                    b.unload_target
                                                                } else {
                                                                    b.vessel_capacity
                                                                },
                                                                b.waiting_count
                                                            ))
                                                            .size(9.0)
                                                            .color(b_col),
                                                        );
                                                        ui.with_layout(
                                                            egui::Layout::right_to_left(
                                                                egui::Align::Center,
                                                            ),
                                                            |ui| {
                                                                if ui
                                                                    .small_button(if b.is_open {
                                                                        "Tutup"
                                                                    } else {
                                                                        "Buka"
                                                                    })
                                                                    .clicked()
                                                                {
                                                                    action_port_live = Some((
                                                                        anim.id,
                                                                        PortLiveAction::SetBerthOpen {
                                                                            berth_idx: b.source_idx,
                                                                            is_open: !b.is_open,
                                                                        },
                                                                    ));
                                                                }
                                                                if b.is_unloading
                                                                    && ui
                                                                        .small_button("Sls Bkr")
                                                                        .clicked()
                                                                {
                                                                    action_port_live = Some((
                                                                        anim.id,
                                                                        PortLiveAction::FinishBerthUnloadEarly {
                                                                            berth_idx: b.source_idx,
                                                                        },
                                                                    ));
                                                                } else if ui
                                                                    .small_button("Brgkt")
                                                                    .clicked()
                                                                {
                                                                    action_port_live = Some((
                                                                        anim.id,
                                                                        PortLiveAction::ForceDepartBerthVessel {
                                                                            berth_idx: b.source_idx,
                                                                        },
                                                                    ));
                                                                }
                                                            },
                                                        );
                                                    });
                                                }
                                            }
                                            ui.add_space(4.0);
                                        } else if is_traffic_staging
                                            && let Some(ref st) = tst_live
                                        {
                                            if st.is_filter_bypass {
                                                let green_txt = if st.green_free_flow {
                                                    format!(
                                                        "Hijau LANCAR (Lepas • Keluar: {})",
                                                        st.total_exited_green
                                                    )
                                                } else if st.green_is_draining {
                                                    format!(
                                                        "Hijau BUKA (lepas gelombang • Keluar: {})",
                                                        st.total_exited_green
                                                    )
                                                } else if st.green_pause_remaining_sec > 0.05 {
                                                    format!(
                                                        "Hijau TAHAN ({:.1}s • Keluar: {})",
                                                        st.green_pause_remaining_sec,
                                                        st.total_exited_green
                                                    )
                                                } else {
                                                    format!(
                                                        "Hijau TAHAN (tunggu mobil • Keluar: {})",
                                                        st.total_exited_green
                                                    )
                                                };
                                                let pink_txt = if st.pink_free_flow {
                                                    format!(
                                                        "Pink LANCAR (Lepas • Keluar: {})",
                                                        st.total_exited_pink
                                                    )
                                                } else if st.exit_is_draining {
                                                    format!(
                                                        "Pink BUKA ({}/{} • Keluar: {})",
                                                        st.exit_batch_done,
                                                        st.exit_batch_target,
                                                        st.total_exited_pink
                                                    )
                                                } else if st.exit_waiting_first_vehicle {
                                                    format!(
                                                        "Pink TAHAN (tunggu mobil • Keluar: {})",
                                                        st.total_exited_pink
                                                    )
                                                } else {
                                                    format!(
                                                        "Pink TAHAN ({:.1}s • Keluar: {})",
                                                        st.exit_pause_remaining_sec,
                                                        st.total_exited_pink
                                                    )
                                                };
                                                ui.label(
                                                    egui::RichText::new(green_txt)
                                                        .size(9.5)
                                                        .strong()
                                                        .color(if st.green_free_flow || st.green_is_draining {
                                                            egui::Color32::from_rgb(110, 231, 183)
                                                        } else {
                                                            egui::Color32::from_rgb(253, 230, 138)
                                                        }),
                                                );
                                                ui.label(
                                                    egui::RichText::new(pink_txt)
                                                        .size(9.5)
                                                        .strong()
                                                        .color(if st.pink_free_flow || st.exit_is_draining {
                                                            egui::Color32::from_rgb(249, 168, 212)
                                                        } else {
                                                            egui::Color32::from_rgb(253, 230, 138)
                                                        }),
                                                );
                                                ui.add_space(3.0);
                                                ui.horizontal(|ui| {
                                                    let gap = ui.spacing().item_spacing.x;
                                                    let w = ((ui.available_width() - gap) * 0.5)
                                                        .floor()
                                                        .max(60.0);
                                                    let g_btn = egui::Button::new(
                                                        egui::RichText::new(if st.green_free_flow {
                                                            "HIJAU: LANCAR"
                                                        } else {
                                                            "HIJAU: TAHAN"
                                                        })
                                                        .size(9.5)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                    )
                                                    .fill(if st.green_free_flow {
                                                        egui::Color32::from_rgb(5, 150, 105)
                                                    } else {
                                                        egui::Color32::from_rgb(180, 83, 9)
                                                    })
                                                    .min_size(egui::vec2(w, 22.0));
                                                    if ui
                                                        .add(g_btn)
                                                        .on_hover_text(
                                                            "Toggle tahan macet vs lepas lancar di ujung Garis Hijau (Bypass)",
                                                        )
                                                        .clicked()
                                                    {
                                                        action_staging_live = Some((
                                                            anim.id,
                                                            StagingLiveAction::SetGreenFreeFlow {
                                                                active: !st.green_free_flow,
                                                            },
                                                        ));
                                                    }
                                                    let p_btn = egui::Button::new(
                                                        egui::RichText::new(if st.pink_free_flow {
                                                            "PINK: LANCAR"
                                                        } else {
                                                            "PINK: TAHAN"
                                                        })
                                                        .size(9.5)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                    )
                                                    .fill(if st.pink_free_flow {
                                                        egui::Color32::from_rgb(219, 39, 119)
                                                    } else {
                                                        egui::Color32::from_rgb(180, 83, 9)
                                                    })
                                                    .min_size(egui::vec2(w, 22.0));
                                                    if ui
                                                        .add(p_btn)
                                                        .on_hover_text(
                                                            "Toggle tahan macet vs lepas lancar di ujung Garis Pink (Akhir Buffer)",
                                                        )
                                                        .clicked()
                                                    {
                                                        action_staging_live = Some((
                                                            anim.id,
                                                            StagingLiveAction::SetPinkFreeFlow {
                                                                active: !st.pink_free_flow,
                                                            },
                                                        ));
                                                    }
                                                });
                                                ui.add_space(3.0);
                                                let sp_btn = egui::Button::new(
                                                    egui::RichText::new(if st.spawn_paused {
                                                        "RESUME SPAWN (Munculkan Mobil)"
                                                    } else {
                                                        "STOP SPAWN (Kuras Antrean)"
                                                    })
                                                    .size(10.0)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                                )
                                                .fill(if st.spawn_paused {
                                                    egui::Color32::from_rgb(5, 150, 105)
                                                } else {
                                                    egui::Color32::from_rgb(185, 28, 28)
                                                })
                                                .min_size(egui::vec2(ui.available_width(), 22.0));
                                                if ui.add(sp_btn).clicked() {
                                                    action_staging_live = Some((
                                                        anim.id,
                                                        StagingLiveAction::SetSpawnPaused {
                                                            paused: !st.spawn_paused,
                                                        },
                                                    ));
                                                }
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "Giliran Biru->Pink: {} ({}/{})",
                                                        st.rr_23_lane_name,
                                                        st.rr_23_sent_in_turn,
                                                        st.rr_23_batch_size,
                                                    ))
                                                    .size(9.5)
                                                    .color(egui::Color32::from_rgb(147, 197, 253)),
                                                );
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "Oranye:{} | Hijau:{} | Biru:{} | Pink:{}{}",
                                                        st.count_12,
                                                        st.count_bypass,
                                                        st.count_23,
                                                        st.count_67,
                                                        if st.spawn_blocked_backpressure {
                                                            "  [SPAWN PENUH]"
                                                        } else {
                                                            ""
                                                        }
                                                    ))
                                                    .size(9.0)
                                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                                                );
                                                ui.add_space(4.0);
                                            } else {
                                                let gate_txt = if st.pink_free_flow {
                                                    format!(
                                                        "Gate 7 LANCAR (Lepas • Keluar: {})",
                                                        st.total_exited_pink
                                                    )
                                                } else if st.exit_is_draining {
                                                    format!(
                                                        "Gate 7 BUKA ({}/{} keluar • Total: {})",
                                                        st.exit_batch_done,
                                                        st.exit_batch_target,
                                                        st.total_exited_pink
                                                    )
                                                } else if st.exit_waiting_first_vehicle {
                                                    format!(
                                                        "Gate 7 TAHAN (menunggu mobil tiba • Total: {})",
                                                        st.total_exited_pink
                                                    )
                                                } else {
                                                    format!(
                                                        "Gate 7 TAHAN ({:.1}s lagi • Total: {})",
                                                        st.exit_pause_remaining_sec,
                                                        st.total_exited_pink
                                                    )
                                                };
                                                ui.label(
                                                    egui::RichText::new(gate_txt)
                                                        .size(10.0)
                                                        .strong()
                                                        .color(if st.pink_free_flow || st.exit_is_draining {
                                                            egui::Color32::from_rgb(110, 231, 183)
                                                        } else {
                                                            egui::Color32::from_rgb(253, 230, 138)
                                                        }),
                                                );
                                                if st.has_bypass {
                                                    let green_txt = if st.green_free_flow {
                                                        format!(
                                                            "Hijau LANCAR (Lepas • Keluar: {})",
                                                            st.total_exited_green
                                                        )
                                                    } else if st.green_is_draining {
                                                        format!(
                                                            "Hijau BUKA (lepas gelombang • Keluar: {})",
                                                            st.total_exited_green
                                                        )
                                                    } else if st.green_pause_remaining_sec > 0.05 {
                                                        format!(
                                                            "Hijau TAHAN ({:.1}s • Keluar: {})",
                                                            st.green_pause_remaining_sec,
                                                            st.total_exited_green
                                                        )
                                                    } else {
                                                        format!(
                                                            "Hijau TAHAN (tunggu mobil • Keluar: {})",
                                                            st.total_exited_green
                                                        )
                                                    };
                                                    ui.label(
                                                        egui::RichText::new(green_txt)
                                                            .size(9.5)
                                                            .strong()
                                                            .color(if st.green_free_flow || st.green_is_draining {
                                                                egui::Color32::from_rgb(110, 231, 183)
                                                            } else {
                                                                egui::Color32::from_rgb(253, 230, 138)
                                                            }),
                                                    );
                                                }
                                                ui.add_space(3.0);
                                                if st.has_bypass {
                                                    ui.horizontal(|ui| {
                                                        let gap = ui.spacing().item_spacing.x;
                                                        let w = ((ui.available_width() - gap) * 0.5)
                                                            .floor()
                                                            .max(60.0);
                                                        let p_btn = egui::Button::new(
                                                            egui::RichText::new(if st.pink_free_flow {
                                                                "TITIK 7: LANCAR"
                                                            } else {
                                                                "TITIK 7: TAHAN"
                                                            })
                                                            .size(9.5)
                                                            .strong()
                                                            .color(egui::Color32::WHITE),
                                                        )
                                                        .fill(if st.pink_free_flow {
                                                            egui::Color32::from_rgb(126, 34, 206)
                                                        } else {
                                                            egui::Color32::from_rgb(180, 83, 9)
                                                        })
                                                        .min_size(egui::vec2(w, 22.0));
                                                        if ui
                                                            .add(p_btn)
                                                            .on_hover_text(
                                                                "Switch live ujung macet Titik 7: TAHAN <-> LANCAR",
                                                            )
                                                            .clicked()
                                                        {
                                                            action_staging_live = Some((
                                                                anim.id,
                                                                StagingLiveAction::SetPinkFreeFlow {
                                                                    active: !st.pink_free_flow,
                                                                },
                                                            ));
                                                        }
                                                        let g_btn = egui::Button::new(
                                                            egui::RichText::new(if st.green_free_flow {
                                                                "HIJAU: LANCAR"
                                                            } else {
                                                                "HIJAU: TAHAN"
                                                            })
                                                            .size(9.5)
                                                            .strong()
                                                            .color(egui::Color32::WHITE),
                                                        )
                                                        .fill(if st.green_free_flow {
                                                            egui::Color32::from_rgb(5, 150, 105)
                                                        } else {
                                                            egui::Color32::from_rgb(180, 83, 9)
                                                        })
                                                        .min_size(egui::vec2(w, 22.0));
                                                        if ui
                                                            .add(g_btn)
                                                            .on_hover_text(
                                                                "Switch live ujung macet Garis Hijau: TAHAN <-> LANCAR",
                                                            )
                                                            .clicked()
                                                        {
                                                            action_staging_live = Some((
                                                                anim.id,
                                                                StagingLiveAction::SetGreenFreeFlow {
                                                                    active: !st.green_free_flow,
                                                                },
                                                            ));
                                                        }
                                                    });
                                                } else {
                                                    let p_btn = egui::Button::new(
                                                        egui::RichText::new(if st.pink_free_flow {
                                                            "TITIK 7: LANCAR (Lepas Macet)"
                                                        } else {
                                                            "TITIK 7: TAHAN (Mode Macet)"
                                                        })
                                                        .size(10.0)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                    )
                                                    .fill(if st.pink_free_flow {
                                                        egui::Color32::from_rgb(5, 150, 105)
                                                    } else {
                                                        egui::Color32::from_rgb(180, 83, 9)
                                                    })
                                                    .min_size(egui::vec2(ui.available_width(), 22.0));
                                                    if ui
                                                        .add(p_btn)
                                                        .on_hover_text(
                                                            "Switch live ujung macet Titik 7: TAHAN (tahan per gelombang) <-> LANCAR (lepas bebas)",
                                                        )
                                                        .clicked()
                                                    {
                                                        action_staging_live = Some((
                                                            anim.id,
                                                            StagingLiveAction::SetPinkFreeFlow {
                                                                active: !st.pink_free_flow,
                                                            },
                                                        ));
                                                    }
                                                }
                                                ui.add_space(3.0);
                                                let sp_btn = egui::Button::new(
                                                    egui::RichText::new(if st.spawn_paused {
                                                        "RESUME SPAWN (Munculkan Mobil)"
                                                    } else {
                                                        "STOP SPAWN (Kuras Antrean)"
                                                    })
                                                    .size(10.0)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                                )
                                                .fill(if st.spawn_paused {
                                                    egui::Color32::from_rgb(5, 150, 105)
                                                } else {
                                                    egui::Color32::from_rgb(185, 28, 28)
                                                })
                                                .min_size(egui::vec2(ui.available_width(), 22.0));
                                                if ui.add(sp_btn).clicked() {
                                                    action_staging_live = Some((
                                                        anim.id,
                                                        StagingLiveAction::SetSpawnPaused {
                                                            paused: !st.spawn_paused,
                                                        },
                                                    ));
                                                }
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "Giliran 2-3: {} ({}/{})  •  5-6: {} ({}/{})",
                                                        st.rr_23_lane_name,
                                                        st.rr_23_sent_in_turn,
                                                        st.rr_23_batch_size,
                                                        st.rr_56_lane_name,
                                                        st.rr_56_sent_in_turn,
                                                        st.rr_56_batch_size
                                                    ))
                                                    .size(9.5)
                                                    .color(egui::Color32::from_rgb(216, 180, 254)),
                                                );
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "1-2:{} | 2-3:{} | 3-4:{} | 4-5:{} | 5-6:{} | 6-7:{}{}{}",
                                                        st.count_12,
                                                        st.count_23,
                                                        st.count_34_crossing,
                                                        st.count_45,
                                                        st.count_56,
                                                        st.count_67,
                                                        if st.has_bypass {
                                                            format!(" | Hijau:{}", st.count_bypass)
                                                        } else {
                                                            String::new()
                                                        },
                                                        if st.spawn_blocked_backpressure {
                                                            "  [PENDEKAT PENUH]"
                                                        } else {
                                                            ""
                                                        }
                                                    ))
                                                    .size(9.0)
                                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                                                );
                                                ui.add_space(4.0);
                                            }
                                        }
                                        ui.columns(2, |cols| {
                                            let pause_btn = egui::Button::new(
                                                egui::RichText::new("Pause")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(egui::Color32::from_rgb(180, 83, 9))
                                            .min_size(egui::vec2(cols[0].available_width(), 28.0));
                                            if cols[0]
                                                .add(pause_btn)
                                                .on_hover_text(
                                                    "Jeda animasi di posisi terakhir dan kembalikan unit ke Idle",
                                                )
                                                .clicked()
                                            {
                                                action_pause = Some(anim.id);
                                            }

                                            let stop_btn = egui::Button::new(
                                                egui::RichText::new("Stop")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(egui::Color32::from_rgb(185, 28, 28))
                                            .min_size(egui::vec2(cols[1].available_width(), 28.0));
                                            if cols[1]
                                                .add(stop_btn)
                                                .on_hover_text(
                                                    "Hentikan animasi & kembalikan unit ke titik awal rute (Idle)",
                                                )
                                                .clicked()
                                            {
                                                action_stop = Some(anim.id);
                                            }
                                        });
                                    }
                                    AnimRunStatus::Paused => {
                                        ui.columns(2, |cols| {
                                            let resume_btn = egui::Button::new(
                                                egui::RichText::new("Resume")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(egui::Color32::from_rgb(5, 150, 105))
                                            .min_size(egui::vec2(cols[0].available_width(), 28.0));
                                            if cols[0]
                                                .add(resume_btn)
                                                .on_hover_text(
                                                    "Lanjutkan perjalanan dari posisi terakhir (Walk)",
                                                )
                                                .clicked()
                                            {
                                                action_resume = Some(anim.id);
                                            }

                                            let stop_btn = egui::Button::new(
                                                egui::RichText::new("Stop")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(egui::Color32::from_rgb(185, 28, 28))
                                            .min_size(egui::vec2(cols[1].available_width(), 28.0));
                                            if cols[1]
                                                .add(stop_btn)
                                                .on_hover_text(
                                                    "Hentikan animasi & kembalikan unit ke titik awal rute (Idle)",
                                                )
                                                .clicked()
                                            {
                                                action_stop = Some(anim.id);
                                            }
                                        });
                                    }
                                    AnimRunStatus::Finished => {
                                        ui.columns(2, |cols| {
                                            let replay_btn = egui::Button::new(
                                                egui::RichText::new("Play")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(egui::Color32::from_rgb(5, 150, 105))
                                            .min_size(egui::vec2(cols[0].available_width(), 28.0));
                                            if cols[0]
                                                .add(replay_btn)
                                                .on_hover_text("Jalankan lagi dari titik awal")
                                                .clicked()
                                            {
                                                action_play = Some(anim.id);
                                            }

                                            let stop_btn = egui::Button::new(
                                                egui::RichText::new("Stop")
                                                    .size(11.5)
                                                    .strong()
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(egui::Color32::from_rgb(185, 28, 28))
                                            .min_size(egui::vec2(cols[1].available_width(), 28.0));
                                            if cols[1]
                                                .add(stop_btn)
                                                .on_hover_text(
                                                    "Kembalikan unit ke titik awal rute (Idle)",
                                                )
                                                .clicked()
                                            {
                                                action_stop = Some(anim.id);
                                            }
                                        });
                                    }
                                }
                            });
                        ui.add_space(6.0);
                    }
                });

            // Apply deferred playback commands (broadcast ONLY in Tactical Live!)
            if let Some(aid) = action_play {
                playback.play_anim(aid);
                broadcast_tactical_anim_cmd(
                    state,
                    ws,
                    "play_anim",
                    Some(aid),
                    false,
                    playback.speed_multiplier,
                );
            } else if let Some(aid) = action_pause {
                playback.pause_anim_tree(aid, &state.anims);
                broadcast_tactical_anim_cmd(
                    state,
                    ws,
                    "pause_anim",
                    Some(aid),
                    false,
                    playback.speed_multiplier,
                );
            } else if let Some(aid) = action_resume {
                playback.resume_anim_tree(aid, &state.anims);
                broadcast_tactical_anim_cmd(
                    state,
                    ws,
                    "play_anim",
                    Some(aid),
                    false,
                    playback.speed_multiplier,
                );
            } else if let Some(aid) = action_stop {
                playback.stop_anim_tree(aid, &state.anims);
                broadcast_tactical_anim_cmd(
                    state,
                    ws,
                    "stop_anim",
                    Some(aid),
                    false,
                    playback.speed_multiplier,
                );
            } else if let Some(aid) = action_queue_clear {
                if let Some(trig_sec) = playback.trigger_queue_clearance(aid, None) {
                    broadcast_tactical_queue_clear_cmd(state, ws, aid, trig_sec);
                }
            } else if let Some((aid, act)) = action_queue_manual {
                if let Some(trig_sec) = playback.push_queue_manual_action(aid, act, None) {
                    broadcast_tactical_queue_manual_cmd(state, ws, aid, act, trig_sec);
                }
            } else if let Some((aid, is_div)) = action_diversion_toggle {
                if let Some(trig_sec) = playback.push_diversion_toggle(aid, is_div, None) {
                    broadcast_tactical_diversion_toggle_cmd(state, ws, aid, is_div, trig_sec);
                }
            } else if let Some((aid, act)) = action_corridor_live {
                if let Some(trig_sec) = playback.push_corridor_action(aid, act, None) {
                    broadcast_tactical_corridor_action_cmd(state, ws, aid, act, trig_sec);
                }
            } else if let Some((aid, act)) = action_staging_live {
                if let Some(trig_sec) = playback.push_staging_action(aid, act, None) {
                    broadcast_tactical_staging_action_cmd(state, ws, aid, act, trig_sec);
                }
            } else if let Some((aid, act)) = action_gate_live {
                if let Some(trig_sec) = playback.push_gate_action(aid, act, None) {
                    broadcast_tactical_gate_action_cmd(state, ws, aid, act, trig_sec);
                }
            } else if let Some((aid, act)) = action_boarding_live {
                if let Some(trig_sec) = playback.push_boarding_action(aid, act, None) {
                    broadcast_tactical_boarding_action_cmd(state, ws, aid, act, trig_sec);
                }
            } else if let Some((aid, act)) = action_port_live {
                if let Some(trig_sec) = playback.push_port_action(aid, act, None) {
                    broadcast_tactical_port_action_cmd(state, ws, aid, act, trig_sec);
                }
            }

            if let Some((lng, lat)) = fly_to {
                let local = state.geo_anchor.lng_lat_alt_to_local(lng, lat, 0.0);
                tcam.target_local = bevy::math::Vec2::new(local[0], local[2]);
            }
        })
        .response
        .rect
        .width()
}

pub(super) fn draw_card_progress_bar(ui: &mut egui::Ui, status: AnimRunStatus, progress: f32) {
    let bar_h = 5.0;
    let (bar_rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), bar_h),
        egui::Sense::hover(),
    );
    let painter = ui.painter();
    painter.rect_filled(bar_rect, 2.5, egui::Color32::from_rgb(12, 18, 30));
    if progress > 0.0 {
        let fill_w = (bar_rect.width() * progress.clamp(0.0, 1.0)).max(4.0);
        let fill_rect = egui::Rect::from_min_size(bar_rect.min, egui::vec2(fill_w, bar_h));
        let color = match status {
            AnimRunStatus::Playing => egui::Color32::from_rgb(16, 185, 129),
            AnimRunStatus::Paused => egui::Color32::from_rgb(245, 158, 11),
            _ => egui::Color32::from_rgb(56, 189, 248),
        };
        painter.rect_filled(fill_rect, 2.5, color);
    }
}

fn draw_tactical_skenario_tab(
    ui: &mut egui::Ui,
    state: &mut AppState,
    playback: &mut PlaybackState,
    play_rts: &mut PlayRtsState,
    api: &ApiClientBridge,
    ws: &WsClientBridge,
) {
    let active_sk_opt = state.active_skenario.clone();
    let op_name = if !state.tactical_page.active_operasi_name.is_empty() {
        state.tactical_page.active_operasi_name.clone()
    } else {
        active_sk_opt
            .as_ref()
            .and_then(|s| s.operasi_name.clone())
            .unwrap_or_else(|| "Operasi Aktif".to_string())
    };
    let can_big = state.can_control_active_big_screen();

    egui::Frame::new()
        .fill(egui::Color32::from_rgb(18, 28, 44))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(38, 52, 74)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(format!("Operasi: {op_name}"))
                    .size(12.0)
                    .strong()
                    .color(egui::Color32::WHITE),
            );
            ui.add_space(4.0);
            if let Some(active_sk) = &active_sk_opt {
                ui.horizontal(|ui| {
                    let reload_btn = egui::Button::new(
                        egui::RichText::new(if can_big {
                            "Reload Skenario (+ Layar Besar)"
                        } else {
                            "Reload Skenario"
                        })
                        .size(11.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(180, 83, 9))
                    .min_size(egui::vec2(ui.available_width(), 26.0));
                    if ui
                        .add(reload_btn)
                        .on_hover_text(if can_big {
                            "Muat ulang data skenario terbaru dari server dan sinkronkan reload ke Layar Besar & peserta lain"
                        } else {
                            "Muat ulang data skenario terbaru dari server"
                        })
                        .clicked()
                    {
                        play_rts.reset_all();
                        let siblings = state.tactical_page.active_operasi_skenarios.clone();
                        open_tactical_skenario(
                            state,
                            playback,
                            api,
                            active_sk,
                            op_name.clone(),
                            siblings,
                            if can_big {
                                Some("reload_skenario")
                            } else {
                                None
                            },
                        );
                    }
                });
            }
        });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    let siblings = state.tactical_page.active_operasi_skenarios.clone();
    let active_id = active_sk_opt.as_ref().map(|s| s.id);
    let mut switch_to: Option<twg_shared::models::Skenario> = None;
    let mut send_big_only: Option<twg_shared::models::Skenario> = None;

    egui::ScrollArea::vertical()
        .id_salt("play_panel_skenarios_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if siblings.is_empty() {
                ui.label(
                    egui::RichText::new("Belum ada daftar skenario lain di operasi ini.")
                        .size(11.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                );
                return;
            }

            for sk in &siblings {
                let is_active = active_id == Some(sk.id);
                let sk_can_big = state.can_control_skenario_big_screen(sk);
                egui::Frame::new()
                    .fill(if is_active {
                        egui::Color32::from_rgb(12, 54, 48)
                    } else {
                        egui::Color32::from_rgb(20, 29, 44)
                    })
                    .stroke(egui::Stroke::new(
                        1.2,
                        if is_active {
                            egui::Color32::from_rgb(16, 185, 129)
                        } else {
                            egui::Color32::from_rgb(44, 58, 82)
                        },
                    ))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(&sk.name)
                                    .size(12.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            );
                            if is_active {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("AKTIF")
                                                .size(9.5)
                                                .strong()
                                                .color(egui::Color32::from_rgb(110, 231, 183)),
                                        );
                                    },
                                );
                            }
                        });
                        ui.label(
                            egui::RichText::new(format!(
                                "{} unit  •  {} animasi",
                                sk.marker_count, sk.anim_count
                            ))
                            .size(10.5)
                            .color(egui::Color32::from_rgb(148, 163, 184)),
                        );
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            let btn_label = if is_active {
                                "Reload"
                            } else if sk_can_big {
                                "Buka (+ Layar Besar)"
                            } else {
                                "Buka Skenario"
                            };
                            let open_btn = egui::Button::new(
                                egui::RichText::new(btn_label)
                                    .size(11.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if is_active {
                                egui::Color32::from_rgb(180, 83, 9)
                            } else {
                                egui::Color32::from_rgb(5, 150, 105)
                            });
                            if ui.add(open_btn).clicked() {
                                switch_to = Some(sk.clone());
                            }
                            if is_active && sk_can_big && !state.offline_preview {
                                let push_btn = egui::Button::new(
                                    egui::RichText::new("Kirim Layar Besar")
                                        .size(10.5)
                                        .color(egui::Color32::from_rgb(254, 240, 138)),
                                )
                                .fill(egui::Color32::from_rgb(113, 63, 18));
                                if ui.add(push_btn).clicked() {
                                    send_big_only = Some(sk.clone());
                                }
                            }
                        });
                    });
                ui.add_space(6.0);
            }
        });

    if let Some(sk) = switch_to {
        let is_reload = active_id == Some(sk.id);
        let sk_can_big = state.can_control_skenario_big_screen(&sk);
        play_rts.reset_all();
        open_tactical_skenario(
            state,
            playback,
            api,
            &sk,
            op_name,
            siblings,
            if sk_can_big {
                Some(if is_reload {
                    "reload_skenario"
                } else {
                    "load_skenario"
                })
            } else {
                None
            },
        );
    } else if let Some(sk) = send_big_only {
        ws.send(WsOutCommand::SendCommand(TacticalCommand {
            operasi_id: sk.operasi_id,
            skenario_id: sk.id,
            marker_id: None,
            command: "reload_skenario".to_string(),
            payload: serde_json::json!({ "skenario_name": sk.name }),
            save_history: false,
        }));
        state.status_banner = Some(format!(
            "Skenario '{}' dikirim / di-reload ke Layar Besar.",
            sk.name
        ));
    }
}

fn draw_cat_pill(
    ui: &mut egui::Ui,
    label: &str,
    active: bool,
    target: &mut Option<AnimCategory>,
    value: Option<AnimCategory>,
) {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .size(10.5)
            .strong()
            .color(if active {
                egui::Color32::WHITE
            } else {
                egui::Color32::from_rgb(148, 163, 184)
            }),
    )
    .fill(if active {
        egui::Color32::from_rgb(14, 116, 144)
    } else {
        egui::Color32::from_rgb(20, 29, 44)
    })
    .corner_radius(4.0)
    .min_size(egui::vec2(0.0, 22.0));
    if ui.add(btn).clicked() {
        *target = value;
    }
}

fn anim_matches_play_search(
    anim: &twg_shared::models::Anim,
    all_anims: &[twg_shared::models::Anim],
    markers: &[twg_shared::models::Marker],
    query_lower: &str,
) -> bool {
    if query_lower.is_empty() {
        return true;
    }

    let mut haystack = String::with_capacity(128);
    haystack.push_str(&anim.name);
    haystack.push(' ');
    haystack.push_str(&anim.anim_type);
    haystack.push(' ');
    haystack.push_str(AnimCategory::from_anim_type(&anim.anim_type).label());

    if let Some(kind) = shoot_anim_kind(anim) {
        haystack.push(' ');
        haystack.push_str(kind.label());
        haystack.push(' ');
        haystack.push_str(kind.short_tag());
    } else if is_particle_anim(anim) {
        let cfg = parse_particle_anim_config(anim);
        haystack.push(' ');
        haystack.push_str(cfg.kind.label());
        haystack.push(' ');
        haystack.push_str(cfg.kind.short_tag());
    } else if is_group_anim(anim) {
        let cfg = parse_group_anim_config(anim);
        haystack.push_str(" grup combine sequence bareng berurutan ");
        haystack.push_str(cfg.mode.label());
        haystack.push(' ');
        haystack.push_str(cfg.mode.short_tag());
        for it in &cfg.items {
            if let Some(child) = all_anims.iter().find(|x| x.id == it.anim_id) {
                haystack.push(' ');
                haystack.push_str(&child.name);
            }
        }
    } else if is_spawn_hide_anim(anim) {
        let cfg = parse_spawn_hide_config(anim);
        haystack.push_str(" spawn hide muncul sembunyi ");
        haystack.push_str(cfg.action.label());
        haystack.push(' ');
        haystack.push_str(cfg.action.short_tag());
        haystack.push(' ');
        haystack.push_str(cfg.transition.label());
    } else if is_pointer_arrow_anim(anim) {
        let cfg = parse_pointer_arrow_config(anim);
        haystack.push_str(" panah pointer penunjuk");
        if !cfg.label_text.is_empty() {
            haystack.push(' ');
            haystack.push_str(&cfg.label_text);
        }
    } else if twg_shared::model_action_anim::is_model_action_anim(anim) {
        let cfg = twg_shared::model_action_anim::parse_model_action_config(anim);
        haystack.push_str(" aksi model 3d klip animasi action ");
        haystack.push_str(&cfg.action_slug);
        haystack.push(' ');
        haystack.push_str(cfg.play_mode.label());
    } else if twg_shared::dialog_anim::is_dialog_anim(anim) {
        let cfg = twg_shared::dialog_anim::parse_dialog_anim_config(anim);
        haystack.push_str(" dialog bicara percakapan bubble teks ");
        for line in &cfg.lines {
            if !line.speaker_override.is_empty() {
                haystack.push(' ');
                haystack.push_str(&line.speaker_override);
            }
            if !line.text.is_empty() {
                haystack.push(' ');
                haystack.push_str(&line.text);
            }
        }
    } else if twg_shared::tactical_arrow_anim::is_tactical_arrow_anim(anim) {
        let cfg = twg_shared::tactical_arrow_anim::parse_tactical_arrow_config(anim);
        haystack.push_str(" panah taktis alur serangan evakuasi massa penyekatan arrow ");
        haystack.push_str(cfg.preset.label());
        if !cfg.label_text.is_empty() {
            haystack.push(' ');
            haystack.push_str(&cfg.label_text);
        }
    } else if twg_shared::hud_banner_anim::is_hud_banner_anim(anim) {
        let cfg = twg_shared::hud_banner_anim::parse_hud_banner_config(anim);
        haystack.push_str(" banner judul babak lower third running text ticker hud informasi ");
        haystack.push_str(cfg.style.label());
        for part in [
            &cfg.badge_text,
            &cfg.title_text,
            &cfg.subtitle_text,
            &cfg.ticker_text,
        ] {
            if !part.is_empty() {
                haystack.push(' ');
                haystack.push_str(part);
            }
        }
    } else if twg_shared::billboard_anim::is_billboard_anim(anim) {
        haystack.push_str(" billboard videotron layar video gambar media ");
        let cfg = twg_shared::billboard_anim::parse_billboard_anim_config(anim);
        haystack.push_str(cfg.media_mode.label());
    } else if is_traffic_flow_or_signal(anim) {
        let cfg = parse_traffic_anim_config(anim);
        haystack.push_str(
            " traffic lalu lintas kendaraan jalan salip lampu merah apill simpang signal ",
        );
        for l in &cfg.lanes {
            haystack.push(' ');
            haystack.push_str(&l.name);
        }
        for tl in &cfg.traffic_lights {
            haystack.push(' ');
            haystack.push_str(&tl.name);
        }
        for v in &cfg.vehicle_pool {
            haystack.push(' ');
            haystack.push_str(&v.name);
        }
    } else if is_traffic_queue_anim(anim) {
        let cfg = parse_traffic_queue_config(anim);
        haystack.push_str(
            " urai simpang antrean lancar buka tutup konvoi macet total stuck blokade manual petugas traffic ",
        );
        for c in &cfg.corridors {
            haystack.push(' ');
            haystack.push_str(&c.name);
        }
        for v in &cfg.vehicle_pool {
            haystack.push(' ');
            haystack.push_str(&v.name);
        }
    } else if is_traffic_diversion_anim(anim) {
        let cfg = parse_traffic_diversion_config(anim);
        haystack.push_str(" pengalihan arus alih diversion rekayasa alternatif belok traffic ");
        for c in &cfg.corridors {
            haystack.push(' ');
            haystack.push_str(&c.name);
        }
        for v in &cfg.vehicle_pool {
            haystack.push(' ');
            haystack.push_str(&v.name);
        }
    } else if is_traffic_staging_anim(anim) {
        let cfg = parse_traffic_staging_config(anim);
        haystack.push_str(
            " antrean berantai kemacetan pelabuhan bottleneck staging round robin gate titik traffic ",
        );
        for v in &cfg.vehicle_pool {
            haystack.push(' ');
            haystack.push_str(&v.name);
        }
    } else if is_traffic_gate_anim(anim) {
        let cfg = parse_traffic_gate_config(anim);
        haystack.push_str(
            " gate tiket gerbang tol pelabuhan ferizy palang gardu lancar macet barrier traffic ",
        );
        for b in &cfg.booth_lanes {
            haystack.push(' ');
            haystack.push_str(&b.name);
        }
        for v in &cfg.vehicle_pool {
            haystack.push(' ');
            haystack.push_str(&v.name);
        }
    } else if is_traffic_boarding_anim(anim) {
        let cfg = parse_traffic_boarding_config(anim);
        haystack.push_str(
            " kapal dermaga feri ferry boarding gedung parkir masuk area antrean round robin traffic ",
        );
        for s in &cfg.vessel_pool {
            haystack.push(' ');
            haystack.push_str(&s.name);
        }
        for v in &cfg.vehicle_pool {
            haystack.push(' ');
            haystack.push_str(&v.name);
        }
    } else if is_traffic_link_anim(anim) {
        let cfg = parse_traffic_link_config(anim);
        haystack.push_str(
            " penghubung hubung bongkar kapal gate tiket boarding keluar pelabuhan link corridor ",
        );
        haystack.push_str(cfg.mode.label());
    } else if is_traffic_corridor_anim(anim) {
        let cfg = parse_traffic_corridor_config(anim);
        haystack.push_str(
            " rute salip tahan lancar kecepatan acak menyalip gate pelabuhan bongkar corridor ",
        );
        for v in &cfg.vehicle_pool {
            haystack.push(' ');
            haystack.push_str(&v.name);
        }
    } else if is_traffic_port_anim(anim) {
        let cfg = parse_traffic_port_config(anim);
        haystack.push_str(
            " pelabuhan terpadu gilimanuk dermaga mb ponton lcm feri ferry gate tiket kargo hijau kuning merah bongkar muat ",
        );
        haystack.push_str(cfg.initial_alert_status.label());
        for b in &cfg.berths {
            haystack.push(' ');
            haystack.push_str(&b.name);
        }
    } else if is_multi_route_anim(anim) {
        let cfg = parse_multi_route_config(anim);
        haystack.push_str(" formasi multi ");
        haystack.push_str(cfg.formation.label());
        haystack.push(' ');
        haystack.push_str(cfg.formation.short_label());
    }

    for mid in anim_bound_marker_ids(anim) {
        if let Some(m) = markers.iter().find(|m| m.id == mid) {
            haystack.push(' ');
            haystack.push_str(&m.name);
        }
    }

    let haystack_lower = haystack.to_lowercase();
    query_lower
        .split_whitespace()
        .all(|token| haystack_lower.contains(token))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use serde_json::json;
    use twg_shared::models::{Anim, Marker};

    fn dummy_marker(id: Uuid, name: &str) -> Marker {
        let now = Utc::now();
        Marker {
            id,
            operasi_id: Uuid::nil(),
            skenario_id: Uuid::nil(),
            unit_id: "unit".into(),
            name: name.into(),
            category: "kendaraan".into(),
            model_path: String::new(),
            quantity: 1,
            lng: 106.8,
            lat: -6.2,
            altitude: 0.0,
            rot_x: 0.0,
            rot_y: 0.0,
            rot_z: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            scale_z: 1.0,
            is_spawn: true,
            description: None,
            metadata: json!({}),
            created_by: None,
            allowed_user_ids: vec![],
            created_at: now,
            updated_at: now,
        }
    }

    fn dummy_anim(
        name: &str,
        anim_type: &str,
        marker_id: Option<Uuid>,
        data: serde_json::Value,
    ) -> Anim {
        let now = Utc::now();
        Anim {
            id: Uuid::new_v4(),
            operasi_id: Uuid::nil(),
            skenario_id: Uuid::nil(),
            marker_id,
            name: name.into(),
            anim_type: anim_type.into(),
            sort_order: 0,
            speed: 5.0,
            duration_sec: 10.0,
            replay: false,
            autoplay: false,
            geom: vec![],
            data,
            created_by: None,
            allowed_user_ids: vec![],
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn play_panel_search_matches_name_marker_type_and_tokens() {
        let m_awc = Uuid::new_v4();
        let m_vip = Uuid::new_v4();
        let markers = vec![
            dummy_marker(m_awc, "Mobil AWC 01"),
            dummy_marker(m_vip, "Sedan VIP"),
        ];

        let shoot_anim = dummy_anim(
            "Semprot Gerbang",
            "shoot_water_cannon",
            Some(m_awc),
            json!({}),
        );
        let pointer_anim = dummy_anim(
            "Penanda Posko",
            "pointer_arrow",
            Some(m_vip),
            json!({ "pointer_arrow": { "label_text": "TITIK KUMPUL" } }),
        );

        let all_anims = vec![shoot_anim.clone(), pointer_anim.clone()];
        assert!(anim_matches_play_search(
            &shoot_anim,
            &all_anims,
            &markers,
            ""
        ));
        assert!(anim_matches_play_search(
            &shoot_anim,
            &all_anims,
            &markers,
            "gerbang"
        ));
        assert!(anim_matches_play_search(
            &shoot_anim,
            &all_anims,
            &markers,
            "awc 01"
        ));
        assert!(anim_matches_play_search(
            &shoot_anim,
            &all_anims,
            &markers,
            "water gerbang"
        ));
        assert!(!anim_matches_play_search(
            &shoot_anim,
            &all_anims,
            &markers,
            "patwal"
        ));

        assert!(anim_matches_play_search(
            &pointer_anim,
            &all_anims,
            &markers,
            "titik kumpul"
        ));
        assert!(anim_matches_play_search(
            &pointer_anim,
            &all_anims,
            &markers,
            "panah sedan"
        ));
        assert!(!anim_matches_play_search(
            &pointer_anim,
            &all_anims,
            &markers,
            "gerbang"
        ));
    }

    #[test]
    fn playback_state_clears_search_on_enter_and_exit() {
        let mut pb = PlaybackState {
            play_panel_search: "patwal".into(),
            ..Default::default()
        };
        pb.enter_play_mode();
        assert!(pb.play_panel_search.is_empty());

        pb.play_panel_search = "water".into();
        pb.stop_play_test();
        assert!(pb.play_panel_search.is_empty());
    }
}
