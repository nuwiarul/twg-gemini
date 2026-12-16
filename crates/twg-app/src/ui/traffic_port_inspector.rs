use bevy_egui::egui;
use twg_shared::{
    models::Anim,
    traffic_anim::OvertakeSide,
    traffic_boarding::{
        BoardingVesselEntry, VesselActivityMode, build_parallel_boarding_lane,
    },
    traffic_gate::{GateBarrierStyle, GateTrafficCondition, build_parallel_booth_lane},
    traffic_port::{
        PortAlertStatus, PortBerthCategory, PortBerthConfig, PortLaneRef,
        parse_traffic_port_config, write_traffic_port_config,
    },
};

use crate::{
    map::camera::TacticalCamera,
    scene::route_edit::RouteEditState,
    state::{AppState, DrawingPortKind, PlaybackState, ToolMode},
    ui::spinner::{SpinnerConfig, numeric_spinner, numeric_spinner_u32_w, numeric_spinner_w},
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

fn toggle_lane_edit(
    state: &mut AppState,
    route_edit: &mut RouteEditState,
    anim_id: uuid::Uuid,
    encoded: usize,
) {
    if route_edit.editing_anim_id == Some(anim_id) && route_edit.traffic_lane_idx == Some(encoded) {
        route_edit.clear();
    } else {
        state.traffic_scale_preview = None;
        route_edit.editing_anim_id = Some(anim_id);
        route_edit.traffic_lane_idx = Some(encoded);
        route_edit.selected_waypoint = None;
        route_edit.add_point_on_map_mode = false;
    }
}

fn enter_lane_edit(route_edit: &mut RouteEditState, anim_id: uuid::Uuid, encoded: usize) {
    route_edit.editing_anim_id = Some(anim_id);
    route_edit.traffic_lane_idx = Some(encoded);
    route_edit.selected_waypoint = None;
}

/// Renders the Vessel Pool editor + live 3D berth calibration Preview button,
/// matching `Masuk Kapal / Gedung` (`traffic_boarding`) 1-to-1.
#[allow(clippy::too_many_arguments)]
fn draw_port_vessel_pool_cards(
    ui: &mut egui::Ui,
    state: &mut AppState,
    anim_id: uuid::Uuid,
    preview_berth_idx: usize,
    has_berth: bool,
    is_default_pool: bool,
    vessels: &mut Vec<BoardingVesselEntry>,
    editable: bool,
    id_prefix: &'static str,
) -> bool {
    let mut changed = false;
    ui.label(
        egui::RichText::new(
            "Klik 'Preview' pada kapal untuk kalibrasi Skala, Rotasi Sandar & Tinggi Air langsung di dermaga sebelum Play.",
        )
        .size(9.5)
        .color(egui::Color32::from_rgb(125, 211, 252)),
    );
    if !has_berth {
        ui.label(
            egui::RichText::new(
                "Gambar 'Kapal Datang' (Cyan) di dermaga terlebih dahulu untuk mengaktifkan Preview Kapal 3D.",
            )
            .size(9.5)
            .color(egui::Color32::from_rgb(251, 191, 36)),
        );
    }
    ui.add_space(3.0);

    let mut del_vessel_idx: Option<usize> = None;
    for idx in 0..vessels.len() {
        let vid = vessels[idx].id;
        let preview_key = (anim_id, preview_berth_idx, idx, is_default_pool);
        let is_prev = state.port_vessel_preview == Some(preview_key);
        egui::Frame::new()
            .fill(if is_prev {
                egui::Color32::from_rgb(12, 46, 62)
            } else {
                egui::Color32::from_rgb(15, 23, 42)
            })
            .stroke(egui::Stroke::new(
                1.0,
                if is_prev {
                    egui::Color32::from_rgb(56, 189, 248)
                } else {
                    egui::Color32::from_rgb(44, 62, 92)
                },
            ))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::same(5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let nw = (ui.available_width() - 96.0).clamp(50.0, 130.0);
                    if ui
                        .add_enabled(
                            editable,
                            egui::TextEdit::singleline(&mut vessels[idx].name).desired_width(nw),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    let pbtn = egui::Button::new(
                        egui::RichText::new(if is_prev { "Tutup" } else { "Preview" })
                            .size(9.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(if is_prev {
                        egui::Color32::from_rgb(180, 83, 9)
                    } else {
                        egui::Color32::from_rgb(14, 116, 144)
                    })
                    .small();
                    if ui.add_enabled(has_berth, pbtn).clicked() {
                        if is_prev {
                            state.port_vessel_preview = None;
                        } else {
                            state.boarding_vessel_preview = None;
                            state.port_vessel_preview = Some(preview_key);
                        }
                    }
                    if editable
                        && ui
                            .small_button(
                                egui::RichText::new("X")
                                    .color(egui::Color32::from_rgb(248, 113, 113)),
                            )
                            .clicked()
                    {
                        del_vessel_idx = Some(idx);
                    }
                });

                ui.add_enabled_ui(editable, |ui| {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        let gap = ui.spacing().item_spacing.x;
                        let w = ((ui.available_width() - gap) * 0.5).floor().max(56.0);
                        for act_mode in VesselActivityMode::ALL {
                            let active = vessels[idx].activity_mode == *act_mode;
                            let fill = if !active {
                                egui::Color32::from_rgb(30, 41, 59)
                            } else if *act_mode == VesselActivityMode::UnloadThenLoad {
                                egui::Color32::from_rgb(126, 34, 206)
                            } else {
                                egui::Color32::from_rgb(14, 116, 144)
                            };
                            let btn = egui::Button::new(
                                egui::RichText::new(act_mode.label())
                                    .size(9.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(fill)
                            .min_size(egui::vec2(w, 20.0));
                            if ui.add(btn).clicked() && !active {
                                vessels[idx].activity_mode = *act_mode;
                                changed = true;
                            }
                        }
                    });
                    if vessels[idx].activity_mode == VesselActivityMode::UnloadThenLoad {
                        ui.horizontal(|ui| {
                            ui.label("Bongkar (mobil):");
                            let prev = vessels[idx].unload_count;
                            let spin_w = (ui.available_width() - 2.0).max(70.0);
                            numeric_spinner_u32_w(
                                ui,
                                (id_prefix, "unl", vid),
                                &mut vessels[idx].unload_count,
                                spin_w,
                                1,
                                500,
                                1,
                                0.25,
                            );
                            if vessels[idx].unload_count != prev {
                                changed = true;
                            }
                        });
                    }
                    ui.horizontal(|ui| {
                        ui.label("Muat (mobil):");
                        let prev = vessels[idx].capacity;
                        let spin_w = (ui.available_width() - 2.0).max(70.0);
                        numeric_spinner_u32_w(
                            ui,
                            (id_prefix, "cap", vid),
                            &mut vessels[idx].capacity,
                            spin_w,
                            1,
                            500,
                            1,
                            0.25,
                        );
                        if vessels[idx].capacity != prev {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Skala 3D:");
                        let prev = vessels[idx].scale;
                        numeric_spinner(
                            ui,
                            (id_prefix, "sc", vid),
                            &mut vessels[idx].scale,
                            SpinnerConfig {
                                min: 0.01,
                                max: 50.0,
                                step: 0.05,
                                drag_speed: 0.02,
                                decimals: 2,
                                suffix: "x",
                                wrap_around: false,
                            },
                        );
                        if (vessels[idx].scale - prev).abs() > 1e-6 {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Rotasi Jalan 3D:").on_hover_text(
                            "Kalibrasi haluan depan model 3D saat berlayar di laut (default 0° agar moncong depan lurus searah lintasan)",
                        );
                        let prev = vessels[idx].rot_y_offset_deg;
                        numeric_spinner(
                            ui,
                            (id_prefix, "ry", vid),
                            &mut vessels[idx].rot_y_offset_deg,
                            SpinnerConfig {
                                min: 0.0,
                                max: 360.0,
                                step: 15.0,
                                drag_speed: 1.0,
                                decimals: 0,
                                suffix: "°",
                                wrap_around: true,
                            },
                        );
                        if (vessels[idx].rot_y_offset_deg - prev).abs() > 1e-6 {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Rotasi Datang (Sandar):").on_hover_text(
                            "Sudut Y relatif saat kapal parkir/sandar di dermaga (0° lurus, 180° putar mundur masuk ramp, ±90° menyamping).",
                        );
                        let prev = vessels[idx].dock_rot_y_deg;
                        numeric_spinner(
                            ui,
                            (id_prefix, "dry", vid),
                            &mut vessels[idx].dock_rot_y_deg,
                            SpinnerConfig {
                                min: -180.0,
                                max: 180.0,
                                step: 15.0,
                                drag_speed: 1.0,
                                decimals: 0,
                                suffix: "°",
                                wrap_around: false,
                            },
                        );
                        if (vessels[idx].dock_rot_y_deg - prev).abs() > 1e-6 {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Rotasi Berangkat:").on_hover_text(
                            "Sudut manuver awal saat lepas sandar sebelum kembali berlayar lurus moncong depan.",
                        );
                        let prev = vessels[idx].departure_rot_y_deg;
                        numeric_spinner(
                            ui,
                            (id_prefix, "depry", vid),
                            &mut vessels[idx].departure_rot_y_deg,
                            SpinnerConfig {
                                min: -180.0,
                                max: 180.0,
                                step: 15.0,
                                drag_speed: 1.0,
                                decimals: 0,
                                suffix: "°",
                                wrap_around: false,
                            },
                        );
                        if (vessels[idx].departure_rot_y_deg - prev).abs() > 1e-6 {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Jarak Manuver:").on_hover_text(
                            "Jarak dari dermaga (meter) tempat kapal berputar halus saat parkir datang & lepas sandar.",
                        );
                        let prev = vessels[idx].maneuver_distance_m;
                        numeric_spinner(
                            ui,
                            (id_prefix, "mand", vid),
                            &mut vessels[idx].maneuver_distance_m,
                            SpinnerConfig {
                                min: 2.0,
                                max: 200.0,
                                step: 2.0,
                                drag_speed: 0.5,
                                decimals: 0,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                        if (vessels[idx].maneuver_distance_m - prev).abs() > 1e-6 {
                            changed = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Tinggi Air Y:");
                        let prev = vessels[idx].y_offset_m;
                        numeric_spinner(
                            ui,
                            (id_prefix, "yoff", vid),
                            &mut vessels[idx].y_offset_m,
                            SpinnerConfig {
                                min: -30.0,
                                max: 50.0,
                                step: 0.2,
                                drag_speed: 0.1,
                                decimals: 1,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                        if (vessels[idx].y_offset_m - prev).abs() > 1e-6 {
                            changed = true;
                        }
                    });
                });
            });
        ui.add_space(3.0);
    }

    if let Some(di) = del_vessel_idx
        && di < vessels.len()
    {
        vessels.remove(di);
        state.port_vessel_preview = None;
        changed = true;
    }

    // Add 3D vessel model from catalog (matching Masuk Kapal / Gedung)
    if editable {
        ui.add_space(2.0);
        ui.add(
            egui::TextEdit::singleline(&mut state.boarding_vessel_search)
                .hint_text("Cari model kapal 3D di katalog...")
                .desired_width(f32::INFINITY),
        );
        let q = state.boarding_vessel_search.trim().to_lowercase();
        let mut candidates: Vec<(String, String, f64, bool)> = state
            .catalog
            .iter()
            .filter(|m| m.ready && state.is_model_path_allowed(&m.model_path))
            .filter(|m| {
                if q.is_empty() {
                    true
                } else {
                    m.name.to_lowercase().contains(&q)
                        || m.category.to_lowercase().contains(&q)
                        || m.model_path.to_lowercase().contains(&q)
                }
            })
            .map(|m| {
                let nm = m.name.to_lowercase();
                let cat = m.category.to_lowercase();
                let is_ship = cat.contains("kapal")
                    || cat.contains("laut")
                    || cat.contains("ship")
                    || nm.contains("kapal")
                    || nm.contains("ferry")
                    || nm.contains("feri")
                    || nm.contains("kmp")
                    || nm.contains("lcm")
                    || nm.contains("ship")
                    || nm.contains("boat");
                (
                    m.model_path.clone(),
                    m.name.clone(),
                    m.default_rotation_deg[1],
                    is_ship,
                )
            })
            .collect();
        candidates.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.1.cmp(&b.1)));
        egui::ScrollArea::vertical()
            .id_salt((id_prefix, "vessel_cat_scroll"))
            .max_height(105.0)
            .show(ui, |ui| {
                for (mpath, mname, def_ry, _) in candidates.into_iter().take(12) {
                    ui.horizontal(|ui| {
                        if ui.small_button("+").clicked() {
                            let default_cap = if vessels.len() % 2 == 0 { 35 } else { 55 };
                            let mut entry =
                                BoardingVesselEntry::new(mpath, mname.clone(), default_cap);
                            entry.rot_y_offset_deg = def_ry;
                            vessels.push(entry);
                            changed = true;
                        }
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(mname)
                                    .size(9.5)
                                    .color(egui::Color32::from_rgb(203, 213, 225)),
                            )
                            .truncate(),
                        );
                    });
                }
            });
    }

    changed
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_traffic_port_inspector_cards(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    playback: &mut PlaybackState,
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
        state.port_vessel_preview = None;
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

            let preview_lane_geom: Option<Vec<[f64; 3]>> =
                cfg.all_geoms().first().map(|g| g.to_vec());
            if super::right_panel::draw_traffic_queue_vehicle_pool_card(
                ui,
                state,
                tcam,
                playback,
                route_edit,
                a.id,
                &mut cfg.vehicle_pool,
                preview_lane_geom.as_deref(),
                editable,
            ) {
                dirty = true;
            }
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
                                    if has_56 && ui.small_button("Ed 5-6").clicked() {
                                        toggle_lane_edit(
                                            state,
                                            route_edit,
                                            a.id,
                                            PortLaneRef::Stage56(i).encode(),
                                        );
                                    }
                                    if ui.small_button("Ed 4-5").clicked() {
                                        toggle_lane_edit(
                                            state,
                                            route_edit,
                                            a.id,
                                            PortLaneRef::Stage45(i).encode(),
                                        );
                                    }
                                    if ui.small_button("5-6").on_hover_text("Gambar jalur keluar Kargo 5-6").clicked() {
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
                        if cfg.show_3d_barriers {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("Model Gate:")
                                        .size(10.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(125, 211, 252)),
                                );
                                for st in GateBarrierStyle::ALL {
                                    let active = cfg.barrier_style == *st;
                                    let btn = egui::Button::new(
                                        egui::RichText::new(st.short_label())
                                            .size(9.5)
                                            .strong()
                                            .color(if active {
                                                egui::Color32::WHITE
                                            } else {
                                                egui::Color32::from_rgb(203, 213, 225)
                                            }),
                                    )
                                    .fill(if active {
                                        egui::Color32::from_rgb(2, 132, 199)
                                    } else {
                                        egui::Color32::from_rgb(30, 41, 59)
                                    });
                                    if ui.add(btn).clicked() && !active {
                                        cfg.barrier_style = *st;
                                        dirty = true;
                                    }
                                }
                            });
                            ui.add_space(2.0);
                            let is_scaling_gate = state
                                .selected_gate_barrier
                                .is_some_and(|(aid, _)| aid == a.id)
                                || (state.tool_mode == ToolMode::ScaleMarker
                                    && state.traffic_scale_preview.is_none());
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("Skala Gate:")
                                        .size(10.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(253, 224, 71)),
                                );
                                if numeric_spinner_w(
                                    ui,
                                    "port_gate_scale",
                                    &mut cfg.barrier_scale,
                                    76.0,
                                    SpinnerConfig {
                                        min: 0.05,
                                        max: 20.0,
                                        step: 0.1,
                                        drag_speed: 0.05,
                                        decimals: 2,
                                        suffix: "x",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                                if !cfg.booth_lanes.is_empty() {
                                    let gz_btn = egui::Button::new(
                                        egui::RichText::new(if is_scaling_gate {
                                            "Gizmo Aktif"
                                        } else {
                                            "Gizmo Scale"
                                        })
                                        .size(9.5)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                    )
                                    .fill(if is_scaling_gate {
                                        egui::Color32::from_rgb(21, 128, 61)
                                    } else {
                                        egui::Color32::from_rgb(51, 65, 85)
                                    });
                                    if ui
                                        .add(gz_btn)
                                        .on_hover_text(
                                            "Tampilkan Gizmo Scale 3D pada Palang Gate di peta untuk memperkecil/memperbesar dengan drag",
                                        )
                                        .clicked()
                                    {
                                        if is_scaling_gate {
                                            state.selected_gate_barrier = None;
                                            if state.tool_mode == ToolMode::ScaleMarker {
                                                state.tool_mode = ToolMode::Select;
                                            }
                                        } else if let Some(b) = cfg.booth_lanes.first() {
                                            state.traffic_scale_preview = None;
                                            state.selected_traffic_light = None;
                                            state.selected_gate_barrier = Some((a.id, b.id));
                                            state.tool_mode = ToolMode::ScaleMarker;
                                            route_edit.clear();
                                        }
                                    }
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Panjang Palang:").size(10.0));
                                if numeric_spinner_w(
                                    ui,
                                    "port_gate_width",
                                    &mut cfg.barrier_width_m,
                                    72.0,
                                    SpinnerConfig {
                                        min: 0.5,
                                        max: 30.0,
                                        step: 0.2,
                                        drag_speed: 0.1,
                                        decimals: 1,
                                        suffix: "m",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                                ui.label(egui::RichText::new("Naik/Turun:").size(10.0));
                                if numeric_spinner_w(
                                    ui,
                                    "port_gate_anim",
                                    &mut cfg.barrier_anim_sec,
                                    66.0,
                                    SpinnerConfig {
                                        min: 0.15,
                                        max: 3.0,
                                        step: 0.1,
                                        drag_speed: 0.05,
                                        decimals: 2,
                                        suffix: "s",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                            });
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
                                        if has_conn {
                                            let enc = PortLaneRef::BerthConnector(b_idx).encode();
                                            let is_ed = route_edit.editing_anim_id == Some(a.id)
                                                && route_edit.traffic_lane_idx == Some(enc);
                                            let ebtn = egui::Button::new(
                                                egui::RichText::new(if is_ed { "Selesai" } else { "Edit" })
                                                    .size(9.5)
                                                    .color(egui::Color32::WHITE),
                                            )
                                            .fill(if is_ed {
                                                egui::Color32::from_rgb(5, 150, 105)
                                            } else {
                                                egui::Color32::from_rgb(51, 65, 85)
                                            })
                                            .small();
                                            if ui.add(ebtn).clicked() {
                                                toggle_lane_edit(state, route_edit, a.id, enc);
                                            }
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
                            // Rute Kapal Datang (Cyan) — Gambar/Ulang + Edit Titik + Hapus
                            let arr_ok = berth.vessel_arrival_geom.len() >= 2;
                            let arr_enc = PortLaneRef::BerthVesselArrival(b_idx).encode();
                            let arr_editing = route_edit.editing_anim_id == Some(a.id)
                                && route_edit.traffic_lane_idx == Some(arr_enc);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(if arr_ok {
                                        format!(
                                            "Kapal Datang ({} ttk)",
                                            berth.vessel_arrival_geom.len()
                                        )
                                    } else {
                                        "Kapal Datang (kosong)".to_string()
                                    })
                                    .size(9.5)
                                    .strong()
                                    .color(egui::Color32::from_rgb(34, 211, 238)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if arr_ok
                                            && ui
                                                .small_button(
                                                    egui::RichText::new("X").color(
                                                        egui::Color32::from_rgb(248, 113, 113),
                                                    ),
                                                )
                                                .on_hover_text("Hapus jalur Kapal Datang")
                                                .clicked()
                                        {
                                            berth.vessel_arrival_geom.clear();
                                            if arr_editing {
                                                route_edit.clear();
                                            }
                                            state.port_vessel_preview = None;
                                            dirty = true;
                                        }
                                        if arr_ok {
                                            let ebtn = egui::Button::new(
                                                egui::RichText::new(if arr_editing {
                                                    "Selesai"
                                                } else {
                                                    "Edit"
                                                })
                                                .size(9.5)
                                                .color(egui::Color32::WHITE),
                                            )
                                            .fill(if arr_editing {
                                                egui::Color32::from_rgb(5, 150, 105)
                                            } else {
                                                egui::Color32::from_rgb(51, 65, 85)
                                            })
                                            .small();
                                            if ui
                                                .add(ebtn)
                                                .on_hover_text(
                                                    "Edit titik jalur Kapal Datang langsung di peta",
                                                )
                                                .clicked()
                                            {
                                                toggle_lane_edit(state, route_edit, a.id, arr_enc);
                                            }
                                        }
                                        let dbtn = egui::Button::new(
                                            egui::RichText::new(if arr_ok {
                                                "Ulang"
                                            } else {
                                                "+ Gambar"
                                            })
                                            .size(9.5)
                                            .color(egui::Color32::WHITE),
                                        )
                                        .fill(egui::Color32::from_rgb(8, 145, 178))
                                        .small();
                                        if ui.add(dbtn).clicked() {
                                            start_draw(
                                                state,
                                                DrawingPortKind::BerthVesselArrival(b_idx),
                                                "Zona 3: Gambar Rute Kapal Datang (Cyan -> titik sandar), tekan Enter.",
                                            );
                                        }
                                    },
                                );
                            });

                            // Rute Kapal Pergi (Kuning) — Gambar/Ulang + Edit Titik + Hapus
                            let dep_ok = berth.vessel_departure_geom.len() >= 2;
                            let dep_enc = PortLaneRef::BerthVesselDeparture(b_idx).encode();
                            let dep_editing = route_edit.editing_anim_id == Some(a.id)
                                && route_edit.traffic_lane_idx == Some(dep_enc);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(if dep_ok {
                                        format!(
                                            "Kapal Pergi ({} ttk)",
                                            berth.vessel_departure_geom.len()
                                        )
                                    } else {
                                        "Kapal Pergi (kosong)".to_string()
                                    })
                                    .size(9.5)
                                    .strong()
                                    .color(egui::Color32::from_rgb(250, 204, 21)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if dep_ok
                                            && ui
                                                .small_button(
                                                    egui::RichText::new("X").color(
                                                        egui::Color32::from_rgb(248, 113, 113),
                                                    ),
                                                )
                                                .on_hover_text("Hapus jalur Kapal Pergi")
                                                .clicked()
                                        {
                                            berth.vessel_departure_geom.clear();
                                            if dep_editing {
                                                route_edit.clear();
                                            }
                                            dirty = true;
                                        }
                                        if dep_ok {
                                            let ebtn = egui::Button::new(
                                                egui::RichText::new(if dep_editing {
                                                    "Selesai"
                                                } else {
                                                    "Edit"
                                                })
                                                .size(9.5)
                                                .color(egui::Color32::WHITE),
                                            )
                                            .fill(if dep_editing {
                                                egui::Color32::from_rgb(5, 150, 105)
                                            } else {
                                                egui::Color32::from_rgb(51, 65, 85)
                                            })
                                            .small();
                                            if ui
                                                .add(ebtn)
                                                .on_hover_text(
                                                    "Edit titik jalur Kapal Pergi langsung di peta",
                                                )
                                                .clicked()
                                            {
                                                toggle_lane_edit(state, route_edit, a.id, dep_enc);
                                            }
                                        }
                                        let dbtn = egui::Button::new(
                                            egui::RichText::new(if dep_ok {
                                                "Ulang"
                                            } else {
                                                "+ Gambar"
                                            })
                                            .size(9.5)
                                            .color(egui::Color32::WHITE),
                                        )
                                        .fill(egui::Color32::from_rgb(202, 138, 4))
                                        .small();
                                        if ui.add(dbtn).clicked() {
                                            start_draw(
                                                state,
                                                DrawingPortKind::BerthVesselDeparture(b_idx),
                                                "Zona 3: Gambar Rute Kapal Pergi (Kuning, dari titik sandar ke laut), tekan Enter.",
                                            );
                                        }
                                    },
                                );
                            });

                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new(if berth.vessel_pool.is_empty() {
                                    "Pool Kapal Khusus Dermaga (kosong -> pakai Pool Kapal Default di Tab Z4)"
                                        .to_string()
                                } else {
                                    format!("Pool Kapal Khusus Dermaga ({})", berth.vessel_pool.len())
                                })
                                .size(10.0)
                                .strong()
                                .color(egui::Color32::from_rgb(226, 232, 240)),
                            );
                            let has_this_berth = berth.vessel_arrival_geom.len() >= 2;
                            if draw_port_vessel_pool_cards(
                                ui,
                                state,
                                a.id,
                                b_idx,
                                has_this_berth,
                                false,
                                &mut berth.vessel_pool,
                                editable,
                                "port_bship",
                            ) {
                                dirty = true;
                            }
                        });
                    },
                );

                if delete_this_berth {
                    cfg.berths.remove(b_idx);
                    state.port_vessel_preview = None;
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
                    "Zona 4A — Penghubung Bongkar / Kolektor ({})",
                    cfg.unload_connector_lanes.len()
                ),
                |ui| {
                    ui.label(
                        egui::RichText::new(
                            "Hubungkan titik akhir jalur Bongkar tiap dermaga ke titik awal Keluar Bersama. Bisa 1 garis panjang (T-Junction otomatis di depan semua dermaga) atau beberapa cabang yang saling auto-snap — mobil otomatis antre bergantian di persimpangan!",
                        )
                        .size(9.5)
                        .color(egui::Color32::from_rgb(240, 171, 252)),
                    );
                    ui.add_space(4.0);
                    ui.add_enabled_ui(editable, |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    egui::RichText::new("+ Gambar Penghubung Bongkar (Auto-Snap)")
                                        .size(10.0)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                )
                                .fill(egui::Color32::from_rgb(192, 38, 211))
                                .min_size(egui::vec2(ui.available_width(), 24.0)),
                            )
                            .clicked()
                        {
                            start_draw(
                                state,
                                DrawingPortKind::UnloadConnector,
                                "Zona 4: Gambar Jalur Penghubung Bongkar (Magenta) dari ujung Bongkar / antar cabang menuju awal Keluar Bersama (auto-snap 18m), tekan Enter.",
                            );
                        }
                        let mut rm_conn = None;
                        for (i, l) in cfg.unload_connector_lanes.iter().enumerate() {
                            let enc = PortLaneRef::UnloadConnector(i).encode();
                            let is_ed = route_edit.editing_anim_id == Some(a.id)
                                && route_edit.traffic_lane_idx == Some(enc);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(&l.name)
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(245, 208, 254)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("X").clicked() {
                                            rm_conn = Some(i);
                                        }
                                        let ebtn = egui::Button::new(
                                            egui::RichText::new(if is_ed {
                                                "Selesai"
                                            } else {
                                                "Edit"
                                            })
                                            .size(9.5)
                                            .color(egui::Color32::WHITE),
                                        )
                                        .fill(if is_ed {
                                            egui::Color32::from_rgb(5, 150, 105)
                                        } else {
                                            egui::Color32::from_rgb(51, 65, 85)
                                        })
                                        .small();
                                        if ui.add(ebtn).clicked() {
                                            toggle_lane_edit(state, route_edit, a.id, enc);
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(i) = rm_conn {
                            cfg.unload_connector_lanes.remove(i);
                            route_edit.clear();
                            dirty = true;
                        }
                    });
                },
            );

            section_frame(
                ui,
                &format!(
                    "Zona 4B — Jalur Keluar Bongkar Bersama ({})",
                    cfg.unload_exit_lanes.len()
                ),
                |ui| {
                    ui.label(
                        egui::RichText::new(
                            "Opsional: koridor utama keluar pelabuhan tempat semua kendaraan bongkar dari Penghubung / Dermaga menyatu keluar.",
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
                            let enc = PortLaneRef::UnloadExit(i).encode();
                            let is_ed = route_edit.editing_anim_id == Some(a.id)
                                && route_edit.traffic_lane_idx == Some(enc);
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new(&l.name).size(10.0));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("X").clicked() {
                                            rm = Some(i);
                                        }
                                        let ebtn = egui::Button::new(
                                            egui::RichText::new(if is_ed {
                                                "Selesai"
                                            } else {
                                                "Edit"
                                            })
                                            .size(9.5)
                                            .color(egui::Color32::WHITE),
                                        )
                                        .fill(if is_ed {
                                            egui::Color32::from_rgb(5, 150, 105)
                                        } else {
                                            egui::Color32::from_rgb(51, 65, 85)
                                        })
                                        .small();
                                        if ui.add(ebtn).clicked() {
                                            toggle_lane_edit(state, route_edit, a.id, enc);
                                        }
                                    },
                                );
                            });
                        }
                        if let Some(i) = rm {
                            cfg.unload_exit_lanes.remove(i);
                            route_edit.clear();
                            dirty = true;
                        }

                        ui.add_space(4.0);
                        ui.separator();
                        if ui
                            .checkbox(
                                &mut cfg.exit_random_speed_overtake,
                                "Kecepatan Acak & Saling Salip di Jalur Keluar",
                            )
                            .on_hover_text(
                                "Saat kendaraan masuk Jalur Keluar Bersama, kecepatannya diacak (mobil/motor lebih cepat dari truk) sehingga bisa saling menyalip dengan mulus.",
                            )
                            .changed()
                        {
                            dirty = true;
                        }
                        if cfg.exit_random_speed_overtake {
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Min").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    "port_ex_vmin",
                                    &mut cfg.exit_speed_min_mps,
                                    74.0,
                                    SpinnerConfig {
                                        min: 2.0,
                                        max: 40.0,
                                        step: 0.5,
                                        drag_speed: 0.1,
                                        decimals: 1,
                                        suffix: "m/s",
                                        wrap_around: false,
                                    },
                                ) {
                                    if cfg.exit_speed_max_mps < cfg.exit_speed_min_mps {
                                        cfg.exit_speed_max_mps = cfg.exit_speed_min_mps;
                                    }
                                    dirty = true;
                                }
                                ui.label(egui::RichText::new("Max").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    "port_ex_vmax",
                                    &mut cfg.exit_speed_max_mps,
                                    74.0,
                                    SpinnerConfig {
                                        min: 2.0,
                                        max: 50.0,
                                        step: 0.5,
                                        drag_speed: 0.1,
                                        decimals: 1,
                                        suffix: "m/s",
                                        wrap_around: false,
                                    },
                                ) {
                                    if cfg.exit_speed_min_mps > cfg.exit_speed_max_mps {
                                        cfg.exit_speed_min_mps = cfg.exit_speed_max_mps;
                                    }
                                    dirty = true;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(egui::RichText::new("Lebar Salip").size(9.5));
                                if numeric_spinner_w(
                                    ui,
                                    "port_ex_lat",
                                    &mut cfg.exit_overtake_offset_m,
                                    72.0,
                                    SpinnerConfig {
                                        min: 1.8,
                                        max: 8.0,
                                        step: 0.2,
                                        drag_speed: 0.05,
                                        decimals: 1,
                                        suffix: "m",
                                        wrap_around: false,
                                    },
                                ) {
                                    dirty = true;
                                }
                                ui.label(egui::RichText::new("Sisi").size(9.5));
                                for side in OvertakeSide::ALL {
                                    if ui
                                        .selectable_label(
                                            cfg.exit_overtake_side == *side,
                                            match side {
                                                OvertakeSide::Right => "Kanan",
                                                OvertakeSide::Left => "Kiri",
                                            },
                                        )
                                        .clicked()
                                    {
                                        cfg.exit_overtake_side = *side;
                                        dirty = true;
                                    }
                                }
                            });
                        }
                    });
                },
            );

            section_frame(
                ui,
                &format!("Pool Kapal 3D Default ({})", cfg.default_vessel_pool.len()),
                |ui| {
                    let preview_berth_idx = cfg
                        .berths
                        .get(state.port_selected_berth_idx)
                        .filter(|b| b.vessel_arrival_geom.len() >= 2)
                        .map(|_| state.port_selected_berth_idx)
                        .or_else(|| {
                            cfg.berths
                                .iter()
                                .position(|b| b.vessel_arrival_geom.len() >= 2)
                        });
                    let has_any_berth = preview_berth_idx.is_some();
                    if draw_port_vessel_pool_cards(
                        ui,
                        state,
                        a.id,
                        preview_berth_idx.unwrap_or(0),
                        has_any_berth,
                        true,
                        &mut cfg.default_vessel_pool,
                        editable,
                        "port_dv",
                    ) {
                        dirty = true;
                    }
                },
            );
        }
    }

    if dirty {
        write_traffic_port_config(a, &cfg);
    }
}
