use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    f32::consts::{FRAC_PI_2, TAU},
    hash::{Hash, Hasher},
};

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use twg_shared::{
    environment_anim::{
        RainAnimConfig, RainCoverage, WaterAnimConfig, WaterEdgeStyle, WaterObjectBehavior,
        WaterSimKind, WaterSinkTrigger, is_rain_anim, is_water_anim, parse_rain_anim_config,
        parse_water_anim_config, point_in_water_polygon_lnglat,
    },
    geo::{GeoAnchor, haversine_distance_m},
    group_anim::collect_group_descendant_ids,
    models::Anim,
    route_formation::RouteMoveAnimConfig,
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    scene::{
        markers::MarkerWorldBounds,
        playback::{
            MarkerPlaybackPose, MarkerTiltOverride, MarkerVisibilityOverride, PlaybackOverrides,
            WaterSinkFxRipple,
        },
        skybox::PrimarySunLight,
        terrain::is_terrain_marker,
        volcano_fx::VolcanoFxPool,
        wind_fx::WindFxPool,
    },
    state::{
        AnimRunStatus, AppState, PlaybackState, SelectedEntity, SkyboxPreset, ToolMode,
        WaterSinkRunState,
    },
};

#[derive(Component)]
pub struct WaterFxEntity;

#[derive(Component)]
pub struct RainFxEntity;

struct WaterSurfaceRig {
    entity: Entity,
    mesh: Handle<Mesh>,
    material: Handle<StandardMaterial>,
    geom_sig: u64,
    /// Base subdivided top-surface XZ vertices (`[x, z]`).
    top_xz: Vec<[f32; 2]>,
    /// Minimum distance in meters from each top vertex to the polygon shoreline boundary.
    top_edge_dist: Vec<f32>,
    /// Triangle indices referencing `top_xz`.
    top_indices: Vec<u32>,
    /// Perimeter ring XZ vertices (ordered around the polygon outline) for side skirt walls.
    skirt_xz: Vec<[f32; 2]>,
    /// Centroid XZ in local world meters (used for relative wave phase).
    centroid_xz: [f32; 2],
}

struct WaterTopology {
    top_xz: Vec<[f32; 2]>,
    top_edge_dist: Vec<f32>,
    top_indices: Vec<u32>,
    skirt_xz: Vec<[f32; 2]>,
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

#[inline]
fn point_to_segment_dist(p: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    let abx = b[0] - a[0];
    let abz = b[1] - a[1];
    let len_sq = abx * abx + abz * abz;
    if len_sq <= 1e-8 {
        return (p[0] - a[0]).hypot(p[1] - a[1]);
    }
    let t = (((p[0] - a[0]) * abx + (p[1] - a[1]) * abz) / len_sq).clamp(0.0, 1.0);
    let qx = a[0] + abx * t;
    let qz = a[1] + abz * t;
    (p[0] - qx).hypot(p[1] - qz)
}

impl WaterSurfaceRig {
    fn despawn(
        self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        commands.entity(self.entity).despawn();
        meshes.remove(self.mesh.id());
        materials.remove(self.material.id());
    }
}

struct RainVolumeRig {
    streaks_entity: Entity,
    streaks_mesh: Handle<Mesh>,
    streaks_mat: Handle<StandardMaterial>,
    splashes_entity: Entity,
    splashes_mesh: Handle<Mesh>,
    splashes_mat: Handle<StandardMaterial>,
    cloud_entity: Entity,
    cloud_mat: Handle<StandardMaterial>,
}

impl RainVolumeRig {
    fn despawn(
        self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        commands.entity(self.streaks_entity).despawn();
        commands.entity(self.splashes_entity).despawn();
        commands.entity(self.cloud_entity).despawn();
        meshes.remove(self.streaks_mesh.id());
        meshes.remove(self.splashes_mesh.id());
        materials.remove(self.streaks_mat.id());
        materials.remove(self.splashes_mat.id());
        materials.remove(self.cloud_mat.id());
    }
}

#[derive(Resource, Default)]
pub struct EnvironmentFxPool {
    water_rigs: HashMap<Uuid, WaterSurfaceRig>,
    rain_rigs: HashMap<Uuid, RainVolumeRig>,
    shared_cloud_mesh: Option<Handle<Mesh>>,
    last_skybox: Option<SkyboxPreset>,
    base_sun_lux: Option<f32>,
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
fn hash_u32(mut x: u32) -> f32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x as f32) / (u32::MAX as f32)
}

fn geom_signature(geom: &[[f64; 3]], anchor_lng: f64, anchor_lat: f64) -> u64 {
    let mut h = DefaultHasher::new();
    geom.len().hash(&mut h);
    anchor_lng.to_bits().hash(&mut h);
    anchor_lat.to_bits().hash(&mut h);
    for p in geom {
        p[0].to_bits().hash(&mut h);
        p[1].to_bits().hash(&mut h);
    }
    h.finish()
}

/// Builds a subdivided, crack-free triangle mesh covering the exact polygon `ring_xz`,
/// so vertex waves deform smoothly while preserving exact concave river/coastline boundaries.
fn build_subdivided_water_topology(ring_xz: &[[f32; 2]]) -> Option<WaterTopology> {
    let mut cleaned: Vec<[f32; 2]> = Vec::with_capacity(ring_xz.len());
    for &p in ring_xz {
        if cleaned
            .last()
            .is_none_or(|prev| (p[0] - prev[0]).hypot(p[1] - prev[1]) > 0.05)
        {
            cleaned.push(p);
        }
    }
    if cleaned.len() >= 3
        && let (Some(&first), Some(&last)) = (cleaned.first(), cleaned.last())
        && (first[0] - last[0]).hypot(first[1] - last[1]) <= 0.05
    {
        cleaned.pop();
    }
    if cleaned.len() < 3 {
        return None;
    }

    // Ensure CCW winding in XZ (so +Y is upward normal when emitting (a, c, b) or (a, b, c))
    let mut signed_area = 0.0_f64;
    for i in 0..cleaned.len() {
        let p0 = cleaned[i];
        let p1 = cleaned[(i + 1) % cleaned.len()];
        signed_area += (p0[0] as f64) * (p1[1] as f64) - (p1[0] as f64) * (p0[1] as f64);
    }
    if signed_area < 0.0 {
        cleaned.reverse();
    }

    let flat: Vec<f64> = cleaned.iter().flat_map(|p| [p[0] as f64, p[1] as f64]).collect();
    let tris = earcutr::earcut(&flat, &[], 2).ok()?;
    if tris.len() < 3 {
        return None;
    }

    let (mut min_x, mut max_x, mut min_z, mut max_z) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    for p in &cleaned {
        min_x = min_x.min(p[0]);
        max_x = max_x.max(p[0]);
        min_z = min_z.min(p[1]);
        max_z = max_z.max(p[1]);
    }
    let span = (max_x - min_x).max(max_z - min_z).max(4.0);
    let max_edge = (span / 20.0).clamp(1.5, 45.0);

    let mut verts: Vec<[f32; 2]> = cleaned.clone();
    let mut cur_tris: Vec<[u32; 3]> = tris
        .chunks_exact(3)
        .map(|c| [c[0] as u32, c[1] as u32, c[2] as u32])
        .collect();

    // Up to 5 longest-edge midpoint subdivision passes (deduplicated edges -> zero T-junction cracks!)
    for _ in 0..5 {
        if verts.len() >= 1500 {
            break;
        }
        let mut edge_mid: HashMap<(u32, u32), u32> = HashMap::new();
        let mut next_tris: Vec<[u32; 3]> = Vec::with_capacity(cur_tris.len() * 2);
        let mut any_split = false;

        let mut get_mid = |a: u32, b: u32, verts: &mut Vec<[f32; 2]>| -> u32 {
            let key = if a < b { (a, b) } else { (b, a) };
            if let Some(&idx) = edge_mid.get(&key) {
                return idx;
            }
            let pa = verts[a as usize];
            let pb = verts[b as usize];
            let idx = verts.len() as u32;
            verts.push([(pa[0] + pb[0]) * 0.5, (pa[1] + pb[1]) * 0.5]);
            edge_mid.insert(key, idx);
            idx
        };

        for [i0, i1, i2] in cur_tris {
            let p0 = verts[i0 as usize];
            let p1 = verts[i1 as usize];
            let p2 = verts[i2 as usize];
            let d01 = (p0[0] - p1[0]).hypot(p0[1] - p1[1]);
            let d12 = (p1[0] - p2[0]).hypot(p1[1] - p2[1]);
            let d20 = (p2[0] - p0[0]).hypot(p2[1] - p0[1]);
            let s01 = d01 > max_edge;
            let s12 = d12 > max_edge;
            let s20 = d20 > max_edge;

            match (s01, s12, s20) {
                (false, false, false) => next_tris.push([i0, i1, i2]),
                (true, true, true) => {
                    any_split = true;
                    let m01 = get_mid(i0, i1, &mut verts);
                    let m12 = get_mid(i1, i2, &mut verts);
                    let m20 = get_mid(i2, i0, &mut verts);
                    next_tris.push([i0, m01, m20]);
                    next_tris.push([m01, i1, m12]);
                    next_tris.push([m20, m12, i2]);
                    next_tris.push([m01, m12, m20]);
                }
                (true, false, false) => {
                    any_split = true;
                    let m = get_mid(i0, i1, &mut verts);
                    next_tris.push([i0, m, i2]);
                    next_tris.push([m, i1, i2]);
                }
                (false, true, false) => {
                    any_split = true;
                    let m = get_mid(i1, i2, &mut verts);
                    next_tris.push([i0, i1, m]);
                    next_tris.push([i0, m, i2]);
                }
                (false, false, true) => {
                    any_split = true;
                    let m = get_mid(i2, i0, &mut verts);
                    next_tris.push([i0, i1, m]);
                    next_tris.push([m, i1, i2]);
                }
                (true, true, false) => {
                    any_split = true;
                    let m01 = get_mid(i0, i1, &mut verts);
                    let m12 = get_mid(i1, i2, &mut verts);
                    next_tris.push([m01, i1, m12]);
                    if d01 >= d12 {
                        next_tris.push([i0, m01, m12]);
                        next_tris.push([i0, m12, i2]);
                    } else {
                        next_tris.push([i0, m01, i2]);
                        next_tris.push([m01, m12, i2]);
                    }
                }
                (false, true, true) => {
                    any_split = true;
                    let m12 = get_mid(i1, i2, &mut verts);
                    let m20 = get_mid(i2, i0, &mut verts);
                    next_tris.push([m20, m12, i2]);
                    if d12 >= d20 {
                        next_tris.push([i0, i1, m12]);
                        next_tris.push([i0, m12, m20]);
                    } else {
                        next_tris.push([i0, i1, m20]);
                        next_tris.push([i1, m12, m20]);
                    }
                }
                (true, false, true) => {
                    any_split = true;
                    let m01 = get_mid(i0, i1, &mut verts);
                    let m20 = get_mid(i2, i0, &mut verts);
                    next_tris.push([i0, m01, m20]);
                    if d01 >= d20 {
                        next_tris.push([m01, i1, i2]);
                        next_tris.push([m01, i2, m20]);
                    } else {
                        next_tris.push([m01, i1, m20]);
                        next_tris.push([m20, i1, i2]);
                    }
                }
            }
        }
        cur_tris = next_tris;
        if !any_split {
            break;
        }
    }

    // Verify upward winding (+Y) on top surface: in right-handed Bevy (X right, Y up, Z south),
    // cross(p1 - p0, p2 - p0).y = (z1 - z0)*(x2 - x0) - (x1 - x0)*(z2 - z0).
    let mut indices = Vec::with_capacity(cur_tris.len() * 3);
    for [a, b, c] in cur_tris {
        let pa = verts[a as usize];
        let pb = verts[b as usize];
        let pc = verts[c as usize];
        let ny = (pb[1] - pa[1]) * (pc[0] - pa[0]) - (pb[0] - pa[0]) * (pc[1] - pa[1]);
        if ny >= 0.0 {
            indices.extend_from_slice(&[a, b, c]);
        } else {
            indices.extend_from_slice(&[a, c, b]);
        }
    }

    // Subdivide perimeter ring moderately so flood skirt walls match top wave edges smoothly
    let mut skirt = Vec::with_capacity(cleaned.len() * 2);
    for i in 0..cleaned.len() {
        let a = cleaned[i];
        let b = cleaned[(i + 1) % cleaned.len()];
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        let segs = ((len / max_edge).ceil() as usize).clamp(1, 16);
        for s in 0..segs {
            let f = s as f32 / segs as f32;
            skirt.push([a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]);
        }
    }

    // Precompute shortest distance from every subdivided top vertex to the polygon shoreline boundary
    let mut top_edge_dist = Vec::with_capacity(verts.len());
    for &v in &verts {
        let mut min_d = f32::MAX;
        for i in 0..cleaned.len() {
            let a = cleaned[i];
            let b = cleaned[(i + 1) % cleaned.len()];
            let d = point_to_segment_dist(v, a, b);
            if d < min_d {
                min_d = d;
            }
        }
        top_edge_dist.push(if min_d.is_finite() { min_d } else { 0.0 });
    }

    Some(WaterTopology {
        top_xz: verts,
        top_edge_dist,
        top_indices: indices,
        skirt_xz: skirt,
    })
}

