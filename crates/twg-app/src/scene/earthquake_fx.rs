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
        EarthquakeAnimConfig, EarthquakeEval, is_earthquake_anim, parse_earthquake_anim_config,
    },
    group_anim::collect_group_descendant_ids,
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    scene::{terrain::TerrainHeightCache, tsunami_fx::TsunamiFxPool, wind_fx::WindFxPool},
    state::{AnimRunStatus, AppState, PlaybackState, SelectedEntity},
};

#[derive(Component)]
pub struct EarthquakeFxEntity;

#[derive(Debug, Clone)]
pub struct EarthquakeHudAlert {
    pub name: String,
    pub magnitude: f64,
    pub depth_km: f64,
    pub radius_label: String,
    pub phase_label: String,
    pub is_aftershock: bool,
    pub shake_intensity: f32,
}

struct EarthquakeRig {
    waves_entity: Entity,
    waves_mesh: Handle<Mesh>,
    waves_mat: Handle<StandardMaterial>,
    mmi_entity: Entity,
    mmi_mesh: Handle<Mesh>,
    mmi_mat: Handle<StandardMaterial>,
    epicenter_entity: Entity,
    epicenter_mesh: Handle<Mesh>,
    epicenter_mat: Handle<StandardMaterial>,
}

impl EarthquakeRig {
    fn despawn(
        self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        commands.entity(self.waves_entity).despawn();
        commands.entity(self.mmi_entity).despawn();
        commands.entity(self.epicenter_entity).despawn();
        meshes.remove(self.waves_mesh.id());
        meshes.remove(self.mmi_mesh.id());
        meshes.remove(self.epicenter_mesh.id());
        materials.remove(self.waves_mat.id());
        materials.remove(self.mmi_mat.id());
        materials.remove(self.epicenter_mat.id());
    }
}

