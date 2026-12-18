use bevy::prelude::*;
use bevy_egui::egui;

use crate::{
    map::camera::TacticalCamera,
    scene::{
        basic_mesh::BasicMeshShape, gizmo::compute_gizmo_world_radius,
        markers::MarkerWorldBounds, parse_hex_color, play_rts::PlayRtsState,
        playback::PlaybackOverrides, pointer_arrow::PointerArrowVisualPool,
        tactical_arrow::TacticalArrowVisualPool, terrain::TerrainPreset,
        terrain_sculpt::{TerrainBrushKind, TerrainSculptState},
    },
    state::{
        AnimRunStatus, AppState, DrawingBoardingKind, DrawingGateKind, DrawingStagingKind,
        PlaybackState, ToolMode,
    },
};

#[allow(clippy::too_many_arguments)]
pub fn draw_projected_labels(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &AppState,
    playback: &PlaybackState,
    overrides: &PlaybackOverrides,
    marker_bounds: &MarkerWorldBounds,
    pointer_pool: &PointerArrowVisualPool,
    tactical_arrow_pool: &TacticalArrowVisualPool,
    camera: &Camera,
    cam_gtf: &GlobalTransform,
) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Background,
        egui::Id::new("twg_3d_labels"),
    ));
    let painter = painter.with_clip_rect(clip_rect);

    if state.show_text_markers {
        for tm in &state.text_markers {
            if state.hidden_entity_ids.contains(&tm.id) {
                continue;
            }
            let local = state
                .geo_anchor
                .lng_lat_alt_to_local(tm.lng, tm.lat, tm.altitude);
            let world_pos = Vec3::from_array(local);
            if let Ok(screen) = camera.world_to_viewport(cam_gtf, world_pos) {
                let pos = egui::pos2(screen.x, screen.y);
                if clip_rect.contains(pos) {
                    let c = parse_hex_color(&tm.color, 1.0).to_srgba();
                    let color = egui::Color32::from_rgb(
                        (c.red * 255.0) as u8,
                        (c.green * 255.0) as u8,
                        (c.blue * 255.0) as u8,
                    );
                    draw_badge(
                        &painter,
                        pos,
                        &tm.text,
                        color,
                        world_text_font_size_px(camera, cam_gtf, world_pos, tm.font_size as f32),
                        tm.show_background,
                    );
                }
            }
        }
    }

    // Hide all unit/object name labels during Play Skenario & Layar Besar (keep placed TextMarkers).
    // Performance cap: when a scenario contains hundreds/thousands of units, only project the nearest
    // 100 unit badges around the camera so egui doesn't lay out 10,000 overlapping text galleys/frame.
    if state.show_unit_labels && !playback.play_test_mode && !state.is_big_screen() {
        const MAX_UNIT_LABELS: usize = 100;
        let cam_pos = cam_gtf.translation();
        let mut drawn_labels = 0usize;
        let high_count = state.markers.len() > MAX_UNIT_LABELS;
        let max_dist_sq = 180.0_f32 * 180.0_f32;
        for m in &state.markers {
            if drawn_labels >= MAX_UNIT_LABELS {
                break;
            }
            if !overrides.is_marker_visible(m, playback.play_test_mode) {
                continue;
            }
            let world_pos = if let Some(b) = marker_bounds.bounds.get(&m.id) {
                let h_span = (b.world_max.y - b.world_min.y).max(1.0);
                Vec3::new(
                    b.footprint_center.x,
                    b.world_max.y + (h_span * 0.12).clamp(0.5, 4.0),
                    b.footprint_center.z,
                )
            } else {
                let (lng, lat, alt) = if let Some(ov) = overrides.markers.get(&m.id) {
                    (ov.lng, ov.lat, ov.altitude)
                } else {
                    (m.lng, m.lat, m.altitude)
                };
                Vec3::from_array(state.geo_anchor.lng_lat_alt_to_local(lng, lat, alt + 10.0))
            };
            if high_count && world_pos.distance_squared(cam_pos) > max_dist_sq {
                continue;
            }
            if let Ok(screen) = camera.world_to_viewport(cam_gtf, world_pos) {
                let pos = egui::pos2(screen.x, screen.y);
                if clip_rect.contains(pos) {
                    draw_badge(
                        &painter,
                        pos,
                        &m.name,
                        egui::Color32::from_rgb(226, 232, 240),
                        11.5,
                        true,
                    );
                    drawn_labels += 1;
                }
            }
        }
    }

    // Active 3D Pointer Arrow floating text labels (visible in Editor Preview & Play Skenario when Playing/Paused)
    for lbl in &pointer_pool.active_labels {
        if let Ok(screen) = camera.world_to_viewport(cam_gtf, lbl.world_pos) {
            let pos = egui::pos2(screen.x, screen.y);
            if clip_rect.contains(pos) {
                let tc = parse_hex_color(&lbl.text_color_hex, 1.0).to_srgba();
                let text_col = egui::Color32::from_rgb(
                    (tc.red * 255.0) as u8,
                    (tc.green * 255.0) as u8,
                    (tc.blue * 255.0) as u8,
                );
                let ac = parse_hex_color(&lbl.accent_color_hex, 1.0).to_srgba();
                let border_col = egui::Color32::from_rgba_unmultiplied(
                    (ac.red * 255.0) as u8,
                    (ac.green * 255.0) as u8,
                    (ac.blue * 255.0) as u8,
                    205,
                );
                draw_pointer_label(
                    &painter,
                    pos,
                    &lbl.text,
                    text_col,
                    border_col,
                    lbl.font_size,
                    lbl.show_bg,
                );
            }
        }
    }

    // Active 3D Tactical Flow Arrow floating midpoint labels
    for lbl in &tactical_arrow_pool.active_labels {
        if let Ok(screen) = camera.world_to_viewport(cam_gtf, lbl.world_pos) {
            let pos = egui::pos2(screen.x, screen.y);
            if clip_rect.contains(pos) {
                let tc = parse_hex_color(&lbl.accent_hex, 1.0).to_srgba();
                let alpha_u8 = (lbl.alpha.clamp(0.0, 1.0) * 255.0) as u8;
                let text_col = egui::Color32::from_rgba_unmultiplied(
                    (tc.red * 255.0) as u8,
                    (tc.green * 255.0) as u8,
                    (tc.blue * 255.0) as u8,
                    alpha_u8,
                );
                let bc = parse_hex_color(&lbl.color_hex, 1.0).to_srgba();
                let border_col = egui::Color32::from_rgba_unmultiplied(
                    (bc.red * 255.0) as u8,
                    (bc.green * 255.0) as u8,
                    (bc.blue * 255.0) as u8,
                    (lbl.alpha.clamp(0.0, 1.0) * 230.0) as u8,
                );
                draw_pointer_label(&painter, pos, &lbl.text, text_col, border_col, 13.0, true);
            }
        }
    }

    // Active 3D Speech Bubble Dialogs (Play Skenario / Preview AND Plot Editor live line preview)
    {
        use twg_shared::dialog_anim::{is_dialog_anim, parse_dialog_anim_config};
        let playback_active = playback.is_playback_active();
        let mut bubbles_to_draw: Vec<(
            twg_shared::dialog_anim::DialogAnimConfig,
            twg_shared::dialog_anim::ActiveDialogSample,
        )> = Vec::new();

        if playback_active {
            for anim in &state.anims {
                if !is_dialog_anim(anim) || state.hidden_entity_ids.contains(&anim.id) {
                    continue;
                }
                let status = playback.track_status(anim.id);
                if status != AnimRunStatus::Playing && status != AnimRunStatus::Paused {
                    continue;
                }
                let elapsed = playback
                    .tracks
                    .get(&anim.id)
                    .map(|t| t.distance_m)
                    .unwrap_or(0.0);
                let cfg = parse_dialog_anim_config(anim);
                if let Some(sample) = cfg.evaluate_at(elapsed) {
                    bubbles_to_draw.push((cfg, sample));
                }
            }
        } else if let Some(edit_anim) = state.anim_edit.as_ref()
            && state.selected == crate::SelectedEntity::Anim(edit_anim.id)
            && is_dialog_anim(edit_anim)
            && !state.hidden_entity_ids.contains(&edit_anim.id)
        {
            let cfg = parse_dialog_anim_config(edit_anim);
            let idx = state
                .dialog_preview_line_idx
                .filter(|(aid, _)| *aid == edit_anim.id)
                .map(|(_, i)| i)
                .unwrap_or(0);
            if let Some(sample) = cfg
                .preview_sample_for_line(idx)
                .or_else(|| cfg.preview_sample_for_line(0))
            {
                bubbles_to_draw.push((cfg, sample));
            }
        }

        for (cfg, sample) in bubbles_to_draw {
            let Some(marker) = state.markers.iter().find(|m| m.id == sample.marker_id) else {
                continue;
            };
            if !overrides.is_marker_visible(marker, playback_active) {
                continue;
            }
            let head_world = if let Some(b) = marker_bounds.bounds.get(&marker.id) {
                Vec3::new(
                    b.footprint_center.x,
                    b.world_max.y + cfg.height_offset_m as f32,
                    b.footprint_center.z,
                )
            } else {
                let (lng, lat, alt) = if let Some(ov) = overrides.markers.get(&marker.id) {
                    (ov.lng, ov.lat, ov.altitude)
                } else {
                    (marker.lng, marker.lat, marker.altitude)
                };
                Vec3::from_array(state.geo_anchor.lng_lat_alt_to_local(
                    lng,
                    lat,
                    alt + 2.2 + cfg.height_offset_m,
                ))
            };

            if let Ok(screen) = camera.world_to_viewport(cam_gtf, head_world) {
                let anchor_pos = egui::pos2(screen.x, screen.y);
                if clip_rect.expand(120.0).contains(anchor_pos) {
                    let speaker_name = if cfg.show_speaker_name {
                        let nm = if !sample.speaker_override.is_empty() {
                            sample.speaker_override.clone()
                        } else {
                            marker.name.clone()
                        };
                        Some(nm)
                    } else {
                        None
                    };
                    draw_speech_bubble(
                        &painter,
                        clip_rect,
                        anchor_pos,
                        speaker_name.as_deref(),
                        &sample.visible_text,
                        &sample.text_color,
                        &sample.bg_color,
                        cfg.bg_opacity,
                        &sample.border_color,
                        cfg.font_size,
                        cfg.max_width_px,
                        sample.alpha,
                    );
                }
            }
        }
    }

    // Play Skenario Mode viewport border & floating HUD badge (omitted on clean fullscreen Layar Besar)
    if playback.play_test_mode && !state.is_big_screen() {
        let playing_cnt = playback
            .tracks
            .values()
            .filter(|t| t.status == AnimRunStatus::Playing)
            .count();
        let paused_cnt = playback
            .tracks
            .values()
            .filter(|t| t.status == AnimRunStatus::Paused)
            .count();
        let border_col = if playing_cnt > 0 {
            egui::Color32::from_rgba_unmultiplied(16, 185, 129, 215)
        } else if paused_cnt > 0 {
            egui::Color32::from_rgba_unmultiplied(245, 158, 11, 215)
        } else {
            egui::Color32::from_rgba_unmultiplied(56, 189, 248, 185)
        };
        painter.rect_stroke(
            clip_rect.shrink(1.5),
            0.0,
            egui::Stroke::new(3.0, border_col),
            egui::StrokeKind::Inside,
        );

        let hud_text = if playing_cnt > 0 {
            format!(
                "PLAY SKENARIO  •  {playing_cnt} Animasi Berjalan  ({:.2}x)",
                playback.speed_multiplier
            )
        } else if paused_cnt > 0 {
            format!(
                "PLAY SKENARIO  •  {paused_cnt} Animasi Pause  ({:.2}x)",
                playback.speed_multiplier
            )
        } else {
            format!(
                "PLAY SKENARIO  •  Siap ({} Animasi)  ({:.2}x)",
                state.anims.len(),
                playback.speed_multiplier
            )
        };
        let top_center = egui::pos2(clip_rect.center().x, clip_rect.top() + 20.0);
        let font = egui::FontId::proportional(12.5);
        let galley = painter.layout_no_wrap(hud_text, font, egui::Color32::WHITE);
        let pad = egui::vec2(12.0, 5.0);
        let pill_rect = egui::Rect::from_center_size(top_center, galley.size() + pad * 2.0);
        let pill_fill = if playing_cnt > 0 {
            egui::Color32::from_rgba_unmultiplied(6, 78, 59, 230)
        } else if paused_cnt > 0 {
            egui::Color32::from_rgba_unmultiplied(120, 53, 15, 230)
        } else {
            egui::Color32::from_rgba_unmultiplied(15, 23, 42, 230)
        };
        painter.rect_filled(pill_rect, 12.0, pill_fill);
        painter.rect_stroke(
            pill_rect,
            12.0,
            egui::Stroke::new(1.5, border_col),
            egui::StrokeKind::Inside,
        );
        painter.galley(pill_rect.min + pad, galley, egui::Color32::WHITE);
    } else if state.tool_mode != ToolMode::Select {
        // Editor active tool hint overlay in top-left of viewport
        let has_selected_marker = matches!(state.selected, crate::state::SelectedEntity::Marker(_));
        let hint = match state.tool_mode {
            ToolMode::MoveMarker => {
                if has_selected_marker {
                    "Mode Move (2): Drag panah X / Y (Alt) / Z atau lingkaran tengah untuk Free Move".to_string()
                } else {
                    "Mode Move (2): Klik objek 3D di peta untuk menampilkan Gizmo Move".to_string()
                }
            }
            ToolMode::RotateMarker => {
                if has_selected_marker {
                    "Mode Rotate (3): Drag cincin X / Y / Z atau bola tengah untuk Free Rotate"
                        .to_string()
                } else {
                    "Mode Rotate (3): Klik objek 3D di peta untuk menampilkan Gizmo Rotate"
                        .to_string()
                }
            }
            ToolMode::ScaleMarker => {
                if has_selected_marker {
                    "Mode Scale (4): Drag kubus X / Y / Z atau kubus tengah untuk Free Scale (X, Y, Z)".to_string()
                } else {
                    "Mode Scale (4): Klik objek 3D di peta untuk menampilkan Gizmo Scale"
                        .to_string()
                }
            }
            ToolMode::DrawLine => format!(
                "Mode Draw Line: {} titik — Klik peta untuk tambah, Enter selesai, Esc batal",
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawBuilding => format!(
                "Mode Draw Building: {} vertex — Min 3 titik, Enter selesai, Esc batal",
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawBasicPolygon => format!(
                "Mode Draw Polygon 3D (Tinggi {:.1}m): {} titik — Min 3 titik, Enter/Finish selesai, Esc batal",
                state.new_polygon_height,
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawGroundPolygon => format!(
                "Mode Draw Ground Polygon (Datar): {} titik — Min 3 titik, klik titik #1 / Enter selesai, Esc batal",
                state.draft_points_lnglat.len()
            ),
            ToolMode::PlaceText => format!(
                "Mode Add Label: \"{}\" — Klik di peta (Esc batal)",
                state.new_text_label
            ),
            ToolMode::DrawRoute => format!(
                "Langkah 1/2 Gambar Garis Rute: {} titik — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficLane => format!(
                "Gambar Jalur {} ({}): {} titik — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                if state.drawing_traffic_is_signal {
                    "Lampu Merah"
                } else {
                    "Traffic"
                },
                if state.drawing_traffic_lane_for_anim_id.is_some() {
                    "Tambah Jalur"
                } else {
                    "Jalur 1"
                },
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficPortLane => format!(
                "Pelabuhan Terpadu: {} titik — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                state.draft_points_lnglat.len()
            ),
            ToolMode::PlaceTrafficLight => format!(
                "Mode Pasang Lampu Merah 3D (Fase {}): Klik di atas garis jalur untuk menempelkan lampu — Esc selesai",
                state.placing_traffic_light_phase_idx + 1
            ),
            ToolMode::PlaceBillboard => format!(
                "Mode Pasang Billboard / Videotron 3D ({}): Klik lokasi di peta untuk menempatkan — Esc batal",
                state.new_billboard_name
            ),
            ToolMode::DrawWaterPolygon => format!(
                "Mode Gambar Area Air ({}): Klik minimal 3 titik ({} titik) — Klik titik #1 atau Enter selesai, Esc batal",
                state.new_water_name,
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTacticalArrow => format!(
                "Mode Gambar Panah Taktis ({}): Klik minimal 2 titik ({} titik) — Enter selesai, Backspace undo, Esc batal",
                state.new_tactical_arrow_name,
                state.draft_points_lnglat.len()
            ),
            ToolMode::PlaceRainZone => format!(
                "Mode Zona Hujan Lokal ({}): Klik lokasi pusat hujan di peta — Esc batal",
                state.new_rain_name
            ),
            ToolMode::PlaceEarthquake => format!(
                "Mode Pusat Gempa ({}): Klik lokasi episentrum di peta — Esc batal",
                state.new_earthquake_name
            ),
            ToolMode::PlaceWindZone => format!(
                "Mode Angin / Puting Beliung ({}): Klik lokasi pusat di peta — Esc batal",
                state.new_wind_name
            ),
            ToolMode::DrawTornadoPath => format!(
                "Mode Jalur Puting Beliung ({}): Klik minimal 2 titik ({} titik) — Enter selesai, Backspace undo, Esc batal",
                state.new_wind_name,
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTsunamiSweep => {
                if state.draft_points_lnglat.is_empty() {
                    format!(
                        "Mode Tsunami ({}): Klik Titik #1 (Posisi Laut) di peta — Esc batal",
                        state.new_tsunami_name
                    )
                } else {
                    format!(
                        "Mode Tsunami ({}): Klik Titik #2 (Jangkauan Terjauh Daratan) di peta — Esc batal",
                        state.new_tsunami_name
                    )
                }
            }
            ToolMode::PickVolcanoTerrain => {
                "Mode Pilih Terrain 3D (Gunung Meletus): Klik langsung objek Terrain 3D di peta - Esc batal"
                    .to_string()
            }
            ToolMode::PickTsunamiObject => {
                "Mode Pilih Objek Tersapu Tsunami: Klik objek 3D di dalam koridor sapuan untuk tambah/lepas - Esc selesai"
                    .to_string()
            }
            ToolMode::DrawLandslidePath => {
                if state.draft_points_lnglat.is_empty() {
                    format!(
                        "Mode Tanah Longsor ({}): Klik Titik #1 (Puncak / Lereng Atas Terrain 3D) - Esc batal",
                        state.new_landslide_name
                    )
                } else {
                    format!(
                        "Mode Tanah Longsor ({}): Klik Titik #2 (Kaki Lereng / Area Timbunan Bawah) - Esc batal",
                        state.new_landslide_name
                    )
                }
            }
            ToolMode::PickLandslideTerrain => {
                "Mode Pilih Terrain 3D (Tanah Longsor): Klik langsung objek Terrain 3D di peta - Esc batal"
                    .to_string()
            }
            ToolMode::PickLandslideObject => {
                "Mode Pilih Objek Terdampak Longsor: Klik objek 3D di peta untuk tambah/lepas (Jatuh / Tertimbun) - Esc selesai"
                    .to_string()
            }
            ToolMode::PickWaterObject => {
                "Mode Pilih Objek Perairan: Klik objek 3D di peta untuk tambah/lepas dari daftar Laut/Sungai - Esc selesai"
                    .to_string()
            }
            ToolMode::DrawTrafficQueueLane => format!(
                "Gambar {} ({} titik) — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                match state.drawing_traffic_queue_target {
                    Some((_, Some(_))) => "Jalur Lancar (Wajib)",
                    Some((_, None)) => "Jalur Antre Baru",
                    None if state.drawing_traffic_queue_is_gridlock => "Jalur Antre A (Macet Total)",
                    None if state.drawing_traffic_queue_is_manual => "Jalur Antre A (Simpang Manual)",
                    None => "Jalur Antre A (Urai Simpang)",
                },
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficDiversionLane => format!(
                "Gambar {} ({} titik) — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                match state.drawing_diversion_target {
                    Some((_, Some((_, 1)))) => "Jalur Utama / Normal (Pengalihan Arus)",
                    Some((_, Some((_, 2)))) => "Jalur Alternatif / Pengalihan",
                    Some((_, None)) => "Jalur Pendekat Baru (Pengalihan Arus)",
                    _ => "Jalur Pendekat (Pengalihan Arus)",
                },
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficStagingLane => format!(
                "Gambar {} ({} titik) — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                match state.drawing_staging_target {
                    Some((_, DrawingStagingKind::Stage12)) => "Jalur Spawn / 1-2 (Antrean Berantai)",
                    Some((_, DrawingStagingKind::Bypass)) => "Garis Hijau Filter Bypass (Antrean Filter)",
                    Some((_, DrawingStagingKind::BlueFeeder)) => "Garis Penghubung Oranye -> Biru (Bisa Edit)",
                    Some((_, DrawingStagingKind::Stage23)) => "Jalur Buffer Biru / 2-3 (Antrean Berantai)",
                    Some((_, DrawingStagingKind::Stage45New)) => "Jalur 4-5 Antre Tahap 2 (lalu otomatis 5-6)",
                    Some((_, DrawingStagingKind::Stage56For(_))) => "Jalur 5-6 Merge A-C (menuju Titik 6)",
                    Some((_, DrawingStagingKind::Stage67)) => "Garis Pink / 6-7 Jalur Akhir",
                    None => "Jalur Spawn 1 (Oranye / 1-2)",
                },
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficGateLane => format!(
                "Gambar {} ({} titik) — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                match state.drawing_gate_target {
                    Some((_, DrawingGateKind::Approach)) => "Jalur Spawn / Pendekat Masuk (Gate Tiket)",
                    Some((_, DrawingGateKind::Buffer)) => "Garis Biru Buffer Zone (Gate Tiket Pelabuhan)",
                    Some((_, DrawingGateKind::Connector)) => "Garis Pink Penghubung Buffer -> Gate",
                    Some((_, DrawingGateKind::Booth)) => "Jalur Gardu Baru (Gate Tiket + Palang 3D)",
                    Some((_, DrawingGateKind::Exit)) => "Jalur Keluar (Gate Tiket)",
                    None => "Jalur Gardu 1 (Gate Tiket + Palang 3D)",
                },
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficBoardingLane => format!(
                "Gambar {} ({} titik) — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                match state.drawing_boarding_target {
                    Some((_, DrawingBoardingKind::Spawn)) => "Jalur Spawn (Pink)",
                    Some((_, DrawingBoardingKind::Waiting)) => "Jalur Antrean / Waiting (Biru)",
                    Some((_, DrawingBoardingKind::Entry)) => "Jalur Masuk Kapal / Gedung (Merah)",
                    Some((_, DrawingBoardingKind::VesselArrival)) => "Jalur Kapal Datang -> Dermaga (Cyan)",
                    Some((_, DrawingBoardingKind::VesselDeparture)) => "Jalur Kapal Pergi -> Laut (Kuning)",
                    Some((_, DrawingBoardingKind::Unload)) => "Jalur Bongkar Kapal -> Keluar (Ungu)",
                    None => "Jalur Antrean 1 (Biru — Masuk Kapal / Gedung)",
                },
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficLinkLane => format!(
                "Gambar Jalur {} ({} titik) — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                state.new_traffic_link_mode.label(),
                state.draft_points_lnglat.len()
            ),
            ToolMode::DrawTrafficCorridorLane => format!(
                "Gambar Rute Salip & Tahan ({} titik) — Min 2 titik, Enter selesai, Backspace undo, Esc batal",
                state.draft_points_lnglat.len()
            ),
            ToolMode::PickRouteMarker
            | ToolMode::PickShootMarker
            | ToolMode::PickPointerMarker
            | ToolMode::PickSpawnHideMarker
            | ToolMode::PickCameraFollowMarker
            | ToolMode::PickModelActionMarker
            | ToolMode::PickDialogSpeaker => String::new(),
            ToolMode::AddCameraCinematicPoint => {
                "Mode Tambah Titik Camera Cinematic: Klik titik-titik jalur di peta 3D (Esc selesai)"
                    .to_string()
            }
            ToolMode::PickCameraCinematicPoi => {
                "Mode Pilih POI Camera Cinematic: Klik 1 Objek 3D atau titik di peta sebagai pusat fokus (Esc batal)"
                    .to_string()
            }
            ToolMode::PlaceParticle => format!(
                "Mode Letakkan Partikel ({}): Klik lokasi di peta untuk menempatkan (Esc batal)",
                state.new_particle_kind.label()
            ),
            ToolMode::Measure => format!(
                "Mode Measure: {} titik — Klik untuk ukur jarak (Esc batal)",
                state.measure_points_lnglat.len()
            ),
            ToolMode::Select => String::new(),
        };
        if !hint.is_empty() {
            let font = egui::FontId::proportional(11.5);
            let galley = painter.layout_no_wrap(hint, font, egui::Color32::from_rgb(186, 230, 253));
            let pad = egui::vec2(10.0, 5.0);
            let origin = clip_rect.left_top() + egui::vec2(12.0, 12.0);
            let rect = egui::Rect::from_min_size(origin, galley.size() + pad * 2.0);
            painter.rect_filled(
                rect,
                6.0,
                egui::Color32::from_rgba_unmultiplied(15, 23, 42, 220),
            );
            painter.rect_stroke(
                rect,
                6.0,
                egui::Stroke::new(
                    1.0,
                    egui::Color32::from_rgba_unmultiplied(56, 189, 248, 160),
                ),
                egui::StrokeKind::Inside,
            );
            painter.galley(
                rect.min + pad,
                galley,
                egui::Color32::from_rgb(186, 230, 253),
            );
        }
    }
}

/// Converts a label's world-space font size to screen pixels so it responds
/// to camera zoom and distance just like a 3D object.
fn world_text_font_size_px(
    camera: &Camera,
    cam_gtf: &GlobalTransform,
    world_pos: Vec3,
    font_size: f32,
) -> f32 {
    let meters_per_px = compute_gizmo_world_radius(camera, cam_gtf, world_pos, 1.0);
    (font_size.max(1.0) / meters_per_px).clamp(3.0, 512.0)
}

fn draw_badge(
    painter: &egui::Painter,
    center: egui::Pos2,
    text: &str,
    text_color: egui::Color32,
    font_size: f32,
    show_background: bool,
) {
    let font = egui::FontId::proportional(font_size.clamp(3.0, 512.0));
    let galley = painter.layout_no_wrap(text.to_string(), font, text_color);
    let pad = egui::vec2(6.0, 3.0);
    let rect = egui::Rect::from_center_size(center, galley.size() + pad * 2.0);
    if show_background {
        painter.rect_filled(
            rect,
            4.0,
            egui::Color32::from_rgba_unmultiplied(10, 15, 24, 195),
        );
        painter.rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(
                1.0,
                egui::Color32::from_rgba_unmultiplied(56, 189, 248, 120),
            ),
            egui::StrokeKind::Inside,
        );
        painter.galley(rect.min + pad, galley, text_color);
    } else {
        let origin = center - galley.size() * 0.5;
        let shadow = painter.layout_no_wrap(
            text.to_string(),
            egui::FontId::proportional(font_size.clamp(3.0, 512.0)),
            egui::Color32::from_rgba_unmultiplied(5, 10, 18, 225),
        );
        painter.galley(
            origin + egui::vec2(1.5, 1.5),
            shadow,
            egui::Color32::from_rgba_unmultiplied(5, 10, 18, 225),
        );
        painter.galley(origin, galley, text_color);
    }
}

fn draw_pointer_label(
    painter: &egui::Painter,
    center: egui::Pos2,
    text: &str,
    text_color: egui::Color32,
    border_color: egui::Color32,
    font_size: f32,
    show_bg: bool,
) {
    let font = egui::FontId::proportional(font_size.clamp(8.0, 56.0));
    let galley = painter.layout_no_wrap(text.to_string(), font.clone(), text_color);
    let pad = egui::vec2(
        (font_size * 0.42).clamp(6.0, 16.0),
        (font_size * 0.20).clamp(3.0, 9.0),
    );
    let rect = egui::Rect::from_center_size(center, galley.size() + pad * 2.0);
    if show_bg {
        painter.rect_filled(
            rect,
            5.0,
            egui::Color32::from_rgba_unmultiplied(10, 15, 24, 212),
        );
        painter.rect_stroke(
            rect,
            5.0,
            egui::Stroke::new(1.3, border_color),
            egui::StrokeKind::Inside,
        );
        painter.galley(rect.min + pad, galley, text_color);
    } else {
        // High-contrast crisp drop shadow when background pill is disabled
        let shadow_galley = painter.layout_no_wrap(
            text.to_string(),
            font,
            egui::Color32::from_rgba_unmultiplied(5, 10, 18, 225),
        );
        let origin = rect.min + pad;
        painter.galley(
            origin + egui::vec2(1.5, 1.5),
            shadow_galley,
            egui::Color32::from_rgba_unmultiplied(5, 10, 18, 225),
        );
        painter.galley(origin, galley, text_color);
    }
}

pub fn draw_catalog_drag_ghost(
    ctx: &egui::Context,
    pointer: egui::Pos2,
    entry: &twg_shared::models::ModelCatalogEntry,
    drop_lnglat: Option<(f64, f64)>,
) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("twg_catalog_drag_ghost"),
    ));
    let title = format!("[3D] {}", entry.name);
    let subtitle = if let Some((lng, lat)) = drop_lnglat {
        format!("Lepas untuk letakkan di peta ({:.5}, {:.5})", lat, lng)
    } else {
        "Tarik ke area peta 3D untuk meletakkan... (Esc batal)".to_string()
    };

    let title_galley = painter.layout_no_wrap(
        title,
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    let sub_col = if drop_lnglat.is_some() {
        egui::Color32::from_rgb(110, 231, 183)
    } else {
        egui::Color32::from_rgb(186, 230, 253)
    };
    let sub_galley = painter.layout_no_wrap(subtitle, egui::FontId::proportional(10.5), sub_col);

    let pad = egui::vec2(10.0, 7.0);
    let width = title_galley.size().x.max(sub_galley.size().x) + pad.x * 2.0;
    let height = title_galley.size().y + 3.0 + sub_galley.size().y + pad.y * 2.0;
    let rect =
        egui::Rect::from_min_size(pointer + egui::vec2(16.0, 14.0), egui::vec2(width, height));

    let border = if drop_lnglat.is_some() {
        egui::Color32::from_rgb(16, 185, 129)
    } else {
        egui::Color32::from_rgb(56, 189, 248)
    };
    painter.rect_filled(
        rect,
        6.0,
        egui::Color32::from_rgba_unmultiplied(12, 19, 32, 238),
    );
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.5, border),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + pad, title_galley, egui::Color32::WHITE);
    painter.galley(
        rect.min + egui::vec2(pad.x, pad.y + 16.0),
        sub_galley,
        sub_col,
    );
}

