use bevy_egui::egui;
use twg_shared::{
    api::CreateAnimRequest,
    camera_anim::{
        ANIM_TYPE_CAMERA_CINEMATIC, ANIM_TYPE_CAMERA_FOLLOW, ANIM_TYPE_CAMERA_STATIC,
        CameraBearingTurnMode, CameraCinematicConfig, CameraCinematicKeyframe,
        CameraCinematicLoopMode, CameraCinematicOrientationMode, CameraCinematicPathCurve,
        CameraEasing, CameraFollowConfig, CameraFollowPreset, CameraFollowStopMode,
        CameraStaticConfig, CameraStaticHoldMode, is_camera_anim, is_camera_cinematic_anim,
        is_camera_follow_anim, is_camera_static_anim, parse_camera_cinematic_config,
        parse_camera_follow_config, parse_camera_static_config, write_camera_cinematic_config,
        write_camera_follow_config, write_camera_static_config,
    },
    models::Anim,
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    net::client::{ApiClientBridge, ApiCommand},
    scene::{
        camera_anim::{
            capture_camera_into_cinematic_keyframe, capture_camera_into_static,
            jump_camera_to_cinematic_keyframe, jump_camera_to_follow_preview,
            jump_camera_to_static, marker_has_route_anim, preview_camera_cinematic_at,
        },
        markers::current_auth,
    },
    state::{AnimRunStatus, AppState, PlaybackState, SelectedEntity, ToolMode},
    ui::{
        right_panel::inspector_card,
        spinner::{SpinnerConfig, numeric_spinner_w},
    },
};

pub fn anim_summary(state: &AppState, anim: &Anim) -> String {
    if is_camera_static_anim(anim) {
        let cfg = parse_camera_static_config(anim);
        let orbit = if cfg.orbit_enabled {
            format!(" · Orbit {:.0}°/dtk", cfg.orbit_speed_deg_per_sec)
        } else {
            String::new()
        };
        format!(
            "Fly {:.1} dtk · Jarak {:.0}m · Pitch {:.0}°{orbit}",
            cfg.fly_duration_sec, cfg.distance_m, cfg.pitch_deg
        )
    } else if is_camera_follow_anim(anim) {
        let cfg = parse_camera_follow_config(anim);
        let target = cfg
            .target_marker_id
            .and_then(|id| state.markers.iter().find(|m| m.id == id))
            .map(|m| m.name.as_str())
            .unwrap_or("Belum pilih objek");
        format!(
            "{} · {} · {:.0}m",
            target,
            cfg.preset.short_label(),
            cfg.distance_m
        )
    } else if is_camera_cinematic_anim(anim) {
        let cfg = parse_camera_cinematic_config(anim);
        let n = cfg.keyframes.len();
        let dur = cfg.cycle_duration_sec();
        let spin = if cfg.auto_bearing_spin_deg_per_sec.abs() > 0.1 {
            format!(" · Putar {:.0}°/dtk", cfg.auto_bearing_spin_deg_per_sec)
        } else {
            String::new()
        };
        format!(
            "{n} titik · {:.1} dtk · {} · {}{spin}",
            dur,
            cfg.orientation_mode.short_label(),
            cfg.loop_mode.short_label(),
        )
    } else {
        String::new()
    }
}

pub fn draw_create(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &TacticalCamera,
    api: &ApiClientBridge,
    editable: bool,
) {
    // Card 1: Static Camera (Capture current view)
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(16, 26, 42))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(14, 165, 233)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Static Camera (Fly-To / Orbit)")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(125, 211, 252)),
            );
            ui.label(
                egui::RichText::new(
                    "Arahkan kamera peta ke sudut yang diinginkan lalu klik tombol di bawah — posisi, zoom, pitch & bearing otomatis tertangkap.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_camera_static_name)
                        .desired_width(ui.available_width()),
                );
            });
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new(format!(
                    "Kamera saat ini: Jarak {:.0}m · Pitch {:.0}° · Bearing {:.0}°",
                    tcam.smooth_distance, tcam.smooth_pitch, tcam.smooth_bearing
                ))
                .size(9.5)
                .color(egui::Color32::from_rgb(186, 230, 253)),
            );
            ui.add_space(5.0);
            if ui
                .add_enabled(
                    editable,
                    egui::Button::new(
                        egui::RichText::new("+ Tangkap & Buat Static Camera")
                            .size(11.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(2, 132, 199))
                    .min_size(egui::vec2(ui.available_width(), 24.0)),
                )
                .clicked()
            {
                create_static_camera_anim(state, tcam, api);
            }
        });

    ui.add_space(6.0);

    // Card 2: Camera Follow (Follow 3D Marker / Route Vehicle)
    let is_picking = state.tool_mode == ToolMode::PickCameraFollowMarker
        && state.picking_camera_follow_for_anim_id.is_none();
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(20, 24, 44))
        .stroke(egui::Stroke::new(
            1.0,
            if is_picking {
                egui::Color32::from_rgb(250, 204, 21)
            } else {
                egui::Color32::from_rgb(16, 185, 129)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Camera Follow (Ikuti Objek 3D)")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(110, 231, 183)),
            );
            ui.label(
                egui::RichText::new(
                    "Ikuti pergerakan 1 Marker / Objek 3D (terutama yang memiliki rute) dari belakang, depan, samping kanan/kiri, atau atas.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_camera_follow_name)
                        .desired_width(ui.available_width()),
                );
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Preset Sudut Awal:")
                    .size(10.0)
                    .color(egui::Color32::from_rgb(203, 213, 225)),
            );
            ui.horizontal_wrapped(|ui| {
                for &p in &[
                    CameraFollowPreset::Rear,
                    CameraFollowPreset::Front,
                    CameraFollowPreset::Right,
                    CameraFollowPreset::Left,
                    CameraFollowPreset::TopDown,
                ] {
                    ui.selectable_value(&mut state.new_camera_follow_preset, p, p.short_label());
                }
            });
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                let pick_btn = egui::Button::new(
                    egui::RichText::new(if is_picking {
                        "Klik Objek di Peta... (Batal)"
                    } else {
                        "+ Pilih Objek di Peta"
                    })
                    .size(10.5)
                    .strong()
                    .color(egui::Color32::WHITE),
                )
                .fill(if is_picking {
                    egui::Color32::from_rgb(180, 83, 9)
                } else {
                    egui::Color32::from_rgb(5, 150, 105)
                });
                if ui.add_enabled(editable, pick_btn).clicked() {
                    if is_picking {
                        state.tool_mode = ToolMode::Select;
                    } else {
                        state.picking_camera_follow_for_anim_id = None;
                        state.tool_mode = ToolMode::PickCameraFollowMarker;
                        state.status_banner = Some(
                            "Mode Camera Follow: Klik 1 Objek / Marker 3D di peta yang ingin diikuti (Esc batal).".into(),
                        );
                    }
                }
                if ui
                    .add_enabled(editable, egui::Button::new("Buat Kosong").small())
                    .on_hover_text("Buat dulu lalu pilih target Marker dari dropdown Inspector")
                    .clicked()
                {
                    create_follow_camera_anim(state, api, None);
                }
            });
        });

    ui.add_space(6.0);

    // Card 3: Camera Cinematic (Multi-Keyframe Spline, Route Flythrough, Bearing & Pitch Rotation)
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(28, 18, 48))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(139, 92, 246)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                egui::RichText::new("Camera Cinematic (Rute, Bearing & Pitch)")
                    .size(11.5)
                    .strong()
                    .color(egui::Color32::from_rgb(196, 181, 253)),
            );
            ui.label(
                egui::RichText::new(
                    "Terbang otomatis menyusuri rangkaian titik/rute dengan kurva halus, rotasi bearing, perubahan pitch & zoom, serta opsi Loop / Ping-Pong.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Nama:").size(10.5));
                ui.add_enabled(
                    editable,
                    egui::TextEdit::singleline(&mut state.new_camera_cinematic_name)
                        .desired_width(ui.available_width()),
                );
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Mode Arah:")
                    .size(10.0)
                    .color(egui::Color32::from_rgb(203, 213, 225)),
            );
            ui.horizontal_wrapped(|ui| {
                for &m in CameraCinematicOrientationMode::ALL {
                    ui.selectable_value(
                        &mut state.new_camera_cinematic_orientation,
                        m,
                        m.short_label(),
                    );
                }
            });
            ui.add_space(3.0);
            ui.label(
                egui::RichText::new("Mode Putar:")
                    .size(10.0)
                    .color(egui::Color32::from_rgb(203, 213, 225)),
            );
            ui.horizontal_wrapped(|ui| {
                for &lm in CameraCinematicLoopMode::ALL {
                    ui.selectable_value(&mut state.new_camera_cinematic_loop, lm, lm.short_label());
                }
            });
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        editable,
                        egui::Button::new(
                            egui::RichText::new("+ Buat & Tangkap Titik 1")
                                .size(10.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(124, 58, 237)),
                    )
                    .on_hover_text(
                        "Buat Camera Cinematic dengan sudut kamera saat ini sebagai Titik #1, lalu tambah titik berikutnya di Inspector",
                    )
                    .clicked()
                {
                    create_cinematic_camera_anim(state, tcam, api, false);
                }
                if ui
                    .add_enabled(editable, egui::Button::new("Klik Peta").small())
                    .on_hover_text("Buat lalu langsung klik titik-titik jalur kamera di peta 3D")
                    .clicked()
                {
                    create_cinematic_camera_anim(state, tcam, api, true);
                }
            });
        });
}