#[derive(Resource, Default)]
pub struct EarthquakeFxPool {
    rigs: HashMap<Uuid, EarthquakeRig>,
    pub active_hud_alerts: Vec<EarthquakeHudAlert>,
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

/// Pushes a 3-ring soft feathered seismic annulus `[r_inner -> r_crest -> r_outer]` draped onto terrain.
#[allow(clippy::too_many_arguments)]
fn push_soft_seismic_ring(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    colors: &mut Vec<[f32; 4]>,
    indices: &mut Vec<u32>,
    terrain_cache: &TerrainHeightCache,
    cx: f32,
    cz: f32,
    r_inner: f32,
    r_crest: f32,
    r_outer: f32,
    y_bias: f32,
    crest_col: [f32; 4],
    trail_col: [f32; 4],
    segs: usize,
) {
    if r_outer <= 0.1 || crest_col[3] <= 0.005 {
        return;
    }
    let r_in = r_inner.max(0.0);
    let r_mid = r_crest.max(r_in + 0.05);
    let r_out = r_outer.max(r_mid + 0.05);
    let radii = [r_in, r_mid, r_out];
    let cols = [
        [trail_col[0], trail_col[1], trail_col[2], 0.0],
        crest_col,
        [crest_col[0], crest_col[1], crest_col[2], 0.0],
    ];

    let base_v = positions.len() as u32;
    for (ri, &r) in radii.iter().enumerate() {
        let col = cols[ri];
        for s in 0..segs {
            let ang = (s as f32 / segs as f32) * TAU;
            let wx = cx + ang.cos() * r;
            let wz = cz + ang.sin() * r;
            let wy = terrain_cache.sample_height_at_world_xz(wx, wz).unwrap_or(0.0) + y_bias;
            positions.push([wx, wy, wz]);
            normals.push([0.0, 1.0, 0.0]);
            colors.push(col);
        }
    }

    for band in 0..2 {
        let row0 = base_v + (band * segs) as u32;
        let row1 = base_v + ((band + 1) * segs) as u32;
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

/// Builds continuously expanding circular seismic wave pulses (S-Wave + optional fast P-Wave precursor).
fn build_seismic_waves_mesh(
    terrain_cache: &TerrainHeightCache,
    cx: f32,
    cz: f32,
    cfg: &EarthquakeAnimConfig,
    eval: EarthquakeEval,
    cam_dist: f32,
) -> Mesh {
    if !eval.wave_active {
        return empty_mesh();
    }
    let max_r = (cfg.impact_radius_m as f32).max(5.0);
    let travel_sec = (cfg.wave_travel_sec as f32).clamp(0.8, 60.0);
    let ring_count = cfg.ring_count.clamp(1, 6) as usize;
    let thick_ratio = (cfg.ring_thickness_ratio as f32).clamp(0.01, 0.25);
    let base_rgb = parse_hex_rgb(&cfg.color_hex, [0.94, 0.27, 0.27]);
    let y_bias = (cam_dist * 0.0014).clamp(0.32, 16.0);
    let segs: usize = 72;

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(ring_count * segs * 6);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(ring_count * segs * 6);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(ring_count * segs * 6);
    let mut indices: Vec<u32> = Vec::with_capacity(ring_count * segs * 24);

    let wave_t = eval.wave_time_sec.max(0.0);
    let strength = if eval.is_aftershock { 0.72 } else { 1.0 };

    // 1. Primary S-Wave rings expanding smoothly from 0 -> impact_radius_m and repeating
    for i in 0..ring_count {
        let phase_offset = (i as f32 / ring_count as f32) * travel_sec;
        // Start first ring immediately at t=0, stagger subsequent rings cleanly
        let raw_t = wave_t - phase_offset;
        if raw_t < 0.0 {
            continue;
        }
        let u = (raw_t / travel_sec).fract(); // 0..1 from epicenter to impact boundary
        let r_crest = u * max_r;
        let band_w = (max_r * thick_ratio * (0.45 + 0.85 * u)).max(1.2);
        let r_inner = (r_crest - band_w * 1.45).max(0.0);
        let r_outer = (r_crest + band_w * 0.45).min(max_r);

        // Smooth fade-in at center and smooth fade-out right before stopping at max_r
        let fade_in = (u / 0.08).clamp(0.0, 1.0);
        let fade_out = ((1.0 - u) / 0.22).clamp(0.0, 1.0).powf(1.3);
        let alpha = (0.86 * fade_in * fade_out * strength).clamp(0.0, 0.92);

        let crest_col = [
            (base_rgb[0] * 1.45).min(2.2),
            (base_rgb[1] * 1.25 + 0.12).min(1.6),
            (base_rgb[2] * 1.1).min(1.2),
            alpha,
        ];
        let trail_col = [base_rgb[0], base_rgb[1] * 0.75, base_rgb[2] * 0.5, 0.0];

        push_soft_seismic_ring(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            terrain_cache,
            cx,
            cz,
            r_inner,
            r_crest,
            r_outer,
            y_bias + 0.10,
            crest_col,
            trail_col,
            segs,
        );
    }

    // 2. Fast P-Wave precursor rings (amber/yellow, 1.65x faster, thinner)
    if cfg.dual_wave_enabled {
        let p_travel = (travel_sec / 1.65).max(0.6);
        let p_count = ring_count.min(3);
        for i in 0..p_count {
            let phase_offset = (i as f32 / p_count as f32) * p_travel;
            let raw_t = wave_t - phase_offset;
            if raw_t < 0.0 {
                continue;
            }
            let u = (raw_t / p_travel).fract();
            let r_crest = u * max_r;
            let band_w = (max_r * thick_ratio * 0.42 * (0.5 + 0.6 * u)).max(0.8);
            let r_inner = (r_crest - band_w * 1.1).max(0.0);
            let r_outer = (r_crest + band_w * 0.35).min(max_r);

            let fade_in = (u / 0.06).clamp(0.0, 1.0);
            let fade_out = ((1.0 - u) / 0.20).clamp(0.0, 1.0);
            let alpha = (0.62 * fade_in * fade_out * strength).clamp(0.0, 0.75);

            let p_col = [1.85, 1.38, 0.25, alpha];
            let p_trail = [1.1, 0.75, 0.12, 0.0];

            push_soft_seismic_ring(
                &mut positions,
                &mut normals,
                &mut colors,
                &mut indices,
                terrain_cache,
                cx,
                cz,
                r_inner,
                r_crest,
                r_outer,
                y_bias + 0.18,
                p_col,
                p_trail,
                segs,
            );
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

/// Builds translucent MMI / ShakeMap intensity zones (Red / Orange / Yellow) inside `impact_radius_m`.
fn build_mmi_zones_mesh(
    terrain_cache: &TerrainHeightCache,
    cx: f32,
    cz: f32,
    cfg: &EarthquakeAnimConfig,
    pulse_mult: f32,
    cam_dist: f32,
) -> Mesh {
    if !cfg.mmi_zones_enabled {
        return empty_mesh();
    }
    let max_r = (cfg.impact_radius_m as f32).max(5.0);
    let op = (cfg.mmi_opacity as f32).clamp(0.10, 0.90) * (0.85 + 0.25 * pulse_mult);
    let y_bias = (cam_dist * 0.0010).clamp(0.22, 12.0);
    let segs: usize = 64;

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(900);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(900);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(900);
    let mut indices: Vec<u32> = Vec::with_capacity(2000);

    let r_inner_core = max_r * 0.30;
    let r_mid = max_r * 0.64;
    let bands = [
        (0.5_f32, r_inner_core, [0.92, 0.15, 0.15], [1.0, 0.28, 0.22], 0.06),
        (r_inner_core, r_mid, [0.97, 0.45, 0.08], [1.0, 0.56, 0.14], 0.03),
        (r_mid, max_r, [0.94, 0.76, 0.08], [1.0, 0.86, 0.18], 0.0),
    ];

    for (r_in, r_out, rgb, border_rgb, dy) in bands {
        let rad_steps = 3usize;
        let base_v = positions.len() as u32;
        for rs in 0..=rad_steps {
            let rf = rs as f32 / rad_steps as f32;
            let r = r_in + (r_out - r_in) * rf;
            let col = if rs == rad_steps {
                [border_rgb[0], border_rgb[1], border_rgb[2], (op * 1.1).min(0.85)]
            } else {
                [rgb[0], rgb[1], rgb[2], op * 0.36]
            };
            for s in 0..segs {
                let ang = (s as f32 / segs as f32) * TAU;
                let wx = cx + ang.cos() * r;
                let wz = cz + ang.sin() * r;
                let wy = terrain_cache.sample_height_at_world_xz(wx, wz).unwrap_or(0.0)
                    + y_bias
                    + dy;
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

/// Builds the 3D pulsing epicenter beacon + radial ground cracks & seismic dust puffs.
#[allow(clippy::too_many_arguments)]
fn build_epicenter_and_cracks_mesh(
    terrain_cache: &TerrainHeightCache,
    cx: f32,
    cz: f32,
    cfg: &EarthquakeAnimConfig,
    eval: EarthquakeEval,
    cam_pos: Vec3,
    cam_dist: f32,
    sim_t: f32,
    seed: u32,
) -> Mesh {
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(900);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(900);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(900);
    let mut indices: Vec<u32> = Vec::with_capacity(1800);

    let max_r = (cfg.impact_radius_m as f32).max(5.0);
    let center_y = terrain_cache.sample_height_at_world_xz(cx, cz).unwrap_or(0.0);
    let y_bias = (cam_dist * 0.0018).clamp(0.36, 18.0);
    let pulse = 0.5 + 0.5 * (sim_t * 6.0).sin();

    // 1. Epicenter Beacon (glowing core disc + 4 crosshair arms + vertical translucent pillar)
    if cfg.epicenter_beacon_enabled {
        let marker_r = (max_r * 0.045).max(cam_dist * 0.022).clamp(3.0, max_r * 0.25);
        let core_col = [2.2, 0.55 + 0.45 * pulse, 0.18, 0.95];
        push_soft_seismic_ring(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            terrain_cache,
            cx,
            cz,
            0.0,
            marker_r * 0.55,
            marker_r * (1.0 + 0.25 * pulse),
            y_bias + 0.14,
            core_col,
            core_col,
            24,
        );

        // 4 crosshair bars around epicenter
        let arm_inner = marker_r * 1.25;
        let arm_outer = marker_r * 2.25;
        let arm_hw = (marker_r * 0.16).max(0.5);
        let arm_col = [1.8, 0.85, 0.20, 0.90];
        for dir_i in 0..4 {
            let ang = dir_i as f32 * std::f32::consts::FRAC_PI_2;
            let fwd = Vec2::new(ang.cos(), ang.sin());
            let side = Vec2::new(-fwd.y, fwd.x);
            let p0 = Vec2::new(cx, cz) + fwd * arm_inner;
            let p1 = Vec2::new(cx, cz) + fwd * arm_outer;
            let corners = [
                p0 - side * arm_hw,
                p0 + side * arm_hw,
                p1 + side * arm_hw,
                p1 - side * arm_hw,
            ];
            let base = positions.len() as u32;
            for c in corners {
                let wy = terrain_cache.sample_height_at_world_xz(c.x, c.y).unwrap_or(0.0)
                    + y_bias
                    + 0.16;
                positions.push([c.x, wy, c.y]);
                normals.push([0.0, 1.0, 0.0]);
                colors.push(arm_col);
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }

        // Translucent vertical seismic beacon beam (so epicenter is visible even at far zoom)
        let beam_h = (cam_dist * 0.14).clamp(18.0, 900.0);
        let beam_w = (marker_r * 0.24).clamp(0.8, 45.0);
        let to_cam = Vec2::new(cam_pos.x - cx, cam_pos.z - cz).normalize_or(Vec2::X);
        let right = Vec3::new(-to_cam.y, 0.0, to_cam.x);
        let base = positions.len() as u32;
        let b0 = Vec3::new(cx, center_y + y_bias, cz);
        let t0 = b0 + Vec3::Y * beam_h;
        let bot_col = [1.9, 0.38, 0.14, 0.62 + 0.22 * pulse];
        let top_col = [1.5, 0.25, 0.10, 0.0];
        positions.push((b0 - right * beam_w).to_array());
        positions.push((b0 + right * beam_w).to_array());
        positions.push((t0 + right * (beam_w * 0.25)).to_array());
        positions.push((t0 - right * (beam_w * 0.25)).to_array());
        normals.extend_from_slice(&[[0.0, 1.0, 0.0]; 4]);
        colors.extend_from_slice(&[bot_col, bot_col, top_col, top_col]);
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    // 2. Radial Ground Fault Cracks & Seismic Dust Puffs near epicenter
    if cfg.ground_cracks_enabled {
        let crack_reach = (max_r * 0.24).clamp(12.0, 320.0);
        let crack_growth = (eval.wave_time_sec / 1.4).clamp(0.25, 1.0);
        let crack_count = 7usize;
        let segs_per_crack = 6usize;

        for ci in 0..crack_count {
            let base_ang = (ci as f32 / crack_count as f32) * TAU
                + (hash_u32(seed + ci as u32 * 59 + 11) - 0.5) * 0.42;
            let len = crack_reach * (0.55 + 0.45 * hash_u32(seed + ci as u32 * 97 + 3)) * crack_growth;
            let mut prev = Vec2::new(cx, cz);
            let mut cur_ang = base_ang;
            for si in 1..=segs_per_crack {
                let frac = si as f32 / segs_per_crack as f32;
                cur_ang += (hash_u32(seed + ci as u32 * 131 + si as u32 * 29) - 0.5) * 0.58;
                let step = len / segs_per_crack as f32;
                let next = prev + Vec2::new(cur_ang.cos(), cur_ang.sin()) * step;
                let dir = (next - prev).normalize_or(Vec2::X);
                let side = Vec2::new(-dir.y, dir.x);
                let hw0 = (crack_reach * 0.022 * (1.0 - (frac - 0.16).max(0.0))).max(0.35);
                let hw1 = (crack_reach * 0.022 * (1.0 - frac)).max(0.12);

                let c_dark = [0.09, 0.05, 0.03, 0.88 * (1.0 - frac * 0.45)];
                let c_tip = [0.22, 0.10, 0.04, 0.45 * (1.0 - frac * 0.85)];
                let pts2 = [
                    prev - side * hw0,
                    prev + side * hw0,
                    next + side * hw1,
                    next - side * hw1,
                ];
                let base = positions.len() as u32;
                for (k, p2) in pts2.iter().enumerate() {
                    let wy = terrain_cache.sample_height_at_world_xz(p2.x, p2.y).unwrap_or(0.0)
                        + y_bias
                        + 0.08;
                    positions.push([p2.x, wy, p2.y]);
                    normals.push([0.0, 1.0, 0.0]);
                    colors.push(if k < 2 { c_dark } else { c_tip });
                }
                indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
                prev = next;
            }
        }

        // Swirling ground dust clouds during active shaking
        if eval.shake_envelope > 0.10 {
            let dust_count = 16usize;
            let to_cam = (cam_pos - Vec3::new(cx, center_y, cz)).normalize_or(Vec3::Z);
            let cam_right = Vec3::Y.cross(to_cam).normalize_or(Vec3::X);
            let cam_up = to_cam.cross(cam_right).normalize_or(Vec3::Y);
            let n = [to_cam.x, to_cam.y, to_cam.z];

            for di in 0..dust_count {
                let h1 = hash_u32(seed + di as u32 * 43 + 5);
                let h2 = hash_u32(seed + di as u32 * 89 + 19);
                let age = ((sim_t * 0.38) + h1).fract();
                let ang = h2 * TAU + age * 0.4;
                let dist = crack_reach * (0.15 + 0.85 * h1) * (0.5 + 0.5 * age);
                let wx = cx + ang.cos() * dist;
                let wz = cz + ang.sin() * dist;
                let gy = terrain_cache.sample_height_at_world_xz(wx, wz).unwrap_or(0.0);
                let wy = gy + 1.5 + age * (crack_reach * 0.16).clamp(4.0, 26.0);
                let r = (crack_reach * 0.09).clamp(2.5, 22.0) * (0.65 + 0.75 * age);
                let alpha = (0.34 * eval.shake_envelope * (1.0 - age) * (age / 0.15).clamp(0.0, 1.0))
                    .clamp(0.0, 0.42);
                let col = [0.64, 0.56, 0.46, alpha];
                let c = Vec3::new(wx, wy, wz);
                let base = positions.len() as u32;
                positions.push((c - cam_right * r - cam_up * r * 0.75).to_array());
                positions.push((c + cam_right * r - cam_up * r * 0.75).to_array());
                positions.push((c + cam_right * r + cam_up * r * 0.75).to_array());
                positions.push((c - cam_right * r + cam_up * r * 0.75).to_array());
                normals.extend_from_slice(&[n; 4]);
                colors.extend_from_slice(&[col; 4]);
                indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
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

/// Computes non-destructive organic multi-frequency seismic camera shake offset & roll.
pub fn compute_seismic_camera_shake(
    magnitude: f64,
    shake_envelope: f32,
    multiplier: f64,
    cam_dist: f32,
    dist_atten: f32,
    t: f32,
) -> (Vec3, f32) {
    let strength = shake_envelope.clamp(0.0, 1.0)
        * (multiplier as f32).clamp(0.0, 2.5)
        * dist_atten.clamp(0.0, 1.0);
    if strength < 0.002 {
        return (Vec3::ZERO, 0.0);
    }
    // Perceptual magnitude curve: M3.5 gentle, M5.5 solid, M7.0 strong, M8.5 violent
    let mag_norm = (((magnitude - 2.0) / 6.5).clamp(0.06, 1.35)) as f32;
    let mag_power = mag_norm.powf(1.85);
    let amp = (cam_dist * 0.0125).clamp(0.35, 380.0) * mag_power * strength;

    // Multi-frequency prime-ratio oscillation for realistic organic seismogram tremor
    let sx = (t * 23.0).sin() * 0.50 + (t * 37.0 + 1.1).sin() * 0.32 + (t * 11.0 + 2.4).sin() * 0.18;
    let sy = (t * 29.0 + 0.7).sin() * 0.48 + (t * 43.0 + 2.1).sin() * 0.34 + (t * 13.0 + 0.4).sin() * 0.18;
    let sz = (t * 17.0 + 1.9).sin() * 0.55 + (t * 31.0 + 0.5).sin() * 0.45;
    let roll_wave = (t * 19.0 + 0.3).sin() * 0.6 + (t * 33.0 + 1.7).sin() * 0.4;
    let roll_rad = (0.014 * mag_power * strength).clamp(0.0, 0.045) * roll_wave;

    (Vec3::new(sx * amp, sy * amp * 0.85, sz * amp * 0.28), roll_rad)
}

#[allow(clippy::too_many_arguments)]
pub fn earthquake_fx_visual_system(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<AppState>,
    (playback, terrain_cache, wind_pool, tsunami_pool, landslide_pool): (
        Res<PlaybackState>,
        Res<TerrainHeightCache>,
        Res<WindFxPool>,
        Res<TsunamiFxPool>,
        Res<crate::scene::landslide_fx::LandslideFxPool>,
    ),
    mut pool: ResMut<EarthquakeFxPool>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cam_q: Query<(&mut TacticalCamera, &mut Transform, &GlobalTransform)>,
    mut gizmos: Gizmos,
) {
    pool.active_hud_alerts.clear();

    if !state.is_3d_map_screen() {
        for (_, rig) in pool.rigs.drain() {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
        if let Ok((mut tcam, mut tf, _)) = cam_q.single_mut()
            && (tcam.shake_offset_local.length_squared() > 1e-8 || tcam.shake_roll_rad.abs() > 1e-6)
        {
            tcam.shake_offset_local = Vec3::ZERO;
            tcam.shake_roll_rad = 0.0;
            tcam.apply_transform(&mut tf);
        }
        return;
    }

    let Ok((mut tcam, mut cam_tf, cam_gtf)) = cam_q.single_mut() else {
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

    let quake_anims: Vec<_> = state
        .anims
        .iter()
        .filter(|a| is_earthquake_anim(a))
        .cloned()
        .collect();

    let mut active_ids = HashSet::new();
    let mut total_shake_offset = wind_pool.shake_offset_local
        + tsunami_pool.shake_offset_local
        + landslide_pool.shake_offset_local;
    let mut total_shake_roll =
        wind_pool.shake_roll_rad + tsunami_pool.shake_roll_rad + landslide_pool.shake_roll_rad;

    for anim in &quake_anims {
        let hidden = state.hidden_entity_ids.contains(&anim.id);
        if hidden {
            continue;
        }
        let cfg = parse_earthquake_anim_config(anim);
        if !cfg.has_playable_setup(anim) {
            state
                .environment_status
                .insert(anim.id, "Belum menetapkan titik pusat gempa".into());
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

        let (should_show, allow_camera_shake, show_hud, sim_t, eval, status_txt) =
            if playback.play_test_mode {
                if track_active {
                    let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                    if tr_t < cfg.delay_sec {
                        (
                            false,
                            false,
                            false,
                            0.0_f32,
                            EarthquakeEval {
                                phase_label: "Standby",
                                is_aftershock: false,
                                wave_active: false,
                                shake_envelope: 0.0,
                                effective_magnitude: cfg.magnitude,
                                wave_time_sec: 0.0,
                            },
                            format!("Jeda awal: {:.1} dtk", cfg.delay_sec - tr_t),
                        )
                    } else {
                        let el = tr_t - cfg.delay_sec;
                        let ev = cfg.evaluate_at(el);
                        (
                            true,
                            track_playing,
                            true,
                            el as f32,
                            ev,
                            format!(
                                "M {:.1}  •  {}  •  {:.1} dtk",
                                ev.effective_magnitude, ev.phase_label, el
                            ),
                        )
                    }
                } else {
                    (
                        false,
                        false,
                        false,
                        0.0,
                        EarthquakeEval {
                            phase_label: "Standby",
                            is_aftershock: false,
                            wave_active: false,
                            shake_envelope: 0.0,
                            effective_magnitude: cfg.magnitude,
                            wave_time_sec: 0.0,
                        },
                        "Standby".into(),
                    )
                }
            } else if is_editor_preview && track_active {
                let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                let el = (tr_t - cfg.delay_sec).max(0.0);
                let ev = cfg.evaluate_at(el);
                (
                    true,
                    track_playing,
                    true,
                    el as f32,
                    ev,
                    format!(
                        "Preview M {:.1}  •  {}  •  {:.1} dtk",
                        ev.effective_magnitude, ev.phase_label, el
                    ),
                )
            } else if cfg.always_preview_in_editor || is_selected {
                // Live wave preview in Plot Editor WITHOUT camera shake so editing stays steady!
                let ev = EarthquakeEval {
                    phase_label: "Preview Editor",
                    is_aftershock: false,
                    wave_active: true,
                    shake_envelope: 0.45,
                    effective_magnitude: cfg.magnitude,
                    wave_time_sec: wall_t,
                };
                (
                    true,
                    false,
                    false,
                    wall_t,
                    ev,
                    format!("Preview Editor  •  M {:.1}  •  {}", cfg.magnitude, cfg.formatted_radius()),
                )
            } else {
                (
                    false,
                    false,
                    false,
                    0.0,
                    EarthquakeEval {
                        phase_label: "Standby",
                        is_aftershock: false,
                        wave_active: false,
                        shake_envelope: 0.0,
                        effective_magnitude: cfg.magnitude,
                        wave_time_sec: 0.0,
                    },
                    "Standby".into(),
                )
            };

        state.environment_status.insert(anim.id, status_txt);

        let loc = state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.0);
        let cx = loc[0];
        let cz = loc[2];

        // Draw crisp impact boundary ring in Plot Editor when selected
        if !playback.play_test_mode && is_selected {
            let r = cfg.impact_radius_m as f32;
            let segs = 64usize;
            let y_b = (cam_dist * 0.0016).clamp(0.4, 16.0);
            let col = Color::srgb(1.0, 0.45, 0.15);
            for s in 0..segs {
                let a0 = (s as f32 / segs as f32) * TAU;
                let a1 = ((s + 1) as f32 / segs as f32) * TAU;
                let x0 = cx + a0.cos() * r;
                let z0 = cz + a0.sin() * r;
                let x1 = cx + a1.cos() * r;
                let z1 = cz + a1.sin() * r;
                let y0 = terrain_cache.sample_height_at_world_xz(x0, z0).unwrap_or(0.0) + y_b;
                let y1 = terrain_cache.sample_height_at_world_xz(x1, z1).unwrap_or(0.0) + y_b;
                gizmos.line(Vec3::new(x0, y0, z0), Vec3::new(x1, y1, z1), col);
            }
        }

        if !should_show {
            continue;
        }
        active_ids.insert(anim.id);

        if !pool.rigs.contains_key(&anim.id) {
            let waves_mesh = meshes.add(empty_mesh());
            let waves_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let waves_entity = commands
                .spawn((
                    Mesh3d(waves_mesh.clone()),
                    MeshMaterial3d(waves_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    EarthquakeFxEntity,
                ))
                .id();

            let mmi_mesh = meshes.add(empty_mesh());
            let mmi_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let mmi_entity = commands
                .spawn((
                    Mesh3d(mmi_mesh.clone()),
                    MeshMaterial3d(mmi_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    EarthquakeFxEntity,
                ))
                .id();

            let epicenter_mesh = meshes.add(empty_mesh());
            let epicenter_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let epicenter_entity = commands
                .spawn((
                    Mesh3d(epicenter_mesh.clone()),
                    MeshMaterial3d(epicenter_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    EarthquakeFxEntity,
                ))
                .id();

            pool.rigs.insert(
                anim.id,
                EarthquakeRig {
                    waves_entity,
                    waves_mesh,
                    waves_mat,
                    mmi_entity,
                    mmi_mesh,
                    mmi_mat,
                    epicenter_entity,
                    epicenter_mesh,
                    epicenter_mat,
                },
            );
        }

        let seed = (anim.id.as_u128() as u32) ^ 0x517c_c1b7;
        if let Some(rig) = pool.rigs.get(&anim.id) {
            let w_mesh = build_seismic_waves_mesh(&terrain_cache, cx, cz, &cfg, eval, cam_dist);
            if let Some(mut m) = meshes.get_mut(&rig.waves_mesh) {
                *m = w_mesh;
            }
            let m_mesh = build_mmi_zones_mesh(
                &terrain_cache,
                cx,
                cz,
                &cfg,
                eval.shake_envelope,
                cam_dist,
            );
            if let Some(mut m) = meshes.get_mut(&rig.mmi_mesh) {
                *m = m_mesh;
            }
            let e_mesh = build_epicenter_and_cracks_mesh(
                &terrain_cache,
                cx,
                cz,
                &cfg,
                eval,
                cam_pos,
                cam_dist,
                sim_t,
                seed,
            );
            if let Some(mut m) = meshes.get_mut(&rig.epicenter_mesh) {
                *m = e_mesh;
            }
        }

        // Accumulate non-destructive camera shake during Play / Preview
        if allow_camera_shake && cfg.camera_shake_enabled && eval.shake_envelope > 0.005 {
            let dist_atten = if cfg.attenuate_shake_by_distance {
                let d = cam_target.distance(Vec2::new(cx, cz));
                let r = (cfg.impact_radius_m as f32).max(10.0);
                if d <= r {
                    1.0
                } else {
                    (1.0 - ((d - r) / (r * 0.75))).clamp(0.0, 1.0)
                }
            } else {
                1.0
            };
            let (off, roll) = compute_seismic_camera_shake(
                eval.effective_magnitude,
                eval.shake_envelope,
                cfg.camera_shake_multiplier,
                cam_dist,
                dist_atten,
                wall_t,
            );
            total_shake_offset += off;
            total_shake_roll += roll;
        }

        // Publish compact HUD alert badge while playing
        if show_hud && cfg.hud_alert_enabled {
            pool.active_hud_alerts.push(EarthquakeHudAlert {
                name: anim.name.clone(),
                magnitude: eval.effective_magnitude,
                depth_km: cfg.depth_km,
                radius_label: cfg.formatted_radius(),
                phase_label: eval.phase_label.to_string(),
                is_aftershock: eval.is_aftershock,
                shake_intensity: eval.shake_envelope,
            });
        }
    }

    // Apply or clear transient camera shake cleanly on this frame
    let had_shake =
        tcam.shake_offset_local.length_squared() > 1e-8 || tcam.shake_roll_rad.abs() > 1e-6;
    let has_shake = total_shake_offset.length_squared() > 1e-8 || total_shake_roll.abs() > 1e-6;
    if has_shake || had_shake {
        tcam.shake_offset_local = total_shake_offset;
        tcam.shake_roll_rad = total_shake_roll.clamp(-0.06, 0.06);
        tcam.apply_transform(&mut cam_tf);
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
    use twg_shared::environment_anim::EarthquakePreset;

    #[test]
    fn earthquake_unbounded_radius_and_meshes_build_cleanly() {
        let mut cfg = EarthquakeAnimConfig::default_for(EarthquakePreset::Megathrust);
        cfg.impact_radius_m = 250_000.0; // 250 km — verify NO artificial upper cap!
        let clean = cfg.sanitized();
        assert!((clean.impact_radius_m - 250_000.0).abs() < 1e-6);
        assert_eq!(clean.formatted_radius(), "250 km");

        let eval = clean.evaluate_at(6.0);
        assert!(eval.wave_active);
        assert!(eval.shake_envelope > 0.7);

        let cache = TerrainHeightCache::default();
        let w = build_seismic_waves_mesh(&cache, 0.0, 0.0, &clean, eval, 1500.0);
        assert!(w.count_vertices() > 200);
        let m = build_mmi_zones_mesh(&cache, 0.0, 0.0, &clean, eval.shake_envelope, 1500.0);
        assert!(m.count_vertices() > 200);
        let e = build_epicenter_and_cracks_mesh(
            &cache,
            0.0,
            0.0,
            &clean,
            eval,
            Vec3::new(0.0, 800.0, 800.0),
            1500.0,
            6.0,
            77,
        );
        assert!(e.count_vertices() > 100);
    }

    #[test]
    fn higher_magnitude_produces_stronger_camera_shake() {
        let (low_off, low_roll) = compute_seismic_camera_shake(3.5, 1.0, 1.0, 500.0, 1.0, 1.23);
        let (high_off, high_roll) = compute_seismic_camera_shake(8.2, 1.0, 1.0, 500.0, 1.0, 1.23);
        assert!(high_off.length() > low_off.length() * 5.0);
        assert!(high_roll.abs() > low_roll.abs() * 5.0);
    }

    #[test]
    fn aftershock_phase_triggers_after_quiet_pause() {
        let mut cfg = EarthquakeAnimConfig::default_for(EarthquakePreset::Strong);
        cfg.continuous = false;
        cfg.duration_sec = 10.0;
        cfg.aftershock_enabled = true;
        cfg.aftershock_delay_sec = 4.0;
        cfg.aftershock_duration_sec = 6.0;
        assert!((cfg.finite_active_duration_sec() - 20.0).abs() < 1e-6);

        let quiet = cfg.evaluate_at(12.0);
        assert!(!quiet.wave_active);
        assert_eq!(quiet.shake_envelope, 0.0);

        let after = cfg.evaluate_at(16.5);
        assert!(after.is_aftershock);
        assert!(after.wave_active);
        assert!(after.shake_envelope > 0.1);
        assert!(after.effective_magnitude < cfg.magnitude);
    }
}