pub fn draw_basic_mesh_drag_ghost(
    ctx: &egui::Context,
    pointer: egui::Pos2,
    shape: BasicMeshShape,
    drop_lnglat: Option<(f64, f64)>,
) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("twg_basic_mesh_drag_ghost"),
    ));
    let title = format!("[{}] {}", shape.tag(), shape.label());
    let subtitle = if let Some((lng, lat)) = drop_lnglat {
        format!("Lepas untuk letakkan di peta ({:.5}, {:.5})", lat, lng)
    } else {
        "Tarik ke area peta 3D untuk meletakkan... (Esc batal)".to_string()
    };

    let title_galley = painter.layout_no_wrap(
        title,
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    let sub_col = if drop_lnglat.is_some() {
        egui::Color32::from_rgb(110, 231, 183)
    } else {
        egui::Color32::from_rgb(196, 181, 253)
    };
    let sub_galley = painter.layout_no_wrap(subtitle, egui::FontId::proportional(10.5), sub_col);

    let pad = egui::vec2(10.0, 7.0);
    let width = title_galley.size().x.max(sub_galley.size().x) + pad.x * 2.0;
    let height = title_galley.size().y + 3.0 + sub_galley.size().y + pad.y * 2.0;
    let rect =
        egui::Rect::from_min_size(pointer + egui::vec2(16.0, 14.0), egui::vec2(width, height));

    let border = if drop_lnglat.is_some() {
        egui::Color32::from_rgb(16, 185, 129)
    } else {
        egui::Color32::from_rgb(139, 92, 246)
    };
    painter.rect_filled(
        rect,
        6.0,
        egui::Color32::from_rgba_unmultiplied(15, 20, 36, 238),
    );
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.5, border),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + pad, title_galley, egui::Color32::WHITE);
    painter.galley(
        rect.min + egui::vec2(pad.x, pad.y + 16.0),
        sub_galley,
        sub_col,
    );
}

