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
        TornadoMotion, WindAnimConfig, WindCoverage, WindSimMode, is_wind_anim,
        parse_wind_anim_config,
    },
    group_anim::collect_group_descendant_ids,
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    scene::terrain::TerrainHeightCache,
    state::{AnimRunStatus, AppState, PlaybackState, SelectedEntity},
};

#[derive(Component)]
pub struct WindFxEntity;

#[derive(Debug, Clone)]
pub struct WindHudAlert {
    pub name: String,
    pub mode_tag: String,
    pub speed_kmh: f64,
    pub detail_line: String,
    pub is_tornado: bool,
    pub gust_level: f32,
}

struct WindRig {
    primary_entity: Entity,
    primary_mesh: Handle<Mesh>,
    primary_mat: Handle<StandardMaterial>,
    debris_entity: Entity,
    debris_mesh: Handle<Mesh>,
    debris_mat: Handle<StandardMaterial>,
    danger_entity: Entity,
    danger_mesh: Handle<Mesh>,
    danger_mat: Handle<StandardMaterial>,
}

impl WindRig {
    fn despawn(
        self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        commands.entity(self.primary_entity).despawn();
        commands.entity(self.debris_entity).despawn();
        commands.entity(self.danger_entity).despawn();
        meshes.remove(self.primary_mesh.id());
        meshes.remove(self.debris_mesh.id());
        meshes.remove(self.danger_mesh.id());
        materials.remove(self.primary_mat.id());
        materials.remove(self.debris_mat.id());
        materials.remove(self.danger_mat.id());
    }
}

#[derive(Resource, Default)]
pub struct WindFxPool {
    rigs: HashMap<Uuid, WindRig>,
    pub max_dim: f32,
    pub max_flash: f32,
    pub shake_offset_local: Vec3,
    pub shake_roll_rad: f32,
    pub active_hud_alerts: Vec<WindHudAlert>,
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

/// Samples position `(x, z)` along a local XZ path polyline at distance `dist_m`.
pub fn sample_path_xz(path: &[Vec2], dist_m: f32, loop_path: bool) -> (Vec2, f32) {
    if path.is_empty() {
        return (Vec2::ZERO, 0.0);
    }
    if path.len() == 1 {
        return (path[0], 0.0);
    }
    let mut total_len = 0.0_f32;
    let mut seg_lens = Vec::with_capacity(path.len() - 1);
    for w in path.windows(2) {
        let l = w[0].distance(w[1]);
        seg_lens.push(l);
        total_len += l;
    }
    if total_len < 1e-4 {
        return (path[0], 0.0);
    }
    let mut d = if loop_path {
        dist_m.rem_euclid(total_len)
    } else {
        dist_m.clamp(0.0, total_len)
    };
    for (i, &sl) in seg_lens.iter().enumerate() {
        if d <= sl || i + 1 == seg_lens.len() {
            let t = if sl > 1e-4 { (d / sl).clamp(0.0, 1.0) } else { 0.0 };
            return (path[i].lerp(path[i + 1], t), total_len);
        }
        d -= sl;
    }
    (*path.last().unwrap(), total_len)
}

/// Computes organic S-curve centerline sway for the tornado funnel at normalized height `u in 0..1`.
#[inline]
fn tornado_center_at_u(
    base_xz: Vec2,
    u: f32,
    height_m: f32,
    gust: f32,
    sim_t: f32,
    seed_phase: f32,
) -> Vec2 {
    let sway_amp = height_m * (0.045 + 0.095 * gust) * (u * PI).sin();
    let tilt_amp = height_m * (0.03 + 0.05 * gust) * u * u;
    let sx = (sim_t * 1.35 + u * 4.2 + seed_phase).sin() * sway_amp
        + (sim_t * 0.55 + seed_phase).cos() * tilt_amp;
    let sz = (sim_t * 1.12 + u * 3.7 + seed_phase * 1.7).cos() * sway_amp
        + (sim_t * 0.48 + seed_phase).sin() * tilt_amp;
    base_xz + Vec2::new(sx, sz)
}

/// Builds the 3D double-shell twisting tornado funnel cloud + rotating storm wall cloud.
#[allow(clippy::too_many_arguments)]
fn build_tornado_funnel_mesh(
    base_xz: Vec2,
    ground_y: f32,
    cfg: &WindAnimConfig,
    ramp: f32,
    sim_t: f32,
    seed: u32,
) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(1800);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(1800);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(1800);
    let mut indices: Vec<u32> = Vec::with_capacity(5400);

    let base_r = (cfg.funnel_base_radius_m as f32).clamp(3.0, 120.0);
    let top_r = (cfg.funnel_top_radius_m as f32).max(base_r + 5.0);
    let height_m = (cfg.funnel_height_m as f32).clamp(25.0, 450.0);
    let gust = (cfg.gust_turbulence as f32).clamp(0.0, 1.0);
    let intensity = (cfg.intensity as f32).clamp(0.2, 2.0);
    let swirl_spd = ((cfg.wind_speed_kmh as f32) / 30.0).clamp(1.2, 14.0);
    let tint = parse_hex_rgb(&cfg.color_hex, [0.58, 0.64, 0.72]);
    let seed_phase = hash_u32(seed) * TAU;

    let v_rings: usize = 20;
    let a_segs: usize = 28;

    // Emit 2 coaxial shells: inner dense funnel core + outer misty vortex sheath
    let shells = [
        (1.00_f32, 0.72_f32, 0.76_f32, 1.0_f32),
        (1.34_f32, 0.34_f32, 1.02_f32, -0.65_f32),
    ];