fn create_static_camera_anim(state: &mut AppState, tcam: &TacticalCamera, api: &ApiClientBridge) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cam_cnt = state
        .anims
        .iter()
        .filter(|a| is_camera_static_anim(a))
        .count()
        + 1;
    let name = if state.new_camera_static_name.trim().is_empty() {
        format!("Static Camera {cam_cnt}")
    } else {
        state.new_camera_static_name.trim().to_string()
    };
    let mut cfg = CameraStaticConfig::default();
    capture_camera_into_static(state, tcam, &mut cfg);
    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: None,
        name: name.clone(),
        anim_type: ANIM_TYPE_CAMERA_STATIC.to_string(),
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
    write_camera_static_config(&mut anim, &cfg);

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
            "Static Camera '{name}' dibuat dari posisi kamera saat ini."
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: None,
                name,
                anim_type: ANIM_TYPE_CAMERA_STATIC.to_string(),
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
    state.new_camera_static_name = format!("Static Camera {}", cam_cnt + 1);
}

pub fn create_follow_camera_anim(
    state: &mut AppState,
    api: &ApiClientBridge,
    target_marker_id: Option<Uuid>,
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cam_cnt = state
        .anims
        .iter()
        .filter(|a| is_camera_follow_anim(a))
        .count()
        + 1;
    let name = if state.new_camera_follow_name.trim().is_empty() {
        format!("Camera Follow {cam_cnt}")
    } else {
        state.new_camera_follow_name.trim().to_string()
    };
    let mut cfg = CameraFollowConfig {
        target_marker_id,
        ..Default::default()
    };
    cfg.apply_preset(state.new_camera_follow_preset);
    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: target_marker_id,
        name: name.clone(),
        anim_type: ANIM_TYPE_CAMERA_FOLLOW.to_string(),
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
    write_camera_follow_config(&mut anim, &cfg);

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
            "Camera Follow '{name}' dibuat — atur sudut & kehalusan di Inspector!"
        ));
    } else if let Some(auth) = current_auth(state) {
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: target_marker_id,
                name,
                anim_type: ANIM_TYPE_CAMERA_FOLLOW.to_string(),
                sort_order,
                speed: 1.0,
                duration_sec: anim.duration_sec,
                replay: false,
                autoplay: false,
                geom: vec![],
                data: anim.data,
                allowed_user_ids: Vec::new(),
            },
        });
    }
    state.new_camera_follow_name = format!("Camera Follow {}", cam_cnt + 1);
}