#[inline]
fn eval_water_wave(
    x: f32,
    z: f32,
    t: f32,
    cfg: &WaterAnimConfig,
    fx: f32,
    fz: f32,
) -> (f32, f32, f32, f32) {
    let amp = cfg.wave_height_m as f32;
    if amp <= 1e-4 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let freq_scale = cfg.wave_frequency as f32;
    let speed = cfg.flow_speed_mps as f32;
    let px = -fz;
    let pz = fx;

    let (k1, k2, k3, a1, a2, a3, s1, s2, s3) = match cfg.kind {
        WaterSimKind::Ocean => (
            0.14 * freq_scale,
            0.23 * freq_scale,
            0.41 * freq_scale,
            amp * 0.62,
            amp * 0.28,
            amp * 0.14,
            speed * 0.85 + 0.9,
            speed * 1.15 + 1.3,
            speed * 1.65 + 2.1,
        ),
        WaterSimKind::River => (
            0.28 * freq_scale,
            0.52 * freq_scale,
            0.85 * freq_scale,
            amp * 0.55,
            amp * 0.30,
            amp * 0.18,
            speed * 1.45 + 1.2,
            speed * 1.85 + 1.8,
            speed * 2.40 + 2.5,
        ),
        WaterSimKind::Flood => (
            0.18 * freq_scale,
            0.34 * freq_scale,
            0.60 * freq_scale,
            amp * 0.50,
            amp * 0.32,
            amp * 0.18,
            speed * 0.90 + 0.6,
            speed * 1.25 + 1.1,
            speed * 1.70 + 1.7,
        ),
    };

    // Wave 1 along flow direction
    let d1x = fx;
    let d1z = fz;
    let ph1 = k1 * (x * d1x + z * d1z) - s1 * t;
    let h1 = a1 * ph1.sin();
    let dh1 = a1 * k1 * ph1.cos();

    // Wave 2 angled +35°
    let c2 = 0.819_f32;
    let sn2 = 0.574_f32;
    let d2x = fx * c2 + px * sn2;
    let d2z = fz * c2 + pz * sn2;
    let ph2 = k2 * (x * d2x + z * d2z) - s2 * t;
    let h2 = a2 * ph2.sin();
    let dh2 = a2 * k2 * ph2.cos();

    // Wave 3 angled -48°
    let c3 = 0.669_f32;
    let sn3 = -0.743_f32;
    let d3x = fx * c3 + px * sn3;
    let d3z = fz * c3 + pz * sn3;
    let ph3 = k3 * (x * d3x + z * d3z) - s3 * t;
    let h3 = a3 * ph3.sin();
    let dh3 = a3 * k3 * ph3.cos();

    let h = h1 + h2 + h3;
    let dh_dx = dh1 * d1x + dh2 * d2x + dh3 * d3x;
    let dh_dz = dh1 * d1z + dh2 * d2z + dh3 * d3z;
    let norm_crest = ((h / amp.max(0.01)) * 0.5 + 0.5).clamp(0.0, 1.0);
    (h, dh_dx, dh_dz, norm_crest)
}

