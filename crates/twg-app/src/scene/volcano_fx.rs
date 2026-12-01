use std::{
    collections::{HashMap, HashSet},
    f32::consts::{PI, TAU},
};

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use twg_shared::{
    environment_anim::{
        VolcanoAnimConfig, VolcanoPhaseEval, VolcanoPreset, is_volcano_anim,
        parse_volcano_anim_config,
    },
    group_anim::collect_group_descendant_ids,
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    scene::terrain::{CachedTerrainEntry, TerrainHeightCache},
    state::{AnimRunStatus, AppState, PlaybackState, SelectedEntity},
};

#[derive(Component)]
pub struct VolcanoFxEntity;

struct VolcanoRig {
    lava_entity: Entity,
    lava_mesh: Handle<Mesh>,
    lava_mat: Handle<StandardMaterial>,
    plume_entity: Entity,
    plume_mesh: Handle<Mesh>,
    plume_mat: Handle<StandardMaterial>,
    ejecta_entity: Entity,
    ejecta_mesh: Handle<Mesh>,
    ejecta_mat: Handle<StandardMaterial>,
    krb_entity: Entity,
    krb_mesh: Handle<Mesh>,
    krb_mat: Handle<StandardMaterial>,
    light_entity: Entity,
}

impl VolcanoRig {
    fn despawn(
        self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        commands.entity(self.lava_entity).despawn();
        commands.entity(self.plume_entity).despawn();
        commands.entity(self.ejecta_entity).despawn();
        commands.entity(self.krb_entity).despawn();
        commands.entity(self.light_entity).despawn();
        meshes.remove(self.lava_mesh.id());
        meshes.remove(self.plume_mesh.id());
        meshes.remove(self.ejecta_mesh.id());
        meshes.remove(self.krb_mesh.id());
        materials.remove(self.lava_mat.id());
        materials.remove(self.plume_mat.id());
        materials.remove(self.ejecta_mat.id());
        materials.remove(self.krb_mat.id());
    }
}

#[derive(Resource, Default)]
pub struct VolcanoFxPool {
    rigs: HashMap<Uuid, VolcanoRig>,
    /// Combined atmospheric dimming (`0..=1`) contributed by active volcano eruptions this frame.
    pub max_dim: f32,
    /// Combined volcanic lightning flash intensity (`0..=1`) contributed this frame.
    pub max_flash: f32,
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

/// Resolves the world-space crater origin on the linked Terrain 3D.
pub fn resolve_volcano_crater_world(
    entry: &CachedTerrainEntry,
    cfg: &VolcanoAnimConfig,
) -> Vec3 {
    let (base_lx, base_ly, base_lz) = if cfg.auto_detect_peak {
        entry.find_peak_local()
    } else {
        (0.0, entry.sample_local_y(0.0, 0.0).unwrap_or(0.0), 0.0)
    };
    let half_w = entry.width_m * 0.5;
    let half_d = entry.depth_m * 0.5;
    let lx = (base_lx + cfg.crater_offset_x_m as f32).clamp(-half_w, half_w);
    let lz = (base_lz + cfg.crater_offset_z_m as f32).clamp(-half_d, half_d);
    let ly = entry.sample_local_y(lx, lz).unwrap_or(base_ly);
    let mut world = entry.local_xz_to_world(lx, ly, lz);
    world.y += cfg.crater_elevation_offset_m as f32;
    world
}

/// Traces `count` steepest-descent paths radiating from the crater rim down the terrain slopes.
fn trace_slope_paths(
    terrain_cache: &TerrainHeightCache,
    primary_entry: &CachedTerrainEntry,
    crater: Vec3,
    crater_r: f32,
    count: usize,
    max_reach_m: f32,
    seed: u32,
) -> Vec<Vec<Vec3>> {
    let count = count.clamp(1, 6);
    let reach = max_reach_m.clamp(10.0, 900.0);
    let step_len = (reach / 28.0).clamp(1.8, 12.0);
    let max_steps = ((reach / step_len).ceil() as usize).clamp(8, 48);
    let sample_h = |wx: f32, wz: f32| -> f32 {
        primary_entry
            .sample_world_y(wx, wz)
            .or_else(|| terrain_cache.sample_height_at_world_xz(wx, wz))
            .unwrap_or(0.0)
    };

    let mut paths = Vec::with_capacity(count);
    let angle_offset = hash_u32(seed ^ 0x51a3) * TAU;
    for s in 0..count {
        let base_ang = angle_offset
            + (s as f32 / count as f32) * TAU
            + (hash_u32(seed + s as u32 * 97 + 13) - 0.5) * 0.35;
        let mut dir = Vec2::new(base_ang.cos(), base_ang.sin()).normalize_or_zero();
        let start_dist = (crater_r * 0.65).max(1.2);
        let mut pos_xz = Vec2::new(crater.x, crater.z) + dir * start_dist;
        let mut pts = Vec::with_capacity(max_steps + 1);
        pts.push(Vec3::new(pos_xz.x, sample_h(pos_xz.x, pos_xz.y) + 0.22, pos_xz.y));

        let eps = (step_len * 0.65).clamp(1.2, 5.0);
        for step_i in 0..max_steps {
            let hx_p = sample_h(pos_xz.x + eps, pos_xz.y);
            let hx_m = sample_h(pos_xz.x - eps, pos_xz.y);
            let hz_p = sample_h(pos_xz.x, pos_xz.y + eps);
            let hz_m = sample_h(pos_xz.x, pos_xz.y - eps);
            let grad = Vec2::new((hx_p - hx_m) / (2.0 * eps), (hz_p - hz_m) / (2.0 * eps));
            let radial = (pos_xz - Vec2::new(crater.x, crater.z)).normalize_or(dir);
            let downhill = if grad.length_squared() > 1e-4 {
                (-grad).normalize()
            } else {
                radial
            };
            // Gentle meander + momentum + steepest descent + outward bias so streams stay separated
            let wiggle_ang =
                ((step_i as f32 * 0.45 + s as f32 * 2.1).sin()) * 0.14;
            let (ws, wc) = wiggle_ang.sin_cos();
            let wiggled = Vec2::new(
                downhill.x * wc - downhill.y * ws,
                downhill.x * ws + downhill.y * wc,
            );
            dir = (dir * 0.48 + wiggled * 0.38 + radial * 0.14).normalize_or(radial);
            pos_xz += dir * step_len;
            let y = sample_h(pos_xz.x, pos_xz.y) + 0.20;
            pts.push(Vec3::new(pos_xz.x, y, pos_xz.y));
        }
        paths.push(pts);
    }
    paths
}

/// Helper to push a camera-facing soft octagon billboard puff into a mesh buffer.
#[allow(clippy::too_many_arguments)]
fn push_billboard_puff(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    colors: &mut Vec<[f32; 4]>,
    indices: &mut Vec<u32>,
    center: Vec3,
    cam_right: Vec3,
    cam_up: Vec3,
    cam_fwd: Vec3,
    radius_x: f32,
    radius_y: f32,
    rot_rad: f32,
    core_col: [f32; 4],
    edge_col: [f32; 4],
) {
    let base = positions.len() as u32;
    let n = [-cam_fwd.x, -cam_fwd.y, -cam_fwd.z];
    positions.push(center.to_array());
    normals.push(n);
    colors.push(core_col);

    const SIDES: usize = 8;
    for i in 0..SIDES {
        let a = rot_rad + (i as f32 / SIDES as f32) * TAU;
        let (sa, ca) = a.sin_cos();
        let p = center + cam_right * (ca * radius_x) + cam_up * (sa * radius_y);
        positions.push(p.to_array());
        normals.push(n);
        colors.push(edge_col);
    }

    for i in 0..SIDES {
        let a = base + 1 + i as u32;
        let b = base + 1 + ((i + 1) % SIDES) as u32;
        indices.extend_from_slice(&[base, a, b]);
    }
}

/// Builds the glowing molten crater core + terrain-following lava rivers mesh.
fn build_lava_mesh(
    terrain_cache: &TerrainHeightCache,
    primary_entry: &CachedTerrainEntry,
    crater: Vec3,
    cfg: &VolcanoAnimConfig,
    eval: VolcanoPhaseEval,
    lava_paths: &[Vec<Vec3>],
    sim_t: f32,
) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(1400);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(1400);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(1400);
    let mut indices: Vec<u32> = Vec::with_capacity(3200);

