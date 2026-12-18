use std::f32::consts::{PI, TAU};

use bevy::{prelude::*, window::PrimaryWindow};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    scene::terrain::{
        TerrainHeightCache, compute_terrain_heights, parse_terrain_config, write_terrain_config,
    },
    state::{AppScreen, AppState, PlaybackState, SelectedEntity, UiPointerState},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TerrainBrushKind {
    #[default]
    Raise,
    Lower,
    Smooth,
    Flatten,
}

impl TerrainBrushKind {
    pub const ALL: &'static [Self] = &[Self::Raise, Self::Lower, Self::Smooth, Self::Flatten];

    pub fn label(self) -> &'static str {
        match self {
            Self::Raise => "Naikkan",
            Self::Lower => "Turunkan",
            Self::Smooth => "Haluskan",
            Self::Flatten => "Ratakan",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Raise => "Angkat kontur tanah (Shift / tombol Balik untuk menurunkan)",
            Self::Lower => "Gali lembah/cekungan (Shift / tombol Balik untuk menaikkan)",
            Self::Smooth => "Haluskan puncak atau tepian tajam",
            Self::Flatten => "Ratakan area ke ketinggian titik klik/sentuh atau target manual",
        }
    }

    pub fn gizmo_color(self) -> Color {
        match self {
            Self::Raise => Color::srgb(0.16, 0.92, 0.56),
            Self::Lower => Color::srgb(0.96, 0.36, 0.48),
            Self::Smooth => Color::srgb(0.28, 0.78, 0.99),
            Self::Flatten => Color::srgb(0.98, 0.74, 0.16),
        }
    }
}

#[derive(Resource)]
pub struct TerrainSculptState {
    pub active_terrain_id: Option<Uuid>,
    pub brush: TerrainBrushKind,
    pub radius_m: f32,
    pub strength: f32,
    pub falloff: f32,
    /// Toggles Raise <-> Lower without holding Shift (essential for iPad / Android touchscreens).
    pub invert_brush: bool,
    /// On touchscreens, when `true`, 1-finger drag pans the map instead of sculpting.
    pub touch_pan_mode: bool,
    /// Active single-finger touch ID currently sculpting the terrain.
    pub touch_active_id: Option<u64>,
    pub flatten_use_custom: bool,
    pub flatten_custom_height_m: f32,
    pub stroke_flatten_target_local_y: Option<f32>,
    pub is_stroking: bool,
    pub hover_world_pos: Option<Vec3>,
    pub undo_stack: Vec<(Uuid, Vec<f32>)>,
}

impl Default for TerrainSculptState {
    fn default() -> Self {
        Self {
            active_terrain_id: None,
            brush: TerrainBrushKind::Raise,
            radius_m: 14.0,
            strength: 0.50,
            falloff: 0.65,
            invert_brush: false,
            touch_pan_mode: false,
            touch_active_id: None,
            flatten_use_custom: false,
            flatten_custom_height_m: 0.0,
            stroke_flatten_target_local_y: None,
            is_stroking: false,
            hover_world_pos: None,
            undo_stack: Vec::new(),
        }
    }
}

impl TerrainSculptState {
    pub fn is_active(&self) -> bool {
        self.active_terrain_id.is_some()
    }

    pub fn is_active_for(&self, id: Uuid) -> bool {
        self.active_terrain_id == Some(id)
    }

    pub fn stop(&mut self) {
        self.active_terrain_id = None;
        self.invert_brush = false;
        self.touch_pan_mode = false;
        self.touch_active_id = None;
        self.is_stroking = false;
        self.hover_world_pos = None;
        self.stroke_flatten_target_local_y = None;
    }

    pub fn can_undo_for(&self, id: Uuid) -> bool {
        self.undo_stack.iter().any(|(tid, _)| *tid == id)
    }

    pub fn push_undo(&mut self, id: Uuid, prev_offsets: Vec<f32>) {
        if self.undo_stack.len() >= 25 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push((id, prev_offsets));
    }