fn create_cinematic_camera_anim(
    state: &mut AppState,
    tcam: &TacticalCamera,
    api: &ApiClientBridge,
    enter_map_click_mode: bool,
) {
    let Some(sk) = state.active_skenario.clone() else {
        return;
    };
    let cam_cnt = state
        .anims
        .iter()
        .filter(|a| is_camera_cinematic_anim(a))
        .count()
        + 1;
    let name = if state.new_camera_cinematic_name.trim().is_empty() {
        format!("Camera Cinematic {cam_cnt}")
    } else {
        state.new_camera_cinematic_name.trim().to_string()
    };
    let mut cfg = CameraCinematicConfig {
        orientation_mode: state.new_camera_cinematic_orientation,
        loop_mode: state.new_camera_cinematic_loop,
        ..Default::default()
    };
    if !enter_map_click_mode {
        cfg.keyframes
            .push(capture_camera_into_cinematic_keyframe(state, tcam));
    }
    let sort_order = (state.anims.len() + 1) as i32;
    let now = chrono::Utc::now();
    let mut anim = Anim {
        id: Uuid::new_v4(),
        operasi_id: sk.operasi_id,
        skenario_id: sk.id,
        marker_id: None,
        name: name.clone(),
        anim_type: ANIM_TYPE_CAMERA_CINEMATIC.to_string(),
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
    write_camera_cinematic_config(&mut anim, &cfg);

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
        if enter_map_click_mode {
            state.cinematic_add_point_for_anim_id = Some(aid);
            state.tool_mode = ToolMode::AddCameraCinematicPoint;
            state.status_banner = Some(format!(
                "Camera Cinematic '{name}' dibuat — Klik titik-titik jalur di peta 3D (Esc selesai)."
            ));
        } else {
            state.status_banner = Some(format!(
                "Camera Cinematic '{name}' dibuat dengan Titik #1 — Geser kamera lalu klik '+ Tangkap Titik' di Inspector."
            ));
        }
    } else if let Some(auth) = current_auth(state) {
        state.cinematic_add_point_on_next_create = enter_map_click_mode;
        api.send(ApiCommand::CreateAnim {
            auth,
            req: CreateAnimRequest {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: None,
                name,
                anim_type: ANIM_TYPE_CAMERA_CINEMATIC.to_string(),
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
    state.new_camera_cinematic_name = format!("Camera Cinematic {}", cam_cnt + 1);
}

pub fn draw_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    if is_camera_static_anim(anim) {
        draw_static_inspector(ui, state, tcam, anim, editable);
    } else if is_camera_follow_anim(anim) {
        draw_follow_inspector(ui, state, tcam, anim, editable);
    } else if is_camera_cinematic_anim(anim) {
        draw_cinematic_inspector(ui, state, tcam, anim, editable);
    }
}

fn draw_static_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_camera_static_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.camera_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(14, 34, 52))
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

    // Card 1: Identity & Target Camera Pose
    inspector_card(ui, "Static Camera — Posisi & Sudut", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);
        });

        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    editable,
                    egui::Button::new(
                        egui::RichText::new("Tangkap Kamera Saat Ini")
                            .size(10.5)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(2, 132, 199)),
                )
                .on_hover_text("Simpan posisi, zoom, pitch & bearing kamera peta saat ini")
                .clicked()
            {
                capture_camera_into_static(state, tcam, &mut cfg);
                state.status_banner = Some("Posisi Static Camera diperbarui dari tampilan saat ini.".into());
            }
            if ui
                .button(egui::RichText::new("Lihat Sudut Ini").size(10.5))
                .on_hover_text("Lompat instan ke sudut kamera yang tersimpan")
                .clicked()
            {
                jump_camera_to_static(state, tcam, &cfg);
            }
        });

        ui.add_space(6.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Zoom (Jarak):");
                numeric_spinner_w(
                    ui,
                    ("cam_st_dist", anim.id),
                    &mut cfg.distance_m,
                    96.0,
                    SpinnerConfig {
                        min: 3.0,
                        max: 80_000.0,
                        step: 10.0,
                        drag_speed: 2.0,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Pitch (Kemiringan):");
                numeric_spinner_w(
                    ui,
                    ("cam_st_pitch", anim.id),
                    &mut cfg.pitch_deg,
                    86.0,
                    SpinnerConfig {
                        min: 5.0,
                        max: 82.0,
                        step: 1.0,
                        drag_speed: 0.3,
                        decimals: 1,
                        suffix: "°",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Bearing (Arah):");
                numeric_spinner_w(
                    ui,
                    ("cam_st_bearing", anim.id),
                    &mut cfg.bearing_deg,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 360.0,
                        step: 5.0,
                        drag_speed: 0.6,
                        decimals: 1,
                        suffix: "°",
                        wrap_around: true,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Tinggi Fokus (Alt):");
                numeric_spinner_w(
                    ui,
                    ("cam_st_alt", anim.id),
                    &mut cfg.target_altitude_m,
                    86.0,
                    SpinnerConfig {
                        min: -100.0,
                        max: 5000.0,
                        step: 1.0,
                        drag_speed: 0.3,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.add_space(3.0);
            ui.label(
                egui::RichText::new(format!("Target: {:.6}, {:.6}", cfg.lat, cfg.lng))
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            );
        });
    });

    // Card 2: Fly-To Transition
    inspector_card(ui, "Transisi Fly-To", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Durasi Fly:");
                numeric_spinner_w(
                    ui,
                    ("cam_st_fly", anim.id),
                    &mut cfg.fly_duration_sec,
                    88.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 60.0,
                        step: 0.5,
                        drag_speed: 0.1,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.add_space(3.0);
            ui.label("Kurva Gerak (Easing):");
            egui::ComboBox::from_id_salt(("cam_st_ease", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.easing.label())
                .show_ui(ui, |ui| {
                    for &e in CameraEasing::ALL {
                        ui.selectable_value(&mut cfg.easing, e, e.label());
                    }
                });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Lengkung Terbang:");
                numeric_spinner_w(
                    ui,
                    ("cam_st_arc", anim.id),
                    &mut cfg.fly_arc_m,
                    88.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 5000.0,
                        step: 10.0,
                        drag_speed: 1.5,
                        decimals: 0,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("cam_st_delay", anim.id),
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

    // Card 3: Orbit & Hold
    inspector_card(ui, "Orbit & Durasi Tahan", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.checkbox(&mut cfg.orbit_enabled, "Aktifkan Orbit Setelah Sampai");
            if cfg.orbit_enabled {
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label("Kecepatan Orbit:");
                    numeric_spinner_w(
                        ui,
                        ("cam_st_ospd", anim.id),
                        &mut cfg.orbit_speed_deg_per_sec,
                        92.0,
                        SpinnerConfig {
                            min: -120.0,
                            max: 120.0,
                            step: 2.0,
                            drag_speed: 0.4,
                            decimals: 1,
                            suffix: " °/dtk",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Arah:").size(9.5).color(egui::Color32::from_rgb(148, 163, 184)));
                    if ui.small_button("Searah (+12°)").clicked() {
                        cfg.orbit_speed_deg_per_sec = 12.0;
                    }
                    if ui.small_button("Berlawanan (-12°)").clicked() {
                        cfg.orbit_speed_deg_per_sec = -12.0;
                    }
                });
            }

            ui.add_space(5.0);
            ui.label("Mode Setelah Sampai:");
            egui::ComboBox::from_id_salt(("cam_st_holdm", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.hold_mode.label())
                .show_ui(ui, |ui| {
                    for &m in CameraStaticHoldMode::ALL {
                        ui.selectable_value(&mut cfg.hold_mode, m, m.label());
                    }
                });
            if cfg.hold_mode == CameraStaticHoldMode::HoldDuration {
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label("Durasi Tahan:");
                    numeric_spinner_w(
                        ui,
                        ("cam_st_holdd", anim.id),
                        &mut cfg.hold_duration_sec,
                        88.0,
                        SpinnerConfig {
                            min: 0.0,
                            max: 3600.0,
                            step: 1.0,
                            drag_speed: 0.2,
                            decimals: 1,
                            suffix: " dtk",
                            wrap_around: false,
                        },
                    );
                });
            }
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Tips: Geser/zoom mouse manual kapan saja akan otomatis melepas animasi kamera.",
                )
                .size(9.5)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
        });
    });

    if cfg != original {
        write_camera_static_config(anim, &cfg);
    }
}

fn draw_follow_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_camera_follow_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.camera_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(10, 42, 34))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(16, 185, 129)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(167, 243, 208)),
                );
            });
        ui.add_space(4.0);
    }

    // Card 1: Identity & Target 3D Marker
    inspector_card(ui, "Camera Follow — Objek Target 3D", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(5.0);

            let selected_label = cfg
                .target_marker_id
                .and_then(|id| state.markers.iter().find(|m| m.id == id))
                .map(|m| {
                    if marker_has_route_anim(m.id, &state.anims) {
                        format!("[RUTE] {}", m.name)
                    } else {
                        m.name.clone()
                    }
                })
                .unwrap_or_else(|| "— Pilih Objek / Marker 3D —".to_string());

            ui.label("Objek 3D / Marker yang Diikuti:");
            egui::ComboBox::from_id_salt(("cam_fl_marker", anim.id))
                .width(ui.available_width())
                .selected_text(selected_label)
                .show_ui(ui, |ui| {
                    // Show markers with routes first so they're super easy to pick!
                    let mut ordered: Vec<(Uuid, String, bool)> = state
                        .markers
                        .iter()
                        .filter(|m| state.can_edit_marker(m))
                        .map(|m| (m.id, m.name.clone(), marker_has_route_anim(m.id, &state.anims)))
                        .collect();
                    ordered.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.1.cmp(&b.1)));
                    for (mid, mname, has_route) in ordered {
                        let lbl = if has_route {
                            format!("[RUTE] {mname}")
                        } else {
                            mname
                        };
                        ui.selectable_value(&mut cfg.target_marker_id, Some(mid), lbl);
                    }
                });
        });

        ui.add_space(5.0);
        let picking_this = state.tool_mode == ToolMode::PickCameraFollowMarker
            && state.picking_camera_follow_for_anim_id == Some(anim.id);
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    editable,
                    egui::Button::new(
                        egui::RichText::new(if picking_this {
                            "Klik Objek di Peta... (Batal)"
                        } else {
                            "Pilih Objek di Peta"
                        })
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::WHITE),
                    )
                    .fill(if picking_this {
                        egui::Color32::from_rgb(180, 83, 9)
                    } else {
                        egui::Color32::from_rgb(5, 150, 105)
                    }),
                )
                .clicked()
            {
                if picking_this {
                    state.picking_camera_follow_for_anim_id = None;
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.picking_camera_follow_for_anim_id = Some(anim.id);
                    state.tool_mode = ToolMode::PickCameraFollowMarker;
                    state.status_banner = Some(
                        "Klik 1 Objek / Marker 3D di peta untuk dijadikan target Camera Follow (Esc batal).".into(),
                    );
                }
            }
            if ui
                .add_enabled(
                    cfg.target_marker_id.is_some(),
                    egui::Button::new(egui::RichText::new("Lihat Sudut Ikuti").size(10.5)),
                )
                .on_hover_text("Pratinjau langsung sudut kamera terhadap objek target saat ini")
                .clicked()
            {
                jump_camera_to_follow_preview(state, tcam, &cfg);
            }
        });

        ui.add_space(4.0);
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Offset Tinggi Fokus:");
                numeric_spinner_w(
                    ui,
                    ("cam_fl_hoff", anim.id),
                    &mut cfg.height_offset_m,
                    86.0,
                    SpinnerConfig {
                        min: -20.0,
                        max: 200.0,
                        step: 0.5,
                        drag_speed: 0.15,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
        });
    });

    // Card 2: View Preset, Zoom, Pitch, Bearing
    inspector_card(ui, "Sudut Pandang & Zoom", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Preset Posisi Kamera:");
            ui.horizontal_wrapped(|ui| {
                for &p in CameraFollowPreset::ALL {
                    let active = cfg.preset == p;
                    if ui.selectable_label(active, p.short_label()).clicked() && !active {
                        cfg.apply_preset(p);
                    }
                }
            });
            ui.add_space(4.0);
            let prev_fh = cfg.follow_heading;
            ui.checkbox(&mut cfg.follow_heading, "Ikuti Arah Hadap Objek (Heading)");
            if cfg.follow_heading != prev_fh {
                cfg.preset = CameraFollowPreset::Custom;
            }
            ui.add_space(4.0);

            let prev_dist = cfg.distance_m;
            let prev_pitch = cfg.pitch_deg;
            let prev_off = cfg.bearing_offset_deg;

            ui.horizontal(|ui| {
                ui.label("Zoom (Jarak):");
                numeric_spinner_w(
                    ui,
                    ("cam_fl_dist", anim.id),
                    &mut cfg.distance_m,
                    92.0,
                    SpinnerConfig {
                        min: 3.0,
                        max: 80_000.0,
                        step: 5.0,
                        drag_speed: 1.0,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Pitch (Kemiringan):");
                numeric_spinner_w(
                    ui,
                    ("cam_fl_pitch", anim.id),
                    &mut cfg.pitch_deg,
                    86.0,
                    SpinnerConfig {
                        min: 5.0,
                        max: 82.0,
                        step: 1.0,
                        drag_speed: 0.3,
                        decimals: 1,
                        suffix: "°",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label(if cfg.follow_heading {
                    "Offset Bearing:"
                } else {
                    "Bearing Kompas:"
                });
                numeric_spinner_w(
                    ui,
                    ("cam_fl_boff", anim.id),
                    &mut cfg.bearing_offset_deg,
                    86.0,
                    SpinnerConfig {
                        min: if cfg.follow_heading { -180.0 } else { 0.0 },
                        max: if cfg.follow_heading { 180.0 } else { 360.0 },
                        step: 5.0,
                        drag_speed: 0.5,
                        decimals: 1,
                        suffix: "°",
                        wrap_around: true,
                    },
                );
            });
            if (cfg.distance_m - prev_dist).abs() > 1e-4
                || (cfg.pitch_deg - prev_pitch).abs() > 1e-4
                || (cfg.bearing_offset_deg - prev_off).abs() > 1e-4
            {
                // Keep preset label unless bearing offset moved away from preset direction
                if (cfg.bearing_offset_deg - prev_off).abs() > 1e-4 {
                    cfg.preset = CameraFollowPreset::Custom;
                }
            }
            if cfg.follow_heading {
                ui.label(
                    egui::RichText::new("0° = Belakang · 180° = Depan · -90° = Kanan · +90° = Kiri")
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                );
            }
        });
    });

    // Card 3: Smoothing, Fly-In & Stop Condition
    inspector_card(ui, "Kehalusan & Kondisi Berhenti", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label("Durasi Fly-In:");
                numeric_spinner_w(
                    ui,
                    ("cam_fl_flyin", anim.id),
                    &mut cfg.fly_in_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 30.0,
                        step: 0.2,
                        drag_speed: 0.05,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Halus Posisi:");
                ui.add(egui::Slider::new(&mut cfg.position_smoothness, 1.0..=25.0).fixed_decimals(1));
            });
            ui.horizontal(|ui| {
                ui.label("Halus Rotasi:");
                ui.add(egui::Slider::new(&mut cfg.rotation_smoothness, 0.5..=20.0).fixed_decimals(1));
            });

            ui.add_space(5.0);
            ui.label("Kapan Berhenti Mengikuti:");
            egui::ComboBox::from_id_salt(("cam_fl_stop", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.stop_mode.label())
                .show_ui(ui, |ui| {
                    for &m in CameraFollowStopMode::ALL {
                        ui.selectable_value(&mut cfg.stop_mode, m, m.label());
                    }
                });
            if cfg.stop_mode == CameraFollowStopMode::FixedDuration {
                ui.add_space(3.0);
                ui.horizontal(|ui| {
                    ui.label("Durasi Ikuti:");
                    numeric_spinner_w(
                        ui,
                        ("cam_fl_dur", anim.id),
                        &mut cfg.duration_sec,
                        86.0,
                        SpinnerConfig {
                            min: 0.5,
                            max: 3600.0,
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
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("cam_fl_delay", anim.id),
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
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Saat dihentikan atau digeser manual, kamera tetap bertahan di posisi terakhir.",
                )
                .size(9.5)
                .color(egui::Color32::from_rgb(148, 163, 184)),
            );
        });
    });

    if cfg != original {
        write_camera_follow_config(anim, &cfg);
    }
}