    let sample_h = |wx: f32, wz: f32| -> f32 {
        primary_entry
            .sample_world_y(wx, wz)
            .or_else(|| terrain_cache.sample_height_at_world_xz(wx, wz))
            .unwrap_or(0.0)
    };

    let power = eval.eruption_power.clamp(0.0, 1.0);
    let intensity = (cfg.intensity as f32).clamp(0.15, 2.0);
    let glow_mult = (0.45 + power * 1.15 * intensity).clamp(0.2, 2.6);
    let pulse = 0.88 + 0.12 * (sim_t * 4.2).sin();

    // 1. Crater molten lava lake / boiling magma dome draped onto summit
    let crater_r = (cfg.crater_radius_m as f32).clamp(2.0, 150.0);
    let rings: usize = 4;
    let segs: usize = 20;
    let center_idx = positions.len() as u32;
    let boil_center = 0.25 + 0.35 * power * (sim_t * 3.1).sin().abs();
    positions.push([crater.x, crater.y + 0.35 + boil_center, crater.z]);
    normals.push([0.0, 1.0, 0.0]);
    colors.push([
        (1.65 * glow_mult * pulse).min(2.8),
        (0.95 * glow_mult * pulse).min(2.1),
        (0.24 * glow_mult).min(0.9),
        0.98,
    ]);

    for r_i in 1..=rings {
        let frac = r_i as f32 / rings as f32;
        let rad = crater_r * frac;
        for s_i in 0..segs {
            let ang = (s_i as f32 / segs as f32) * TAU;
            let wx = crater.x + ang.cos() * rad;
            let wz = crater.z + ang.sin() * rad;
            let base_y = sample_h(wx, wz);
            let dome = (1.0 - frac * frac) * (0.45 + 0.45 * power);
            let wave = (ang * 3.0 + sim_t * 2.6 - frac * 5.0).sin() * 0.14 * (1.0 - frac * 0.5);
            positions.push([wx, base_y + 0.28 + dome + wave, wz]);
            normals.push([0.0, 1.0, 0.0]);

            // Hot yellow-white core -> vivid magma orange -> dark cooling basalt rim
            let heat = (1.0 - frac).powf(0.85) * (0.82 + 0.18 * (ang * 4.0 - sim_t * 2.1).sin());
            let col = if r_i == rings {
                [0.20 * glow_mult, 0.06 * glow_mult, 0.02, 0.0]
            } else {
                [
                    (0.35 + 1.35 * heat) * glow_mult * pulse,
                    (0.05 + 0.72 * heat * heat) * glow_mult * pulse,
                    (0.01 + 0.14 * heat.powi(3)) * glow_mult,
                    0.96,
                ]
            };
            colors.push(col);
        }
    }

    // Center fan
    let ring1 = center_idx + 1;
    for s_i in 0..segs {
        let a = ring1 + s_i as u32;
        let b = ring1 + ((s_i + 1) % segs) as u32;
        indices.extend_from_slice(&[center_idx, b, a]);
    }
    // Concentric quads
    for r_i in 1..rings {
        let r_prev = center_idx + 1 + ((r_i - 1) * segs) as u32;
        let r_curr = center_idx + 1 + (r_i * segs) as u32;
        for s_i in 0..segs {
            let next_s = (s_i + 1) % segs;
            let a0 = r_prev + s_i as u32;
            let a1 = r_prev + next_s as u32;
            let b0 = r_curr + s_i as u32;
            let b1 = r_curr + next_s as u32;
            indices.extend_from_slice(&[a0, a1, b1, a0, b1, b0]);
        }
    }

