use bevy_egui::egui;
use twg_shared::{
    api::CreateAnimRequest,
    environment_anim::{
        ANIM_TYPE_EARTHQUAKE_SIM, ANIM_TYPE_LANDSLIDE_SIM, ANIM_TYPE_RAIN_SIM,
        ANIM_TYPE_TSUNAMI_SIM, ANIM_TYPE_VOLCANO_SIM, ANIM_TYPE_WIND_SIM, EarthquakeAnimConfig,
        EarthquakePreset, EarthquakeRadiusUnit, LandslideAffectedObject, LandslideAnimConfig,
        LandslideBurialMode, LandslideEndBehavior, LandslideFallPose, LandslideObjectBehavior,
        LandslidePreset, RainAnimConfig, RainCoverage, RainPreset, TornadoMotion,
        TsunamiAnimConfig, TsunamiEndBehavior, TsunamiPreset, TsunamiSweepPose,
        TsunamiSweptObject, TsunamiWidthUnit, VolcanoAnimConfig, VolcanoPreset, WaterAnimConfig,
        WaterEdgeStyle, WaterFloatPose, WaterObjectBehavior, WaterSimKind, WaterSinkTrigger,
        WaterTrackedObject, WindAnimConfig, WindCoverage, WindPreset, WindSimMode,
        is_earthquake_anim, is_landslide_anim, is_rain_anim, is_tsunami_anim, is_volcano_anim,
        is_water_anim, is_wind_anim, parse_earthquake_anim_config, parse_landslide_anim_config,
        parse_rain_anim_config, parse_tsunami_anim_config, parse_volcano_anim_config,
        parse_water_anim_config, parse_wind_anim_config, point_in_water_polygon_lnglat,
        write_earthquake_anim_config, write_landslide_anim_config, write_rain_anim_config,
        write_tsunami_anim_config, write_volcano_anim_config, write_water_anim_config,
        write_wind_anim_config,
    },
    models::Anim,
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    net::client::{ApiClientBridge, ApiCommand},
    scene::{markers::current_auth, terrain::is_terrain_marker},
    state::{
        AnimRunStatus, AppState, PlaybackState, SelectedEntity, ToolMode, WaterSinkRunState,
    },
    ui::{
        right_panel::inspector_card,
        spinner::{SpinnerConfig, numeric_spinner_w},
    },
};

pub fn anim_summary(state: &AppState, anim: &Anim) -> String {
    if is_water_anim(anim) {
        let cfg = parse_water_anim_config(anim);
        let pts = anim.geom.len();
        let obj_note = if !cfg.water_objects.is_empty() {
            format!("  •  {} objek", cfg.water_objects.len())
        } else {
            String::new()
        };
        match cfg.kind {
            WaterSimKind::Flood => format!(
                "{}  •  Naik {:.1}m -> {:.1}m ({:.0} dtk)  •  {} titik{obj_note}",
                cfg.kind.label(),
                cfg.start_level_m,
                cfg.target_level_m,
                cfg.rise_duration_sec,
                pts
            ),
            WaterSimKind::Ocean | WaterSimKind::River => format!(
                "{}  •  Ombak {:.2}m  •  Arus {:.1} m/s  •  {} titik{obj_note}",
                cfg.kind.label(),
                cfg.wave_height_m,
                cfg.flow_speed_mps,
                pts
            ),
        }
    } else if is_rain_anim(anim) {
        let cfg = parse_rain_anim_config(anim);
        let cov = match cfg.coverage {
            RainCoverage::Global => "Seluruh Area".to_string(),
            RainCoverage::LocalArea => format!("Lokal r={:.0}m", cfg.radius_m),
        };
        let bolt = if cfg.lightning_enabled {
            "  •  Petir"
        } else {
            ""
        };
        format!(
            "{}  •  {}  •  Angin {:.0} m/s{bolt}",
            cfg.preset.label(),
            cov,
            cfg.wind_speed_mps
        )
    } else if is_volcano_anim(anim) {
        let cfg = parse_volcano_anim_config(anim);
        let terrain_name = cfg
            .terrain_marker_id
            .and_then(|tid| state.markers.iter().find(|m| m.id == tid))
            .map(|m| m.name.as_str())
            .unwrap_or("Belum pilih Terrain 3D");
        let extras = match (cfg.lava_flow_enabled, cfg.pyroclastic_enabled) {
            (true, true) => "Lava + Awan Panas",
            (true, false) => "Aliran Lava",
            (false, true) => "Awan Panas",
            (false, false) => "Asap Kawah",
        };
        format!(
            "{}  •  {}  •  Abu {:.0}m ({extras})",
            cfg.preset.label(),
            terrain_name,
            cfg.plume_height_m
        )
    } else if is_earthquake_anim(anim) {
        let cfg = parse_earthquake_anim_config(anim);
        let dur_txt = if cfg.continuous {
            "Terus".to_string()
        } else {
            format!("{:.0} dtk", cfg.duration_sec)
        };
        let after = if !cfg.continuous && cfg.aftershock_enabled {
            " + Susulan"
        } else {
            ""
        };
        format!(
            "M {:.1}  •  Radius {}  •  {dur_txt}{after}",
            cfg.magnitude,
            cfg.formatted_radius()
        )
    } else if is_wind_anim(anim) {
        let cfg = parse_wind_anim_config(anim);
        match cfg.mode {
            WindSimMode::StrongWind => {
                let cov = match cfg.coverage {
                    WindCoverage::Global => "Seluruh Area".to_string(),
                    WindCoverage::LocalArea => format!("Lokal r={:.0}m", cfg.area_radius_m),
                };
                format!(
                    "{}  •  {:.0} km/jam  •  {}  •  Arah {:.0}°",
                    cfg.preset.compact_label(),
                    cfg.wind_speed_kmh,
                    cov,
                    cfg.wind_dir_deg
                )
            }
            WindSimMode::Tornado => {
                let mot = match cfg.tornado_motion {
                    TornadoMotion::Stationary => "Stasioner".to_string(),
                    TornadoMotion::FollowPath => format!("Jalur ({} titik)", anim.geom.len()),
                };
                format!(
                    "{}  •  {:.0} km/jam  •  {}  •  Tinggi {:.0}m",
                    cfg.preset.compact_label(),
                    cfg.wind_speed_kmh,
                    mot,
                    cfg.funnel_height_m
                )
            }
        }
    } else if is_tsunami_anim(anim) {
        let cfg = parse_tsunami_anim_config(anim);
        let sweep_m = TsunamiAnimConfig::sweep_length_m(anim);
        let sweep_lbl = if sweep_m >= 1000.0 {
            format!("{:.2} km", sweep_m / 1000.0)
        } else {
            format!("{:.0} m", sweep_m)
        };
        format!(
            "Tinggi {:.0}m  •  Lebar {}  •  Sapuan {}  •  {} gel.",
            cfg.wave_height_m,
            cfg.formatted_width(),
            sweep_lbl,
            cfg.wave_count
        )
    } else if is_landslide_anim(anim) {
        let cfg = parse_landslide_anim_config(anim);
        let len_m = LandslideAnimConfig::path_length_m(anim);
        let obj_note = if !cfg.affected_objects.is_empty() {
            format!("  •  {} objek", cfg.affected_objects.len())
        } else {
            String::new()
        };
        format!(
            "{}  •  Lebar {:.0}m  •  Luncur {:.0}m  •  Timbunan {:.1}m{obj_note}",
            cfg.preset.compact_label(),
            cfg.width_m,
            len_m,
            cfg.mound_thickness_m
        )
    } else {
        String::new()
    }
}

pub fn draw_create(
    ui: &mut egui::Ui,
    state: &mut AppState,
    api: &ApiClientBridge,
    editable: bool,
) {
    // Card 1: Water Simulation (Ocean / River / Flood)
    let is_drawing_water = state.tool_mode == ToolMode::DrawWaterPolygon;
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(13, 28, 44))
        .stroke(egui::Stroke::new(
            1.0,
            if is_drawing_water {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(14, 165, 233)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Air — Laut / Sungai / Banjir")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(56, 189, 248)),
            );
            ui.label(
                egui::RichText::new(
                    "Pilih jenis perairan lalu gambar area poligon (>= 3 titik) di peta. Klik titik #1 atau tekan Enter untuk selesai.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for &k in WaterSimKind::ALL {
                    let sel = state.new_water_kind == k;
                    if ui.selectable_label(sel, k.short_tag()).clicked() && !sel {
                        state.new_water_kind = k;
                        let cnt = state.anims.iter().filter(|a| is_water_anim(a)).count() + 1;
                        state.new_water_name = k.default_name(cnt);
                    }
                }
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_water_name)
                        .desired_width(ui.available_width()),
                );
            });
            ui.add_space(5.0);
            let btn = egui::Button::new(
                egui::RichText::new(if is_drawing_water {
                    "Menggambar Poligon Air... (Batal)"
                } else {
                    "+ Gambar Area Air di Peta"
                })
                .size(11.0)
                .strong()
                .color(egui::Color32::WHITE),
            )
            .fill(if is_drawing_water {
                egui::Color32::from_rgb(180, 83, 9)
            } else {
                egui::Color32::from_rgb(2, 132, 199)
            })
            .min_size(egui::vec2(ui.available_width(), 24.0));
            if ui.add_enabled(editable, btn).clicked() {
                if is_drawing_water {
                    state.draft_points_lnglat.clear();
                    state.redrawing_water_anim_id = None;
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.draft_points_lnglat.clear();
                    state.redrawing_water_anim_id = None;
                    state.tool_mode = ToolMode::DrawWaterPolygon;
                    state.status_banner = Some(format!(
                        "Mode Gambar Area {} — klik minimal 3 titik di peta lalu klik titik #1 atau tekan Enter (Esc batal).",
                        state.new_water_kind.label()
                    ));
                }
            }
        });

    ui.add_space(6.0);

    // Card 2: Rain / Storm Simulation
    let is_placing_rain = state.tool_mode == ToolMode::PlaceRainZone
        && state.relocating_rain_anim_id.is_none();
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(18, 25, 42))
        .stroke(egui::Stroke::new(
            1.0,
            if is_placing_rain {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(99, 102, 241)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Simulasi Hujan & Badai")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(165, 180, 252)),
            );
            ui.label(
                egui::RichText::new(
                    "Simulasi hujan 3D dengan percikan tanah, angin, mendung & petir. Bisa global (ikut kamera) atau area lokal.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for &p in RainPreset::ALL {
                    let sel = state.new_rain_preset == p;
                    if ui.selectable_label(sel, p.label()).clicked() && !sel {
                        state.new_rain_preset = p;
                        let cnt = state.anims.iter().filter(|a| is_rain_anim(a)).count() + 1;
                        state.new_rain_name = format!("{} {cnt}", p.label());
                    }
                }
            });
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(
                    &mut state.new_rain_coverage,
                    RainCoverage::Global,
                    "Seluruh Area",
                );
                ui.selectable_value(
                    &mut state.new_rain_coverage,
                    RainCoverage::LocalArea,
                    "Area Lokal",
                );
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_rain_name)
                        .desired_width(ui.available_width()),
                );
            });
            ui.add_space(5.0);

            if state.new_rain_coverage == RainCoverage::Global {
                let btn = egui::Button::new(
                    egui::RichText::new("+ Buat Simulasi Hujan")
                        .size(11.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(egui::Color32::from_rgb(79, 70, 229))
                .min_size(egui::vec2(ui.available_width(), 24.0));
                if ui.add_enabled(editable, btn).clicked() {
                    create_rain_anim(state, api, None);
                }
            } else {
                let btn = egui::Button::new(
                    egui::RichText::new(if is_placing_rain {
                        "Klik Lokasi Hujan di Peta... (Batal)"
                    } else {
                        "+ Letakkan Zona Hujan di Peta"
                    })
                    .size(11.0)
                    .strong()
                    .color(egui::Color32::WHITE),
                )
                .fill(if is_placing_rain {
                    egui::Color32::from_rgb(180, 83, 9)
                } else {
                    egui::Color32::from_rgb(79, 70, 229)
                })
                .min_size(egui::vec2(ui.available_width(), 24.0));
                if ui.add_enabled(editable, btn).clicked() {
                    if is_placing_rain {
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.relocating_rain_anim_id = None;
                        state.tool_mode = ToolMode::PlaceRainZone;
                        state.status_banner = Some(
                            "Mode Zona Hujan Lokal: Klik lokasi pusat hujan di peta (Esc batal)."
                                .into(),
                        );
                    }
                }
            }
        });

    ui.add_space(6.0);

    // Card 3: Volcano Eruption Simulation (Gunung Meletus linked to Terrain 3D)
    let terrain_markers: Vec<(Uuid, String)> = state
        .markers
        .iter()
        .filter(|m| is_terrain_marker(m))
        .map(|m| (m.id, m.name.clone()))
        .collect();
    // Auto-select first terrain if currently selected one no longer exists
    if let Some(sel_id) = state.new_volcano_terrain_id
        && !terrain_markers.iter().any(|(id, _)| *id == sel_id)
    {
        state.new_volcano_terrain_id = None;
    }
    if state.new_volcano_terrain_id.is_none()
        && let Some((first_id, _)) = terrain_markers.first()
    {
        state.new_volcano_terrain_id = Some(*first_id);
    }

    let is_picking_volcano_create = state.tool_mode == ToolMode::PickVolcanoTerrain
        && state.picking_volcano_terrain_for_anim_id.is_none();

    egui::Frame::new()
        .fill(egui::Color32::from_rgb(36, 18, 16))
        .stroke(egui::Stroke::new(
            1.0,
            if is_picking_volcano_create {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(234, 88, 12)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Kebencanaan — Gunung Meletus (Erupsi)")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(251, 146, 60)),
            );
            ui.label(
                egui::RichText::new(
                    "Simulasi erupsi 3D terhubung ke Terrain 3D: kolom abu, lontaran batu pijar, aliran lava & awan panas mengikuti kontur lereng, petir vulkanik & zona KRB.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(203, 180, 170)),
            );
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                ui.horizontal_wrapped(|ui| {
                    for &p in VolcanoPreset::ALL {
                        let sel = state.new_volcano_preset == p;
                        let lbl = match p {
                            VolcanoPreset::Waspada => "Waspada",
                            VolcanoPreset::Explosive => "Erupsi",
                            VolcanoPreset::Effusive => "Lava",
                            VolcanoPreset::Catastrophic => "Katastrofik",
                        };
                        if ui
                            .selectable_label(sel, egui::RichText::new(lbl).size(9.5))
                            .clicked()
                            && !sel
                        {
                            state.new_volcano_preset = p;
                            let cnt = state.anims.iter().filter(|a| is_volcano_anim(a)).count() + 1;
                            state.new_volcano_name = p.default_name(cnt);
                        }
                    }
                });
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_volcano_name)
                        .desired_width((ui.available_width() - 4.0).max(60.0)),
                );
            });
            ui.add_space(4.0);

            if terrain_markers.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "Belum ada Terrain 3D di peta. Tambahkan Terrain 3D dulu dari menu Objek 3D -> Terrain 3D.",
                    )
                    .size(10.0)
                    .color(egui::Color32::from_rgb(251, 191, 36)),
                );
            } else {
                ui.label(
                    egui::RichText::new("Target Terrain 3D:")
                        .size(10.0)
                        .color(egui::Color32::from_rgb(226, 232, 240)),
                );
                let sel_label = state
                    .new_volcano_terrain_id
                    .and_then(|sid| terrain_markers.iter().find(|(id, _)| *id == sid))
                    .map(|(_, n)| n.as_str())
                    .unwrap_or("-- Pilih Terrain 3D --");
                let pick_btn_w = 78.0_f32;
                let spacing_x = ui.spacing().item_spacing.x;
                let combo_w = (ui.available_width() - pick_btn_w - spacing_x - 8.0).max(70.0);
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(editable, |ui| {
                        egui::ComboBox::from_id_salt("new_volcano_terrain_combo")
                            .width(combo_w)
                            .truncate()
                            .selected_text(sel_label)
                            .show_ui(ui, |ui| {
                                for (tid, tname) in &terrain_markers {
                                    ui.selectable_value(
                                        &mut state.new_volcano_terrain_id,
                                        Some(*tid),
                                        tname,
                                    );
                                }
                            });
                    });
                    let pick_active =
                        is_picking_volcano_create && !state.picking_volcano_create_immediately;
                    let pick_btn = egui::Button::new(
                        egui::RichText::new(if pick_active { "Batal" } else { "Pilih Peta" })
                            .size(9.5)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(if pick_active {
                        egui::Color32::from_rgb(180, 83, 9)
                    } else {
                        egui::Color32::from_rgb(154, 52, 18)
                    })
                    .min_size(egui::vec2(pick_btn_w, 20.0));
                    if ui
                        .add_enabled(editable, pick_btn)
                        .on_hover_text("Klik langsung objek Terrain 3D di peta untuk memilihnya")
                        .clicked()
                    {
                        if pick_active {
                            state.tool_mode = ToolMode::Select;
                            state.picking_volcano_create_immediately = false;
                        } else {
                            state.picking_volcano_terrain_for_anim_id = None;
                            state.picking_volcano_create_immediately = false;
                            state.tool_mode = ToolMode::PickVolcanoTerrain;
                            state.status_banner = Some(
                                "Mode Pilih Terrain Gunung: Klik langsung objek Terrain 3D di peta (Esc batal)."
                                    .into(),
                            );
                        }
                    }
                });
            }

            ui.add_space(5.0);
            let full_btn_w = (ui.available_width() - 2.0).max(80.0);
            let can_create_direct = editable && state.new_volcano_terrain_id.is_some();
            if can_create_direct {
                let btn = egui::Button::new(
                    egui::RichText::new("+ Buat Animasi Gunung Meletus")
                        .size(11.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(egui::Color32::from_rgb(234, 88, 12))
                .min_size(egui::vec2(full_btn_w, 24.0));
                if ui.add_enabled(editable, btn).clicked()
                    && let Some(tid) = state.new_volcano_terrain_id
                {
                    create_volcano_anim(state, api, tid);
                }
            } else {
                let pick_and_create_active =
                    is_picking_volcano_create && state.picking_volcano_create_immediately;
                let btn = egui::Button::new(
                    egui::RichText::new(if pick_and_create_active {
                        "Klik Terrain 3D di Peta... (Batal)"
                    } else {
                        "+ Pilih Terrain di Peta & Buat"
                    })
                    .size(11.0)
                    .strong()
                    .color(egui::Color32::WHITE),
                )
                .fill(if pick_and_create_active {
                    egui::Color32::from_rgb(180, 83, 9)
                } else {
                    egui::Color32::from_rgb(194, 65, 12)
                })
                .min_size(egui::vec2(full_btn_w, 24.0));
                if ui
                    .add_enabled(editable && !terrain_markers.is_empty(), btn)
                    .clicked()
                {
                    if pick_and_create_active {
                        state.tool_mode = ToolMode::Select;
                        state.picking_volcano_create_immediately = false;
                    } else {
                        state.picking_volcano_terrain_for_anim_id = None;
                        state.picking_volcano_create_immediately = true;
                        state.tool_mode = ToolMode::PickVolcanoTerrain;
                        state.status_banner = Some(
                            "Klik Terrain 3D di peta untuk langsung membuat animasi Gunung Meletus (Esc batal)."
                                .into(),
                        );
                    }
                }
            }
        });

    ui.add_space(6.0);

    // Card 4: Earthquake Simulation (Gempa Bumi — Seismic Waves & Camera Shake)
    let is_placing_quake = state.tool_mode == ToolMode::PlaceEarthquake
        && state.relocating_earthquake_anim_id.is_none();
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(38, 16, 22))
        .stroke(egui::Stroke::new(
            1.0,
            if is_placing_quake {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(220, 38, 38)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Kebencanaan — Gempa Bumi (Seismik)")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(248, 113, 113)),
            );
            ui.label(
                egui::RichText::new(
                    "Gelombang seismik P/S menyebar berulang sampai radius dampak (m/km bebas) disertai getaran kamera sesuai magnitudo & zona MMI.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(214, 180, 185)),
            );
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                ui.horizontal_wrapped(|ui| {
                    for &p in EarthquakePreset::ALL {
                        let sel = state.new_earthquake_preset == p;
                        if ui
                            .selectable_label(sel, egui::RichText::new(p.compact_label()).size(9.5))
                            .clicked()
                            && !sel
                        {
                            state.new_earthquake_preset = p;
                            let cnt =
                                state.anims.iter().filter(|a| is_earthquake_anim(a)).count() + 1;
                            state.new_earthquake_name = p.default_name(cnt);
                        }
                    }
                });
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_earthquake_name)
                        .desired_width((ui.available_width() - 4.0).max(60.0)),
                );
            });
            ui.add_space(5.0);
            let full_btn_w = (ui.available_width() - 2.0).max(80.0);
            let btn = egui::Button::new(
                egui::RichText::new(if is_placing_quake {
                    "Klik Pusat Gempa di Peta... (Batal)"
                } else {
                    "+ Letakkan Pusat Gempa di Peta"
                })
                .size(11.0)
                .strong()
                .color(egui::Color32::WHITE),
            )
            .fill(if is_placing_quake {
                egui::Color32::from_rgb(180, 83, 9)
            } else {
                egui::Color32::from_rgb(220, 38, 38)
            })
            .min_size(egui::vec2(full_btn_w, 24.0));
            if ui.add_enabled(editable, btn).clicked() {
                if is_placing_quake {
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.relocating_earthquake_anim_id = None;
                    state.tool_mode = ToolMode::PlaceEarthquake;
                    state.status_banner = Some(
                        "Mode Pusat Gempa (Episentrum): Klik lokasi titik pusat gempa di peta (Esc batal)."
                            .into(),
                    );
                }
            }
        });

    ui.add_space(6.0);

    // Card 5: Strong Wind & Tornado (Angin Kencang & Puting Beliung)
    let is_placing_wind = state.tool_mode == ToolMode::PlaceWindZone
        && state.relocating_wind_anim_id.is_none();
    let is_drawing_tornado_path = state.tool_mode == ToolMode::DrawTornadoPath
        && state.redrawing_tornado_path_anim_id.is_none();
    let wind_card_active = is_placing_wind || is_drawing_tornado_path;

    egui::Frame::new()
        .fill(egui::Color32::from_rgb(18, 28, 36))
        .stroke(egui::Stroke::new(
            1.0,
            if wind_card_active {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(20, 184, 166)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Kebencanaan — Angin Kencang & Puting Beliung")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(94, 234, 212)),
            );
            ui.label(
                egui::RichText::new(
                    "Simulasi hembusan angin kencang / siklon (Global atau Lokal) serta corong puting beliung 3D (Stasioner atau Bergerak Ikut Jalur).",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(168, 190, 202)),
            );
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                ui.horizontal_wrapped(|ui| {
                    for &p in WindPreset::ALL {
                        let sel = state.new_wind_preset == p;
                        if ui
                            .selectable_label(sel, egui::RichText::new(p.compact_label()).size(9.5))
                            .clicked()
                            && !sel
                        {
                            state.new_wind_preset = p;
                            let cnt = state.anims.iter().filter(|a| is_wind_anim(a)).count() + 1;
                            state.new_wind_name = p.default_name(cnt);
                        }
                    }
                });
            });
            ui.add_space(3.0);
            let mode = state.new_wind_preset.mode();
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(4.0, 3.0);
                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                ui.horizontal_wrapped(|ui| match mode {
                    WindSimMode::StrongWind => {
                        ui.selectable_value(
                            &mut state.new_wind_coverage,
                            WindCoverage::Global,
                            egui::RichText::new("Seluruh Area").size(9.5),
                        );
                        ui.selectable_value(
                            &mut state.new_wind_coverage,
                            WindCoverage::LocalArea,
                            egui::RichText::new("Area Lokal").size(9.5),
                        );
                    }
                    WindSimMode::Tornado => {
                        ui.selectable_value(
                            &mut state.new_tornado_motion,
                            TornadoMotion::Stationary,
                            egui::RichText::new("Titik Tetap").size(9.5),
                        );
                        ui.selectable_value(
                            &mut state.new_tornado_motion,
                            TornadoMotion::FollowPath,
                            egui::RichText::new("Bergerak Ikut Jalur").size(9.5),
                        );
                    }
                });
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_wind_name)
                        .desired_width((ui.available_width() - 4.0).max(60.0)),
                );
            });
            ui.add_space(5.0);

            let full_btn_w = (ui.available_width() - 2.0).max(80.0);
            match (mode, state.new_wind_coverage, state.new_tornado_motion) {
                (WindSimMode::StrongWind, WindCoverage::Global, _) => {
                    let btn = egui::Button::new(
                        egui::RichText::new("+ Buat Simulasi Angin Kencang")
                            .size(11.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(13, 148, 136))
                    .min_size(egui::vec2(full_btn_w, 24.0));
                    if ui.add_enabled(editable, btn).clicked() {
                        create_wind_anim(state, api, None, None);
                    }
                }
                (WindSimMode::StrongWind, WindCoverage::LocalArea, _)
                | (WindSimMode::Tornado, _, TornadoMotion::Stationary) => {
                    let label = if is_placing_wind {
                        "Klik Lokasi di Peta... (Batal)"
                    } else if mode == WindSimMode::Tornado {
                        "+ Letakkan Puting Beliung di Peta"
                    } else {
                        "+ Letakkan Zona Angin di Peta"
                    };
                    let btn = egui::Button::new(
                        egui::RichText::new(label)
                            .size(11.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(if is_placing_wind {
                        egui::Color32::from_rgb(180, 83, 9)
                    } else {
                        egui::Color32::from_rgb(13, 148, 136)
                    })
                    .min_size(egui::vec2(full_btn_w, 24.0));
                    if ui.add_enabled(editable, btn).clicked() {
                        if is_placing_wind {
                            state.tool_mode = ToolMode::Select;
                        } else {
                            state.relocating_wind_anim_id = None;
                            state.tool_mode = ToolMode::PlaceWindZone;
                            state.status_banner = Some(if mode == WindSimMode::Tornado {
                                "Mode Puting Beliung: Klik lokasi corong puting beliung di peta (Esc batal)."
                                    .into()
                            } else {
                                "Mode Zona Angin Lokal: Klik lokasi pusat angin kencang di peta (Esc batal)."
                                    .into()
                            });
                        }
                    }
                }
                (WindSimMode::Tornado, _, TornadoMotion::FollowPath) => {
                    let btn = egui::Button::new(
                        egui::RichText::new(if is_drawing_tornado_path {
                            "Menggambar Jalur... (Batal)"
                        } else {
                            "+ Gambar Jalur Puting Beliung"
                        })
                        .size(11.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                    )
                    .fill(if is_drawing_tornado_path {
                        egui::Color32::from_rgb(180, 83, 9)
                    } else {
                        egui::Color32::from_rgb(13, 148, 136)
                    })
                    .min_size(egui::vec2(full_btn_w, 24.0));
                    if ui.add_enabled(editable, btn).clicked() {
                        if is_drawing_tornado_path {
                            state.draft_points_lnglat.clear();
                            state.redrawing_tornado_path_anim_id = None;
                            state.tool_mode = ToolMode::Select;
                        } else {
                            state.draft_points_lnglat.clear();
                            state.redrawing_tornado_path_anim_id = None;
                            state.tool_mode = ToolMode::DrawTornadoPath;
                            state.status_banner = Some(
                                "Mode Jalur Puting Beliung: Klik minimal 2 titik lintasan di peta lalu tekan Enter (Backspace undo, Esc batal)."
                                    .into(),
                            );
                        }
                    }
                }
            }
        });

    ui.add_space(6.0);

    // Card 6: Tsunami Simulation (2-Point Sweep Line + Object Sweep)
    let is_drawing_tsunami = state.tool_mode == ToolMode::DrawTsunamiSweep
        && state.redrawing_tsunami_anim_id.is_none();
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(10, 28, 42))
        .stroke(egui::Stroke::new(
            1.0,
            if is_drawing_tsunami {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(6, 182, 212)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Kebencanaan — Tsunami (Gelombang Pasang)")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(34, 211, 238)),
            );
            ui.label(
                egui::RichText::new(
                    "Klik 2 titik di peta: Titik #1 (Laut) -> Titik #2 (Jangkauan Darat). Pilih objek 3D yang tersapu arus & gaya rotasinya di Inspector!",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(165, 196, 214)),
            );
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                ui.horizontal_wrapped(|ui| {
                    for &p in TsunamiPreset::ALL {
                        let sel = state.new_tsunami_preset == p;
                        if ui
                            .selectable_label(sel, egui::RichText::new(p.compact_label()).size(9.5))
                            .clicked()
                            && !sel
                        {
                            state.new_tsunami_preset = p;
                            let cnt = state.anims.iter().filter(|a| is_tsunami_anim(a)).count() + 1;
                            state.new_tsunami_name = p.default_name(cnt);
                        }
                    }
                });
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_tsunami_name)
                        .desired_width((ui.available_width() - 4.0).max(60.0)),
                );
            });
            ui.add_space(5.0);
            let full_btn_w = (ui.available_width() - 2.0).max(80.0);
            let btn = egui::Button::new(
                egui::RichText::new(if is_drawing_tsunami {
                    "Klik 2 Titik Arah Tsunami... (Batal)"
                } else {
                    "+ Gambar Arah Tsunami (2 Titik)"
                })
                .size(11.0)
                .strong()
                .color(egui::Color32::WHITE),
            )
            .fill(if is_drawing_tsunami {
                egui::Color32::from_rgb(180, 83, 9)
            } else {
                egui::Color32::from_rgb(8, 145, 178)
            })
            .min_size(egui::vec2(full_btn_w, 24.0));
            if ui.add_enabled(editable, btn).clicked() {
                if is_drawing_tsunami {
                    state.draft_points_lnglat.clear();
                    state.redrawing_tsunami_anim_id = None;
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.draft_points_lnglat.clear();
                    state.redrawing_tsunami_anim_id = None;
                    state.tool_mode = ToolMode::DrawTsunamiSweep;
                    state.status_banner = Some(
                        "Mode Tsunami: Klik Titik #1 (Laut), lalu Klik Titik #2 (Jangkauan Daratan) (Esc batal)."
                            .into(),
                    );
                }
            }
        });

    ui.add_space(6.0);

    // Card 7: Landslide Simulation (Terrain 3D only + 2-Point Slope Path + Falling/Buried 3D Objects)
    let terrains: Vec<(Uuid, String)> = state
        .markers
        .iter()
        .filter(|m| is_terrain_marker(m))
        .map(|m| (m.id, m.name.clone()))
        .collect();
    if state
        .new_landslide_terrain_id
        .is_none_or(|tid| !terrains.iter().any(|(id, _)| *id == tid))
    {
        state.new_landslide_terrain_id = terrains.first().map(|(id, _)| *id);
    }
    let has_terrain = !terrains.is_empty();
    let is_drawing_landslide = state.tool_mode == ToolMode::DrawLandslidePath
        && state.redrawing_landslide_anim_id.is_none();
    let is_picking_ls_terrain = state.tool_mode == ToolMode::PickLandslideTerrain
        && state.picking_landslide_terrain_for_anim_id.is_none();

    egui::Frame::new()
        .fill(egui::Color32::from_rgb(36, 24, 16))
        .stroke(egui::Stroke::new(
            1.0,
            if is_drawing_landslide || is_picking_ls_terrain {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(194, 110, 48)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Kebencanaan — Tanah Longsor (Terrain 3D)")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(251, 191, 128)),
            );
            ui.label(
                egui::RichText::new(
                    "Khusus di atas Terrain 3D: klik 2 titik dari lereng atas ke kaki bukit. Objek 3D terpilih akan jatuh terguling dari ketinggian atau tertimbun.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(212, 188, 168)),
            );
            ui.add_space(4.0);
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                ui.horizontal_wrapped(|ui| {
                    for &p in LandslidePreset::ALL {
                        let sel = state.new_landslide_preset == p;
                        if ui
                            .selectable_label(sel, egui::RichText::new(p.compact_label()).size(9.5))
                            .clicked()
                            && !sel
                        {
                            state.new_landslide_preset = p;
                            let cnt =
                                state.anims.iter().filter(|a| is_landslide_anim(a)).count() + 1;
                            state.new_landslide_name = p.default_name(cnt);
                        }
                    }
                });
            });
            ui.add_space(3.0);

            if !has_terrain {
                ui.label(
                    egui::RichText::new(
                        "Belum ada Terrain 3D di peta. Tambahkan objek Terrain 3D terlebih dahulu di tab Objek.",
                    )
                    .size(9.5)
                    .color(egui::Color32::from_rgb(251, 146, 60)),
                );
            } else {
                let sel_tname = state
                    .new_landslide_terrain_id
                    .and_then(|tid| terrains.iter().find(|(id, _)| *id == tid))
                    .map(|(_, n)| n.as_str())
                    .unwrap_or("Pilih Terrain 3D...");
                ui.horizontal(|ui| {
                    let pick_w = 64.0_f32;
                    let combo_w = (ui.available_width() - pick_w - ui.spacing().item_spacing.x).max(60.0);
                    egui::ComboBox::from_id_salt("new_landslide_terrain_combo")
                        .width(combo_w)
                        .truncate()
                        .selected_text(sel_tname)
                        .show_ui(ui, |ui| {
                            for (tid, tname) in &terrains {
                                ui.selectable_value(
                                    &mut state.new_landslide_terrain_id,
                                    Some(*tid),
                                    tname,
                                );
                            }
                        });
                    if ui
                        .add_enabled(
                            editable,
                            egui::Button::new(
                                egui::RichText::new(if is_picking_ls_terrain { "Batal" } else { "Pilih Peta" })
                                    .size(9.5),
                            )
                            .min_size(egui::vec2(pick_w, 20.0)),
                        )
                        .clicked()
                    {
                        if is_picking_ls_terrain {
                            state.tool_mode = ToolMode::Select;
                        } else {
                            state.picking_landslide_terrain_for_anim_id = None;
                            state.tool_mode = ToolMode::PickLandslideTerrain;
                            state.status_banner = Some(
                                "Mode Pilih Terrain Tanah Longsor: Klik langsung pada Terrain 3D di peta (Esc batal)."
                                    .into(),
                            );
                        }
                    }
                });
            }
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_landslide_name)
                        .desired_width((ui.available_width() - 4.0).max(60.0)),
                );
            });
            ui.add_space(5.0);
            let full_btn_w = (ui.available_width() - 2.0).max(80.0);
            let btn = egui::Button::new(
                egui::RichText::new(if is_drawing_landslide {
                    "Klik 2 Titik di Lereng... (Batal)"
                } else {
                    "+ Gambar Jalur Tanah Longsor (2 Titik)"
                })
                .size(11.0)
                .strong()
                .color(egui::Color32::WHITE),
            )
            .fill(if is_drawing_landslide {
                egui::Color32::from_rgb(180, 83, 9)
            } else if has_terrain {
                egui::Color32::from_rgb(180, 83, 30)
            } else {
                egui::Color32::from_rgb(51, 65, 85)
            })
            .min_size(egui::vec2(full_btn_w, 24.0));
            if ui.add_enabled(editable && has_terrain, btn).clicked() {
                if is_drawing_landslide {
                    state.draft_points_lnglat.clear();
                    state.redrawing_landslide_anim_id = None;
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.draft_points_lnglat.clear();
                    state.redrawing_landslide_anim_id = None;
                    state.tool_mode = ToolMode::DrawLandslidePath;
                    state.status_banner = Some(
                        "Mode Tanah Longsor: Klik Titik #1 (Lereng Atas Terrain 3D), lalu Titik #2 (Kaki Lereng Bawah) (Esc batal)."
                            .into(),
                    );
                }
            }
        });
}