pub fn draw_terrain_drag_ghost(
    ctx: &egui::Context,
    pointer: egui::Pos2,
    preset: TerrainPreset,
    drop_lnglat: Option<(f64, f64)>,
) {
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("twg_terrain_drag_ghost"),
    ));
    let title = format!("[TRN:{}] Terrain {}", preset.tag(), preset.label());
    let subtitle = if let Some((lng, lat)) = drop_lnglat {
        format!("Lepas untuk letakkan di peta ({:.5}, {:.5})", lat, lng)
    } else {
        "Tarik ke area peta 3D untuk meletakkan Terrain... (Esc batal)".to_string()
    };

    let title_galley = painter.layout_no_wrap(
        title,
        egui::FontId::proportional(12.0),
        egui::Color32::WHITE,
    );
    let sub_col = if drop_lnglat.is_some() {
        egui::Color32::from_rgb(110, 231, 183)
    } else {
        egui::Color32::from_rgb(186, 230, 253)
    };
    let sub_galley = painter.layout_no_wrap(subtitle, egui::FontId::proportional(10.5), sub_col);

    let pad = egui::vec2(10.0, 7.0);
    let width = title_galley.size().x.max(sub_galley.size().x) + pad.x * 2.0;
    let height = title_galley.size().y + 3.0 + sub_galley.size().y + pad.y * 2.0;
    let rect =
        egui::Rect::from_min_size(pointer + egui::vec2(16.0, 14.0), egui::vec2(width, height));

    let border = egui::Color32::from_rgb(16, 185, 129);
    painter.rect_filled(
        rect,
        6.0,
        egui::Color32::from_rgba_unmultiplied(10, 24, 28, 240),
    );
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.5, border),
        egui::StrokeKind::Inside,
    );
    painter.galley(rect.min + pad, title_galley, egui::Color32::WHITE);
    painter.galley(
        rect.min + egui::vec2(pad.x, pad.y + 16.0),
        sub_galley,
        sub_col,
    );
}

/// Interactive floating HUD toolbar shown while 3D Terrain Sculpt Brush mode is active.
/// Works seamlessly on both iPad/Android touchscreens (tap buttons for Brush, Balik, Radius,
/// Pahat/Geser, Undo, Selesai) and Desktop (mouse + keyboard shortcuts).
/// Returns its screen rect so touch input does not leak through to the 3D scene.
pub fn draw_terrain_sculpt_hud(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &mut AppState,
    sculpt: &mut TerrainSculptState,
) -> Option<egui::Rect> {
    let active_id = sculpt.active_terrain_id?;
    let is_mobile = crate::platform::IS_MOBILE;
    let btn_h = if is_mobile { 28.0 } else { 24.0 };

    let area_resp = egui::Area::new(egui::Id::new("twg_terrain_sculpt_hud"))
        .order(egui::Order::Foreground)
        .interactable(true)
        .constrain_to(clip_rect)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(egui::pos2(clip_rect.center().x, clip_rect.top() + 10.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(8, 28, 26, 240))
                .stroke(egui::Stroke::new(
                    1.3,
                    if sculpt.touch_pan_mode {
                        egui::Color32::from_rgb(56, 189, 248)
                    } else {
                        egui::Color32::from_rgb(16, 185, 129)
                    },
                ))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 5.0;

                        // Row 1: Title, elevation readout, 1-finger mode toggle, Undo, Selesai
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let effective_label = match (sculpt.brush, sculpt.invert_brush) {
                                (TerrainBrushKind::Raise, true) => "Turunkan (Balik)",
                                (TerrainBrushKind::Lower, true) => "Naikkan (Balik)",
                                (b, _) => b.label(),
                            };
                            ui.label(
                                egui::RichText::new(format!("PAHAT: {effective_label}"))
                                    .size(11.5)
                                    .strong()
                                    .color(egui::Color32::from_rgb(167, 243, 208)),
                            );

                            if let Some(pos) = sculpt.hover_world_pos {
                                ui.label(
                                    egui::RichText::new(format!("• {:.1}m", pos.y))
                                        .size(10.5)
                                        .color(egui::Color32::from_rgb(203, 213, 225)),
                                );
                            }

                            // 1-Finger Mode toggle: Pahat vs Geser Peta (essential on iPad & Android)
                            let pahat_btn = egui::Button::new(
                                egui::RichText::new("Pahat")
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if !sculpt.touch_pan_mode {
                                egui::Color32::from_rgb(5, 150, 105)
                            } else {
                                egui::Color32::from_rgb(30, 41, 59)
                            })
                            .min_size(egui::vec2(48.0, btn_h));
                            if ui
                                .add(pahat_btn)
                                .on_hover_text("1 jari drag untuk memahat permukaan terrain")
                                .clicked()
                            {
                                sculpt.touch_pan_mode = false;
                            }

                            let pan_btn = egui::Button::new(
                                egui::RichText::new("Geser")
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if sculpt.touch_pan_mode {
                                egui::Color32::from_rgb(2, 132, 199)
                            } else {
                                egui::Color32::from_rgb(30, 41, 59)
                            })
                            .min_size(egui::vec2(48.0, btn_h));
                            if ui
                                .add(pan_btn)
                                .on_hover_text("1 jari drag untuk menggeser kamera peta tanpa memahat")
                                .clicked()
                            {
                                sculpt.touch_pan_mode = true;
                                sculpt.touch_active_id = None;
                            }

                            let can_undo = sculpt.can_undo_for(active_id);
                            let undo_btn = egui::Button::new(
                                egui::RichText::new("Undo")
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if can_undo {
                                egui::Color32::from_rgb(51, 65, 85)
                            } else {
                                egui::Color32::from_rgb(24, 34, 53)
                            })
                            .min_size(egui::vec2(48.0, btn_h));
                            if ui
                                .add_enabled(can_undo, undo_btn)
                                .on_hover_text("Batalkan 1 langkah pahat terakhir (Ctrl+Z)")
                                .clicked()
                            {
                                sculpt.undo(state);
                            }

                            let done_btn = egui::Button::new(
                                egui::RichText::new("Selesai")
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(185, 28, 28))
                            .min_size(egui::vec2(58.0, btn_h));
                            if ui
                                .add(done_btn)
                                .on_hover_text("Keluar dari Mode Pahat Terrain (Esc)")
                                .clicked()
                            {
                                sculpt.stop();
                                state.status_banner = Some("Keluar dari Mode Pahat Terrain.".into());
                            }
                        });

                        // Row 2: Brush selector, Balik (Shift replacement), Radius -/+ ([/] replacement)
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            for (brush, short_lbl) in [
                                (TerrainBrushKind::Raise, "Naik"),
                                (TerrainBrushKind::Lower, "Turun"),
                                (TerrainBrushKind::Smooth, "Halus"),
                                (TerrainBrushKind::Flatten, "Rata"),
                            ] {
                                let active = sculpt.brush == brush;
                                let b = egui::Button::new(
                                    egui::RichText::new(short_lbl)
                                        .size(10.5)
                                        .strong()
                                        .color(if active {
                                            egui::Color32::WHITE
                                        } else {
                                            egui::Color32::from_rgb(203, 213, 225)
                                        }),
                                )
                                .fill(if active {
                                    egui::Color32::from_rgb(14, 116, 144)
                                } else {
                                    egui::Color32::from_rgb(28, 39, 58)
                                })
                                .min_size(egui::vec2(46.0, btn_h));
                                if ui.add(b).on_hover_text(brush.hint()).clicked() {
                                    sculpt.brush = brush;
                                    if !matches!(brush, TerrainBrushKind::Raise | TerrainBrushKind::Lower)
                                    {
                                        sculpt.invert_brush = false;
                                    }
                                    sculpt.touch_pan_mode = false;
                                }
                            }

                            // Balik toggle (replaces holding Shift on keyboard)
                            let can_invert =
                                matches!(sculpt.brush, TerrainBrushKind::Raise | TerrainBrushKind::Lower);
                            let inv_btn = egui::Button::new(
                                egui::RichText::new("Balik")
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if sculpt.invert_brush && can_invert {
                                egui::Color32::from_rgb(190, 24, 93)
                            } else {
                                egui::Color32::from_rgb(38, 49, 71)
                            })
                            .min_size(egui::vec2(46.0, btn_h));
                            if ui
                                .add_enabled(can_invert, inv_btn)
                                .on_hover_text("Balik arah pahat Naik <-> Turun (pengganti Shift)")
                                .clicked()
                            {
                                sculpt.invert_brush = !sculpt.invert_brush;
                            }

                            // Radius stepper (replaces [ and ] keys)
                            let minus_btn = egui::Button::new(
                                egui::RichText::new("-")
                                    .size(12.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(38, 49, 71))
                            .min_size(egui::vec2(26.0, btn_h));
                            if ui
                                .add(minus_btn)
                                .on_hover_text("Perkecil radius kuas ([)")
                                .clicked()
                            {
                                sculpt.radius_m = (sculpt.radius_m * 0.85).clamp(1.0, 150.0);
                            }

                            ui.label(
                                egui::RichText::new(format!("R {:.0}m", sculpt.radius_m))
                                    .size(10.5)
                                    .strong()
                                    .color(egui::Color32::from_rgb(186, 230, 253)),
                            );

                            let plus_btn = egui::Button::new(
                                egui::RichText::new("+")
                                    .size(12.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(38, 49, 71))
                            .min_size(egui::vec2(26.0, btn_h));
                            if ui
                                .add(plus_btn)
                                .on_hover_text("Perbesar radius kuas (])")
                                .clicked()
                            {
                                sculpt.radius_m = (sculpt.radius_m * 1.18).clamp(1.0, 150.0);
                            }
                        });

                        let hint = if is_mobile {
                            if sculpt.touch_pan_mode {
                                "Mode Geser: 1 jari geser peta • 2 jari zoom/putar/tilt"
                            } else {
                                "1 jari gosok terrain untuk memahat • 2 jari zoom/putar/tilt"
                            }
                        } else {
                            "Drag Kiri: Pahat • Shift/Balik: Balik • [/]: Radius • Ctrl+Z: Undo • Esc: Selesai"
                        };
                        ui.label(
                            egui::RichText::new(hint)
                                .size(9.5)
                                .color(egui::Color32::from_rgb(148, 163, 184)),
                        );
                    });
                });
        });

    Some(area_resp.response.rect)
}

