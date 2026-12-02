use std::{
    collections::{HashMap, HashSet},
    f32::consts::TAU,
};

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use twg_shared::{
    environment_anim::{
        TsunamiAnimConfig, TsunamiEval, TsunamiSweepPose, TsunamiSweptObject, TsunamiWaveInstance,
        is_tsunami_anim, parse_tsunami_anim_config,
    },
    group_anim::collect_group_descendant_ids,
    models::{Anim, Marker},
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    scene::{
        playback::{MarkerPlaybackPose, MarkerTiltOverride, PlaybackOverrides},
        terrain::{TerrainHeightCache, is_terrain_marker},
    },
    state::{AnimRunStatus, AppState, PlaybackState, SelectedEntity},
};

#[derive(Component)]
pub struct TsunamiFxEntity;

#[derive(Debug, Clone)]
pub struct TsunamiHudAlert {
    pub name: String,
    pub wave_height_m: f64,
    pub speed_kmh: f64,
    pub wave_num: u32,
    pub wave_total: u32,
    pub phase_label: String,
    pub swept_count: usize,
    pub surge_intensity: f32,
}

struct TsunamiRig {
    water_entity: Entity,
    water_mesh: Handle<Mesh>,
    water_mat: Handle<StandardMaterial>,
    spray_entity: Entity,
    spray_mesh: Handle<Mesh>,
    spray_mat: Handle<StandardMaterial>,
    hazard_entity: Entity,
    hazard_mesh: Handle<Mesh>,
    hazard_mat: Handle<StandardMaterial>,
}

impl TsunamiRig {
    fn despawn(
        self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        commands.entity(self.water_entity).despawn();
        commands.entity(self.spray_entity).despawn();
        commands.entity(self.hazard_entity).despawn();
        meshes.remove(self.water_mesh.id());
        meshes.remove(self.spray_mesh.id());
        meshes.remove(self.hazard_mesh.id());
        materials.remove(self.water_mat.id());
        materials.remove(self.spray_mat.id());
        materials.remove(self.hazard_mat.id());
    }
}

const HUD_FINISH_LINGER_SEC: f32 = 4.0;

#[derive(Resource, Default)]
pub struct TsunamiFxPool {
    rigs: HashMap<Uuid, TsunamiRig>,
    pub shake_offset_local: Vec3,
    pub shake_roll_rad: f32,
    pub active_hud_alerts: Vec<TsunamiHudAlert>,
    finished_hud_elapsed: HashMap<Uuid, f32>,
}

#[inline]
fn hash_u32(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x as f32) / (u32::MAX as f32)
}

fn parse_hex_rgb(hex: &str, fallback: [f32; 3]) -> [f32; 3] {
    let s = hex.trim().trim_start_matches('#');
    if s.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&s[0..2], 16),
            u8::from_str_radix(&s[2..4], 16),
            u8::from_str_radix(&s[4..6], 16),
        )
    {
        return [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0];
    }
    fallback
}

#[inline]
fn empty_mesh() -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, Vec::<[f32; 3]>::new());
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, Vec::<[f32; 3]>::new());
    m.insert_attribute(Mesh::ATTRIBUTE_COLOR, Vec::<[f32; 4]>::new());
    m.insert_indices(Indices::U32(Vec::new()));
    m
}

/// Returns `true` if `marker` is eligible to be picked & sits inside the tsunami sweep corridor
/// defined by `anim.geom[0] -> anim.geom[1]` and `cfg.wavefront_width_m`.
/// Terrain 3D markers are always excluded, while any other 3D object (including light buildings/houses)
/// can be picked if it lies within the tsunami sweep corridor!
pub fn is_marker_inside_tsunami_corridor(
    state: &AppState,
    anim: &Anim,
    cfg: &TsunamiAnimConfig,
    marker: &Marker,
) -> bool {
    if is_terrain_marker(marker) || anim.geom.len() < 2 {
        return false;
    }
    let p0_arr = state
        .geo_anchor
        .lng_lat_alt_to_local(anim.geom[0][0], anim.geom[0][1], 0.0);
    let p1_arr = state
        .geo_anchor
        .lng_lat_alt_to_local(anim.geom[1][0], anim.geom[1][1], 0.0);
    let p0 = Vec2::new(p0_arr[0], p0_arr[2]);
    let p1 = Vec2::new(p1_arr[0], p1_arr[2]);
    let sweep_vec = p1 - p0;
    let sweep_len = sweep_vec.length();
    if sweep_len < 1.0 {
        return false;
    }
    let fwd = sweep_vec / sweep_len;
    let right = Vec2::new(-fwd.y, fwd.x);
    let half_w = (cfg.wavefront_width_m as f32 * 0.5).max(8.0);

    let m_arr = state
        .geo_anchor
        .lng_lat_alt_to_local(marker.lng, marker.lat, 0.0);
    let rel = Vec2::new(m_arr[0], m_arr[2]) - p0;
    let s_along = rel.dot(fwd);
    let s_lat = rel.dot(right);
    s_lat.abs() <= half_w && s_along >= -sweep_len * 0.04 && s_along <= sweep_len
}

/// Chooses an intuitive default sweep rotation pose when a 3D marker is first added to a Tsunami list.
pub fn default_pose_for_marker(marker: &Marker) -> TsunamiSweepPose {
    let text = format!(
        "{} {} {}",
        marker.category.to_lowercase(),
        marker.name.to_lowercase(),
        marker.model_path.to_lowercase()
    );
    const PERSON_KW: &[&str] = &[
        "personel", "orang", "polisi", "tni", "warga", "sar", "korban", "pasukan", "petugas",
        "human", "man", "woman", "soldier", "brimob", "polantas", "relawan",
    ];
    if PERSON_KW.iter().any(|k| text.contains(k)) {
        return TsunamiSweepPose::ReclineBack;
    }
    const BOAT_KW: &[&str] = &[
        "perahu", "kapal", "boat", "ship", "lcr", "karet", "jetski", "speed", "sekoci",
    ];
    if BOAT_KW.iter().any(|k| text.contains(k)) {
        return TsunamiSweepPose::FloatUpright;
    }
    TsunamiSweepPose::TiltSideways
}