pub fn create_landslide_anim(
    state: &mut AppState,
    api: &ApiClientBridge,
    terrain_id: Uuid,
    p_top: [f64; 3],
    p_bot: [f64; 3],
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cnt = state.anims.iter().filter(|a| is_landslide_anim(a)).count() + 1;
    let name = if state.new_landslide_name.trim().is_empty() {
        state.new_landslide_preset.default_name(cnt)
    } else {
        state.new_landslide_name.trim().to_string()
    };
    let mut cfg = LandslideAnimConfig::default_for(state.new_landslide_preset);
    cfg.terrain_marker_id = Some(terrain_id);
    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: Some(terrain_id),
        name: name.clone(),
        anim_type: ANIM_TYPE_LANDSLIDE_SIM.to_string(),
        sort_order,
        speed: 1.0,
        duration_sec: 0.0,
        replay: false,
        autoplay: false,
        geom: vec![p_top, p_bot],
        data: serde_json::json!({}),
        created_by: state.current_user_id(),
        allowed_user_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    write_landslide_anim_config(&mut anim, &cfg);

    if state.offline_preview {
        let aid = anim.id;
        state.selected = SelectedEntity::Anim(aid);
        state.anim_edit = Some(anim.clone());
        state.marker_edit = None;
        state.building_edit = None;
        state.line_edit = None;
        state.text_edit = None;
        state.anims.push(anim);
        state.sort_anims_by_order();
        state.status_banner = Some(format!(
            "Animasi Tanah Longsor '{name}' dibuat — pilih objek 3D terdampak & klik Preview di Inspector!"
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: Some(terrain_id),
                name,
                anim_type: ANIM_TYPE_LANDSLIDE_SIM.to_string(),
                sort_order,
                speed: 1.0,
                duration_sec: anim.duration_sec,
                replay: false,
                autoplay: false,
                geom: anim.geom,
                data: anim.data,
                allowed_user_ids: Vec::new(),
            },
        });
    }
    state.new_landslide_name = state.new_landslide_preset.default_name(cnt + 1);
}

pub fn create_tsunami_anim(
    state: &mut AppState,
    api: &ApiClientBridge,
    p_sea: [f64; 2],
    p_inland: [f64; 2],
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cnt = state.anims.iter().filter(|a| is_tsunami_anim(a)).count() + 1;
    let name = if state.new_tsunami_name.trim().is_empty() {
        state.new_tsunami_preset.default_name(cnt)
    } else {
        state.new_tsunami_name.trim().to_string()
    };
    let cfg = TsunamiAnimConfig::default_for(state.new_tsunami_preset);
    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: None,
        name: name.clone(),
        anim_type: ANIM_TYPE_TSUNAMI_SIM.to_string(),
        sort_order,
        speed: 1.0,
        duration_sec: 0.0,
        replay: false,
        autoplay: false,
        geom: vec![[p_sea[0], p_sea[1], 0.0], [p_inland[0], p_inland[1], 0.0]],
        data: serde_json::json!({}),
        created_by: state.current_user_id(),
        allowed_user_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    write_tsunami_anim_config(&mut anim, &cfg);

    if state.offline_preview {
        let aid = anim.id;
        state.selected = SelectedEntity::Anim(aid);
        state.anim_edit = Some(anim.clone());
        state.marker_edit = None;
        state.building_edit = None;
        state.line_edit = None;
        state.text_edit = None;
        state.anims.push(anim);
        state.sort_anims_by_order();
        state.status_banner = Some(format!(
            "Animasi Tsunami '{name}' (Tinggi {:.0} m) dibuat — pilih objek 3D yang kena sapuan arus & gaya rotasinya di Inspector!",
            cfg.wave_height_m
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: None,
                name,
                anim_type: ANIM_TYPE_TSUNAMI_SIM.to_string(),
                sort_order,
                speed: 1.0,
                duration_sec: anim.duration_sec,
                replay: false,
                autoplay: false,
                geom: anim.geom,
                data: anim.data,
                allowed_user_ids: Vec::new(),
            },
        });
    }
    state.new_tsunami_name = state.new_tsunami_preset.default_name(cnt + 1);
}

pub fn create_wind_anim(
    state: &mut AppState,
    api: &ApiClientBridge,
    local_lnglat: Option<[f64; 2]>,
    path_points: Option<Vec<[f64; 3]>>,
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cnt = state.anims.iter().filter(|a| is_wind_anim(a)).count() + 1;
    let name = if state.new_wind_name.trim().is_empty() {
        state.new_wind_preset.default_name(cnt)
    } else {
        state.new_wind_name.trim().to_string()
    };
    let mut cfg = WindAnimConfig::default_for(state.new_wind_preset);
    let mut geom = Vec::new();
    if let Some(pts) = path_points {
        cfg.mode = WindSimMode::Tornado;
        cfg.tornado_motion = TornadoMotion::FollowPath;
        if let Some(first) = pts.first() {
            cfg.lng = first[0];
            cfg.lat = first[1];
        }
        geom = pts;
    } else if let Some([lng, lat]) = local_lnglat {
        cfg.lng = lng;
        cfg.lat = lat;
        if cfg.mode == WindSimMode::StrongWind {
            cfg.coverage = WindCoverage::LocalArea;
        } else {
            cfg.tornado_motion = TornadoMotion::Stationary;
        }
        geom = vec![[lng, lat, 0.0]];
    } else {
        cfg.mode = WindSimMode::StrongWind;
        cfg.coverage = WindCoverage::Global;
    }

    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: None,
        name: name.clone(),
        anim_type: ANIM_TYPE_WIND_SIM.to_string(),
        sort_order,
        speed: 1.0,
        duration_sec: 0.0,
        replay: false,
        autoplay: false,
        geom,
        data: serde_json::json!({}),
        created_by: state.current_user_id(),
        allowed_user_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    write_wind_anim_config(&mut anim, &cfg);

    if state.offline_preview {
        let aid = anim.id;
        state.selected = SelectedEntity::Anim(aid);
        state.anim_edit = Some(anim.clone());
        state.marker_edit = None;
        state.building_edit = None;
        state.line_edit = None;
        state.text_edit = None;
        state.anims.push(anim);
        state.sort_anims_by_order();
        state.status_banner = Some(format!(
            "Simulasi '{}' ({:.0} km/jam) dibuat — atur kecepatan, ukuran corong & koridor di Inspector!",
            name, cfg.wind_speed_kmh
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: None,
                name,
                anim_type: ANIM_TYPE_WIND_SIM.to_string(),
                sort_order,
                speed: 1.0,
                duration_sec: anim.duration_sec,
                replay: false,
                autoplay: false,
                geom: anim.geom,
                data: anim.data,
                allowed_user_ids: Vec::new(),
            },
        });
    }
    state.new_wind_name = state.new_wind_preset.default_name(cnt + 1);
}

pub fn create_earthquake_anim(
    state: &mut AppState,
    api: &ApiClientBridge,
    lnglat: [f64; 2],
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cnt = state.anims.iter().filter(|a| is_earthquake_anim(a)).count() + 1;
    let name = if state.new_earthquake_name.trim().is_empty() {
        state.new_earthquake_preset.default_name(cnt)
    } else {
        state.new_earthquake_name.trim().to_string()
    };
    let mut cfg = EarthquakeAnimConfig::default_for(state.new_earthquake_preset);
    cfg.lng = lnglat[0];
    cfg.lat = lnglat[1];

    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: None,
        name: name.clone(),
        anim_type: ANIM_TYPE_EARTHQUAKE_SIM.to_string(),
        sort_order,
        speed: 1.0,
        duration_sec: 0.0,
        replay: false,
        autoplay: false,
        geom: vec![[cfg.lng, cfg.lat, 0.0]],
        data: serde_json::json!({}),
        created_by: state.current_user_id(),
        allowed_user_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    write_earthquake_anim_config(&mut anim, &cfg);

    if state.offline_preview {
        let aid = anim.id;
        state.selected = SelectedEntity::Anim(aid);
        state.anim_edit = Some(anim.clone());
        state.marker_edit = None;
        state.building_edit = None;
        state.line_edit = None;
        state.text_edit = None;
        state.anims.push(anim);
        state.sort_anims_by_order();
        state.status_banner = Some(format!(
            "Animasi Gempa '{name}' (M {:.1}) dibuat — atur magnitudo, radius dampak & durasi di Inspector!",
            cfg.magnitude
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: None,
                name,
                anim_type: ANIM_TYPE_EARTHQUAKE_SIM.to_string(),
                sort_order,
                speed: 1.0,
                duration_sec: anim.duration_sec,
                replay: false,
                autoplay: false,
                geom: anim.geom,
                data: anim.data,
                allowed_user_ids: Vec::new(),
            },
        });
    }
    state.new_earthquake_name = state.new_earthquake_preset.default_name(cnt + 1);
}