/// Draws Play Skenario RTS marquee selection box and a compact bottom-center tactical status
/// & Mouse/Trackpad control hint pill.
pub fn draw_play_rts_overlay(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &AppState,
    playback: &PlaybackState,
    play_rts: &PlayRtsState,
) {
    if !playback.play_test_mode {
        return;
    }

    let painter = ctx
        .layer_painter(egui::LayerId::new(
            egui::Order::Middle,
            egui::Id::new("twg_play_rts_overlay"),
        ))
        .with_clip_rect(clip_rect);

    // 1. Marquee Box Selection rectangle
    if let Some((a, b)) = play_rts.marquee_drag {
        let rect = egui::Rect::from_two_pos(egui::pos2(a.x, a.y), egui::pos2(b.x, b.y))
            .intersect(clip_rect);
        if rect.width() >= 2.0 && rect.height() >= 2.0 {
            painter.rect_filled(
                rect,
                2.0,
                egui::Color32::from_rgba_unmultiplied(16, 185, 129, 40),
            );
            painter.rect_stroke(
                rect,
                2.0,
                egui::Stroke::new(1.5, egui::Color32::from_rgb(52, 211, 153)),
                egui::StrokeKind::Inside,
            );

            // Crisp tactical corner L-brackets
            let c_len = 8.0_f32.min(rect.width() * 0.35).min(rect.height() * 0.35);
            let corner_stroke = egui::Stroke::new(2.2, egui::Color32::from_rgb(167, 243, 208));
            let lt = rect.left_top();
            let rt = rect.right_top();
            let lb = rect.left_bottom();
            let rb = rect.right_bottom();
            painter.line_segment([lt, lt + egui::vec2(c_len, 0.0)], corner_stroke);
            painter.line_segment([lt, lt + egui::vec2(0.0, c_len)], corner_stroke);
            painter.line_segment([rt, rt + egui::vec2(-c_len, 0.0)], corner_stroke);
            painter.line_segment([rt, rt + egui::vec2(0.0, c_len)], corner_stroke);
            painter.line_segment([lb, lb + egui::vec2(c_len, 0.0)], corner_stroke);
            painter.line_segment([lb, lb + egui::vec2(0.0, -c_len)], corner_stroke);
            painter.line_segment([rb, rb + egui::vec2(-c_len, 0.0)], corner_stroke);
            painter.line_segment([rb, rb + egui::vec2(0.0, -c_len)], corner_stroke);
        }
    }

    // 2. Bottom-center RTS Selection / Controls Pill
    let (hint_text, border_col, text_col) = if let Some(gid) = play_rts.selected_gizmo_marker_id {
        let name = state
            .markers
            .iter()
            .find(|m| m.id == gid)
            .map(|m| m.name.as_str())
            .unwrap_or("Peralatan");
        (
            format!(
                "Peralatan: {name}  •  Drag panah X / Y (Alt) / Z atau lingkaran tengah (Free Move)  •  Esc batal"
            ),
            egui::Color32::from_rgba_unmultiplied(245, 158, 11, 210),
            egui::Color32::from_rgb(254, 240, 138),
        )
    } else if !play_rts.selected_unit_ids.is_empty() {
        let sel_cnt = play_rts.selected_unit_ids.len();
        let moving_cnt = play_rts
            .selected_unit_ids
            .iter()
            .filter(|uid| play_rts.unit_orders.get(uid).is_some_and(|o| o.moving))
            .count();
        let move_hint = if state.trackpad_mode {
            "Tap 2-Jari / Klik Kanan peta: Gerak Formasi"
        } else {
            "Klik Kanan peta: Gerak Formasi"
        };
        let detail = if moving_cnt > 0 {
            format!("{sel_cnt} Unit Terseleksi ({moving_cnt} bergerak)")
        } else {
            format!("{sel_cnt} Unit Terseleksi")
        };
        (
            format!("{detail}  •  {move_hint}  •  Shift+Klik: Tambah  •  Esc: Batal"),
            egui::Color32::from_rgba_unmultiplied(16, 185, 129, 215),
            egui::Color32::from_rgb(167, 243, 208),
        )
    } else if state.trackpad_mode {
        (
            "Trackpad: Drag Kiri = Box Select  •  Tap 2-Jari = Gerak  •  Scroll 2-Jari = Pan  •  Pinch = Zoom  •  Alt+Drag = Orbit"
                .to_string(),
            egui::Color32::from_rgba_unmultiplied(56, 189, 248, 165),
            egui::Color32::from_rgb(203, 213, 225),
        )
    } else {
        (
            "Drag Kiri = Box Select Unit  •  Klik Kanan = Gerak Formasi  •  Drag Tengah / Space+Kiri = Pan  •  Drag Kanan = Orbit"
                .to_string(),
            egui::Color32::from_rgba_unmultiplied(56, 189, 248, 165),
            egui::Color32::from_rgb(203, 213, 225),
        )
    };

    let font = egui::FontId::proportional(11.0);
    let galley = painter.layout_no_wrap(hint_text, font, text_col);
    let pad = egui::vec2(12.0, 5.0);
    let center = egui::pos2(clip_rect.center().x, clip_rect.bottom() - 18.0);
    let pill_rect = egui::Rect::from_center_size(center, galley.size() + pad * 2.0);
    painter.rect_filled(
        pill_rect,
        10.0,
        egui::Color32::from_rgba_unmultiplied(11, 18, 30, 222),
    );
    painter.rect_stroke(
        pill_rect,
        10.0,
        egui::Stroke::new(1.2, border_col),
        egui::StrokeKind::Inside,
    );
    painter.galley(pill_rect.min + pad, galley, text_col);
}

/// Floating compact bottom-right RTS Tactical Control Panel for **Play Skenario** & **Play Tactical**.
/// Lets the operator pick formation geometry, spacing density, movement speed preset/slider,
/// and quickly halt or reset RTS-controlled units (automatically hidden on read-only Layar Besar).
pub fn draw_play_rts_control_panel(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &AppState,
    playback: &PlaybackState,
    play_rts: &mut PlayRtsState,
    ws: &crate::net::ws_client::WsClientBridge,
) -> Option<egui::Rect> {
    if !playback.play_test_mode || state.is_big_screen() {
        return None;
    }

    use crate::scene::play_rts::RtsSpeedMode;
    use twg_shared::rts_nav::{RtsFormationKind, RtsFormationSpacing};

    let sel_cnt = play_rts.selected_unit_ids.len();
    let has_moving = play_rts.has_active_moving_units();
    let has_changes = play_rts.has_runtime_changes();

    let border_col = if sel_cnt > 0 {
        egui::Color32::from_rgba_unmultiplied(16, 185, 129, 210)
    } else {
        egui::Color32::from_rgba_unmultiplied(56, 189, 248, 165)
    };

    let area_resp = egui::Area::new(egui::Id::new("twg_play_rts_control_panel"))
        .order(egui::Order::Foreground)
        .interactable(true)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(egui::pos2(
            clip_rect.right() - 14.0,
            clip_rect.bottom() - 44.0,
        ))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(11, 18, 30, 234))
                .stroke(egui::Stroke::new(1.2, border_col))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    let panel_w = if play_rts.control_panel_collapsed {
                        182.0
                    } else {
                        262.0
                    };
                    ui.set_width(panel_w);

                    // Header row: Title + Selected Unit Badge + Collapse toggle
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("KONTROL RTS")
                                .size(10.5)
                                .strong()
                                .color(egui::Color32::from_rgb(167, 243, 208)),
                        );
                        let (badge_txt, badge_bg, badge_fg) = if sel_cnt > 0 {
                            (
                                format!("{sel_cnt} Unit"),
                                egui::Color32::from_rgb(6, 95, 70),
                                egui::Color32::from_rgb(167, 243, 208),
                            )
                        } else {
                            (
                                "Siap".to_string(),
                                egui::Color32::from_rgb(30, 41, 59),
                                egui::Color32::from_rgb(148, 163, 184),
                            )
                        };
                        egui::Frame::new()
                            .fill(badge_bg)
                            .corner_radius(4.0)
                            .inner_margin(egui::Margin::symmetric(5, 1))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(badge_txt)
                                        .size(9.5)
                                        .strong()
                                        .color(badge_fg),
                                );
                            });
                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                let (btn_rect, btn_resp) = ui.allocate_exact_size(
                                    egui::vec2(22.0, 18.0),
                                    egui::Sense::click(),
                                );
                                let hovered = btn_resp.hovered();
                                let bg_col = if hovered {
                                    egui::Color32::from_rgb(51, 65, 85)
                                } else {
                                    egui::Color32::from_rgb(30, 41, 59)
                                };
                                let border_c = if hovered {
                                    egui::Color32::from_rgb(125, 211, 252)
                                } else {
                                    egui::Color32::from_rgb(71, 85, 105)
                                };
                                let fg_col = if hovered {
                                    egui::Color32::WHITE
                                } else {
                                    egui::Color32::from_rgb(203, 213, 225)
                                };
                                let p = ui.painter();
                                p.rect_filled(btn_rect, 4.0, bg_col);
                                p.rect_stroke(
                                    btn_rect,
                                    4.0,
                                    egui::Stroke::new(1.0, border_c),
                                    egui::StrokeKind::Inside,
                                );
                                // Crisp vector chevron (no Unicode font glyph dependency)
                                let c = btn_rect.center();
                                let chevron = egui::Stroke::new(1.8, fg_col);
                                if play_rts.control_panel_collapsed {
                                    // Point up (^) to expand
                                    let left = egui::pos2(c.x - 4.2, c.y + 2.0);
                                    let tip = egui::pos2(c.x, c.y - 2.3);
                                    let right = egui::pos2(c.x + 4.2, c.y + 2.0);
                                    p.line_segment([left, tip], chevron);
                                    p.line_segment([tip, right], chevron);
                                } else {
                                    // Point down (v) to collapse
                                    let left = egui::pos2(c.x - 4.2, c.y - 2.0);
                                    let tip = egui::pos2(c.x, c.y + 2.3);
                                    let right = egui::pos2(c.x + 4.2, c.y - 2.0);
                                    p.line_segment([left, tip], chevron);
                                    p.line_segment([tip, right], chevron);
                                }
                                if btn_resp
                                    .on_hover_text(if play_rts.control_panel_collapsed {
                                        "Buka panel formasi & kecepatan RTS"
                                    } else {
                                        "Lipat panel RTS"
                                    })
                                    .clicked()
                                {
                                    play_rts.control_panel_collapsed =
                                        !play_rts.control_panel_collapsed;
                                }
                            },
                        );
                    });

                    if play_rts.control_panel_collapsed {
                        return;
                    }

                    ui.add_space(5.0);
                    ui.separator();
                    ui.add_space(4.0);

                    // 1. Formation Geometry (6 tactical modes in crisp 3x2 grid)
                    ui.label(
                        egui::RichText::new("Formasi Gerak:")
                            .size(10.0)
                            .strong()
                            .color(egui::Color32::from_rgb(186, 230, 253)),
                    );
                    ui.add_space(2.0);
                    for row in RtsFormationKind::ALL.chunks(3) {
                        ui.columns(3, |cols| {
                            for (i, &kind) in row.iter().enumerate() {
                                let sel = play_rts.formation_kind == kind;
                                let btn = egui::Button::new(
                                    egui::RichText::new(kind.label())
                                        .size(9.5)
                                        .strong()
                                        .color(if sel {
                                            egui::Color32::WHITE
                                        } else {
                                            egui::Color32::from_rgb(203, 213, 225)
                                        }),
                                )
                                .fill(if sel {
                                    egui::Color32::from_rgb(5, 150, 105)
                                } else {
                                    egui::Color32::from_rgb(24, 35, 52)
                                })
                                .min_size(egui::vec2(cols[i].available_width(), 22.0));
                                if cols[i].add(btn).clicked() {
                                    play_rts.formation_kind = kind;
                                    play_rts.pending_reformation = true;
                                }
                            }
                        });
                        ui.add_space(2.0);
                    }

                    ui.add_space(3.0);

                    // 2. Formation Spacing Density
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Jarak:")
                                .size(10.0)
                                .color(egui::Color32::from_rgb(148, 163, 184)),
                        );
                        ui.columns(3, |cols| {
                            for (i, &sp) in RtsFormationSpacing::ALL.iter().enumerate() {
                                let sel = play_rts.formation_spacing == sp;
                                let btn = egui::Button::new(
                                    egui::RichText::new(sp.label())
                                        .size(9.5)
                                        .color(if sel {
                                            egui::Color32::WHITE
                                        } else {
                                            egui::Color32::from_rgb(186, 200, 218)
                                        }),
                                )
                                .fill(if sel {
                                    egui::Color32::from_rgb(2, 132, 199)
                                } else {
                                    egui::Color32::from_rgb(24, 35, 52)
                                })
                                .min_size(egui::vec2(cols[i].available_width(), 20.0));
                                if cols[i].add(btn).clicked() {
                                    play_rts.formation_spacing = sp;
                                    play_rts.pending_reformation = true;
                                }
                            }
                        });
                    });

                    ui.add_space(5.0);
                    ui.separator();
                    ui.add_space(4.0);

                    // 3. Movement Speed Presets + Live Custom Slider
                    let eff_mps = play_rts.display_speed_mps(&state.markers);
                    let eff_kmh = eff_mps * 3.6;
                    let spd_header = if play_rts.speed_mode == RtsSpeedMode::Auto {
                        format!("Kecepatan: Auto ({eff_mps:.1} m/s ≈ {eff_kmh:.0} km/j)")
                    } else {
                        format!(
                            "Kecepatan: {} ({eff_mps:.1} m/s ≈ {eff_kmh:.0} km/j)",
                            play_rts.speed_mode.label()
                        )
                    };
                    ui.label(
                        egui::RichText::new(spd_header)
                            .size(10.0)
                            .strong()
                            .color(egui::Color32::from_rgb(253, 224, 71)),
                    );
                    ui.add_space(3.0);

                    let mut speed_changed = false;
                    ui.columns(5, |cols| {
                        for (i, &preset) in RtsSpeedMode::PRESETS.iter().enumerate() {
                            let sel = play_rts.speed_mode == preset;
                            let btn = egui::Button::new(
                                egui::RichText::new(preset.label())
                                    .size(9.0)
                                    .strong()
                                    .color(if sel {
                                        egui::Color32::WHITE
                                    } else {
                                        egui::Color32::from_rgb(203, 213, 225)
                                    }),
                            )
                            .fill(if sel {
                                egui::Color32::from_rgb(217, 119, 6)
                            } else {
                                egui::Color32::from_rgb(24, 35, 52)
                            })
                            .min_size(egui::vec2(cols[i].available_width(), 21.0));
                            if cols[i].add(btn).clicked() {
                                play_rts.speed_mode = preset;
                                if let Some(v) = preset.preset_mps() {
                                    play_rts.custom_speed_mps = v;
                                }
                                speed_changed = true;
                            }
                        }
                    });
                    ui.add_space(5.0);

                    let mut slider_val = eff_mps;
                    ui.scope(|ui| {
                        let vis = ui.visuals_mut();
                        vis.slider_trailing_fill = true;
                        vis.selection.bg_fill = egui::Color32::from_rgb(245, 158, 11);
                        vis.selection.stroke =
                            egui::Stroke::new(1.0, egui::Color32::from_rgb(253, 224, 71));
                        vis.widgets.inactive.bg_fill = egui::Color32::from_rgb(45, 62, 88);
                        vis.widgets.inactive.weak_bg_fill = egui::Color32::from_rgb(45, 62, 88);
                        vis.widgets.inactive.bg_stroke =
                            egui::Stroke::new(1.0, egui::Color32::from_rgb(100, 124, 156));
                        vis.widgets.inactive.fg_stroke =
                            egui::Stroke::new(2.0, egui::Color32::from_rgb(254, 243, 199));
                        vis.widgets.hovered.bg_fill = egui::Color32::from_rgb(64, 86, 118);
                        vis.widgets.hovered.bg_stroke =
                            egui::Stroke::new(1.2, egui::Color32::from_rgb(251, 191, 36));
                        vis.widgets.hovered.fg_stroke =
                            egui::Stroke::new(2.2, egui::Color32::WHITE);
                        vis.widgets.active.bg_fill = egui::Color32::from_rgb(245, 158, 11);
                        vis.widgets.active.bg_stroke =
                            egui::Stroke::new(1.4, egui::Color32::from_rgb(254, 240, 138));
                        vis.widgets.active.fg_stroke =
                            egui::Stroke::new(2.5, egui::Color32::WHITE);

                        ui.spacing_mut().slider_width = (panel_w - 72.0).max(120.0);
                        ui.spacing_mut().slider_rail_height = 7.0;
                        if ui
                            .add(
                                egui::Slider::new(&mut slider_val, 1.0..=40.0)
                                    .trailing_fill(true)
                                    .handle_shape(egui::style::HandleShape::Circle)
                                    .fixed_decimals(1)
                                    .suffix(" m/s"),
                            )
                            .changed()
                        {
                            play_rts.speed_mode = RtsSpeedMode::Custom;
                            play_rts.custom_speed_mps = slider_val;
                            speed_changed = true;
                        }
                    });
                    if speed_changed {
                        play_rts.sync_live_unit_speeds(&state.markers);
                    }

                    ui.add_space(5.0);
                    ui.separator();
                    ui.add_space(4.0);

                    // 4. Quick Action Row: Stop Moving Units & Reset RTS Positions
                    ui.columns(2, |cols| {
                        let stop_btn = egui::Button::new(
                            egui::RichText::new("⏹ Stop Unit")
                                .size(10.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(if has_moving {
                            egui::Color32::from_rgb(185, 28, 28)
                        } else {
                            egui::Color32::from_rgb(30, 41, 59)
                        })
                        .min_size(egui::vec2(cols[0].available_width(), 23.0));
                        if cols[0]
                            .add_enabled(has_moving, stop_btn)
                            .on_hover_text("Hentikan unit RTS yang sedang bergerak")
                            .clicked()
                        {
                            play_rts.stop_moving_units(state, ws);
                        }

                        let reset_btn = egui::Button::new(
                            egui::RichText::new("↺ Reset Posisi")
                                .size(10.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(if has_changes {
                            egui::Color32::from_rgb(51, 65, 85)
                        } else {
                            egui::Color32::from_rgb(30, 41, 59)
                        })
                        .min_size(egui::vec2(cols[1].available_width(), 23.0));
                        if cols[1]
                            .add_enabled(has_changes, reset_btn)
                            .on_hover_text("Kembalikan semua unit RTS ke posisi awal skenario")
                            .clicked()
                        {
                            play_rts.reset_positions();
                        }
                    });
                });
        });
    Some(area_resp.response.rect)
}