    // 2. Terrain-following molten lava rivers
    if cfg.lava_flow_enabled && eval.lava_progress > 0.01 {
        let prog = eval.lava_progress.clamp(0.0, 1.0);
        let base_width = (crater_r * 0.30 * (0.75 + 0.35 * intensity)).clamp(1.6, 18.0);

        for (stream_idx, path) in lava_paths.iter().enumerate() {
            if path.len() < 2 {
                continue;
            }
            let total_segs = (path.len() - 1) as f32;
            let active_f = (prog * total_segs).max(0.5);
            let full_pts = (active_f.floor() as usize).min(path.len() - 1);
            let frac_tip = (active_f - full_pts as f32).clamp(0.0, 1.0);

            let mut active_pts: Vec<Vec3> = path[..=full_pts].to_vec();
            if full_pts + 1 < path.len() && frac_tip > 0.02 {
                let p0 = path[full_pts];
                let p1 = path[full_pts + 1];
                let tip = p0.lerp(p1, frac_tip);
                let tip_y = sample_h(tip.x, tip.z) + 0.24;
                active_pts.push(Vec3::new(tip.x, tip_y, tip.z));
            }
            if active_pts.len() < 2 {
                continue;
            }

            // 3 vertices per cross-section: [left_crust, center_molten, right_crust]
            let row_base = positions.len() as u32;
            let n_pts = active_pts.len();
            for (i, &p) in active_pts.iter().enumerate() {
                let t_along = i as f32 / (n_pts - 1).max(1) as f32;
                let tangent = if i == 0 {
                    active_pts[1] - active_pts[0]
                } else if i + 1 == n_pts {
                    active_pts[i] - active_pts[i - 1]
                } else {
                    active_pts[i + 1] - active_pts[i - 1]
                };
                let right = Vec2::new(-tangent.z, tangent.x).normalize_or(Vec2::X);
                // Slightly widen on middle slope, taper smoothly at advancing glowing tip
                let width_profile = if t_along > 0.85 {
                    ((1.0 - t_along) / 0.15).max(0.18).sqrt()
                } else {
                    0.85 + 0.35 * (t_along * PI).sin()
                };
                let half_w = base_width * 0.5 * width_profile;

                let lx = p.x - right.x * half_w;
                let lz = p.z - right.y * half_w;
                let rx = p.x + right.x * half_w;
                let rz = p.z + right.y * half_w;

                let ly = sample_h(lx, lz) + 0.14;
                let cy = sample_h(p.x, p.z) + 0.32;
                let ry = sample_h(rx, rz) + 0.14;

                // Animated magma vein pulse scrolling downhill
                let flow_wave =
                    0.5 + 0.5 * (t_along * 12.0 - sim_t * 3.2 + stream_idx as f32 * 1.7).sin();
                let cool = (1.0 - t_along * 0.42).clamp(0.45, 1.0);
                let tip_hot = if t_along > 0.88 { 1.25 } else { 1.0 };
                let core_heat = (0.72 + 0.42 * flow_wave) * cool * tip_hot * glow_mult;

                let edge_col = [
                    0.45 * cool * glow_mult,
                    0.09 * cool * glow_mult,
                    0.02,
                    0.0,
                ];
                let core_col = [
                    (1.55 * core_heat).min(2.6),
                    (0.55 * core_heat + 0.25 * flow_wave).min(1.6),
                    (0.06 * core_heat).min(0.45),
                    0.96,
                ];

                positions.push([lx, ly, lz]);
                normals.push([0.0, 1.0, 0.0]);
                colors.push(edge_col);

                positions.push([p.x, cy, p.z]);
                normals.push([0.0, 1.0, 0.0]);
                colors.push(core_col);

                positions.push([rx, ry, rz]);
                normals.push([0.0, 1.0, 0.0]);
                colors.push(edge_col);
            }

            for i in 0..(n_pts - 1) {
                let r0 = row_base + (i * 3) as u32;
                let r1 = row_base + ((i + 1) * 3) as u32;
                // Left half quad
                indices.extend_from_slice(&[r0, r0 + 1, r1 + 1, r0, r1 + 1, r1]);
                // Right half quad
                indices.extend_from_slice(&[r0 + 1, r0 + 2, r1 + 2, r0 + 1, r1 + 2, r1 + 1]);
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

/// Builds the towering eruption ash column + mushroom cap + terrain-hugging pyroclastic surge clouds.
#[allow(clippy::too_many_arguments)]
fn build_plume_mesh(
    terrain_cache: &TerrainHeightCache,
    primary_entry: &CachedTerrainEntry,
    crater: Vec3,
    cfg: &VolcanoAnimConfig,
    eval: VolcanoPhaseEval,
    pyro_paths: &[Vec<Vec3>],
    cam_pos: Vec3,
    sim_t: f32,
    seed: u32,
) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(2200);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(2200);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(2200);
    let mut indices: Vec<u32> = Vec::with_capacity(4200);

    let power = eval.eruption_power.clamp(0.0, 1.0);
    let growth = eval.plume_growth.clamp(0.0, 1.0);
    if power < 0.02 || growth < 0.02 {
        return empty_mesh();
    }

    let intensity = (cfg.intensity as f32).clamp(0.15, 2.0);
    let crater_r = (cfg.crater_radius_m as f32).clamp(2.0, 150.0);
    let max_h = (cfg.plume_height_m as f32).clamp(15.0, 600.0) * growth;
    let top_r = (cfg.plume_radius_m as f32).clamp(6.0, 220.0) * (0.45 + 0.55 * growth);
    let wind_rad = (cfg.wind_dir_deg as f32).to_radians();
    let wind_vec = Vec2::new(wind_rad.sin(), -wind_rad.cos());
    let wind_spd = (cfg.wind_speed_mps as f32).clamp(0.0, 35.0);

    // Camera basis for crisp volumetric puffs
    let to_cam = (cam_pos - (crater + Vec3::Y * (max_h * 0.35))).normalize_or(Vec3::Z);
    let cam_fwd = -to_cam;
    let cam_right = Vec3::Y.cross(to_cam).normalize_or(Vec3::X);
    let cam_up = to_cam.cross(cam_right).normalize_or(Vec3::Y);

    let is_waspada = cfg.preset == VolcanoPreset::Waspada;
    let stem_count: usize = if is_waspada {
        34
    } else {
        (58.0 + 36.0 * intensity).clamp(48.0, 115.0) as usize
    };
    let cycle_sec = (max_h / (16.0 + 14.0 * intensity)).clamp(4.0, 16.0);

    struct PuffDraw {
        dist_sq: f32,
        center: Vec3,
        rx: f32,
        ry: f32,
        rot: f32,
        core: [f32; 4],
        edge: [f32; 4],
    }
    let mut puffs: Vec<PuffDraw> = Vec::with_capacity(stem_count + 72);

    // 1. Rising eruption column + umbrella cap
    for i in 0..stem_count {
        let h1 = hash_u32(seed + i as u32 * 31 + 7);
        let h2 = hash_u32(seed + i as u32 * 67 + 19);
        let h3 = hash_u32(seed + i as u32 * 101 + 43);
        let age = ((sim_t / cycle_sec) + h1).fract(); // 0 at crater -> 1 at umbrella top

        // Non-linear vertical ascent: fast jet near vent, slows & spreads horizontally into mushroom anvil
        let y_norm = if age < 0.72 {
            age / 0.72 * 0.86
        } else {
            0.86 + ((age - 0.72) / 0.28).powf(0.7) * 0.14
        };
        let y = y_norm * max_h;

        // Horizontal spread: tight column near vent -> broad anvil cap above 70%
        let cap_spread = ((age - 0.58).max(0.0) / 0.42).powf(1.35);
        let spread_r = crater_r * 0.55 + top_r * (0.22 * age + 0.92 * cap_spread) * (0.45 + 0.55 * h2);
        let ang = h3 * TAU + sim_t * (0.25 + 0.35 * h2) * if i % 2 == 0 { 1.0 } else { -1.0 };

        // Downwind drift increases quadratically with height
        let drift = wind_spd * (age * age) * 3.4;
        let px = crater.x + ang.cos() * spread_r + wind_vec.x * drift;
        let pz = crater.z + ang.sin() * spread_r + wind_vec.y * drift;
        let py = crater.y + 1.2 + y;
        let center = Vec3::new(px, py, pz);

        let base_puff_r = crater_r * 0.45 + top_r * (0.16 + 0.34 * age + 0.22 * cap_spread);
        let puff_r = base_puff_r * (0.72 + 0.48 * h2);
        let rx = puff_r * (1.0 + 0.38 * cap_spread);
        let ry = puff_r * (1.05 - 0.28 * cap_spread);

        // Alpha fades in smoothly at vent and dissipates softly at cap edge
        let fade_in = (age / 0.08).clamp(0.0, 1.0);
        let fade_out = ((1.0 - age) / 0.22).clamp(0.0, 1.0);
        let alpha = if is_waspada {
            0.42 * fade_in * fade_out * power
        } else {
            (0.68 + 0.18 * power) * fade_in * fade_out
        };

        // Fiery under-glow at the base of the eruption column!
        let magma_glow = if is_waspada {
            ((1.0 - age * 4.5).max(0.0)).powi(2) * 0.38 * power
        } else {
            ((1.0 - age * 2.8).max(0.0)).powf(1.6) * power * intensity.min(1.5)
        };
        let shade = if is_waspada {
            0.52 + 0.20 * h2
        } else {
            0.13 + 0.14 * y_norm + 0.08 * h2
        };
        let core = [
            (shade + magma_glow * 1.15).min(1.8),
            (shade * 0.96 + magma_glow * 0.42).min(1.1),
            (shade * 0.95 + magma_glow * 0.08).min(0.95),
            alpha.clamp(0.0, 0.88),
        ];
        let edge = [
            (shade * 0.78 + magma_glow * 0.55).min(1.2),
            (shade * 0.76 + magma_glow * 0.18).min(0.8),
            shade * 0.78,
            0.0,
        ];

        puffs.push(PuffDraw {
            dist_sq: center.distance_squared(cam_pos),
            center,
            rx,
            ry,
            rot: h3 * TAU + sim_t * 0.35,
            core,
            edge,
        });
    }

    // 2. Pyroclastic Surge (Awan Panas / Wedhus Gembel) rolling down terrain slopes
    if cfg.pyroclastic_enabled && eval.pyroclastic_progress > 0.02 && !pyro_paths.is_empty() {
        let p_prog = eval.pyroclastic_progress.clamp(0.0, 1.0);
        let sample_h = |wx: f32, wz: f32| -> f32 {
            primary_entry
                .sample_world_y(wx, wz)
                .or_else(|| terrain_cache.sample_height_at_world_xz(wx, wz))
                .unwrap_or(0.0)
        };
        let pyro_streams = pyro_paths.len().min(3);
        let puffs_per_stream = 16usize;

        for (si, path) in pyro_paths.iter().take(pyro_streams).enumerate() {
            if path.len() < 2 {
                continue;
            }
            let max_idx = (path.len() - 1) as f32;
            for pi in 0..puffs_per_stream {
                let hp = hash_u32(seed + si as u32 * 409 + pi as u32 * 53 + 11);
                let frac_along = ((pi as f32 / puffs_per_stream as f32) + (sim_t * 0.22 + hp)).fract()
                    * p_prog;
                let idx_f = frac_along * max_idx;
                let i0 = (idx_f.floor() as usize).min(path.len() - 2);
                let lt = (idx_f - i0 as f32).clamp(0.0, 1.0);
                let base_p = path[i0].lerp(path[i0 + 1], lt);
                let jitter = (hp - 0.5) * crater_r * 0.85;
                let wx = base_p.x + jitter;
                let wz = base_p.z - jitter * 0.7;
                let wy = sample_h(wx, wz) + 2.2 + frac_along * 5.5;
                let center = Vec3::new(wx, wy, wz);

                let rad = (crater_r * 0.42 + frac_along * crater_r * 0.95) * (0.75 + 0.45 * hp);
                let fade = (1.0 - (frac_along / p_prog.max(0.05)).powi(3)).clamp(0.15, 1.0);
                let ember = ((1.0 - frac_along) * 0.55 * power).clamp(0.05, 0.75);
                let shade = 0.22 + 0.12 * hp;
                let core = [
                    shade + ember * 0.95,
                    shade * 0.92 + ember * 0.30,
                    shade * 0.88,
                    (0.72 * fade * power).clamp(0.0, 0.82),
                ];
                let edge = [shade * 0.85, shade * 0.82, shade * 0.80, 0.0];
                puffs.push(PuffDraw {
                    dist_sq: center.distance_squared(cam_pos),
                    center,
                    rx: rad * 1.25,
                    ry: rad * 0.95,
                    rot: hp * TAU - sim_t * 0.8,
                    core,
                    edge,
                });
            }
        }
    }

    // Back-to-front alpha sort so blended volumetric puffs look lush without depth-sorting artifacts
    puffs.sort_by(|a, b| {
        b.dist_sq
            .partial_cmp(&a.dist_sq)
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    for pf in puffs {
        push_billboard_puff(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            pf.center,
            cam_right,
            cam_up,
            cam_fwd,
            pf.rx,
            pf.ry,
            pf.rot,
            pf.core,
            pf.edge,
        );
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

/// Builds glowing ballistic volcanic bombs / lava fountain streaks + falling ash particles.
#[allow(clippy::too_many_arguments)]
fn build_ejecta_and_ash_mesh(
    terrain_cache: &TerrainHeightCache,
    primary_entry: &CachedTerrainEntry,
    crater: Vec3,
    cfg: &VolcanoAnimConfig,
    eval: VolcanoPhaseEval,
    cam_pos: Vec3,
    sim_t: f32,
    seed: u32,
) -> Mesh {
    let power = eval.eruption_power.clamp(0.0, 1.0);
    if power < 0.05 {
        return empty_mesh();
    }

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(1400);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(1400);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(1400);
    let mut indices: Vec<u32> = Vec::with_capacity(2100);

    let sample_h = |wx: f32, wz: f32| -> f32 {
        primary_entry
            .sample_world_y(wx, wz)
            .or_else(|| terrain_cache.sample_height_at_world_xz(wx, wz))
            .unwrap_or(0.0)
    };

    let intensity = (cfg.intensity as f32).clamp(0.15, 2.0);
    let crater_r = (cfg.crater_radius_m as f32).clamp(2.0, 150.0);
    let to_cam = (cam_pos - crater).normalize_or(Vec3::Z);
    let cam_right = Vec3::Y.cross(to_cam).normalize_or(Vec3::X);
    let cam_up = to_cam.cross(cam_right).normalize_or(Vec3::Y);
    let n_cam = [to_cam.x, to_cam.y, to_cam.z];

    // 1. Ballistic Volcanic Bombs & Lava Fountain arcs landing on Terrain 3D
    if cfg.lava_bombs_enabled && power > 0.22 {
        let bomb_count = ((28.0 + 44.0 * intensity) * power).clamp(16.0, 96.0) as usize;
        let max_range = (cfg.bomb_range_m as f32).clamp(10.0, 500.0);
        let gravity = 16.5_f32;

        for i in 0..bomb_count {
            let h1 = hash_u32(seed + i as u32 * 41 + 3);
            let h2 = hash_u32(seed + i as u32 * 73 + 17);
            let h3 = hash_u32(seed + i as u32 * 131 + 29);
            let h4 = hash_u32(seed + i as u32 * 197 + 59);

            let period = 2.4 + 2.6 * h1;
            let local_t = (sim_t + h2 * period) % period;
            let ang = h3 * TAU;
            let dist_target = max_range * (0.20 + 0.80 * h4.powf(0.75));
            let flight_t = (period * 0.72).max(1.2);
            let vh = dist_target / flight_t;
            let peak_h = (crater_r * 1.4 + max_range * (0.28 + 0.42 * h1))
                .clamp(12.0, 180.0)
                * (0.65 + 0.35 * power);
            let vy0 = (2.0 * gravity * peak_h).sqrt();

            let r_start = crater_r * 0.35 * h2;
            let start = Vec3::new(
                crater.x + ang.cos() * r_start,
                crater.y + 0.8,
                crater.z + ang.sin() * r_start,
            );

            let t_clamped = local_t.min(flight_t * 1.35);
            let px = start.x + ang.cos() * vh * t_clamped;
            let pz = start.z + ang.sin() * vh * t_clamped;
            let py = start.y + vy0 * t_clamped - 0.5 * gravity * t_clamped * t_clamped;
            let ground_y = sample_h(px, pz);

            if py > ground_y + 0.25 {
                // In-flight incandescent bomb with velocity-aligned flame tail
                let vel = Vec3::new(
                    ang.cos() * vh,
                    vy0 - gravity * t_clamped,
                    ang.sin() * vh,
                );
                let vdir = vel.normalize_or(Vec3::Y);
                let side = vdir.cross(to_cam).normalize_or(cam_right);
                let tail_len = (vel.length() * 0.14).clamp(1.2, 8.5);
                let width = (0.45 + 0.75 * h4) * (0.7 + 0.4 * intensity);
                let head = Vec3::new(px, py, pz);
                let tail = head - vdir * tail_len;

                let base = positions.len() as u32;
                let head_col = [2.4, 1.35, 0.32, 0.98];
                let tail_col = [1.4, 0.28, 0.03, 0.0];
                positions.push((head - side * width).to_array());
                positions.push((head + side * width).to_array());
                positions.push((tail + side * (width * 0.35)).to_array());
                positions.push((tail - side * (width * 0.35)).to_array());
                normals.extend_from_slice(&[n_cam; 4]);
                colors.extend_from_slice(&[head_col, head_col, tail_col, tail_col]);
                indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
            } else {
                // Impact ember glow right on the terrain slope!
                let over = (ground_y + 0.25 - py) / (vel_down(vy0, gravity, t_clamped).max(8.0));
                if over < 0.75 {
                    let fade = (1.0 - over / 0.75).clamp(0.0, 1.0);
                    let ember_r = (1.4 + 2.2 * (1.0 - fade)) * (0.7 + 0.35 * h4);
                    let c = Vec3::new(px, ground_y + 0.35, pz);
                    let base = positions.len() as u32;
                    let col = [2.1 * fade, 0.65 * fade, 0.08 * fade, 0.85 * fade];
                    positions.push((c - cam_right * ember_r - cam_up * ember_r).to_array());
                    positions.push((c + cam_right * ember_r - cam_up * ember_r).to_array());
                    positions.push((c + cam_right * ember_r + cam_up * ember_r).to_array());
                    positions.push((c - cam_right * ember_r + cam_up * ember_r).to_array());
                    normals.extend_from_slice(&[n_cam; 4]);
                    colors.extend_from_slice(&[col; 4]);
                    indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
                }
            }
        }
    }

    // 2. Volcanic Ash Fall (Hujan Abu Vulkanik) drifting downwind
    if cfg.ash_fall_enabled && power > 0.25 {
        let ash_count = ((95.0 + 110.0 * intensity) * power).clamp(60.0, 220.0) as usize;
        let wind_rad = (cfg.wind_dir_deg as f32).to_radians();
        let wind_vec = Vec2::new(wind_rad.sin(), -wind_rad.cos());
        let wind_spd = (cfg.wind_speed_mps as f32).clamp(0.0, 35.0);
        let spread_r = (cfg.plume_radius_m as f32 * 2.8 + wind_spd * 6.0).clamp(45.0, 380.0);
        let ceiling_h = (cfg.plume_height_m as f32 * 0.85).clamp(35.0, 260.0);

        for i in 0..ash_count {
            let h1 = hash_u32(seed + 9001 + i as u32 * 23);
            let h2 = hash_u32(seed + 17003 + i as u32 * 47);
            let h3 = hash_u32(seed + 29009 + i as u32 * 83);

            let fall_spd = 5.5 + 6.5 * h1;
            let fall_t = (sim_t * fall_spd / ceiling_h + h2).fract();
            let ang = h3 * TAU;
            let dist = spread_r * h1.sqrt();
            let downwind_shift = wind_vec * (wind_spd * 3.8 + fall_t * wind_spd * 5.0);
            let wx = crater.x + ang.cos() * dist + downwind_shift.x + (sim_t * 1.3 + h3 * 9.0).sin() * 2.5;
            let wz = crater.z + ang.sin() * dist + downwind_shift.y + (sim_t * 1.1 + h2 * 7.0).cos() * 2.5;
            let ground_y = sample_h(wx, wz);
            let wy = ground_y + (1.0 - fall_t) * ceiling_h;
            let flake_r = 0.28 + 0.42 * h2;
            let alpha = (0.55 * power * (1.0 - (fall_t - 0.5).abs() * 1.8).clamp(0.0, 1.0)).clamp(0.0, 0.65);

            let c = Vec3::new(wx, wy, wz);
            let col = [0.42, 0.40, 0.38, alpha];
            let base = positions.len() as u32;
            positions.push((c - cam_right * flake_r - cam_up * flake_r).to_array());
            positions.push((c + cam_right * flake_r - cam_up * flake_r).to_array());
            positions.push((c + cam_right * flake_r + cam_up * flake_r).to_array());
            positions.push((c - cam_right * flake_r + cam_up * flake_r).to_array());
            normals.extend_from_slice(&[n_cam; 4]);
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

#[inline]
fn vel_down(vy0: f32, g: f32, t: f32) -> f32 {
    (g * t - vy0).abs()
}

/// Builds concentric KRB III (Red), KRB II (Orange), KRB I (Yellow) tactical hazard rings draped onto the 3D terrain.
fn build_krb_zones_mesh(
    terrain_cache: &TerrainHeightCache,
    primary_entry: &CachedTerrainEntry,
    crater: Vec3,
    cfg: &VolcanoAnimConfig,
) -> Mesh {
    if !cfg.krb_zones_enabled {
        return empty_mesh();
    }
    let sample_h = |wx: f32, wz: f32| -> f32 {
        primary_entry
            .sample_world_y(wx, wz)
            .or_else(|| terrain_cache.sample_height_at_world_xz(wx, wz))
            .unwrap_or(0.0)
    };

    let op = (cfg.krb_opacity as f32).clamp(0.15, 0.95);
    let r3 = cfg.krb3_radius_m as f32;
    let r2 = (cfg.krb2_radius_m as f32).max(r3 + 4.0);
    let r1 = (cfg.krb1_radius_m as f32).max(r2 + 4.0);

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(1024);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(1024);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(1024);
    let mut indices: Vec<u32> = Vec::with_capacity(2400);

    let segs: usize = 64;
    let bands = [
        // (r_inner, r_outer, fill_rgb, border_rgb, y_bias)
        (2.0_f32, r3, [0.94, 0.16, 0.16], [1.0, 0.25, 0.25], 0.44),
        (r3, r2, [0.98, 0.46, 0.08], [1.0, 0.56, 0.12], 0.40),
        (r2, r1, [0.94, 0.74, 0.06], [1.0, 0.85, 0.14], 0.36),
    ];

    for (r_in, r_out, rgb, border_rgb, y_bias) in bands {
        // Translucent contoured zone band (2 radial subdivisions so it hugs slopes accurately)
        let rad_steps = 4usize;
        let base_v = positions.len() as u32;
        for rs in 0..=rad_steps {
            let rf = rs as f32 / rad_steps as f32;
            let r = r_in + (r_out - r_in) * rf;
            let is_outer = rs == rad_steps;
            let col = if is_outer {
                [border_rgb[0], border_rgb[1], border_rgb[2], (op * 1.15).min(0.95)]
            } else {
                [rgb[0], rgb[1], rgb[2], op * 0.34]
            };
            for s in 0..segs {
                let ang = (s as f32 / segs as f32) * TAU;
                let wx = crater.x + ang.cos() * r;
                let wz = crater.z + ang.sin() * r;
                let wy = sample_h(wx, wz) + y_bias;
                positions.push([wx, wy, wz]);
                normals.push([0.0, 1.0, 0.0]);
                colors.push(col);
            }
        }
        for rs in 0..rad_steps {
            let row0 = base_v + (rs * segs) as u32;
            let row1 = base_v + ((rs + 1) * segs) as u32;
            for s in 0..segs {
                let ns = (s + 1) % segs;
                let a0 = row0 + s as u32;
                let a1 = row0 + ns as u32;
                let b0 = row1 + s as u32;
                let b1 = row1 + ns as u32;
                indices.extend_from_slice(&[a0, a1, b1, a0, b1, b0]);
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

/// Evaluates dirty-thunderstorm volcanic lightning inside the ash plume.
fn eval_volcanic_lightning(
    crater: Vec3,
    cfg: &VolcanoAnimConfig,
    eval: VolcanoPhaseEval,
    sim_t: f32,
    seed: u32,
) -> (f32, Option<Vec<Vec3>>) {
    if !cfg.volcanic_lightning_enabled || eval.eruption_power < 0.55 || eval.plume_growth < 0.45 {
        return (0.0, None);
    }
    let interval = (4.8 / (cfg.intensity as f32).clamp(0.5, 2.0)).clamp(2.2, 6.5);
    let slot = (sim_t / interval).floor() as u32;
    let in_slot = sim_t - (slot as f32) * interval;
    let trigger = 0.25 + hash_u32(seed ^ slot.wrapping_mul(2654435761)) * (interval * 0.65);
    let dt = in_slot - trigger;
    if !(0.0..=0.22).contains(&dt) {
        return (0.0, None);
    }
    let flash = (1.0 - dt / 0.22).powf(1.4) * (0.75 + 0.25 * (dt * 95.0).sin().abs());
    let max_h = (cfg.plume_height_m as f32) * eval.plume_growth;
    let wind_rad = (cfg.wind_dir_deg as f32).to_radians();
    let wind_vec = Vec2::new(wind_rad.sin(), -wind_rad.cos());
    let drift = (cfg.wind_speed_mps as f32) * 1.8;

    let h_ang = hash_u32(seed + slot * 53 + 7) * TAU;
    let r_off = (cfg.plume_radius_m as f32) * 0.35;
    let top = Vec3::new(
        crater.x + h_ang.cos() * r_off + wind_vec.x * drift,
        crater.y + max_h * 0.85,
        crater.z + h_ang.sin() * r_off + wind_vec.y * drift,
    );
    let bot = Vec3::new(
        crater.x - h_ang.cos() * (r_off * 0.45) + wind_vec.x * (drift * 0.25),
        crater.y + max_h * 0.16,
        crater.z - h_ang.sin() * (r_off * 0.45) + wind_vec.y * (drift * 0.25),
    );

    let segs = 8usize;
    let mut pts = Vec::with_capacity(segs + 1);
    for s in 0..=segs {
        let f = s as f32 / segs as f32;
        let p = top.lerp(bot, f);
        let j_scale = if s == 0 || s == segs {
            0.0
        } else {
            (cfg.plume_radius_m as f32 * 0.22).clamp(3.0, 18.0)
        };
        let jx = (hash_u32(seed + slot * 199 + s as u32 * 17) - 0.5) * 2.0 * j_scale;
        let jz = (hash_u32(seed + slot * 311 + s as u32 * 29) - 0.5) * 2.0 * j_scale;
        pts.push(Vec3::new(p.x + jx, p.y, p.z + jz));
    }
    (flash * eval.eruption_power, Some(pts))
}

#[allow(clippy::too_many_arguments)]
pub fn volcano_fx_visual_system(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<AppState>,
    (playback, terrain_cache): (Res<PlaybackState>, Res<TerrainHeightCache>),
    mut pool: ResMut<VolcanoFxPool>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cam_q: Query<(&TacticalCamera, &GlobalTransform)>,
    mut light_q: Query<(&mut Transform, &mut PointLight), With<VolcanoFxEntity>>,
    mut gizmos: Gizmos,
) {
    pool.max_dim = 0.0;
    pool.max_flash = 0.0;

    if !state.is_3d_map_screen() {
        for (_, rig) in pool.rigs.drain() {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
        return;
    }

    let Ok((_tcam, cam_gtf)) = cam_q.single() else {
        return;
    };
    let cam_pos = cam_gtf.translation();
    let wall_t = time.elapsed_secs();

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

    let volcano_anims: Vec<_> = state
        .anims
        .iter()
        .filter(|a| is_volcano_anim(a))
        .cloned()
        .collect();

    let mut active_ids = HashSet::new();

    for anim in &volcano_anims {
        let hidden = state.hidden_entity_ids.contains(&anim.id);
        if hidden {
            continue;
        }
        let cfg = parse_volcano_anim_config(anim);
        let Some(terrain_id) = cfg.terrain_marker_id else {
            state
                .environment_status
                .insert(anim.id, "Belum memilih Terrain 3D".into());
            continue;
        };
        let Some(entry) = terrain_cache.entries.get(&terrain_id) else {
            state
                .environment_status
                .insert(anim.id, "Terrain 3D tidak ditemukan / tersembunyi".into());
            continue;
        };
        if !entry.visible {
            state
                .environment_status
                .insert(anim.id, "Terrain 3D disembunyikan".into());
            continue;
        }

        let is_selected = state.selected == SelectedEntity::Anim(anim.id);
        let track = playback.tracks.get(&anim.id);
        let in_scope = preview_scope
            .as_ref()
            .is_none_or(|s| s.contains(&anim.id));
        let track_active = in_scope
            && track.is_some_and(|tr| {
                matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused)
            });
        let track_finished = in_scope
            && track.is_some_and(|tr| tr.status == AnimRunStatus::Finished);

        let (should_show, sim_t, eval, status_txt) = if playback.play_test_mode {
            if track_active || track_finished {
                let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                if tr_t < cfg.delay_sec {
                    (
                        false,
                        0.0_f32,
                        VolcanoPhaseEval {
                            phase_label: "Standby",
                            eruption_power: 0.0,
                            plume_growth: 0.0,
                            lava_progress: 0.0,
                            pyroclastic_progress: 0.0,
                        },
                        format!("Jeda awal: {:.1} dtk", cfg.delay_sec - tr_t),
                    )
                } else {
                    let el = tr_t - cfg.delay_sec;
                    let ev = cfg.evaluate_at(el);
                    (
                        true,
                        el as f32,
                        ev,
                        format!("{}  •  {:.1} dtk", ev.phase_label, el),
                    )
                }
            } else {
                (
                    false,
                    0.0,
                    VolcanoPhaseEval {
                        phase_label: "Standby",
                        eruption_power: 0.0,
                        plume_growth: 0.0,
                        lava_progress: 0.0,
                        pyroclastic_progress: 0.0,
                    },
                    "Standby (belum meletus)".into(),
                )
            }
        } else if is_editor_preview && track_active {
            let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
            let el = (tr_t - cfg.delay_sec).max(0.0);
            let ev = cfg.evaluate_at(el);
            (
                true,
                el as f32,
                ev,
                format!("Preview {}  •  {:.1} dtk", ev.phase_label, el),
            )
        } else if cfg.always_preview_in_editor || is_selected {
            // In Editor live preview, show full vivid eruption cycling smoothly so the user can tune every slider live
            let ev = VolcanoPhaseEval {
                phase_label: "Preview Editor",
                eruption_power: if cfg.preset == VolcanoPreset::Waspada {
                    0.55
                } else {
                    1.0
                },
                plume_growth: 1.0,
                lava_progress: if cfg.lava_flow_enabled { 0.85 } else { 0.0 },
                pyroclastic_progress: if cfg.pyroclastic_enabled { 0.75 } else { 0.0 },
            };
            (
                true,
                wall_t,
                ev,
                format!("Preview Editor ({})", cfg.preset.label()),
            )
        } else {
            (
                false,
                0.0,
                VolcanoPhaseEval {
                    phase_label: "Standby",
                    eruption_power: 0.0,
                    plume_growth: 0.0,
                    lava_progress: 0.0,
                    pyroclastic_progress: 0.0,
                },
                "Standby".into(),
            )
        };

        state.environment_status.insert(anim.id, status_txt);

        let crater = resolve_volcano_crater_world(entry, &cfg);

        // Draw crisp crater marker ring in Plot Editor when selected
        if !playback.play_test_mode && is_selected {
            let segs = 32usize;
            let r = cfg.crater_radius_m as f32;
            let col = Color::srgb(1.0, 0.56, 0.14);
            for s in 0..segs {
                let a0 = (s as f32 / segs as f32) * TAU;
                let a1 = ((s + 1) as f32 / segs as f32) * TAU;
                let x0 = crater.x + a0.cos() * r;
                let z0 = crater.z + a0.sin() * r;
                let x1 = crater.x + a1.cos() * r;
                let z1 = crater.z + a1.sin() * r;
                let y0 = entry.sample_world_y(x0, z0).unwrap_or(crater.y) + 0.55;
                let y1 = entry.sample_world_y(x1, z1).unwrap_or(crater.y) + 0.55;
                gizmos.line(Vec3::new(x0, y0, z0), Vec3::new(x1, y1, z1), col);
            }
        }

        if !should_show {
            continue;
        }
        active_ids.insert(anim.id);

        if !pool.rigs.contains_key(&anim.id) {
            let lava_mesh = meshes.add(empty_mesh());
            let lava_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let lava_entity = commands
                .spawn((
                    Mesh3d(lava_mesh.clone()),
                    MeshMaterial3d(lava_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    VolcanoFxEntity,
                ))
                .id();

            let plume_mesh = meshes.add(empty_mesh());
            let plume_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let plume_entity = commands
                .spawn((
                    Mesh3d(plume_mesh.clone()),
                    MeshMaterial3d(plume_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    VolcanoFxEntity,
                ))
                .id();

            let ejecta_mesh = meshes.add(empty_mesh());
            let ejecta_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let ejecta_entity = commands
                .spawn((
                    Mesh3d(ejecta_mesh.clone()),
                    MeshMaterial3d(ejecta_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    VolcanoFxEntity,
                ))
                .id();

            let krb_mesh = meshes.add(empty_mesh());
            let krb_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let krb_entity = commands
                .spawn((
                    Mesh3d(krb_mesh.clone()),
                    MeshMaterial3d(krb_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    VolcanoFxEntity,
                ))
                .id();

            let light_entity = commands
                .spawn((
                    PointLight {
                        color: Color::srgb(1.0, 0.36, 0.08),
                        intensity: 0.0,
                        range: 180.0,
                        shadow_maps_enabled: false,
                        ..default()
                    },
                    Transform::from_translation(crater + Vec3::Y * 4.0),
                    VolcanoFxEntity,
                ))
                .id();

            pool.rigs.insert(
                anim.id,
                VolcanoRig {
                    lava_entity,
                    lava_mesh,
                    lava_mat,
                    plume_entity,
                    plume_mesh,
                    plume_mat,
                    ejecta_entity,
                    ejecta_mesh,
                    ejecta_mat,
                    krb_entity,
                    krb_mesh,
                    krb_mat,
                    light_entity,
                },
            );
        }

        let seed = (anim.id.as_u128() as u32) ^ 0x9e37_79b9;
        let lava_paths = if cfg.lava_flow_enabled {
            trace_slope_paths(
                &terrain_cache,
                entry,
                crater,
                cfg.crater_radius_m as f32,
                cfg.lava_stream_count as usize,
                cfg.lava_reach_m as f32,
                seed,
            )
        } else {
            Vec::new()
        };
        let pyro_paths = if cfg.pyroclastic_enabled {
            trace_slope_paths(
                &terrain_cache,
                entry,
                crater,
                cfg.crater_radius_m as f32,
                3,
                cfg.pyroclastic_reach_m as f32,
                seed ^ 0x45d9_f3b,
            )
        } else {
            Vec::new()
        };

        if let Some(rig) = pool.rigs.get(&anim.id) {
            let l_mesh = build_lava_mesh(
                &terrain_cache,
                entry,
                crater,
                &cfg,
                eval,
                &lava_paths,
                sim_t,
            );
            if let Some(mut m) = meshes.get_mut(&rig.lava_mesh) {
                *m = l_mesh;
            }

            let p_mesh = build_plume_mesh(
                &terrain_cache,
                entry,
                crater,
                &cfg,
                eval,
                &pyro_paths,
                cam_pos,
                sim_t,
                seed,
            );
            if let Some(mut m) = meshes.get_mut(&rig.plume_mesh) {
                *m = p_mesh;
            }

            let e_mesh = build_ejecta_and_ash_mesh(
                &terrain_cache,
                entry,
                crater,
                &cfg,
                eval,
                cam_pos,
                sim_t,
                seed,
            );
            if let Some(mut m) = meshes.get_mut(&rig.ejecta_mesh) {
                *m = e_mesh;
            }

            let k_mesh = build_krb_zones_mesh(&terrain_cache, entry, crater, &cfg);
            if let Some(mut m) = meshes.get_mut(&rig.krb_mesh) {
                *m = k_mesh;
            }

            if let Ok((mut ltf, mut pt)) = light_q.get_mut(rig.light_entity) {
                let flicker = 0.82 + 0.18 * (sim_t * 7.3).sin() * (sim_t * 3.1).cos();
                let power = eval.eruption_power * (cfg.intensity as f32);
                ltf.translation = crater + Vec3::Y * ((cfg.crater_radius_m as f32) * 0.45 + 3.0);
                pt.intensity = 1_800_000.0 * power * flicker;
                pt.range = ((cfg.crater_radius_m as f32) * 7.0 + 90.0).clamp(90.0, 520.0);
            }
        }

        // Atmospheric dimming & volcanic lightning
        pool.max_dim = pool
            .max_dim
            .max((cfg.atmosphere_dim_strength as f32) * eval.eruption_power);
        let (v_flash, bolt) = eval_volcanic_lightning(crater, &cfg, eval, sim_t, seed);
        if v_flash > 0.01 {
            pool.max_flash = pool.max_flash.max(v_flash);
            if let Some(pts) = bolt {
                let bolt_col = Color::srgba(0.92, 0.82, 1.0, v_flash.clamp(0.2, 1.0));
                for w in pts.windows(2) {
                    gizmos.line(w[0], w[1], bolt_col);
                }
            }
        }
    }

    // Despawn inactive volcano rigs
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
    use crate::scene::terrain::{TerrainConfig, TerrainPreset, build_terrain_mesh};

    fn mountain_cache_entry() -> (CachedTerrainEntry, TerrainHeightCache) {
        let cfg = TerrainConfig::default_for(TerrainPreset::Mountain);
        let (_, heights) = build_terrain_mesh(&cfg);
        let id = Uuid::new_v4();
        let entry = CachedTerrainEntry {
            id,
            visible: true,
            width_m: cfg.width_m,
            depth_m: cfg.depth_m,
            res: cfg.clamped_res() as usize,
            heights,
            world_origin: Vec3::ZERO,
            rot_y_rad: 0.0,
            scale: Vec3::ONE,
            min_y: 0.0,
            max_y: cfg.max_height_m * 1.2,
        };
        let mut cache = TerrainHeightCache::default();
        cache.entries.insert(id, entry.clone());
        (entry, cache)
    }

    #[test]
    fn auto_detect_crater_finds_mountain_summit_and_offsets() {
        let (entry, _) = mountain_cache_entry();
        let mut cfg = VolcanoAnimConfig::default_for(VolcanoPreset::Explosive);
        cfg.auto_detect_peak = true;
        let summit = resolve_volcano_crater_world(&entry, &cfg);
        assert!(summit.y > 12.0, "expected mountain summit, got y={}", summit.y);

        cfg.crater_offset_x_m = 25.0;
        let shifted = resolve_volcano_crater_world(&entry, &cfg);
        assert!(shifted.x > summit.x + 20.0);
        assert!(shifted.y < summit.y, "slope offset should sit lower than summit");
    }

    #[test]
    fn volcano_lava_plume_ejecta_and_krb_meshes_build_cleanly() {
        let (entry, cache) = mountain_cache_entry();
        let mut cfg = VolcanoAnimConfig::default_for(VolcanoPreset::Catastrophic);
        cfg.krb_zones_enabled = true;
        let crater = resolve_volcano_crater_world(&entry, &cfg);
        let eval = cfg.evaluate_at(15.0);
        assert!(eval.eruption_power > 0.8);
        assert!(eval.lava_progress > 0.0);

        let paths = trace_slope_paths(&cache, &entry, crater, 10.0, 4, 80.0, 42);
        assert_eq!(paths.len(), 4);
        for p in &paths {
            assert!(p.len() >= 8);
            assert!(p.last().unwrap().y < p.first().unwrap().y);
        }

        let lava_m = build_lava_mesh(&cache, &entry, crater, &cfg, eval, &paths, 15.0);
        assert!(lava_m.count_vertices() > 100);
        let plume_m = build_plume_mesh(
            &cache,
            &entry,
            crater,
            &cfg,
            eval,
            &paths,
            Vec3::new(0.0, 120.0, 180.0),
            15.0,
            42,
        );
        assert!(plume_m.count_vertices() > 200);
        let ejecta_m = build_ejecta_and_ash_mesh(
            &cache,
            &entry,
            crater,
            &cfg,
            eval,
            Vec3::new(0.0, 120.0, 180.0),
            15.0,
            42,
        );
        assert!(ejecta_m.count_vertices() > 100);
        let krb_m = build_krb_zones_mesh(&cache, &entry, crater, &cfg);
        assert!(krb_m.count_vertices() > 200);
    }
}