pub fn create_volcano_anim(
    state: &mut AppState,
    api: &ApiClientBridge,
    terrain_marker_id: Uuid,
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cnt = state.anims.iter().filter(|a| is_volcano_anim(a)).count() + 1;
    let name = if state.new_volcano_name.trim().is_empty() {
        state.new_volcano_preset.default_name(cnt)
    } else {
        state.new_volcano_name.trim().to_string()
    };
    let mut cfg = VolcanoAnimConfig::default_for(state.new_volcano_preset);
    cfg.terrain_marker_id = Some(terrain_marker_id);
    // Scale defaults proportionally if terrain is notably larger/smaller than 120m
    if let Some(tm) = state.markers.iter().find(|m| m.id == terrain_marker_id)
        && let Some(tcfg) = crate::scene::terrain::parse_terrain_config(tm)
    {
        let span = (tcfg.width_m * tm.scale_x as f32)
            .max(tcfg.depth_m * tm.scale_z as f32)
            .clamp(30.0, 2000.0) as f64;
        let k = (span / 120.0).clamp(0.45, 5.0);
        cfg.crater_radius_m = (cfg.crater_radius_m * k).clamp(3.0, 120.0);
        cfg.lava_reach_m = (cfg.lava_reach_m * k).clamp(15.0, 750.0);
        cfg.pyroclastic_reach_m = (cfg.pyroclastic_reach_m * k).clamp(20.0, 850.0);
        cfg.bomb_range_m = (cfg.bomb_range_m * k).clamp(15.0, 450.0);
        cfg.krb3_radius_m = (span * 0.25).clamp(10.0, 2000.0);
        cfg.krb2_radius_m = (span * 0.45).clamp(cfg.krb3_radius_m + 10.0, 3500.0);
        cfg.krb1_radius_m = (span * 0.68).clamp(cfg.krb2_radius_m + 10.0, 5000.0);
    }

    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: Some(terrain_marker_id),
        name: name.clone(),
        anim_type: ANIM_TYPE_VOLCANO_SIM.to_string(),
        sort_order,
        speed: 1.0,
        duration_sec: 0.0,
        replay: false,
        autoplay: false,
        geom: vec![],
        data: serde_json::json!({}),
        created_by: state.current_user_id(),
        allowed_user_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    write_volcano_anim_config(&mut anim, &cfg);

    if state.offline_preview {
        let aid = anim.id;
        state.selected = SelectedEntity::Anim(aid);
        state.anim_edit = Some(anim.clone());
        state.marker_edit = None;
        state.building_edit = None;
        state.line_edit = None;
        state.text_edit = None;
        state.anims.push(anim);
        state.sort_anims_by_order();
        state.status_banner = Some(format!(
            "Animasi Gunung Meletus '{name}' dibuat — puncak kawah terdeteksi otomatis, atur detail erupsi di Inspector!"
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: Some(terrain_marker_id),
                name,
                anim_type: ANIM_TYPE_VOLCANO_SIM.to_string(),
                sort_order,
                speed: 1.0,
                duration_sec: anim.duration_sec,
                replay: false,
                autoplay: false,
                geom: anim.geom,
                data: anim.data,
                allowed_user_ids: Vec::new(),
            },
        });
    }
    state.new_volcano_name = state.new_volcano_preset.default_name(cnt + 1);
}

pub fn create_rain_anim(
    state: &mut AppState,
    api: &ApiClientBridge,
    local_lnglat: Option<[f64; 2]>,
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cnt = state.anims.iter().filter(|a| is_rain_anim(a)).count() + 1;
    let name = if state.new_rain_name.trim().is_empty() {
        format!("{} {cnt}", state.new_rain_preset.label())
    } else {
        state.new_rain_name.trim().to_string()
    };
    let mut cfg = RainAnimConfig::default_for(state.new_rain_preset);
    if let Some([lng, lat]) = local_lnglat {
        cfg.coverage = RainCoverage::LocalArea;
        cfg.lng = lng;
        cfg.lat = lat;
    } else {
        cfg.coverage = RainCoverage::Global;
    }
    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: None,
        name: name.clone(),
        anim_type: ANIM_TYPE_RAIN_SIM.to_string(),
        sort_order,
        speed: 1.0,
        duration_sec: 0.0,
        replay: false,
        autoplay: false,
        geom: vec![],
        data: serde_json::json!({}),
        created_by: state.current_user_id(),
        allowed_user_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    };
    write_rain_anim_config(&mut anim, &cfg);

    if state.offline_preview {
        let aid = anim.id;
        state.selected = SelectedEntity::Anim(aid);
        state.anim_edit = Some(anim.clone());
        state.marker_edit = None;
        state.building_edit = None;
        state.line_edit = None;
        state.text_edit = None;
        state.anims.push(anim);
        state.sort_anims_by_order();
        state.status_banner = Some(format!(
            "Simulasi Hujan '{name}' dibuat — klik Preview atau atur intensitas & petir di Inspector!"
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: None,
                name,
                anim_type: ANIM_TYPE_RAIN_SIM.to_string(),
                sort_order,
                speed: 1.0,
                duration_sec: anim.duration_sec,
                replay: false,
                autoplay: false,
                geom: anim.geom,
                data: anim.data,
                allowed_user_ids: Vec::new(),
            },
        });
    }
    state.new_rain_name = format!("{} {}", state.new_rain_preset.label(), cnt + 1);
}

pub fn draw_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    if is_water_anim(anim) {
        draw_water_inspector(ui, state, anim, editable);
    } else if is_rain_anim(anim) {
        draw_rain_inspector(ui, state, anim, editable);
    } else if is_volcano_anim(anim) {
        draw_volcano_inspector(ui, state, tcam, anim, editable);
    } else if is_earthquake_anim(anim) {
        draw_earthquake_inspector(ui, state, tcam, anim, editable);
    } else if is_wind_anim(anim) {
        draw_wind_inspector(ui, state, tcam, anim, editable);
    } else if is_tsunami_anim(anim) {
        draw_tsunami_inspector(ui, state, tcam, anim, editable);
    } else if is_landslide_anim(anim) {
        draw_landslide_inspector(ui, state, tcam, anim, editable);
    }
}

fn draw_landslide_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_landslide_anim_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.environment_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(40, 26, 16))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(234, 138, 60)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(254, 215, 170)),
                );
            });
        ui.add_space(4.0);
    }

    // Live Preview Toggle Button at top of Inspector
    let is_previewing = state
        .landslide_preview
        .is_some_and(|(aid, _, _)| aid == anim.id);
    let can_preview = cfg.has_playable_setup(anim, &state.markers);
    let prev_btn = egui::Button::new(
        egui::RichText::new(if is_previewing {
            "⏹ Stop Preview Tanah Longsor"
        } else {
            "▶ Preview Tanah Longsor di Editor"
        })
        .size(11.0)
        .strong()
        .color(egui::Color32::WHITE),
    )
    .fill(if is_previewing {
        egui::Color32::from_rgb(180, 83, 9)
    } else if can_preview {
        egui::Color32::from_rgb(180, 83, 30)
    } else {
        egui::Color32::from_rgb(51, 65, 85)
    })
    .min_size(egui::vec2(ui.available_width(), 26.0));
    if ui.add_enabled(can_preview, prev_btn).clicked() {
        if is_previewing {
            state.landslide_preview = None;
        } else {
            state.landslide_preview = Some((anim.id, None, 0.0));
        }
    }
    ui.add_space(4.0);

    // Card 1: Preset, Linked Terrain 3D & 2-Point Slope Path
    inspector_card(ui, "Tanah Longsor — Preset, Terrain & Jalur", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            ui.label("Preset Longsor:");
            let prev_preset = cfg.preset;
            egui::ComboBox::from_id_salt(("ls_preset", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.preset.label())
                .show_ui(ui, |ui| {
                    for &p in LandslidePreset::ALL {
                        ui.selectable_value(&mut cfg.preset, p, p.label());
                    }
                });
            if cfg.preset != prev_preset {
                let keep_tid = cfg.terrain_marker_id;
                let keep_objs = cfg.affected_objects.clone();
                let keep_corr = cfg.show_corridor_in_editor;
                let keep_block = cfg.block_roads_when_settled;
                cfg = LandslideAnimConfig::default_for(cfg.preset);
                cfg.terrain_marker_id = keep_tid;
                cfg.affected_objects = keep_objs;
                cfg.show_corridor_in_editor = keep_corr;
                cfg.block_roads_when_settled = keep_block;
            }
            ui.add_space(5.0);

            ui.label("Terrain 3D Terkait:");
            let terrains: Vec<(Uuid, String)> = state
                .markers
                .iter()
                .filter(|m| is_terrain_marker(m))
                .map(|m| (m.id, m.name.clone()))
                .collect();
            let sel_tname = cfg
                .terrain_marker_id
                .and_then(|tid| terrains.iter().find(|(id, _)| *id == tid))
                .map(|(_, n)| n.as_str())
                .unwrap_or("(Pilih Terrain 3D)");
            let picking_ter = state.tool_mode == ToolMode::PickLandslideTerrain
                && state.picking_landslide_terrain_for_anim_id == Some(anim.id);
            ui.horizontal(|ui| {
                let pick_w = 64.0_f32;
                let combo_w =
                    (ui.available_width() - pick_w - ui.spacing().item_spacing.x).max(60.0);
                egui::ComboBox::from_id_salt(("ls_terrain", anim.id))
                    .width(combo_w)
                    .truncate()
                    .selected_text(sel_tname)
                    .show_ui(ui, |ui| {
                        for (tid, tname) in &terrains {
                            ui.selectable_value(&mut cfg.terrain_marker_id, Some(*tid), tname);
                        }
                    });
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(if picking_ter { "Batal" } else { "Pilih Peta" })
                                .size(9.5),
                        )
                        .min_size(egui::vec2(pick_w, 20.0)),
                    )
                    .clicked()
                {
                    if picking_ter {
                        state.picking_landslide_terrain_for_anim_id = None;
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.picking_landslide_terrain_for_anim_id = Some(anim.id);
                        state.tool_mode = ToolMode::PickLandslideTerrain;
                        state.status_banner = Some(
                            "Klik langsung objek Terrain 3D di peta untuk menautkan Tanah Longsor (Esc batal)."
                                .into(),
                        );
                    }
                }
            });

            ui.add_space(5.0);
            let path_len = LandslideAnimConfig::path_length_m(anim);
            let drop_m = if anim.geom.len() >= 2 {
                (anim.geom[0][2] - anim.geom[1][2]).max(0.0)
            } else {
                0.0
            };
            let slope_deg = (drop_m / path_len.max(1.0)).atan().to_degrees();
            ui.label(
                egui::RichText::new(format!(
                    "Jalur: {:.1} m  •  Tinggi Jatuh: {:.1} m  •  Lereng: {:.0}°",
                    path_len, drop_m, slope_deg
                ))
                .size(10.0)
                .color(egui::Color32::from_rgb(253, 186, 116)),
            );
            ui.add_space(3.0);

            let redrawing = state.tool_mode == ToolMode::DrawLandslidePath
                && state.redrawing_landslide_anim_id == Some(anim.id);
            ui.horizontal(|ui| {
                if ui
                    .button(if redrawing {
                        "Batal Gambar Ulang"
                    } else {
                        "Gambar Ulang 2 Titik"
                    })
                    .clicked()
                {
                    if redrawing {
                        state.draft_points_lnglat.clear();
                        state.redrawing_landslide_anim_id = None;
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.draft_points_lnglat.clear();
                        state.redrawing_landslide_anim_id = Some(anim.id);
                        state.tool_mode = ToolMode::DrawLandslidePath;
                        state.status_banner = Some(
                            "Klik Titik #1 (Lereng Atas Terrain 3D), lalu Titik #2 (Kaki Lereng Bawah) (Esc batal)."
                                .into(),
                        );
                    }
                }
                if anim.geom.len() >= 2 && ui.button("Fokus").clicked() {
                    let mid_lng = (anim.geom[0][0] + anim.geom[1][0]) * 0.5;
                    let mid_lat = (anim.geom[0][1] + anim.geom[1][1]) * 0.5;
                    let l = state.geo_anchor.lng_lat_alt_to_local(mid_lng, mid_lat, 0.0);
                    tcam.target_local = bevy::math::Vec2::new(l[0], l[2]);
                }
            });
            ui.add_space(3.0);
            ui.checkbox(
                &mut cfg.show_corridor_in_editor,
                "Tampilkan Koridor Lereng di Editor",
            );
        });
    });

    // Card 2: Dimensions, Material & Road Blocking
    inspector_card(ui, "Dimensi, Kekuatan & Timbunan", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 140.0).clamp(60.0, 128.0);
            ui.horizontal(|ui| {
                ui.label("Lebar Longsoran:");
                numeric_spinner_w(
                    ui,
                    ("ls_w", anim.id),
                    &mut cfg.width_m,
                    86.0,
                    SpinnerConfig {
                        min: 5.0,
                        max: 220.0,
                        step: 2.0,
                        drag_speed: 0.5,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Tebal Timbunan:");
                numeric_spinner_w(
                    ui,
                    ("ls_mound", anim.id),
                    &mut cfg.mound_thickness_m,
                    86.0,
                    SpinnerConfig {
                        min: 0.8,
                        max: 20.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Kecepatan Luncur:");
                numeric_spinner_w(
                    ui,
                    ("ls_spd", anim.id),
                    &mut cfg.slide_speed_mps,
                    86.0,
                    SpinnerConfig {
                        min: 3.0,
                        max: 40.0,
                        step: 1.0,
                        drag_speed: 0.2,
                        decimals: 1,
                        suffix: " m/s",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Kepadatan Batu:");
                ui.add(egui::Slider::new(&mut cfg.boulder_density, 0.2..=2.0).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Awan Debu:");
                ui.add(egui::Slider::new(&mut cfg.dust_intensity, 0.0..=1.5).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Getaran Kamera:");
                ui.add(egui::Slider::new(&mut cfg.camera_shake, 0.0..=1.5).fixed_decimals(2));
            });
            ui.add_space(4.0);
            ui.label("Perilaku Akhir:");
            egui::ComboBox::from_id_salt(("ls_end", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.end_behavior.label())
                .show_ui(ui, |ui| {
                    for &eb in LandslideEndBehavior::ALL {
                        ui.selectable_value(&mut cfg.end_behavior, eb, eb.label());
                    }
                });
            cfg.continuous = cfg.end_behavior == LandslideEndBehavior::LoopCycle;
            ui.add_space(3.0);
            ui.checkbox(
                &mut cfg.block_roads_when_settled,
                "Tahan Rute & RTS di Gundukan Longsor",
            )
            .on_hover_text(
                "Begitu timbunan tanah terbentuk di kaki bukit, kendaraan pada Rute dan RTS akan otomatis berhenti atau memutar (jalan terputus).",
            );
        });
    });

    // Card 3: Curated Affected 3D Objects (Tumble Down from Height / Buried In Place)
    inspector_card(ui, "Objek 3D Terdampak (Jatuh / Tertimbun)", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            let picking_objs = state.tool_mode == ToolMode::PickLandslideObject
                && state.picking_landslide_objects_for_anim_id == Some(anim.id);
            let btn_w = (ui.available_width() - 2.0).max(80.0);
            let pick_btn = egui::Button::new(
                egui::RichText::new(if picking_objs {
                    "Klik Objek 3D di Peta... (Selesai / Esc)"
                } else {
                    "+ Pilih Objek 3D di Peta"
                })
                .size(11.0)
                .strong()
                .color(egui::Color32::WHITE),
            )
            .fill(if picking_objs {
                egui::Color32::from_rgb(180, 83, 9)
            } else {
                egui::Color32::from_rgb(194, 90, 28)
            })
            .min_size(egui::vec2(btn_w, 24.0));
            if ui.add(pick_btn).clicked() {
                if picking_objs {
                    state.picking_landslide_objects_for_anim_id = None;
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.picking_landslide_objects_for_anim_id = Some(anim.id);
                    state.tool_mode = ToolMode::PickLandslideObject;
                    state.status_banner = Some(
                        "Mode Pilih Objek Tanah Longsor: Klik objek 3D di peta untuk tambah/lepas — Esc selesai."
                            .into(),
                    );
                }
            }

            // Dropdown quick add fallback
            let available: Vec<(Uuid, String)> = state
                .markers
                .iter()
                .filter(|m| {
                    !is_terrain_marker(m)
                        && !cfg.affected_objects.iter().any(|o| o.marker_id == m.id)
                })
                .map(|m| (m.id, m.name.clone()))
                .collect();
            if !available.is_empty() {
                ui.add_space(4.0);
                let mut add_mid: Option<Uuid> = None;
                egui::ComboBox::from_id_salt(("ls_add_obj", anim.id))
                    .width(ui.available_width())
                    .truncate()
                    .selected_text("+ Tambah Objek 3D dari Daftar...")
                    .show_ui(ui, |ui| {
                        for (mid, name) in &available {
                            if ui.selectable_label(false, name).clicked() {
                                add_mid = Some(*mid);
                            }
                        }
                    });
                if let Some(mid) = add_mid {
                    cfg.affected_objects.push(LandslideAffectedObject::new(
                        mid,
                        LandslideObjectBehavior::TumbleDown,
                    ));
                }
            }

            ui.add_space(5.0);
            if cfg.affected_objects.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "Belum ada objek 3D terpilih. Pilih rumah, pohon, kendaraan, atau personel di atas lereng agar jatuh dari ketinggian atau tertimbun longsor.",
                    )
                    .size(10.0)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
                );
            } else {
                let mut remove_idx: Option<usize> = None;
                let mut preview_obj: Option<Uuid> = None;
                let active_prev = state.landslide_preview;

                for (idx, item) in cfg.affected_objects.iter_mut().enumerate() {
                    let mname = state
                        .markers
                        .iter()
                        .find(|m| m.id == item.marker_id)
                        .map(|m| m.name.as_str())
                        .unwrap_or("(Objek Terhapus)");
                    let border_col = match item.behavior {
                        LandslideObjectBehavior::TumbleDown => egui::Color32::from_rgb(217, 119, 6),
                        LandslideObjectBehavior::BuriedInPlace => {
                            egui::Color32::from_rgb(190, 18, 60)
                        }
                    };
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(24, 18, 15))
                        .stroke(egui::Stroke::new(1.0, border_col))
                        .corner_radius(5.0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(mname)
                                            .size(11.0)
                                            .strong()
                                            .color(egui::Color32::WHITE),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .small_button(
                                                egui::RichText::new("×")
                                                    .color(egui::Color32::from_rgb(248, 113, 113)),
                                            )
                                            .on_hover_text("Hapus dari daftar objek longsor")
                                            .clicked()
                                        {
                                            remove_idx = Some(idx);
                                        }
                                        let is_this_prev = active_prev.is_some_and(|(aid, fm, _)| {
                                            aid == anim.id && fm == Some(item.marker_id)
                                        });
                                        if ui
                                            .small_button(if is_this_prev { "⏹" } else { "▶" })
                                            .on_hover_text("Preview objek ini jatuh / tertimbun")
                                            .clicked()
                                        {
                                            preview_obj = Some(item.marker_id);
                                        }
                                    },
                                );
                            });
                            ui.add_space(3.0);

                            // 2 exclusive behavior pills
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                                ui.horizontal_wrapped(|ui| {
                                    for &beh in LandslideObjectBehavior::ALL {
                                        let sel = item.behavior == beh;
                                        let lbl = if sel {
                                            format!("✓ {}", beh.compact_label())
                                        } else {
                                            beh.compact_label().to_string()
                                        };
                                        if ui
                                            .selectable_label(
                                                sel,
                                                egui::RichText::new(lbl).size(10.0),
                                            )
                                            .clicked()
                                        {
                                            item.behavior = beh;
                                        }
                                    }
                                });
                            });
                            ui.add_space(3.0);

                            match item.behavior {
                                LandslideObjectBehavior::TumbleDown => {
                                    ui.label(
                                        egui::RichText::new("Gaya Jatuh / Terguling:")
                                            .size(10.0)
                                            .color(egui::Color32::from_rgb(253, 186, 116)),
                                    );
                                    egui::ComboBox::from_id_salt((
                                        "ls_fpose",
                                        anim.id,
                                        item.marker_id,
                                    ))
                                    .width(ui.available_width())
                                    .truncate()
                                    .selected_text(item.fall_pose.label())
                                    .show_ui(ui, |ui| {
                                        for &fp in LandslideFallPose::ALL {
                                            ui.selectable_value(&mut item.fall_pose, fp, fp.label());
                                        }
                                    });
                                    if item.fall_pose == LandslideFallPose::Custom {
                                        ui.add_space(2.0);
                                        for (lbl, val, salt) in [
                                            ("Rot X:", &mut item.custom_rot_x, "rx"),
                                            ("Rot Y:", &mut item.custom_rot_y, "ry"),
                                            ("Rot Z:", &mut item.custom_rot_z, "rz"),
                                        ] {
                                            ui.horizontal(|ui| {
                                                ui.label(egui::RichText::new(lbl).size(10.0));
                                                numeric_spinner_w(
                                                    ui,
                                                    ("ls_crot", anim.id, item.marker_id, salt),
                                                    val,
                                                    78.0,
                                                    SpinnerConfig {
                                                        min: -180.0,
                                                        max: 180.0,
                                                        step: 10.0,
                                                        drag_speed: 1.0,
                                                        decimals: 0,
                                                        suffix: "°",
                                                        wrap_around: false,
                                                    },
                                                );
                                            });
                                        }
                                    }
                                    ui.add_space(2.0);
                                    let mut dist_pct = item.slide_distance_ratio * 100.0;
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Jarak Jatuh:").size(10.0));
                                        if numeric_spinner_w(
                                            ui,
                                            ("ls_sdist", anim.id, item.marker_id),
                                            &mut dist_pct,
                                            78.0,
                                            SpinnerConfig {
                                                min: 25.0,
                                                max: 100.0,
                                                step: 5.0,
                                                drag_speed: 1.0,
                                                decimals: 0,
                                                suffix: " %",
                                                wrap_around: false,
                                            },
                                        ) {
                                            item.slide_distance_ratio =
                                                (dist_pct / 100.0).clamp(0.25, 1.0);
                                        }
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Pantulan:").size(10.0));
                                        numeric_spinner_w(
                                            ui,
                                            ("ls_bnc", anim.id, item.marker_id),
                                            &mut item.bounce_intensity,
                                            78.0,
                                            SpinnerConfig {
                                                min: 0.0,
                                                max: 1.5,
                                                step: 0.1,
                                                drag_speed: 0.05,
                                                decimals: 2,
                                                suffix: "x",
                                                wrap_around: false,
                                            },
                                        );
                                    });
                                }
                                LandslideObjectBehavior::BuriedInPlace => {
                                    ui.label(
                                        egui::RichText::new("Tingkat Timbunan:")
                                            .size(10.0)
                                            .color(egui::Color32::from_rgb(253, 164, 175)),
                                    );
                                    egui::ComboBox::from_id_salt((
                                        "ls_bmode",
                                        anim.id,
                                        item.marker_id,
                                    ))
                                    .width(ui.available_width())
                                    .truncate()
                                    .selected_text(item.burial_mode.label())
                                    .show_ui(ui, |ui| {
                                        for &bm in LandslideBurialMode::ALL {
                                            ui.selectable_value(
                                                &mut item.burial_mode,
                                                bm,
                                                bm.label(),
                                            );
                                        }
                                    });
                                }
                            }
                        });
                    ui.add_space(4.0);
                }

                if let Some(rm) = remove_idx {
                    let removed = cfg.affected_objects.remove(rm);
                    if state
                        .landslide_preview
                        .is_some_and(|(aid, fm, _)| aid == anim.id && fm == Some(removed.marker_id))
                    {
                        state.landslide_preview = None;
                    }
                }
                if let Some(mid) = preview_obj {
                    if state
                        .landslide_preview
                        .is_some_and(|(aid, fm, _)| aid == anim.id && fm == Some(mid))
                    {
                        state.landslide_preview = None;
                    } else {
                        state.landslide_preview = Some((anim.id, Some(mid), 0.0));
                    }
                }
            }
        });
    });

    // Card 4: Timing
    inspector_card(ui, "Durasi & Jeda", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("ls_del", anim.id),
                    &mut cfg.delay_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 3600.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Retak Awal:");
                numeric_spinner_w(
                    ui,
                    ("ls_pre", anim.id),
                    &mut cfg.precursor_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.5,
                        max: 20.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Debu Mereda:");
                numeric_spinner_w(
                    ui,
                    ("ls_settle", anim.id),
                    &mut cfg.settle_fade_sec,
                    86.0,
                    SpinnerConfig {
                        min: 1.0,
                        max: 30.0,
                        step: 0.5,
                        drag_speed: 0.2,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
        });
    });

    if cfg != original {
        write_landslide_anim_config(anim, &cfg);
    }
}