/// Floating tablet/touch control bar for Play Skenario / Tactical Live (iPad & Android Tablet).
/// Provides 1-tap toggles for Pan (`Geser`), Marquee multi-select (`Kotak Pilih`),
/// additive multi-select (`+ Multi`), and `Lepas` (deselect), plus live action hints.
pub fn draw_play_rts_touch_bar(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &AppState,
    playback: &PlaybackState,
    play_rts: &mut PlayRtsState,
) -> Option<egui::Rect> {
    if !crate::platform::IS_MOBILE || !playback.play_test_mode || state.is_big_screen() {
        return None;
    }

    let sel_units = play_rts.selected_unit_ids.len();
    let has_gizmo = play_rts.selected_gizmo_marker_id.is_some();
    let total_sel = sel_units + usize::from(has_gizmo);

    let area_resp = egui::Area::new(egui::Id::new("twg_play_rts_touch_bar"))
        .order(egui::Order::Foreground)
        .interactable(true)
        .pivot(egui::Align2::LEFT_BOTTOM)
        .fixed_pos(egui::pos2(clip_rect.left() + 12.0, clip_rect.bottom() - 44.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(11, 18, 30, 236))
                .stroke(egui::Stroke::new(
                    1.2,
                    if play_rts.touch_box_select_mode {
                        egui::Color32::from_rgb(16, 185, 129)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(56, 189, 248, 175)
                    },
                ))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;

                        let pan_active = !play_rts.touch_box_select_mode;
                        let pan_btn = egui::Button::new(
                            egui::RichText::new("Geser")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(if pan_active {
                            egui::Color32::from_rgb(14, 116, 144)
                        } else {
                            egui::Color32::from_rgb(30, 41, 59)
                        })
                        .min_size(egui::vec2(58.0, 30.0));
                        if ui.add(pan_btn).clicked() {
                            play_rts.touch_box_select_mode = false;
                        }

                        let box_btn = egui::Button::new(
                            egui::RichText::new("Kotak Pilih")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(if play_rts.touch_box_select_mode {
                            egui::Color32::from_rgb(5, 150, 105)
                        } else {
                            egui::Color32::from_rgb(30, 41, 59)
                        })
                        .min_size(egui::vec2(86.0, 30.0));
                        if ui.add(box_btn).clicked() {
                            play_rts.touch_box_select_mode = !play_rts.touch_box_select_mode;
                        }

                        let multi_btn = egui::Button::new(
                            egui::RichText::new("+ Multi")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(if play_rts.touch_multi_select_mode {
                            egui::Color32::from_rgb(124, 58, 237)
                        } else {
                            egui::Color32::from_rgb(30, 41, 59)
                        })
                        .min_size(egui::vec2(66.0, 30.0));
                        if ui.add(multi_btn).clicked() {
                            play_rts.touch_multi_select_mode = !play_rts.touch_multi_select_mode;
                        }

                        if total_sel > 0 {
                            let desel_btn = egui::Button::new(
                                egui::RichText::new(format!("Lepas ({total_sel})"))
                                    .size(11.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(185, 28, 28))
                            .min_size(egui::vec2(78.0, 30.0));
                            if ui.add(desel_btn).clicked() {
                                play_rts.clear_selection();
                                play_rts.touch_multi_select_mode = false;
                            }
                        }

                        let hint = if play_rts.touch_box_select_mode {
                            "Seret 1 jari buat kotak pilih"
                        } else if sel_units > 0 && !play_rts.touch_multi_select_mode {
                            "Tap peta / tahan = Jalan"
                        } else if play_rts.touch_multi_select_mode {
                            "Tap unit untuk tambah/lepas"
                        } else if has_gizmo {
                            "Seret panah Gizmo 3D"
                        } else {
                            "Tap unit untuk pilih"
                        };
                        ui.label(
                            egui::RichText::new(hint)
                                .size(10.5)
                                .color(egui::Color32::from_rgb(186, 230, 253)),
                        );
                    });
                });
        });

    Some(area_resp.response.rect)
}

/// Floating Plot Editor action toolbar (bottom-center of 3D viewport):
/// - Shows Tap-to-Place banner (`Taruh di Peta` + `Batal`) whenever placement is armed
/// - Shows Drawing Controls (`Undo`, `Selesai`, `Batal`) for Free Polygon, Ground Polygon,
///   Route, Plot Line, Traffic Lanes, Water/Disaster paths, etc. (replaces Enter/Backspace/Esc)
/// - Shows `Selesai` / `Batal` for Pick/Place/Measure and add-point modes
/// - Shows a 1-tap `Lepas Pilihan` pill on mobile when an entity is selected in transform mode
pub fn draw_editor_touch_bar(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &mut AppState,
    playback: &PlaybackState,
    poly_edit: &mut crate::scene::polygon_edit::PolygonEditState,
    route_edit: &mut crate::scene::route_edit::RouteEditState,
    api: &crate::net::client::ApiClientBridge,
) -> Option<egui::Rect> {
    if playback.play_test_mode || state.is_big_screen() {
        return None;
    }

    use crate::state::ToolMode;

    let placing_label: Option<String> = state
        .placing_catalog_entry
        .as_ref()
        .map(|e| e.name.clone())
        .or_else(|| state.placing_basic_mesh.map(|s| s.label().to_string()))
        .or_else(|| state.placing_terrain_preset.map(|p| p.label().to_string()));

    let is_draft_draw = state.tool_mode.is_draft_drawing_tool();
    let is_other_tool = !state.tool_mode.is_transform_tool() && !is_draft_draw;
    let is_add_vertex_mode = route_edit.add_point_on_map_mode || poly_edit.add_point_on_map_mode;
    let has_selection = state.selected != crate::state::SelectedEntity::None;

    let should_show = placing_label.is_some()
        || is_draft_draw
        || is_other_tool
        || is_add_vertex_mode
        || (crate::platform::IS_MOBILE && has_selection);

    if !should_show {
        return None;
    }

    let area_resp = egui::Area::new(egui::Id::new("twg_editor_touch_bar"))
        .order(egui::Order::Foreground)
        .interactable(true)
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(clip_rect.center().x, clip_rect.bottom() - 14.0))
        .show(ctx, |ui| {
            let accent = if placing_label.is_some() || is_draft_draw || is_add_vertex_mode {
                egui::Color32::from_rgb(16, 185, 129)
            } else if is_other_tool {
                egui::Color32::from_rgb(245, 158, 11)
            } else {
                egui::Color32::from_rgba_unmultiplied(56, 189, 248, 175)
            };

            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(11, 18, 30, 240))
                .stroke(egui::Stroke::new(1.3, accent))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 7.0;
                        if let Some(name) = placing_label {
                            ui.label(
                                egui::RichText::new(format!(
                                    "Tap peta untuk taruh '{name}' • Geser 1 jari = Peta"
                                ))
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::from_rgb(167, 243, 208)),
                            );
                            let cancel_btn = egui::Button::new(
                                egui::RichText::new("Batal")
                                    .size(11.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(185, 28, 28))
                            .min_size(egui::vec2(60.0, 28.0));
                            if ui.add(cancel_btn).clicked() {
                                state.placing_catalog_entry = None;
                                state.placing_basic_mesh = None;
                                state.placing_terrain_preset = None;
                            }
                        } else if is_draft_draw {
                            let pt_count = state.draft_points_lnglat.len();
                            let min_pts = state.tool_mode.draft_min_points();
                            let can_finish = pt_count >= min_pts;

                            ui.label(
                                egui::RichText::new(format!(
                                    "{} ({pt_count} titik)",
                                    state.tool_mode.label()
                                ))
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::from_rgb(167, 243, 208)),
                            );
                            ui.label(
                                egui::RichText::new("Tap = titik • Geser = peta")
                                    .size(10.5)
                                    .color(egui::Color32::from_rgb(148, 163, 184)),
                            );

                            let undo_btn = egui::Button::new(
                                egui::RichText::new("Undo")
                                    .size(11.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if pt_count > 0 {
                                egui::Color32::from_rgb(51, 65, 85)
                            } else {
                                egui::Color32::from_rgb(24, 34, 53)
                            })
                            .min_size(egui::vec2(56.0, 28.0));
                            if ui.add_enabled(pt_count > 0, undo_btn).clicked() {
                                state.draft_points_lnglat.pop();
                            }

                            let finish_btn = egui::Button::new(
                                egui::RichText::new("Selesai")
                                    .size(11.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(if can_finish {
                                egui::Color32::from_rgb(5, 150, 105)
                            } else {
                                egui::Color32::from_rgb(30, 41, 59)
                            })
                            .min_size(egui::vec2(68.0, 28.0));
                            if ui
                                .add_enabled(can_finish, finish_btn)
                                .on_disabled_hover_text(format!("Minimal {min_pts} titik"))
                                .clicked()
                            {
                                crate::scene::markers::finish_active_draft(state, api);
                            }

                            let cancel_btn = egui::Button::new(
                                egui::RichText::new("Batal")
                                    .size(11.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(185, 28, 28))
                            .min_size(egui::vec2(58.0, 28.0));
                            if ui.add(cancel_btn).clicked() {
                                crate::scene::markers::cancel_active_tool_mode(state);
                            }
                        } else if is_add_vertex_mode {
                            let label = if route_edit.add_point_on_map_mode {
                                "Mode Tambah Titik Rute: Tap peta • Geser = Peta"
                            } else {
                                "Mode Tambah Titik Polygon: Tap peta • Geser = Peta"
                            };
                            ui.label(
                                egui::RichText::new(label)
                                    .size(11.5)
                                    .strong()
                                    .color(egui::Color32::from_rgb(167, 243, 208)),
                            );
                            let done_btn = egui::Button::new(
                                egui::RichText::new("Selesai")
                                    .size(11.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(5, 150, 105))
                            .min_size(egui::vec2(68.0, 28.0));
                            if ui.add(done_btn).clicked() {
                                route_edit.add_point_on_map_mode = false;
                                poly_edit.add_point_on_map_mode = false;
                            }
                        } else if is_other_tool {
                            let is_multi_pick = matches!(
                                state.tool_mode,
                                ToolMode::PickRouteMarker
                                    | ToolMode::PickSpawnHideMarker
                                    | ToolMode::PickWaterObject
                                    | ToolMode::PickTsunamiObject
                                    | ToolMode::PickLandslideObject
                                    | ToolMode::AddCameraCinematicPoint
                                    | ToolMode::PlaceTrafficLight
                            );
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} • Tap peta/objek • Geser = peta",
                                    state.tool_mode.label()
                                ))
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::from_rgb(253, 230, 138)),
                            );
                            if is_multi_pick {
                                let done_btn = egui::Button::new(
                                    egui::RichText::new("Selesai")
                                        .size(11.0)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                )
                                .fill(egui::Color32::from_rgb(5, 150, 105))
                                .min_size(egui::vec2(68.0, 28.0));
                                if ui.add(done_btn).clicked() {
                                    crate::scene::markers::cancel_active_tool_mode(state);
                                }
                            } else {
                                let cancel_btn = egui::Button::new(
                                    egui::RichText::new("Batal")
                                        .size(11.0)
                                        .strong()
                                        .color(egui::Color32::WHITE),
                                )
                                .fill(egui::Color32::from_rgb(185, 28, 28))
                                .min_size(egui::vec2(60.0, 28.0));
                                if ui.add(cancel_btn).clicked() {
                                    crate::scene::markers::cancel_active_tool_mode(state);
                                }
                            }
                        } else if has_selection {
                            ui.label(
                                egui::RichText::new("Seret panah Gizmo atau tap peta kosong")
                                    .size(11.0)
                                    .color(egui::Color32::from_rgb(186, 230, 253)),
                            );
                            let desel_btn = egui::Button::new(
                                egui::RichText::new("Lepas Pilihan")
                                    .size(11.0)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(185, 28, 28))
                            .min_size(egui::vec2(96.0, 28.0));
                            if ui.add(desel_btn).clicked() {
                                state.selected = crate::state::SelectedEntity::None;
                                state.selected_traffic_light = None;
                                state.selected_gate_barrier = None;
                            }
                        }
                    });
                });
        });

    Some(area_resp.response.rect)
}