fn build_animated_water_mesh(
    rig: &WaterSurfaceRig,
    cfg: &WaterAnimConfig,
    level_m: f32,
    t: f32,
) -> Mesh {
    let dir_rad = (cfg.flow_dir_deg as f32).to_radians();
    let fx = dir_rad.sin();
    let fz = -dir_rad.cos();
    let base_rgb = parse_hex_rgb(&cfg.color_hex, [0.05, 0.36, 0.54]);
    let alpha = cfg.opacity as f32;
    let foam_k = cfg.foam_intensity as f32;
    let edge_style = cfg.effective_edge_style();
    let base_alt = cfg.base_altitude_m as f32;
    let feather_m = (cfg.shore_feather_m as f32).max(0.5);

    let top_n = rig.top_xz.len();
    let skirt_n = rig.skirt_xz.len();
    let has_skirt = edge_style == WaterEdgeStyle::RaisedPool && level_m > 0.14 && skirt_n >= 3;

    let mut positions = Vec::with_capacity(top_n + if has_skirt { skirt_n * 4 } else { 0 });
    let mut normals = Vec::with_capacity(positions.capacity());
    let mut uvs = Vec::with_capacity(positions.capacity());
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(positions.capacity());
    let mut indices = Vec::with_capacity(rig.top_indices.len() + if has_skirt { skirt_n * 6 } else { 0 });

    for (i, &[x, z]) in rig.top_xz.iter().enumerate() {
        let rx = x - rig.centroid_xz[0];
        let rz = z - rig.centroid_xz[1];
        let (h, dh_dx, dh_dz, crest) = eval_water_wave(rx, rz, t, cfg, fx, fz);
        let crest_foam = ((crest - 0.62).max(0.0) / 0.38).powf(1.8) * foam_k;

        match edge_style {
            WaterEdgeStyle::NaturalShore => {
                let edge_dist = rig.top_edge_dist.get(i).copied().unwrap_or(feather_m);
                let edge_u = smoothstep(edge_dist / feather_m);

                // Keep boundary flush with flat OSM (or base_altitude_m) so there is zero
                // floating box/pool wall while interior retains subtle physical undulation.
                let phys_wave_scale = match cfg.kind {
                    WaterSimKind::Ocean => 0.28,
                    WaterSimKind::River => 0.14,
                    WaterSimKind::Flood => 0.20,
                };
                let interior_lift = (level_m.max(0.0) + h * phys_wave_scale).max(0.0);
                let y = base_alt + 0.03 + interior_lift * edge_u;

                // Preserve & subtly boost wave slope normals so specular sun glints and
                // trough/crest ripples stay vividly 3D even on a flush surface.
                let normal_boost = match cfg.kind {
                    WaterSimKind::Ocean => 1.35,
                    WaterSimKind::River => 1.55,
                    WaterSimKind::Flood => 1.25,
                };
                let n = Vec3::new(-dh_dx * normal_boost, 1.0, -dh_dz * normal_boost)
                    .normalize_or_zero();
                positions.push([x, y, z]);
                normals.push([n.x, n.y, n.z]);
                uvs.push([rx * 0.05, rz * 0.05]);

                // Breathing shoreline surf foam + river directional current streaks
                let along = rx * fx + rz * fz;
                let across = rx * (-fz) + rz * fx;
                let phase = along * 0.06 + across * 0.04;
                let edge_fade_in = (edge_u * 4.2).clamp(0.0, 1.0);
                let shore_foam = match cfg.kind {
                    WaterSimKind::Ocean => {
                        let surf_center = 0.28 + 0.10 * (t * 1.5 + phase).sin();
                        (1.0 - ((edge_u - surf_center) / 0.24).abs())
                            .max(0.0)
                            .powf(1.6)
                            * foam_k
                            * 0.65
                            * edge_fade_in
                    }
                    WaterSimKind::River => {
                        let surf_center = 0.20 + 0.06 * (t * 2.1 + phase).sin();
                        (1.0 - ((edge_u - surf_center) / 0.20).abs())
                            .max(0.0)
                            .powf(1.8)
                            * foam_k
                            * 0.36
                            * edge_fade_in
                    }
                    WaterSimKind::Flood => {
                        (1.0 - ((edge_u - 0.18) / 0.18).abs())
                            .max(0.0)
                            .powf(1.8)
                            * foam_k
                            * 0.24
                            * edge_fade_in
                    }
                };
                let river_streak = if cfg.kind == WaterSimKind::River {
                    let speed = cfg.flow_speed_mps as f32;
                    let streak_wave = ((across * 0.55
                        + (along * 0.08 - t * (speed * 0.45 + 0.5)).sin() * 0.8)
                        .sin()
                        * 0.5
                        + 0.5)
                        .powf(3.0);
                    let flow_pulse =
                        (along * 0.22 - t * (speed * 1.15 + 1.0)).sin() * 0.5 + 0.5;
                    streak_wave * flow_pulse * 0.18 * (0.4 + foam_k * 0.6) * edge_u
                } else {
                    0.0
                };

                // Slightly brighter shallow tint near shore, deeper tone toward center
                let shallow_lift = (1.0 - edge_u) * 0.16;
                let shade = 0.72 + 0.36 * crest + shallow_lift;
                let total_foam = (crest_foam * edge_u + shore_foam + river_streak).clamp(0.0, 1.2);
                let r = (base_rgb[0] * shade + total_foam * 0.76).clamp(0.0, 1.0);
                let g = (base_rgb[1] * shade + total_foam * 0.82).clamp(0.0, 1.0);
                let b = (base_rgb[2] * shade + total_foam * 0.86).clamp(0.0, 1.0);
                let base_a = (alpha + total_foam * 0.14).clamp(0.2, 0.98);
                let a = (base_a * edge_u).clamp(0.0, 0.98);
                colors.push([r, g, b, a]);
            }
            WaterEdgeStyle::RaisedPool => {
                let y = base_alt + (level_m + h).max(0.03);
                let n = Vec3::new(-dh_dx, 1.0, -dh_dz).normalize_or_zero();
                positions.push([x, y, z]);
                normals.push([n.x, n.y, n.z]);
                uvs.push([rx * 0.05, rz * 0.05]);

                // Deepen troughs and add crisp bright foam on crests
                let shade = 0.72 + 0.36 * crest;
                let r = (base_rgb[0] * shade + crest_foam * 0.75).clamp(0.0, 1.0);
                let g = (base_rgb[1] * shade + crest_foam * 0.80).clamp(0.0, 1.0);
                let b = (base_rgb[2] * shade + crest_foam * 0.85).clamp(0.0, 1.0);
                let a = (alpha + crest_foam * 0.14).clamp(0.2, 0.98);
                colors.push([r, g, b, a]);
            }
        }
    }
    indices.extend_from_slice(&rig.top_indices);

    // Side skirt walls only in RaisedPool mode (e.g. swimming pools, dams, elevated floods)
    if has_skirt {
        let y_bot = base_alt + 0.01_f32;
        let wall_col = [
            base_rgb[0] * 0.55,
            base_rgb[1] * 0.62,
            base_rgb[2] * 0.68,
            (alpha * 0.92).clamp(0.25, 0.96),
        ];
        for i in 0..skirt_n {
            let a = rig.skirt_xz[i];
            let b = rig.skirt_xz[(i + 1) % skirt_n];
            let (ha, _, _, _) = eval_water_wave(
                a[0] - rig.centroid_xz[0],
                a[1] - rig.centroid_xz[1],
                t,
                cfg,
                fx,
                fz,
            );
            let (hb, _, _, _) = eval_water_wave(
                b[0] - rig.centroid_xz[0],
                b[1] - rig.centroid_xz[1],
                t,
                cfg,
                fx,
                fz,
            );
            let ya = base_alt + (level_m + ha).max(0.04);
            let yb = base_alt + (level_m + hb).max(0.04);
            let edge = Vec2::new(b[0] - a[0], b[1] - a[1]);
            let out_n = Vec3::new(edge.y, 0.0, -edge.x).normalize_or_zero();
            let base = positions.len() as u32;
            positions.push([a[0], y_bot, a[1]]);
            positions.push([b[0], y_bot, b[1]]);
            positions.push([b[0], yb, b[1]]);
            positions.push([a[0], ya, a[1]]);
            for _ in 0..4 {
                normals.push([out_n.x, 0.0, out_n.z]);
                colors.push(wall_col);
            }
            uvs.extend_from_slice(&[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn build_rain_streaks_mesh(
    cfg: &RainAnimConfig,
    center_xz: Vec2,
    radius_m: f32,
    ceiling_m: f32,
    cam_pos: Vec3,
    t: f32,
    ramp: f32,
) -> Mesh {
    let drop_count = ((360.0 * cfg.intensity as f32 * ramp).round() as usize).clamp(0, 760);
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(drop_count * 4);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(drop_count * 4);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(drop_count * 4);
    let mut indices: Vec<u32> = Vec::with_capacity(drop_count * 6);

    let fall_spd = cfg.fall_speed_mps as f32;
    let wind_rad = (cfg.wind_dir_deg as f32).to_radians();
    let wind_spd = cfg.wind_speed_mps as f32;
    let vel = Vec3::new(wind_rad.sin() * wind_spd, -fall_spd, -wind_rad.cos() * wind_spd);
    let vel_dir = vel.normalize_or_zero();
    let streak_len = (cfg.drop_length_m as f32) * (0.75 + 0.004 * radius_m).clamp(0.8, 2.4);
    let streak_half_w = (0.045 + radius_m * 0.00045).clamp(0.045, 0.22);
    let rgb = parse_hex_rgb(&cfg.color_hex, [0.81, 0.91, 1.0]);
    let tip_alpha = (0.62 * ramp).clamp(0.0, 0.82);

    let cycle_dur = (ceiling_m / fall_spd.max(5.0)).max(0.4);

    for i in 0..drop_count {
        let idx = i as u32 + 1;
        let phase_off = hash_u32(idx.wrapping_mul(73_856_093));
        let u_raw = (t / cycle_dur) + phase_off;
        let cycle_id = u_raw.floor() as i32 as u32;
        let frac = u_raw.fract();

        let seed = idx
            .wrapping_mul(19_349_663)
            .wrapping_add(cycle_id.wrapping_mul(83_492_791));
        let r_frac = hash_u32(seed).sqrt();
        let ang = hash_u32(seed.wrapping_add(17)) * TAU;
        let base_x = center_xz.x + ang.cos() * r_frac * radius_m;
        let base_z = center_xz.y + ang.sin() * r_frac * radius_m;

        // Drop descends from ceiling_m to 0 while drifting with wind
        let fall_t = frac * cycle_dur;
        let tip = Vec3::new(
            base_x + vel.x * (fall_t - cycle_dur * 0.5),
            ceiling_m * (1.0 - frac),
            base_z + vel.z * (fall_t - cycle_dur * 0.5),
        );
        let tail = tip - vel_dir * streak_len;

        let to_cam = (cam_pos - tip).normalize_or_zero();
        let side = vel_dir.cross(to_cam).normalize_or_zero() * streak_half_w;
        if side.length_squared() < 1e-8 {
            continue;
        }

        let base = positions.len() as u32;
        positions.push((tip - side).to_array());
        positions.push((tip + side).to_array());
        positions.push((tail + side).to_array());
        positions.push((tail - side).to_array());
        for _ in 0..4 {
            normals.push([0.0, 1.0, 0.0]);
        }
        colors.push([rgb[0], rgb[1], rgb[2], tip_alpha]);
        colors.push([rgb[0], rgb[1], rgb[2], tip_alpha]);
        colors.push([rgb[0], rgb[1], rgb[2], 0.02]);
        colors.push([rgb[0], rgb[1], rgb[2], 0.02]);
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

fn build_rain_splashes_mesh(
    cfg: &RainAnimConfig,
    center_xz: Vec2,
    radius_m: f32,
    t: f32,
    ramp: f32,
) -> Mesh {
    let count = if cfg.splash_enabled {
        ((90.0 * cfg.intensity as f32 * ramp).round() as usize).clamp(0, 160)
    } else {
        0
    };
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(count * 8);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(count * 8);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(count * 8);
    let mut indices: Vec<u32> = Vec::with_capacity(count * 24);

    let rgb = parse_hex_rgb(&cfg.color_hex, [0.85, 0.94, 1.0]);
    let splash_dur = 0.34_f32;
    let max_r = (0.35 + radius_m * 0.0028).clamp(0.35, 1.4);

    for i in 0..count {
        let idx = i as u32 + 991;
        let phase = hash_u32(idx.wrapping_mul(265_443_576));
        let u = t / splash_dur + phase;
        let cyc = u.floor() as i32 as u32;
        let f = u.fract();

        let seed = idx
            .wrapping_mul(1_597_334_677)
            .wrapping_add(cyc.wrapping_mul(381_201_580));
        let r_frac = hash_u32(seed).sqrt();
        let ang = hash_u32(seed.wrapping_add(31)) * TAU;
        let cx = center_xz.x + ang.cos() * r_frac * radius_m;
        let cz = center_xz.y + ang.sin() * r_frac * radius_m;

        let r_out = max_r * (0.18 + 0.82 * f);
        let r_in = (r_out - (0.08 + max_r * 0.14) * (1.0 - f * 0.5)).max(0.02);
        let alpha = (1.0 - f).powi(2) * 0.52 * ramp;
        let col = [rgb[0], rgb[1], rgb[2], alpha];

        let base = positions.len() as u32;
        for k in 0..4u32 {
            let a = (k as f32) * FRAC_PI_2;
            let ca = a.cos();
            let sa = a.sin();
            positions.push([cx + ca * r_in, 0.09, cz + sa * r_in]);
            positions.push([cx + ca * r_out, 0.09, cz + sa * r_out]);
            normals.push([0.0, 1.0, 0.0]);
            normals.push([0.0, 1.0, 0.0]);
            colors.push(col);
            colors.push(col);
        }
        for k in 0..4u32 {
            let nk = (k + 1) % 4;
            let i0 = base + k * 2;
            let o0 = i0 + 1;
            let i1 = base + nk * 2;
            let o1 = i1 + 1;
            indices.extend_from_slice(&[i0, o1, o0, i0, i1, o1]);
        }
    }

    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// Evaluates deterministic lightning flash factor (`0.0..=1.0`) and optional 3D jagged bolt
/// polyline at `t`.
fn eval_lightning_bolt(
    cfg: &RainAnimConfig,
    center_xz: Vec2,
    radius_m: f32,
    ceiling_m: f32,
    t: f32,
) -> (f32, Option<Vec<Vec3>>) {
    if !cfg.lightning_enabled {
        return (0.0, None);
    }
    let interval = cfg.lightning_interval_sec as f32;
    let slot = (t / interval).floor() as i32 as u32;
    let local_t = t - (slot as f32) * interval;
    let trigger_offset = 0.25 + hash_u32(slot.wrapping_mul(918_273) + 7) * (interval * 0.65);
    let dt = local_t - trigger_offset;
    if !(0.0..=0.26).contains(&dt) {
        return (0.0, None);
    }

    // Double-flicker lightning envelope
    let flash = if dt < 0.07 {
        1.0
    } else if dt < 0.12 {
        0.25
    } else if dt < 0.18 {
        0.85
    } else {
        ((0.26 - dt) / 0.08).clamp(0.0, 1.0)
    };

    let seed = slot.wrapping_mul(2_654_435_761).wrapping_add(1337);
    let ang = hash_u32(seed) * TAU;
    let r = (0.15 + 0.72 * hash_u32(seed + 1)) * radius_m;
    let bx = center_xz.x + ang.cos() * r;
    let bz = center_xz.y + ang.sin() * r;
    let top_y = (ceiling_m * 1.15).max(55.0);

    let segs = 10usize;
    let mut pts = Vec::with_capacity(segs + 1);
    for s in 0..=segs {
        let f = s as f32 / segs as f32;
        let jitter = if s == 0 || s == segs {
            0.0
        } else {
            (radius_m * 0.07).clamp(2.0, 14.0)
        };
        let jx = (hash_u32(seed + (s as u32) * 19 + 3) - 0.5) * 2.0 * jitter;
        let jz = (hash_u32(seed + (s as u32) * 37 + 5) - 0.5) * 2.0 * jitter;
        pts.push(Vec3::new(bx + jx, top_y * (1.0 - f), bz + jz));
    }
    (flash, Some(pts))
}

#[inline]
fn segment_intersects_segment_2d(
    a0: [f64; 2],
    a1: [f64; 2],
    b0: [f64; 2],
    b1: [f64; 2],
) -> Option<f64> {
    let r = [a1[0] - a0[0], a1[1] - a0[1]];
    let s = [b1[0] - b0[0], b1[1] - b0[1]];
    let denom = r[0] * s[1] - r[1] * s[0];
    if denom.abs() <= 1e-10 {
        return None;
    }
    let qp = [b0[0] - a0[0], b0[1] - a0[1]];
    let t = (qp[0] * s[1] - qp[1] * s[0]) / denom;
    let u = (qp[0] * r[1] - qp[1] * r[0]) / denom;
    if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
        Some(t)
    } else {
        None
    }
}

fn point_in_polygon_xz(p: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let n = poly.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let xi = poly[i][0];
        let zi = poly[i][1];
        let xj = poly[j][0];
        let zj = poly[j][1];
        let crosses = (zi > p[1]) != (zj > p[1]);
        if crosses {
            let denom = zj - zi;
            if denom.abs() > 1e-12 {
                let x_hit = (xj - xi) * (p[1] - zi) / denom + xi;
                if p[0] < x_hit {
                    inside = !inside;
                }
            }
        }
        j = i;
    }
    inside
}

/// Clamps a surface Route animation's traveled distance `dist_m` so that any 3D object NOT listed
/// in a Water polygon's `water_objects` stops cleanly right at the shoreline instead of entering
/// the sea/river. Airborne routes (`altitude > water surface + 2.5m`) pass freely over water.
///
/// Returns `(clamped_dist_m, was_blocked)`.
pub fn clamp_route_distance_for_water(
    geom: &[[f64; 3]],
    dist_m: f64,
    marker_id: Uuid,
    anims: &[Anim],
    hidden_ids: &HashSet<Uuid>,
    anchor: &GeoAnchor,
) -> (f64, bool) {
    if geom.len() < 2 || dist_m <= 0.0 {
        return (dist_m.max(0.0), false);
    }

    let mut earliest_entry: Option<f64> = None;

    for water_anim in anims {
        if !is_water_anim(water_anim)
            || hidden_ids.contains(&water_anim.id)
            || water_anim.geom.len() < 3
        {
            continue;
        }
        let cfg = parse_water_anim_config(water_anim);
        if !cfg.effective_block_unlisted_routes() || cfg.find_object(marker_id).is_some() {
            continue;
        }

        let air_threshold_alt =
            cfg.base_altitude_m + cfg.start_level_m.max(cfg.target_level_m).max(0.0) + 2.5;
        let poly: Vec<[f64; 2]> = water_anim
            .geom
            .iter()
            .map(|p| {
                let l = anchor.lng_lat_alt_to_local(p[0], p[1], 0.0);
                [l[0] as f64, l[2] as f64]
            })
            .collect();
        let pn = poly.len();
        if pn < 3 {
            continue;
        }

        let mut acc_dist = 0.0_f64;
        for (seg_idx, w) in geom.windows(2).enumerate() {
            let seg_len = haversine_distance_m(w[0][0], w[0][1], w[1][0], w[1][1]).max(0.01);
            if acc_dist > dist_m + 0.5 {
                break;
            }
            // Airborne segment flying well above water surface -> never blocked
            if w[0][2].min(w[1][2]) > air_threshold_alt {
                acc_dist += seg_len;
                continue;
            }

            let l0 = anchor.lng_lat_alt_to_local(w[0][0], w[0][1], 0.0);
            let l1 = anchor.lng_lat_alt_to_local(w[1][0], w[1][1], 0.0);
            let a0 = [l0[0] as f64, l0[2] as f64];
            let a1 = [l1[0] as f64, l1[2] as f64];

            if seg_idx == 0 && w[0][2] <= air_threshold_alt && point_in_polygon_xz(a0, &poly) {
                earliest_entry = Some(0.0);
                break;
            }

            let mut min_t: Option<f64> = None;
            for i in 0..pn {
                let b0 = poly[i];
                let b1 = poly[(i + 1) % pn];
                if let Some(t) = segment_intersects_segment_2d(a0, a1, b0, b1) {
                    let alt_at_hit = w[0][2] + (w[1][2] - w[0][2]) * t;
                    if alt_at_hit <= air_threshold_alt {
                        min_t = Some(min_t.map_or(t, |cur| cur.min(t)));
                    }
                }
            }
            if let Some(t) = min_t {
                let hit_dist = acc_dist + seg_len * t;
                earliest_entry = Some(earliest_entry.map_or(hit_dist, |cur| cur.min(hit_dist)));
                break;
            }
            acc_dist += seg_len;
        }
    }

    if let Some(entry_d) = earliest_entry {
        let stop_d = (entry_d - 0.35).max(0.0);
        if dist_m + 1e-4 >= stop_d {
            return (stop_d, true);
        }
    }
    (dist_m, false)
}

#[inline]
fn eval_water_surface_at_xz(
    wx: f32,
    wz: f32,
    poly_xz: &[[f32; 2]],
    centroid_xz: [f32; 2],
    cfg: &WaterAnimConfig,
    level_m: f32,
    sim_t: f32,
) -> (f32, f32, f32, f32) {
    let dir_rad = (cfg.flow_dir_deg as f32).to_radians();
    let fx = dir_rad.sin();
    let fz = -dir_rad.cos();
    let (h, dh_dx, dh_dz, _) =
        eval_water_wave(wx - centroid_xz[0], wz - centroid_xz[1], sim_t, cfg, fx, fz);

    let base_alt = cfg.base_altitude_m as f32;
    let mut edge_dist = f32::MAX;
    for i in 0..poly_xz.len() {
        let d = point_to_segment_dist([wx, wz], poly_xz[i], poly_xz[(i + 1) % poly_xz.len()]);
        if d < edge_dist {
            edge_dist = d;
        }
    }
    if !edge_dist.is_finite() {
        edge_dist = 0.0;
    }

    let surface_y = match cfg.effective_edge_style() {
        WaterEdgeStyle::NaturalShore => {
            let feather_m = (cfg.shore_feather_m as f32).max(0.5);
            let edge_u = smoothstep(edge_dist / feather_m);
            let phys_wave_scale = match cfg.kind {
                WaterSimKind::Ocean => 0.28,
                WaterSimKind::River => 0.14,
                WaterSimKind::Flood => 0.20,
            };
            let interior_lift = (level_m.max(0.0) + h * phys_wave_scale).max(0.0);
            base_alt + 0.03 + interior_lift * edge_u
        }
        WaterEdgeStyle::RaisedPool => base_alt + (level_m + h).max(0.03),
    };
    (surface_y, dh_dx, dh_dz, edge_dist)
}

/// Applies buoyancy (`Float`), half-submerged bobbing (`HalfSubmerged`), and progressive sinking +
/// auto-hide (`Sink`) to 3D markers registered on Water (Ocean/River/Flood) animations.
///
/// Composes cleanly on top of active Route animations and 3D Model Actions.
pub fn apply_water_object_interactions(
    state: &AppState,
    playback: &mut PlaybackState,
    preview_scope: Option<&HashSet<Uuid>>,
    marker_bounds: &MarkerWorldBounds,
    dt: f64,
    wall_t: f32,
    overrides: &mut PlaybackOverrides,
) {
    let is_play_mode = playback.play_test_mode;
    let is_editor_route_preview =
        !playback.play_test_mode && playback.editor_preview_anim_id.is_some();

    // Collect water animations, preferring live unsaved edits in `state.anim_edit` during Plot Editor
    let water_anims: Vec<Anim> = state
        .anims
        .iter()
        .filter(|a| is_water_anim(a) && !state.hidden_entity_ids.contains(&a.id) && a.geom.len() >= 3)
        .map(|a| {
            if !is_play_mode
                && let Some(edit) = &state.anim_edit
                && edit.id == a.id
            {
                edit.clone()
            } else {
                a.clone()
            }
        })
        .collect();

    for anim in &water_anims {
        let cfg = parse_water_anim_config(anim);
        if cfg.water_objects.is_empty() {
            continue;
        }

        let track_opt = playback.tracks.get(&anim.id).cloned();
        let track_playing = track_opt
            .as_ref()
            .is_some_and(|t| t.status == AnimRunStatus::Playing);
        let track_active = track_opt
            .as_ref()
            .is_some_and(|t| matches!(t.status, AnimRunStatus::Playing | AnimRunStatus::Paused));
        let in_scope = preview_scope.is_none_or(|s| s.contains(&anim.id));

        let is_selected_in_editor = !is_play_mode && state.selected == SelectedEntity::Anim(anim.id);
        let has_editor_sink_preview = !is_play_mode
            && state
                .water_sink_preview
                .is_some_and(|(aid, _, _)| aid == anim.id);

        // Determine if this water body should drive its registered objects right now:
        // - In Play Skenario: always active for registered objects inside the water (so a Route
        //   entering the sea immediately floats/submerges/sinks even before manually hitting Play on Water).
        // - In Plot Editor Route/Group Preview: active for any water in scope or always-previewed.
        // - In Plot Editor Idle: active only when this Water animation itself is selected (so clicking
        //   a 3D marker to Move/Rotate/Scale it always uses its clean resting transform!).
        let should_eval = if is_play_mode {
            true
        } else if is_editor_route_preview {
            in_scope || cfg.always_preview_in_editor
        } else {
            is_selected_in_editor && (cfg.always_preview_in_editor || has_editor_sink_preview)
        };
        if !should_eval {
            continue;
        }

        let (sim_t, level_m, water_elapsed) = if track_active {
            let tr_t = track_opt.as_ref().map(|t| t.distance_m).unwrap_or(0.0);
            let el = (tr_t - cfg.delay_sec).max(0.0);
            (el as f32, cfg.water_level_at(el) as f32, el)
        } else {
            let lvl = if cfg.kind == WaterSimKind::Flood {
                cfg.target_level_m as f32
            } else {
                cfg.start_level_m as f32
            };
            (wall_t, lvl, 0.0)
        };

        let poly_xz: Vec<[f32; 2]> = anim
            .geom
            .iter()
            .map(|p| {
                let l = state.geo_anchor.lng_lat_alt_to_local(p[0], p[1], 0.0);
                [l[0], l[2]]
            })
            .collect();
        let n_inv = 1.0 / (poly_xz.len() as f32);
        let centroid_xz = [
            poly_xz.iter().map(|p| p[0]).sum::<f32>() * n_inv,
            poly_xz.iter().map(|p| p[1]).sum::<f32>() * n_inv,
        ];
        let dir_rad = (cfg.flow_dir_deg as f32).to_radians();
        let fx = dir_rad.sin();
        let fz = -dir_rad.cos();

        for item in &cfg.water_objects {
            let Some(marker) = state.markers.iter().find(|m| m.id == item.marker_id) else {
                continue;
            };
            if is_terrain_marker(marker) || state.hidden_entity_ids.contains(&marker.id) {
                continue;
            }

            let existing_route_pose = overrides.markers.get(&marker.id).cloned();
            let has_route_override = existing_route_pose.is_some();
            let (mut cur_lng, mut cur_lat, cur_alt, mut cur_rot_y, cur_moving, cur_move_anim) =
                if let Some(ref rp) = existing_route_pose {
                    (
                        rp.lng,
                        rp.lat,
                        rp.altitude,
                        rp.rot_y,
                        rp.moving,
                        rp.move_anim.clone(),
                    )
                } else {
                    (
                        marker.lng,
                        marker.lat,
                        marker.altitude,
                        marker.rot_y,
                        false,
                        RouteMoveAnimConfig::default(),
                    )
                };

            let editor_preview_elapsed = if !is_play_mode
                && let Some((paid, pmid, el)) = state.water_sink_preview
                && paid == anim.id
                && pmid == marker.id
            {
                Some(el as f64)
            } else {
                None
            };

            let run_key = (anim.id, marker.id);
            let existing_run_state = playback
                .water_sink_runs
                .get(&run_key)
                .map(|r| r.state)
                .unwrap_or(WaterSinkRunState::Idle);

            // If already sinking or sunk, hold the locked XZ position where sinking began
            if is_play_mode
                && item.behavior == WaterObjectBehavior::Sink
                && matches!(
                    existing_run_state,
                    WaterSinkRunState::Sinking | WaterSinkRunState::Sunk
                )
                && let Some(run) = playback.water_sink_runs.get(&run_key)
                && let Some(locked) = run.locked_lnglat
            {
                cur_lng = locked[0];
                cur_lat = locked[1];
                if let Some(ry) = run.locked_rot_y {
                    cur_rot_y = ry;
                }
            }

            let inside_water = point_in_water_polygon_lnglat(cur_lng, cur_lat, &anim.geom);

            // Skip airborne markers flying high above water
            let air_threshold_alt =
                cfg.base_altitude_m + (level_m as f64).max(0.0) + 2.5;
            if cur_alt > air_threshold_alt
                && editor_preview_elapsed.is_none()
                && existing_run_state == WaterSinkRunState::Idle
            {
                continue;
            }

            if !inside_water
                && editor_preview_elapsed.is_none()
                && existing_run_state == WaterSinkRunState::Idle
            {
                continue;
            }

            let obj_h = marker_bounds
                .bounds
                .get(&marker.id)
                .map(|b| (b.world_max.y - b.world_min.y) as f64)
                .filter(|h| h.is_finite() && *h > 0.25)
                .unwrap_or_else(|| (marker.scale_y.abs() * 12.0).clamp(1.6, 18.0));
            let obj_radius = marker_bounds
                .bounds
                .get(&marker.id)
                .map(|b| b.footprint_radius.max(0.8))
                .unwrap_or_else(|| (obj_h as f32 * 0.45).clamp(0.8, 12.0));

            // Optional gentle current drift for stationary floating objects in Play Skenario
            if item.behavior == WaterObjectBehavior::Float
                && item.drift_enabled
                && !has_route_override
                && is_play_mode
                && track_active
            {
                let drift_dist =
                    (cfg.flow_speed_mps * item.drift_factor * water_elapsed).max(0.0) as f32;
                if drift_dist > 0.01 {
                    let start_l = state
                        .geo_anchor
                        .lng_lat_alt_to_local(cur_lng, cur_lat, 0.0);
                    let cand_x = start_l[0] + fx * drift_dist;
                    let cand_z = start_l[2] + fz * drift_dist;
                    let (cand_lng, cand_lat, _) =
                        state.geo_anchor.local_to_lng_lat_alt([cand_x, 0.0, cand_z]);
                    if point_in_water_polygon_lnglat(cand_lng, cand_lat, &anim.geom) {
                        cur_lng = cand_lng;
                        cur_lat = cand_lat;
                    } else {
                        // Binary-search along drift ray so object stops neatly inside the shoreline
                        let mut lo = 0.0_f32;
                        let mut hi = 1.0_f32;
                        for _ in 0..7 {
                            let mid = 0.5 * (lo + hi);
                            let mx = start_l[0] + fx * drift_dist * mid;
                            let mz = start_l[2] + fz * drift_dist * mid;
                            let (mlng, mlat, _) =
                                state.geo_anchor.local_to_lng_lat_alt([mx, 0.0, mz]);
                            if point_in_water_polygon_lnglat(mlng, mlat, &anim.geom) {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        }
                        let fx_x = start_l[0] + fx * drift_dist * lo;
                        let fx_z = start_l[2] + fz * drift_dist * lo;
                        let (flng, flat, _) =
                            state.geo_anchor.local_to_lng_lat_alt([fx_x, 0.0, fx_z]);
                        cur_lng = flng;
                        cur_lat = flat;
                    }
                }
            }

            let local = state
                .geo_anchor
                .lng_lat_alt_to_local(cur_lng, cur_lat, 0.0);
            let (surface_y_f32, dh_dx, dh_dz, edge_dist) = eval_water_surface_at_xz(
                local[0],
                local[2],
                &poly_xz,
                centroid_xz,
                &cfg,
                level_m,
                sim_t,
            );
            let surface_y = surface_y_f32 as f64;
            // Smooth entry factor from shoreline into open water (prevents sudden vertical pop when walking/driving in)
            let shore_entry_u = if inside_water {
                smoothstep((edge_dist / 2.2).clamp(0.0, 1.0)) as f64
            } else {
                1.0
            };

            // Transform world wave slope (dh_dx, dh_dz) into object-local pitch & roll degrees
            let yaw_rad = (cur_rot_y as f32).to_radians();
            let cy = yaw_rad.cos();
            let sy = yaw_rad.sin();
            let local_slope_fwd = dh_dx * sy + dh_dz * cy;
            let local_slope_right = dh_dx * cy - dh_dz * sy;
            let wave_pitch_deg =
                ((-local_slope_fwd).atan().to_degrees() as f64 * 1.15).clamp(-24.0, 24.0)
                    * shore_entry_u;
            let wave_roll_deg =
                (local_slope_right.atan().to_degrees() as f64 * 1.15).clamp(-24.0, 24.0)
                    * shore_entry_u;

            match item.behavior {
                WaterObjectBehavior::Float => {
                    let (pose_rx, pose_rz) = item.float_pose.base_tilt_deg();
                    let water_alt = surface_y - obj_h * 0.06;
                    let alt = cur_alt + (water_alt - cur_alt) * shore_entry_u;
                    overrides.markers.insert(
                        marker.id,
                        MarkerPlaybackPose {
                            lng: cur_lng,
                            lat: cur_lat,
                            altitude: alt,
                            rot_y: cur_rot_y,
                            moving: cur_moving,
                            move_anim: cur_move_anim,
                        },
                    );
                    overrides.marker_tilts.insert(
                        marker.id,
                        MarkerTiltOverride {
                            rot_x: marker.rot_x + pose_rx * shore_entry_u + wave_pitch_deg,
                            rot_z: marker.rot_z + pose_rz * shore_entry_u + wave_roll_deg,
                        },
                    );
                }
                WaterObjectBehavior::HalfSubmerged => {
                    let water_alt = surface_y - obj_h * item.submerge_ratio;
                    let alt = cur_alt + (water_alt - cur_alt) * shore_entry_u;
                    overrides.markers.insert(
                        marker.id,
                        MarkerPlaybackPose {
                            lng: cur_lng,
                            lat: cur_lat,
                            altitude: alt,
                            rot_y: cur_rot_y,
                            moving: cur_moving,
                            move_anim: cur_move_anim,
                        },
                    );
                    overrides.marker_tilts.insert(
                        marker.id,
                        MarkerTiltOverride {
                            rot_x: marker.rot_x + wave_pitch_deg * 0.65,
                            rot_z: marker.rot_z + wave_roll_deg * 0.65,
                        },
                    );
                    let clip_slug = item.half_submerged_anim_slug.trim();
                    if !clip_slug.is_empty() && inside_water {
                        let water_paused = track_opt
                            .as_ref()
                            .is_some_and(|t| t.status == AnimRunStatus::Paused);
                        overrides.water_clip_overrides.insert(
                            marker.id,
                            crate::scene::playback::WaterClipOverride {
                                action_slug: clip_slug.to_string(),
                                speed: item.half_submerged_anim_speed,
                                paused: water_paused,
                            },
                        );
                    }
                }
                WaterObjectBehavior::Sink => {
                    // Case 1: Live Plot Editor preview for this sinking object
                    if let Some(el) = editor_preview_elapsed {
                        let dur = item.sink_duration_sec.max(0.5);
                        let p = (el / dur).clamp(0.0, 1.0);
                        if p >= 1.0 {
                            overrides.visibility.insert(
                                marker.id,
                                MarkerVisibilityOverride {
                                    visible: false,
                                    scale_factor: 0.01,
                                    altitude_offset_m: -obj_h * 1.4,
                                },
                            );
                        } else {
                            let smooth_p = smoothstep(p as f32) as f64;
                            let sink_depth = obj_h * 1.35 * p.powf(1.35);
                            let alt = surface_y - sink_depth;
                            overrides.markers.insert(
                                marker.id,
                                MarkerPlaybackPose {
                                    lng: cur_lng,
                                    lat: cur_lat,
                                    altitude: alt,
                                    rot_y: cur_rot_y,
                                    moving: false,
                                    move_anim: RouteMoveAnimConfig::default(),
                                },
                            );
                            overrides.marker_tilts.insert(
                                marker.id,
                                MarkerTiltOverride {
                                    rot_x: marker.rot_x
                                        + item.sink_tilt_deg * 0.45 * smooth_p
                                        + wave_pitch_deg * (1.0 - p * 0.6),
                                    rot_z: marker.rot_z
                                        + item.sink_tilt_deg * smooth_p
                                        + wave_roll_deg * (1.0 - p * 0.6),
                                },
                            );
                            overrides.water_sink_ripples.push(WaterSinkFxRipple {
                                lng: cur_lng,
                                lat: cur_lat,
                                surface_y: surface_y_f32,
                                progress: p as f32,
                                radius_m: obj_radius,
                            });
                        }
                        continue;
                    }

                    // Case 2: Play Skenario runtime sinking state machine
                    if is_play_mode {
                        let should_auto_trigger = existing_run_state == WaterSinkRunState::Idle
                            && match item.sink_trigger {
                                WaterSinkTrigger::Manual => false,
                                WaterSinkTrigger::OnEnterWater => inside_water,
                                WaterSinkTrigger::OnWaterPlay => {
                                    inside_water
                                        && track_playing
                                        && water_elapsed >= item.sink_delay_sec
                                }
                            };
                        if should_auto_trigger {
                            let run = playback.water_sink_runs.entry(run_key).or_default();
                            run.state = WaterSinkRunState::Sinking;
                            run.elapsed_sec = 0.0;
                            run.locked_lnglat = Some([cur_lng, cur_lat, surface_y]);
                            run.locked_rot_y = Some(cur_rot_y);
                        }

                        let run_state = playback
                            .water_sink_runs
                            .get(&run_key)
                            .map(|r| r.state)
                            .unwrap_or(WaterSinkRunState::Idle);

                        match run_state {
                            WaterSinkRunState::Idle => {
                                // Float steadily on surface until user clicks Play Sink (or trigger fires)
                                let water_alt = surface_y - obj_h * 0.06;
                                let alt = cur_alt + (water_alt - cur_alt) * shore_entry_u;
                                overrides.markers.insert(
                                    marker.id,
                                    MarkerPlaybackPose {
                                        lng: cur_lng,
                                        lat: cur_lat,
                                        altitude: alt,
                                        rot_y: cur_rot_y,
                                        moving: cur_moving,
                                        move_anim: cur_move_anim,
                                    },
                                );
                                overrides.marker_tilts.insert(
                                    marker.id,
                                    MarkerTiltOverride {
                                        rot_x: marker.rot_x + wave_pitch_deg,
                                        rot_z: marker.rot_z + wave_roll_deg,
                                    },
                                );
                            }
                            WaterSinkRunState::Sinking => {
                                let dur = item.sink_duration_sec.max(0.5);
                                let paused_water = track_opt
                                    .as_ref()
                                    .is_some_and(|t| t.status == AnimRunStatus::Paused);
                                let (p, lock_lng, lock_lat, lock_ry) = {
                                    let run = playback.water_sink_runs.entry(run_key).or_default();
                                    if run.locked_lnglat.is_none() {
                                        run.locked_lnglat = Some([cur_lng, cur_lat, surface_y]);
                                        run.locked_rot_y = Some(cur_rot_y);
                                    }
                                    if !paused_water {
                                        run.elapsed_sec += dt;
                                    }
                                    let prog = (run.elapsed_sec / dur).clamp(0.0, 1.0);
                                    if prog >= 1.0 {
                                        run.state = WaterSinkRunState::Sunk;
                                    }
                                    let lk = run.locked_lnglat.unwrap_or([cur_lng, cur_lat, surface_y]);
                                    (prog, lk[0], lk[1], run.locked_rot_y.unwrap_or(cur_rot_y))
                                };

                                if p >= 1.0 {
                                    overrides.visibility.insert(
                                        marker.id,
                                        MarkerVisibilityOverride {
                                            visible: false,
                                            scale_factor: 0.01,
                                            altitude_offset_m: -obj_h * 1.4,
                                        },
                                    );
                                } else {
                                    let smooth_p = smoothstep(p as f32) as f64;
                                    let sink_depth = obj_h * 1.35 * p.powf(1.35);
                                    let alt = surface_y - sink_depth;
                                    overrides.markers.insert(
                                        marker.id,
                                        MarkerPlaybackPose {
                                            lng: lock_lng,
                                            lat: lock_lat,
                                            altitude: alt,
                                            rot_y: lock_ry,
                                            moving: false,
                                            move_anim: RouteMoveAnimConfig::default(),
                                        },
                                    );
                                    overrides.marker_tilts.insert(
                                        marker.id,
                                        MarkerTiltOverride {
                                            rot_x: marker.rot_x
                                                + item.sink_tilt_deg * 0.45 * smooth_p
                                                + wave_pitch_deg * (1.0 - p * 0.6),
                                            rot_z: marker.rot_z
                                                + item.sink_tilt_deg * smooth_p
                                                + wave_roll_deg * (1.0 - p * 0.6),
                                        },
                                    );
                                    overrides.water_sink_ripples.push(WaterSinkFxRipple {
                                        lng: lock_lng,
                                        lat: lock_lat,
                                        surface_y: surface_y_f32,
                                        progress: p as f32,
                                        radius_m: obj_radius,
                                    });
                                }
                            }
                            WaterSinkRunState::Sunk => {
                                overrides.visibility.insert(
                                    marker.id,
                                    MarkerVisibilityOverride {
                                        visible: false,
                                        scale_factor: 0.01,
                                        altitude_offset_m: -obj_h * 1.4,
                                    },
                                );
                            }
                        }
                    } else {
                        // Plot Editor idle (no sink preview running): show gently floating at surface
                        let water_alt = surface_y - obj_h * 0.06;
                        let alt = cur_alt + (water_alt - cur_alt) * shore_entry_u;
                        overrides.markers.insert(
                            marker.id,
                            MarkerPlaybackPose {
                                lng: cur_lng,
                                lat: cur_lat,
                                altitude: alt,
                                rot_y: cur_rot_y,
                                moving: cur_moving,
                                move_anim: cur_move_anim,
                            },
                        );
                        overrides.marker_tilts.insert(
                            marker.id,
                            MarkerTiltOverride {
                                rot_x: marker.rot_x + wave_pitch_deg,
                                rot_z: marker.rot_z + wave_roll_deg,
                            },
                        );
                    }
                }
            }
        }
    }
}

/// Returns the approximate upper water surface elevation (meters) if `(lng, lat)` falls inside
/// any visible Water (Ocean/River/Flood) animation currently previewed in Plot Editor.
/// Used by route & waypoint gizmos so lines over water elevate cleanly above waves with high-contrast styling.
pub fn sample_editor_water_top_y(state: &AppState, lng: f64, lat: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for a in &state.anims {
        if !is_water_anim(a) || state.hidden_entity_ids.contains(&a.id) || a.geom.len() < 3 {
            continue;
        }
        let anim_ref = state
            .anim_edit
            .as_ref()
            .filter(|e| e.id == a.id)
            .unwrap_or(a);
        let cfg = parse_water_anim_config(anim_ref);
        let is_sel = state.selected == SelectedEntity::Anim(a.id);
        if !cfg.always_preview_in_editor && !is_sel {
            continue;
        }
        if !point_in_water_polygon_lnglat(lng, lat, &anim_ref.geom) {
            continue;
        }
        let lvl = if cfg.kind == WaterSimKind::Flood {
            cfg.target_level_m
        } else {
            cfg.start_level_m
        };
        let top_y = cfg.base_altitude_m + lvl.max(0.0) + cfg.wave_height_m * 0.45;
        best = Some(best.map_or(top_y, |cur| cur.max(top_y)));
    }
    best
}

/// Runs right after `playback_system` and `play_rts_movement_system` (and before `sync_markers_system`)
/// so both scripted Route animations and interactive Play Skenario / Tactical RTS unit moves compose
/// seamlessly with Water buoyancy (`Float`), `HalfSubmerged`, and `Sink` + auto-hide.
pub fn water_object_interactions_system(
    time: Res<Time>,
    mut state: ResMut<AppState>,
    mut playback: ResMut<PlaybackState>,
    marker_bounds: Res<MarkerWorldBounds>,
    mut overrides: ResMut<PlaybackOverrides>,
) {
    if !state.is_3d_map_screen() {
        state.water_sink_preview = None;
        return;
    }

    let dt = time.delta_secs().min(0.1) as f64;
    let wall_t = time.elapsed_secs();

    if !playback.is_playback_active() {
        // Live Plot-Editor Sink Preview timer
        if let Some((preview_aid, preview_mid, elapsed_f32)) = state.water_sink_preview {
            if state.selected == SelectedEntity::Anim(preview_aid) {
                let target_anim = state
                    .anim_edit
                    .as_ref()
                    .filter(|a| a.id == preview_aid)
                    .or_else(|| state.anims.iter().find(|a| a.id == preview_aid));
                if let Some(anim) = target_anim
                    && is_water_anim(anim)
                {
                    let cfg = parse_water_anim_config(anim);
                    if let Some(obj) = cfg.find_object(preview_mid) {
                        let next_elapsed = elapsed_f32 + dt as f32;
                        if next_elapsed as f64 > obj.sink_duration_sec + 1.0 {
                            state.water_sink_preview = None;
                        } else {
                            state.water_sink_preview =
                                Some((preview_aid, preview_mid, next_elapsed));
                        }
                    } else {
                        state.water_sink_preview = None;
                    }
                } else {
                    state.water_sink_preview = None;
                }
            } else {
                state.water_sink_preview = None;
            }
        }
        if let SelectedEntity::Anim(sel_aid) = state.selected {
            let is_sel_water = state
                .anim_edit
                .as_ref()
                .filter(|a| a.id == sel_aid)
                .or_else(|| state.anims.iter().find(|a| a.id == sel_aid))
                .is_some_and(is_water_anim);
            if is_sel_water {
                apply_water_object_interactions(
                    &state,
                    &mut playback,
                    None,
                    &marker_bounds,
                    dt,
                    wall_t,
                    &mut overrides,
                );
            }
        }
        return;
    }

    state.water_sink_preview = None;
    let speed_mult = playback.speed_multiplier.max(0.1) as f64;
    let step_dt = dt * speed_mult;
    let is_editor_preview_active =
        !playback.play_test_mode && playback.editor_preview_anim_id.is_some();
    let preview_scope: Option<HashSet<Uuid>> = if is_editor_preview_active {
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

    apply_water_object_interactions(
        &state,
        &mut playback,
        preview_scope.as_ref(),
        &marker_bounds,
        step_dt,
        wall_t,
        &mut overrides,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn environment_fx_visual_system(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<AppState>,
    playback: Res<PlaybackState>,
    overrides: Res<PlaybackOverrides>,
    mut pool: ResMut<EnvironmentFxPool>,
    (volcano_pool, wind_pool): (Res<VolcanoFxPool>, Res<WindFxPool>),
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cam_q: Query<(&TacticalCamera, &GlobalTransform)>,
    mut sun_q: Query<&mut DirectionalLight, With<PrimarySunLight>>,
    mut tf_q: Query<(&mut Transform, &mut Visibility), Or<(With<WaterFxEntity>, With<RainFxEntity>)>>,
    mut gizmos: Gizmos,
) {
    if !state.is_3d_map_screen() {
        for (_, rig) in pool.water_rigs.drain() {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
        for (_, rig) in pool.rain_rigs.drain() {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
        state.environment_status.clear();
        return;
    }

    // Track baseline sunlight whenever skybox preset changes
    if pool.last_skybox != Some(state.active_skybox) {
        pool.last_skybox = Some(state.active_skybox);
        if let Ok(sun) = sun_q.single() {
            pool.base_sun_lux = Some(sun.illuminance);
        }
    } else if pool.base_sun_lux.is_none()
        && let Ok(sun) = sun_q.single()
    {
        pool.base_sun_lux = Some(sun.illuminance);
    }

    let Ok((tcam, cam_gtf)) = cam_q.single() else {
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

    let mut active_water_ids = HashSet::new();
    let mut active_rain_ids = HashSet::new();
    let mut max_overcast = 0.0_f32;
    let mut max_lightning_flash = 0.0_f32;

    let env_anims: Vec<_> = state
        .anims
        .iter()
        .filter(|a| is_water_anim(a) || is_rain_anim(a))
        .cloned()
        .collect();

    for anim in &env_anims {
        let hidden = state.hidden_entity_ids.contains(&anim.id);
        let is_selected = state.selected == SelectedEntity::Anim(anim.id);
        let track = playback.tracks.get(&anim.id);
        let in_scope = preview_scope
            .as_ref()
            .is_none_or(|s| s.contains(&anim.id));

        if is_water_anim(anim) {
            if anim.geom.len() < 3 || hidden {
                continue;
            }
            let cfg = parse_water_anim_config(anim);
            let track_active = in_scope
                && track.is_some_and(|tr| {
                    matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused)
                });
            let track_finished = in_scope
                && track.is_some_and(|tr| tr.status == AnimRunStatus::Finished);

            let (should_show, sim_t, level_m, status_txt) = if playback.play_test_mode {
                if track_active || track_finished {
                    let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                    if tr_t < cfg.delay_sec {
                        (
                            cfg.kind != WaterSimKind::Flood,
                            0.0_f32,
                            cfg.start_level_m as f32,
                            format!("Jeda awal: {:.1} dtk", cfg.delay_sec - tr_t),
                        )
                    } else {
                        let el = tr_t - cfg.delay_sec;
                        let lvl = cfg.water_level_at(el) as f32;
                        let lbl = if cfg.kind == WaterSimKind::Flood {
                            format!("Muka air: {:.2} m  •  {:.1} dtk", lvl, el)
                        } else {
                            format!("{} aktif  •  {:.1} dtk", cfg.kind.label(), el)
                        };
                        (true, el as f32, lvl, lbl)
                    }
                } else if cfg.kind != WaterSimKind::Flood {
                    // Ocean & River remain gently visible in Play Skenario even before Play!
                    (true, wall_t * 0.45, cfg.start_level_m as f32, "Standby".into())
                } else {
                    (false, 0.0, cfg.start_level_m as f32, "Standby (belum naik)".into())
                }
            } else if is_editor_preview && track_active {
                let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                let el = (tr_t - cfg.delay_sec).max(0.0);
                let lvl = cfg.water_level_at(el) as f32;
                (
                    true,
                    el as f32,
                    lvl,
                    format!("Preview  •  Muka air {:.2} m  •  {:.1} dtk", lvl, el),
                )
            } else if cfg.always_preview_in_editor || is_selected {
                let lvl = if cfg.kind == WaterSimKind::Flood {
                    cfg.target_level_m as f32
                } else {
                    cfg.start_level_m as f32
                };
                (
                    true,
                    wall_t,
                    lvl,
                    format!("Preview Editor  •  Muka air {:.2} m", lvl),
                )
            } else {
                (false, 0.0, cfg.start_level_m as f32, "Standby".into())
            };

            state.environment_status.insert(anim.id, status_txt);
            if !should_show {
                continue;
            }
            active_water_ids.insert(anim.id);

            let sig = geom_signature(
                &anim.geom,
                state.geo_anchor.center_lng,
                state.geo_anchor.center_lat,
            );
            let needs_rebuild = pool
                .water_rigs
                .get(&anim.id)
                .is_none_or(|r| r.geom_sig != sig);
            if needs_rebuild {
                if let Some(old) = pool.water_rigs.remove(&anim.id) {
                    old.despawn(&mut commands, &mut meshes, &mut materials);
                }
                let ring_xz: Vec<[f32; 2]> = anim
                    .geom
                    .iter()
                    .map(|p| {
                        let l = state.geo_anchor.lng_lat_alt_to_local(p[0], p[1], 0.0);
                        [l[0], l[2]]
                    })
                    .collect();
                if let Some(topo) = build_subdivided_water_topology(&ring_xz) {
                    let n_inv = 1.0 / (ring_xz.len() as f32);
                    let cx = ring_xz.iter().map(|p| p[0]).sum::<f32>() * n_inv;
                    let cz = ring_xz.iter().map(|p| p[1]).sum::<f32>() * n_inv;

                    let mesh_h = meshes.add(Mesh::new(
                        PrimitiveTopology::TriangleList,
                        RenderAssetUsages::default(),
                    ));
                    let mat_h = materials.add(StandardMaterial {
                        base_color: Color::WHITE,
                        perceptual_roughness: 0.14,
                        metallic: 0.12,
                        reflectance: 0.92,
                        alpha_mode: AlphaMode::Blend,
                        cull_mode: None,
                        ..default()
                    });
                    let entity = commands
                        .spawn((
                            Mesh3d(mesh_h.clone()),
                            MeshMaterial3d(mat_h.clone()),
                            Transform::IDENTITY,
                            Visibility::Visible,
                            WaterFxEntity,
                        ))
                        .id();
                    pool.water_rigs.insert(
                        anim.id,
                        WaterSurfaceRig {
                            entity,
                            mesh: mesh_h,
                            material: mat_h,
                            geom_sig: sig,
                            top_xz: topo.top_xz,
                            top_edge_dist: topo.top_edge_dist,
                            top_indices: topo.top_indices,
                            skirt_xz: topo.skirt_xz,
                            centroid_xz: [cx, cz],
                        },
                    );
                }
            }

            if let Some(rig) = pool.water_rigs.get(&anim.id) {
                // In Plot Editor, gently soften water preview opacity when the user is editing
                // markers or routes so 3D boats/units/routes stay crisp even with continuous preview on.
                let mut render_cfg = cfg.clone();
                let editing_other_in_editor = !playback.play_test_mode
                    && !is_selected
                    && (matches!(
                        state.tool_mode,
                        ToolMode::DrawRoute
                            | ToolMode::PickWaterObject
                            | ToolMode::MoveMarker
                            | ToolMode::RotateMarker
                            | ToolMode::ScaleMarker
                    ) || !matches!(state.selected, SelectedEntity::None));
                if editing_other_in_editor {
                    render_cfg.opacity = (cfg.opacity * 0.74).clamp(0.36, 0.66);
                }

                let updated_mesh = build_animated_water_mesh(rig, &render_cfg, level_m, sim_t);
                if let Some(mut m) = meshes.get_mut(&rig.mesh) {
                    *m = updated_mesh;
                }
                if let Some(mut mat) = materials.get_mut(&rig.material) {
                    mat.perceptual_roughness = match cfg.kind {
                        WaterSimKind::Ocean => 0.12,
                        WaterSimKind::River => 0.16,
                        WaterSimKind::Flood => 0.28,
                    };
                }

                let base_alt = cfg.base_altitude_m as f32;
                let y_line = if cfg.effective_edge_style() == WaterEdgeStyle::NaturalShore {
                    base_alt + 0.18
                } else {
                    base_alt + (level_m + 0.15).max(0.2)
                };

                // Show polygon outline gizmo in Plot Editor when selected
                if !playback.play_test_mode && is_selected && rig.skirt_xz.len() >= 3 {
                    let outline_col = Color::srgb(0.22, 0.88, 0.98);
                    for i in 0..rig.skirt_xz.len() {
                        let a = rig.skirt_xz[i];
                        let b = rig.skirt_xz[(i + 1) % rig.skirt_xz.len()];
                        gizmos.line(
                            Vec3::new(a[0], y_line, a[1]),
                            Vec3::new(b[0], y_line, b[1]),
                            outline_col,
                        );
                    }
                }

                // Always highlight 3D objects placed inside visible Water polygons in Plot Editor
                // so boats, swimmers, victims, and unlisted units stand out sharply above blue water!
                if !playback.play_test_mode && state.show_gizmos {
                    let y_ring = (base_alt
                        + level_m.max(0.0)
                        + (cfg.wave_height_m as f32) * 0.42
                        + 0.35)
                        .max(y_line + 0.18);
                    let air_alt_max = (base_alt + level_m.max(0.0)) as f64 + 3.0;
                    let pulse = 1.0 + 0.08 * (wall_t * 3.8).sin();

                    for m in &state.markers {
                        if is_terrain_marker(m)
                            || state.hidden_entity_ids.contains(&m.id)
                            || !m.is_spawn
                            || m.altitude > air_alt_max
                        {
                            continue;
                        }
                        if !point_in_water_polygon_lnglat(m.lng, m.lat, &anim.geom) {
                            continue;
                        }
                        let is_marker_sel = state.selected == SelectedEntity::Marker(m.id);
                        let tracked = cfg.find_object(m.id);
                        let (ring_col, inner_col) = if is_marker_sel {
                            (
                                Color::srgb(1.0, 0.92, 0.14),
                                Color::srgba(1.0, 0.96, 0.55, 0.88),
                            )
                        } else if let Some(item) = tracked {
                            match item.behavior {
                                WaterObjectBehavior::Float => (
                                    Color::srgb(0.18, 0.98, 0.48),
                                    Color::srgba(0.55, 1.0, 0.72, 0.75),
                                ),
                                WaterObjectBehavior::HalfSubmerged => (
                                    Color::srgb(1.0, 0.66, 0.12),
                                    Color::srgba(1.0, 0.84, 0.45, 0.78),
                                ),
                                WaterObjectBehavior::Sink => (
                                    Color::srgb(1.0, 0.26, 0.38),
                                    Color::srgba(1.0, 0.58, 0.65, 0.80),
                                ),
                            }
                        } else {
                            // Unlisted 3D object inside water: crisp bright white + warm accent ring
                            (
                                Color::srgba(1.0, 1.0, 1.0, 0.92),
                                Color::srgba(1.0, 0.72, 0.20, 0.75),
                            )
                        };

                        let ml = state
                            .geo_anchor
                            .lng_lat_alt_to_local(m.lng, m.lat, y_ring as f64);
                        let center = Vec3::new(ml[0], ml[1], ml[2]);
                        let base_rad = (m.scale_x.abs().max(m.scale_z.abs()) as f32 * 5.2)
                            .clamp(1.8, 11.0);
                        let rad = if is_marker_sel {
                            base_rad * pulse
                        } else {
                            base_rad
                        };
                        let iso = Isometry3d::new(center, Quat::from_rotation_x(FRAC_PI_2));
                        let iso_hi = Isometry3d::new(
                            center + Vec3::Y * 0.10,
                            Quat::from_rotation_x(FRAC_PI_2),
                        );

                        // Outer & slightly lifted ring so it stays crisp from both high & low camera angles
                        gizmos.circle(iso, rad, ring_col);
                        gizmos.circle(iso_hi, rad * 0.82, inner_col);

                        // 4 high-contrast compass ticks around the ring so small boats/people pop immediately
                        let tick_in = rad * 1.02;
                        let tick_out = rad * 1.32;
                        for (dx, dz) in [(1.0_f32, 0.0_f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                            gizmos.line(
                                center + Vec3::new(dx * tick_in, 0.04, dz * tick_in),
                                center + Vec3::new(dx * tick_out, 0.04, dz * tick_out),
                                ring_col,
                            );
                        }
                        if is_marker_sel {
                            gizmos.line(center, center + Vec3::Y * 3.2, ring_col);
                        }
                    }
                }
            }
        } else if is_rain_anim(anim) {
            if hidden {
                continue;
            }
            let cfg = parse_rain_anim_config(anim);
            let track_active = in_scope
                && track.is_some_and(|tr| {
                    matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused)
                });
            let (should_show, sim_t, ramp, status_txt) = if playback.play_test_mode {
                if track_active {
                    let tr_t = track.map(|tr| tr.distance_m).unwrap_or(0.0);
                    if tr_t < cfg.delay_sec {
                        (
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
                            el as f32,
                            r,
                            format!("{} aktif  •  {:.1} dtk", cfg.preset.label(), el),
                        )
                    }
                } else {
                    (false, 0.0, 0.0, "Standby".into())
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
                    el as f32,
                    r,
                    format!("Preview {}  •  {:.1} dtk", cfg.preset.label(), el),
                )
            } else if cfg.always_preview_in_editor {
                (true, wall_t, 1.0, format!("Preview Editor ({})", cfg.preset.label()))
            } else {
                // Draw local zone outline in Plot Editor when selected even if rain preview is off
                if is_selected && cfg.coverage == RainCoverage::LocalArea && cfg.has_playable_setup(anim) {
                    let l = state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.25);
                    let iso = Isometry3d::new(
                        Vec3::new(l[0], 0.25, l[2]),
                        Quat::from_rotation_x(FRAC_PI_2),
                    );
                    gizmos.circle(iso, cfg.radius_m as f32, Color::srgb(0.38, 0.74, 0.98));
                }
                (false, 0.0, 0.0, "Standby".into())
            };

            state.environment_status.insert(anim.id, status_txt);
            if !should_show || !cfg.has_playable_setup(anim) {
                continue;
            }
            active_rain_ids.insert(anim.id);

            let (center_xz, radius_m, ceiling_m, show_cloud) = match cfg.coverage {
                RainCoverage::Global => {
                    let r = (tcam.smooth_distance * 0.72).clamp(38.0, 380.0);
                    let h = (tcam.smooth_distance * 0.62).clamp(32.0, 240.0);
                    (tcam.smooth_target, r, h, false)
                }
                RainCoverage::LocalArea => {
                    let l = state.geo_anchor.lng_lat_alt_to_local(cfg.lng, cfg.lat, 0.0);
                    let r = cfg.radius_m as f32;
                    let h = (r * 0.65).clamp(36.0, 190.0);
                    (Vec2::new(l[0], l[2]), r, h, true)
                }
            };

            // Draw local zone ground ring in Editor when selected
            if !playback.play_test_mode && is_selected && show_cloud {
                let iso = Isometry3d::new(
                    Vec3::new(center_xz.x, 0.25, center_xz.y),
                    Quat::from_rotation_x(FRAC_PI_2),
                );
                gizmos.circle(iso, radius_m, Color::srgb(0.38, 0.74, 0.98));
            }

            if !pool.rain_rigs.contains_key(&anim.id) {
                let cloud_mesh = pool
                    .shared_cloud_mesh
                    .get_or_insert_with(|| meshes.add(Circle::new(1.0)))
                    .clone();
                let streaks_mesh = meshes.add(Mesh::new(
                    PrimitiveTopology::TriangleList,
                    RenderAssetUsages::default(),
                ));
                let streaks_mat = materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    unlit: true,
                    alpha_mode: AlphaMode::Blend,
                    cull_mode: None,
                    ..default()
                });
                let streaks_entity = commands
                    .spawn((
                        Mesh3d(streaks_mesh.clone()),
                        MeshMaterial3d(streaks_mat.clone()),
                        Transform::IDENTITY,
                        Visibility::Visible,
                        RainFxEntity,
                    ))
                    .id();

                let splashes_mesh = meshes.add(Mesh::new(
                    PrimitiveTopology::TriangleList,
                    RenderAssetUsages::default(),
                ));
                let splashes_mat = materials.add(StandardMaterial {
                    base_color: Color::WHITE,
                    unlit: true,
                    alpha_mode: AlphaMode::Blend,
                    cull_mode: None,
                    ..default()
                });
                let splashes_entity = commands
                    .spawn((
                        Mesh3d(splashes_mesh.clone()),
                        MeshMaterial3d(splashes_mat.clone()),
                        Transform::IDENTITY,
                        Visibility::Visible,
                        RainFxEntity,
                    ))
                    .id();

                let cloud_mat = materials.add(StandardMaterial {
                    base_color: Color::srgba(0.18, 0.22, 0.28, 0.42),
                    unlit: true,
                    alpha_mode: AlphaMode::Blend,
                    cull_mode: None,
                    ..default()
                });
                let cloud_entity = commands
                    .spawn((
                        Mesh3d(cloud_mesh),
                        MeshMaterial3d(cloud_mat.clone()),
                        Transform::IDENTITY,
                        Visibility::Hidden,
                        RainFxEntity,
                    ))
                    .id();

                pool.rain_rigs.insert(
                    anim.id,
                    RainVolumeRig {
                        streaks_entity,
                        streaks_mesh,
                        streaks_mat,
                        splashes_entity,
                        splashes_mesh,
                        splashes_mat,
                        cloud_entity,
                        cloud_mat,
                    },
                );
            }

            if let Some(rig) = pool.rain_rigs.get(&anim.id) {
                let s_mesh =
                    build_rain_streaks_mesh(&cfg, center_xz, radius_m, ceiling_m, cam_pos, sim_t, ramp);
                if let Some(mut m) = meshes.get_mut(&rig.streaks_mesh) {
                    *m = s_mesh;
                }
                let sp_mesh = build_rain_splashes_mesh(&cfg, center_xz, radius_m, sim_t, ramp);
                if let Some(mut m) = meshes.get_mut(&rig.splashes_mesh) {
                    *m = sp_mesh;
                }
                if let Ok((mut ctf, mut cvis)) = tf_q.get_mut(rig.cloud_entity) {
                    if show_cloud {
                        *ctf = Transform::from_xyz(center_xz.x, ceiling_m, center_xz.y)
                            .with_rotation(Quat::from_rotation_x(-FRAC_PI_2))
                            .with_scale(Vec3::splat(radius_m * 1.05));
                        *cvis = Visibility::Visible;
                    } else {
                        *cvis = Visibility::Hidden;
                    }
                }
                if let Some(mut cmat) = materials.get_mut(&rig.cloud_mat) {
                    cmat.base_color = Color::srgba(
                        0.15,
                        0.19,
                        0.26,
                        (0.38 * ramp * (0.5 + cfg.overcast_strength as f32 * 0.5)).clamp(0.0, 0.55),
                    );
                }
            }

            max_overcast = max_overcast.max((cfg.overcast_strength as f32) * ramp);
            let (flash, bolt) = eval_lightning_bolt(&cfg, center_xz, radius_m, ceiling_m, sim_t);
            if flash > 0.01 {
                max_lightning_flash = max_lightning_flash.max(flash * ramp);
                if let Some(pts) = bolt {
                    let bolt_col = Color::srgba(0.88, 0.95, 1.0, flash);
                    for w in pts.windows(2) {
                        gizmos.line(w[0], w[1], bolt_col);
                    }
                }
            }
        }
    }

    // Render expanding surface ripple & foam bubble rings around sinking 3D objects
    for rip in &overrides.water_sink_ripples {
        let lp = state
            .geo_anchor
            .lng_lat_alt_to_local(rip.lng, rip.lat, (rip.surface_y + 0.08) as f64);
        let center = Vec3::new(lp[0], lp[1], lp[2]);
        let iso = Isometry3d::new(center, Quat::from_rotation_x(FRAC_PI_2));
        for ring_i in 0..3 {
            let phase = (wall_t * 1.15 + ring_i as f32 * 0.333).fract();
            let rad = rip.radius_m * (0.45 + phase * 1.65);
            let alpha = ((1.0 - phase) * (1.0 - rip.progress * 0.35)).clamp(0.08, 0.92);
            let col = Color::srgba(0.84, 0.96, 1.0, alpha);
            gizmos.circle(iso, rad, col);
        }
        // Subtle foam bubbles swirling around the sinking hull/body
        for b_i in 0..6 {
            let ang = wall_t * 2.2 + (b_i as f32 / 6.0) * TAU;
            let br = rip.radius_m * (0.28 + 0.32 * ((wall_t * 1.7 + b_i as f32).sin() * 0.5 + 0.5));
            let bp = Vec3::new(
                center.x + ang.cos() * br,
                center.y + 0.04,
                center.z + ang.sin() * br,
            );
            let b_iso = Isometry3d::new(bp, Quat::from_rotation_x(FRAC_PI_2));
            gizmos.circle(
                b_iso,
                (rip.radius_m * 0.14).clamp(0.25, 1.1),
                Color::srgba(0.92, 0.98, 1.0, 0.72 * (1.0 - rip.progress * 0.3)),
            );
        }
    }

    // Despawn inactive water/rain rigs
    let stale_water: Vec<Uuid> = pool
        .water_rigs
        .keys()
        .copied()
        .filter(|id| !active_water_ids.contains(id))
        .collect();
    for id in stale_water {
        if let Some(rig) = pool.water_rigs.remove(&id) {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
    }

    let stale_rain: Vec<Uuid> = pool
        .rain_rigs
        .keys()
        .copied()
        .filter(|id| !active_rain_ids.contains(id))
        .collect();
    for id in stale_rain {
        if let Some(rig) = pool.rain_rigs.remove(&id) {
            rig.despawn(&mut commands, &mut meshes, &mut materials);
        }
    }

    // Apply atmospheric overcast/volcanic/storm dimming & lightning flash cleanly onto PrimarySunLight
    if let (Some(base_lux), Ok(mut sun)) = (pool.base_sun_lux, sun_q.single_mut()) {
        let combined_dim = max_overcast.max(volcano_pool.max_dim).max(wind_pool.max_dim);
        let combined_flash = max_lightning_flash
            .max(volcano_pool.max_flash)
            .max(wind_pool.max_flash);
        let dim_mult = (1.0 - combined_dim * 0.56).clamp(0.28, 1.0);
        let flash_boost = combined_flash * base_lux * 1.35;
        let target_lux = base_lux * dim_mult + flash_boost;
        sun.illuminance += (target_lux - sun.illuminance) * (time.delta_secs() * 14.0).clamp(0.0, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    fn make_test_rig(half_size: f32) -> WaterSurfaceRig {
        let ring = [
            [-half_size, -half_size],
            [half_size, -half_size],
            [half_size, half_size],
            [-half_size, half_size],
        ];
        let topo = build_subdivided_water_topology(&ring).expect("valid square water polygon");
        WaterSurfaceRig {
            entity: Entity::PLACEHOLDER,
            mesh: Handle::default(),
            material: Handle::default(),
            geom_sig: 0,
            top_xz: topo.top_xz,
            top_edge_dist: topo.top_edge_dist,
            top_indices: topo.top_indices,
            skirt_xz: topo.skirt_xz,
            centroid_xz: [0.0, 0.0],
        }
    }

    #[test]
    fn natural_shore_feathers_edges_without_skirt_and_respects_altitude() {
        let rig = make_test_rig(25.0);
        let mut cfg = WaterAnimConfig::default_for(WaterSimKind::Ocean);
        cfg.base_altitude_m = 12.0;
        cfg.shore_feather_m = 6.0;
        cfg.wave_height_m = 0.8;
        assert_eq!(cfg.effective_edge_style(), WaterEdgeStyle::NaturalShore);

        let mesh = build_animated_water_mesh(&rig, &cfg, 0.5, 1.25);
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing positions");
        };
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing colors");
        };
        let Some(VertexAttributeValues::Float32x3(normals)) =
            mesh.attribute(Mesh::ATTRIBUTE_NORMAL)
        else {
            panic!("missing normals");
        };

        // NaturalShore never emits side skirt walls
        assert_eq!(positions.len(), rig.top_xz.len());

        let mut boundary_count = 0;
        let mut interior_count = 0;
        let mut tilted_normals = 0;
        for i in 0..rig.top_xz.len() {
            let d = rig.top_edge_dist[i];
            if d < 0.01 {
                boundary_count += 1;
                assert!(
                    (positions[i][1] - 12.03).abs() < 1e-3,
                    "boundary vertex should sit flush at base_alt + 0.03, got {}",
                    positions[i][1]
                );
                assert!(
                    colors[i][3] <= 1e-4,
                    "boundary vertex should feather to alpha 0, got {}",
                    colors[i][3]
                );
            } else if d >= 6.0 {
                interior_count += 1;
                assert!(
                    colors[i][3] > 0.5,
                    "interior vertex should retain full water opacity, got {}",
                    colors[i][3]
                );
                if normals[i][0].abs() > 1e-3 || normals[i][2].abs() > 1e-3 {
                    tilted_normals += 1;
                }
            }
        }
        assert!(boundary_count >= 4);
        assert!(interior_count >= 1);
        assert!(tilted_normals >= 1, "wave normals should remain lively");
    }

    #[test]
    fn raised_pool_emits_skirt_and_elevates_from_base_altitude() {
        let rig = make_test_rig(15.0);
        let mut cfg = WaterAnimConfig::default_for(WaterSimKind::Flood);
        cfg.base_altitude_m = 5.0;
        assert_eq!(cfg.effective_edge_style(), WaterEdgeStyle::RaisedPool);

        let mesh = build_animated_water_mesh(&rig, &cfg, 2.0, 0.5);
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("missing positions");
        };
        let Some(VertexAttributeValues::Float32x4(colors)) = mesh.attribute(Mesh::ATTRIBUTE_COLOR)
        else {
            panic!("missing colors");
        };

        // RaisedPool emits top surface + 4 vertices per skirt edge
        assert_eq!(positions.len(), rig.top_xz.len() + rig.skirt_xz.len() * 4);
        // Boundary top vertices stay solid (opaque/translucent, not faded to 0)
        for i in 0..rig.top_xz.len() {
            if rig.top_edge_dist[i] < 0.01 {
                assert!(colors[i][3] >= 0.2);
                assert!(positions[i][1] > 6.5);
            }
        }
    }

    fn make_water_anim(
        anchor: &GeoAnchor,
        local_ring: &[[f32; 2]],
        cfg: &WaterAnimConfig,
    ) -> Anim {
        let now = chrono::Utc::now();
        let geom = local_ring
            .iter()
            .map(|&[x, z]| {
                let (lng, lat, _) = anchor.local_to_lng_lat_alt([x, 0.0, z]);
                [lng, lat, 0.0]
            })
            .collect();
        let mut anim = Anim {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            marker_id: None,
            name: "Laut Test".into(),
            anim_type: twg_shared::environment_anim::ANIM_TYPE_WATER_SIM.into(),
            sort_order: 0,
            speed: 1.0,
            duration_sec: 30.0,
            replay: false,
            autoplay: false,
            geom,
            data: serde_json::json!({}),
            allowed_user_ids: Vec::new(),
            created_by: None,
            created_at: now,
            updated_at: now,
        };
        twg_shared::environment_anim::write_water_anim_config(&mut anim, cfg);
        anim
    }

    fn make_test_marker(anchor: &GeoAnchor, x: f32, z: f32, name: &str) -> twg_shared::models::Marker {
        let now = chrono::Utc::now();
        let (lng, lat, _) = anchor.local_to_lng_lat_alt([x, 0.0, z]);
        twg_shared::models::Marker {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            unit_id: "unit_test".into(),
            quantity: 1,
            category: "marine".into(),
            name: name.into(),
            description: None,
            model_path: "models/boat.glb".into(),
            lng,
            lat,
            altitude: 0.0,
            rot_x: 0.0,
            rot_y: 0.0,
            rot_z: 0.0,
            scale_x: 0.1,
            scale_y: 0.1,
            scale_z: 0.1,
            is_spawn: true,
            metadata: serde_json::json!({}),
            allowed_user_ids: Vec::new(),
            created_by: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn unlisted_route_stops_at_water_shoreline_while_listed_and_airborne_pass() {
        let anchor = GeoAnchor::new(115.2, -8.65);
        let listed_id = Uuid::new_v4();
        let unlisted_id = Uuid::new_v4();

        let mut cfg = WaterAnimConfig::default_for(WaterSimKind::Ocean);
        cfg.water_objects.push(twg_shared::environment_anim::WaterTrackedObject::new(
            listed_id,
            WaterObjectBehavior::Float,
        ));
        let water_anim = make_water_anim(
            &anchor,
            &[[20.0, -30.0], [80.0, -30.0], [80.0, 30.0], [20.0, 30.0]],
            &cfg,
        );
        let anims = vec![water_anim];
        let hidden = HashSet::new();

        // Surface route going from x=0 (land) to x=60 (inside ocean)
        let (lng0, lat0, _) = anchor.local_to_lng_lat_alt([0.0, 0.0, 0.0]);
        let (lng1, lat1, _) = anchor.local_to_lng_lat_alt([60.0, 0.0, 0.0]);
        let surface_route = vec![[lng0, lat0, 0.0], [lng1, lat1, 0.0]];

        let (clamped_unlisted, blocked_unlisted) = clamp_route_distance_for_water(
            &surface_route,
            50.0,
            unlisted_id,
            &anims,
            &hidden,
            &anchor,
        );
        assert!(blocked_unlisted, "unlisted surface object must stop at shoreline");
        assert!(
            clamped_unlisted > 18.0 && clamped_unlisted < 20.5,
            "expected stop near shoreline x=20m, got {clamped_unlisted}"
        );

        let (clamped_listed, blocked_listed) = clamp_route_distance_for_water(
            &surface_route,
            50.0,
            listed_id,
            &anims,
            &hidden,
            &anchor,
        );
        assert!(!blocked_listed, "listed water object must enter freely");
        assert!((clamped_listed - 50.0).abs() < 1e-4);

        // Airborne route at altitude 40m flying over sea must NOT be blocked
        let airborne_route = vec![[lng0, lat0, 40.0], [lng1, lat1, 40.0]];
        let (clamped_air, blocked_air) = clamp_route_distance_for_water(
            &airborne_route,
            50.0,
            unlisted_id,
            &anims,
            &hidden,
            &anchor,
        );
        assert!(!blocked_air, "airborne object must fly freely over water");
        assert!((clamped_air - 50.0).abs() < 1e-4);
    }

    #[test]
    fn water_float_half_submerged_and_sink_auto_hide_work() {
        let mut state = AppState::new(std::path::PathBuf::new());
        state.geo_anchor = GeoAnchor::new(115.2, -8.65);

        let floater = make_test_marker(&state.geo_anchor, 0.0, 0.0, "Korban Apung");
        let half_sub = make_test_marker(&state.geo_anchor, 5.0, 0.0, "Orang Setengah");
        let sinker = make_test_marker(&state.geo_anchor, -5.0, 0.0, "Kapal Tenggelam");

        let mut cfg = WaterAnimConfig::default_for(WaterSimKind::Ocean);
        let mut float_item = twg_shared::environment_anim::WaterTrackedObject::new(
            floater.id,
            WaterObjectBehavior::Float,
        );
        float_item.float_pose = twg_shared::environment_anim::WaterFloatPose::Supine;

        let mut half_item = twg_shared::environment_anim::WaterTrackedObject::new(
            half_sub.id,
            WaterObjectBehavior::HalfSubmerged,
        );
        half_item.submerge_ratio = 0.5;

        let mut sink_item = twg_shared::environment_anim::WaterTrackedObject::new(
            sinker.id,
            WaterObjectBehavior::Sink,
        );
        sink_item.sink_duration_sec = 4.0;
        sink_item.sink_trigger = WaterSinkTrigger::Manual;

        cfg.water_objects = vec![float_item, half_item, sink_item];

        let water_anim = make_water_anim(
            &state.geo_anchor,
            &[[-40.0, -40.0], [40.0, -40.0], [40.0, 40.0], [-40.0, 40.0]],
            &cfg,
        );
        let water_id = water_anim.id;
        state.anims.push(water_anim);
        state.markers.push(floater.clone());
        state.markers.push(half_sub.clone());
        state.markers.push(sinker.clone());

        let mut bounds = MarkerWorldBounds::default();
        for mid in [floater.id, half_sub.id, sinker.id] {
            bounds.bounds.insert(
                mid,
                crate::scene::markers::MarkerBoundsInfo {
                    world_min: Vec3::new(-1.0, 0.0, -1.0),
                    world_max: Vec3::new(1.0, 4.0, 1.0),
                    footprint_center: Vec3::ZERO,
                    footprint_radius: 1.5,
                },
            );
        }

        let mut playback = PlaybackState::default();
        playback.enter_play_mode();
        playback.play_anim(water_id);
        playback.trigger_water_sink(water_id, sinker.id);

        // Step 1: mid-sink at dt = 2.0s (50%)
        let mut overrides = PlaybackOverrides::default();
        apply_water_object_interactions(
            &state,
            &mut playback,
            None,
            &bounds,
            2.0,
            2.0,
            &mut overrides,
        );

        let f_tilt = overrides.marker_tilts.get(&floater.id).expect("floater tilt");
        assert!(
            f_tilt.rot_x < -60.0,
            "supine floater should lie back (~-86 deg), got {}",
            f_tilt.rot_x
        );

        let h_pose = overrides.markers.get(&half_sub.id).expect("half_sub pose");
        assert!(
            h_pose.altitude < -1.5 && h_pose.altitude > -2.5,
            "half-submerged 4m object should sit ~2m below surface, got {}",
            h_pose.altitude
        );

        let s_pose = overrides.markers.get(&sinker.id).expect("sinking pose");
        assert!(
            s_pose.altitude < -1.0,
            "sinking object should descend below surface, got {}",
            s_pose.altitude
        );
        assert_eq!(overrides.water_sink_ripples.len(), 1);
        assert!(overrides.visibility.get(&sinker.id).is_none());

        // Step 2: finish sinking at +2.5s (total 4.5s >= 4.0s) -> auto-hide!
        overrides.markers.clear();
        overrides.marker_tilts.clear();
        overrides.visibility.clear();
        overrides.water_sink_ripples.clear();
        apply_water_object_interactions(
            &state,
            &mut playback,
            None,
            &bounds,
            2.5,
            4.5,
            &mut overrides,
        );

        let vis = overrides
            .visibility
            .get(&sinker.id)
            .expect("sunk object must emit visibility override");
        assert!(!vis.visible, "fully sunk object must auto-hide");
        assert_eq!(
            playback.water_sink_runs.get(&(water_id, sinker.id)).map(|r| r.state),
            Some(WaterSinkRunState::Sunk)
        );
    }

    #[test]
    fn water_half_submerged_custom_clip_and_idle_fallback_work() {
        let mut state = AppState::new(std::path::PathBuf::new());
        state.geo_anchor = GeoAnchor::new(115.20, -8.65);

        let swimmer = make_test_marker(&state.geo_anchor, 0.0, 0.0, "Berenang");
        let idle_wader = make_test_marker(&state.geo_anchor, 5.0, 0.0, "Diam di Air");
        let on_land = make_test_marker(&state.geo_anchor, 80.0, 0.0, "Di Darat");

        let mut swimmer_obj = twg_shared::environment_anim::WaterTrackedObject::new(
            swimmer.id,
            WaterObjectBehavior::HalfSubmerged,
        );
        swimmer_obj.half_submerged_anim_slug = "berenang".into();
        swimmer_obj.half_submerged_anim_speed = 1.35;

        let idle_obj = twg_shared::environment_anim::WaterTrackedObject::new(
            idle_wader.id,
            WaterObjectBehavior::HalfSubmerged,
        );

        let mut land_obj = twg_shared::environment_anim::WaterTrackedObject::new(
            on_land.id,
            WaterObjectBehavior::HalfSubmerged,
        );
        land_obj.half_submerged_anim_slug = "berenang".into();

        let mut wcfg = WaterAnimConfig::default_for(WaterSimKind::Ocean);
        wcfg.start_level_m = 0.0;
        wcfg.wave_height_m = 0.25;
        wcfg.water_objects = vec![swimmer_obj, idle_obj, land_obj];

        let water_anim = make_water_anim(
            &state.geo_anchor,
            &[[-40.0, -40.0], [40.0, -40.0], [40.0, 40.0], [-40.0, 40.0]],
            &wcfg,
        );
        let water_id = water_anim.id;
        state.anims.push(water_anim);
        state.markers.extend([swimmer.clone(), idle_wader.clone(), on_land.clone()]);

        let bounds = MarkerWorldBounds::default();
        let mut playback = PlaybackState::default();
        playback.enter_play_mode();
        playback.play_anim(water_id);

        let mut overrides = PlaybackOverrides::default();
        apply_water_object_interactions(
            &state,
            &mut playback,
            None,
            &bounds,
            1.0,
            1.0,
            &mut overrides,
        );

        let clip = overrides
            .water_clip_overrides
            .get(&swimmer.id)
            .expect("HalfSubmerged object with custom clip inside water must emit clip override");
        assert_eq!(clip.action_slug, "berenang");
        assert!((clip.speed - 1.35).abs() < 1e-6);
        assert!(!clip.paused);

        assert!(
            overrides.water_clip_overrides.get(&idle_wader.id).is_none(),
            "HalfSubmerged object with empty clip must fall back to Default Idle"
        );
        assert!(
            overrides.water_clip_overrides.get(&on_land.id).is_none(),
            "HalfSubmerged object outside water polygon must not emit water clip override"
        );
    }
}