    pub fn undo(&mut self, state: &mut AppState) -> bool {
        let Some(active_id) = self.active_terrain_id else {
            return false;
        };
        let Some(pos) = self.undo_stack.iter().rposition(|(tid, _)| *tid == active_id) else {
            return false;
        };
        let (_, prev_offsets) = self.undo_stack.remove(pos);
        let Some(marker) = state.markers.iter_mut().find(|m| m.id == active_id) else {
            return false;
        };
        let Some(mut cfg) = parse_terrain_config(marker) else {
            return false;
        };
        cfg.sculpt_offsets = prev_offsets;
        write_terrain_config(marker, &cfg);
        let updated = marker.clone();
        if state.marker_edit.as_ref().is_some_and(|e| e.id == active_id) {
            state.marker_edit = Some(updated);
        }
        state.dirty_marker_ids.insert(active_id);
        state.status_banner = Some("Undo 1 langkah pahat terrain.".into());
        true
    }
}

fn brush_falloff_weight(dist: f32, radius: f32, falloff: f32) -> f32 {
    if dist >= radius || radius <= 1e-4 {
        return 0.0;
    }
    let t = (dist / radius).clamp(0.0, 1.0);
    let inner_flat = (1.0 - falloff.clamp(0.0, 1.0)).clamp(0.0, 0.98);
    if t <= inner_flat {
        return 1.0;
    }
    let u = ((t - inner_flat) / (1.0 - inner_flat)).clamp(0.0, 1.0);
    0.5 * (1.0 + (u * PI).cos())
}