/// Evaluates `(yaw_delta_deg, rot_x_delta_deg, rot_z_delta_deg, lift_offset_m)` for a swept object
/// according to its configured `TsunamiSweepPose`.
/// `impact_blend` transitions smoothly `0.0 -> 1.0` upon wave strike (or `1.0` during Editor pose preview).
#[allow(clippy::too_many_arguments)]
pub fn evaluate_sweep_pose_angles(
    entry: &TsunamiSweptObject,
    t_sec: f32,
    impact_blend: f32,
    active_flow: f32,
    is_floating: bool,
    h1: f32,
    h2: f32,
    h3: f32,
) -> (f64, f64, f64, f64) {
    let b = impact_blend.clamp(0.0, 1.0) as f64;
    let spin_dir = if h2 > 0.5 { 1.0_f64 } else { -1.0_f64 };
    let float_k = if is_floating { 1.0_f64 } else { 0.25_f64 };
    let sway1 = ((t_sec * (2.4 + 1.4 * h2) + h1 * TAU).sin() as f64) * float_k;
    let sway2 = ((t_sec * (2.9 + 1.2 * h3) + h2 * TAU).cos() as f64) * float_k;

    match entry.pose {
        TsunamiSweepPose::ReclineBack => {
            let yaw = spin_dir * ((t_sec as f64) * (14.0 + 18.0 * h1 as f64) * active_flow as f64).min(120.0) * b
                + sway2 * 6.0 * b;
            let rx = (-82.0 + sway1 * 7.0) * b;
            let rz = (sway2 * 9.0) * b;
            (yaw, rx, rz, 0.34 * b)
        }
        TsunamiSweepPose::FaceDown => {
            let yaw = spin_dir * ((t_sec as f64) * (14.0 + 18.0 * h1 as f64) * active_flow as f64).min(120.0) * b
                + sway1 * 6.0 * b;
            let rx = (84.0 + sway1 * 7.0) * b;
            let rz = (sway2 * 9.0) * b;
            (yaw, rx, rz, 0.34 * b)
        }
        TsunamiSweepPose::TiltSideways => {
            let yaw = spin_dir * ((t_sec as f64) * (20.0 + 24.0 * h1 as f64) * active_flow as f64).min(165.0) * b;
            let rx = (sway1 * 10.0) * b;
            let rz = (spin_dir * 42.0 + sway2 * 11.0) * b;
            (yaw, rx, rz, 0.20 * b)
        }
        TsunamiSweepPose::TumbleWild => {
            let rate = (active_flow as f64).max(0.35);
            let yaw = spin_dir * (t_sec as f64) * (58.0 + 35.0 * h1 as f64) * rate * b;
            let rx = (t_sec as f64) * (110.0 + 55.0 * h2 as f64) * rate * b;
            let rz = spin_dir * (t_sec as f64) * (135.0 + 60.0 * h3 as f64) * rate * b;
            (yaw, rx, rz, 0.38 * b)
        }
        TsunamiSweepPose::FloatUpright => {
            let yaw = spin_dir * ((t_sec as f64) * (10.0 + 14.0 * h1 as f64) * active_flow as f64).min(95.0) * b
                + sway1 * 5.0 * b;
            let rx = (sway1 * 7.5) * b;
            let rz = (sway2 * 9.0) * b;
            (yaw, rx, rz, 0.08 * b)
        }
        TsunamiSweepPose::Custom => {
            let yaw = entry.custom_rot_y * b + sway1 * 3.0 * b;
            let rx = entry.custom_rot_x * b + sway1 * 3.0 * b;
            let rz = entry.custom_rot_z * b + sway2 * 3.0 * b;
            let flat_factor = ((entry.custom_rot_x.abs().max(entry.custom_rot_z.abs())) / 90.0).clamp(0.0, 1.0);
            (yaw, rx, rz, 0.34 * flat_factor * b)
        }
    }
}