fn is_copyable_route_anim(a: &Anim) -> bool {
    !is_camera_anim(a)
        && !twg_shared::group_anim::is_group_anim(a)
        && !twg_shared::shoot_anim::is_shoot_anim(a)
        && !twg_shared::pointer_anim::is_pointer_arrow_anim(a)
        && !twg_shared::spawn_hide_anim::is_spawn_hide_anim(a)
        && !twg_shared::particle_anim::is_particle_anim(a)
        && !twg_shared::audio_anim::is_audio_anim(a)
        && !twg_shared::billboard_anim::is_billboard_anim(a)
        && !twg_shared::environment_anim::is_environment_anim(a)
        && !twg_shared::model_action_anim::is_model_action_anim(a)
        && !twg_shared::dialog_anim::is_dialog_anim(a)
        && !twg_shared::hud_banner_anim::is_hud_banner_anim(a)
        && !twg_shared::tactical_arrow_anim::is_tactical_arrow_anim(a)
        && a.geom.len() >= 2
}

fn draw_cinematic_inspector(
    ui: &mut egui::Ui,
    state: &mut AppState,
    tcam: &mut TacticalCamera,
    anim: &mut Anim,
    editable: bool,
) {
    let mut cfg = parse_camera_cinematic_config(anim);
    let original = cfg.clone();

    if let Some(st) = state.camera_status.get(&anim.id) {
        egui::Frame::new()
            .fill(egui::Color32::from_rgb(32, 20, 56))
            .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(167, 139, 250)))
            .corner_radius(4.0)
            .inner_margin(egui::Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new(format!("Status: {st}"))
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::from_rgb(221, 214, 254)),
                );
            });
        ui.add_space(4.0);
    }

    // Card 1: Identity, Loop Mode, Autoplay & Live Scrub Preview
    inspector_card(ui, "Camera Cinematic — Umum & Putar", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Nama Animasi:");
            ui.add(egui::TextEdit::singleline(&mut anim.name).desired_width(f32::INFINITY));
            ui.add_space(4.0);

            ui.checkbox(&mut anim.autoplay, "Autoplay saat masuk Play Skenario");
            ui.add_space(4.0);

            ui.label("Mode Putar:");
            egui::ComboBox::from_id_salt(("cam_cin_loop", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.loop_mode.label())
                .show_ui(ui, |ui| {
                    for &lm in CameraCinematicLoopMode::ALL {
                        ui.selectable_value(&mut cfg.loop_mode, lm, lm.label());
                    }
                });
            ui.add_space(4.0);

            ui.label("Kurva Lintasan:");
            egui::ComboBox::from_id_salt(("cam_cin_curve", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.path_curve.label())
                .show_ui(ui, |ui| {
                    for &pc in CameraCinematicPathCurve::ALL {
                        ui.selectable_value(&mut cfg.path_curve, pc, pc.label());
                    }
                });
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                ui.label("Durasi Fly-In:");
                numeric_spinner_w(
                    ui,
                    ("cam_cin_flyin", anim.id),
                    &mut cfg.fly_in_sec,
                    86.0,
                    SpinnerConfig {
                        min: 0.0,
                        max: 30.0,
                        step: 0.2,
                        drag_speed: 0.05,
                        decimals: 1,
                        suffix: " dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal(|ui| {
                ui.label("Jeda Awal:");
                numeric_spinner_w(
                    ui,
                    ("cam_cin_delay", anim.id),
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

        // Live Scrub Preview Slider (always usable to inspect path in Editor)
        if !cfg.keyframes.is_empty() {
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);
            let cycle_dur = cfg.cycle_duration_sec().max(0.2);
            let scrub_max = if cfg.loop_mode == CameraCinematicLoopMode::PingPong {
                cycle_dur * 2.0
            } else {
                cycle_dur
            };
            let scrub_val = state.cinematic_scrub_time.entry(anim.id).or_insert(0.0);
            *scrub_val = scrub_val.clamp(0.0, scrub_max);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Pratinjau Timeline:")
                        .size(10.0)
                        .strong()
                        .color(egui::Color32::from_rgb(196, 181, 253)),
                );
                ui.label(
                    egui::RichText::new(format!("{:.1} / {:.1} dtk", *scrub_val, scrub_max))
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                );
            });
            let mut t_f64 = *scrub_val;
            let slider_resp = ui.add(
                egui::Slider::new(&mut t_f64, 0.0..=scrub_max)
                    .show_value(false)
                    .clamping(egui::SliderClamping::Always),
            );
            if slider_resp.changed() {
                *scrub_val = t_f64;
                preview_camera_cinematic_at(state, tcam, &cfg, t_f64);
            }
        }
    });

    // Card 2: Orientation, Bearing Auto-Spin & Pitch Sweep
    inspector_card(ui, "Arah Kamera, Rotasi Bearing & Pitch", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.label("Mode Orientasi:");
            egui::ComboBox::from_id_salt(("cam_cin_orient", anim.id))
                .width(ui.available_width())
                .selected_text(cfg.orientation_mode.label())
                .show_ui(ui, |ui| {
                    for &om in CameraCinematicOrientationMode::ALL {
                        ui.selectable_value(&mut cfg.orientation_mode, om, om.label());
                    }
                });

            ui.add_space(4.0);
            match cfg.orientation_mode {
                CameraCinematicOrientationMode::PerKeyframe => {
                    ui.label(
                        egui::RichText::new(
                            "Bearing, pitch & zoom otomatis bertransisi halus antar titik. Atur arah putar & spin ekstra di detail tiap titik.",
                        )
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                }
                CameraCinematicOrientationMode::FollowPathHeading => {
                    ui.horizontal(|ui| {
                        ui.label("Offset Bearing:");
                        numeric_spinner_w(
                            ui,
                            ("cam_cin_hoff", anim.id),
                            &mut cfg.heading_bearing_offset_deg,
                            86.0,
                            SpinnerConfig {
                                min: -180.0,
                                max: 180.0,
                                step: 5.0,
                                drag_speed: 0.5,
                                decimals: 1,
                                suffix: "°",
                                wrap_around: true,
                            },
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label("Halus Belok:");
                        ui.add(
                            egui::Slider::new(&mut cfg.heading_smoothness, 0.5..=20.0)
                                .fixed_decimals(1),
                        );
                    });
                    ui.label(
                        egui::RichText::new(
                            "0° = Menghadap depan rute · ±90° = Samping · 180° = Menghadap belakang",
                        )
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                }
                CameraCinematicOrientationMode::LookAtPoint => {
                    let poi_marker_label = cfg
                        .poi_marker_id
                        .and_then(|id| state.markers.iter().find(|m| m.id == id))
                        .map(|m| m.name.clone())
                        .unwrap_or_else(|| {
                            if cfg.has_fixed_poi() {
                                format!("Koordinat ({:.5}, {:.5})", cfg.poi_lat, cfg.poi_lng)
                            } else {
                                "Otomatis (Titik Tengah Rute)".to_string()
                            }
                        });
                    ui.label("Target Fokus (POI):");
                    egui::ComboBox::from_id_salt(("cam_cin_poi_m", anim.id))
                        .width(ui.available_width())
                        .selected_text(poi_marker_label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut cfg.poi_marker_id,
                                None,
                                "— Koordinat Bebas / Tengah Rute —",
                            );
                            for m in &state.markers {
                                if state.can_edit_marker(m) {
                                    ui.selectable_value(
                                        &mut cfg.poi_marker_id,
                                        Some(m.id),
                                        &m.name,
                                    );
                                }
                            }
                        });
                    ui.add_space(4.0);
                    let picking_poi = state.tool_mode == ToolMode::PickCameraCinematicPoi
                        && state.picking_camera_cinematic_poi_for_anim_id == Some(anim.id);
                    ui.horizontal(|ui| {
                        let poi_btn = egui::Button::new(
                            egui::RichText::new(if picking_poi {
                                "Klik POI di Peta... (Batal)"
                            } else {
                                "Pilih POI di Peta"
                            })
                            .size(10.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                        )
                        .fill(if picking_poi {
                            egui::Color32::from_rgb(180, 83, 9)
                        } else {
                            egui::Color32::from_rgb(124, 58, 237)
                        });
                        if ui.add(poi_btn).clicked() {
                            if picking_poi {
                                state.picking_camera_cinematic_poi_for_anim_id = None;
                                state.tool_mode = ToolMode::Select;
                            } else {
                                state.picking_camera_cinematic_poi_for_anim_id = Some(anim.id);
                                state.tool_mode = ToolMode::PickCameraCinematicPoi;
                                state.status_banner = Some(
                                    "Mode Fokus POI: Klik 1 Objek 3D atau titik di peta untuk dijadikan pusat fokus kamera (Esc batal).".into(),
                                );
                            }
                        }
                        if ui
                            .small_button("Pusat Kamera")
                            .on_hover_text("Jadikan titik fokus kamera peta saat ini sebagai POI")
                            .clicked()
                        {
                            let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([
                                tcam.smooth_target.x,
                                0.0,
                                tcam.smooth_target.y,
                            ]);
                            cfg.poi_marker_id = None;
                            cfg.poi_lng = (lng * 1_000_000.0).round() / 1_000_000.0;
                            cfg.poi_lat = (lat * 1_000_000.0).round() / 1_000_000.0;
                            cfg.poi_alt_m = ((tcam.smooth_alt_m as f64) * 100.0).round() / 100.0;
                        }
                    });
                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        ui.label("Offset Tinggi POI:");
                        numeric_spinner_w(
                            ui,
                            ("cam_cin_poih", anim.id),
                            &mut cfg.poi_height_offset_m,
                            86.0,
                            SpinnerConfig {
                                min: -20.0,
                                max: 500.0,
                                step: 1.0,
                                drag_speed: 0.25,
                                decimals: 1,
                                suffix: " m",
                                wrap_around: false,
                            },
                        );
                    });
                }
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            // Auto Bearing Rotation (Spin)
            ui.horizontal(|ui| {
                ui.label("Putar Bearing Otomatis:");
                numeric_spinner_w(
                    ui,
                    ("cam_cin_spin", anim.id),
                    &mut cfg.auto_bearing_spin_deg_per_sec,
                    90.0,
                    SpinnerConfig {
                        min: -120.0,
                        max: 120.0,
                        step: 2.0,
                        drag_speed: 0.4,
                        decimals: 1,
                        suffix: " °/dtk",
                        wrap_around: false,
                    },
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("Preset:")
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                );
                if ui.small_button("Off").clicked() {
                    cfg.auto_bearing_spin_deg_per_sec = 0.0;
                }
                if ui.small_button("+10°/dtk").clicked() {
                    cfg.auto_bearing_spin_deg_per_sec = 10.0;
                }
                if ui.small_button("+24°/dtk").clicked() {
                    cfg.auto_bearing_spin_deg_per_sec = 24.0;
                }
                if ui.small_button("-10°/dtk").clicked() {
                    cfg.auto_bearing_spin_deg_per_sec = -10.0;
                }
            });

            ui.add_space(5.0);
            // Automatic Pitch Sweep
            ui.checkbox(
                &mut cfg.pitch_sweep_enabled,
                "Aktifkan Sapuan Pitch Otomatis (Pitch Sweep)",
            );
            if cfg.pitch_sweep_enabled {
                ui.horizontal(|ui| {
                    ui.label("Pitch Awal:");
                    numeric_spinner_w(
                        ui,
                        ("cam_cin_ps0", anim.id),
                        &mut cfg.pitch_sweep_start_deg,
                        78.0,
                        SpinnerConfig {
                            min: 5.0,
                            max: 82.0,
                            step: 1.0,
                            drag_speed: 0.3,
                            decimals: 1,
                            suffix: "°",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal(|ui| {
                    ui.label("Pitch Akhir:");
                    numeric_spinner_w(
                        ui,
                        ("cam_cin_ps1", anim.id),
                        &mut cfg.pitch_sweep_end_deg,
                        78.0,
                        SpinnerConfig {
                            min: 5.0,
                            max: 82.0,
                            step: 1.0,
                            drag_speed: 0.3,
                            decimals: 1,
                            suffix: "°",
                            wrap_around: false,
                        },
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    if ui.small_button("Turun 20° -> 65°").clicked() {
                        cfg.pitch_sweep_start_deg = 20.0;
                        cfg.pitch_sweep_end_deg = 65.0;
                    }
                    if ui.small_button("Naik 65° -> 20°").clicked() {
                        cfg.pitch_sweep_start_deg = 65.0;
                        cfg.pitch_sweep_end_deg = 20.0;
                    }
                });
            }
        });
    });

    // Card 3: Keyframes / Route Waypoints List
    let card_title = format!(
        "Titik / Rute Kamera ({} titik · {:.1} dtk)",
        cfg.keyframes.len(),
        cfg.cycle_duration_sec()
    );
    inspector_card(ui, &card_title, true, |ui| {
        let adding_pts = state.tool_mode == ToolMode::AddCameraCinematicPoint
            && state.cinematic_add_point_for_anim_id == Some(anim.id);

        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    editable,
                    egui::Button::new(
                        egui::RichText::new("+ Tangkap Kamera")
                            .size(10.5)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(124, 58, 237)),
                )
                .on_hover_text(
                    "Simpan posisi, zoom, pitch & bearing kamera peta saat ini sebagai titik baru",
                )
                .clicked()
            {
                let kf = capture_camera_into_cinematic_keyframe(state, tcam);
                let idx = cfg.keyframes.len();
                cfg.keyframes.push(kf);
                state.cinematic_expanded_kf.insert(anim.id, Some(idx));
                state.status_banner = Some(format!(
                    "Titik #{} ditambahkan dari kamera saat ini.",
                    idx + 1
                ));
            }
            if ui
                .add_enabled(
                    editable,
                    egui::Button::new(
                        egui::RichText::new(if adding_pts {
                            "Selesai Klik Peta"
                        } else {
                            "+ Klik di Peta"
                        })
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::WHITE),
                    )
                    .fill(if adding_pts {
                        egui::Color32::from_rgb(180, 83, 9)
                    } else {
                        egui::Color32::from_rgb(51, 65, 85)
                    }),
                )
                .on_hover_text("Klik langsung lokasi titik-titik jalur di peta 3D")
                .clicked()
            {
                if adding_pts {
                    state.cinematic_add_point_for_anim_id = None;
                    state.tool_mode = ToolMode::Select;
                } else {
                    state.cinematic_add_point_for_anim_id = Some(anim.id);
                    state.tool_mode = ToolMode::AddCameraCinematicPoint;
                    state.status_banner = Some(
                        "Mode Tambah Titik Cinematic: Klik di peta 3D untuk menambah titik jalur kamera (Esc selesai).".into(),
                    );
                }
            }
        });

        // Quick import from existing Route animations in this scenario
        let route_sources: Vec<(Uuid, String, Vec<[f64; 3]>)> = state
            .anims
            .iter()
            .filter(|a| a.id != anim.id && is_copyable_route_anim(a))
            .map(|a| (a.id, a.name.clone(), a.geom.clone()))
            .collect();
        if editable && !route_sources.is_empty() {
            ui.add_space(4.0);
            egui::ComboBox::from_id_salt(("cam_cin_import_route", anim.id))
                .width(ui.available_width())
                .selected_text("Salin Jalur dari Animasi Rute...")
                .show_ui(ui, |ui| {
                    for (_, rname, geom) in &route_sources {
                        let lbl = format!("{} ({} titik)", rname, geom.len());
                        if ui.selectable_label(false, lbl).clicked() {
                            let base_dist = (tcam.smooth_distance as f64).clamp(25.0, 2000.0);
                            let base_pitch = (tcam.smooth_pitch as f64).clamp(15.0, 75.0);
                            let base_bearing =
                                (tcam.smooth_bearing.rem_euclid(360.0) as f64).round();
                            let seg_dur = (16.0 / (geom.len().saturating_sub(1).max(1) as f64))
                                .clamp(1.5, 6.0);
                            cfg.keyframes = geom
                                .iter()
                                .map(|p| CameraCinematicKeyframe {
                                    lng: p[0],
                                    lat: p[1],
                                    target_altitude_m: p[2],
                                    distance_m: (base_dist * 10.0).round() / 10.0,
                                    pitch_deg: (base_pitch * 10.0).round() / 10.0,
                                    bearing_deg: base_bearing,
                                    duration_sec: (seg_dur * 10.0).round() / 10.0,
                                    ..Default::default()
                                })
                                .collect();
                            cfg.orientation_mode =
                                CameraCinematicOrientationMode::FollowPathHeading;
                            state.cinematic_expanded_kf.insert(anim.id, None);
                            state.status_banner = Some(format!(
                                "Berhasil menyalin {} titik dari rute '{}' (Mode Drone aktif).",
                                geom.len(),
                                rname
                            ));
                        }
                    }
                });
        }

        ui.add_space(6.0);
        if cfg.keyframes.is_empty() {
            ui.label(
                egui::RichText::new(
                    "Belum ada titik kamera. Klik '+ Tangkap Kamera', '+ Klik di Peta', atau salin dari animasi rute.",
                )
                .size(10.0)
                .color(egui::Color32::from_rgb(251, 191, 36)),
            );
        } else {
            let mut expanded = state
                .cinematic_expanded_kf
                .get(&anim.id)
                .copied()
                .flatten();
            let mut action_jump: Option<usize> = None;
            let mut action_recapture: Option<usize> = None;
            let mut action_move_up: Option<usize> = None;
            let mut action_move_down: Option<usize> = None;
            let mut action_delete: Option<usize> = None;

            let n = cfg.keyframes.len();
            for idx in 0..n {
                let is_exp = expanded == Some(idx);
                let kf = &mut cfg.keyframes[idx];
                let row_stroke = if is_exp {
                    egui::Color32::from_rgb(167, 139, 250)
                } else {
                    egui::Color32::from_rgb(51, 65, 85)
                };
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(22, 28, 45))
                    .stroke(egui::Stroke::new(1.0, row_stroke))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(6, 5))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!("#{}", idx + 1))
                                    .size(10.5)
                                    .strong()
                                    .color(if idx == 0 {
                                        egui::Color32::from_rgb(52, 211, 153)
                                    } else if idx + 1 == n {
                                        egui::Color32::from_rgb(251, 191, 36)
                                    } else {
                                        egui::Color32::from_rgb(125, 211, 252)
                                    }),
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:.0}m · P{:.0}° · B{:.0}° · {:.1}s",
                                    kf.distance_m, kf.pitch_deg, kf.bearing_deg, kf.duration_sec
                                ))
                                .size(9.5)
                                .color(egui::Color32::from_rgb(203, 213, 225)),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 3.0;
                                    if editable
                                        && ui
                                            .small_button("X")
                                            .on_hover_text("Hapus titik ini")
                                            .clicked()
                                    {
                                        action_delete = Some(idx);
                                    }
                                    if ui
                                        .small_button(if is_exp { "Tutup" } else { "Edit" })
                                        .on_hover_text("Buka pengaturan detail titik")
                                        .clicked()
                                    {
                                        expanded = if is_exp { None } else { Some(idx) };
                                    }
                                    if ui
                                        .small_button("Go")
                                        .on_hover_text("Lompat kamera ke titik ini")
                                        .clicked()
                                    {
                                        action_jump = Some(idx);
                                    }
                                },
                            );
                        });

                        if is_exp {
                            ui.add_space(4.0);
                            ui.separator();
                            ui.add_space(4.0);
                            ui.add_enabled_ui(editable, |ui| {
                                ui.horizontal(|ui| {
                                    if ui
                                        .small_button("Update dari Kamera")
                                        .on_hover_text(
                                            "Perbarui posisi, zoom, pitch & bearing titik ini dari tampilan kamera saat ini",
                                        )
                                        .clicked()
                                    {
                                        action_recapture = Some(idx);
                                    }
                                    if idx > 0 && ui.small_button("Naik").clicked() {
                                        action_move_up = Some(idx);
                                    }
                                    if idx + 1 < n && ui.small_button("Turun").clicked() {
                                        action_move_down = Some(idx);
                                    }
                                });
                                ui.add_space(3.0);
                                ui.horizontal(|ui| {
                                    ui.label(if idx == 0 {
                                        "Durasi Loop/Solo:"
                                    } else {
                                        "Durasi Menuju Titik:"
                                    });
                                    numeric_spinner_w(
                                        ui,
                                        ("cam_cin_kfdur", anim.id, idx),
                                        &mut kf.duration_sec,
                                        80.0,
                                        SpinnerConfig {
                                            min: 0.2,
                                            max: 300.0,
                                            step: 0.5,
                                            drag_speed: 0.1,
                                            decimals: 1,
                                            suffix: " dtk",
                                            wrap_around: false,
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Jeda / Hold di Titik:");
                                    numeric_spinner_w(
                                        ui,
                                        ("cam_cin_kfhold", anim.id, idx),
                                        &mut kf.hold_sec,
                                        80.0,
                                        SpinnerConfig {
                                            min: 0.0,
                                            max: 600.0,
                                            step: 0.5,
                                            drag_speed: 0.1,
                                            decimals: 1,
                                            suffix: " dtk",
                                            wrap_around: false,
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Zoom (Jarak):");
                                    numeric_spinner_w(
                                        ui,
                                        ("cam_cin_kfdist", anim.id, idx),
                                        &mut kf.distance_m,
                                        86.0,
                                        SpinnerConfig {
                                            min: 3.0,
                                            max: 80_000.0,
                                            step: 10.0,
                                            drag_speed: 1.5,
                                            decimals: 1,
                                            suffix: " m",
                                            wrap_around: false,
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Pitch:");
                                    numeric_spinner_w(
                                        ui,
                                        ("cam_cin_kfpitch", anim.id, idx),
                                        &mut kf.pitch_deg,
                                        80.0,
                                        SpinnerConfig {
                                            min: 5.0,
                                            max: 82.0,
                                            step: 1.0,
                                            drag_speed: 0.3,
                                            decimals: 1,
                                            suffix: "°",
                                            wrap_around: false,
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Bearing:");
                                    numeric_spinner_w(
                                        ui,
                                        ("cam_cin_kfbear", anim.id, idx),
                                        &mut kf.bearing_deg,
                                        80.0,
                                        SpinnerConfig {
                                            min: 0.0,
                                            max: 360.0,
                                            step: 5.0,
                                            drag_speed: 0.6,
                                            decimals: 1,
                                            suffix: "°",
                                            wrap_around: true,
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Tinggi (Alt):");
                                    numeric_spinner_w(
                                        ui,
                                        ("cam_cin_kfalt", anim.id, idx),
                                        &mut kf.target_altitude_m,
                                        80.0,
                                        SpinnerConfig {
                                            min: -100.0,
                                            max: 5000.0,
                                            step: 1.0,
                                            drag_speed: 0.3,
                                            decimals: 1,
                                            suffix: " m",
                                            wrap_around: false,
                                        },
                                    );
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Easing:");
                                    egui::ComboBox::from_id_salt(("cam_cin_kfease", anim.id, idx))
                                        .width(ui.available_width())
                                        .selected_text(kf.easing.label())
                                        .show_ui(ui, |ui| {
                                            for &e in CameraEasing::ALL {
                                                ui.selectable_value(&mut kf.easing, e, e.label());
                                            }
                                        });
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Arah Putar:");
                                    egui::ComboBox::from_id_salt(("cam_cin_kfturn", anim.id, idx))
                                        .width(ui.available_width())
                                        .selected_text(kf.bearing_turn.label())
                                        .show_ui(ui, |ui| {
                                            for &bt in CameraBearingTurnMode::ALL {
                                                ui.selectable_value(
                                                    &mut kf.bearing_turn,
                                                    bt,
                                                    bt.label(),
                                                );
                                            }
                                        });
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Putar Ekstra:");
                                    numeric_spinner_w(
                                        ui,
                                        ("cam_cin_kfspin", anim.id, idx),
                                        &mut kf.extra_spin_deg,
                                        80.0,
                                        SpinnerConfig {
                                            min: -1080.0,
                                            max: 1080.0,
                                            step: 45.0,
                                            drag_speed: 2.0,
                                            decimals: 0,
                                            suffix: "°",
                                            wrap_around: false,
                                        },
                                    );
                                });
                                ui.horizontal_wrapped(|ui| {
                                    if ui.small_button("0°").clicked() {
                                        kf.extra_spin_deg = 0.0;
                                    }
                                    if ui.small_button("+180°").clicked() {
                                        kf.extra_spin_deg = 180.0;
                                    }
                                    if ui.small_button("+360°").clicked() {
                                        kf.extra_spin_deg = 360.0;
                                    }
                                    if ui.small_button("-360°").clicked() {
                                        kf.extra_spin_deg = -360.0;
                                    }
                                });
                            });
                        }
                    });
                ui.add_space(3.0);
            }

            if let Some(i) = action_jump
                && let Some(kf) = cfg.keyframes.get(i)
            {
                jump_camera_to_cinematic_keyframe(state, tcam, kf);
            }
            if let Some(i) = action_recapture
                && let Some(kf) = cfg.keyframes.get_mut(i)
            {
                let cap = capture_camera_into_cinematic_keyframe(state, tcam);
                kf.lng = cap.lng;
                kf.lat = cap.lat;
                kf.target_altitude_m = cap.target_altitude_m;
                kf.distance_m = cap.distance_m;
                kf.pitch_deg = cap.pitch_deg;
                kf.bearing_deg = cap.bearing_deg;
                state.status_banner = Some(format!(
                    "Titik #{} diperbarui dari sudut kamera saat ini.",
                    i + 1
                ));
            }
            if let Some(i) = action_move_up
                && i > 0
                && i < cfg.keyframes.len()
            {
                cfg.keyframes.swap(i - 1, i);
                if expanded == Some(i) {
                    expanded = Some(i - 1);
                } else if expanded == Some(i - 1) {
                    expanded = Some(i);
                }
            }
            if let Some(i) = action_move_down
                && i + 1 < cfg.keyframes.len()
            {
                cfg.keyframes.swap(i, i + 1);
                if expanded == Some(i) {
                    expanded = Some(i + 1);
                } else if expanded == Some(i + 1) {
                    expanded = Some(i);
                }
            }
            if let Some(i) = action_delete
                && i < cfg.keyframes.len()
            {
                cfg.keyframes.remove(i);
                expanded = None;
            }
            state.cinematic_expanded_kf.insert(anim.id, expanded);
        }
    });

    if cfg != original {
        write_camera_cinematic_config(anim, &cfg);
    }
}

pub enum CameraPlayAction {
    Play,
    Pause,
    Resume,
    Stop,
    Focus,
}

pub fn draw_play_card(
    ui: &mut egui::Ui,
    state: &AppState,
    playback: &PlaybackState,
    anim: &Anim,
    global_idx: usize,
    can_control: bool,
) -> Option<CameraPlayAction> {
    let is_static = is_camera_static_anim(anim);
    let is_cinematic = is_camera_cinematic_anim(anim);
    let track = playback.tracks.get(&anim.id);
    let status = track.map(|t| t.status).unwrap_or(AnimRunStatus::Stopped);
    let playable = twg_shared::route_formation::anim_is_playable(anim, &state.markers);

    let (status_txt, status_bg, status_fg, card_stroke) = match status {
        AnimRunStatus::Stopped => (
            "SIAP",
            egui::Color32::from_rgb(30, 41, 59),
            egui::Color32::from_rgb(148, 163, 184),
            egui::Color32::from_rgb(44, 58, 82),
        ),
        AnimRunStatus::Playing => (
            if is_static {
                "KAMERA AKTIF"
            } else if is_cinematic {
                "CINEMATIC AKTIF"
            } else {
                "MENGIKUTI"
            },
            if is_cinematic {
                egui::Color32::from_rgb(59, 25, 114)
            } else {
                egui::Color32::from_rgb(12, 74, 110)
            },
            if is_cinematic {
                egui::Color32::from_rgb(221, 214, 254)
            } else {
                egui::Color32::from_rgb(125, 211, 252)
            },
            if is_cinematic {
                egui::Color32::from_rgb(139, 92, 246)
            } else {
                egui::Color32::from_rgb(14, 165, 233)
            },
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
                    egui::RichText::new(if is_static {
                        "[STATIC CAM]"
                    } else if is_cinematic {
                        "[CINEMATIC]"
                    } else {
                        "[FOLLOW CAM]"
                    })
                    .size(9.5)
                    .strong()
                    .color(if is_static {
                        egui::Color32::from_rgb(56, 189, 248)
                    } else if is_cinematic {
                        egui::Color32::from_rgb(196, 181, 253)
                    } else {
                        egui::Color32::from_rgb(52, 211, 153)
                    }),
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
                            playable,
                            egui::Button::new(
                                egui::RichText::new("Go")
                                    .size(10.0)
                                    .color(egui::Color32::from_rgb(125, 211, 252)),
                            )
                            .small()
                            .frame(false),
                        )
                        .on_hover_text("Fokus kamera ke lokasi animasi")
                        .clicked()
                    {
                        action = Some(CameraPlayAction::Focus);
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

            // Info line 1: Primary target / camera pose summary
            ui.add(
                egui::Label::new(
                    egui::RichText::new(anim_summary(state, anim))
                        .size(11.0)
                        .color(egui::Color32::from_rgb(203, 213, 225)),
                )
                .truncate(),
            );

            // Info line 2: Live status or mode details
            let detail_line = if status != AnimRunStatus::Stopped
                && let Some(live) = state.camera_status.get(&anim.id)
            {
                live.clone()
            } else if is_static {
                let cfg = parse_camera_static_config(anim);
                let hold_lbl = match cfg.hold_mode {
                    CameraStaticHoldMode::HoldDuration => {
                        if cfg.hold_duration_sec > 0.0 {
                            format!("Tahan {:.1} dtk", cfg.hold_duration_sec)
                        } else {
                            "Selesai saat sampai".to_string()
                        }
                    }
                    CameraStaticHoldMode::Continuous => "Terus aktif (sampai Stop)".to_string(),
                };
                format!("Mode: {hold_lbl}")
            } else if is_cinematic {
                let cfg = parse_camera_cinematic_config(anim);
                let auto_lbl = if anim.autoplay { " · Autoplay" } else { "" };
                format!(
                    "Mode: {} ({}){auto_lbl}",
                    cfg.loop_mode.label(),
                    cfg.orientation_mode.short_label()
                )
            } else {
                let cfg = parse_camera_follow_config(anim);
                let stop_lbl = match cfg.stop_mode {
                    CameraFollowStopMode::UntilStopped => "Ikuti sampai Stop".to_string(),
                    CameraFollowStopMode::UntilTargetRouteFinishes => {
                        "Berhenti saat rute target selesai".to_string()
                    }
                    CameraFollowStopMode::FixedDuration => format!("Durasi {:.1} dtk", cfg.duration_sec),
                };
                format!("Mode: {stop_lbl}")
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
            ui.add_space(7.0);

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
                        action = Some(CameraPlayAction::Play);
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
                            action = Some(CameraPlayAction::Pause);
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
                            action = Some(CameraPlayAction::Stop);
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
                            action = Some(CameraPlayAction::Resume);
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
                            action = Some(CameraPlayAction::Stop);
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
                            action = Some(CameraPlayAction::Play);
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
                            action = Some(CameraPlayAction::Stop);
                        }
                    });
                }
            }
        });
    ui.add_space(6.0);
    action
}