fn finalize_sculpt_stroke(
    state: &mut AppState,
    sculpt: &mut TerrainSculptState,
    active_id: Uuid,
) {
    if !sculpt.is_stroking {
        return;
    }
    sculpt.is_stroking = false;
    sculpt.stroke_flatten_target_local_y = None;
    if let Some(marker) = state.markers.iter_mut().find(|m| m.id == active_id)
        && let Some(mut cfg) = parse_terrain_config(marker)
    {
        for v in &mut cfg.sculpt_offsets {
            *v = (*v * 1000.0).round() / 1000.0;
        }
        write_terrain_config(marker, &cfg);
        let updated = marker.clone();
        if state.marker_edit.as_ref().is_some_and(|e| e.id == active_id) {
            state.marker_edit = Some(updated);
        }
        state.dirty_marker_ids.insert(active_id);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn terrain_sculpt_system(
    time: Res<Time>,
    (keys, mouse_buttons, touches): (
        Res<ButtonInput<KeyCode>>,
        Res<ButtonInput<MouseButton>>,
        Res<Touches>,
    ),
    window: Single<&Window, With<PrimaryWindow>>,
    ui_state: Res<UiPointerState>,
    playback: Res<PlaybackState>,
    mut state: ResMut<AppState>,
    mut sculpt: ResMut<TerrainSculptState>,
    terrain_cache: Res<TerrainHeightCache>,
    cam_q: Query<(&Camera, &GlobalTransform), With<TacticalCamera>>,
    mut gizmos: Gizmos,
) {
    let Some(active_id) = sculpt.active_terrain_id else {
        return;
    };

    // Auto-exit Sculpt Mode if leaving Plot Editor, entering Play Mode, or deselecting this terrain
    let in_plot = state.screen == AppScreen::PlotSkenario
        && !playback.play_test_mode
        && !state.is_plot_import_preview_active();
    let still_selected = state.selected == SelectedEntity::Marker(active_id);
    let can_edit = state
        .markers
        .iter()
        .find(|m| m.id == active_id)
        .is_some_and(|m| state.can_edit_marker(m) && !state.is_marker_locked(m));
    if !in_plot || !still_selected || !can_edit {
        sculpt.stop();
        return;
    }

    // Hotkeys: Esc to exit sculpt mode, [ / ] to resize brush, Ctrl+Z to undo
    if !ui_state.wants_keyboard {
        if keys.just_pressed(KeyCode::Escape) {
            sculpt.stop();
            state.status_banner = Some("Keluar dari Mode Pahat Terrain.".into());
            return;
        }
        if keys.just_pressed(KeyCode::BracketLeft) {
            sculpt.radius_m = (sculpt.radius_m * 0.85).clamp(1.0, 150.0);
        }
        if keys.just_pressed(KeyCode::BracketRight) {
            sculpt.radius_m = (sculpt.radius_m * 1.18).clamp(1.0, 150.0);
        }
        let ctrl = keys.pressed(KeyCode::ControlLeft)
            || keys.pressed(KeyCode::ControlRight)
            || keys.pressed(KeyCode::SuperLeft)
            || keys.pressed(KeyCode::SuperRight);
        if ctrl && keys.just_pressed(KeyCode::KeyZ) {
            sculpt.undo(&mut state);
            return;
        }
    }

    let Ok((camera, cam_gtf)) = cam_q.single() else {
        return;
    };

    // Track single-finger touch stroke (iPad / Android):
    // Handled outside `!ui_state.wants_pointer` because bevy_egui reports `wants_pointer == true`
    // while idle after PointerGone; gated explicitly via `ui_state.touch_in_3d_viewport(pos)`.
    let touch_count = touches.iter().count();
    let mut active_touch_pos: Option<Vec2> = None;
    if touch_count >= 2 || sculpt.touch_pan_mode {
        // Multi-touch (pinch/twist/tilt) or explicit 1-finger pan mode -> yield to camera
        sculpt.touch_active_id = None;
    } else if touch_count == 1 {
        if sculpt.touch_active_id.is_none() {
            if let Some(t) = touches.iter_just_pressed().next() {
                if ui_state.touch_in_3d_viewport(t.position()) {
                    sculpt.touch_active_id = Some(t.id());
                }
            }
        }
        if let Some(tid) = sculpt.touch_active_id {
            if let Some(finger) = touches.get_pressed(tid) {
                active_touch_pos = Some(finger.position());
            } else {
                sculpt.touch_active_id = None;
            }
        }
    } else {
        sculpt.touch_active_id = None;
    }

    let mouse_left_down = mouse_buttons.pressed(MouseButton::Left);

    // Release stroke cleanly & quantize offsets to 3 decimals for compact JSON
    if !mouse_left_down && active_touch_pos.is_none() {
        finalize_sculpt_stroke(&mut state, &mut sculpt, active_id);
    }

    let (cursor_px, using_touch) = if let Some(tpos) = active_touch_pos {
        (tpos, true)
    } else {
        if ui_state.wants_pointer {
            sculpt.hover_world_pos = None;
            return;
        }
        let Some(mpos) = window.cursor_position() else {
            sculpt.hover_world_pos = None;
            return;
        };
        (mpos, false)
    };

    let Ok(ray) = camera.viewport_to_world(cam_gtf, cursor_px) else {
        sculpt.hover_world_pos = None;
        return;
    };
    let Some(hit_world) = terrain_cache.raycast_terrain(active_id, ray) else {
        sculpt.hover_world_pos = None;
        return;
    };
    sculpt.hover_world_pos = Some(hit_world);

    let shift_held = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let alt_held = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);
    let space_held = !ui_state.wants_keyboard && keys.pressed(KeyCode::Space);

    let inverted = shift_held ^ sculpt.invert_brush;
    let effective_brush = match (sculpt.brush, inverted) {
        (TerrainBrushKind::Raise, true) => TerrainBrushKind::Lower,
        (TerrainBrushKind::Lower, true) => TerrainBrushKind::Raise,
        (b, _) => b,
    };

    // Draw contour-draped 3D brush preview rings on top of the terrain surface
    if let Some(entry) = terrain_cache.entries.get(&active_id) {
        let col = effective_brush.gizmo_color();
        let inner_col = col.with_alpha(0.55);
        let r_outer = sculpt.radius_m;
        let r_inner = (sculpt.radius_m * (1.0 - sculpt.falloff * 0.72)).max(0.35);

        let draw_draped_ring = |gizmos: &mut Gizmos, r: f32, color: Color| {
            const SEGS: usize = 48;
            let mut prev: Option<Vec3> = None;
            let mut first: Option<Vec3> = None;
            for i in 0..SEGS {
                let a = (i as f32 / SEGS as f32) * TAU;
                let wx = hit_world.x + a.cos() * r;
                let wz = hit_world.z + a.sin() * r;
                let wy = entry
                    .sample_world_y(wx, wz)
                    .unwrap_or(hit_world.y)
                    + 0.14;
                let pt = Vec3::new(wx, wy, wz);
                if let Some(p) = prev {
                    gizmos.line(p, pt, color);
                } else {
                    first = Some(pt);
                }
                prev = Some(pt);
            }
            if let (Some(p), Some(f)) = (prev, first) {
                gizmos.line(p, f, color);
            }
        };

        draw_draped_ring(&mut gizmos, r_outer, col);
        if r_inner < r_outer * 0.92 {
            draw_draped_ring(&mut gizmos, r_inner, inner_col);
        }
        // Center indicator pin
        let pin_h = (sculpt.radius_m * 0.22).clamp(0.8, 6.0);
        gizmos.line(hit_world, hit_world + Vec3::Y * pin_h, Color::WHITE);
    }

    // Apply sculpt brush while Left Mouse Button is pressed (desktop) or 1-finger touch dragging (mobile)
    let apply_stroke =
        using_touch || (!sculpt.touch_pan_mode && !alt_held && !space_held && mouse_left_down);
    if apply_stroke {
        let Some(entry) = terrain_cache.entries.get(&active_id).cloned() else {
            return;
        };
        let Some(marker) = state.markers.iter_mut().find(|m| m.id == active_id) else {
            return;
        };
        let Some(mut cfg) = parse_terrain_config(marker) else {
            return;
        };
        cfg.ensure_sculpt_buffer();

        if !sculpt.is_stroking {
            sculpt.is_stroking = true;
            sculpt.push_undo(active_id, cfg.sculpt_offsets.clone());
            let (hlx, hlz) = entry.world_xz_to_local(hit_world.x, hit_world.z);
            sculpt.stroke_flatten_target_local_y = Some(if sculpt.flatten_use_custom {
                (sculpt.flatten_custom_height_m - marker.altitude as f32)
                    / (marker.scale_y as f32).abs().max(1e-4)
            } else {
                entry.sample_local_y(hlx, hlz).unwrap_or(0.0)
            });
        }

        let dt = time.delta_secs().clamp(0.004, 0.05);
        let res = cfg.clamped_res() as usize;
        let side = res + 1;
        let w = cfg.width_m.clamp(5.0, 2000.0);
        let d = cfg.depth_m.clamp(5.0, 2000.0);
        let half_w = w * 0.5;
        let half_d = d * 0.5;

        let (center_lx, center_lz) = entry.world_xz_to_local(hit_world.x, hit_world.z);
        let avg_xz_scale = ((entry.scale.x.abs() + entry.scale.z.abs()) * 0.5).max(1e-4);
        let local_radius = sculpt.radius_m / avg_xz_scale;
        let local_r_sq = local_radius * local_radius;

        let min_ix = (((center_lx - local_radius + half_w) / w) * res as f32)
            .floor()
            .max(0.0) as usize;
        let max_ix = (((center_lx + local_radius + half_w) / w) * res as f32)
            .ceil()
            .min(res as f32) as usize;
        let min_iz = (((center_lz - local_radius + half_d) / d) * res as f32)
            .floor()
            .max(0.0) as usize;
        let max_iz = (((center_lz + local_radius + half_d) / d) * res as f32)
            .ceil()
            .min(res as f32) as usize;

        let mut modified = false;
        match effective_brush {
            TerrainBrushKind::Raise | TerrainBrushKind::Lower => {
                let sign = if effective_brush == TerrainBrushKind::Raise {
                    1.0_f32
                } else {
                    -1.0_f32
                };
                let speed = (cfg.max_height_m.max(10.0) * 0.65) * sculpt.strength * dt;
                for iz in min_iz..=max_iz {
                    let lz = -half_d + (iz as f32 / res as f32) * d;
                    let dz = lz - center_lz;
                    for ix in min_ix..=max_ix {
                        let lx = -half_w + (ix as f32 / res as f32) * w;
                        let dx = lx - center_lx;
                        let dist_sq = dx * dx + dz * dz;
                        if dist_sq >= local_r_sq {
                            continue;
                        }
                        let weight = brush_falloff_weight(dist_sq.sqrt(), local_radius, sculpt.falloff);
                        if weight <= 1e-4 {
                            continue;
                        }
                        let idx = iz * side + ix;
                        cfg.sculpt_offsets[idx] =
                            (cfg.sculpt_offsets[idx] + sign * speed * weight).clamp(-300.0, 600.0);
                        modified = true;
                    }
                }
            }
            TerrainBrushKind::Smooth => {
                let total_h = compute_terrain_heights(&cfg);
                let base_h: Vec<f32> = total_h
                    .iter()
                    .zip(cfg.sculpt_offsets.iter())
                    .map(|(t, off)| t - off)
                    .collect();
                let rate = (sculpt.strength * 6.5 * dt).clamp(0.02, 0.85);
                for iz in min_iz..=max_iz {
                    let lz = -half_d + (iz as f32 / res as f32) * d;
                    let dz = lz - center_lz;
                    for ix in min_ix..=max_ix {
                        let lx = -half_w + (ix as f32 / res as f32) * w;
                        let dx = lx - center_lx;
                        let dist_sq = dx * dx + dz * dz;
                        if dist_sq >= local_r_sq {
                            continue;
                        }
                        let weight = brush_falloff_weight(dist_sq.sqrt(), local_radius, sculpt.falloff);
                        if weight <= 1e-4 {
                            continue;
                        }
                        // 3x3 neighborhood average of total height
                        let mut sum = 0.0_f32;
                        let mut cnt = 0.0_f32;
                        for oz in -1_i32..=1 {
                            let nz = (iz as i32 + oz).clamp(0, res as i32) as usize;
                            for ox in -1_i32..=1 {
                                let nx = (ix as i32 + ox).clamp(0, res as i32) as usize;
                                sum += total_h[nz * side + nx];
                                cnt += 1.0;
                            }
                        }
                        let avg = sum / cnt;
                        let idx = iz * side + ix;
                        let target_total = total_h[idx] + (avg - total_h[idx]) * (rate * weight);
                        cfg.sculpt_offsets[idx] = (target_total - base_h[idx]).clamp(-300.0, 600.0);
                        modified = true;
                    }
                }
            }
            TerrainBrushKind::Flatten => {
                let target_y = sculpt.stroke_flatten_target_local_y.unwrap_or(0.0);
                let total_h = compute_terrain_heights(&cfg);
                let base_h: Vec<f32> = total_h
                    .iter()
                    .zip(cfg.sculpt_offsets.iter())
                    .map(|(t, off)| t - off)
                    .collect();
                let rate = (sculpt.strength * 8.5 * dt).clamp(0.03, 0.95);
                for iz in min_iz..=max_iz {
                    let lz = -half_d + (iz as f32 / res as f32) * d;
                    let dz = lz - center_lz;
                    for ix in min_ix..=max_ix {
                        let lx = -half_w + (ix as f32 / res as f32) * w;
                        let dx = lx - center_lx;
                        let dist_sq = dx * dx + dz * dz;
                        if dist_sq >= local_r_sq {
                            continue;
                        }
                        let weight = brush_falloff_weight(dist_sq.sqrt(), local_radius, sculpt.falloff);
                        if weight <= 1e-4 {
                            continue;
                        }
                        let idx = iz * side + ix;
                        let new_total = total_h[idx] + (target_y - total_h[idx]) * (rate * weight);
                        cfg.sculpt_offsets[idx] = (new_total - base_h[idx]).clamp(-300.0, 600.0);
                        modified = true;
                    }
                }
            }
        }

        if modified {
            write_terrain_config(marker, &cfg);
            let updated = marker.clone();
            if state.marker_edit.as_ref().is_some_and(|e| e.id == active_id) {
                state.marker_edit = Some(updated);
            }
            state.dirty_marker_ids.insert(active_id);
        }
    }
}