/// Draws the rotating **North Compass (Utara)** and realtime camera/performance telemetry
/// (**FPS**, **Zoom**, **Pitch**, **Bearing**) on **Layar Besar** and **Play Skenario Tactical**.
/// When `interactive` is true (Play Skenario Tactical), clicking the compass snaps Bearing to 0° (North).
pub fn draw_compass_and_telemetry_hud(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &AppState,
    tcam: &mut TacticalCamera,
    camera: &Camera,
    interactive: bool,
) {
    let viewport_h = camera
        .logical_viewport_rect()
        .map(|r| r.height())
        .unwrap_or(clip_rect.height())
        .max(200.0);
    let zoom = tcam.current_zoom(viewport_h, state.geo_anchor.cos_lat);
    let pitch = tcam.smooth_pitch;
    let bearing = tcam.smooth_bearing.rem_euclid(360.0);
    let fps = state.smoothed_fps;

    let top_extra = if state.is_big_screen() {
        crate::branding::layar_besar_compass_top_offset(ctx)
    } else {
        0.0
    };
    let hud_pos = egui::pos2(clip_rect.right() - 188.0, clip_rect.top() + 14.0 + top_extra);

    egui::Area::new(egui::Id::new("twg_compass_telemetry_hud"))
        .order(egui::Order::Foreground)
        .interactable(interactive)
        .fixed_pos(hud_pos)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(10, 16, 28, 224))
                .stroke(egui::Stroke::new(
                    1.2,
                    egui::Color32::from_rgba_unmultiplied(56, 189, 248, 175),
                ))
                .corner_radius(10.0)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;

                        // 1. Rotating North Compass Dial
                        let dial_size = 62.0_f32;
                        let sense = if interactive {
                            egui::Sense::click()
                        } else {
                            egui::Sense::hover()
                        };
                        let (rect, resp) =
                            ui.allocate_exact_size(egui::vec2(dial_size, dial_size), sense);
                        let p = ui.painter();
                        let c = rect.center();
                        let r = dial_size * 0.46;

                        p.circle_filled(
                            c,
                            r + 1.0,
                            egui::Color32::from_rgba_unmultiplied(15, 23, 42, 240),
                        );
                        p.circle_stroke(
                            c,
                            r,
                            egui::Stroke::new(
                                1.5,
                                if interactive && resp.hovered() {
                                    egui::Color32::from_rgb(253, 224, 71)
                                } else {
                                    egui::Color32::from_rgb(71, 85, 105)
                                },
                            ),
                        );

                        // Rotating cardinal ticks (angle = -bearing so Bearing=0° puts North at top)
                        let north_rad = -bearing.to_radians();
                        let rot_vec = |ang: f32, len: f32| -> egui::Vec2 {
                            egui::vec2(ang.sin() * len, -ang.cos() * len)
                        };

                        for k in 0..8 {
                            let a = north_rad + (k as f32) * std::f32::consts::FRAC_PI_4;
                            let is_cardinal = k % 2 == 0;
                            let inner_r = if is_cardinal { r * 0.76 } else { r * 0.85 };
                            let col = if k == 0 {
                                egui::Color32::from_rgb(248, 113, 113)
                            } else if is_cardinal {
                                egui::Color32::from_rgb(148, 163, 184)
                            } else {
                                egui::Color32::from_rgb(71, 85, 105)
                            };
                            p.line_segment(
                                [c + rot_vec(a, inner_r), c + rot_vec(a, r - 1.5)],
                                egui::Stroke::new(if is_cardinal { 1.4 } else { 1.0 }, col),
                            );
                        }

                        // North (Red) & South (Slate) diamond needle
                        let n_tip = c + rot_vec(north_rad, r * 0.72);
                        let s_tip = c - rot_vec(north_rad, r * 0.62);
                        let perp = egui::vec2(north_rad.cos(), north_rad.sin()) * 4.6;
                        p.add(egui::Shape::convex_polygon(
                            vec![n_tip, c + perp, c - perp],
                            egui::Color32::from_rgb(239, 68, 68),
                            egui::Stroke::NONE,
                        ));
                        p.add(egui::Shape::convex_polygon(
                            vec![s_tip, c + perp, c - perp],
                            egui::Color32::from_rgb(148, 163, 184),
                            egui::Stroke::NONE,
                        ));
                        p.circle_filled(c, 2.8, egui::Color32::WHITE);

                        // Crisp "U" (Utara) marker along the North direction
                        let u_pos = c + rot_vec(north_rad, r * 0.90);
                        p.circle_filled(
                            u_pos,
                            6.5,
                            egui::Color32::from_rgba_unmultiplied(15, 23, 42, 235),
                        );
                        p.text(
                            u_pos,
                            egui::Align2::CENTER_CENTER,
                            "U",
                            egui::FontId::proportional(9.5),
                            egui::Color32::from_rgb(248, 113, 113),
                        );

                        if interactive {
                            let resp = resp.on_hover_text(
                                "Kompas Utara — klik untuk mengembalikan arah kamera ke Utara (0°)",
                            );
                            if resp.clicked() {
                                tcam.bearing_deg = 0.0;
                            }
                        }

                        // 2. Telemetry Numeric Readouts: FPS, Zoom, Pitch, Bearing
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let fps_col = if fps >= 48.0 {
                                egui::Color32::from_rgb(74, 222, 128)
                            } else if fps >= 28.0 {
                                egui::Color32::from_rgb(250, 204, 21)
                            } else {
                                egui::Color32::from_rgb(248, 113, 113)
                            };
                            draw_telemetry_row(ui, "FPS", &format!("{:.0}", fps), fps_col);
                            draw_telemetry_row(
                                ui,
                                "Zoom",
                                &format!("{:.2}", zoom),
                                egui::Color32::from_rgb(125, 211, 252),
                            );
                            draw_telemetry_row(
                                ui,
                                "Pitch",
                                &format!("{:.1}°", pitch),
                                egui::Color32::from_rgb(226, 232, 240),
                            );
                            draw_telemetry_row(
                                ui,
                                "Bearing",
                                &format!("{:.1}°", bearing),
                                egui::Color32::from_rgb(253, 224, 71),
                            );
                        });
                    });
                });
        });
}

fn draw_telemetry_row(ui: &mut egui::Ui, label: &str, value: &str, value_col: egui::Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add_sized(
            [44.0, 14.0],
            egui::Label::new(
                egui::RichText::new(label)
                    .size(10.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            ),
        );
        ui.label(
            egui::RichText::new(value)
                .size(11.0)
                .strong()
                .monospace()
                .color(value_col),
        );
    });
}

/// Draws a crisp 3D-projected speech bubble above a speaking marker with drop shadow,
/// rounded background, colored border, optional speaker header, wrapped dialog text,
/// and a downward-pointing speech tail pointing straight toward `anchor_pos`.
#[allow(clippy::too_many_arguments)]
fn draw_speech_bubble(
    painter: &egui::Painter,
    clip_rect: egui::Rect,
    anchor_pos: egui::Pos2,
    speaker_name: Option<&str>,
    text: &str,
    text_color_hex: &str,
    bg_color_hex: &str,
    bg_opacity: f32,
    border_color_hex: &str,
    font_size: f32,
    max_width_px: f32,
    alpha: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 {
        return;
    }

    let parse_rgba = |hex: &str, op: f32| {
        let c = parse_hex_color(hex, 1.0).to_srgba();
        egui::Color32::from_rgba_unmultiplied(
            (c.red * 255.0) as u8,
            (c.green * 255.0) as u8,
            (c.blue * 255.0) as u8,
            ((op.clamp(0.0, 1.0) * a) * 255.0).round() as u8,
        )
    };

    let text_col = parse_rgba(text_color_hex, 1.0);
    let bg_col = parse_rgba(bg_color_hex, bg_opacity);
    let border_col = parse_rgba(border_color_hex, 0.95);
    let shadow_col = egui::Color32::from_rgba_unmultiplied(0, 0, 0, (110.0 * a) as u8);

    let wrap_w = max_width_px.clamp(140.0, 600.0);
    let body_font = egui::FontId::proportional(font_size.clamp(10.0, 36.0));
    let body_galley = painter.layout(text.to_string(), body_font, text_col, wrap_w);

    let header_galley = speaker_name.map(|name| {
        let hdr_font = egui::FontId::proportional((font_size * 0.84).clamp(9.5, 24.0));
        painter.layout(name.to_string(), hdr_font, border_col, wrap_w)
    });

    let pad_x = 12.0_f32;
    let pad_y = 8.0_f32;
    let header_gap = if header_galley.is_some() { 3.0 } else { 0.0 };
    let header_h = header_galley.as_ref().map(|g| g.size().y).unwrap_or(0.0);
    let header_w = header_galley.as_ref().map(|g| g.size().x).unwrap_or(0.0);

    let content_w = body_galley.size().x.max(header_w).max(40.0);
    let content_h = header_h + header_gap + body_galley.size().y;
    let box_w = content_w + pad_x * 2.0;
    let box_h = content_h + pad_y * 2.0;

    let tail_h = 11.0_f32;
    let tail_half_w = 8.0_f32;
    let tip_y = anchor_pos.y - 4.0;
    let box_bottom = tip_y - tail_h;
    let box_top = box_bottom - box_h;

    // Keep bubble inside viewport horizontally while keeping tail tip pointing at speaker
    let desired_left = anchor_pos.x - box_w * 0.5;
    let min_left = clip_rect.left() + 8.0;
    let max_left = (clip_rect.right() - 8.0 - box_w).max(min_left);
    let box_left = desired_left.clamp(min_left, max_left);
    let bubble_rect = egui::Rect::from_min_size(
        egui::pos2(box_left, box_top),
        egui::vec2(box_w, box_h),
    );

    let corner_r = 9.0_f32;
    let tail_base_x = anchor_pos
        .x
        .clamp(bubble_rect.left() + corner_r + tail_half_w, bubble_rect.right() - corner_r - tail_half_w);
    let tail_tip = egui::pos2(
        anchor_pos.x.clamp(clip_rect.left() + 6.0, clip_rect.right() - 6.0),
        tip_y,
    );
    let tail_left = egui::pos2(tail_base_x - tail_half_w, bubble_rect.bottom() - 1.0);
    let tail_right = egui::pos2(tail_base_x + tail_half_w, bubble_rect.bottom() - 1.0);

    // 1. Drop shadow
    painter.rect_filled(
        bubble_rect.translate(egui::vec2(0.0, 3.0)),
        corner_r,
        shadow_col,
    );

    // 2. Main bubble box + border
    painter.rect_filled(bubble_rect, corner_r, bg_col);
    painter.rect_stroke(
        bubble_rect,
        corner_r,
        egui::Stroke::new(1.6, border_col),
        egui::StrokeKind::Outside,
    );

    // 3. Seamless downward speech tail pointing at speaker's head
    painter.add(egui::Shape::convex_polygon(
        vec![tail_left, tail_right, tail_tip],
        bg_col,
        egui::Stroke::NONE,
    ));
    painter.line_segment([tail_left, tail_tip], egui::Stroke::new(1.6, border_col));
    painter.line_segment([tail_right, tail_tip], egui::Stroke::new(1.6, border_col));

    // 4. Speaker name header + wrapped dialog text
    let mut text_y = bubble_rect.top() + pad_y;
    if let Some(hg) = header_galley {
        painter.galley(egui::pos2(bubble_rect.left() + pad_x, text_y), hg, border_col);
        text_y += header_h + header_gap;
    }
    painter.galley(
        egui::pos2(bubble_rect.left() + pad_x, text_y),
        body_galley,
        text_col,
    );
}