fn draw_water_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_water_anim_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.environment_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(12, 34, 54))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(56, 189, 248)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(186, 230, 253)),
                );
            });
        ui.add_space(4.0);
    }

    // Card 1: Identity & Water Type
    inspector_card(ui, "Simulasi Air — Jenis & Area", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            ui.label("Jenis Perairan:");
            let prev_kind = cfg.kind;
            egui::ComboBox::from_id_salt(("water_kind", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.kind.label())
                .show_ui(ui, |ui| {
                    for &k in WaterSimKind::ALL {
                        ui.selectable_value(&mut cfg.kind, k, k.label());
                    }
                });
            if cfg.kind != prev_kind {
                let keep_preview = cfg.always_preview_in_editor;
                let keep_alt = cfg.base_altitude_m;
                let keep_objs = cfg.water_objects.clone();
                cfg = WaterAnimConfig::default_for(cfg.kind);
                cfg.always_preview_in_editor = keep_preview;
                cfg.base_altitude_m = keep_alt;
                cfg.water_objects = keep_objs;
            }

            ui.add_space(5.0);
            ui.label("Gaya Tepi Air:");
            let mut style = cfg.effective_edge_style();
            egui::ComboBox::from_id_salt(("water_edge_style", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(style.label())
                .show_ui(ui, |ui| {
                    for &st in WaterEdgeStyle::ALL {
                        ui.selectable_value(&mut style, st, st.label());
                    }
                });
            if style != cfg.effective_edge_style() {
                cfg.edge_style = Some(style);
                if style == WaterEdgeStyle::NaturalShore
                    && cfg.kind != WaterSimKind::Flood
                    && cfg.start_level_m > 0.2
                {
                    cfg.start_level_m = match cfg.kind {
                        WaterSimKind::Ocean => 0.08,
                        WaterSimKind::River => 0.05,
                        WaterSimKind::Flood => cfg.start_level_m,
                    };
                    cfg.target_level_m = cfg.start_level_m;
                } else if style == WaterEdgeStyle::RaisedPool && cfg.start_level_m < 0.25 {
                    cfg.start_level_m = 0.6;
                    if cfg.kind != WaterSimKind::Flood {
                        cfg.target_level_m = cfg.start_level_m;
                    }
                }
            }
            ui.label(
                egui::RichText::new(match style {
                    WaterEdgeStyle::NaturalShore => {
                        "Tepi air memudar halus menyatu dengan peta datar tanpa dinding kotak."
                    }
                    WaterEdgeStyle::RaisedPool => {
                        "Permukaan terangkat dengan dinding samping (kolam, bendungan, banjir)."
                    }
                })
                .size(9.5)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            if style == WaterEdgeStyle::NaturalShore {
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label("Lebar Pudar Tepi:").on_hover_text(
                        "Jarak gradasi dari tepi poligon agar pantai/sungai menyatu mulus ke peta.",
                    );
                    numeric_spinner_w(
                        ui,
                        ("wat_feather", anim.id),
                        &mut cfg.shore_feather_m,
                        86.0,
                        SpinnerConfig {
                            min: 0.5,
                            max: 80.0,
                            step: 0.5,
                            drag_speed: 0.2,
                            decimals: 1,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.add_space(4.0);
            ui.checkbox(
                &mut cfg.always_preview_in_editor,
                "Tampilkan Preview Air di Editor",
            );
            ui.add_space(4.0);
            let redrawing = state.tool_mode == ToolMode::DrawWaterPolygon
                && state.redrawing_water_anim_id == Some(anim.id);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("Poligon: {} titik", anim.geom.len()))
                        .size(10.0)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                );
                if ui
                    .button(if redrawing {
                        "Batal Gambar Ulang"
                    } else {
                        "Gambar Ulang Area"
                    })
                    .clicked()
                {
                    if redrawing {
                        state.draft_points_lnglat.clear();
                        state.redrawing_water_anim_id = None;
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.draft_points_lnglat.clear();
                        state.redrawing_water_anim_id = Some(anim.id);
                        state.tool_mode = ToolMode::DrawWaterPolygon;
                        state.status_banner = Some(
                            "Klik minimal 3 titik baru di peta untuk mengganti area poligon air (Enter selesai, Esc batal).".into(),
                        );
                    }
                }
            });
        });
    });

    // Card 2: Water Elevation, Base Altitude & Flood Rise
    inspector_card(ui, "Ketinggian & Altitude Air", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            let eff_style = cfg.effective_edge_style();
            ui.horizontal(|ui| {
                ui.label("Altitude Dasar:").on_hover_text(
                    "Ketinggian dasar air dari tanah peta (0 m untuk peta datar OSM, atau naikkan jika dipasang di atas Terrain 3D/bukit/kawah).",
                );
                numeric_spinner_w(
                    ui,
                    ("wat_alt", anim.id),
                    &mut cfg.base_altitude_m,
                    88.0,
                    SpinnerConfig {
                        min: -50.0,
                        max: 2000.0,
                        step: 0.5,
                        drag_speed: 0.2,
                        decimals: 2,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                let lbl = if cfg.kind == WaterSimKind::Flood {
                    "Tinggi Awal:"
                } else if eff_style == WaterEdgeStyle::NaturalShore {
                    "Tinggi Tengah:"
                } else {
                    "Tinggi Permukaan:"
                };
                ui.label(lbl).on_hover_text(if eff_style == WaterEdgeStyle::NaturalShore {
                    "Ketinggian tambahan di area tengah air (tepi poligon tetap menempel rata di tanah)."
                } else {
                    "Ketinggian muka air di atas Altitude Dasar."
                });
                numeric_spinner_w(
                    ui,
                    ("wat_lvl0", anim.id),
                    &mut cfg.start_level_m,
                    88.0,
                    SpinnerConfig {
                        min: -2.0,
                        max: 40.0,
                        step: 0.1,
                        drag_speed: 0.05,
                        decimals: 2,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            if cfg.kind == WaterSimKind::Flood {
                ui.horizontal(|ui| {
                    ui.label("Tinggi Puncak Banjir:");
                    numeric_spinner_w(
                        ui,
                        ("wat_lvl1", anim.id),
                        &mut cfg.target_level_m,
                        88.0,
                        SpinnerConfig {
                            min: 0.0,
                            max: 40.0,
                            step: 0.25,
                            drag_speed: 0.08,
                            decimals: 2,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Durasi Naik:");
                    numeric_spinner_w(
                        ui,
                        ("wat_rise", anim.id),
                        &mut cfg.rise_duration_sec,
                        88.0,
                        SpinnerConfig {
                            min: 0.5,
                            max: 600.0,
                            step: 1.0,
                            drag_speed: 0.2,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
                ui.checkbox(&mut cfg.recede_after_peak, "Surut Kembali Setelah Puncak");
                if cfg.recede_after_peak {
                    ui.horizontal(|ui| {
                        ui.label("Tahan di Puncak:");
                        numeric_spinner_w(
                            ui,
                            ("wat_phold", anim.id),
                            &mut cfg.peak_hold_sec,
                            88.0,
                            SpinnerConfig {
                                min: 0.0,
                                max: 600.0,
                                step: 1.0,
                                drag_speed: 0.2,
                                decimals: 1,
                                suffix: " dtk",
                                wrap_around: false,
                            },
                        );
                    });
                }
            } else {
                cfg.target_level_m = cfg.start_level_m;
            }
        });
    });

    // Card 3: Waves, Current & Visual Appearance
    inspector_card(ui, "Ombak, Arus & Warna Air", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 140.0).clamp(60.0, 128.0);
            ui.horizontal(|ui| {
                ui.label("Tinggi Ombak:");
                numeric_spinner_w(
                    ui,
                    ("wat_wh", anim.id),
                    &mut cfg.wave_height_m,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 4.0,
                        step: 0.05,
                        drag_speed: 0.02,
                        decimals: 2,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Kerapatan Riak:");
                ui.add(egui::Slider::new(&mut cfg.wave_frequency, 0.2..=4.0).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Kecepatan Arus:");
                numeric_spinner_w(
                    ui,
                    ("wat_spd", anim.id),
                    &mut cfg.flow_speed_mps,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 18.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " m/s",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Arah Arus / Ombak:");
                numeric_spinner_w(
                    ui,
                    ("wat_dir", anim.id),
                    &mut cfg.flow_dir_deg,
                    86.0,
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
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Warna:");
                for (lbl, hex) in [
                    ("Laut", "#0c5d8a"),
                    ("Sungai", "#197278"),
                    ("Toska", "#0d9488"),
                    ("Banjir", "#6e5c3f"),
                    ("Lumpur", "#57442c"),
                ] {
                    if ui
                        .selectable_label(cfg.color_hex.eq_ignore_ascii_case(hex), lbl)
                        .clicked()
                    {
                        cfg.color_hex = hex.to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Opasitas:");
                ui.add(egui::Slider::new(&mut cfg.opacity, 0.25..=0.98).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Buih / Kilau:");
                ui.add(egui::Slider::new(&mut cfg.foam_intensity, 0.0..=1.5).fixed_decimals(2));
            });
        });
    });

    // Card 4: 3D Objects in Water (Float / HalfSubmerged / Sink + Shoreline Route Blocker)
    inspector_card(ui, "Objek 3D di Perairan (Apung / Tenggelam)", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            let mut block_routes = cfg.effective_block_unlisted_routes();
            if ui
                .checkbox(&mut block_routes, "Tahan Rute Objek Non-Daftar di Tepi Air")
                .on_hover_text(
                    "Objek 3D yang bergerak lewat Rute akan otomatis berhenti di tepi poligon air bila tidak masuk daftar ini (objek udara/terbang >2.5m tetap bebas melintas).",
                )
                .changed()
            {
                cfg.block_unlisted_routes = Some(block_routes);
            }
            ui.add_space(4.0);

            let picking_this = state.tool_mode == ToolMode::PickWaterObject
                && state.picking_water_objects_for_anim_id == Some(anim.id);
            let btn_w = (ui.available_width() - 2.0).max(80.0);
            let pick_btn = egui::Button::new(
                egui::RichText::new(if picking_this {
                    "Klik Objek 3D di Peta... (Selesai / Esc)"
                } else {
                    "+ Pilih Objek 3D di Peta"
                })
                .size(11.0)
                .strong()
                .color(egui::Color32::WHITE),
            )
            .fill(if picking_this {
                egui::Color32::from_rgb(180, 83, 9)
            } else {
                egui::Color32::from_rgb(2, 132, 199)
            })
            .min_size(egui::vec2(btn_w, 24.0));
            if ui.add(pick_btn).clicked() {
                if picking_this {
                    state.picking_water_objects_for_anim_id = None;
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.picking_water_objects_for_anim_id = Some(anim.id);
                    state.tool_mode = ToolMode::PickWaterObject;
                    state.status_banner = Some(
                        "Mode Pilih Objek Perairan: Klik objek 3D di peta (di air atau di darat yang akan masuk via Rute) untuk tambah/lepas — Esc selesai."
                            .into(),
                    );
                }
            }

            // Quick dropdown add fallback
            let available_markers: Vec<(Uuid, String)> = state
                .markers
                .iter()
                .filter(|m| {
                    !is_terrain_marker(m)
                        && !cfg.water_objects.iter().any(|o| o.marker_id == m.id)
                })
                .map(|m| (m.id, m.name.clone()))
                .collect();
            if !available_markers.is_empty() {
                ui.add_space(4.0);
                let mut add_mid: Option<Uuid> = None;
                egui::ComboBox::from_id_salt(("water_add_obj", anim.id))
                    .width(ui.available_width())
                    .truncate()
                    .selected_text("+ Tambah Objek 3D dari Daftar...")
                    .show_ui(ui, |ui| {
                        for (mid, name) in &available_markers {
                            if ui.selectable_label(false, name).clicked() {
                                add_mid = Some(*mid);
                            }
                        }
                    });
                if let Some(mid) = add_mid {
                    cfg.water_objects.push(WaterTrackedObject::new(
                        mid,
                        WaterObjectBehavior::Float,
                    ));
                }
            }

            ui.add_space(5.0);
            if cfg.water_objects.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "Belum ada objek 3D terpilih. Pilih kapal, orang berenang, korban, atau kendaraan di peta agar bisa mengapung, setengah terapung, atau tenggelam.",
                    )
                    .size(10.0)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
                );
            } else {
                let mut remove_idx: Option<usize> = None;
                let mut toggle_sink_preview: Option<Uuid> = None;
                let active_sink_preview = state.water_sink_preview;

                for (idx, item) in cfg.water_objects.iter_mut().enumerate() {
                    let marker_opt = state.markers.iter().find(|m| m.id == item.marker_id);
                    let marker_name = marker_opt
                        .map(|m| m.name.as_str())
                        .unwrap_or("(Objek Terhapus)");
                    let is_inside = marker_opt.is_some_and(|m| {
                        point_in_water_polygon_lnglat(m.lng, m.lat, &anim.geom)
                    });
                    let border_col = match item.behavior {
                        WaterObjectBehavior::Float => egui::Color32::from_rgb(14, 116, 144),
                        WaterObjectBehavior::HalfSubmerged => egui::Color32::from_rgb(180, 83, 9),
                        WaterObjectBehavior::Sink => egui::Color32::from_rgb(190, 18, 60),
                    };

                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(15, 23, 36))
                        .stroke(egui::Stroke::new(1.0, border_col))
                        .corner_radius(5.0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());

                            // Header: Name + Inside/Land badge + Remove
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(marker_name)
                                            .size(11.0)
                                            .strong()
                                            .color(egui::Color32::WHITE),
                                    )
                                    .truncate(),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .small_button(
                                                egui::RichText::new("×")
                                                    .color(egui::Color32::from_rgb(248, 113, 113)),
                                            )
                                            .on_hover_text("Hapus dari daftar objek perairan")
                                            .clicked()
                                        {
                                            remove_idx = Some(idx);
                                        }
                                        let (loc_txt, loc_col) = if is_inside {
                                            ("Di Air", egui::Color32::from_rgb(56, 189, 248))
                                        } else {
                                            ("Via Rute", egui::Color32::from_rgb(148, 163, 184))
                                        };
                                        ui.label(
                                            egui::RichText::new(loc_txt)
                                                .size(9.5)
                                                .color(loc_col),
                                        );
                                    },
                                );
                            });

                            ui.add_space(3.0);

                            // 3 exclusive behavior choices (checklist-style pills)
                            ui.scope(|ui| {
                                ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
                                ui.spacing_mut().button_padding = egui::vec2(5.0, 2.0);
                                ui.horizontal_wrapped(|ui| {
                                    for &beh in WaterObjectBehavior::ALL {
                                        let sel = item.behavior == beh;
                                        let lbl = if sel {
                                            format!("✓ {}", beh.compact_label())
                                        } else {
                                            beh.compact_label().to_string()
                                        };
                                        if ui
                                            .selectable_label(
                                                sel,
                                                egui::RichText::new(lbl).size(10.0),
                                            )
                                            .clicked()
                                        {
                                            item.behavior = beh;
                                        }
                                    }
                                });
                            });

                            ui.add_space(3.0);

                            // Mode-specific controls
                            match item.behavior {
                                WaterObjectBehavior::Float => {
                                    ui.label(
                                        egui::RichText::new("Gaya Mengapung:")
                                            .size(10.0)
                                            .color(egui::Color32::from_rgb(186, 230, 253)),
                                    );
                                    egui::ComboBox::from_id_salt((
                                        "wat_fpose",
                                        anim.id,
                                        item.marker_id,
                                    ))
                                    .width(ui.available_width())
                                    .truncate()
                                    .selected_text(item.float_pose.label())
                                    .show_ui(ui, |ui| {
                                        for &p in WaterFloatPose::ALL {
                                            ui.selectable_value(&mut item.float_pose, p, p.label());
                                        }
                                    });
                                    ui.add_space(2.0);
                                    ui.checkbox(
                                        &mut item.drift_enabled,
                                        "Hanyut Pelan Ikut Arus (bila diam)",
                                    );
                                    if item.drift_enabled {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Faktor Arus:").size(10.0),
                                            );
                                            numeric_spinner_w(
                                                ui,
                                                ("wat_drift", anim.id, item.marker_id),
                                                &mut item.drift_factor,
                                                78.0,
                                                SpinnerConfig {
                                                    min: 0.05,
                                                    max: 2.0,
                                                    step: 0.05,
                                                    drag_speed: 0.02,
                                                    decimals: 2,
                                                    suffix: "x",
                                                    wrap_around: false,
                                                },
                                            );
                                        });
                                    }
                                }
                                WaterObjectBehavior::HalfSubmerged => {
                                    let mut pct = item.submerge_ratio * 100.0;
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("Terbenam:").size(10.0),
                                        );
                                        if numeric_spinner_w(
                                            ui,
                                            ("wat_subm", anim.id, item.marker_id),
                                            &mut pct,
                                            80.0,
                                            SpinnerConfig {
                                                min: 15.0,
                                                max: 85.0,
                                                step: 5.0,
                                                drag_speed: 0.5,
                                                decimals: 0,
                                                suffix: " %",
                                                wrap_around: false,
                                            },
                                        ) {
                                            item.submerge_ratio = (pct / 100.0).clamp(0.15, 0.85);
                                        }
                                    });

                                    // Optional custom clip selector (e.g. swimming / treading water / waving)
                                    let clip_options: Vec<(String, String)> = marker_opt
                                        .map(|m| {
                                            crate::ui::model_action_anim::available_actions_for_model(
                                                state,
                                                &m.model_path,
                                            )
                                        })
                                        .unwrap_or_default();
                                    let selected_clip_label =
                                        if item.half_submerged_anim_slug.trim().is_empty() {
                                            "Default (Idle)".to_string()
                                        } else if let Some((_, lbl)) = clip_options
                                            .iter()
                                            .find(|(s, _)| s == item.half_submerged_anim_slug.trim())
                                        {
                                            lbl.clone()
                                        } else if let Some(emb) = item
                                            .half_submerged_anim_slug
                                            .trim()
                                            .strip_prefix("embedded:")
                                        {
                                            format!("Clip: {emb}")
                                        } else {
                                            format!("{} (tidak ada — Idle)", item.half_submerged_anim_slug)
                                        };

                                    ui.add_space(3.0);
                                    ui.label(
                                        egui::RichText::new("Klip Animasi di Air:")
                                            .size(10.0)
                                            .color(egui::Color32::from_rgb(253, 230, 138)),
                                    );
                                    egui::ComboBox::from_id_salt((
                                        "wat_half_clip",
                                        anim.id,
                                        item.marker_id,
                                    ))
                                    .width(ui.available_width())
                                    .truncate()
                                    .selected_text(&selected_clip_label)
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_label(
                                                item.half_submerged_anim_slug.trim().is_empty(),
                                                "Default (Idle)",
                                            )
                                            .clicked()
                                        {
                                            item.half_submerged_anim_slug.clear();
                                        }
                                        for (slug, lbl) in &clip_options {
                                            let is_sel =
                                                item.half_submerged_anim_slug.trim() == slug;
                                            if ui.selectable_label(is_sel, lbl).clicked() {
                                                item.half_submerged_anim_slug = slug.clone();
                                            }
                                        }
                                    });

                                    if !item.half_submerged_anim_slug.trim().is_empty() {
                                        ui.add_space(2.0);
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new("Kecepatan Klip:").size(10.0),
                                            );
                                            numeric_spinner_w(
                                                ui,
                                                ("wat_half_spd", anim.id, item.marker_id),
                                                &mut item.half_submerged_anim_speed,
                                                72.0,
                                                SpinnerConfig {
                                                    min: 0.25,
                                                    max: 3.0,
                                                    step: 0.1,
                                                    drag_speed: 0.02,
                                                    decimals: 2,
                                                    suffix: "x",
                                                    wrap_around: false,
                                                },
                                            );
                                        });
                                        ui.label(
                                            egui::RichText::new(
                                                "Klip aktif otomatis saat objek berada di air (baik diam maupun bergerak rute default).",
                                            )
                                            .size(9.5)
                                            .color(egui::Color32::from_rgb(167, 243, 208)),
                                        );
                                    } else if clip_options.is_empty() {
                                        ui.label(
                                            egui::RichText::new(
                                                "Belum ada klip tambahan pada model ini — memakai Idle. Upload klip (mis. 'Berenang') di Assets -> 3D Models.",
                                            )
                                            .size(9.5)
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                        );
                                    } else {
                                        ui.label(
                                            egui::RichText::new(
                                                "Pilih klip seperti 'Berenang' agar aktif otomatis di air, atau biarkan Default (Idle).",
                                            )
                                            .size(9.5)
                                            .color(egui::Color32::from_rgb(148, 163, 184)),
                                        );
                                    }
                                }
                                WaterObjectBehavior::Sink => {
                                    ui.label(
                                        egui::RichText::new("Pemicu Tenggelam:")
                                            .size(10.0)
                                            .color(egui::Color32::from_rgb(253, 164, 175)),
                                    );
                                    egui::ComboBox::from_id_salt((
                                        "wat_strig",
                                        anim.id,
                                        item.marker_id,
                                    ))
                                    .width(ui.available_width())
                                    .truncate()
                                    .selected_text(item.sink_trigger.label())
                                    .show_ui(ui, |ui| {
                                        for &tr in WaterSinkTrigger::ALL {
                                            ui.selectable_value(
                                                &mut item.sink_trigger,
                                                tr,
                                                tr.label(),
                                            );
                                        }
                                    });
                                    ui.add_space(2.0);
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Durasi:").size(10.0));
                                        numeric_spinner_w(
                                            ui,
                                            ("wat_sdur", anim.id, item.marker_id),
                                            &mut item.sink_duration_sec,
                                            80.0,
                                            SpinnerConfig {
                                                min: 1.0,
                                                max: 60.0,
                                                step: 0.5,
                                                drag_speed: 0.1,
                                                decimals: 1,
                                                suffix: " dtk",
                                                wrap_around: false,
                                            },
                                        );
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Kemiringan:").size(10.0));
                                        numeric_spinner_w(
                                            ui,
                                            ("wat_stilt", anim.id, item.marker_id),
                                            &mut item.sink_tilt_deg,
                                            80.0,
                                            SpinnerConfig {
                                                min: 0.0,
                                                max: 85.0,
                                                step: 2.0,
                                                drag_speed: 0.5,
                                                decimals: 0,
                                                suffix: "°",
                                                wrap_around: false,
                                            },
                                        );
                                    });
                                    if item.sink_trigger == WaterSinkTrigger::OnWaterPlay {
                                        ui.horizontal(|ui| {
                                            ui.label(egui::RichText::new("Jeda:").size(10.0));
                                            numeric_spinner_w(
                                                ui,
                                                ("wat_sdel", anim.id, item.marker_id),
                                                &mut item.sink_delay_sec,
                                                80.0,
                                                SpinnerConfig {
                                                    min: 0.0,
                                                    max: 300.0,
                                                    step: 1.0,
                                                    drag_speed: 0.2,
                                                    decimals: 1,
                                                    suffix: " dtk",
                                                    wrap_around: false,
                                                },
                                            );
                                        });
                                    }
                                    ui.add_space(3.0);
                                    let is_prev = active_sink_preview.is_some_and(|(aid, mid, _)| {
                                        aid == anim.id && mid == item.marker_id
                                    });
                                    let prev_btn = egui::Button::new(
                                        egui::RichText::new(if is_prev {
                                            "⏹ Stop Preview Tenggelam"
                                        } else {
                                            "▶ Preview Tenggelam"
                                        })
                                        .size(10.5)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                    )
                                    .fill(if is_prev {
                                        egui::Color32::from_rgb(180, 83, 9)
                                    } else {
                                        egui::Color32::from_rgb(190, 18, 60)
                                    })
                                    .min_size(egui::vec2(ui.available_width(), 22.0));
                                    if ui.add(prev_btn).clicked() {
                                        toggle_sink_preview = Some(item.marker_id);
                                    }
                                }
                            }
                        });
                    ui.add_space(4.0);
                }

                if let Some(rm_idx) = remove_idx {
                    let removed = cfg.water_objects.remove(rm_idx);
                    if state
                        .water_sink_preview
                        .is_some_and(|(aid, mid, _)| aid == anim.id && mid == removed.marker_id)
                    {
                        state.water_sink_preview = None;
                    }
                }
                if let Some(mid) = toggle_sink_preview {
                    if state
                        .water_sink_preview
                        .is_some_and(|(aid, m, _)| aid == anim.id && m == mid)
                    {
                        state.water_sink_preview = None;
                    } else {
                        state.water_sink_preview = Some((anim.id, mid, 0.0));
                    }
                }
            }
        });
    });

    // Card 5: Timing
    inspector_card(ui, "Durasi & Jeda", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.checkbox(&mut cfg.continuous, "Aktif Terus (Sampai Stop)");
            if !cfg.continuous {
                ui.horizontal(|ui| {
                    ui.label("Durasi:");
                    numeric_spinner_w(
                        ui,
                        ("wat_dur", anim.id),
                        &mut cfg.duration_sec,
                        88.0,
                        SpinnerConfig {
                            min: 1.0,
                            max: 3600.0,
                            step: 5.0,
                            drag_speed: 0.5,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("wat_delay", anim.id),
                    &mut cfg.delay_sec,
                    88.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 3600.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
        });
    });

    if cfg != original {
        write_water_anim_config(anim, &cfg);
    }
}

fn draw_rain_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_rain_anim_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.environment_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(20, 26, 52))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(129, 140, 248)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(199, 210, 254)),
                );
            });
        ui.add_space(4.0);
    }

    // Card 1: Identity, Preset & Coverage
    inspector_card(ui, "Simulasi Hujan — Preset & Cakupan", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            ui.label("Preset Cuaca:");
            ui.horizontal_wrapped(|ui| {
                for &p in RainPreset::ALL {
                    let sel = cfg.preset == p;
                    if ui.selectable_label(sel, p.label()).clicked() && !sel {
                        cfg.apply_preset(p);
                    }
                }
            });
            ui.add_space(5.0);
            ui.label("Cakupan Hujan:");
            egui::ComboBox::from_id_salt(("rain_cov", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.coverage.label())
                .show_ui(ui, |ui| {
                    for &c in RainCoverage::ALL {
                        ui.selectable_value(&mut cfg.coverage, c, c.label());
                    }
                });

            if cfg.coverage == RainCoverage::LocalArea {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Radius Zona:");
                    numeric_spinner_w(
                        ui,
                        ("rain_rad", anim.id),
                        &mut cfg.radius_m,
                        92.0,
                        SpinnerConfig {
                            min: 15.0,
                            max: 4000.0,
                            step: 20.0,
                            drag_speed: 2.0,
                            decimals: 0,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
                let relocating = state.tool_mode == ToolMode::PlaceRainZone
                    && state.relocating_rain_anim_id == Some(anim.id);
                if ui
                    .button(if relocating {
                        "Klik Lokasi Baru di Peta... (Batal)"
                    } else {
                        "Pindah Lokasi Zona di Peta"
                    })
                    .clicked()
                {
                    if relocating {
                        state.relocating_rain_anim_id = None;
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.relocating_rain_anim_id = Some(anim.id);
                        state.tool_mode = ToolMode::PlaceRainZone;
                        state.status_banner = Some(
                            "Klik lokasi pusat baru di peta untuk zona hujan lokal (Esc batal)."
                                .into(),
                        );
                    }
                }
            }

            ui.add_space(4.0);
            ui.checkbox(
                &mut cfg.always_preview_in_editor,
                "Selalu Tampilkan Hujan di Editor",
            );
        });
    });

    // Card 2: Rain Physics & Wind
    inspector_card(ui, "Intensitas, Angin & Percikan", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Intensitas:");
                ui.add(egui::Slider::new(&mut cfg.intensity, 0.15..=2.0).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Kecepatan Jatuh:");
                numeric_spinner_w(
                    ui,
                    ("rain_fspd", anim.id),
                    &mut cfg.fall_speed_mps,
                    86.0,
                    SpinnerConfig {
                        min: 10.0,
                        max: 60.0,
                        step: 2.0,
                        drag_speed: 0.4,
                        decimals: 0,
                        suffix: " m/s",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Panjang Tetesan:");
                numeric_spinner_w(
                    ui,
                    ("rain_len", anim.id),
                    &mut cfg.drop_length_m,
                    86.0,
                    SpinnerConfig {
                        min: 0.4,
                        max: 7.0,
                        step: 0.2,
                        drag_speed: 0.05,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Kecepatan Angin:");
                numeric_spinner_w(
                    ui,
                    ("rain_wspd", anim.id),
                    &mut cfg.wind_speed_mps,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 28.0,
                        step: 1.0,
                        drag_speed: 0.2,
                        decimals: 1,
                        suffix: " m/s",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Arah Angin:");
                numeric_spinner_w(
                    ui,
                    ("rain_wdir", anim.id),
                    &mut cfg.wind_dir_deg,
                    86.0,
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
            });
            ui.checkbox(&mut cfg.splash_enabled, "Percikan Air di Permukaan Tanah");
        });
    });

    // Card 3: Storm Atmosphere & Lightning
    inspector_card(ui, "Mendung, Petir & Durasi", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Efek Mendung:");
                ui.add(egui::Slider::new(&mut cfg.overcast_strength, 0.0..=1.0).fixed_decimals(2));
            });
            ui.checkbox(&mut cfg.lightning_enabled, "Aktifkan Petir & Kilat");
            if cfg.lightning_enabled {
                ui.horizontal(|ui| {
                    ui.label("Interval Petir:");
                    numeric_spinner_w(
                        ui,
                        ("rain_ltg", anim.id),
                        &mut cfg.lightning_interval_sec,
                        86.0,
                        SpinnerConfig {
                            min: 1.5,
                            max: 30.0,
                            step: 0.5,
                            drag_speed: 0.1,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Transisi Mulai (Ramp):");
                numeric_spinner_w(
                    ui,
                    ("rain_ramp", anim.id),
                    &mut cfg.ramp_up_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 20.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.checkbox(&mut cfg.continuous, "Hujan Terus (Sampai Stop)");
            if !cfg.continuous {
                ui.horizontal(|ui| {
                    ui.label("Durasi:");
                    numeric_spinner_w(
                        ui,
                        ("rain_dur", anim.id),
                        &mut cfg.duration_sec,
                        86.0,
                        SpinnerConfig {
                            min: 1.0,
                            max: 3600.0,
                            step: 5.0,
                            drag_speed: 0.5,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("rain_delay", anim.id),
                    &mut cfg.delay_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 3600.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
        });
    });

    if cfg != original {
        write_rain_anim_config(anim, &cfg);
    }
}

fn draw_volcano_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_volcano_anim_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.environment_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(44, 18, 14))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(249, 115, 22)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(254, 215, 170)),
                );
            });
        ui.add_space(4.0);
    }

    let terrain_markers: Vec<(Uuid, String, f64, f64)> = state
        .markers
        .iter()
        .filter(|m| is_terrain_marker(m))
        .map(|m| (m.id, m.name.clone(), m.lng, m.lat))
        .collect();

    // Card 1: Target Terrain 3D & Crater Position
    inspector_card(ui, "Gunung Meletus — Terrain 3D & Kawah", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 140.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            ui.label("Target Terrain 3D:");
            let sel_terrain = cfg
                .terrain_marker_id
                .and_then(|sid| terrain_markers.iter().find(|(id, _, _, _)| *id == sid));
            let sel_label = sel_terrain
                .map(|(_, n, _, _)| n.as_str())
                .unwrap_or("-- Pilih Terrain 3D --");

            egui::ComboBox::from_id_salt(("volcano_terrain_combo", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(sel_label)
                .show_ui(ui, |ui| {
                    for (tid, tname, _, _) in &terrain_markers {
                        ui.selectable_value(&mut cfg.terrain_marker_id, Some(*tid), tname);
                    }
                });

            ui.add_space(4.0);
            let picking_this = state.tool_mode == ToolMode::PickVolcanoTerrain
                && state.picking_volcano_terrain_for_anim_id == Some(anim.id);
            ui.horizontal(|ui| {
                let pick_btn = egui::Button::new(
                    egui::RichText::new(if picking_this {
                        "Batal Pilih"
                    } else {
                        "Pilih di Peta"
                    })
                    .size(10.5)
                    .strong()
                    .color(egui::Color32::WHITE),
                )
                .fill(if picking_this {
                    egui::Color32::from_rgb(180, 83, 9)
                } else {
                    egui::Color32::from_rgb(194, 65, 12)
                });
                if ui
                    .add(pick_btn)
                    .on_hover_text("Klik langsung objek Terrain 3D di peta untuk menautkan gunung ini")
                    .clicked()
                {
                    if picking_this {
                        state.picking_volcano_terrain_for_anim_id = None;
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.picking_volcano_terrain_for_anim_id = Some(anim.id);
                        state.picking_volcano_create_immediately = false;
                        state.tool_mode = ToolMode::PickVolcanoTerrain;
                        state.status_banner = Some(
                            "Klik langsung objek Terrain 3D di peta untuk mengganti gunung target (Esc batal)."
                                .into(),
                        );
                    }
                }
                if let Some((_, _, lng, lat)) = sel_terrain
                    && ui
                        .button("Focus")
                        .on_hover_text("Arahkan kamera ke Terrain 3D target")
                        .clicked()
                {
                    let local = state.geo_anchor.lng_lat_alt_to_local(*lng, *lat, 0.0);
                    tcam.target_local = bevy::math::Vec2::new(local[0], local[2]);
                }
            });

            if sel_terrain.is_none() {
                ui.add_space(3.0);
                ui.label(
                    egui::RichText::new(
                        "Pilih Terrain 3D lewat dropdown atau tombol 'Pilih di Peta' agar erupsi aktif.",
                    )
                    .size(10.0)
                    .color(egui::Color32::from_rgb(251, 191, 36)),
                );
            }

            ui.add_space(5.0);
            ui.checkbox(
                &mut cfg.auto_detect_peak,
                "Deteksi Puncak Tertinggi Otomatis",
            );
            ui.horizontal(|ui| {
                ui.label("Radius Kawah:");
                numeric_spinner_w(
                    ui,
                    ("volc_crater_r", anim.id),
                    &mut cfg.crater_radius_m,
                    92.0,
                    SpinnerConfig {
                        min: 2.0,
                        max: 150.0,
                        step: 1.0,
                        drag_speed: 0.25,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Offset Kawah X:");
                numeric_spinner_w(
                    ui,
                    ("volc_off_x", anim.id),
                    &mut cfg.crater_offset_x_m,
                    82.0,
                    SpinnerConfig {
                        min: -500.0,
                        max: 500.0,
                        step: 1.0,
                        drag_speed: 0.3,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Offset Kawah Z:");
                numeric_spinner_w(
                    ui,
                    ("volc_off_z", anim.id),
                    &mut cfg.crater_offset_z_m,
                    82.0,
                    SpinnerConfig {
                        min: -500.0,
                        max: 500.0,
                        step: 1.0,
                        drag_speed: 0.3,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Offset Elevasi:");
                numeric_spinner_w(
                    ui,
                    ("volc_off_y", anim.id),
                    &mut cfg.crater_elevation_offset_m,
                    82.0,
                    SpinnerConfig {
                        min: -30.0,
                        max: 80.0,
                        step: 0.5,
                        drag_speed: 0.15,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.add_space(3.0);
            ui.checkbox(
                &mut cfg.always_preview_in_editor,
                "Selalu Preview Erupsi di Editor",
            );
        });
    });

    // Card 2: Preset & Timeline Phases
    inspector_card(ui, "Preset & Fase Waktu Erupsi", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 140.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Preset Erupsi:");
            let prev_preset = cfg.preset;
            egui::ComboBox::from_id_salt(("volcano_preset", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.preset.label())
                .show_ui(ui, |ui| {
                    for &p in VolcanoPreset::ALL {
                        ui.selectable_value(&mut cfg.preset, p, p.label());
                    }
                });
            if cfg.preset != prev_preset {
                cfg.apply_preset(cfg.preset);
            }
            ui.add_space(4.0);
            ui.checkbox(
                &mut cfg.continuous,
                "Erupsi Berkelanjutan (sampai Stop)",
            );
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("volc_delay", anim.id),
                    &mut cfg.delay_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 3600.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Fase Siaga:");
                numeric_spinner_w(
                    ui,
                    ("volc_pre", anim.id),
                    &mut cfg.pre_eruption_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 300.0,
                        step: 1.0,
                        drag_speed: 0.2,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            if !cfg.continuous {
                ui.horizontal(|ui| {
                    ui.label("Fase Puncak:");
                    numeric_spinner_w(
                        ui,
                        ("volc_peak", anim.id),
                        &mut cfg.peak_eruption_sec,
                        86.0,
                        SpinnerConfig {
                            min: 2.0,
                            max: 1800.0,
                            step: 2.0,
                            drag_speed: 0.4,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Fase Mereda:");
                    numeric_spinner_w(
                        ui,
                        ("volc_fade", anim.id),
                        &mut cfg.fade_out_sec,
                        86.0,
                        SpinnerConfig {
                            min: 0.0,
                            max: 300.0,
                            step: 1.0,
                            drag_speed: 0.2,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
        });
    });

    // Card 3: Visual & Physics (Plume, Wind, Lava, Pyroclastic, Bombs, Ash & Lightning)
    inspector_card(ui, "Visual & Fisika Erupsi", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Intensitas:");
                ui.add(egui::Slider::new(&mut cfg.intensity, 0.15..=2.0).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Tinggi Kolom Abu:");
                numeric_spinner_w(
                    ui,
                    ("volc_plume_h", anim.id),
                    &mut cfg.plume_height_m,
                    86.0,
                    SpinnerConfig {
                        min: 15.0,
                        max: 600.0,
                        step: 5.0,
                        drag_speed: 1.0,
                        decimals: 0,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Lebar Payung Abu:");
                numeric_spinner_w(
                    ui,
                    ("volc_plume_r", anim.id),
                    &mut cfg.plume_radius_m,
                    86.0,
                    SpinnerConfig {
                        min: 6.0,
                        max: 220.0,
                        step: 2.0,
                        drag_speed: 0.5,
                        decimals: 0,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Arah Angin:");
                numeric_spinner_w(
                    ui,
                    ("volc_wind_dir", anim.id),
                    &mut cfg.wind_dir_deg,
                    82.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 359.0,
                        step: 5.0,
                        drag_speed: 1.0,
                        decimals: 0,
                        suffix: "°",
                        wrap_around: true,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Kecepatan Angin:");
                ui.add(
                    egui::Slider::new(&mut cfg.wind_speed_mps, 0.0..=35.0)
                        .suffix(" m/s")
                        .fixed_decimals(1),
                );
            });

            ui.separator();
            ui.checkbox(
                &mut cfg.lava_flow_enabled,
                "Aliran Lava Menuruni Lereng Terrain",
            );
            if cfg.lava_flow_enabled {
                ui.horizontal(|ui| {
                    ui.label("Jumlah Alur:");
                    ui.add(egui::Slider::new(&mut cfg.lava_stream_count, 1..=6));
                });
                ui.horizontal(|ui| {
                    ui.label("Kecepatan Lava:");
                    ui.add(
                        egui::Slider::new(&mut cfg.lava_speed_mps, 0.5..=25.0)
                            .suffix(" m/s")
                            .fixed_decimals(1),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Jangkauan Lava:");
                    numeric_spinner_w(
                        ui,
                        ("volc_lava_reach", anim.id),
                        &mut cfg.lava_reach_m,
                        86.0,
                        SpinnerConfig {
                            min: 10.0,
                            max: 800.0,
                            step: 5.0,
                            drag_speed: 1.0,
                            decimals: 0,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
            }

            ui.separator();
            ui.checkbox(
                &mut cfg.pyroclastic_enabled,
                "Awan Panas (Pyroclastic Surge)",
            );
            if cfg.pyroclastic_enabled {
                ui.horizontal(|ui| {
                    ui.label("Jangkauan Awan:");
                    numeric_spinner_w(
                        ui,
                        ("volc_pyro_reach", anim.id),
                        &mut cfg.pyroclastic_reach_m,
                        86.0,
                        SpinnerConfig {
                            min: 15.0,
                            max: 900.0,
                            step: 5.0,
                            drag_speed: 1.0,
                            decimals: 0,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
            }

            ui.checkbox(
                &mut cfg.lava_bombs_enabled,
                "Lontaran Batu Pijar (Bom Vulkanik)",
            );
            if cfg.lava_bombs_enabled {
                ui.horizontal(|ui| {
                    ui.label("Jarak Lontar:");
                    numeric_spinner_w(
                        ui,
                        ("volc_bomb_range", anim.id),
                        &mut cfg.bomb_range_m,
                        86.0,
                        SpinnerConfig {
                            min: 10.0,
                            max: 500.0,
                            step: 5.0,
                            drag_speed: 1.0,
                            decimals: 0,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
            }

            ui.checkbox(&mut cfg.ash_fall_enabled, "Hujan Abu Vulkanik");
            ui.checkbox(&mut cfg.volcanic_lightning_enabled, "Petir Vulkanik di Kolom Abu");
            ui.horizontal(|ui| {
                ui.label("Redupkan Langit:");
                ui.add(
                    egui::Slider::new(&mut cfg.atmosphere_dim_strength, 0.0..=1.0)
                        .fixed_decimals(2),
                );
            });
        });
    });

    // Card 4: Tactical Hazard Zones (KRB III / II / I draped on terrain)
    inspector_card(ui, "Zona Bahaya KRB (Taktis)", false, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.checkbox(
                &mut cfg.krb_zones_enabled,
                "Tampilkan Cincin Zona KRB di Terrain",
            );
            if cfg.krb_zones_enabled {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("KRB III (Merah):")
                            .color(egui::Color32::from_rgb(248, 113, 113)),
                    );
                    numeric_spinner_w(
                        ui,
                        ("volc_krb3", anim.id),
                        &mut cfg.krb3_radius_m,
                        82.0,
                        SpinnerConfig {
                            min: 5.0,
                            max: 2500.0,
                            step: 5.0,
                            drag_speed: 1.0,
                            decimals: 0,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("KRB II (Oranye):")
                            .color(egui::Color32::from_rgb(251, 146, 60)),
                    );
                    numeric_spinner_w(
                        ui,
                        ("volc_krb2", anim.id),
                        &mut cfg.krb2_radius_m,
                        82.0,
                        SpinnerConfig {
                            min: 10.0,
                            max: 4000.0,
                            step: 5.0,
                            drag_speed: 1.0,
                            decimals: 0,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("KRB I (Kuning):")
                            .color(egui::Color32::from_rgb(250, 204, 21)),
                    );
                    numeric_spinner_w(
                        ui,
                        ("volc_krb1", anim.id),
                        &mut cfg.krb1_radius_m,
                        82.0,
                        SpinnerConfig {
                            min: 15.0,
                            max: 6000.0,
                            step: 5.0,
                            drag_speed: 1.0,
                            decimals: 0,
                            suffix: " m",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Opasitas KRB:");
                    ui.add(egui::Slider::new(&mut cfg.krb_opacity, 0.15..=0.95).fixed_decimals(2));
                });
            }
        });
    });

    if cfg != original {
        write_volcano_anim_config(anim, &cfg);
    }
}

fn draw_earthquake_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_earthquake_anim_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.environment_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(48, 16, 22))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(239, 68, 68)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(254, 202, 202)),
                );
            });
        ui.add_space(4.0);
    }

    // Card 1: Epicenter Location & Identity
    inspector_card(ui, "Gempa Bumi — Pusat Gempa (Episentrum)", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            let relocating = state.tool_mode == ToolMode::PlaceEarthquake
                && state.relocating_earthquake_anim_id == Some(anim.id);
            ui.horizontal(|ui| {
                let move_btn = egui::Button::new(
                    egui::RichText::new(if relocating {
                        "Batal Pindah"
                    } else {
                        "Pindah Titik di Peta"
                    })
                    .size(10.5)
                    .strong()
                    .color(egui::Color32::WHITE),
                )
                .fill(if relocating {
                    egui::Color32::from_rgb(180, 83, 9)
                } else {
                    egui::Color32::from_rgb(220, 38, 38)
                });
                if ui
                    .add(move_btn)
                    .on_hover_text("Klik lokasi baru di peta untuk memindahkan pusat gempa")
                    .clicked()
                {
                    if relocating {
                        state.relocating_earthquake_anim_id = None;
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.relocating_earthquake_anim_id = Some(anim.id);
                        state.tool_mode = ToolMode::PlaceEarthquake;
                        state.status_banner = Some(
                            "Klik lokasi baru di peta untuk memindahkan pusat gempa (Esc batal)."
                                .into(),
                        );
                    }
                }
                if cfg.has_playable_setup(anim)
                    && ui
                        .button("Focus")
                        .on_hover_text("Arahkan kamera ke pusat gempa")
                        .clicked()
                {
                    let local = state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.0);
                    tcam.target_local = bevy::math::Vec2::new(local[0], local[2]);
                }
            });

            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Lng:");
                numeric_spinner_w(
                    ui,
                    ("quake_lng", anim.id),
                    &mut cfg.lng,
                    118.0,
                    SpinnerConfig {
                        min: -180.0,
                        max: 180.0,
                        step: 0.0005,
                        drag_speed: 0.0001,
                        decimals: 6,
                        suffix: "",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Lat:");
                numeric_spinner_w(
                    ui,
                    ("quake_lat", anim.id),
                    &mut cfg.lat,
                    118.0,
                    SpinnerConfig {
                        min: -85.0,
                        max: 85.0,
                        step: 0.0005,
                        drag_speed: 0.0001,
                        decimals: 6,
                        suffix: "",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Kedalaman:");
                numeric_spinner_w(
                    ui,
                    ("quake_depth", anim.id),
                    &mut cfg.depth_km,
                    88.0,
                    SpinnerConfig {
                        min: 0.5,
                        max: 700.0,
                        step: 1.0,
                        drag_speed: 0.2,
                        decimals: 1,
                        suffix: " km",
                        wrap_around: false,
                    },
                );
            });
            ui.add_space(3.0);
            ui.checkbox(
                &mut cfg.always_preview_in_editor,
                "Preview Gelombang di Editor",
            );
            ui.label(
                egui::RichText::new("Getaran kamera hanya aktif saat Play / Preview.")
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            );
        });
    });

    // Card 2: Magnitude, Unbounded Impact Radius & Duration
    inspector_card(ui, "Magnitudo, Radius Dampak & Durasi", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Preset Gempa:");
            let prev_preset = cfg.preset;
            egui::ComboBox::from_id_salt(("quake_preset", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.preset.label())
                .show_ui(ui, |ui| {
                    for &p in EarthquakePreset::ALL {
                        ui.selectable_value(&mut cfg.preset, p, p.label());
                    }
                });
            if cfg.preset != prev_preset {
                let keep_lng = cfg.lng;
                let keep_lat = cfg.lat;
                let keep_prev = cfg.always_preview_in_editor;
                cfg.apply_preset(cfg.preset);
                cfg.lng = keep_lng;
                cfg.lat = keep_lat;
                cfg.always_preview_in_editor = keep_prev;
            }
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label("Magnitudo (Mw):");
                ui.add(
                    egui::Slider::new(&mut cfg.magnitude, 1.0..=10.0)
                        .prefix("M ")
                        .fixed_decimals(1),
                );
            });

            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label("Satuan Radius:");
                ui.selectable_value(
                    &mut cfg.radius_unit,
                    EarthquakeRadiusUnit::Meters,
                    "Meter (m)",
                );
                ui.selectable_value(
                    &mut cfg.radius_unit,
                    EarthquakeRadiusUnit::Kilometers,
                    "Kilometer (km)",
                );
            });

            // Unbounded impact radius input (no artificial upper limit!)
            ui.horizontal(|ui| {
                ui.label("Radius Dampak:");
                match cfg.radius_unit {
                    EarthquakeRadiusUnit::Meters => {
                        numeric_spinner_w(
                            ui,
                            ("quake_radius_m", anim.id),
                            &mut cfg.impact_radius_m,
                            104.0,
                            SpinnerConfig {
                                min: 5.0,
                                max: 1.0e9,
                                step: 50.0,
                                drag_speed: 5.0,
                                decimals: 0,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                    }
                    EarthquakeRadiusUnit::Kilometers => {
                        let mut km = cfg.impact_radius_m / 1000.0;
                        let before = km;
                        numeric_spinner_w(
                            ui,
                            ("quake_radius_km", anim.id),
                            &mut km,
                            104.0,
                            SpinnerConfig {
                                min: 0.01,
                                max: 1.0e6,
                                step: 0.5,
                                drag_speed: 0.1,
                                decimals: 2,
                                suffix: " km",
                                wrap_around: false,
                            },
                        );
                        if (km - before).abs() > 1e-9 {
                            cfg.impact_radius_m = (km * 1000.0).max(5.0);
                        }
                    }
                }
            });
            ui.label(
                egui::RichText::new(format!(
                    "Jangkauan aktif: {} (tanpa batas maksimal — ketik angka bebas)",
                    cfg.formatted_radius()
                ))
                .size(9.5)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );

            ui.separator();
            ui.checkbox(
                &mut cfg.continuous,
                "Gempa Terus-Menerus (sampai Stop)",
            );
            if !cfg.continuous {
                ui.horizontal(|ui| {
                    ui.label("Durasi Gempa:");
                    numeric_spinner_w(
                        ui,
                        ("quake_dur", anim.id),
                        &mut cfg.duration_sec,
                        90.0,
                        SpinnerConfig {
                            min: 1.0,
                            max: 3600.0,
                            step: 2.0,
                            drag_speed: 0.3,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("quake_delay", anim.id),
                    &mut cfg.delay_sec,
                    90.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 3600.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            if !cfg.continuous {
                ui.checkbox(&mut cfg.aftershock_enabled, "Aktifkan Gempa Susulan (Aftershock)");
                if cfg.aftershock_enabled {
                    ui.horizontal(|ui| {
                        ui.label("Jeda Susulan:");
                        numeric_spinner_w(
                            ui,
                            ("quake_as_delay", anim.id),
                            &mut cfg.aftershock_delay_sec,
                            86.0,
                            SpinnerConfig {
                                min: 1.0,
                                max: 300.0,
                                step: 1.0,
                                drag_speed: 0.2,
                                decimals: 1,
                                suffix: " dtk",
                                wrap_around: false,
                            },
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Durasi Susulan:");
                        numeric_spinner_w(
                            ui,
                            ("quake_as_dur", anim.id),
                            &mut cfg.aftershock_duration_sec,
                            86.0,
                            SpinnerConfig {
                                min: 1.0,
                                max: 300.0,
                                step: 1.0,
                                drag_speed: 0.2,
                                decimals: 1,
                                suffix: " dtk",
                                wrap_around: false,
                            },
                        );
                    });
                }
            }
        });
    });

    // Card 3: Seismic Waves & Camera Shake
    inspector_card(ui, "Gelombang Seismik & Getaran Kamera", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Waktu Sebar 1 Cincin:");
                numeric_spinner_w(
                    ui,
                    ("quake_wave_t", anim.id),
                    &mut cfg.wave_travel_sec,
                    82.0,
                    SpinnerConfig {
                        min: 0.8,
                        max: 60.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Jumlah Cincin:");
                ui.add(egui::Slider::new(&mut cfg.ring_count, 1..=6));
            });
            ui.horizontal(|ui| {
                ui.label("Ketebalan Cincin:");
                ui.add(
                    egui::Slider::new(&mut cfg.ring_thickness_ratio, 0.01..=0.25)
                        .fixed_decimals(3),
                );
            });
            ui.checkbox(
                &mut cfg.dual_wave_enabled,
                "Mode Dual-Wave (P-Wave Kuning + S-Wave Utama)",
            );
            ui.horizontal(|ui| {
                ui.label("Warna Gelombang:");
                let mut rgb = parse_hex_color32(&cfg.color_hex, [239, 68, 68]);
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    cfg.color_hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                }
            });

            ui.separator();
            ui.checkbox(
                &mut cfg.camera_shake_enabled,
                "Getarkan Kamera / Peta saat Play",
            );
            if cfg.camera_shake_enabled {
                ui.horizontal(|ui| {
                    ui.label("Pengali Getaran:");
                    ui.add(
                        egui::Slider::new(&mut cfg.camera_shake_multiplier, 0.0..=2.5)
                            .suffix("x")
                            .fixed_decimals(2),
                    );
                });
                ui.checkbox(
                    &mut cfg.attenuate_shake_by_distance,
                    "Redam Getaran Jika Kamera di Luar Radius",
                );
            }
        });
    });

    // Card 4: Extra Visuals & MMI Tactical Zones
    inspector_card(ui, "Visual Tambahan & Zona MMI (Taktis)", false, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.checkbox(&mut cfg.epicenter_beacon_enabled, "Penanda Episentrum 3D");
            ui.checkbox(
                &mut cfg.ground_cracks_enabled,
                "Retakan Tanah & Debu Seismik di Pusat",
            );
            ui.checkbox(
                &mut cfg.mmi_zones_enabled,
                "Zona Dampak MMI (Merah / Oranye / Kuning)",
            );
            if cfg.mmi_zones_enabled {
                ui.horizontal(|ui| {
                    ui.label("Opasitas MMI:");
                    ui.add(
                        egui::Slider::new(&mut cfg.mmi_opacity, 0.10..=0.90).fixed_decimals(2),
                    );
                });
            }
            ui.checkbox(
                &mut cfg.hud_alert_enabled,
                "Tampilkan Banner Info Gempa (HUD) saat Play",
            );
        });
    });

    if cfg != original {
        write_earthquake_anim_config(anim, &cfg);
    }
}

fn draw_wind_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_wind_anim_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.environment_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(14, 34, 42))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(45, 212, 191)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(153, 246, 228)),
                );
            });
        ui.add_space(4.0);
    }

    // Card 1: Wind Mode, Preset & Location / Path
    inspector_card(ui, "Angin & Puting Beliung — Jenis & Lokasi", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            ui.label("Preset Cuaca Ekstrem:");
            let prev_preset = cfg.preset;
            egui::ComboBox::from_id_salt(("wind_preset", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.preset.label())
                .show_ui(ui, |ui| {
                    for &p in WindPreset::ALL {
                        ui.selectable_value(&mut cfg.preset, p, p.label());
                    }
                });
            if cfg.preset != prev_preset {
                let keep_lng = cfg.lng;
                let keep_lat = cfg.lat;
                let keep_cov = cfg.coverage;
                let keep_mot = cfg.tornado_motion;
                let keep_prev = cfg.always_preview_in_editor;
                cfg.apply_preset(cfg.preset);
                cfg.lng = keep_lng;
                cfg.lat = keep_lat;
                cfg.coverage = keep_cov;
                cfg.tornado_motion = keep_mot;
                cfg.always_preview_in_editor = keep_prev;
            }
            ui.add_space(4.0);

            ui.label("Mode Simulasi:");
            egui::ComboBox::from_id_salt(("wind_mode", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.mode.label())
                .show_ui(ui, |ui| {
                    for &m in WindSimMode::ALL {
                        ui.selectable_value(&mut cfg.mode, m, m.label());
                    }
                });

            ui.add_space(4.0);
            match cfg.mode {
                WindSimMode::StrongWind => {
                    ui.horizontal(|ui| {
                        ui.label("Cakupan:");
                        ui.selectable_value(&mut cfg.coverage, WindCoverage::Global, "Global");
                        ui.selectable_value(&mut cfg.coverage, WindCoverage::LocalArea, "Lokal");
                    });
                    if cfg.coverage == WindCoverage::LocalArea {
                        let relocating = state.tool_mode == ToolMode::PlaceWindZone
                            && state.relocating_wind_anim_id == Some(anim.id);
                        ui.horizontal(|ui| {
                            if ui
                                .button(if relocating {
                                    "Batal Pindah"
                                } else {
                                    "Pindah Lokasi di Peta"
                                })
                                .clicked()
                            {
                                if relocating {
                                    state.relocating_wind_anim_id = None;
                                    state.tool_mode = ToolMode::Select;
                                } else {
                                    state.relocating_wind_anim_id = Some(anim.id);
                                    state.tool_mode = ToolMode::PlaceWindZone;
                                    state.status_banner = Some(
                                        "Klik lokasi baru pusat angin lokal di peta (Esc batal)."
                                            .into(),
                                    );
                                }
                            }
                            if cfg.has_playable_setup(anim) && ui.button("Focus").clicked() {
                                let l = state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.0);
                                tcam.target_local = bevy::math::Vec2::new(l[0], l[2]);
                            }
                        });
                    }
                }
                WindSimMode::Tornado => {
                    ui.horizontal(|ui| {
                        ui.label("Gerakan:");
                        ui.selectable_value(
                            &mut cfg.tornado_motion,
                            TornadoMotion::Stationary,
                            "Stasioner",
                        );
                        ui.selectable_value(
                            &mut cfg.tornado_motion,
                            TornadoMotion::FollowPath,
                            "Ikut Jalur",
                        );
                    });
                    match cfg.tornado_motion {
                        TornadoMotion::Stationary => {
                            let relocating = state.tool_mode == ToolMode::PlaceWindZone
                                && state.relocating_wind_anim_id == Some(anim.id);
                            ui.horizontal(|ui| {
                                if ui
                                    .button(if relocating {
                                        "Batal Pindah"
                                    } else {
                                        "Pindah Titik di Peta"
                                    })
                                    .clicked()
                                {
                                    if relocating {
                                        state.relocating_wind_anim_id = None;
                                        state.tool_mode = ToolMode::Select;
                                    } else {
                                        state.relocating_wind_anim_id = Some(anim.id);
                                        state.tool_mode = ToolMode::PlaceWindZone;
                                        state.status_banner = Some(
                                            "Klik titik lokasi baru puting beliung di peta (Esc batal)."
                                                .into(),
                                        );
                                    }
                                }
                                if cfg.has_playable_setup(anim) && ui.button("Focus").clicked() {
                                    let l =
                                        state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.0);
                                    tcam.target_local = bevy::math::Vec2::new(l[0], l[2]);
                                }
                            });
                        }
                        TornadoMotion::FollowPath => {
                            let redrawing = state.tool_mode == ToolMode::DrawTornadoPath
                                && state.redrawing_tornado_path_anim_id == Some(anim.id);
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!("Jalur: {} titik", anim.geom.len()))
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(148, 163, 184)),
                                );
                                if ui
                                    .button(if redrawing {
                                        "Batal Gambar"
                                    } else {
                                        "Gambar Ulang Jalur"
                                    })
                                    .clicked()
                                {
                                    if redrawing {
                                        state.draft_points_lnglat.clear();
                                        state.redrawing_tornado_path_anim_id = None;
                                        state.tool_mode = ToolMode::Select;
                                    } else {
                                        state.draft_points_lnglat.clear();
                                        state.redrawing_tornado_path_anim_id = Some(anim.id);
                                        state.tool_mode = ToolMode::DrawTornadoPath;
                                        state.status_banner = Some(
                                            "Klik minimal 2 titik jalur lintasan puting beliung lalu tekan Enter (Esc batal)."
                                                .into(),
                                        );
                                    }
                                }
                                if let Some(first) = anim.geom.first()
                                    && ui.button("Focus").clicked()
                                {
                                    let l = state
                                        .geo_anchor
                                        .lng_lat_alt_to_local(first[0], first[1], 0.0);
                                    tcam.target_local = bevy::math::Vec2::new(l[0], l[2]);
                                }
                            });
                        }
                    }
                }
            }

            ui.add_space(4.0);
            ui.checkbox(
                &mut cfg.always_preview_in_editor,
                "Preview Visual di Editor",
            );
            ui.label(
                egui::RichText::new("Getaran kamera hanya aktif saat Play / Preview.")
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            );
        });
    });

    // Card 2: Speed, Dimensions & Duration
    inspector_card(ui, "Kecepatan, Dimensi & Durasi", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Kecepatan Angin:");
                numeric_spinner_w(
                    ui,
                    ("wind_kmh", anim.id),
                    &mut cfg.wind_speed_kmh,
                    92.0,
                    SpinnerConfig {
                        min: 20.0,
                        max: 450.0,
                        step: 5.0,
                        drag_speed: 1.0,
                        decimals: 0,
                        suffix: " km/j",
                        wrap_around: false,
                    },
                );
            });

            match cfg.mode {
                WindSimMode::StrongWind => {
                    ui.horizontal(|ui| {
                        ui.label("Arah Angin:");
                        numeric_spinner_w(
                            ui,
                            ("wind_dir", anim.id),
                            &mut cfg.wind_dir_deg,
                            84.0,
                            SpinnerConfig {
                                min: 0.0,
                                max: 359.0,
                                step: 5.0,
                                drag_speed: 1.0,
                                decimals: 0,
                                suffix: "°",
                                wrap_around: true,
                            },
                        );
                    });
                    if cfg.coverage == WindCoverage::LocalArea {
                        ui.horizontal(|ui| {
                            ui.label("Radius Area:");
                            numeric_spinner_w(
                                ui,
                                ("wind_area_r", anim.id),
                                &mut cfg.area_radius_m,
                                88.0,
                                SpinnerConfig {
                                    min: 15.0,
                                    max: 5000.0,
                                    step: 10.0,
                                    drag_speed: 2.0,
                                    decimals: 0,
                                    suffix: " m",
                                    wrap_around: false,
                                },
                            );
                        });
                    }
                }
                WindSimMode::Tornado => {
                    ui.horizontal(|ui| {
                        ui.label("Radius Dasar Corong:");
                        numeric_spinner_w(
                            ui,
                            ("wind_f_base", anim.id),
                            &mut cfg.funnel_base_radius_m,
                            84.0,
                            SpinnerConfig {
                                min: 3.0,
                                max: 120.0,
                                step: 1.0,
                                drag_speed: 0.3,
                                decimals: 1,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Radius Atas Corong:");
                        numeric_spinner_w(
                            ui,
                            ("wind_f_top", anim.id),
                            &mut cfg.funnel_top_radius_m,
                            84.0,
                            SpinnerConfig {
                                min: 10.0,
                                max: 320.0,
                                step: 2.0,
                                drag_speed: 0.5,
                                decimals: 0,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Tinggi Corong:");
                        numeric_spinner_w(
                            ui,
                            ("wind_f_h", anim.id),
                            &mut cfg.funnel_height_m,
                            84.0,
                            SpinnerConfig {
                                min: 25.0,
                                max: 450.0,
                                step: 5.0,
                                drag_speed: 1.0,
                                decimals: 0,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Radius Zona Dampak:");
                        numeric_spinner_w(
                            ui,
                            ("wind_swath_r", anim.id),
                            &mut cfg.area_radius_m,
                            84.0,
                            SpinnerConfig {
                                min: 15.0,
                                max: 2000.0,
                                step: 5.0,
                                drag_speed: 1.0,
                                decimals: 0,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                    });
                    if cfg.tornado_motion == TornadoMotion::FollowPath {
                        ui.horizontal(|ui| {
                            ui.label("Kecepatan Jalan:");
                            numeric_spinner_w(
                                ui,
                                ("wind_move_spd", anim.id),
                                &mut cfg.move_speed_mps,
                                84.0,
                                SpinnerConfig {
                                    min: 1.0,
                                    max: 60.0,
                                    step: 1.0,
                                    drag_speed: 0.25,
                                    decimals: 1,
                                    suffix: " m/s",
                                    wrap_around: false,
                                },
                            );
                        });
                        ui.checkbox(&mut cfg.loop_path, "Ulangi Jalur Terus-Menerus (Loop)");
                    }
                }
            }

            ui.separator();
            ui.checkbox(&mut cfg.continuous, "Aktif Berkelanjutan (sampai Stop)");
            if !cfg.continuous {
                ui.horizontal(|ui| {
                    ui.label("Durasi:");
                    numeric_spinner_w(
                        ui,
                        ("wind_dur", anim.id),
                        &mut cfg.duration_sec,
                        86.0,
                        SpinnerConfig {
                            min: 1.0,
                            max: 3600.0,
                            step: 5.0,
                            drag_speed: 0.5,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("wind_delay", anim.id),
                    &mut cfg.delay_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 3600.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
        });
    });

    // Card 3: Vortex Visuals, Debris & Atmosphere
    inspector_card(ui, "Visual Pusaran, Puing & Atmosfer", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Kepadatan Angin:");
                ui.add(egui::Slider::new(&mut cfg.intensity, 0.2..=2.0).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Turbulensi (Gust):");
                ui.add(egui::Slider::new(&mut cfg.gust_turbulence, 0.0..=1.0).fixed_decimals(2));
            });
            ui.checkbox(&mut cfg.debris_enabled, "Puing, Daun & Debu Terbang");
            if cfg.debris_enabled {
                ui.horizontal(|ui| {
                    ui.label("Kepadatan Puing:");
                    ui.add(egui::Slider::new(&mut cfg.debris_density, 0.1..=2.0).fixed_decimals(2));
                });
            }
            if cfg.mode == WindSimMode::Tornado {
                ui.checkbox(
                    &mut cfg.wall_cloud_enabled,
                    "Awan Badai Gelap di Puncak (Wall Cloud)",
                );
            }
            ui.checkbox(&mut cfg.lightning_enabled, "Petir Badai");
            ui.horizontal(|ui| {
                ui.label("Redupkan Langit:");
                ui.add(egui::Slider::new(&mut cfg.overcast_strength, 0.0..=1.0).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Warna Corong / Debu:");
                let mut rgb = parse_hex_color32(&cfg.color_hex, [148, 163, 184]);
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    cfg.color_hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                }
            });
        });
    });

    // Card 4: Camera Shake & Tactical Swath / HUD
    inspector_card(ui, "Efek Kamera & Zona Dampak (Taktis)", false, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.checkbox(&mut cfg.camera_shake_enabled, "Guncangan Angin pada Kamera");
            if cfg.camera_shake_enabled {
                ui.horizontal(|ui| {
                    ui.label("Kekuatan Getar:");
                    ui.add(
                        egui::Slider::new(&mut cfg.camera_shake_multiplier, 0.0..=2.5)
                            .suffix("x")
                            .fixed_decimals(2),
                    );
                });
                if !(cfg.mode == WindSimMode::StrongWind && cfg.coverage == WindCoverage::Global) {
                    ui.checkbox(
                        &mut cfg.attenuate_shake_by_distance,
                        "Redam Getaran Jika Kamera Jauh",
                    );
                }
            }
            if !(cfg.mode == WindSimMode::StrongWind && cfg.coverage == WindCoverage::Global) {
                ui.checkbox(
                    &mut cfg.danger_zone_enabled,
                    "Tampilkan Koridor / Zona Dampak di Tanah",
                );
                if cfg.danger_zone_enabled {
                    ui.horizontal(|ui| {
                        ui.label("Opasitas Zona:");
                        ui.add(
                            egui::Slider::new(&mut cfg.danger_zone_opacity, 0.10..=0.90)
                                .fixed_decimals(2),
                        );
                    });
                }
            }
            ui.checkbox(
                &mut cfg.hud_alert_enabled,
                "Tampilkan Banner Cuaca Ekstrem (HUD) saat Play",
            );
        });
    });

    if cfg != original {
        write_wind_anim_config(anim, &cfg);
    }
}

fn draw_tsunami_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_tsunami_anim_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.environment_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(10, 32, 48))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(34, 211, 238)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(165, 243, 252)),
                );
            });
        ui.add_space(4.0);
    }

    let sweep_m = TsunamiAnimConfig::sweep_length_m(anim);
    let sweep_lbl = if sweep_m >= 1000.0 {
        format!("{:.2} km", sweep_m / 1000.0)
    } else {
        format!("{:.0} m", sweep_m)
    };

    // Card 1: Sweep Direction, Preset & Preview
    inspector_card(ui, "Tsunami — Arah Sapuan & Preset", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            ui.label("Preset Skala Tsunami:");
            let prev_preset = cfg.preset;
            egui::ComboBox::from_id_salt(("tsunami_preset", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.preset.label())
                .show_ui(ui, |ui| {
                    for &p in TsunamiPreset::ALL {
                        ui.selectable_value(&mut cfg.preset, p, p.label());
                    }
                });
            if cfg.preset != prev_preset {
                let keep_prev = cfg.always_preview_in_editor;
                let keep_objs = cfg.swept_objects.clone();
                cfg.apply_preset(cfg.preset);
                cfg.always_preview_in_editor = keep_prev;
                cfg.swept_objects = keep_objs;
            }
            ui.add_space(4.0);

            ui.label(
                egui::RichText::new(format!("Jarak sapuan (Laut -> Darat): {sweep_lbl}"))
                    .size(10.0)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            let redrawing = state.tool_mode == ToolMode::DrawTsunamiSweep
                && state.redrawing_tsunami_anim_id == Some(anim.id);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(if redrawing {
                        "Batal Gambar"
                    } else {
                        "Gambar Ulang (2 Titik)"
                    })
                    .clicked()
                {
                    if redrawing {
                        state.draft_points_lnglat.clear();
                        state.redrawing_tsunami_anim_id = None;
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.draft_points_lnglat.clear();
                        state.redrawing_tsunami_anim_id = Some(anim.id);
                        state.tool_mode = ToolMode::DrawTsunamiSweep;
                        state.status_banner = Some(
                            "Klik Titik #1 (Laut) lalu Klik Titik #2 (Daratan) untuk mengganti arah Tsunami (Esc batal)."
                                .into(),
                        );
                    }
                }
                if anim.geom.len() >= 2
                    && ui
                        .button("Balik Arah")
                        .on_hover_text("Tukar Titik #1 (Laut) dan Titik #2 (Daratan)")
                        .clicked()
                {
                    anim.geom.swap(0, 1);
                }
                if anim.geom.len() >= 2 && ui.button("Focus").clicked() {
                    let lng = (anim.geom[0][0] + anim.geom[1][0]) * 0.5;
                    let lat = (anim.geom[0][1] + anim.geom[1][1]) * 0.5;
                    let l = state.geo_anchor.lng_lat_alt_to_local(lng, lat, 0.0);
                    tcam.target_local = bevy::math::Vec2::new(l[0], l[2]);
                }
            });

            ui.add_space(3.0);
            ui.checkbox(
                &mut cfg.always_preview_in_editor,
                "Preview Gelombang di Editor",
            );
            ui.label(
                egui::RichText::new("Hanyutan objek 3D & getaran kamera aktif saat Play / Preview.")
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            );
        });
    });

    // Card 2: Wave Dimensions, Speed & Multi-Wave
    inspector_card(ui, "Dimensi Gelombang & Kecepatan", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Tinggi Gelombang:");
                numeric_spinner_w(
                    ui,
                    ("tsunami_h", anim.id),
                    &mut cfg.wave_height_m,
                    88.0,
                    SpinnerConfig {
                        min: 1.0,
                        max: 80.0,
                        step: 1.0,
                        drag_speed: 0.25,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Satuan Lebar:");
                ui.selectable_value(&mut cfg.width_unit, TsunamiWidthUnit::Meters, "Meter (m)");
                ui.selectable_value(
                    &mut cfg.width_unit,
                    TsunamiWidthUnit::Kilometers,
                    "Kilometer (km)",
                );
            });
            ui.horizontal(|ui| {
                ui.label("Lebar Gelombang:");
                match cfg.width_unit {
                    TsunamiWidthUnit::Meters => {
                        numeric_spinner_w(
                            ui,
                            ("tsunami_w_m", anim.id),
                            &mut cfg.wavefront_width_m,
                            96.0,
                            SpinnerConfig {
                                min: 15.0,
                                max: 1.0e9,
                                step: 25.0,
                                drag_speed: 4.0,
                                decimals: 0,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                    }
                    TsunamiWidthUnit::Kilometers => {
                        let mut km = cfg.wavefront_width_m / 1000.0;
                        let before = km;
                        numeric_spinner_w(
                            ui,
                            ("tsunami_w_km", anim.id),
                            &mut km,
                            96.0,
                            SpinnerConfig {
                                min: 0.02,
                                max: 1.0e6,
                                step: 0.25,
                                drag_speed: 0.05,
                                decimals: 2,
                                suffix: " km",
                                wrap_around: false,
                            },
                        );
                        if (km - before).abs() > 1e-9 {
                            cfg.wavefront_width_m = (km * 1000.0).max(15.0);
                        }
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label("Tinggi Genangan:");
                numeric_spinner_w(
                    ui,
                    ("tsunami_flood_d", anim.id),
                    &mut cfg.flood_depth_m,
                    88.0,
                    SpinnerConfig {
                        min: 0.3,
                        max: 45.0,
                        step: 0.5,
                        drag_speed: 0.15,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Kecepatan Rambat:");
                numeric_spinner_w(
                    ui,
                    ("tsunami_spd", anim.id),
                    &mut cfg.wave_speed_kmh,
                    90.0,
                    SpinnerConfig {
                        min: 8.0,
                        max: 250.0,
                        step: 5.0,
                        drag_speed: 1.0,
                        decimals: 0,
                        suffix: " km/j",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Jumlah Gelombang:");
                ui.add(egui::Slider::new(&mut cfg.wave_count, 1..=4));
            });
            if cfg.wave_count > 1 {
                ui.horizontal(|ui| {
                    ui.label("Jeda Gelombang:");
                    numeric_spinner_w(
                        ui,
                        ("tsunami_w_int", anim.id),
                        &mut cfg.wave_interval_sec,
                        86.0,
                        SpinnerConfig {
                            min: 3.0,
                            max: 120.0,
                            step: 1.0,
                            drag_speed: 0.25,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
        });
    });

    // Card 3: Phases & Water Behavior
    inspector_card(ui, "Fase Waktu & Perilaku Air", true, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("tsunami_delay", anim.id),
                    &mut cfg.delay_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 3600.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.checkbox(
                &mut cfg.drawback_enabled,
                "Fase Air Surut Awal (Drawback)",
            );
            if cfg.drawback_enabled {
                ui.horizontal(|ui| {
                    ui.label("Durasi Surut Awal:");
                    numeric_spinner_w(
                        ui,
                        ("tsunami_draw_s", anim.id),
                        &mut cfg.drawback_sec,
                        86.0,
                        SpinnerConfig {
                            min: 1.0,
                            max: 60.0,
                            step: 0.5,
                            drag_speed: 0.15,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.add_space(3.0);
            ui.label("Setelah Gelombang Mencapai Daratan:");
            egui::ComboBox::from_id_salt(("tsunami_end_beh", anim.id))
                .width(ui.available_width())
                .truncate()
                .selected_text(cfg.end_behavior.label())
                .show_ui(ui, |ui| {
                    ui.selectable_value(
                        &mut cfg.end_behavior,
                        TsunamiEndBehavior::HoldFlood,
                        TsunamiEndBehavior::HoldFlood.label(),
                    );
                    ui.selectable_value(
                        &mut cfg.end_behavior,
                        TsunamiEndBehavior::BackwashRecede,
                        TsunamiEndBehavior::BackwashRecede.label(),
                    );
                });
            ui.horizontal(|ui| {
                ui.label("Durasi Tahan:");
                numeric_spinner_w(
                    ui,
                    ("tsunami_hold", anim.id),
                    &mut cfg.hold_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 600.0,
                        step: 2.0,
                        drag_speed: 0.3,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            if cfg.end_behavior == TsunamiEndBehavior::BackwashRecede {
                ui.horizontal(|ui| {
                    ui.label("Durasi Surut Balik:");
                    numeric_spinner_w(
                        ui,
                        ("tsunami_rec", anim.id),
                        &mut cfg.recede_sec,
                        86.0,
                        SpinnerConfig {
                            min: 2.0,
                            max: 300.0,
                            step: 2.0,
                            drag_speed: 0.3,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.checkbox(&mut cfg.continuous, "Ulangi Siklus Terus-Menerus");
        });
    });

    // Card 4: Curated 3D Objects Swept by Tsunami Current (Map Pick + Per-Object Rotation Pose + Live Preview!)
    inspector_card(
        ui,
        &format!("Objek 3D Terkena Arus ({})", cfg.swept_objects.len()),
        true,
        |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
            ui.add_enabled_ui(editable, |ui| {
                ui.label(
                    egui::RichText::new(
                        "Hanya objek 3D yang dipilih di daftar ini (dan berada di dalam koridor) yang akan hanyut terbawa arus saat Play.",
                    )
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
                );
                ui.add_space(4.0);

                // Collect eligible 3D markers currently inside the tsunami corridor
                let in_corridor_available: Vec<(Uuid, String, TsunamiSweepPose)> = state
                    .markers
                    .iter()
                    .filter(|m| {
                        !cfg.swept_objects.iter().any(|o| o.marker_id == m.id)
                            && crate::scene::tsunami_fx::is_marker_inside_tsunami_corridor(
                                state, anim, &cfg, m,
                            )
                    })
                    .map(|m| {
                        (
                            m.id,
                            m.name.clone(),
                            crate::scene::tsunami_fx::default_pose_for_marker(m),
                        )
                    })
                    .collect();

                let picking_this = state.tool_mode == ToolMode::PickTsunamiObject
                    && state.picking_tsunami_objects_for_anim_id == Some(anim.id);

                ui.horizontal_wrapped(|ui| {
                    let pick_btn = egui::Button::new(
                        egui::RichText::new(if picking_this {
                            "Selesai Pilih"
                        } else {
                            "+ Pilih di Peta"
                        })
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::WHITE),
                    )
                    .fill(if picking_this {
                        egui::Color32::from_rgb(180, 83, 9)
                    } else {
                        egui::Color32::from_rgb(8, 145, 178)
                    });
                    if ui
                        .add(pick_btn)
                        .on_hover_text(
                            "Klik objek 3D di dalam koridor Tsunami pada peta untuk menambah/melepas",
                        )
                        .clicked()
                    {
                        if picking_this {
                            state.picking_tsunami_objects_for_anim_id = None;
                            state.tool_mode = ToolMode::Select;
                        } else {
                            state.picking_tsunami_objects_for_anim_id = Some(anim.id);
                            state.tool_mode = ToolMode::PickTsunamiObject;
                            state.status_banner = Some(
                                "Mode Pilih Objek Tsunami: Klik objek 3D di dalam koridor sapuan untuk tambah/lepas (Esc selesai)."
                                    .into(),
                            );
                        }
                    }

                    if !in_corridor_available.is_empty() {
                        let combo_w = (ui.available_width() - 4.0).clamp(90.0, 150.0);
                        egui::ComboBox::from_id_salt(("tsunami_add_obj", anim.id))
                            .width(combo_w)
                            .truncate()
                            .selected_text(format!("+ Tambah ({})", in_corridor_available.len()))
                            .show_ui(ui, |ui| {
                                for (mid, mname, def_pose) in &in_corridor_available {
                                    if ui.selectable_label(false, mname).clicked() {
                                        cfg.swept_objects
                                            .push(TsunamiSweptObject::new(*mid, *def_pose));
                                        state.tsunami_pose_preview = Some((anim.id, *mid));
                                    }
                                }
                            });
                    }
                });

                if !cfg.swept_objects.is_empty() {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label("Kekuatan Arus:");
                        ui.add(
                            egui::Slider::new(&mut cfg.sweep_strength, 0.2..=2.0)
                                .suffix("x")
                                .fixed_decimals(2),
                        );
                    });

                    if state
                        .tsunami_pose_preview
                        .is_some_and(|(aid, _)| aid == anim.id)
                    {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Preview gaya aktif di peta")
                                    .size(9.5)
                                    .color(egui::Color32::from_rgb(52, 211, 153)),
                            );
                            if ui.small_button("Matikan Preview").clicked() {
                                state.tsunami_pose_preview = None;
                            }
                        });
                    }

                    ui.add_space(4.0);
                    let mut remove_idx: Option<usize> = None;
                    let mut focus_lnglat: Option<(f64, f64)> = None;
                    let mut toggle_preview_mid: Option<Uuid> = None;
                    let mut activate_preview_mid: Option<Uuid> = None;

                    for idx in 0..cfg.swept_objects.len() {
                        let mid = cfg.swept_objects[idx].marker_id;
                        let marker_info = state.markers.iter().find(|m| m.id == mid).map(|m| {
                            (
                                m.name.clone(),
                                m.lng,
                                m.lat,
                                crate::scene::tsunami_fx::is_marker_inside_tsunami_corridor(
                                    state, anim, &cfg, m,
                                ),
                            )
                        });
                        let (mname, inside_corridor, lnglat_opt) = match marker_info {
                            Some((n, lng, lat, ins)) => (n, ins, Some((lng, lat))),
                            None => ("(Objek terhapus)".to_string(), false, None),
                        };
                        let is_previewing = state.tsunami_pose_preview == Some((anim.id, mid));

                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(16, 25, 38))
                            .stroke(egui::Stroke::new(
                                1.0,
                                if is_previewing {
                                    egui::Color32::from_rgb(16, 185, 129)
                                } else if inside_corridor {
                                    egui::Color32::from_rgb(38, 56, 80)
                                } else {
                                    egui::Color32::from_rgb(180, 83, 9)
                                },
                            ))
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::same(6))
                            .show(ui, |ui| {
                                ui.set_width((ui.available_width() - 2.0).max(120.0));
                                // Row 1: Name + status + Preview / Go / Remove
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&mname)
                                                .size(10.5)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        )
                                        .truncate(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui
                                                .small_button(
                                                    egui::RichText::new("x")
                                                        .color(egui::Color32::from_rgb(248, 113, 113)),
                                                )
                                                .on_hover_text("Hapus dari daftar sapuan")
                                                .clicked()
                                            {
                                                remove_idx = Some(idx);
                                            }
                                            if let Some(ll) = lnglat_opt
                                                && ui
                                                    .small_button("Go")
                                                    .on_hover_text("Fokus kamera ke objek ini")
                                                    .clicked()
                                            {
                                                focus_lnglat = Some(ll);
                                            }
                                            let prev_btn = egui::Button::new(
                                                egui::RichText::new(if is_previewing {
                                                    "Preview ✓"
                                                } else {
                                                    "Preview"
                                                })
                                                .size(9.5)
                                                .color(egui::Color32::WHITE),
                                            )
                                            .small()
                                            .fill(if is_previewing {
                                                egui::Color32::from_rgb(5, 150, 105)
                                            } else {
                                                egui::Color32::from_rgb(38, 52, 74)
                                            });
                                            if ui
                                                .add(prev_btn)
                                                .on_hover_text(
                                                    "Pratinjau langsung gaya rotasi objek ini di peta",
                                                )
                                                .clicked()
                                            {
                                                toggle_preview_mid = Some(mid);
                                                if !is_previewing
                                                    && let Some(ll) = lnglat_opt
                                                {
                                                    focus_lnglat = Some(ll);
                                                }
                                            }
                                        },
                                    );
                                });

                                if !inside_corridor {
                                    ui.label(
                                        egui::RichText::new(
                                            "Di luar koridor sapuan (tidak dianimasikan saat Play)",
                                        )
                                        .size(9.0)
                                        .color(egui::Color32::from_rgb(251, 191, 36)),
                                    );
                                }

                                ui.add_space(3.0);
                                let entry = &mut cfg.swept_objects[idx];
                                let prev_pose = entry.pose;
                                ui.horizontal(|ui| {
                                    ui.label(egui::RichText::new("Gaya:").size(10.0));
                                    let combo_w = (ui.available_width() - 4.0).max(90.0);
                                    egui::ComboBox::from_id_salt(("tsunami_pose", anim.id, mid))
                                        .width(combo_w)
                                        .truncate()
                                        .selected_text(entry.pose.label())
                                        .show_ui(ui, |ui| {
                                            for &p in TsunamiSweepPose::ALL {
                                                ui.selectable_value(&mut entry.pose, p, p.label());
                                            }
                                        });
                                });
                                if entry.pose != prev_pose {
                                    // Immediately activate live 3D pose preview when changing pose!
                                    activate_preview_mid = Some(mid);
                                }

                                if entry.pose == TsunamiSweepPose::Custom {
                                    ui.add_space(2.0);
                                    let mut custom_changed = false;
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Rot X:").size(9.5));
                                        custom_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut entry.custom_rot_x,
                                                    -180.0..=180.0,
                                                )
                                                .suffix("°")
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Rot Y:").size(9.5));
                                        custom_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut entry.custom_rot_y,
                                                    -180.0..=180.0,
                                                )
                                                .suffix("°")
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    });
                                    ui.horizontal(|ui| {
                                        ui.label(egui::RichText::new("Rot Z:").size(9.5));
                                        custom_changed |= ui
                                            .add(
                                                egui::Slider::new(
                                                    &mut entry.custom_rot_z,
                                                    -180.0..=180.0,
                                                )
                                                .suffix("°")
                                                .fixed_decimals(0),
                                            )
                                            .changed();
                                    });
                                    if custom_changed {
                                        activate_preview_mid = Some(mid);
                                    }
                                }
                            });
                        ui.add_space(3.0);
                    }

                    if let Some(ri) = remove_idx {
                        let removed_mid = cfg.swept_objects[ri].marker_id;
                        cfg.swept_objects.remove(ri);
                        if state.tsunami_pose_preview == Some((anim.id, removed_mid)) {
                            state.tsunami_pose_preview = None;
                        }
                    }
                    if let Some(mid) = toggle_preview_mid {
                        if state.tsunami_pose_preview == Some((anim.id, mid)) {
                            state.tsunami_pose_preview = None;
                        } else {
                            state.tsunami_pose_preview = Some((anim.id, mid));
                        }
                    } else if let Some(mid) = activate_preview_mid {
                        state.tsunami_pose_preview = Some((anim.id, mid));
                    }
                    if let Some((lng, lat)) = focus_lnglat {
                        let l = state.geo_anchor.lng_lat_alt_to_local(lng, lat, 0.0);
                        tcam.target_local = bevy::math::Vec2::new(l[0], l[2]);
                    }
                } else {
                    ui.add_space(3.0);
                    ui.label(
                        egui::RichText::new(
                            "Belum ada objek 3D dipilih — klik '+ Pilih di Peta' lalu klik objek di dalam koridor Tsunami.",
                        )
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                }
            });
        },
    );

    // Card 5: Visuals, Tactical Zone & HUD
    inspector_card(ui, "Visual Air, Zona Rendaman & HUD", false, |ui| {
        ui.spacing_mut().slider_width = (ui.available_width() * 0.42).clamp(64.0, 136.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Warna Laut:");
                let mut rgb = parse_hex_color32(&cfg.sea_color_hex, [11, 79, 108]);
                if ui.color_edit_button_srgb(&mut rgb).changed() {
                    cfg.sea_color_hex = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                }
                ui.add_space(6.0);
                ui.label("Keruh Darat:");
                let mut rgb2 = parse_hex_color32(&cfg.inland_color_hex, [61, 90, 88]);
                if ui.color_edit_button_srgb(&mut rgb2).changed() {
                    cfg.inland_color_hex = format!("#{:02x}{:02x}{:02x}", rgb2[0], rgb2[1], rgb2[2]);
                }
            });
            ui.horizontal(|ui| {
                ui.label("Opasitas Air:");
                ui.add(egui::Slider::new(&mut cfg.opacity, 0.35..=0.98).fixed_decimals(2));
            });
            ui.horizontal(|ui| {
                ui.label("Buih & Semburan:");
                ui.add(egui::Slider::new(&mut cfg.foam_intensity, 0.0..=1.8).fixed_decimals(2));
            });
            ui.checkbox(&mut cfg.debris_enabled, "Puing Terapung Terbawa Arus");
            ui.checkbox(&mut cfg.hazard_zone_enabled, "Tampilkan Zona Rendaman di Peta");
            if cfg.hazard_zone_enabled {
                ui.horizontal(|ui| {
                    ui.label("Opasitas Zona:");
                    ui.add(
                        egui::Slider::new(&mut cfg.hazard_zone_opacity, 0.10..=0.90)
                            .fixed_decimals(2),
                    );
                });
            }
            ui.checkbox(&mut cfg.camera_shake_enabled, "Getaran Kamera saat Menerjang");
            if cfg.camera_shake_enabled {
                ui.horizontal(|ui| {
                    ui.label("Kekuatan Getar:");
                    ui.add(
                        egui::Slider::new(&mut cfg.camera_shake_multiplier, 0.0..=2.5)
                            .suffix("x")
                            .fixed_decimals(2),
                    );
                });
            }
            ui.checkbox(
                &mut cfg.hud_alert_enabled,
                "Tampilkan Banner Peringatan Tsunami (HUD)",
            );
        });
    });

    if cfg != original {
        write_tsunami_anim_config(anim, &cfg);
    }
}

