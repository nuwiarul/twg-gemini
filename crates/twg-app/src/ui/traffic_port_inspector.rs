use bevy_egui::egui;
use twg_shared::{
    models::Anim,
    traffic_anim::TrafficVehicleEntry,
    traffic_boarding::{
        BoardingVesselEntry, VesselActivityMode, build_parallel_boarding_lane,
    },
    traffic_gate::{GateTrafficCondition, build_parallel_booth_lane},
    traffic_port::{
        PortAlertStatus, PortBerthCategory, PortBerthConfig, PortLaneRef,
        parse_traffic_port_config, write_traffic_port_config,
    },
};

use crate::{
    map::camera::TacticalCamera,
    scene::route_edit::RouteEditState,
    state::{AppState, DrawingPortKind, PlaybackState, ToolMode},
    ui::spinner::{SpinnerConfig, numeric_spinner_u32_w, numeric_spinner_w},
};

fn section_frame(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(17, 24, 39))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(30, 41, 59)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new(title)
                    .size(11.0)
                    .strong()
                    .color(egui::Color32::from_rgb(226, 232, 240)),
            );
            ui.add_space(4.0);
            body(ui);
        });
    ui.add_space(6.0);
}

fn enter_lane_edit(route_edit: &mut RouteEditState, anim_id: uuid::Uuid, encoded: usize) {
    route_edit.editing_anim_id = Some(anim_id);
    route_edit.traffic_lane_idx = Some(encoded);
    route_edit.selected_waypoint = None;
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_traffic_port_inspector_cards(
    ui: &mut egui::Ui,
    state: &mut AppState,
    _tcam: &mut TacticalCamera,
    _playback: &mut PlaybackState,
    route_edit: &mut RouteEditState,
    a: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_traffic_port_config(a);
    let mut dirty = false;

    let tabs = [
        (0u8, "Umum"),
        (1u8, "Z1 Luar"),
        (2u8, "Z2 Gate"),
        (3u8, "Z3 Dermaga"),
        (4u8, "Z4 Keluar"),
    ];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (id, label) in tabs {
            let active = state.port_inspector_tab == id;
            let btn = egui::Button::new(
                egui::RichText::new(label)
                    .size(10.0)
                    .strong()
                    .color(if active {
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::from_rgb(148, 163, 184)
                    }),
            )
            .fill(if active {
                egui::Color32::from_rgb(15, 118, 110)
            } else {
                egui::Color32::from_rgb(30, 41, 59)
            })
            .min_size(egui::vec2(52.0, 22.0));
            if ui.add(btn).clicked() {
                state.port_inspector_tab = id;
            }
        }
    });
    ui.add_space(6.0);

    let start_draw = |state: &mut AppState, kind: DrawingPortKind, hint: &str| {
        state.traffic_scale_preview = None;
        state.tool_mode = ToolMode::DrawTrafficPortLane;
        state.drawing_port_target = Some((a.id, kind));
        state.draft_points_lnglat.clear();
        state.status_banner = Some(hint.to_string());
    };

    match state.port_inspector_tab {
        0 => {
            section_frame(ui, "Pelabuhan Terpadu — Pengaturan Umum", |ui| {
                ui.add_enabled_ui(editable, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Nama").size(10.5));
                        if ui.text_edit_singleline(&mut a.name).changed() {
                            dirty = true;
                        }
                    });
                    ui.add_space(4.0);

                    ui.label(
                        egui::RichText::new("Status Operasi Awal (SOP Pelabuhan)")
                            .size(10.0)
                            .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                    ui.horizontal(|ui| {
                        let w3 = ((ui.available_width() - 8.0) / 3.0).floor().max(55.0);
                        for st in PortAlertStatus::ALL {
                            let active = cfg.initial_alert_status == *st;
                            let fill = match st {
                                PortAlertStatus::Hijau => egui::Color32::from_rgb(5, 150, 105),
                                PortAlertStatus::Kuning => egui::Color32::from_rgb(202, 138, 4),
                                PortAlertStatus::Merah => egui::Color32::from_rgb(185, 28, 28),
                            };
                            let btn = egui::Button::new(
                                egui::RichText::new(st.short_label())
                                    .size(10.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if active {
                                fill
                            } else {
                                egui::Color32::from_rgb(30, 41, 59)
                            })
                            .min_size(egui::vec2(w3, 22.0));
                            if ui.add(btn).clicked() {
                                cfg.initial_alert_status = *st;
                                dirty = true;
                            }
                        }
                    });
                    ui.label(
                        egui::RichText::new(match cfg.initial_alert_status {
                            PortAlertStatus::Hijau => {
                                "Hijau: Lancar di jalan utama langsung ke Gate (bypass Kargo)."
                            }
                            PortAlertStatus::Kuning => {
                                "Kuning: Padat di jalan besar (tidak masuk Kargo 4-5/5-6)."
                            }
                            PortAlertStatus::Merah => {
                                "Merah: Sistem buka-tutup penuh lewat Kargo (1-2 -> 2-3 -> 4-5 -> 5-6 -> Gate)."
                            }
                        })
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );

                    ui.add_space(6.0);
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("Terapkan Preset Gilimanuk (4 MB + 3 LCM)")
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(14, 116, 144))
                            .min_size(egui::vec2(ui.available_width(), 24.0)),
                        )
                        .on_hover_text(
                            "Reset daftar dermaga menjadi 4 Dermaga MB/Ponton + 3 Dermaga LCM (bisa ditambah/ubah kapan saja untuk pelabuhan lain)",
                        )
                        .clicked()
                    {
                        cfg.apply_gilimanuk_preset();
                        state.port_selected_berth_idx = 0;
                        dirty = true;
                    }

                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("Interval Spawn per Status (detik)")
                            .size(10.0)
                            .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                    let sp_cfg = SpinnerConfig {
                        min: 0.25,
                        max: 30.0,
                        step: 0.1,
                        drag_speed: 0.05,
                        decimals: 1,
                        suffix: "s",
                        wrap_around: false,
                    };
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Hijau").size(10.0));
                        if numeric_spinner_w(
                            ui,
                            "port_sp_h",
                            &mut cfg.hijau_spawn_interval_sec,
                            78.0,
                            sp_cfg,
                        ) {
                            dirty = true;
                        }
                        ui.label(egui::RichText::new("Kuning").size(10.0));
                        if numeric_spinner_w(
                            ui,
                            "port_sp_k",
                            &mut cfg.kuning_spawn_interval_sec,
                            78.0,
                            sp_cfg,
                        ) {
                            dirty = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Merah").size(10.0));
                        if numeric_spinner_w(
                            ui,
                            "port_sp_m",
                            &mut cfg.merah_spawn_interval_sec,
                            78.0,
                            sp_cfg,
                        ) {
                            dirty = true;
                        }
                        ui.label(egui::RichText::new("Jarak").size(10.0));
                        if numeric_spinner_w(
                            ui,
                            "port_gap",
                            &mut cfg.min_safe_gap_m,
                            76.0,
                            SpinnerConfig {
                                min: 0.8,
                                max: 20.0,
                                step: 0.2,
                                drag_speed: 0.05,
                                decimals: 1,
                                suffix: "m",
                                wrap_around: false,
                            },
                        ) {
                            dirty = true;
                        }
                    });
                });
            });

            section_frame(
                ui,
                &format!("Pool Kendaraan Darat ({})", cfg.vehicle_pool.len()),
                |ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        let mut remove_idx = None;
                        for (i, v) in cfg.vehicle_pool.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(&v.name)
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(226, 232, 240)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("X").clicked() {
                                            remove_idx = Some(i);
                                        }
                                        if numeric_spinner_w(
                                            ui,
                                            ("port_vscale", i),
                                            &mut v.scale,
                                            70.0,
                                            SpinnerConfig {
                                                min: 0.1,
                                                max: 10.0,
                                                step: 0.1,
                                                drag_speed: 0.02,
                                                decimals: 2,
                                                suffix: "x",
                                                wrap_around: false,
                                            },
                                        ) {
                                            dirty = true;
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(rm) = remove_idx {
                            cfg.vehicle_pool.remove(rm);
                            dirty = true;
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Cari 3D:").size(10.0));
                            ui.text_edit_singleline(&mut state.traffic_pool_search);
                        });
                        let q = state.traffic_pool_search.trim().to_lowercase();
                        egui::ScrollArea::vertical()
                            .id_salt("port_veh_catalog_scroll")
                            .max_height(110.0)
                            .show(ui, |ui| {
                                for m in &state.catalog {
                                    if !m.ready || !state.is_model_path_allowed(&m.model_path) {
                                        continue;
                                    }
                                    if !q.is_empty()
                                        && !m.name.to_lowercase().contains(&q)
                                        && !m.category.to_lowercase().contains(&q)
                                    {
                                        continue;
                                    }
                                    if ui.small_button(format!("+ {}", m.name)).clicked() {
                                        cfg.vehicle_pool.push(TrafficVehicleEntry {
                                            model_path: m.model_path.clone(),
                                            name: m.name.clone(),
                                            scale: 1.0,
                                            length_m: TrafficVehicleEntry::estimate_length_m(
                                                &m.name,
                                                &m.model_path,
                                            ),
                                            weight: 1.0,
                                            rot_y_offset_deg: m.default_rotation_deg[1],
                                        });
                                        dirty = true;
                                    }
                                }
                            });
                    });
                },
            );
        }

        1 => {
            section_frame(ui, "Zona 1 — Antrean Luar & Buka-Tutup Kargo", |ui| {
                ui.label(
                    egui::RichText::new(
                        "Opsional: jika kosong, mobil spawn langsung di Gate Tiket.\n• Hijau/Kuning: 1-2 -> 2-3 -> langsung Gate.\n• Merah: 1-2 -> 2-3 -> 4-5 (Kargo) -> 5-6 -> 6-7 -> Gate.",
                    )
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
                );
                ui.add_space(4.0);
                ui.add_enabled_ui(editable, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "1-2 Jalan Utama ({})",
                                cfg.stage_12_lanes.len()
                            ))
                            .size(10.5)
                            .strong()
                            .color(egui::Color32::from_rgb(244, 114, 182)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("+ Gambar 1-2").clicked() {
                                start_draw(
                                    state,
                                    DrawingPortKind::Stage12,
                                    "Pelabuhan Zona 1: Gambar Jalur Jalan Utama 1-2 (Pink), tekan Enter.",
                                );
                            }
                        });
                    });
                    let mut rm12 = None;
                    for (i, l) in cfg.stage_12_lanes.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&l.name).size(10.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("X").clicked() {
                                        rm12 = Some(i);
                                    }
                                    if ui.small_button("Edit").clicked() {
                                        enter_lane_edit(
                                            route_edit,
                                            a.id,
                                            PortLaneRef::Stage12(i).encode(),
                                        );
                                    }
                                },
                            );
                        });
                    }
                    if let Some(i) = rm12 {
                        cfg.stage_12_lanes.remove(i);
                        dirty = true;
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "2-3 Antrean Jalan ({})",
                                cfg.stage_23_lanes.len()
                            ))
                            .size(10.5)
                            .strong()
                            .color(egui::Color32::from_rgb(96, 165, 250)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("+ Gambar 2-3").clicked() {
                                start_draw(
                                    state,
                                    DrawingPortKind::Stage23,
                                    "Pelabuhan Zona 1: Gambar Jalur Antrean Jalan Besar 2-3 (Biru), tekan Enter.",
                                );
                            }
                        });
                    });
                    let mut rm23 = None;
                    for (i, l) in cfg.stage_23_lanes.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&l.name).size(10.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("X").clicked() {
                                        rm23 = Some(i);
                                    }
                                    if ui.small_button("Edit").clicked() {
                                        enter_lane_edit(
                                            route_edit,
                                            a.id,
                                            PortLaneRef::Stage23(i).encode(),
                                        );
                                    }
                                },
                            );
                        });
                    }
                    if let Some(i) = rm23 {
                        cfg.stage_23_lanes.remove(i);
                        dirty = true;
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "4-5 & 5-6 Kargo/Gang ({}) [MERAH]",
                                cfg.stage_456_lanes.len()
                            ))
                            .size(10.5)
                            .strong()
                            .color(egui::Color32::from_rgb(248, 113, 113)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("+ Kargo 4-5").clicked() {
                                start_draw(
                                    state,
                                    DrawingPortKind::Stage45New,
                                    "Pelabuhan Zona 1: Gambar Jalur Masuk Kargo 4-5 (Merah), tekan Enter.",
                                );
                            }
                        });
                    });
                    let mut rm456 = None;
                    for (i, c) in cfg.stage_456_lanes.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let has_56 = c.stage_56_geom.len() >= 2;
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    c.name,
                                    if has_56 {
                                        "[4-5 & 5-6 OK]"
                                    } else {
                                        "[Belum ada 5-6]"
                                    }
                                ))
                                .size(10.0),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("X").clicked() {
                                        rm456 = Some(i);
                                    }
                                    if ui.small_button("Gambar 5-6").clicked() {
                                        start_draw(
                                            state,
                                            DrawingPortKind::Stage56ForPair(i),
                                            "Pelabuhan Zona 1: Gambar Jalur Keluar Kargo 5-6 (Coklat), tekan Enter.",
                                        );
                                    }
                                },
                            );
                        });
                    }
                    if let Some(i) = rm456 {
                        cfg.stage_456_lanes.remove(i);
                        dirty = true;
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(format!(
                                "6-7 Keluar Kargo ({})",
                                cfg.stage_67_lanes.len()
                            ))
                            .size(10.5)
                            .strong()
                            .color(egui::Color32::from_rgb(192, 132, 252)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("+ Gambar 6-7").clicked() {
                                start_draw(
                                    state,
                                    DrawingPortKind::Stage67,
                                    "Pelabuhan Zona 1: Gambar Jalur Keluar Kargo 6-7 (Ungu), tekan Enter.",
                                );
                            }
                        });
                    });
                    let mut rm67 = None;
                    for (i, l) in cfg.stage_67_lanes.iter().enumerate() {
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&l.name).size(10.0));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("X").clicked() {
                                        rm67 = Some(i);
                                    }
                                    if ui.small_button("Edit").clicked() {
                                        enter_lane_edit(
                                            route_edit,
                                            a.id,
                                            PortLaneRef::Stage67(i).encode(),
                                        );
                                    }
                                },
                            );
                        });
                    }
                    if let Some(i) = rm67 {
                        cfg.stage_67_lanes.remove(i);
                        dirty = true;
                    }

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Batch 2-3:").size(10.0));
                        if numeric_spinner_u32_w(
                            ui,
                            "port_rr23",
                            &mut cfg.stage23_batch_size,
                            72.0,
                            1,
                            20,
                            1,
                            0.1,
                        ) {
                            dirty = true;
                        }
                        ui.label(egui::RichText::new("Batch 5-6:").size(10.0));
                        if numeric_spinner_u32_w(
                            ui,
                            "port_rr56",
                            &mut cfg.stage56_batch_size,
                            72.0,
                            1,
                            20,
                            1,
                            0.1,
                        ) {
                            dirty = true;
                        }
                    });
                });
            });
        }

        2 => {
            section_frame(
                ui,
                &format!("Zona 2 — Plaza Gate Tiket ({} Gardu)", cfg.booth_lanes.len()),
                |ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("+ Gambar Jalur Gardu Baru")
                                        .size(10.5)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                )
                                .fill(egui::Color32::from_rgb(202, 138, 4))
                                .min_size(egui::vec2(ui.available_width(), 24.0)),
                            )
                            .clicked()
                        {
                            start_draw(
                                state,
                                DrawingPortKind::GateBooth,
                                "Pelabuhan Zona 2: Gambar Jalur Gardu Gate Tiket (Kuning), tekan Enter.",
                            );
                        }

                        if !cfg.booth_lanes.is_empty() {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                if ui.small_button("+ Duplikat Sejajar").clicked() {
                                    if let Some(last) = cfg.booth_lanes.last().cloned() {
                                        let next_n = cfg.booth_lanes.len() + 1;
                                        if let Some(dup) = build_parallel_booth_lane(
                                            &last,
                                            state.gate_parallel_offset_m,
                                            state.gate_parallel_to_right,
                                            format!("Gardu {next_n}"),
                                        ) {
                                            cfg.booth_lanes.push(dup);
                                            dirty = true;
                                        }
                                    }
                                }
                                let _ = numeric_spinner_w(
                                    ui,
                                    "port_gate_off",
                                    &mut state.gate_parallel_offset_m,
                                    70.0,
                                    SpinnerConfig {
                                        min: 2.0,
                                        max: 20.0,
                                        step: 0.5,
                                        drag_speed: 0.1,
                                        decimals: 1,
                                        suffix: "m",
                                        wrap_around: false,
                                    },
                                );
                                if ui
                                    .small_button(if state.gate_parallel_to_right {
                                        "Kanan"
                                    } else {
                                        "Kiri"
                                    })
                                    .clicked()
                                {
                                    state.gate_parallel_to_right = !state.gate_parallel_to_right;
                                }
                            });
                        }

                        ui.add_space(4.0);
                        let mut rm_b = None;
                        for (i, b) in cfg.booth_lanes.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut b.initially_open, "").changed() {
                                    dirty = true;
                                }
                                ui.label(egui::RichText::new(&b.name).size(10.0));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("X").clicked() {
                                            rm_b = Some(i);
                                        }
                                        if ui.small_button("Edit").clicked() {
                                            enter_lane_edit(
                                                route_edit,
                                                a.id,
                                                PortLaneRef::GateBooth(i).encode(),
                                            );
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(i) = rm_b {
                            cfg.booth_lanes.remove(i);
                            dirty = true;
                        }

                        ui.separator();
                        if ui
                            .checkbox(&mut cfg.show_3d_barriers, "Tampilkan Palang Pintu 3D")
                            .changed()
                        {
                            dirty = true;
                        }
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Lancar:").size(10.0));
                            if numeric_spinner_w(
                                ui,
                                "port_gs_min",
                                &mut cfg.smooth_service_min_sec,
                                72.0,
                                SpinnerConfig {
                                    min: 0.2,
                                    max: 60.0,
                                    step: 0.5,
                                    drag_speed: 0.05,
                                    decimals: 1,
                                    suffix: "s",
                                    wrap_around: false,
                                },
                            ) {
                                dirty = true;
                            }
                            ui.label(egui::RichText::new("Macet:").size(10.0));
                            if numeric_spinner_w(
                                ui,
                                "port_gc_min",
                                &mut cfg.congested_service_min_sec,
                                72.0,
                                SpinnerConfig {
                                    min: 0.2,
                                    max: 90.0,
                                    step: 0.5,
                                    drag_speed: 0.05,
                                    decimals: 1,
                                    suffix: "s",
                                    wrap_around: false,
                                },
                            ) {
                                dirty = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Kondisi Awal Gate:").size(10.0));
                            for cond in GateTrafficCondition::ALL {
                                if ui
                                    .selectable_label(
                                        cfg.initial_gate_condition == *cond,
                                        cond.short_label(),
                                    )
                                    .clicked()
                                {
                                    cfg.initial_gate_condition = *cond;
                                    dirty = true;
                                }
                            }
                        });
                    });
                },
            );
        }

        3 => {
            section_frame(
                ui,
                &format!("Zona 3 — Multi-Dermaga ({} Dermaga)", cfg.berths.len()),
                |ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        let half_w =
                            ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5)
                                .floor()
                                .max(60.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("+ Tambah Dermaga MB")
                                            .size(10.0)
                                            .strong()
                                            .color(egui::Color32::WHITE),
                                    )
                                    .fill(egui::Color32::from_rgb(29, 78, 216))
                                    .min_size(egui::vec2(half_w, 22.0)),
                                )
                                .clicked()
                            {
                                let n = cfg
                                    .berths
                                    .iter()
                                    .filter(|b| b.category == PortBerthCategory::MbPonton)
                                    .count()
                                    + 1;
                                cfg.berths.push(PortBerthConfig::new(
                                    format!("Dermaga MB {n}"),
                                    PortBerthCategory::MbPonton,
                                ));
                                state.port_selected_berth_idx = cfg.berths.len() - 1;
                                dirty = true;
                            }
                            if ui
                                .add(
                                    egui::Button::new(
                                        egui::RichText::new("+ Tambah Dermaga LCM")
                                            .size(10.0)
                                            .strong()
                                            .color(egui::Color32::WHITE),
                                    )
                                    .fill(egui::Color32::from_rgb(13, 148, 136))
                                    .min_size(egui::vec2(half_w, 22.0)),
                                )
                                .clicked()
                            {
                                let n = cfg
                                    .berths
                                    .iter()
                                    .filter(|b| b.category == PortBerthCategory::Lcm)
                                    .count()
                                    + 1;
                                let mut b = PortBerthConfig::new(
                                    format!("Dermaga LCM {n}"),
                                    PortBerthCategory::Lcm,
                                );
                                b.allow_overflow = true;
                                cfg.berths.push(b);
                                state.port_selected_berth_idx = cfg.berths.len() - 1;
                                dirty = true;
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
                            for (idx, b) in cfg.berths.iter().enumerate() {
                                let sel = state.port_selected_berth_idx == idx;
                                let ok_dot = if b.is_playable() { "● " } else { "○ " };
                                let fill = if sel {
                                    match b.category {
                                        PortBerthCategory::MbPonton => {
                                            egui::Color32::from_rgb(37, 99, 235)
                                        }
                                        PortBerthCategory::Lcm => {
                                            egui::Color32::from_rgb(15, 118, 110)
                                        }
                                    }
                                } else {
                                    egui::Color32::from_rgb(30, 41, 59)
                                };
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new(format!("{ok_dot}{}", b.name))
                                                .size(9.5)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        )
                                        .fill(fill),
                                    )
                                    .clicked()
                                {
                                    state.port_selected_berth_idx = idx;
                                }
                            }
                        });
                    });
                },
            );

            if !cfg.berths.is_empty() {
                if state.port_selected_berth_idx >= cfg.berths.len() {
                    state.port_selected_berth_idx = cfg.berths.len() - 1;
                }
                let b_idx = state.port_selected_berth_idx;
                let mut delete_this_berth = false;

                section_frame(
                    ui,
                    &format!("Detail {}", cfg.berths[b_idx].name),
                    |ui| {
                        ui.add_enabled_ui(editable, |ui| {
                            let berth = &mut cfg.berths[b_idx];
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Nama").size(10.0));
                                if ui.text_edit_singleline(&mut berth.name).changed() {
                                    dirty = true;
                                }
                                if ui.small_button("Hapus").clicked() {
                                    delete_this_berth = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                for cat in PortBerthCategory::ALL {
                                    if ui
                                        .selectable_label(berth.category == *cat, cat.label())
                                        .clicked()
                                    {
                                        berth.category = *cat;
                                        dirty = true;
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut berth.initially_open, "Buka Awal").changed() {
                                    dirty = true;
                                }
                                if ui
                                    .checkbox(&mut berth.allow_overflow, "Terima Overflow")
                                    .changed()
                                {
                                    dirty = true;
                                }
                            });

                            ui.separator();
                            ui.horizontal(|ui| {
                                let has_conn = berth.connector_geom.len() >= 2;
                                ui.label(
                                    egui::RichText::new(if has_conn {
                                        "Penghubung Gate -> Dermaga: MANUAL"
                                    } else {
                                        "Penghubung Gate -> Dermaga: Otomatis"
                                    })
                                    .size(9.5)
                                    .color(egui::Color32::from_rgb(251, 146, 60)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if has_conn && ui.small_button("Reset Auto").clicked() {
                                            berth.connector_geom.clear();
                                            dirty = true;
                                        }
                                        if ui.small_button("Gambar Manual").clicked() {
                                            start_draw(
                                                state,
                                                DrawingPortKind::BerthConnector(b_idx),
                                                "Zona 3: Gambar Jalur Penghubung Manual (Oranye) dari Gate menuju Kantong Dermaga, tekan Enter.",
                                            );
                                        }
                                    },
                                );
                            });

                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Kantong Parkir Biru ({})",
                                        berth.waiting_lanes.len()
                                    ))
                                    .size(10.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(96, 165, 250)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("+ Gambar").clicked() {
                                            start_draw(
                                                state,
                                                DrawingPortKind::BerthWaiting(b_idx),
                                                "Zona 3: Gambar Jalur Kantong Parkir / Antrean (Biru), tekan Enter.",
                                            );
                                        }
                                        if !berth.waiting_lanes.is_empty()
                                            && ui.small_button("+ Sejajar").clicked()
                                        {
                                            if let Some(last) = berth.waiting_lanes.last().cloned()
                                            {
                                                let n = berth.waiting_lanes.len() + 1;
                                                if let Some(dup) = build_parallel_boarding_lane(
                                                    &last,
                                                    state.boarding_parallel_offset_m,
                                                    state.boarding_parallel_to_right,
                                                    format!("Tunggu {n}"),
                                                ) {
                                                    berth.waiting_lanes.push(dup);
                                                    dirty = true;
                                                }
                                            }
                                        }
                                    },
                                );
                            });
                            let mut rm_w = None;
                            for (li, l) in berth.waiting_lanes.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(&l.name).size(9.5));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("X").clicked() {
                                                rm_w = Some(li);
                                            }
                                            if ui.small_button("Edit").clicked() {
                                                enter_lane_edit(
                                                    route_edit,
                                                    a.id,
                                                    PortLaneRef::BerthWaiting(b_idx, li).encode(),
                                                );
                                            }
                                        },
                                    );
                                });
                            }
                            if let Some(li) = rm_w {
                                berth.waiting_lanes.remove(li);
                                dirty = true;
                            }

                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Ramp Masuk Merah ({})",
                                        berth.entry_lanes.len()
                                    ))
                                    .size(10.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(248, 113, 113)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("+ Gambar").clicked() {
                                            start_draw(
                                                state,
                                                DrawingPortKind::BerthEntry(b_idx),
                                                "Zona 3: Gambar Ramp Masuk Kapal (Merah), tekan Enter.",
                                            );
                                        }
                                    },
                                );
                            });
                            let mut rm_e = None;
                            for (li, l) in berth.entry_lanes.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(&l.name).size(9.5));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("X").clicked() {
                                                rm_e = Some(li);
                                            }
                                            if ui.small_button("Edit").clicked() {
                                                enter_lane_edit(
                                                    route_edit,
                                                    a.id,
                                                    PortLaneRef::BerthEntry(b_idx, li).encode(),
                                                );
                                            }
                                        },
                                    );
                                });
                            }
                            if let Some(li) = rm_e {
                                berth.entry_lanes.remove(li);
                                dirty = true;
                            }

                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Jalur Bongkar Ungu ({})",
                                        berth.unload_lanes.len()
                                    ))
                                    .size(10.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(192, 132, 252)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("+ Gambar").clicked() {
                                            start_draw(
                                                state,
                                                DrawingPortKind::BerthUnload(b_idx),
                                                "Zona 3: Gambar Jalur Bongkar Kapal (Ungu), tekan Enter.",
                                            );
                                        }
                                    },
                                );
                            });
                            let mut rm_u = None;
                            for (li, l) in berth.unload_lanes.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(&l.name).size(9.5));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("X").clicked() {
                                                rm_u = Some(li);
                                            }
                                            if ui.small_button("Edit").clicked() {
                                                enter_lane_edit(
                                                    route_edit,
                                                    a.id,
                                                    PortLaneRef::BerthUnload(b_idx, li).encode(),
                                                );
                                            }
                                        },
                                    );
                                });
                            }
                            if let Some(li) = rm_u {
                                berth.unload_lanes.remove(li);
                                dirty = true;
                            }

                            ui.separator();
                            let half_w =
                                ((ui.available_width() - ui.spacing().item_spacing.x) * 0.5)
                                    .floor()
                                    .max(60.0);
                            ui.horizontal(|ui| {
                                let arr_ok = berth.vessel_arrival_geom.len() >= 2;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new(if arr_ok {
                                                "Kapal Datang [OK]"
                                            } else {
                                                "+ Kapal Datang"
                                            })
                                            .size(9.5)
                                            .color(egui::Color32::WHITE),
                                        )
                                        .fill(egui::Color32::from_rgb(8, 145, 178))
                                        .min_size(egui::vec2(half_w, 22.0)),
                                    )
                                    .clicked()
                                {
                                    start_draw(
                                        state,
                                        DrawingPortKind::BerthVesselArrival(b_idx),
                                        "Zona 3: Gambar Rute Kapal Datang (Cyan -> titik sandar), tekan Enter.",
                                    );
                                }
                                let dep_ok = berth.vessel_departure_geom.len() >= 2;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new(if dep_ok {
                                                "Kapal Pergi [OK]"
                                            } else {
                                                "+ Kapal Pergi"
                                            })
                                            .size(9.5)
                                            .color(egui::Color32::WHITE),
                                        )
                                        .fill(egui::Color32::from_rgb(202, 138, 4))
                                        .min_size(egui::vec2(half_w, 22.0)),
                                    )
                                    .clicked()
                                {
                                    start_draw(
                                        state,
                                        DrawingPortKind::BerthVesselDeparture(b_idx),
                                        "Zona 3: Gambar Rute Kapal Pergi (Kuning, dari titik sandar ke laut), tekan Enter.",
                                    );
                                }
                            });

                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(if berth.vessel_pool.is_empty() {
                                    "Pool Kapal Dermaga (kosong -> pakai Pool Kapal Default di Tab Z4)"
                                        .to_string()
                                } else {
                                    format!("Pool Kapal Khusus Dermaga ({})", berth.vessel_pool.len())
                                })
                                .size(9.5)
                                .color(egui::Color32::from_rgb(148, 163, 184)),
                            );
                            let mut rm_ship = None;
                            for (si, ship) in berth.vessel_pool.iter_mut().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new(&ship.name).size(9.5));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.small_button("X").clicked() {
                                                rm_ship = Some(si);
                                            }
                                            if numeric_spinner_u32_w(
                                                ui,
                                                ("port_bship_cap", b_idx, si),
                                                &mut ship.capacity,
                                                68.0,
                                                1,
                                                500,
                                                5,
                                                0.1,
                                            ) {
                                                dirty = true;
                                            }
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    for mode in VesselActivityMode::ALL {
                                        if ui
                                            .selectable_label(
                                                ship.activity_mode == *mode,
                                                mode.label(),
                                            )
                                            .clicked()
                                        {
                                            ship.activity_mode = *mode;
                                            dirty = true;
                                        }
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new("Sandar").size(9.5));
                                    if numeric_spinner_w(
                                        ui,
                                        ("port_bship_dry", b_idx, si),
                                        &mut ship.dock_rot_y_deg,
                                        66.0,
                                        SpinnerConfig {
                                            min: -180.0,
                                            max: 180.0,
                                            step: 15.0,
                                            drag_speed: 1.0,
                                            decimals: 0,
                                            suffix: "°",
                                            wrap_around: false,
                                        },
                                    ) {
                                        dirty = true;
                                    }
                                    ui.label(egui::RichText::new("Brgkt").size(9.5));
                                    if numeric_spinner_w(
                                        ui,
                                        ("port_bship_depry", b_idx, si),
                                        &mut ship.departure_rot_y_deg,
                                        66.0,
                                        SpinnerConfig {
                                            min: -180.0,
                                            max: 180.0,
                                            step: 15.0,
                                            drag_speed: 1.0,
                                            decimals: 0,
                                            suffix: "°",
                                            wrap_around: false,
                                        },
                                    ) {
                                        dirty = true;
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new("Jarak Manuver").size(9.5));
                                    if numeric_spinner_w(
                                        ui,
                                        ("port_bship_mand", b_idx, si),
                                        &mut ship.maneuver_distance_m,
                                        74.0,
                                        SpinnerConfig {
                                            min: 2.0,
                                            max: 200.0,
                                            step: 2.0,
                                            drag_speed: 0.5,
                                            decimals: 0,
                                            suffix: "m",
                                            wrap_around: false,
                                        },
                                    ) {
                                        dirty = true;
                                    }
                                });
                            }
                            if let Some(si) = rm_ship {
                                berth.vessel_pool.remove(si);
                                dirty = true;
                            }
                        });
                    },
                );

                if delete_this_berth {
                    cfg.berths.remove(b_idx);
                    if state.port_selected_berth_idx > 0
                        && state.port_selected_berth_idx >= cfg.berths.len()
                    {
                        state.port_selected_berth_idx = cfg.berths.len() - 1;
                    }
                    dirty = true;
                }
            }
        }

        _ => {
            section_frame(
                ui,
                &format!(
                    "Zona 4 — Jalur Keluar Bongkar Bersama ({})",
                    cfg.unload_exit_lanes.len()
                ),
                |ui| {
                    ui.label(
                        egui::RichText::new(
                            "Opsional: kendaraan hasil bongkar dari semua dermaga (MB & LCM) akan menyatu keluar lewat koridor ini.",
                        )
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                    ui.add_enabled_ui(editable, |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("+ Gambar Jalur Keluar Pelabuhan")
                                        .size(10.0)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                )
                                .fill(egui::Color32::from_rgb(124, 58, 237))
                                .min_size(egui::vec2(ui.available_width(), 24.0)),
                            )
                            .clicked()
                        {
                            start_draw(
                                state,
                                DrawingPortKind::UnloadExit,
                                "Pelabuhan Zona 4: Gambar Jalur Keluar Bongkar Bersama (Ungu), tekan Enter.",
                            );
                        }
                        let mut rm = None;
                        for (i, l) in cfg.unload_exit_lanes.iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&l.name).size(10.0));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("X").clicked() {
                                            rm = Some(i);
                                        }
                                        if ui.small_button("Edit").clicked() {
                                            enter_lane_edit(
                                                route_edit,
                                                a.id,
                                                PortLaneRef::UnloadExit(i).encode(),
                                            );
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(i) = rm {
                            cfg.unload_exit_lanes.remove(i);
                            dirty = true;
                        }
                    });
                },
            );

            section_frame(
                ui,
                &format!("Pool Kapal 3D Default ({})", cfg.default_vessel_pool.len()),
                |ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        let mut rm_v = None;
                        for (i, v) in cfg.default_vessel_pool.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&v.name).size(10.0));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("X").clicked() {
                                            rm_v = Some(i);
                                        }
                                        if numeric_spinner_u32_w(
                                            ui,
                                            ("port_dv_cap", i),
                                            &mut v.capacity,
                                            70.0,
                                            1,
                                            500,
                                            5,
                                            0.1,
                                        ) {
                                            dirty = true;
                                        }
                                    },
                                );
                            });
                            ui.horizontal(|ui| {
                                for mode in VesselActivityMode::ALL {
                                    if ui
                                        .selectable_label(v.activity_mode == *mode, mode.label())
                                        .clicked()
                                    {
                                        v.activity_mode = *mode;
                                        dirty = true;
                                    }
                                }
                                if v.activity_mode == VesselActivityMode::UnloadThenLoad {
                                    if numeric_spinner_u32_w(
                                        ui,
                                        ("port_dv_unl", i),
                                        &mut v.unload_count,
                                        64.0,
                                        1,
                                        200,
                                        2,
                                        0.1,
                                    ) {
                                        dirty = true;
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Scale").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    ("port_dv_sc", i),
                                    &mut v.scale,
                                    68.0,
                                    SpinnerConfig {
                                        min: 0.05,
                                        max: 20.0,
                                        step: 0.1,
                                        drag_speed: 0.02,
                                        decimals: 2,
                                        suffix: "x",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                                ui.label(egui::RichText::new("Jalan").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    ("port_dv_yaw", i),
                                    &mut v.rot_y_offset_deg,
                                    66.0,
                                    SpinnerConfig {
                                        min: 0.0,
                                        max: 360.0,
                                        step: 15.0,
                                        drag_speed: 0.5,
                                        decimals: 0,
                                        suffix: "°",
                                        wrap_around: true,
                                    },
                                ) {
                                    dirty = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Sandar").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    ("port_dv_dry", i),
                                    &mut v.dock_rot_y_deg,
                                    66.0,
                                    SpinnerConfig {
                                        min: -180.0,
                                        max: 180.0,
                                        step: 15.0,
                                        drag_speed: 1.0,
                                        decimals: 0,
                                        suffix: "°",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                                ui.label(egui::RichText::new("Brgkt").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    ("port_dv_depry", i),
                                    &mut v.departure_rot_y_deg,
                                    66.0,
                                    SpinnerConfig {
                                        min: -180.0,
                                        max: 180.0,
                                        step: 15.0,
                                        drag_speed: 1.0,
                                        decimals: 0,
                                        suffix: "°",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Manuver").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    ("port_dv_mand", i),
                                    &mut v.maneuver_distance_m,
                                    74.0,
                                    SpinnerConfig {
                                        min: 2.0,
                                        max: 200.0,
                                        step: 2.0,
                                        drag_speed: 0.5,
                                        decimals: 0,
                                        suffix: "m",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                            });
                            ui.separator();
                        }
                        if let Some(i) = rm_v {
                            cfg.default_vessel_pool.remove(i);
                            dirty = true;
                        }

                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Tambah Kapal:").size(10.0));
                            ui.text_edit_singleline(&mut state.boarding_vessel_search);
                        });
                        let q = state.boarding_vessel_search.trim().to_lowercase();
                        egui::ScrollArea::vertical()
                            .id_salt("port_vessel_catalog_scroll")
                            .max_height(100.0)
                            .show(ui, |ui| {
                                for m in &state.catalog {
                                    if !m.ready || !state.is_model_path_allowed(&m.model_path) {
                                        continue;
                                    }
                                    if !q.is_empty()
                                        && !m.name.to_lowercase().contains(&q)
                                        && !m.category.to_lowercase().contains(&q)
                                    {
                                        continue;
                                    }
                                    if ui.small_button(format!("+ {}", m.name)).clicked() {
                                        let mut entry = BoardingVesselEntry::new(
                                            m.model_path.clone(),
                                            m.name.clone(),
                                            35,
                                        );
                                        entry.rot_y_offset_deg = m.default_rotation_deg[1];
                                        cfg.default_vessel_pool.push(entry);
                                        dirty = true;
                                    }
                                }
                            });
                    });
                },
            );
        }
    }

    if dirty {
        write_traffic_port_config(a, &cfg);
    }
}