/// Renders active broadcast-style **HUD Banners** (Title Card, Lower-Third, and Running Text / Ticker)
/// cleanly over the 3D viewport in Play Skenario, Layar Besar, and live Plot Editor preview.
pub fn draw_hud_banners(
    ctx: &egui::Context,
    clip_rect: egui::Rect,
    state: &AppState,
    playback: &PlaybackState,
    wall_time_sec: f64,
) {
    use twg_shared::hud_banner_anim::{
        HudBannerConfig, HudBannerEval, HudBannerPosition, HudBannerStyle, is_hud_banner_anim,
        parse_hud_banner_config,
    };

    let playback_active = playback.is_playback_active();
    let mut active_banners: Vec<(HudBannerConfig, HudBannerEval)> = Vec::new();

    if playback_active {
        for anim in &state.anims {
            if !is_hud_banner_anim(anim) || state.hidden_entity_ids.contains(&anim.id) {
                continue;
            }
            let status = playback.track_status(anim.id);
            if status != AnimRunStatus::Playing && status != AnimRunStatus::Paused {
                continue;
            }
            let elapsed = playback
                .tracks
                .get(&anim.id)
                .map(|t| t.distance_m)
                .unwrap_or(0.0);
            let cfg = parse_hud_banner_config(anim);
            let eval = cfg.evaluate_at(elapsed);
            if eval.visible {
                active_banners.push((cfg, eval));
            }
        }
    } else if let Some(edit_anim) = state.anim_edit.as_ref()
        && state.selected == crate::SelectedEntity::Anim(edit_anim.id)
        && is_hud_banner_anim(edit_anim)
        && !state.hidden_entity_ids.contains(&edit_anim.id)
    {
        let cfg = parse_hud_banner_config(edit_anim);
        let eval = cfg.preview_eval(wall_time_sec);
        if eval.visible {
            active_banners.push((cfg, eval));
        }
    }

    if active_banners.is_empty() {
        return;
    }

    let painter = ctx
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::new("twg_hud_banners"),
        ))
        .with_clip_rect(clip_rect);

    let has_running_text = active_banners
        .iter()
        .any(|(c, _)| c.style == HudBannerStyle::RunningText);
    let bottom_ticker_reserve = if has_running_text { 46.0 } else { 0.0 };

    let mut top_stack_y = clip_rect.top() + 26.0;
    let mut bottom_left_y = clip_rect.bottom() - 24.0 - bottom_ticker_reserve;
    let mut bottom_center_y = clip_rect.bottom() - 24.0 - bottom_ticker_reserve;
    let mut center_stack_offset = 0.0_f32;

    for (cfg, eval) in active_banners {
        let alpha = eval.alpha.clamp(0.0, 1.0);
        let slide = (1.0 - eval.enter_progress.clamp(0.0, 1.0)) * 18.0;

        let acc_s = parse_hex_color(&cfg.accent_color, 1.0).to_srgba();
        let bg_s = parse_hex_color(&cfg.bg_color, 1.0).to_srgba();
        let txt_s = parse_hex_color(&cfg.text_color, 1.0).to_srgba();

        let accent_col = egui::Color32::from_rgba_unmultiplied(
            (acc_s.red * 255.0) as u8,
            (acc_s.green * 255.0) as u8,
            (acc_s.blue * 255.0) as u8,
            (alpha * 255.0) as u8,
        );
        let bg_col = egui::Color32::from_rgba_unmultiplied(
            (bg_s.red * 255.0) as u8,
            (bg_s.green * 255.0) as u8,
            (bg_s.blue * 255.0) as u8,
            (alpha * cfg.bg_opacity * 255.0) as u8,
        );
        let text_col = egui::Color32::from_rgba_unmultiplied(
            (txt_s.red * 255.0) as u8,
            (txt_s.green * 255.0) as u8,
            (txt_s.blue * 255.0) as u8,
            (alpha * 255.0) as u8,
        );
        let sub_col = egui::Color32::from_rgba_unmultiplied(
            (txt_s.red * 215.0) as u8,
            (txt_s.green * 222.0) as u8,
            (txt_s.blue * 232.0) as u8,
            (alpha * 220.0) as u8,
        );
        let shadow_col = egui::Color32::from_rgba_unmultiplied(0, 0, 0, (alpha * 115.0) as u8);

        match cfg.style {
            HudBannerStyle::RunningText => {
                let bar_h = (36.0 * cfg.font_scale).clamp(28.0, 56.0);
                let bar_rect = egui::Rect::from_min_max(
                    egui::pos2(clip_rect.left(), clip_rect.bottom() - bar_h + slide),
                    egui::pos2(clip_rect.right(), clip_rect.bottom() + slide),
                );
                painter.rect_filled(bar_rect, 0.0, bg_col);
                painter.line_segment(
                    [bar_rect.left_top(), bar_rect.right_top()],
                    egui::Stroke::new(2.0, accent_col),
                );

                // Left label badge ("SITUASI LIVE")
                let badge_txt = if cfg.badge_text.trim().is_empty() {
                    "INFO".to_string()
                } else {
                    cfg.badge_text.trim().to_uppercase()
                };
                let badge_font = egui::FontId::proportional((12.5 * cfg.font_scale).clamp(10.0, 22.0));
                let badge_galley = painter.layout_no_wrap(
                    badge_txt,
                    badge_font,
                    egui::Color32::from_rgba_unmultiplied(10, 15, 25, (alpha * 255.0) as u8),
                );
                let badge_w = badge_galley.size().x + 22.0;
                let badge_rect = egui::Rect::from_min_size(
                    bar_rect.left_top(),
                    egui::vec2(badge_w, bar_h),
                );
                painter.rect_filled(badge_rect, 0.0, accent_col);
                painter.galley(
                    egui::pos2(
                        badge_rect.left() + 11.0,
                        badge_rect.center().y - badge_galley.size().y * 0.5,
                    ),
                    badge_galley,
                    egui::Color32::from_rgba_unmultiplied(10, 15, 25, (alpha * 255.0) as u8),
                );

                // Seamless horizontal scrolling text in the remainder of the bar
                let track_rect = egui::Rect::from_min_max(
                    egui::pos2(badge_rect.right() + 6.0, bar_rect.top()),
                    egui::pos2(bar_rect.right() - 8.0, bar_rect.bottom()),
                );
                if track_rect.width() > 40.0 {
                    let ticker_painter = painter.with_clip_rect(track_rect);
                    let font = egui::FontId::proportional((14.0 * cfg.font_scale).clamp(11.0, 24.0));
                    let item = format!("{}     •     ", cfg.ticker_text.trim());
                    let g = ticker_painter.layout_no_wrap(item.clone(), font.clone(), text_col);
                    let seg_w = g.size().x.max(120.0);
                    let offset = ((eval.scroll_sec * cfg.ticker_speed_px as f64) % (seg_w as f64)) as f32;
                    let text_y = track_rect.center().y - g.size().y * 0.5;
                    let mut x = track_rect.left() - offset;
                    while x < track_rect.right() {
                        let g_copy = ticker_painter.layout_no_wrap(item.clone(), font.clone(), text_col);
                        ticker_painter.galley(egui::pos2(x, text_y), g_copy, text_col);
                        x += seg_w;
                    }
                }
            }
            HudBannerStyle::TitleCard => {
                let max_w = (clip_rect.width() * 0.72).clamp(280.0, 720.0);
                let pad_x = 22.0;
                let pad_y = 14.0;
                let badge_font = egui::FontId::proportional((11.5 * cfg.font_scale).clamp(9.5, 20.0));
                let title_font = egui::FontId::proportional((21.0 * cfg.font_scale).clamp(14.0, 36.0));
                let sub_font = egui::FontId::proportional((13.0 * cfg.font_scale).clamp(10.5, 22.0));

                let badge_g = if !cfg.badge_text.trim().is_empty() {
                    Some(painter.layout_no_wrap(
                        cfg.badge_text.trim().to_uppercase(),
                        badge_font,
                        accent_col,
                    ))
                } else {
                    None
                };
                let title_g = if !cfg.title_text.trim().is_empty() {
                    Some(painter.layout(
                        cfg.title_text.trim().to_string(),
                        title_font,
                        text_col,
                        max_w - pad_x * 2.0,
                    ))
                } else {
                    None
                };
                let sub_g = if !cfg.subtitle_text.trim().is_empty() {
                    Some(painter.layout(
                        cfg.subtitle_text.trim().to_string(),
                        sub_font,
                        sub_col,
                        max_w - pad_x * 2.0,
                    ))
                } else {
                    None
                };

                let content_w = [
                    badge_g.as_ref().map(|g| g.size().x).unwrap_or(0.0),
                    title_g.as_ref().map(|g| g.size().x).unwrap_or(0.0),
                    sub_g.as_ref().map(|g| g.size().x).unwrap_or(0.0),
                ]
                .into_iter()
                .fold(220.0_f32, f32::max);
                let mut content_h = 0.0_f32;
                if let Some(g) = &badge_g {
                    content_h += g.size().y + 5.0;
                }
                if let Some(g) = &title_g {
                    content_h += g.size().y;
                }
                if let Some(g) = &sub_g {
                    content_h += 5.0 + g.size().y;
                }

                let box_w = (content_w + pad_x * 2.0).min(max_w);
                let box_h = content_h + pad_y * 2.0;

                let rect = match cfg.position {
                    HudBannerPosition::TopCenter => {
                        let r = egui::Rect::from_center_size(
                            egui::pos2(clip_rect.center().x, top_stack_y + box_h * 0.5 - slide),
                            egui::vec2(box_w, box_h),
                        );
                        top_stack_y += box_h + 10.0;
                        r
                    }
                    HudBannerPosition::Center => {
                        let r = egui::Rect::from_center_size(
                            egui::pos2(
                                clip_rect.center().x,
                                clip_rect.center().y + center_stack_offset - slide,
                            ),
                            egui::vec2(box_w, box_h),
                        );
                        center_stack_offset += box_h + 10.0;
                        r
                    }
                    HudBannerPosition::BottomLeft => {
                        let r = egui::Rect::from_min_size(
                            egui::pos2(clip_rect.left() + 24.0 - slide, bottom_left_y - box_h),
                            egui::vec2(box_w, box_h),
                        );
                        bottom_left_y -= box_h + 10.0;
                        r
                    }
                    HudBannerPosition::BottomCenter => {
                        let r = egui::Rect::from_center_size(
                            egui::pos2(
                                clip_rect.center().x,
                                bottom_center_y - box_h * 0.5 + slide,
                            ),
                            egui::vec2(box_w, box_h),
                        );
                        bottom_center_y -= box_h + 10.0;
                        r
                    }
                };

                painter.rect_filled(rect.translate(egui::vec2(0.0, 4.0)), 10.0, shadow_col);
                painter.rect_filled(rect, 10.0, bg_col);
                painter.rect_stroke(
                    rect,
                    10.0,
                    egui::Stroke::new(1.5, accent_col),
                    egui::StrokeKind::Inside,
                );
                // Top accent bar
                let accent_bar = egui::Rect::from_min_size(
                    rect.left_top() + egui::vec2(14.0, 0.0),
                    egui::vec2((rect.width() - 28.0).max(20.0), 3.5),
                );
                painter.rect_filled(accent_bar, 2.0, accent_col);

                let mut y = rect.top() + pad_y;
                if let Some(g) = badge_g {
                    let x = rect.center().x - g.size().x * 0.5;
                    let gh = g.size().y;
                    painter.galley(egui::pos2(x, y), g, accent_col);
                    y += gh + 5.0;
                }
                if let Some(g) = title_g {
                    let x = rect.center().x - g.size().x * 0.5;
                    let gh = g.size().y;
                    painter.galley(egui::pos2(x, y), g, text_col);
                    y += gh + 5.0;
                }
                if let Some(g) = sub_g {
                    let x = rect.center().x - g.size().x * 0.5;
                    painter.galley(egui::pos2(x, y), g, sub_col);
                }
            }
            HudBannerStyle::LowerThird => {
                let max_w = (clip_rect.width() * 0.56).clamp(250.0, 560.0);
                let pad_left = 18.0;
                let pad_right = 18.0;
                let pad_y = 10.0;
                let badge_font = egui::FontId::proportional((10.5 * cfg.font_scale).clamp(9.0, 18.0));
                let title_font = egui::FontId::proportional((16.5 * cfg.font_scale).clamp(12.5, 28.0));
                let sub_font = egui::FontId::proportional((12.0 * cfg.font_scale).clamp(10.0, 20.0));

                let badge_g = if !cfg.badge_text.trim().is_empty() {
                    Some(painter.layout_no_wrap(
                        cfg.badge_text.trim().to_uppercase(),
                        badge_font,
                        accent_col,
                    ))
                } else {
                    None
                };
                let title_g = if !cfg.title_text.trim().is_empty() {
                    Some(painter.layout(
                        cfg.title_text.trim().to_string(),
                        title_font,
                        text_col,
                        max_w - pad_left - pad_right,
                    ))
                } else {
                    None
                };
                let sub_g = if !cfg.subtitle_text.trim().is_empty() {
                    Some(painter.layout(
                        cfg.subtitle_text.trim().to_string(),
                        sub_font,
                        sub_col,
                        max_w - pad_left - pad_right,
                    ))
                } else {
                    None
                };

                let content_w = [
                    badge_g.as_ref().map(|g| g.size().x).unwrap_or(0.0),
                    title_g.as_ref().map(|g| g.size().x).unwrap_or(0.0),
                    sub_g.as_ref().map(|g| g.size().x).unwrap_or(0.0),
                ]
                .into_iter()
                .fold(180.0_f32, f32::max);
                let mut content_h = 0.0_f32;
                if let Some(g) = &badge_g {
                    content_h += g.size().y + 3.0;
                }
                if let Some(g) = &title_g {
                    content_h += g.size().y;
                }
                if let Some(g) = &sub_g {
                    content_h += 3.0 + g.size().y;
                }

                let box_w = (content_w + pad_left + pad_right).min(max_w);
                let box_h = content_h + pad_y * 2.0;

                let rect = match cfg.position {
                    HudBannerPosition::TopCenter => {
                        let r = egui::Rect::from_center_size(
                            egui::pos2(clip_rect.center().x, top_stack_y + box_h * 0.5 - slide),
                            egui::vec2(box_w, box_h),
                        );
                        top_stack_y += box_h + 10.0;
                        r
                    }
                    HudBannerPosition::Center => {
                        let r = egui::Rect::from_center_size(
                            egui::pos2(
                                clip_rect.center().x,
                                clip_rect.center().y + center_stack_offset - slide,
                            ),
                            egui::vec2(box_w, box_h),
                        );
                        center_stack_offset += box_h + 10.0;
                        r
                    }
                    HudBannerPosition::BottomCenter => {
                        let r = egui::Rect::from_center_size(
                            egui::pos2(
                                clip_rect.center().x,
                                bottom_center_y - box_h * 0.5 + slide,
                            ),
                            egui::vec2(box_w, box_h),
                        );
                        bottom_center_y -= box_h + 10.0;
                        r
                    }
                    HudBannerPosition::BottomLeft => {
                        let r = egui::Rect::from_min_size(
                            egui::pos2(clip_rect.left() + 24.0 - slide, bottom_left_y - box_h),
                            egui::vec2(box_w, box_h),
                        );
                        bottom_left_y -= box_h + 10.0;
                        r
                    }
                };

                painter.rect_filled(rect.translate(egui::vec2(0.0, 3.0)), 6.0, shadow_col);
                painter.rect_filled(rect, 6.0, bg_col);
                // Thick vertical broadcast accent bar on the left edge
                let left_bar = egui::Rect::from_min_size(
                    rect.left_top(),
                    egui::vec2(5.5, rect.height()),
                );
                painter.rect_filled(left_bar, 3.0, accent_col);

                let mut y = rect.top() + pad_y;
                let x = rect.left() + pad_left;
                if let Some(g) = badge_g {
                    let gh = g.size().y;
                    painter.galley(egui::pos2(x, y), g, accent_col);
                    y += gh + 3.0;
                }
                if let Some(g) = title_g {
                    let gh = g.size().y;
                    painter.galley(egui::pos2(x, y), g, text_col);
                    y += gh + 3.0;
                }
                if let Some(g) = sub_g {
                    painter.galley(egui::pos2(x, y), g, sub_col);
                }
            }
        }
    }
}