    for (r_scale, alpha_scale, shade_scale, spin_mult) in shells {
        let base_v = positions.len() as u32;
        for ri in 0..=v_rings {
            let u = ri as f32 / v_rings as f32;
            let c_xz = tornado_center_at_u(base_xz, u, height_m, gust, sim_t, seed_phase);
            let y = ground_y + u * height_m;
            // Trumpet / funnel profile: tight at touchdown, graceful concave flare into wall cloud
            let flare = base_r + (top_r - base_r) * u.powf(1.75);
            let rad = flare * r_scale;

            // Fade softly at top into wall cloud and slightly at very bottom into dust skirt
            let end_fade = (u / 0.06).clamp(0.45, 1.0) * ((1.0 - u) / 0.10).clamp(0.35, 1.0);

            for si in 0..a_segs {
                let ang = (si as f32 / a_segs as f32) * TAU;
                // Dynamic helical ripple so rotation is unmistakably visible
                let spiral_phase = ang * 4.0 - u * 15.0 + sim_t * swirl_spd * spin_mult;
                let ripple = 1.0 + 0.08 * spiral_phase.sin() + 0.04 * (ang * 7.0 + sim_t * 6.0).cos();
                let r_local = rad * ripple;
                let wx = c_xz.x + ang.cos() * r_local;
                let wz = c_xz.y + ang.sin() * r_local;

                let band = 0.5 + 0.5 * spiral_phase.sin();
                // Lower section picks up earthy dust tint; upper section becomes darker storm cloud
                let dust_mix = (1.0 - u * 1.8).clamp(0.0, 1.0) * 0.42;
                let shade = (0.34 + 0.32 * band + 0.14 * (1.0 - u)) * shade_scale;
                let cr = (tint[0] * (1.0 - dust_mix) + 0.56 * dust_mix) * shade;
                let cg = (tint[1] * (1.0 - dust_mix) + 0.48 * dust_mix) * shade;
                let cb = (tint[2] * (1.0 - dust_mix) + 0.38 * dust_mix) * shade;
                let a = (alpha_scale * (0.55 + 0.45 * band) * end_fade * ramp * (0.7 + 0.25 * intensity))
                    .clamp(0.0, 0.88);

                positions.push([wx, y, wz]);
                normals.push([ang.cos(), 0.2, ang.sin()]);
                colors.push([cr, cg, cb, a]);
            }
        }
        for ri in 0..v_rings {
            let row0 = base_v + (ri * a_segs) as u32;
            let row1 = base_v + ((ri + 1) * a_segs) as u32;
            for si in 0..a_segs {
                let ns = (si + 1) % a_segs;
                let a0 = row0 + si as u32;
                let a1 = row0 + ns as u32;
                let b0 = row1 + si as u32;
                let b1 = row1 + ns as u32;
                indices.extend_from_slice(&[a0, a1, b1, a0, b1, b0]);
            }
        }
    }