/// Evaluates tsunami object-sweeping physics ONLY for user-selected `cfg.swept_objects` that sit inside
/// the tsunami sweep corridor (Play / Editor Preview), PLUS live Plot-Editor pose preview when configuring
/// an object's rotation style!
pub fn apply_tsunami_object_sweeps(
    state: &AppState,
    playback: &PlaybackState,
    preview_scope: Option<&HashSet<Uuid>>,
    terrain_cache: &TerrainHeightCache,
    wall_t: f32,
    overrides: &mut PlaybackOverrides,
) {
    let is_editor_preview =
        !playback.play_test_mode && playback.editor_preview_anim_id.is_some();

    // Case 1: Live Plot-Editor Pose Preview for a single selected object when tweaking rotation style!
    if !playback.play_test_mode
        && !is_editor_preview
        && let Some((preview_aid, preview_mid)) = state.tsunami_pose_preview
        && state.selected == SelectedEntity::Anim(preview_aid)
        && let Some(anim) = state
            .anim_edit
            .as_ref()
            .filter(|a| a.id == preview_aid && is_tsunami_anim(a))
            .or_else(|| state.anims.iter().find(|a| a.id == preview_aid && is_tsunami_anim(a)))
    {
        let cfg = parse_tsunami_anim_config(anim);
        if let Some(entry) = cfg.swept_objects.iter().find(|o| o.marker_id == preview_mid)
            && let Some(marker) = state.markers.iter().find(|m| m.id == preview_mid)
        {
            let m_seed = (marker.id.as_u128() as u32) ^ 0x6c8e_9cf5;
            let h1 = hash_u32(m_seed + 7);
            let h2 = hash_u32(m_seed + 31);
            let h3 = hash_u32(m_seed + 79);
            let (yaw_d, rx_d, rz_d, lift) = evaluate_sweep_pose_angles(
                entry,
                wall_t,
                1.0,
                0.75,
                true,
                h1,
                h2,
                h3,
            );
            let bob = ((wall_t * 2.6).sin() * 0.08) as f64;
            let ground_y = terrain_cache
                .sample_height_at_lnglat(&state.geo_anchor, marker.lng, marker.lat)
                .unwrap_or(0.0);
            let base_alt = marker.altitude.max(ground_y);
            overrides.markers.insert(
                marker.id,
                MarkerPlaybackPose {
                    lng: marker.lng,
                    lat: marker.lat,
                    altitude: base_alt + lift + bob,
                    rot_y: (marker.rot_y + yaw_d).rem_euclid(360.0),
                    moving: false,
                    move_anim: Default::default(),
                },
            );
            overrides.marker_tilts.insert(
                marker.id,
                MarkerTiltOverride {
                    rot_x: marker.rot_x + rx_d,
                    rot_z: marker.rot_z + rz_d,
                },
            );
        }
        return;
    }

    if !playback.play_test_mode && !is_editor_preview {
        return;
    }

    // Case 2: Play Skenario / Editor Preview — sweep ONLY explicitly chosen `cfg.swept_objects` inside corridor!
    for anim in &state.anims {
        if !is_tsunami_anim(anim) || state.hidden_entity_ids.contains(&anim.id) {
            continue;
        }
        let cfg = parse_tsunami_anim_config(anim);
        if cfg.swept_objects.is_empty() || !cfg.has_playable_setup(anim) {
            continue;
        }
        let in_scope = preview_scope.is_none_or(|s| s.contains(&anim.id));
        if !in_scope {
            continue;
        }
        let Some(track) = playback.tracks.get(&anim.id) else {
            continue;
        };
        if !matches!(
            track.status,
            AnimRunStatus::Playing | AnimRunStatus::Paused | AnimRunStatus::Finished
        ) {
            continue;
        }
        if track.distance_m < cfg.delay_sec {
            continue;
        }

        let p0_arr = state
            .geo_anchor
            .lng_lat_alt_to_local(anim.geom[0][0], anim.geom[0][1], 0.0);
        let p1_arr = state
            .geo_anchor
            .lng_lat_alt_to_local(anim.geom[1][0], anim.geom[1][1], 0.0);
        let p0 = Vec2::new(p0_arr[0], p0_arr[2]);
        let p1 = Vec2::new(p1_arr[0], p1_arr[2]);
        let sweep_vec = p1 - p0;
        let sweep_len = sweep_vec.length().max(15.0);
        let fwd = sweep_vec / sweep_len;
        let right = Vec2::new(-fwd.y, fwd.x);
        let half_w = (cfg.wavefront_width_m as f32 * 0.5).max(8.0);

        let elapsed = (track.distance_m - cfg.delay_sec).max(0.0);
        let eval = cfg.evaluate_at(elapsed, sweep_len as f64);
        if eval.flood_reach_u <= 0.005 && eval.active_wave_count == 0 {
            continue;
        }

        let travel_sec = cfg.wave_travel_sec(sweep_len as f64) as f32;
        let wave_speed_mps = (sweep_len / travel_sec.max(0.5)).max(2.0);
        let flood_y = (cfg.flood_depth_m as f32) * eval.flood_depth_mult;
        let sweep_str = (cfg.sweep_strength as f32).clamp(0.2, 2.0);
        let wave1_u = if eval.surge_time_sec > 0.0 {
            (eval.surge_time_sec / travel_sec).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let max_reached_dist = wave1_u.max(eval.flood_reach_u) * sweep_len;

        for swept in &cfg.swept_objects {
            let Some(marker) = state.markers.iter().find(|m| m.id == swept.marker_id) else {
                continue;
            };
            if is_terrain_marker(marker)
                || !overrides.is_marker_visible(marker, playback.play_test_mode)
                || state.hidden_entity_ids.contains(&marker.id)
            {
                continue;
            }

            let (base_lng, base_lat, base_alt, base_rot_y) =
                if let Some(ov) = overrides.markers.get(&marker.id) {
                    (ov.lng, ov.lat, ov.altitude, ov.rot_y)
                } else {
                    (marker.lng, marker.lat, marker.altitude, marker.rot_y)
                };

            let m_local = state
                .geo_anchor
                .lng_lat_alt_to_local(base_lng, base_lat, base_alt);
            let m_xz = Vec2::new(m_local[0], m_local[2]);
            let rel = m_xz - p0;
            let s_along = rel.dot(fwd);
            let s_lat = rel.dot(right);

            // Strictly skip if outside tsunami sweep corridor!
            if s_lat.abs() > half_w || s_along < -sweep_len * 0.04 || s_along > sweep_len {
                continue;
            }
            if max_reached_dist < s_along {
                continue;
            }

            let hit_time = (s_along.max(0.0) / wave_speed_mps).max(0.0);
            let dt_swept = (eval.surge_time_sec - hit_time).max(0.0);
            if dt_swept <= 0.001 {
                continue;
            }

            let m_seed = (marker.id.as_u128() as u32) ^ 0x6c8e_9cf5;
            let h1 = hash_u32(m_seed + 7);
            let h2 = hash_u32(m_seed + 31);
            let h3 = hash_u32(m_seed + 79);

            let carry_ratio = (0.48 + 0.34 * h1) * sweep_str;
            let raw_drift = (dt_swept * wave_speed_mps * carry_ratio)
                .min((sweep_len * 0.96 - s_along).max(0.0));
            let max_room = (sweep_len * 0.96 - s_along).max(1.0);
            let forward_drift = max_room * (1.0 - (-raw_drift / max_room).exp());
            let backwash_pull = if eval.current_flow_sign < -0.1 {
                let rec = (1.0 - eval.flood_reach_u).clamp(0.0, 1.0);
                forward_drift * 0.38 * rec
            } else {
                0.0
            };
            let net_along = (s_along + forward_drift - backwash_pull).clamp(0.0, sweep_len * 0.98);
            let impact_blend = (dt_swept / 0.65).clamp(0.0, 1.0);
            let drift_progress = (forward_drift / (sweep_len * 0.15).max(12.0)).clamp(0.0, 1.0);

            let lat_sway = ((dt_swept * (1.1 + 0.8 * h2) + h3 * TAU).sin()
                * (4.0 + 10.0 * h1)
                * drift_progress)
                .clamp(-half_w * 0.25, half_w * 0.25);
            let net_lat = (s_lat + lat_sway).clamp(-half_w * 0.94, half_w * 0.94);

            let new_xz = p0 + fwd * net_along + right * net_lat;
            let new_ground_y = terrain_cache
                .sample_height_at_world_xz(new_xz.x, new_xz.y)
                .unwrap_or(0.0);

            let mut local_water_y = flood_y;
            for wi in 0..eval.active_wave_count {
                let w = eval.active_waves[wi];
                let w_dist = w.front_u * sweep_len;
                let dx = net_along - w_dist;
                let w_thick = (cfg.wave_height_m as f32 * 1.9).clamp(10.0, 90.0);
                if dx.abs() < w_thick {
                    let bump = ((1.0 - (dx / w_thick).powi(2)).max(0.0))
                        * (cfg.wave_height_m as f32 * w.height_mult * 0.72);
                    local_water_y = local_water_y.max(flood_y + bump);
                }
            }

            let is_floating = local_water_y > new_ground_y + 0.25;
            let active_flow = eval.current_flow_sign.abs().clamp(0.15, 1.0);
            let (yaw_d, rx_d, rz_d, lift) = evaluate_sweep_pose_angles(
                swept,
                dt_swept,
                impact_blend,
                active_flow,
                is_floating,
                h1,
                h2,
                h3,
            );

            let bob = if is_floating {
                (dt_swept * (3.0 + 1.8 * h2) + h3 * TAU).sin() * (0.28 + 0.35 * h1)
            } else {
                0.0
            };
            let new_alt = if is_floating {
                (local_water_y - 0.18 + lift as f32 + bob).max(new_ground_y + lift as f32 * 0.5)
            } else {
                new_ground_y + lift as f32 * 0.5
            };

            let (new_lng, new_lat, _) = state
                .geo_anchor
                .local_to_lng_lat_alt([new_xz.x, new_alt, new_xz.y]);

            overrides.markers.insert(
                marker.id,
                MarkerPlaybackPose {
                    lng: new_lng,
                    lat: new_lat,
                    altitude: new_alt as f64,
                    rot_y: (base_rot_y + yaw_d).rem_euclid(360.0),
                    moving: false,
                    move_anim: Default::default(),
                },
            );
            overrides.marker_tilts.insert(
                marker.id,
                MarkerTiltOverride {
                    rot_x: marker.rot_x + rx_d,
                    rot_z: marker.rot_z + rz_d,
                },
            );
        }
    }
}

/// Counts how many user-selected `cfg.swept_objects` currently sit inside the corridor and have been reached by the wave.
fn count_active_swept_objects(
    state: &AppState,
    cfg: &TsunamiAnimConfig,
    p0: Vec2,
    fwd: Vec2,
    right: Vec2,
    sweep_len: f32,
    half_w: f32,
    reach_dist: f32,
) -> usize {
    let mut cnt = 0usize;
    for entry in &cfg.swept_objects {
        let Some(m) = state.markers.iter().find(|mk| mk.id == entry.marker_id) else {
            continue;
        };
        if !m.is_spawn || state.hidden_entity_ids.contains(&m.id) || is_terrain_marker(m) {
            continue;
        }
        let loc = state.geo_anchor.lng_lat_alt_to_local(m.lng, m.lat, 0.0);
        let rel = Vec2::new(loc[0], loc[2]) - p0;
        let sa = rel.dot(fwd);
        let sl = rel.dot(right);
        if sl.abs() <= half_w && sa >= -sweep_len * 0.04 && sa <= reach_dist.min(sweep_len) {
            cnt += 1;
        }
    }
    cnt
}

/// Builds the 3D curling breaking tsunami wavefront(s) + trailing terrain-aware inundation flood sheet.
#[allow(clippy::too_many_arguments)]
fn build_tsunami_water_mesh(
    terrain_cache: &TerrainHeightCache,
    p0: Vec2,
    fwd: Vec2,
    right: Vec2,
    sweep_len: f32,
    cfg: &TsunamiAnimConfig,
    eval: TsunamiEval,
    sim_t: f32,
) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(2800);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(2800);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(2800);
    let mut indices: Vec<u32> = Vec::with_capacity(8000);

    let half_w = (cfg.wavefront_width_m as f32 * 0.5).max(8.0);
    let sea_rgb = parse_hex_rgb(&cfg.sea_color_hex, [0.04, 0.31, 0.42]);
    let inland_rgb = parse_hex_rgb(&cfg.inland_color_hex, [0.24, 0.35, 0.34]);
    let op = (cfg.opacity as f32).clamp(0.35, 0.98);
    let foam_k = (cfg.foam_intensity as f32).clamp(0.0, 1.8);

    // 1. Drawback receding sea sheet during Phase 1
    if eval.drawback_factor > 0.02 {
        let nx = 20usize;
        let nz = 8usize;
        let pull_back = -eval.drawback_factor * (sweep_len * 0.22).clamp(15.0, 120.0);
        let start_s = pull_back - (sweep_len * 0.25).clamp(25.0, 140.0);
        let base_v = positions.len() as u32;
        for iz in 0..=nz {
            let vz = iz as f32 / nz as f32;
            let s = start_s + (pull_back - start_s) * vz;
            for ix in 0..=nx {
                let vx = ix as f32 / nx as f32;
                let lat = (vx - 0.5) * 2.0 * half_w;
                let wp = p0 + fwd * s + right * lat;
                let gy = terrain_cache.sample_height_at_world_xz(wp.x, wp.y).unwrap_or(0.0);
                let ripple = (lat * 0.08 + sim_t * 3.0).sin() * 0.12;
                let wy = (0.35 * (1.0 - vz * 0.65) + ripple).max(gy + 0.06);
                let foam = (vz.powi(3) * 0.75 * foam_k).clamp(0.0, 0.9);
                let col = [
                    sea_rgb[0] * (1.0 - foam) + 0.92 * foam,
                    sea_rgb[1] * (1.0 - foam) + 0.96 * foam,
                    sea_rgb[2] * (1.0 - foam) + 1.0 * foam,
                    (op * (1.0 - vz * 0.4)).clamp(0.1, 0.92),
                ];
                positions.push([wp.x, wy, wp.y]);
                normals.push([0.0, 1.0, 0.0]);
                colors.push(col);
            }
        }
        let stride = (nx + 1) as u32;
        for iz in 0..nz {
            for ix in 0..nx {
                let a = base_v + iz as u32 * stride + ix as u32;
                let b = a + 1;
                let c = a + stride;
                let d = c + 1;
                indices.extend_from_slice(&[a, c, d, a, d, b]);
            }
        }
    }

    // 2. Trailing Inundation Flood Sheet (0 ..= flood_reach_u), terrain-aware!
    if eval.flood_reach_u > 0.01 && eval.flood_depth_mult > 0.01 {
        let nx = 24usize;
        let nz = 24usize;
        let reach_dist = eval.flood_reach_u * sweep_len;
        let base_flood_y = (cfg.flood_depth_m as f32) * eval.flood_depth_mult;
        let base_v = positions.len() as u32;

        for iz in 0..=nz {
            let vz = iz as f32 / nz as f32;
            let s = vz * reach_dist;
            let inland_mix = (vz * 1.15).clamp(0.0, 1.0);
            for ix in 0..=nx {
                let vx = ix as f32 / nx as f32;
                let lat = (vx - 0.5) * 2.0 * half_w;
                let wp = p0 + fwd * s + right * lat;
                let gy = terrain_cache.sample_height_at_world_xz(wp.x, wp.y).unwrap_or(0.0);

                // Turbulent flowing surface undulation
                let w1 = (s * 0.09 - sim_t * 3.8 * eval.current_flow_sign.signum() + lat * 0.04).sin();
                let w2 = (lat * 0.13 + sim_t * 2.7 - s * 0.05).cos();
                let ripple = (w1 * 0.28 + w2 * 0.16) * (0.45 + 0.55 * eval.flood_depth_mult);

                // Tapering depth near the leading edge & side edges
                let front_taper = ((1.0 - vz) / 0.06).clamp(0.12, 1.0);
                let edge_taper = (1.0 - ((vx - 0.5).abs() * 2.0).powi(6)).clamp(0.0, 1.0);
                let surf_y = base_flood_y * front_taper + ripple;

                // Respect Terrain 3D elevation: high hills poke through dry!
                let dry_margin = gy - surf_y;
                let (wy, dry_alpha) = if dry_margin > 0.25 {
                    (gy - 0.35, 0.0)
                } else if dry_margin > -0.6 {
                    let shore = ((0.25 - dry_margin) / 0.85).clamp(0.0, 1.0);
                    (surf_y.max(gy + 0.08), shore)
                } else {
                    (surf_y, 1.0)
                };

                let shore_foam = if dry_margin > -0.8 && dry_margin < 0.25 {
                    0.75 * foam_k
                } else {
                    0.0
                };
                let front_foam = if vz > 0.90 {
                    ((vz - 0.90) / 0.10) * 0.85 * foam_k
                } else {
                    0.0
                };
                let crest_foam = ((w1 + 0.35).max(0.0) * 0.24 * foam_k + shore_foam + front_foam)
                    .clamp(0.0, 0.95);

                let wr = sea_rgb[0] * (1.0 - inland_mix) + inland_rgb[0] * inland_mix;
                let wg = sea_rgb[1] * (1.0 - inland_mix) + inland_rgb[1] * inland_mix;
                let wb = sea_rgb[2] * (1.0 - inland_mix) + inland_rgb[2] * inland_mix;

                let col = [
                    wr * (1.0 - crest_foam) + 0.92 * crest_foam,
                    wg * (1.0 - crest_foam) + 0.96 * crest_foam,
                    wb * (1.0 - crest_foam) + 1.00 * crest_foam,
                    (op * edge_taper * dry_alpha).clamp(0.0, 0.95),
                ];
                positions.push([wp.x, wy, wp.y]);
                normals.push([0.0, 1.0, 0.0]);
                colors.push(col);
            }
        }
        let stride = (nx + 1) as u32;
        for iz in 0..nz {
            for ix in 0..nx {
                let a = base_v + iz as u32 * stride + ix as u32;
                let b = a + 1;
                let c = a + stride;
                let d = c + 1;
                indices.extend_from_slice(&[a, c, d, a, d, b]);
            }
        }
    }

    // 3. 3D Curling Breaking Wavefront Wall(s)
    for wi in 0..eval.active_wave_count {
        let wave: TsunamiWaveInstance = eval.active_waves[wi];
        let h = (cfg.wave_height_m as f32) * wave.height_mult;
        if h < 0.35 {
            continue;
        }
        let front_s = wave.front_u * sweep_len;
        let back_len = (h * 2.4).clamp(12.0, 110.0);
        let curl_len = (h * 0.65).clamp(3.0, 32.0);
        let base_flood = (cfg.flood_depth_m as f32) * eval.flood_depth_mult * 0.85;

        // 10-point parametric curling breaking wave cross-section:
        // (s_offset_norm, y_norm, foam_amount, alpha_mult)
        let profile: [(f32, f32, f32, f32); 10] = [
            (-1.00, 0.00, 0.05, 0.00), // smooth merge into trailing floodwater
            (-0.72, 0.24, 0.10, 0.92), // rising rear slope
            (-0.42, 0.56, 0.18, 0.96), // upper back wall
            (-0.15, 0.88, 0.42, 0.98), // crest shoulder
            (0.04, 1.00, 0.82, 1.00),  // peaking curling crest!
            (0.24, 0.92, 0.98, 0.98),  // overhanging breaking lip (curling forward!)
            (0.14, 0.68, 0.65, 0.96),  // concave barrel interior
            (0.08, 0.36, 0.48, 0.96),  // plunging lower face
            (0.26, 0.14, 0.94, 0.95),  // turbulent white-water bore front
            (0.46, 0.00, 0.96, 0.00),  // feathered foam foot ahead of wave
        ];

        let nx = 32usize;
        let np = profile.len();
        let base_v = positions.len() as u32;

        for (pi, &(ds_n, dy_n, base_foam, a_mult)) in profile.iter().enumerate() {
            let ds = if ds_n < 0.0 {
                ds_n * back_len
            } else {
                ds_n * curl_len
            };
            for ix in 0..=nx {
                let vx = ix as f32 / nx as f32;
                let lat = (vx - 0.5) * 2.0 * half_w;
                let edge_fade = (1.0 - ((vx - 0.5).abs() * 2.0).powi(6)).clamp(0.0, 1.0);
                // Natural ocean front curvature + breaking turbulence along crest
                let bow_curve = (1.0 - ((vx - 0.5) * 2.0).powi(2)) * (sweep_len * 0.035).clamp(2.0, 28.0);
                let crest_jag = (vx * 18.0 + sim_t * 4.5 + wi as f32 * 2.1).sin() * (h * 0.07) * dy_n;
                let s_world = front_s + ds + bow_curve;
                let wp = p0 + fwd * s_world + right * lat;
                let gy = terrain_cache.sample_height_at_world_xz(wp.x, wp.y).unwrap_or(0.0);

                let local_y = if pi == 0 {
                    base_flood.max(gy + 0.1)
                } else {
                    (base_flood * 0.35 + dy_n * h + crest_jag).max(gy + 0.12)
                };
                // Hide wave segments blocked by steep high mountain terrain
                let blocked_alpha = if gy > base_flood + h * 0.92 { 0.0 } else { 1.0 };

                // Deep teal-blue trough -> bright translucent turquoise wall -> vivid white breaking foam crest
                let turq = (dy_n * 0.55).clamp(0.0, 0.55);
                let foam = (base_foam * foam_k).clamp(0.0, 0.98);
                let wr = (sea_rgb[0] * (1.0 - turq) + 0.08 * turq) * (1.0 - foam) + 0.96 * foam;
                let wg = (sea_rgb[1] * (1.0 - turq) + 0.56 * turq) * (1.0 - foam) + 0.98 * foam;
                let wb = (sea_rgb[2] * (1.0 - turq) + 0.68 * turq) * (1.0 - foam) + 1.00 * foam;

                positions.push([wp.x, local_y, wp.y]);
                normals.push([fwd.x * 0.6, 0.8, fwd.y * 0.6]);
                colors.push([wr, wg, wb, (op * a_mult * edge_fade * blocked_alpha).clamp(0.0, 0.96)]);
            }
        }

        let stride = (nx + 1) as u32;
        for pi in 0..(np - 1) {
            for ix in 0..nx {
                let a = base_v + pi as u32 * stride + ix as u32;
                let b = a + 1;
                let c = a + stride;
                let d = c + 1;
                indices.extend_from_slice(&[a, c, d, a, d, b]);
            }
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Builds breaking crest spray mist puffs & floating wooden/urban debris riding the tsunami bore.
#[allow(clippy::too_many_arguments)]
fn build_tsunami_spray_and_debris_mesh(
    terrain_cache: &TerrainHeightCache,
    p0: Vec2,
    fwd: Vec2,
    right: Vec2,
    sweep_len: f32,
    cfg: &TsunamiAnimConfig,
    eval: TsunamiEval,
    cam_pos: Vec3,
    sim_t: f32,
    seed: u32,
) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(1400);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(1400);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(1400);
    let mut indices: Vec<u32> = Vec::with_capacity(2200);

    let half_w = (cfg.wavefront_width_m as f32 * 0.5).max(8.0);
    let foam_k = (cfg.foam_intensity as f32).clamp(0.0, 1.8);
    let mid_p = p0 + fwd * (sweep_len * 0.5);
    let to_cam = (cam_pos - Vec3::new(mid_p.x, cfg.wave_height_m as f32 * 0.5, mid_p.y))
        .normalize_or(Vec3::Z);
    let cam_right = Vec3::Y.cross(to_cam).normalize_or(Vec3::X);
    let cam_up = to_cam.cross(cam_right).normalize_or(Vec3::Y);
    let n_cam = [to_cam.x, to_cam.y, to_cam.z];

    // 1. Breaking Crest Spray & Mist Clouds along each active wavefront
    if foam_k > 0.05 {
        for wi in 0..eval.active_wave_count {
            let w = eval.active_waves[wi];
            let h = (cfg.wave_height_m as f32) * w.height_mult;
            if h < 0.5 {
                continue;
            }
            let front_s = w.front_u * sweep_len;
            let puff_count = ((34.0 + half_w * 0.08) as usize).clamp(28, 72);
            for pi in 0..puff_count {
                let h1 = hash_u32(seed + wi as u32 * 509 + pi as u32 * 37 + 3);
                let h2 = hash_u32(seed + wi as u32 * 811 + pi as u32 * 73 + 17);
                let age = ((sim_t * 1.15) + h1).fract();
                let vx = (pi as f32 + h2) / puff_count as f32;
                let lat = (vx - 0.5) * 1.92 * half_w;
                let bow = (1.0 - ((vx - 0.5) * 2.0).powi(2)) * (sweep_len * 0.035).clamp(2.0, 28.0);
                let s = front_s + bow + (h1 - 0.25) * h * 0.65 + age * h * 0.35;
                let wp = p0 + fwd * s + right * lat;
                let gy = terrain_cache.sample_height_at_world_xz(wp.x, wp.y).unwrap_or(0.0);
                if gy > h * 0.95 + cfg.flood_depth_m as f32 {
                    continue;
                }
                let wy = gy.max(0.0) + h * (0.25 + 0.82 * h2) + age * (h * 0.35);
                let r = (h * 0.24).clamp(1.6, 12.0) * (0.65 + 0.75 * age);
                let alpha = (0.58 * foam_k * (1.0 - age) * (age / 0.15).clamp(0.0, 1.0)).clamp(0.0, 0.72);
                let col = [0.92, 0.97, 1.0, alpha];
                let c = Vec3::new(wp.x, wy, wp.y);
                let base = positions.len() as u32;
                positions.push((c - cam_right * r - cam_up * r * 0.8).to_array());
                positions.push((c + cam_right * r - cam_up * r * 0.8).to_array());
                positions.push((c + cam_right * r + cam_up * r * 0.8).to_array());
                positions.push((c - cam_right * r + cam_up * r * 0.8).to_array());
                normals.extend_from_slice(&[n_cam; 4]);
                colors.extend_from_slice(&[col; 4]);
                indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            }
        }
    }

    // 2. Floating Procedural Debris churned behind the advancing bore
    if cfg.debris_enabled && eval.flood_reach_u > 0.04 && eval.flood_depth_mult > 0.05 {
        let reach_dist = eval.flood_reach_u * sweep_len;
        let flood_y = (cfg.flood_depth_m as f32) * eval.flood_depth_mult;
        let count = 64usize;
        for di in 0..count {
            let h1 = hash_u32(seed + 12007 + di as u32 * 41);
            let h2 = hash_u32(seed + 24019 + di as u32 * 83);
            let h3 = hash_u32(seed + 36037 + di as u32 * 109);
            let u = ((h1 + sim_t * 0.06 * eval.current_flow_sign).rem_euclid(1.0)) * 0.95;
            let s = u * reach_dist;
            let lat = (h2 - 0.5) * 1.85 * half_w;
            let wp = p0 + fwd * s + right * lat;
            let gy = terrain_cache.sample_height_at_world_xz(wp.x, wp.y).unwrap_or(0.0);
            if gy > flood_y - 0.15 {
                continue;
            }
            let wy = flood_y + 0.18 + (sim_t * 3.5 + h3 * TAU).sin() * 0.18;
            let sz = (0.75 + 1.65 * h3).clamp(0.7, 3.2);
            let ang = h3 * TAU + sim_t * (1.2 + h1 * 1.5);
            let d_fwd = Vec3::new(ang.cos(), 0.0, ang.sin());
            let d_side = Vec3::new(-ang.sin(), 0.0, ang.cos());
            let col = match di % 3 {
                0 => [0.34, 0.24, 0.15, 0.92],
                1 => [0.22, 0.26, 0.20, 0.90],
                _ => [0.44, 0.36, 0.28, 0.88],
            };
            let c = Vec3::new(wp.x, wy, wp.y);
            let base = positions.len() as u32;
            positions.push((c - d_fwd * sz - d_side * (sz * 0.38)).to_array());
            positions.push((c + d_fwd * sz - d_side * (sz * 0.38)).to_array());
            positions.push((c + d_fwd * sz + d_side * (sz * 0.38)).to_array());
            positions.push((c - d_fwd * sz + d_side * (sz * 0.38)).to_array());
            normals.extend_from_slice(&[[0.0, 1.0, 0.0]; 4]);
            colors.extend_from_slice(&[col; 4]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Builds a translucent terrain-draped inundation hazard corridor from Point #1 to Point #2.
#[allow(clippy::too_many_arguments)]
fn build_tsunami_hazard_mesh(
    terrain_cache: &TerrainHeightCache,
    p0: Vec2,
    fwd: Vec2,
    right: Vec2,
    sweep_len: f32,
    cfg: &TsunamiAnimConfig,
    cam_dist: f32,
) -> Mesh {
    if !cfg.hazard_zone_enabled {
        return empty_mesh();
    }
    let half_w = (cfg.wavefront_width_m as f32 * 0.5).max(8.0);
    let op = (cfg.hazard_zone_opacity as f32).clamp(0.10, 0.90);
    let y_bias = (cam_dist * 0.0012).clamp(0.24, 10.0);
    let max_safe_y = cfg.wave_height_m as f32;

    let nx = 20usize;
    let nz = 18usize;
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity((nx + 1) * (nz + 1));
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity((nx + 1) * (nz + 1));
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity((nx + 1) * (nz + 1));
    let mut indices: Vec<u32> = Vec::with_capacity(nx * nz * 6);

    for iz in 0..=nz {
        let vz = iz as f32 / nz as f32;
        let s = vz * sweep_len;
        let is_z_edge = iz == 0 || iz == nz;
        for ix in 0..=nx {
            let vx = ix as f32 / nx as f32;
            let lat = (vx - 0.5) * 2.0 * half_w;
            let is_edge = is_z_edge || ix == 0 || ix == nx;
            let wp = p0 + fwd * s + right * lat;
            let gy = terrain_cache.sample_height_at_world_xz(wp.x, wp.y).unwrap_or(0.0);
            // High ground above wave height is marked safe (zero hazard tint)
            let safe_fade = if gy > max_safe_y { 0.0 } else { 1.0 };
            let col = if is_edge {
                [0.14, 0.78, 0.96, (op * 1.45 * safe_fade).clamp(0.0, 0.85)]
            } else {
                // Gradient from cyan-blue near sea -> warning amber-red near inland run-up
                let r = 0.08 + 0.78 * vz;
                let g = 0.58 - 0.26 * vz;
                let b = 0.86 - 0.64 * vz;
                [r, g, b, (op * 0.42 * safe_fade).clamp(0.0, 0.65)]
            };
            positions.push([wp.x, gy + y_bias, wp.y]);
            normals.push([0.0, 1.0, 0.0]);
            colors.push(col);
        }
    }
    let stride = (nx + 1) as u32;
    for iz in 0..nz {
        for ix in 0..nx {
            let a = iz as u32 * stride + ix as u32;
            let b = a + 1;
            let c = a + stride;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, d, a, d, b]);
        }
    }

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

#[allow(clippy::too_many_arguments)]
pub fn tsunami_fx_visual_system(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<AppState>,
    (playback, terrain_cache): (Res<PlaybackState>, Res<TerrainHeightCache>),
    mut pool: ResMut<TsunamiFxPool>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cam_q: Query<(&TacticalCamera, &GlobalTransform)>,
    mut gizmos: Gizmos,
) {
    pool.shake_offset_local = Vec3::ZERO;
    pool.shake_roll_rad = 0.0;
    pool.active_hud_alerts.clear();

    if !state.is_3d_map_screen() {
        pool.finished_hud_elapsed.clear();
        for (_, rig) in pool.rigs.drain() {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
        return;
    }

    let Ok((tcam, cam_gtf)) = cam_q.single() else {
        return;
    };
    let cam_pos = cam_gtf.translation();
    let cam_dist = tcam.smooth_distance.max(20.0);
    let wall_t = time.elapsed_secs();
    let dt_hud = time.delta_secs().min(0.1);

    let is_editor_preview =
        !playback.play_test_mode && playback.editor_preview_anim_id.is_some();
    let preview_scope: Option<HashSet<Uuid>> = if is_editor_preview {
        playback.editor_preview_anim_id.map(|pid| {
            let mut set: HashSet<Uuid> = collect_group_descendant_ids(pid, &state.anims)
                .into_iter()
                .collect();
            set.insert(pid);
            set
        })
    } else {
        None
    };

    let tsunami_anims: Vec<_> = state
        .anims
        .iter()
        .filter(|a| is_tsunami_anim(a))
        .cloned()
        .collect();

    let mut active_ids = HashSet::new();

    for anim in &tsunami_anims {
        let hidden = state.hidden_entity_ids.contains(&anim.id);
        if hidden {
            continue;
        }
        let cfg = parse_tsunami_anim_config(anim);
        if !cfg.has_playable_setup(anim) {
            state
                .environment_status
                .insert(anim.id, "Gambar arah Tsunami (2 titik) di peta".into());
            continue;
        }

        let p0_arr = state
            .geo_anchor
            .lng_lat_alt_to_local(anim.geom[0][0], anim.geom[0][1], 0.0);
        let p1_arr = state
            .geo_anchor
            .lng_lat_alt_to_local(anim.geom[1][0], anim.geom[1][1], 0.0);
        let p0 = Vec2::new(p0_arr[0], p0_arr[2]);
        let p1 = Vec2::new(p1_arr[0], p1_arr[2]);
        let sweep_vec = p1 - p0;
        let sweep_len = sweep_vec.length().max(15.0);
        let fwd = sweep_vec / sweep_len;
        let right = Vec2::new(-fwd.y, fwd.x);
        let half_w = (cfg.wavefront_width_m as f32 * 0.5).max(8.0);

        let is_selected = state.selected == SelectedEntity::Anim(anim.id);
        let track = playback.tracks.get(&anim.id);
        let in_scope = preview_scope
            .as_ref()
            .is_none_or(|s| s.contains(&anim.id));
        let track_active = in_scope
            && track.is_some_and(|tr| {
                matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused)
            });
        let track_playing = in_scope
            && track.is_some_and(|tr| tr.status == AnimRunStatus::Playing);
        let track_finished = in_scope
            && track.is_some_and(|tr| tr.status == AnimRunStatus::Finished);

        let hud_visible_for_track = if playback.play_test_mode && track_finished {
            let linger = pool.finished_hud_elapsed.entry(anim.id).or_insert(0.0);
            *linger += dt_hud;
            *linger < HUD_FINISH_LINGER_SEC
        } else {
            pool.finished_hud_elapsed.remove(&anim.id);
            true
        };

        let (should_show, allow_shake, show_hud, sim_t, eval, status_txt) =
            if playback.play_test_mode {
                if track_active || track_finished {
                    let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                    if tr_t < cfg.delay_sec {
                        (
                            false,
                            false,
                            false,
                            0.0_f32,
                            cfg.evaluate_at(0.0, sweep_len as f64),
                            format!("Jeda awal: {:.1} dtk", cfg.delay_sec - tr_t),
                        )
                    } else {
                        let el = tr_t - cfg.delay_sec;
                        let ev = cfg.evaluate_at(el, sweep_len as f64);
                        (
                            true,
                            track_playing,
                            hud_visible_for_track,
                            el as f32,
                            ev,
                            format!(
                                "Gelombang {}/{}  •  {}  •  {:.1} dtk",
                                ev.current_wave_num, cfg.wave_count, ev.phase_label, el
                            ),
                        )
                    }
                } else {
                    (
                        false,
                        false,
                        false,
                        0.0,
                        cfg.evaluate_at(0.0, sweep_len as f64),
                        "Standby".into(),
                    )
                }
            } else if is_editor_preview && track_active {
                let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                let el = (tr_t - cfg.delay_sec).max(0.0);
                let ev = cfg.evaluate_at(el, sweep_len as f64);
                (
                    true,
                    track_playing,
                    true,
                    el as f32,
                    ev,
                    format!(
                        "Preview Gelombang {}/{}  •  {}",
                        ev.current_wave_num, cfg.wave_count, ev.phase_label
                    ),
                )
            } else if cfg.always_preview_in_editor || is_selected {
                // Smooth looping editor preview of the breaking wave advancing across the corridor
                let travel = cfg.wave_travel_sec(sweep_len as f64);
                let preview_t = (wall_t as f64) % (travel.max(4.0));
                let draw_off = if cfg.drawback_enabled {
                    cfg.drawback_sec
                } else {
                    0.0
                };
                let ev = cfg.evaluate_at(draw_off + preview_t, sweep_len as f64);
                (
                    true,
                    false,
                    false,
                    wall_t,
                    ev,
                    format!(
                        "Preview Editor  •  Tinggi {:.0} m  •  Lebar {}",
                        cfg.wave_height_m,
                        cfg.formatted_width()
                    ),
                )
            } else {
                (
                    false,
                    false,
                    false,
                    0.0,
                    cfg.evaluate_at(0.0, sweep_len as f64),
                    "Standby".into(),
                )
            };

        state.environment_status.insert(anim.id, status_txt);

        // Draw crisp direction arrow + corridor outline in Plot Editor when selected
        if !playback.play_test_mode && is_selected {
            let y_l = (cam_dist * 0.0018).clamp(0.6, 14.0);
            let a = Vec3::new(p0.x, y_l, p0.y);
            let b = Vec3::new(p1.x, y_l, p1.y);
            let c_arrow = Color::srgb(0.22, 0.88, 0.98);
            gizmos.line(a, b, c_arrow);
            // Arrowhead at Point #2 (inland run-up)
            let head_len = (sweep_len * 0.12).clamp(6.0, 45.0);
            let h_left = p1 - fwd * head_len + right * (head_len * 0.55);
            let h_right = p1 - fwd * head_len - right * (head_len * 0.55);
            gizmos.line(b, Vec3::new(h_left.x, y_l, h_left.y), c_arrow);
            gizmos.line(b, Vec3::new(h_right.x, y_l, h_right.y), c_arrow);

            // Highlight every chosen swept object on the map (green-gold if inside corridor, amber-red if outside!)
            let flat_rot = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
            for entry in &cfg.swept_objects {
                if let Some(m) = state.markers.iter().find(|mk| mk.id == entry.marker_id) {
                    let inside = is_marker_inside_tsunami_corridor(&state, anim, &cfg, m);
                    let is_prev = state.tsunami_pose_preview == Some((anim.id, m.id));
                    let ml = state.geo_anchor.lng_lat_alt_to_local(m.lng, m.lat, m.altitude);
                    let gy = terrain_cache
                        .sample_height_at_world_xz(ml[0], ml[2])
                        .unwrap_or(0.0);
                    let pos = Vec3::new(ml[0], (ml[1]).max(gy) + 0.35, ml[2]);
                    let rad = (m.scale_x.max(m.scale_z) as f32 * 2.4).clamp(1.8, 18.0);
                    let ring_col = if is_prev {
                        Color::srgb(0.22, 0.96, 0.68)
                    } else if inside {
                        Color::srgb(0.98, 0.78, 0.16)
                    } else {
                        Color::srgb(0.96, 0.28, 0.28)
                    };
                    gizmos.circle(Isometry3d::new(pos, flat_rot), rad, ring_col);
                    if is_prev {
                        gizmos.circle(Isometry3d::new(pos, flat_rot), rad * 1.28, ring_col);
                    }
                }
            }
        }

        if !should_show {
            continue;
        }
        active_ids.insert(anim.id);

        if !pool.rigs.contains_key(&anim.id) {
            let water_mesh = meshes.add(empty_mesh());
            let water_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.18,
                metallic: 0.08,
                reflectance: 0.85,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let water_entity = commands
                .spawn((
                    Mesh3d(water_mesh.clone()),
                    MeshMaterial3d(water_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    TsunamiFxEntity,
                ))
                .id();

            let spray_mesh = meshes.add(empty_mesh());
            let spray_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let spray_entity = commands
                .spawn((
                    Mesh3d(spray_mesh.clone()),
                    MeshMaterial3d(spray_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    TsunamiFxEntity,
                ))
                .id();

            let hazard_mesh = meshes.add(empty_mesh());
            let hazard_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let hazard_entity = commands
                .spawn((
                    Mesh3d(hazard_mesh.clone()),
                    MeshMaterial3d(hazard_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    TsunamiFxEntity,
                ))
                .id();

            pool.rigs.insert(
                anim.id,
                TsunamiRig {
                    water_entity,
                    water_mesh,
                    water_mat,
                    spray_entity,
                    spray_mesh,
                    spray_mat,
                    hazard_entity,
                    hazard_mesh,
                    hazard_mat,
                },
            );
        }

        let seed = (anim.id.as_u128() as u32) ^ 0x3c6e_f372;
        if let Some(rig) = pool.rigs.get(&anim.id) {
            let w_mesh =
                build_tsunami_water_mesh(&terrain_cache, p0, fwd, right, sweep_len, &cfg, eval, sim_t);
            if let Some(mut m) = meshes.get_mut(&rig.water_mesh) {
                *m = w_mesh;
            }
            let s_mesh = build_tsunami_spray_and_debris_mesh(
                &terrain_cache,
                p0,
                fwd,
                right,
                sweep_len,
                &cfg,
                eval,
                cam_pos,
                sim_t,
                seed,
            );
            if let Some(mut m) = meshes.get_mut(&rig.spray_mesh) {
                *m = s_mesh;
            }
            let h_mesh =
                build_tsunami_hazard_mesh(&terrain_cache, p0, fwd, right, sweep_len, &cfg, cam_dist);
            if let Some(mut m) = meshes.get_mut(&rig.hazard_mesh) {
                *m = h_mesh;
            }
        }

        // Subtle crashing-wave rumble on camera during Play / Preview
        if allow_shake && cfg.camera_shake_enabled && eval.impact_shake > 0.02 {
            let h_factor = ((cfg.wave_height_m as f32) / 15.0).clamp(0.25, 2.2);
            let strength = eval.impact_shake * h_factor * (cfg.camera_shake_multiplier as f32);
            let amp = (cam_dist * 0.0042).clamp(0.12, 75.0) * strength;
            let sx = (wall_t * 14.0).sin() * 0.55 + (wall_t * 25.0 + 0.9).sin() * 0.45;
            let sy = (wall_t * 18.0 + 1.4).cos() * 0.65 + (wall_t * 29.0).sin() * 0.35;
            pool.shake_offset_local += Vec3::new(sx * amp, sy * amp * 0.85, 0.0);
            pool.shake_roll_rad += ((wall_t * 11.0).sin() * 0.005 * strength).clamp(-0.022, 0.022);
        }

        // Publish compact Tsunami Early Warning HUD badge while playing
        if show_hud && cfg.hud_alert_enabled {
            let swept_count = if !cfg.swept_objects.is_empty() {
                count_active_swept_objects(
                    &state,
                    &cfg,
                    p0,
                    fwd,
                    right,
                    sweep_len,
                    half_w,
                    eval.flood_reach_u * sweep_len,
                )
            } else {
                0
            };
            pool.active_hud_alerts.push(TsunamiHudAlert {
                name: anim.name.clone(),
                wave_height_m: cfg.wave_height_m,
                speed_kmh: cfg.wave_speed_kmh,
                wave_num: eval.current_wave_num,
                wave_total: cfg.wave_count,
                phase_label: eval.phase_label.to_string(),
                swept_count,
                surge_intensity: eval.impact_shake.max(eval.flood_depth_mult * 0.55),
            });
        }
    }

    // Despawn inactive rigs
    let stale: Vec<Uuid> = pool
        .rigs
        .keys()
        .copied()
        .filter(|id| !active_ids.contains(id))
        .collect();
    for id in stale {
        if let Some(rig) = pool.rigs.remove(&id) {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use twg_shared::environment_anim::{TsunamiEndBehavior, TsunamiPreset};

    fn dummy_marker(name: &str, category: &str, model_path: &str) -> Marker {
        let now = Utc::now();
        Marker {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            unit_id: String::new(),
            quantity: 1,
            name: name.into(),
            category: category.into(),
            model_path: model_path.into(),
            lng: 115.2,
            lat: -8.65,
            altitude: 0.0,
            rot_x: 0.0,
            rot_y: 0.0,
            rot_z: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
            scale_z: 1.0,
            is_spawn: true,
            description: None,
            metadata: serde_json::json!({}),
            created_by: None,
            allowed_user_ids: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn tsunami_default_poses_and_rotation_presets_work() {
        let person = dummy_marker("Personel SAR", "personel", "models/sar.glb");
        let boat = dummy_marker("Perahu Karet LCR", "kendaraan", "models/boat.glb");
        let house = dummy_marker("Rumah Kayu Pantai", "bangunan", "models/house.glb");

        assert_eq!(default_pose_for_marker(&person), TsunamiSweepPose::ReclineBack);
        assert_eq!(default_pose_for_marker(&boat), TsunamiSweepPose::FloatUpright);
        assert_eq!(default_pose_for_marker(&house), TsunamiSweepPose::TiltSideways);

        let recline = TsunamiSweptObject::new(person.id, TsunamiSweepPose::ReclineBack);
        let (_, rx_r, _, lift_r) =
            evaluate_sweep_pose_angles(&recline, 1.0, 1.0, 1.0, true, 0.5, 0.5, 0.5);
        assert!(rx_r < -70.0, "ReclineBack should pitch back ~-82 deg, got {rx_r}");
        assert!(lift_r > 0.2);

        let facedown = TsunamiSweptObject::new(person.id, TsunamiSweepPose::FaceDown);
        let (_, rx_f, _, _) =
            evaluate_sweep_pose_angles(&facedown, 1.0, 1.0, 1.0, true, 0.5, 0.5, 0.5);
        assert!(rx_f > 70.0, "FaceDown should pitch forward ~+84 deg, got {rx_f}");

        let mut custom = TsunamiSweptObject::new(house.id, TsunamiSweepPose::Custom);
        custom.custom_rot_x = 30.0;
        custom.custom_rot_y = 45.0;
        custom.custom_rot_z = -60.0;
        let (cy, cx, cz, _) =
            evaluate_sweep_pose_angles(&custom, 0.0, 1.0, 1.0, false, 0.5, 0.5, 0.5);
        assert!((cx - 30.0).abs() < 3.5);
        assert!((cy - 45.0).abs() < 3.5);
        assert!((cz + 60.0).abs() < 3.5);
    }

    #[test]
    fn tsunami_four_phases_and_meshes_build_cleanly() {
        let mut cfg = TsunamiAnimConfig::default_for(TsunamiPreset::Major);
        cfg.drawback_enabled = true;
        cfg.drawback_sec = 4.0;
        cfg.end_behavior = TsunamiEndBehavior::BackwashRecede;
        cfg.hold_sec = 6.0;
        cfg.recede_sec = 8.0;

        let sweep_len = 300.0;
        let p_draw = cfg.evaluate_at(2.0, sweep_len);
        assert!(p_draw.drawback_factor > 0.3);
        assert_eq!(p_draw.active_wave_count, 0);

        let p_surge = cfg.evaluate_at(9.0, sweep_len);
        assert!(p_surge.active_wave_count >= 1);
        assert!(p_surge.flood_reach_u > 0.1);

        let total = cfg.finite_cycle_duration_sec(sweep_len);
        let p_rec = cfg.evaluate_at(total - 2.0, sweep_len);
        assert!(p_rec.current_flow_sign < 0.0);

        let cache = TerrainHeightCache::default();
        let w = build_tsunami_water_mesh(
            &cache,
            Vec2::ZERO,
            Vec2::X,
            Vec2::Y,
            300.0,
            &cfg,
            p_surge,
            9.0,
        );
        assert!(w.count_vertices() > 300);
        let s = build_tsunami_spray_and_debris_mesh(
            &cache,
            Vec2::ZERO,
            Vec2::X,
            Vec2::Y,
            300.0,
            &cfg,
            p_surge,
            Vec3::new(150.0, 120.0, 220.0),
            9.0,
            42,
        );
        assert!(s.count_vertices() > 100);
        let h = build_tsunami_hazard_mesh(&cache, Vec2::ZERO, Vec2::X, Vec2::Y, 300.0, &cfg, 250.0);
        assert!(h.count_vertices() > 100);
    }
}