/// Renders a sleek BMKG-style live seismic alert HUD badge at top-center of the map viewport
/// whenever an Earthquake animation with `hud_alert_enabled` is playing.
pub fn draw_earthquake_hud(
    ctx: &egui::Context,
    center_rect: egui::Rect,
    earthquake_pool: &crate::scene::earthquake_fx::EarthquakeFxPool,
    wall_t: f32,
) {
    if earthquake_pool.active_hud_alerts.is_empty() {
        return;
    }
    let pulse = 0.5 + 0.5 * (wall_t * 7.0).sin();
    let area_y = center_rect.top() + 14.0;

    egui::Area::new(egui::Id::new("earthquake_seismic_hud"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(center_rect.center().x - 190.0, area_y))
        .interactable(false)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                for alert in &earthquake_pool.active_hud_alerts {
                    let border_col = if alert.is_aftershock {
                        egui::Color32::from_rgb(245, 158, 11)
                    } else {
                        let r = (210.0 + 45.0 * pulse) as u8;
                        let g = (42.0 + 36.0 * pulse) as u8;
                        egui::Color32::from_rgb(r, g, 42)
                    };
                    let badge_txt = if alert.is_aftershock {
                        "GEMPA SUSULAN"
                    } else {
                        "PERINGATAN GEMPA BUMI"
                    };
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(36, 12, 16, 232))
                        .stroke(egui::Stroke::new(1.6, border_col))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.set_min_width(340.0);
                            ui.horizontal(|ui| {
                                egui::Frame::new()
                                    .fill(border_col)
                                    .corner_radius(4.0)
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(format!("M {:.1}", alert.magnitude))
                                                .size(13.0)
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        );
                                    });
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!("{badge_txt}  •  {}", alert.name))
                                            .size(11.0)
                                            .strong()
                                            .color(egui::Color32::from_rgb(254, 226, 226)),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "Kedalaman {:.1} km  •  Radius {}  •  {}",
                                            alert.depth_km, alert.radius_label, alert.phase_label
                                        ))
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(252, 165, 165)),
                                    );
                                    // Live seismic tremor envelope meter bar
                                    let bar_w = 240.0_f32;
                                    let (bar_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(bar_w, 4.0),
                                        egui::Sense::hover(),
                                    );
                                    let p = ui.painter();
                                    p.rect_filled(
                                        bar_rect,
                                        2.0,
                                        egui::Color32::from_rgba_unmultiplied(90, 24, 30, 180),
                                    );
                                    let fill_w =
                                        (bar_w * alert.shake_intensity.clamp(0.0, 1.0)).max(2.0);
                                    p.rect_filled(
                                        egui::Rect::from_min_size(
                                            bar_rect.min,
                                            egui::vec2(fill_w, 4.0),
                                        ),
                                        2.0,
                                        border_col,
                                    );
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        });
}

/// Renders a sleek severe-weather HUD alert badge during Play / Preview for Strong Wind & Tornado animations.
pub fn draw_wind_hud(
    ctx: &egui::Context,
    center_rect: egui::Rect,
    wind_pool: &crate::scene::wind_fx::WindFxPool,
    has_quake_hud_above: bool,
    wall_t: f32,
) {
    if wind_pool.active_hud_alerts.is_empty() {
        return;
    }
    let pulse = 0.5 + 0.5 * (wall_t * 6.0).sin();
    let area_y = center_rect.top() + if has_quake_hud_above { 82.0 } else { 14.0 };

    egui::Area::new(egui::Id::new("wind_weather_hud"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(center_rect.center().x - 190.0, area_y))
        .interactable(false)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                for alert in &wind_pool.active_hud_alerts {
                    let border_col = if alert.is_tornado {
                        let r = (210.0 + 40.0 * pulse) as u8;
                        let g = (110.0 + 35.0 * pulse) as u8;
                        egui::Color32::from_rgb(r, g, 24)
                    } else {
                        egui::Color32::from_rgb(20, 184, 166)
                    };
                    let fill_col = if alert.is_tornado {
                        egui::Color32::from_rgba_unmultiplied(36, 20, 14, 232)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(12, 30, 38, 232)
                    };
                    egui::Frame::new()
                        .fill(fill_col)
                        .stroke(egui::Stroke::new(1.5, border_col))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.set_min_width(340.0);
                            ui.horizontal(|ui| {
                                egui::Frame::new()
                                    .fill(border_col)
                                    .corner_radius(4.0)
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{:.0} km/j",
                                                alert.speed_kmh
                                            ))
                                            .size(12.0)
                                            .strong()
                                            .color(egui::Color32::WHITE),
                                        );
                                    });
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{}  •  {}",
                                            alert.mode_tag, alert.name
                                        ))
                                        .size(11.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(226, 246, 250)),
                                    );
                                    ui.label(
                                        egui::RichText::new(&alert.detail_line)
                                            .size(10.0)
                                            .color(egui::Color32::from_rgb(165, 220, 230)),
                                    );
                                    let bar_w = 240.0_f32;
                                    let (bar_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(bar_w, 4.0),
                                        egui::Sense::hover(),
                                    );
                                    let p = ui.painter();
                                    p.rect_filled(
                                        bar_rect,
                                        2.0,
                                        egui::Color32::from_rgba_unmultiplied(24, 52, 62, 180),
                                    );
                                    let fill_w =
                                        (bar_w * alert.gust_level.clamp(0.0, 1.0)).max(2.0);
                                    p.rect_filled(
                                        egui::Rect::from_min_size(
                                            bar_rect.min,
                                            egui::vec2(fill_w, 4.0),
                                        ),
                                        2.0,
                                        border_col,
                                    );
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        });
}

/// Renders a sleek Tsunami Early Warning HUD badge during Play / Preview.
pub fn draw_tsunami_hud(
    ctx: &egui::Context,
    center_rect: egui::Rect,
    tsunami_pool: &crate::scene::tsunami_fx::TsunamiFxPool,
    prior_hud_slots: usize,
    wall_t: f32,
) {
    if tsunami_pool.active_hud_alerts.is_empty() {
        return;
    }
    let pulse = 0.5 + 0.5 * (wall_t * 6.5).sin();
    let area_y = center_rect.top() + 14.0 + (prior_hud_slots as f32) * 70.0;

    egui::Area::new(egui::Id::new("tsunami_warning_hud"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(center_rect.center().x - 195.0, area_y))
        .interactable(false)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                for alert in &tsunami_pool.active_hud_alerts {
                    let g = (165.0 + 48.0 * pulse) as u8;
                    let border_col = egui::Color32::from_rgb(14, g, 238);
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(8, 26, 44, 234))
                        .stroke(egui::Stroke::new(1.6, border_col))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.set_min_width(350.0);
                            ui.horizontal(|ui| {
                                egui::Frame::new()
                                    .fill(border_col)
                                    .corner_radius(4.0)
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{:.0} m",
                                                alert.wave_height_m
                                            ))
                                            .size(13.0)
                                            .strong()
                                            .color(egui::Color32::WHITE),
                                        );
                                    });
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "PERINGATAN TSUNAMI  •  {} (Gel. {}/{})",
                                            alert.name, alert.wave_num, alert.wave_total
                                        ))
                                        .size(11.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(207, 250, 254)),
                                    );
                                    let swept_str = if alert.swept_count > 0 {
                                        format!("  •  {} objek hanyut", alert.swept_count)
                                    } else {
                                        String::new()
                                    };
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{:.0} km/jam  •  {}{swept_str}",
                                            alert.speed_kmh, alert.phase_label
                                        ))
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(125, 211, 252)),
                                    );
                                    let bar_w = 246.0_f32;
                                    let (bar_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(bar_w, 4.0),
                                        egui::Sense::hover(),
                                    );
                                    let p = ui.painter();
                                    p.rect_filled(
                                        bar_rect,
                                        2.0,
                                        egui::Color32::from_rgba_unmultiplied(14, 48, 72, 185),
                                    );
                                    let fill_w =
                                        (bar_w * alert.surge_intensity.clamp(0.0, 1.0)).max(2.0);
                                    p.rect_filled(
                                        egui::Rect::from_min_size(
                                            bar_rect.min,
                                            egui::vec2(fill_w, 4.0),
                                        ),
                                        2.0,
                                        border_col,
                                    );
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        });
}

/// Top-center tactical status HUD for active Landslide animations during Play Skenario.
pub fn draw_landslide_hud(
    ctx: &egui::Context,
    center_rect: egui::Rect,
    landslide_pool: &crate::scene::landslide_fx::LandslideFxPool,
    prior_hud_slots: usize,
    wall_t: f32,
) {
    if landslide_pool.active_hud_alerts.is_empty() {
        return;
    }
    let pulse = 0.5 + 0.5 * (wall_t * 5.8).sin();
    let area_y = center_rect.top() + 14.0 + (prior_hud_slots as f32) * 70.0;

    egui::Area::new(egui::Id::new("landslide_warning_hud"))
        .order(egui::Order::Foreground)
        .fixed_pos(egui::pos2(center_rect.center().x - 195.0, area_y))
        .interactable(false)
        .show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                for alert in &landslide_pool.active_hud_alerts {
                    let g = (110.0 + 42.0 * pulse) as u8;
                    let border_col = egui::Color32::from_rgb(234, g, 42);
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgba_unmultiplied(38, 22, 12, 236))
                        .stroke(egui::Stroke::new(1.6, border_col))
                        .corner_radius(8.0)
                        .inner_margin(egui::Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.set_min_width(350.0);
                            ui.horizontal(|ui| {
                                egui::Frame::new()
                                    .fill(border_col)
                                    .corner_radius(4.0)
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{:.0} m",
                                                alert.drop_height_m
                                            ))
                                            .size(13.0)
                                            .strong()
                                            .color(egui::Color32::WHITE),
                                        );
                                    });
                                ui.add_space(4.0);
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "TANAH LONGSOR  •  {} ({})",
                                            alert.name, alert.preset_label
                                        ))
                                        .size(11.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(254, 215, 170)),
                                    );
                                    let obj_str = if alert.affected_count > 0 {
                                        format!("  •  {} objek terdampak", alert.affected_count)
                                    } else {
                                        String::new()
                                    };
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{}  •  Timbunan {:.1}m{obj_str}",
                                            alert.phase_label, alert.mound_thickness_m
                                        ))
                                        .size(10.0)
                                        .color(egui::Color32::from_rgb(253, 186, 116)),
                                    );
                                    let bar_w = 246.0_f32;
                                    let (bar_rect, _) = ui.allocate_exact_size(
                                        egui::vec2(bar_w, 4.0),
                                        egui::Sense::hover(),
                                    );
                                    let p = ui.painter();
                                    p.rect_filled(
                                        bar_rect,
                                        2.0,
                                        egui::Color32::from_rgba_unmultiplied(68, 36, 18, 185),
                                    );
                                    let fill_w =
                                        (bar_w * alert.intensity.clamp(0.0, 1.0)).max(2.0);
                                    p.rect_filled(
                                        egui::Rect::from_min_size(
                                            bar_rect.min,
                                            egui::vec2(fill_w, 4.0),
                                        ),
                                        2.0,
                                        border_col,
                                    );
                                });
                            });
                        });
                    ui.add_space(4.0);
                }
            });
        });
}