fn parse_hex_color32(hex: &str, fallback: [u8; 3]) -> [u8; 3] {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        )
    {
        return [r, g, b];
    }
    fallback
}

pub enum EnvPlayAction {
    Play,
    Pause,
    Resume,
    Stop,
    Focus,
    WaterSinkPlay(Uuid),
    WaterSinkReset(Uuid),
}

pub fn draw_play_card(
    ui: &mut egui::Ui,
    state: &AppState,
    playback: &PlaybackState,
    anim: &Anim,
    global_idx: usize,
    can_control: bool,
) -> Option<EnvPlayAction> {
    let is_water = is_water_anim(anim);
    let is_volcano = is_volcano_anim(anim);
    let is_quake = is_earthquake_anim(anim);
    let is_wind = is_wind_anim(anim);
    let is_tsunami = is_tsunami_anim(anim);
    let is_landslide = is_landslide_anim(anim);
    let track = playback.tracks.get(&anim.id);
    let status = track.map(|t| t.status).unwrap_or(AnimRunStatus::Stopped);
    let playable = twg_shared::route_formation::anim_is_playable(anim, &state.markers);

    let (tag_txt, tag_col) = if is_water {
        let cfg = parse_water_anim_config(anim);
        match cfg.kind {
            WaterSimKind::Ocean => ("[LAUT]", egui::Color32::from_rgb(56, 189, 248)),
            WaterSimKind::River => ("[SUNGAI]", egui::Color32::from_rgb(45, 212, 191)),
            WaterSimKind::Flood => ("[BANJIR]", egui::Color32::from_rgb(251, 191, 36)),
        }
    } else if is_volcano {
        let cfg = parse_volcano_anim_config(anim);
        match cfg.preset {
            VolcanoPreset::Waspada => ("[WASPADA]", egui::Color32::from_rgb(251, 191, 36)),
            VolcanoPreset::Explosive => ("[ERUPSI]", egui::Color32::from_rgb(251, 146, 60)),
            VolcanoPreset::Effusive => ("[LAVA]", egui::Color32::from_rgb(249, 115, 22)),
            VolcanoPreset::Catastrophic => ("[KATASTROFIK]", egui::Color32::from_rgb(248, 113, 113)),
        }
    } else if is_quake {
        let cfg = parse_earthquake_anim_config(anim);
        match cfg.preset {
            EarthquakePreset::Light => ("[GEMPA]", egui::Color32::from_rgb(250, 204, 21)),
            EarthquakePreset::Moderate => ("[GEMPA]", egui::Color32::from_rgb(251, 146, 60)),
            EarthquakePreset::Strong => ("[GEMPA KUAT]", egui::Color32::from_rgb(248, 113, 113)),
            EarthquakePreset::Megathrust => ("[MEGATHRUST]", egui::Color32::from_rgb(239, 68, 68)),
        }
    } else if is_wind {
        let cfg = parse_wind_anim_config(anim);
        match cfg.preset {
            WindPreset::Gale => ("[ANGIN]", egui::Color32::from_rgb(103, 232, 249)),
            WindPreset::Cyclone => ("[SIKLON]", egui::Color32::from_rgb(56, 189, 248)),
            WindPreset::Whirlwind => ("[PUTING BELIUNG]", egui::Color32::from_rgb(45, 212, 191)),
            WindPreset::MajorTornado => ("[TORNADO]", egui::Color32::from_rgb(251, 146, 60)),
        }
    } else if is_tsunami {
        let cfg = parse_tsunami_anim_config(anim);
        match cfg.preset {
            TsunamiPreset::Advisory => ("[TSUNAMI 3M]", egui::Color32::from_rgb(56, 189, 248)),
            TsunamiPreset::Moderate => ("[TSUNAMI]", egui::Color32::from_rgb(34, 211, 238)),
            TsunamiPreset::Major => ("[TSUNAMI BESAR]", egui::Color32::from_rgb(14, 165, 233)),
            TsunamiPreset::Megatsunami => ("[MEGATSUNAMI]", egui::Color32::from_rgb(59, 130, 246)),
        }
    } else if is_landslide {
        let cfg = parse_landslide_anim_config(anim);
        match cfg.preset {
            LandslidePreset::SoilSlide => ("[LONGSOR]", egui::Color32::from_rgb(251, 146, 60)),
            LandslidePreset::Rockfall => ("[LONGSOR BATU]", egui::Color32::from_rgb(245, 158, 11)),
            LandslidePreset::Mudflow => ("[LUMPUR]", egui::Color32::from_rgb(217, 119, 6)),
            LandslidePreset::MajorLandslide => {
                ("[LONGSOR BESAR]", egui::Color32::from_rgb(248, 113, 113))
            }
        }
    } else {
        let cfg = parse_rain_anim_config(anim);
        match cfg.preset {
            RainPreset::Storm => ("[BADAI]", egui::Color32::from_rgb(192, 132, 252)),
            _ => ("[HUJAN]", egui::Color32::from_rgb(129, 140, 248)),
        }
    };

    let (status_txt, status_bg, status_fg, card_stroke) = match status {
        AnimRunStatus::Stopped => (
            "SIAP",
            egui::Color32::from_rgb(30, 41, 59),
            egui::Color32::from_rgb(148, 163, 184),
            egui::Color32::from_rgb(44, 58, 82),
        ),
        AnimRunStatus::Playing => (
            "AKTIF",
            egui::Color32::from_rgb(12, 74, 110),
            egui::Color32::from_rgb(125, 211, 252),
            egui::Color32::from_rgb(14, 165, 233),
        ),
        AnimRunStatus::Paused => (
            "DIJEDA",
            egui::Color32::from_rgb(120, 53, 15),
            egui::Color32::from_rgb(253, 230, 138),
            egui::Color32::from_rgb(245, 158, 11),
        ),
        AnimRunStatus::Finished => (
            "SELESAI",
            egui::Color32::from_rgb(30, 58, 138),
            egui::Color32::from_rgb(191, 219, 254),
            egui::Color32::from_rgb(56, 189, 248),
        ),
    };

    let can_focus = if is_water {
        !anim.geom.is_empty()
    } else if is_volcano {
        parse_volcano_anim_config(anim).has_playable_setup(&state.markers)
    } else if is_quake {
        parse_earthquake_anim_config(anim).has_playable_setup(anim)
    } else if is_wind {
        let cfg = parse_wind_anim_config(anim);
        !(cfg.mode == WindSimMode::StrongWind && cfg.coverage == WindCoverage::Global)
            && cfg.has_playable_setup(anim)
    } else if is_tsunami {
        anim.geom.len() >= 2
    } else if is_landslide {
        anim.geom.len() >= 2
    } else {
        parse_rain_anim_config(anim).coverage == RainCoverage::LocalArea
            && !anim.geom.is_empty()
    };

    let mut action = None;
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(20, 29, 44))
        .stroke(egui::Stroke::new(1.2, card_stroke))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());

            // Row 1: #Order + [TAG] + Name + Status + Go
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("#{}", global_idx + 1))
                        .size(10.0)
                        .strong()
                        .color(egui::Color32::from_rgb(125, 211, 252)),
                );
                ui.label(
                    egui::RichText::new(tag_txt)
                        .size(9.5)
                        .strong()
                        .color(tag_col),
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
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            can_focus,
                            egui::Button::new(
                                egui::RichText::new("Go")
                                    .size(10.0)
                                    .color(egui::Color32::from_rgb(125, 211, 252)),
                            )
                            .small()
                            .frame(false),
                        )
                        .on_hover_text("Fokus kamera ke area animasi")
                        .clicked()
                    {
                        action = Some(EnvPlayAction::Focus);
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
                });
            });

            ui.add_space(3.0);

            ui.add(
                egui::Label::new(
                    egui::RichText::new(anim_summary(state, anim))
                        .size(11.0)
                        .color(egui::Color32::from_rgb(203, 213, 225)),
                )
                .truncate(),
            );

            let detail_line = if status != AnimRunStatus::Stopped
                && let Some(live) = state.environment_status.get(&anim.id)
            {
                live.clone()
            } else if is_water {
                let cfg = parse_water_anim_config(anim);
                if cfg.continuous {
                    "Mode: Aktif terus (sampai Stop)".to_string()
                } else {
                    format!("Mode: Durasi {:.0} dtk", cfg.duration_sec)
                }
            } else if is_volcano {
                let cfg = parse_volcano_anim_config(anim);
                if cfg.continuous {
                    "Mode: Erupsi terus (sampai Stop)".to_string()
                } else {
                    format!(
                        "Mode: Durasi {:.0} dtk (Siaga + Puncak + Mereda)",
                        cfg.finite_active_duration_sec()
                    )
                }
            } else if is_quake {
                let cfg = parse_earthquake_anim_config(anim);
                if cfg.continuous {
                    format!(
                        "Mode: Gempa terus (M {:.1}, Kedalaman {:.0} km)",
                        cfg.magnitude, cfg.depth_km
                    )
                } else if cfg.aftershock_enabled {
                    format!(
                        "Mode: {:.0} dtk + Susulan {:.0} dtk (Kedalaman {:.0} km)",
                        cfg.duration_sec, cfg.aftershock_duration_sec, cfg.depth_km
                    )
                } else {
                    format!(
                        "Mode: Durasi {:.0} dtk (Kedalaman {:.0} km)",
                        cfg.duration_sec, cfg.depth_km
                    )
                }
            } else if is_wind {
                let cfg = parse_wind_anim_config(anim);
                if cfg.continuous {
                    format!("Mode: Aktif terus ({:.0} km/jam)", cfg.wind_speed_kmh)
                } else {
                    format!(
                        "Mode: Durasi {:.0} dtk ({:.0} km/jam)",
                        cfg.duration_sec, cfg.wind_speed_kmh
                    )
                }
            } else if is_tsunami {
                let cfg = parse_tsunami_anim_config(anim);
                let sweep_len = TsunamiAnimConfig::sweep_length_m(anim);
                let dur = cfg.finite_cycle_duration_sec(sweep_len);
                let sweep_note = if !cfg.swept_objects.is_empty() {
                    format!("  •  {} objek hanyut", cfg.swept_objects.len())
                } else {
                    String::new()
                };
                format!(
                    "Mode: {} ({:.0} dtk){sweep_note}",
                    cfg.end_behavior.label(),
                    dur
                )
            } else if is_landslide {
                let cfg = parse_landslide_anim_config(anim);
                let path_len = LandslideAnimConfig::path_length_m(anim);
                let dur = cfg.finite_cycle_duration_sec(path_len);
                let obj_note = if !cfg.affected_objects.is_empty() {
                    format!("  •  {} objek terdampak", cfg.affected_objects.len())
                } else {
                    String::new()
                };
                format!(
                    "Mode: {} ({:.0} dtk){obj_note}",
                    cfg.end_behavior.label(),
                    dur
                )
            } else {
                let cfg = parse_rain_anim_config(anim);
                if cfg.continuous {
                    "Mode: Hujan terus (sampai Stop)".to_string()
                } else {
                    format!("Mode: Durasi {:.0} dtk", cfg.duration_sec)
                }
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(detail_line)
                        .size(10.0)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                )
                .truncate(),
            );

            let progress = if status == AnimRunStatus::Finished {
                1.0
            } else if let Some(tr) = track {
                if tr.total_length_m > 0.0 {
                    (tr.distance_m / tr.total_length_m).clamp(0.0, 1.0) as f32
                } else if status == AnimRunStatus::Playing {
                    1.0
                } else {
                    0.0
                }
            } else {
                0.0
            };
            ui.add_space(4.0);
            super::play_panel::draw_card_progress_bar(ui, status, progress);
            ui.add_space(6.0);

            // Per-object Sink Play/Reset controls inside Water card
            if is_water {
                let wcfg = parse_water_anim_config(anim);
                let sink_items: Vec<&WaterTrackedObject> = wcfg
                    .water_objects
                    .iter()
                    .filter(|o| o.behavior == WaterObjectBehavior::Sink)
                    .collect();
                if !sink_items.is_empty() {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(13, 21, 34))
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(88, 28, 48)))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(6, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(
                                egui::RichText::new("Kontrol Tenggelamkan Objek:")
                                    .size(9.5)
                                    .strong()
                                    .color(egui::Color32::from_rgb(253, 164, 175)),
                            );
                            ui.add_space(2.0);
                            for sitem in sink_items {
                                let mname = state
                                    .markers
                                    .iter()
                                    .find(|m| m.id == sitem.marker_id)
                                    .map(|m| m.name.as_str())
                                    .unwrap_or("Objek 3D");
                                let run = playback.water_sink_runs.get(&(anim.id, sitem.marker_id));
                                let rstate =
                                    run.map(|r| r.state).unwrap_or(WaterSinkRunState::Idle);
                                ui.horizontal(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(mname)
                                                .size(10.5)
                                                .color(egui::Color32::from_rgb(226, 232, 240)),
                                        )
                                        .truncate(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| match rstate {
                                            WaterSinkRunState::Idle => {
                                                let btn = egui::Button::new(
                                                    egui::RichText::new("▶ Tenggelamkan")
                                                        .size(10.0)
                                                        .strong()
                                                        .color(egui::Color32::WHITE),
                                                )
                                                .fill(egui::Color32::from_rgb(190, 18, 60));
                                                if ui
                                                    .add_enabled(can_control, btn)
                                                    .on_hover_text(
                                                        "Tenggelamkan objek ini perlahan lalu sembunyikan otomatis",
                                                    )
                                                    .clicked()
                                                {
                                                    action = Some(EnvPlayAction::WaterSinkPlay(
                                                        sitem.marker_id,
                                                    ));
                                                }
                                            }
                                            WaterSinkRunState::Sinking => {
                                                let el = run.map(|r| r.elapsed_sec).unwrap_or(0.0);
                                                let pct = ((el / sitem.sink_duration_sec.max(0.5))
                                                    .clamp(0.0, 1.0)
                                                    * 100.0)
                                                    .round()
                                                    as u32;
                                                if ui
                                                    .add_enabled(
                                                        can_control,
                                                        egui::Button::new(
                                                            egui::RichText::new("↺")
                                                                .size(10.0)
                                                                .color(egui::Color32::WHITE),
                                                        )
                                                        .small()
                                                        .fill(egui::Color32::from_rgb(51, 65, 85)),
                                                    )
                                                    .on_hover_text("Batalkan & munculkan kembali")
                                                    .clicked()
                                                {
                                                    action = Some(EnvPlayAction::WaterSinkReset(
                                                        sitem.marker_id,
                                                    ));
                                                }
                                                ui.label(
                                                    egui::RichText::new(format!("Tenggelam {pct}%"))
                                                        .size(9.5)
                                                        .strong()
                                                        .color(egui::Color32::from_rgb(
                                                            251, 191, 36,
                                                        )),
                                                );
                                            }
                                            WaterSinkRunState::Sunk => {
                                                if ui
                                                    .add_enabled(
                                                        can_control,
                                                        egui::Button::new(
                                                            egui::RichText::new("↺ Reset")
                                                                .size(9.5)
                                                                .color(egui::Color32::WHITE),
                                                        )
                                                        .small()
                                                        .fill(egui::Color32::from_rgb(51, 65, 85)),
                                                    )
                                                    .on_hover_text(
                                                        "Munculkan kembali objek di permukaan air",
                                                    )
                                                    .clicked()
                                                {
                                                    action = Some(EnvPlayAction::WaterSinkReset(
                                                        sitem.marker_id,
                                                    ));
                                                }
                                                ui.label(
                                                    egui::RichText::new("Tenggelam ✓")
                                                        .size(9.5)
                                                        .strong()
                                                        .color(egui::Color32::from_rgb(
                                                            248, 113, 113,
                                                        )),
                                                );
                                            }
                                        },
                                    );
                                });
                            }
                        });
                    ui.add_space(6.0);
                }
            }

            match status {
                AnimRunStatus::Stopped => {
                    let play_btn = egui::Button::new(
                        egui::RichText::new("Play")
                            .size(12.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(if can_control && playable {
                        egui::Color32::from_rgb(5, 150, 105)
                    } else {
                        egui::Color32::from_rgb(30, 41, 59)
                    })
                    .min_size(egui::vec2(ui.available_width(), 28.0));
                    if ui.add_enabled(can_control && playable, play_btn).clicked() {
                        action = Some(EnvPlayAction::Play);
                    }
                }
                AnimRunStatus::Playing => {
                    ui.columns(2, |cols| {
                        let pause_btn = egui::Button::new(
                            egui::RichText::new("Pause")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(180, 83, 9))
                        .min_size(egui::vec2(cols[0].available_width(), 28.0));
                        if cols[0].add_enabled(can_control, pause_btn).clicked() {
                            action = Some(EnvPlayAction::Pause);
                        }

                        let stop_btn = egui::Button::new(
                            egui::RichText::new("Stop")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(185, 28, 28))
                        .min_size(egui::vec2(cols[1].available_width(), 28.0));
                        if cols[1].add_enabled(can_control, stop_btn).clicked() {
                            action = Some(EnvPlayAction::Stop);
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
                        if cols[0].add_enabled(can_control, resume_btn).clicked() {
                            action = Some(EnvPlayAction::Resume);
                        }

                        let stop_btn = egui::Button::new(
                            egui::RichText::new("Stop")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(185, 28, 28))
                        .min_size(egui::vec2(cols[1].available_width(), 28.0));
                        if cols[1].add_enabled(can_control, stop_btn).clicked() {
                            action = Some(EnvPlayAction::Stop);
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
                        if cols[0].add_enabled(can_control && playable, replay_btn).clicked() {
                            action = Some(EnvPlayAction::Play);
                        }

                        let stop_btn = egui::Button::new(
                            egui::RichText::new("Stop")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(185, 28, 28))
                        .min_size(egui::vec2(cols[1].available_width(), 28.0));
                        if cols[1].add_enabled(can_control, stop_btn).clicked() {
                            action = Some(EnvPlayAction::Stop);
                        }
                    });
                }
            }
        });
    ui.add_space(6.0);
    action
}