    // 2. Rotating Dark Storm Wall Cloud Canopy at funnel top
    if cfg.wall_cloud_enabled {
        let top_c = tornado_center_at_u(base_xz, 1.0, height_m, gust, sim_t, seed_phase);
        let cloud_y = ground_y + height_m * 0.98;
        let cloud_r = (top_r * 3.1).clamp(60.0, 520.0);
        let c_rings = 5usize;
        let c_segs = 28usize;

        let center_idx = positions.len() as u32;
        positions.push([top_c.x, cloud_y - 3.5, top_c.y]);
        normals.push([0.0, -1.0, 0.0]);
        colors.push([0.14, 0.16, 0.20, (0.86 * ramp).clamp(0.0, 0.90)]);

        for ri in 1..=c_rings {
            let frac = ri as f32 / c_rings as f32;
            let rad = cloud_r * frac;
            for si in 0..c_segs {
                let ang = (si as f32 / c_segs as f32) * TAU - sim_t * (swirl_spd * 0.18);
                let wave = (ang * 3.0 + frac * 5.0 - sim_t * 1.4).sin() * 4.5 * frac;
                let wx = top_c.x + ang.cos() * rad;
                let wz = top_c.y + ang.sin() * rad;
                let wy = cloud_y + frac * 14.0 + wave;
                let edge_fade = (1.0 - frac).powf(1.25);
                let shade = 0.14 + 0.14 * frac + 0.05 * (ang * 5.0).sin();
                positions.push([wx, wy, wz]);
                normals.push([0.0, -1.0, 0.0]);
                colors.push([
                    shade * 0.92,
                    shade * 0.96,
                    shade * 1.06,
                    (0.84 * edge_fade * ramp).clamp(0.0, 0.88),
                ]);
            }
        }
        let ring1 = center_idx + 1;
        for si in 0..c_segs {
            let a = ring1 + si as u32;
            let b = ring1 + ((si + 1) % c_segs) as u32;
            indices.extend_from_slice(&[center_idx, a, b]);
        }
        for ri in 1..c_rings {
            let r0 = center_idx + 1 + ((ri - 1) * c_segs) as u32;
            let r1 = center_idx + 1 + (ri * c_segs) as u32;
            for si in 0..c_segs {
                let ns = (si + 1) % c_segs;
                let a0 = r0 + si as u32;
                let a1 = r0 + ns as u32;
                let b0 = r1 + si as u32;
                let b1 = r1 + ns as u32;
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

/// Builds helical vortex wind ribbons + touchdown dust cloud + swirling airborne debris for Tornado mode.
#[allow(clippy::too_many_arguments)]
fn build_tornado_debris_mesh(
    terrain_cache: &TerrainHeightCache,
    base_xz: Vec2,
    ground_y: f32,
    cfg: &WindAnimConfig,
    cam_pos: Vec3,
    ramp: f32,
    sim_t: f32,
    seed: u32,
) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(2000);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(2000);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(2000);
    let mut indices: Vec<u32> = Vec::with_capacity(4200);

    let base_r = (cfg.funnel_base_radius_m as f32).clamp(3.0, 120.0);
    let top_r = (cfg.funnel_top_radius_m as f32).max(base_r + 5.0);
    let height_m = (cfg.funnel_height_m as f32).clamp(25.0, 450.0);
    let gust = (cfg.gust_turbulence as f32).clamp(0.0, 1.0);
    let intensity = (cfg.intensity as f32).clamp(0.2, 2.0);
    let swirl_spd = ((cfg.wind_speed_kmh as f32) / 26.0).clamp(1.5, 16.0);
    let seed_phase = hash_u32(seed) * TAU;

    let to_cam = (cam_pos - Vec3::new(base_xz.x, ground_y + height_m * 0.3, base_xz.y))
        .normalize_or(Vec3::Z);
    let cam_right = Vec3::Y.cross(to_cam).normalize_or(Vec3::X);
    let cam_up = to_cam.cross(cam_right).normalize_or(Vec3::Y);
    let n_cam = [to_cam.x, to_cam.y, to_cam.z];

    // 1. Helical Wind Ribbons corkscrewing upward around the funnel
    let ribbon_count = ((7.0 + 7.0 * intensity) as usize).clamp(6, 16);
    let segs = 12usize;
    for ri in 0..ribbon_count {
        let h1 = hash_u32(seed + ri as u32 * 37 + 5);
        let h2 = hash_u32(seed + ri as u32 * 71 + 19);
        let cycle = (sim_t * (0.28 + 0.16 * h1) + h2).fract();
        let u_start = (cycle - 0.34).max(0.0);
        let u_end = cycle.min(0.96);
        if u_end - u_start < 0.05 {
            continue;
        }
        let rib_w = (base_r * 0.14).clamp(0.55, 4.5);
        let base_v = positions.len() as u32;
        for si in 0..=segs {
            let f = si as f32 / segs as f32;
            let u = u_start + (u_end - u_start) * f;
            let c_xz = tornado_center_at_u(base_xz, u, height_m, gust, sim_t, seed_phase);
            let rad = (base_r + (top_r - base_r) * u.powf(1.75)) * (1.28 + 0.32 * h1);
            let ang = h2 * TAU + u * 11.5 - sim_t * swirl_spd * 0.9;
            let px = c_xz.x + ang.cos() * rad;
            let pz = c_xz.y + ang.sin() * rad;
            let py = ground_y + u * height_m;
            let p = Vec3::new(px, py, pz);
            let a = (f * PI).sin() * 0.56 * ramp;
            let col = [0.84, 0.88, 0.94, a.clamp(0.0, 0.62)];
            positions.push((p - Vec3::Y * rib_w).to_array());
            positions.push((p + Vec3::Y * rib_w).to_array());
            normals.extend_from_slice(&[n_cam; 2]);
            colors.extend_from_slice(&[col; 2]);
        }
        for si in 0..segs {
            let i0 = base_v + (si * 2) as u32;
            let i1 = i0 + 2;
            indices.extend_from_slice(&[i0, i0 + 1, i1 + 1, i0, i1 + 1, i1]);
        }
    }

    // 2. Touchdown Dust Skirt & Swirling Airborne Debris
    if cfg.debris_enabled {
        let dust_count = 20usize;
        let dust_r_ring = (base_r * 2.2).clamp(8.0, 140.0);
        for di in 0..dust_count {
            let h1 = hash_u32(seed + 4001 + di as u32 * 29);
            let h2 = hash_u32(seed + 8009 + di as u32 * 61);
            let age = ((sim_t * 0.55) + h1).fract();
            let ang = h2 * TAU - sim_t * (swirl_spd * 0.55);
            let rad = base_r * 0.75 + dust_r_ring * age * (0.65 + 0.55 * h1);
            let wx = base_xz.x + ang.cos() * rad;
            let wz = base_xz.y + ang.sin() * rad;
            let gy = terrain_cache.sample_height_at_world_xz(wx, wz).unwrap_or(ground_y);
            let wy = gy + 1.4 + age * (base_r * 0.95).clamp(5.0, 26.0);
            let puff_r = (base_r * 0.55).clamp(3.2, 28.0) * (0.6 + 0.9 * age);
            let alpha = (0.48 * ramp * (1.0 - age) * (age / 0.18).clamp(0.0, 1.0)).clamp(0.0, 0.52);
            let col = [0.54, 0.46, 0.38, alpha];
            let c = Vec3::new(wx, wy, wz);
            let base = positions.len() as u32;
            positions.push((c - cam_right * puff_r - cam_up * puff_r * 0.72).to_array());
            positions.push((c + cam_right * puff_r - cam_up * puff_r * 0.72).to_array());
            positions.push((c + cam_right * puff_r + cam_up * puff_r * 0.72).to_array());
            positions.push((c - cam_right * puff_r + cam_up * puff_r * 0.72).to_array());
            normals.extend_from_slice(&[n_cam; 4]);
            colors.extend_from_slice(&[col; 4]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }

        let frag_count = ((55.0 * cfg.debris_density as f32 * intensity) as usize).clamp(20, 150);
        for fi in 0..frag_count {
            let h1 = hash_u32(seed + 15013 + fi as u32 * 43);
            let h2 = hash_u32(seed + 25031 + fi as u32 * 83);
            let h3 = hash_u32(seed + 35051 + fi as u32 * 107);
            let u = ((sim_t * (0.22 + 0.25 * h1)) + h2).fract();
            let c_xz = tornado_center_at_u(base_xz, u * 0.78, height_m, gust, sim_t, seed_phase);
            let rad = (base_r + (top_r - base_r) * (u * 0.78).powf(1.6)) * (1.15 + 0.95 * h3);
            let ang = h3 * TAU - sim_t * swirl_spd * (0.85 + 0.55 * h1);
            let px = c_xz.x + ang.cos() * rad;
            let pz = c_xz.y + ang.sin() * rad;
            let py = ground_y + 1.0 + u * height_m * 0.78;
            let sz = (0.55 + 1.35 * h2) * (0.75 + 0.35 * intensity);
            let spin = sim_t * (5.0 + 7.0 * h1) + h3 * TAU;
            let (ss, cs) = spin.sin_cos();
            let r_ax = cam_right * cs + cam_up * ss;
            let u_ax = -cam_right * ss + cam_up * cs;
            let fade = (u / 0.08).clamp(0.0, 1.0) * ((1.0 - u) / 0.18).clamp(0.0, 1.0);
            // Varied dark foliage / wood / metallic debris fragments
            let col = match fi % 3 {
                0 => [0.24, 0.20, 0.16, 0.88 * fade * ramp],
                1 => [0.34, 0.36, 0.26, 0.85 * fade * ramp],
                _ => [0.46, 0.42, 0.38, 0.82 * fade * ramp],
            };
            let c = Vec3::new(px, py, pz);
            let base = positions.len() as u32;
            positions.push((c - r_ax * sz - u_ax * (sz * 0.48)).to_array());
            positions.push((c + r_ax * sz - u_ax * (sz * 0.48)).to_array());
            positions.push((c + r_ax * sz + u_ax * (sz * 0.48)).to_array());
            positions.push((c - r_ax * sz + u_ax * (sz * 0.48)).to_array());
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

/// Builds linear high-speed wind gust ribbons + blowing debris for Strong Wind / Cyclone mode.
#[allow(clippy::too_many_arguments)]
fn build_strong_wind_meshes(
    terrain_cache: &TerrainHeightCache,
    center_xz: Vec2,
    radius_m: f32,
    ceiling_m: f32,
    cfg: &WindAnimConfig,
    cam_pos: Vec3,
    ramp: f32,
    sim_t: f32,
    seed: u32,
) -> (Mesh, Mesh) {
    let mut r_pos: Vec<[f32; 3]> = Vec::with_capacity(2200);
    let mut r_norm: Vec<[f32; 3]> = Vec::with_capacity(2200);
    let mut r_col: Vec<[f32; 4]> = Vec::with_capacity(2200);
    let mut r_idx: Vec<u32> = Vec::with_capacity(3600);

    let mut d_pos: Vec<[f32; 3]> = Vec::with_capacity(1000);
    let mut d_norm: Vec<[f32; 3]> = Vec::with_capacity(1000);
    let mut d_col: Vec<[f32; 4]> = Vec::with_capacity(1000);
    let mut d_idx: Vec<u32> = Vec::with_capacity(1600);

    let intensity = (cfg.intensity as f32).clamp(0.2, 2.0);
    let gust = (cfg.gust_turbulence as f32).clamp(0.0, 1.0);
    let speed_mps = ((cfg.wind_speed_kmh as f32) / 3.6).clamp(6.0, 125.0);
    let dir_rad = (cfg.wind_dir_deg as f32).to_radians();
    let wind_dir = Vec2::new(dir_rad.sin(), -dir_rad.cos());
    let wind_perp = Vec2::new(-wind_dir.y, wind_dir.x);
    let tint = parse_hex_rgb(&cfg.color_hex, [0.80, 0.85, 0.90]);

    let to_cam = (cam_pos - Vec3::new(center_xz.x, ceiling_m * 0.25, center_xz.y))
        .normalize_or(Vec3::Z);
    let cam_right = Vec3::Y.cross(to_cam).normalize_or(Vec3::X);
    let cam_up = to_cam.cross(cam_right).normalize_or(Vec3::Y);
    let n_cam = [to_cam.x, to_cam.y, to_cam.z];

    // 1. Curved Aerodynamic Wind Ribbons streaking across the volume
    let ribbon_count = ((65.0 + 75.0 * intensity) as usize).clamp(45, 160);
    let span = radius_m * 2.0;
    let ribbon_len = (radius_m * 0.34).clamp(16.0, 120.0);
    let segs = 6usize;

    for i in 0..ribbon_count {
        let h1 = hash_u32(seed + i as u32 * 31 + 3);
        let h2 = hash_u32(seed + i as u32 * 67 + 11);
        let h3 = hash_u32(seed + i as u32 * 103 + 23);

        let travel_u = ((sim_t * (speed_mps / span.max(20.0)) * (0.75 + 0.5 * h1)) + h2).fract();
        let along = (travel_u - 0.5) * span;
        let lateral = (h3 - 0.5) * span * 0.92;
        let base_h = 2.0 + h1 * ceiling_m * 0.88;
        let half_w = (0.35 + 0.65 * h2) * (radius_m * 0.008).clamp(0.45, 2.6);

        // Edge circular fade so ribbons vanish smoothly at LocalArea / camera volume border
        let dist_frac = (along.hypot(lateral) / radius_m.max(1.0)).clamp(0.0, 1.0);
        let vol_fade = (1.0 - dist_frac.powi(3)).clamp(0.0, 1.0);
        if vol_fade < 0.04 {
            continue;
        }

        let base_v = r_pos.len() as u32;
        for s in 0..=segs {
            let f = s as f32 / segs as f32;
            let s_along = along + (f - 0.5) * ribbon_len;
            let wave_phase = f * TAU + sim_t * 4.5 + h2 * 12.0;
            let s_lat = lateral + wave_phase.sin() * (2.5 + 7.0 * gust);
            let wx = center_xz.x + wind_dir.x * s_along + wind_perp.x * s_lat;
            let wz = center_xz.y + wind_dir.y * s_along + wind_perp.y * s_lat;
            let gy = terrain_cache.sample_height_at_world_xz(wx, wz).unwrap_or(0.0);
            let wy = gy + base_h + (wave_phase * 0.8).cos() * (1.5 + 5.0 * gust);
            let p = Vec3::new(wx, wy, wz);
            let a = (f * PI).sin() * 0.44 * vol_fade * ramp * (0.75 + 0.25 * intensity);
            let col = [
                (tint[0] * 1.15).min(1.0),
                (tint[1] * 1.15).min(1.0),
                (tint[2] * 1.18).min(1.0),
                a.clamp(0.0, 0.55),
            ];
            r_pos.push((p - Vec3::Y * half_w).to_array());
            r_pos.push((p + Vec3::Y * half_w).to_array());
            r_norm.extend_from_slice(&[n_cam; 2]);
            r_col.extend_from_slice(&[col; 2]);
        }
        for s in 0..segs {
            let i0 = base_v + (s * 2) as u32;
            let i1 = i0 + 2;
            r_idx.extend_from_slice(&[i0, i0 + 1, i1 + 1, i0, i1 + 1, i1]);
        }
    }

    // 2. Blowing Debris, Leaves & Dust whipping across terrain
    if cfg.debris_enabled {
        let frag_count = ((75.0 * cfg.debris_density as f32 * intensity) as usize).clamp(30, 180);
        for i in 0..frag_count {
            let h1 = hash_u32(seed + 11003 + i as u32 * 41);
            let h2 = hash_u32(seed + 21011 + i as u32 * 73);
            let h3 = hash_u32(seed + 31019 + i as u32 * 97);

            let travel_u = ((sim_t * (speed_mps * 0.82 / span.max(20.0)) * (0.7 + 0.6 * h1)) + h2).fract();
            let along = (travel_u - 0.5) * span;
            let lateral = (h3 - 0.5) * span * 0.90 + (sim_t * 3.0 + h1 * 15.0).sin() * 5.0 * gust;
            let dist_frac = (along.hypot(lateral) / radius_m.max(1.0)).clamp(0.0, 1.0);
            let vol_fade = (1.0 - dist_frac.powi(3)).clamp(0.0, 1.0);
            if vol_fade < 0.05 {
                continue;
            }
            let wx = center_xz.x + wind_dir.x * along + wind_perp.x * lateral;
            let wz = center_xz.y + wind_dir.y * along + wind_perp.y * lateral;
            let gy = terrain_cache.sample_height_at_world_xz(wx, wz).unwrap_or(0.0);
            let wy = gy + 0.8 + (h1 * h1) * (ceiling_m * 0.45) + (sim_t * 5.0 + h3 * 9.0).sin().abs() * 3.5;

            let sz = (0.35 + 0.85 * h2) * (0.8 + 0.3 * intensity);
            let spin = sim_t * (6.0 + 9.0 * h1) + h3 * TAU;
            let (ss, cs) = spin.sin_cos();
            let r_ax = cam_right * cs + cam_up * ss;
            let u_ax = -cam_right * ss + cam_up * cs;
            let col = match i % 3 {
                0 => [0.30, 0.36, 0.22, 0.78 * vol_fade * ramp],
                1 => [0.54, 0.48, 0.40, 0.62 * vol_fade * ramp],
                _ => [0.38, 0.34, 0.30, 0.74 * vol_fade * ramp],
            };
            let c = Vec3::new(wx, wy, wz);
            let base = d_pos.len() as u32;
            d_pos.push((c - r_ax * sz - u_ax * (sz * 0.5)).to_array());
            d_pos.push((c + r_ax * sz - u_ax * (sz * 0.5)).to_array());
            d_pos.push((c + r_ax * sz + u_ax * (sz * 0.5)).to_array());
            d_pos.push((c - r_ax * sz + u_ax * (sz * 0.5)).to_array());
            d_norm.extend_from_slice(&[n_cam; 4]);
            d_col.extend_from_slice(&[col; 4]);
            d_idx.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    let mut m_rib = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    m_rib.insert_attribute(Mesh::ATTRIBUTE_POSITION, r_pos);
    m_rib.insert_attribute(Mesh::ATTRIBUTE_NORMAL, r_norm);
    m_rib.insert_attribute(Mesh::ATTRIBUTE_COLOR, r_col);
    m_rib.insert_indices(Indices::U32(r_idx));

    let mut m_deb = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    m_deb.insert_attribute(Mesh::ATTRIBUTE_POSITION, d_pos);
    m_deb.insert_attribute(Mesh::ATTRIBUTE_NORMAL, d_norm);
    m_deb.insert_attribute(Mesh::ATTRIBUTE_COLOR, d_col);
    m_deb.insert_indices(Indices::U32(d_idx));

    (m_rib, m_deb)
}

/// Builds ground hazard zone / tornado swath corridor draped onto terrain.
fn build_wind_danger_mesh(
    terrain_cache: &TerrainHeightCache,
    cfg: &WindAnimConfig,
    center_xz: Vec2,
    path_xz: &[Vec2],
    cam_dist: f32,
) -> Mesh {
    if !cfg.danger_zone_enabled {
        return empty_mesh();
    }
    if cfg.mode == WindSimMode::StrongWind && cfg.coverage == WindCoverage::Global {
        return empty_mesh();
    }
    let op = (cfg.danger_zone_opacity as f32).clamp(0.10, 0.90);
    let y_bias = (cam_dist * 0.0012).clamp(0.28, 12.0);

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(600);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(600);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(600);
    let mut indices: Vec<u32> = Vec::with_capacity(1400);

    // 1. Tornado Moving-Path Swath Corridor along full trajectory
    if cfg.mode == WindSimMode::Tornado
        && cfg.tornado_motion == TornadoMotion::FollowPath
        && path_xz.len() >= 2
    {
        let half_w = (cfg.area_radius_m as f32).max(cfg.funnel_base_radius_m as f32 * 1.8);
        // Subdivide long segments so the swath drapes accurately over Terrain 3D hills
        let mut dense: Vec<Vec2> = Vec::with_capacity(path_xz.len() * 4);
        for w in path_xz.windows(2) {
            let d = w[0].distance(w[1]);
            let steps = ((d / 12.0).ceil() as usize).clamp(1, 24);
            for s in 0..steps {
                dense.push(w[0].lerp(w[1], s as f32 / steps as f32));
            }
        }
        dense.push(*path_xz.last().unwrap());

        let row_base = positions.len() as u32;
        for (i, &p) in dense.iter().enumerate() {
            let tang = if i == 0 {
                dense[1] - dense[0]
            } else if i + 1 == dense.len() {
                dense[i] - dense[i - 1]
            } else {
                dense[i + 1] - dense[i - 1]
            };
            let right = Vec2::new(-tang.y, tang.x).normalize_or(Vec2::X);
            let l_p = p - right * half_w;
            let r_p = p + right * half_w;
            let ly = terrain_cache.sample_height_at_world_xz(l_p.x, l_p.y).unwrap_or(0.0) + y_bias;
            let cy = terrain_cache.sample_height_at_world_xz(p.x, p.y).unwrap_or(0.0) + y_bias + 0.05;
            let ry = terrain_cache.sample_height_at_world_xz(r_p.x, r_p.y).unwrap_or(0.0) + y_bias;

            let edge_col = [0.96, 0.42, 0.12, (op * 0.95).min(0.85)];
            let mid_col = [0.94, 0.24, 0.16, op * 0.38];

            positions.push([l_p.x, ly, l_p.y]);
            normals.push([0.0, 1.0, 0.0]);
            colors.push(edge_col);

            positions.push([p.x, cy, p.y]);
            normals.push([0.0, 1.0, 0.0]);
            colors.push(mid_col);

            positions.push([r_p.x, ry, r_p.y]);
            normals.push([0.0, 1.0, 0.0]);
            colors.push(edge_col);
        }
        for i in 0..(dense.len() - 1) {
            let r0 = row_base + (i * 3) as u32;
            let r1 = row_base + ((i + 1) * 3) as u32;
            indices.extend_from_slice(&[r0, r0 + 1, r1 + 1, r0, r1 + 1, r1]);
            indices.extend_from_slice(&[r0 + 1, r0 + 2, r1 + 2, r0 + 1, r1 + 2, r1 + 1]);
        }
    }

    // 2. Circular impact zone around current funnel / local wind center
    let rad = if cfg.mode == WindSimMode::Tornado {
        (cfg.area_radius_m as f32).max(cfg.funnel_base_radius_m as f32 * 1.8)
    } else {
        cfg.area_radius_m as f32
    };
    let (rgb, border_rgb) = if cfg.mode == WindSimMode::Tornado {
        ([0.96, 0.34, 0.14], [1.0, 0.54, 0.18])
    } else {
        ([0.14, 0.72, 0.88], [0.38, 0.88, 0.98])
    };
    let segs = 48usize;
    let rad_steps = 3usize;
    let base_v = positions.len() as u32;
    for rs in 0..=rad_steps {
        let rf = rs as f32 / rad_steps as f32;
        let r = 1.0 + (rad - 1.0) * rf;
        let col = if rs == rad_steps {
            [border_rgb[0], border_rgb[1], border_rgb[2], (op * 1.15).min(0.88)]
        } else {
            [rgb[0], rgb[1], rgb[2], op * 0.34]
        };
        for s in 0..segs {
            let ang = (s as f32 / segs as f32) * TAU;
            let wx = center_xz.x + ang.cos() * r;
            let wz = center_xz.y + ang.sin() * r;
            let wy = terrain_cache.sample_height_at_world_xz(wx, wz).unwrap_or(0.0) + y_bias + 0.08;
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

fn eval_storm_lightning(
    center_xz: Vec2,
    radius_m: f32,
    top_y: f32,
    ground_y: f32,
    cfg: &WindAnimConfig,
    sim_t: f32,
    seed: u32,
) -> (f32, Option<Vec<Vec3>>) {
    if !cfg.lightning_enabled {
        return (0.0, None);
    }
    let interval = (5.2 / (cfg.intensity as f32).clamp(0.5, 2.0)).clamp(2.4, 7.5);
    let slot = (sim_t / interval).floor() as u32;
    let in_slot = sim_t - (slot as f32) * interval;
    let trigger = 0.3 + hash_u32(seed ^ slot.wrapping_mul(2654435761)) * (interval * 0.65);
    let dt = in_slot - trigger;
    if !(0.0..=0.20).contains(&dt) {
        return (0.0, None);
    }
    let flash = (1.0 - dt / 0.20).powf(1.5);
    let ang = hash_u32(seed + slot * 41 + 9) * TAU;
    let dist = radius_m * (0.25 + 0.65 * hash_u32(seed + slot * 83 + 5));
    let bx = center_xz.x + ang.cos() * dist;
    let bz = center_xz.y + ang.sin() * dist;
    let segs = 8usize;
    let mut pts = Vec::with_capacity(segs + 1);
    for s in 0..=segs {
        let f = s as f32 / segs as f32;
        let j = if s == 0 || s == segs { 0.0 } else { (radius_m * 0.14).clamp(3.0, 16.0) };
        let jx = (hash_u32(seed + slot * 193 + s as u32 * 17) - 0.5) * 2.0 * j;
        let jz = (hash_u32(seed + slot * 271 + s as u32 * 31) - 0.5) * 2.0 * j;
        let y = top_y + (ground_y - top_y) * f;
        pts.push(Vec3::new(bx + jx, y, bz + jz));
    }
    (flash, Some(pts))
}

#[allow(clippy::too_many_arguments)]
pub fn wind_fx_visual_system(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<AppState>,
    (playback, terrain_cache): (Res<PlaybackState>, Res<TerrainHeightCache>),
    mut pool: ResMut<WindFxPool>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cam_q: Query<(&TacticalCamera, &GlobalTransform)>,
    mut gizmos: Gizmos,
) {
    pool.max_dim = 0.0;
    pool.max_flash = 0.0;
    pool.shake_offset_local = Vec3::ZERO;
    pool.shake_roll_rad = 0.0;
    pool.active_hud_alerts.clear();

    if !state.is_3d_map_screen() {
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
    let cam_target = tcam.smooth_target;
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

    let wind_anims: Vec<_> = state
        .anims
        .iter()
        .filter(|a| is_wind_anim(a))
        .cloned()
        .collect();

    let mut active_ids = HashSet::new();

    for anim in &wind_anims {
        let hidden = state.hidden_entity_ids.contains(&anim.id);
        if hidden {
            continue;
        }
        let cfg = parse_wind_anim_config(anim);
        if !cfg.has_playable_setup(anim) {
            let msg = match cfg.mode {
                WindSimMode::StrongWind => "Belum menetapkan lokasi zona angin lokal",
                WindSimMode::Tornado => match cfg.tornado_motion {
                    TornadoMotion::Stationary => "Belum menetapkan titik puting beliung",
                    TornadoMotion::FollowPath => "Gambar jalur puting beliung (min. 2 titik)",
                },
            };
            state.environment_status.insert(anim.id, msg.into());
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
        let track_playing = in_scope
            && track.is_some_and(|tr| tr.status == AnimRunStatus::Playing);

        let (should_show, allow_shake, show_hud, sim_t, ramp, status_txt) =
            if playback.play_test_mode {
                if track_active {
                    let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                    if tr_t < cfg.delay_sec {
                        (
                            false,
                            false,
                            false,
                            0.0_f32,
                            0.0_f32,
                            format!("Jeda awal: {:.1} dtk", cfg.delay_sec - tr_t),
                        )
                    } else {
                        let el = tr_t - cfg.delay_sec;
                        let r = if cfg.ramp_up_sec > 1e-3 {
                            (el / cfg.ramp_up_sec).clamp(0.0, 1.0) as f32
                        } else {
                            1.0
                        };
                        (
                            true,
                            track_playing,
                            true,
                            el as f32,
                            r,
                            format!(
                                "{}  •  {:.0} km/jam  •  {:.1} dtk",
                                cfg.preset.short_tag(),
                                cfg.wind_speed_kmh,
                                el
                            ),
                        )
                    }
                } else {
                    (false, false, false, 0.0, 0.0, "Standby".into())
                }
            } else if is_editor_preview && track_active {
                let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                let el = (tr_t - cfg.delay_sec).max(0.0);
                let r = if cfg.ramp_up_sec > 1e-3 {
                    (el / cfg.ramp_up_sec).clamp(0.0, 1.0) as f32
                } else {
                    1.0
                };
                (
                    true,
                    track_playing,
                    true,
                    el as f32,
                    r,
                    format!(
                        "Preview {}  •  {:.0} km/jam  •  {:.1} dtk",
                        cfg.preset.short_tag(),
                        cfg.wind_speed_kmh,
                        el
                    ),
                )
            } else if cfg.always_preview_in_editor || is_selected {
                (
                    true,
                    false,
                    false,
                    wall_t,
                    1.0,
                    format!(
                        "Preview Editor  •  {} ({:.0} km/jam)",
                        cfg.preset.short_tag(),
                        cfg.wind_speed_kmh
                    ),
                )
            } else {
                (false, false, false, 0.0, 0.0, "Standby".into())
            };

        state.environment_status.insert(anim.id, status_txt);

        // Convert path points if FollowPath tornado
        let path_xz: Vec<Vec2> = anim
            .geom
            .iter()
            .map(|p| {
                let l = state.geo_anchor.lng_lat_alt_to_local(p[0], p[1], 0.0);
                Vec2::new(l[0], l[2])
            })
            .collect();

        // Draw path centerline in Plot Editor when selected
        if !playback.play_test_mode
            && is_selected
            && cfg.mode == WindSimMode::Tornado
            && cfg.tornado_motion == TornadoMotion::FollowPath
            && path_xz.len() >= 2
        {
            let col = Color::srgb(0.98, 0.56, 0.16);
            for w in path_xz.windows(2) {
                let y0 = terrain_cache.sample_height_at_world_xz(w[0].x, w[0].y).unwrap_or(0.0) + 0.65;
                let y1 = terrain_cache.sample_height_at_world_xz(w[1].x, w[1].y).unwrap_or(0.0) + 0.65;
                gizmos.line(Vec3::new(w[0].x, y0, w[0].y), Vec3::new(w[1].x, y1, w[1].y), col);
            }
        }

        if !should_show {
            continue;
        }
        active_ids.insert(anim.id);

        if !pool.rigs.contains_key(&anim.id) {
            let primary_mesh = meshes.add(empty_mesh());
            let primary_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let primary_entity = commands
                .spawn((
                    Mesh3d(primary_mesh.clone()),
                    MeshMaterial3d(primary_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    WindFxEntity,
                ))
                .id();

            let debris_mesh = meshes.add(empty_mesh());
            let debris_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let debris_entity = commands
                .spawn((
                    Mesh3d(debris_mesh.clone()),
                    MeshMaterial3d(debris_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    WindFxEntity,
                ))
                .id();

            let danger_mesh = meshes.add(empty_mesh());
            let danger_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let danger_entity = commands
                .spawn((
                    Mesh3d(danger_mesh.clone()),
                    MeshMaterial3d(danger_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    WindFxEntity,
                ))
                .id();

            pool.rigs.insert(
                anim.id,
                WindRig {
                    primary_entity,
                    primary_mesh,
                    primary_mat,
                    debris_entity,
                    debris_mesh,
                    debris_mat,
                    danger_entity,
                    danger_mesh,
                    danger_mat,
                },
            );
        }

        let seed = (anim.id.as_u128() as u32) ^ 0xa5a5_5a5a;

        let (center_xz, effect_r, top_y, ground_y) = match cfg.mode {
            WindSimMode::Tornado => {
                let c = match cfg.tornado_motion {
                    TornadoMotion::Stationary => {
                        let l = state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.0);
                        Vec2::new(l[0], l[2])
                    }
                    TornadoMotion::FollowPath => {
                        let dist = sim_t * (cfg.move_speed_mps as f32).max(1.0);
                        sample_path_xz(&path_xz, dist, cfg.loop_path).0
                    }
                };
                let gy = terrain_cache.sample_height_at_world_xz(c.x, c.y).unwrap_or(0.0);
                let r = (cfg.area_radius_m as f32).max(cfg.funnel_base_radius_m as f32 * 2.0);
                (c, r, gy + cfg.funnel_height_m as f32, gy)
            }
            WindSimMode::StrongWind => match cfg.coverage {
                WindCoverage::Global => {
                    let r = (cam_dist * 0.78).clamp(45.0, 420.0);
                    let h = (cam_dist * 0.50).clamp(32.0, 210.0);
                    (cam_target, r, h, 0.0)
                }
                WindCoverage::LocalArea => {
                    let l = state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.0);
                    let c = Vec2::new(l[0], l[2]);
                    let gy = terrain_cache.sample_height_at_world_xz(c.x, c.y).unwrap_or(0.0);
                    let r = cfg.area_radius_m as f32;
                    let h = (r * 0.55).clamp(34.0, 180.0);
                    (c, r, gy + h, gy)
                }
            },
        };

        if let Some(rig) = pool.rigs.get(&anim.id) {
            let (p_mesh, d_mesh) = match cfg.mode {
                WindSimMode::Tornado => (
                    build_tornado_funnel_mesh(center_xz, ground_y, &cfg, ramp, sim_t, seed),
                    build_tornado_debris_mesh(
                        &terrain_cache,
                        center_xz,
                        ground_y,
                        &cfg,
                        cam_pos,
                        ramp,
                        sim_t,
                        seed,
                    ),
                ),
                WindSimMode::StrongWind => build_strong_wind_meshes(
                    &terrain_cache,
                    center_xz,
                    effect_r,
                    (top_y - ground_y).max(25.0),
                    &cfg,
                    cam_pos,
                    ramp,
                    sim_t,
                    seed,
                ),
            };
            if let Some(mut m) = meshes.get_mut(&rig.primary_mesh) {
                *m = p_mesh;
            }
            if let Some(mut m) = meshes.get_mut(&rig.debris_mesh) {
                *m = d_mesh;
            }
            let z_mesh = build_wind_danger_mesh(&terrain_cache, &cfg, center_xz, &path_xz, cam_dist);
            if let Some(mut m) = meshes.get_mut(&rig.danger_mesh) {
                *m = z_mesh;
            }
        }

        // Atmosphere overcast & optional storm lightning
        pool.max_dim = pool.max_dim.max((cfg.overcast_strength as f32) * ramp);
        let (flash, bolt) = eval_storm_lightning(center_xz, effect_r, top_y, ground_y, &cfg, sim_t, seed);
        if flash > 0.01 {
            pool.max_flash = pool.max_flash.max(flash * ramp);
            if let Some(pts) = bolt {
                let bolt_col = Color::srgba(0.86, 0.94, 1.0, flash);
                for w in pts.windows(2) {
                    gizmos.line(w[0], w[1], bolt_col);
                }
            }
        }

        // Gusty wind buffeting shake on camera (combined with earthquake shake downstream!)
        let gust_pulse = (0.62
            + 0.38
                * ((wall_t * 2.3 + seed as f32 * 0.01).sin() * 0.6
                    + (wall_t * 5.7).cos() * 0.4))
            .clamp(0.25, 1.0);
        if allow_shake && cfg.camera_shake_enabled && ramp > 0.02 {
            let speed_norm = ((cfg.wind_speed_kmh as f32 - 30.0) / 220.0).clamp(0.08, 1.4);
            let dist_atten = if cfg.attenuate_shake_by_distance
                && !(cfg.mode == WindSimMode::StrongWind && cfg.coverage == WindCoverage::Global)
            {
                let d = cam_target.distance(center_xz);
                let reach = (effect_r * 2.2).max(120.0);
                (1.0 - (d / reach)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let strength = ramp * gust_pulse * speed_norm * (cfg.camera_shake_multiplier as f32) * dist_atten;
            if strength > 0.005 {
                let amp = (cam_dist * 0.0045).clamp(0.12, 95.0) * strength;
                let sx = (wall_t * 15.0).sin() * 0.6 + (wall_t * 27.0 + 1.2).sin() * 0.4;
                let sy = (wall_t * 19.0 + 0.5).cos() * 0.65 + (wall_t * 31.0).sin() * 0.35;
                pool.shake_offset_local += Vec3::new(sx * amp, sy * amp * 0.75, 0.0);
                pool.shake_roll_rad += ((wall_t * 13.0).sin() * 0.006 * strength).clamp(-0.025, 0.025);
            }
        }

        // Publish compact severe weather HUD alert while playing
        if show_hud && cfg.hud_alert_enabled {
            let is_tornado = cfg.mode == WindSimMode::Tornado;
            let detail_line = if is_tornado {
                format!(
                    "Kecepatan {:.0} km/jam  •  Corong {:.0}m × {:.0}m  •  Zona {:.0}m",
                    cfg.wind_speed_kmh,
                    cfg.funnel_base_radius_m * 2.0,
                    cfg.funnel_height_m,
                    cfg.area_radius_m
                )
            } else {
                format!(
                    "Kecepatan {:.0} km/jam  •  Arah {:.0}°  •  {}",
                    cfg.wind_speed_kmh,
                    cfg.wind_dir_deg,
                    cfg.coverage.label()
                )
            };
            pool.active_hud_alerts.push(WindHudAlert {
                name: anim.name.clone(),
                mode_tag: cfg.preset.short_tag().to_string(),
                speed_kmh: cfg.wind_speed_kmh,
                detail_line,
                is_tornado,
                gust_level: (ramp * gust_pulse).clamp(0.0, 1.0),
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
    use twg_shared::environment_anim::WindPreset;

    #[test]
    fn tornado_funnel_debris_and_path_swath_meshes_build_cleanly() {
        let mut cfg = WindAnimConfig::default_for(WindPreset::MajorTornado);
        cfg.tornado_motion = TornadoMotion::FollowPath;
        let path = vec![Vec2::new(0.0, 0.0), Vec2::new(100.0, 0.0), Vec2::new(100.0, 80.0)];
        let (pos, total) = sample_path_xz(&path, 50.0, true);
        assert!((total - 180.0).abs() < 1e-3);
        assert!((pos.x - 50.0).abs() < 1e-3 && pos.y.abs() < 1e-3);

        let cache = TerrainHeightCache::default();
        let funnel = build_tornado_funnel_mesh(pos, 0.0, &cfg, 1.0, 4.2, 99);
        assert!(funnel.count_vertices() > 500);
        let debris = build_tornado_debris_mesh(
            &cache,
            pos,
            0.0,
            &cfg,
            Vec3::new(0.0, 140.0, 200.0),
            1.0,
            4.2,
            99,
        );
        assert!(debris.count_vertices() > 200);
        let danger = build_wind_danger_mesh(&cache, &cfg, pos, &path, 250.0);
        assert!(danger.count_vertices() > 100);
    }

    #[test]
    fn strong_wind_ribbons_and_debris_build_cleanly() {
        let cfg = WindAnimConfig::default_for(WindPreset::Cyclone);
        let cache = TerrainHeightCache::default();
        let (ribbons, debris) = build_strong_wind_meshes(
            &cache,
            Vec2::ZERO,
            180.0,
            90.0,
            &cfg,
            Vec3::new(0.0, 120.0, 180.0),
            1.0,
            3.5,
            17,
        );
        assert!(ribbons.count_vertices() > 200);
        assert!(debris.count_vertices() > 100);
    }
}
