use std::{
    collections::{HashMap, HashSet},
    f32::consts::{FRAC_PI_2, PI, TAU},
};

use bevy::{
    asset::RenderAssetUsages,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use twg_shared::{
    environment_anim::{
        LandslideAffectedObject, LandslideAnimConfig, LandslideBurialMode, LandslideEndBehavior,
        LandslideEval, LandslideFallPose, LandslideObjectBehavior, LandslidePhase,
        is_landslide_anim, parse_landslide_anim_config,
    },
    geo::{GeoAnchor, haversine_distance_m},
    group_anim::collect_group_descendant_ids,
    models::{Anim, Marker},
    route_formation::RouteMoveAnimConfig,
    rts_nav::ObstacleShape,
};
use uuid::Uuid;

use crate::{
    map::camera::TacticalCamera,
    scene::{
        markers::MarkerWorldBounds,
        playback::{
            MarkerPlaybackPose, MarkerTiltOverride, MarkerVisibilityOverride, PlaybackOverrides,
        },
        terrain::{TerrainHeightCache, is_terrain_marker},
    },
    state::{AnimRunStatus, AppState, PlaybackState, SelectedEntity},
};

#[derive(Component)]
pub struct LandslideFxEntity;

#[derive(Debug, Clone)]
pub struct LandslideHudAlert {
    pub name: String,
    pub preset_label: String,
    pub phase_label: String,
    pub drop_height_m: f32,
    pub mound_thickness_m: f64,
    pub affected_count: usize,
    pub intensity: f32,
}

struct LandslideRig {
    mass_entity: Entity,
    mass_mesh: Handle<Mesh>,
    mass_mat: Handle<StandardMaterial>,
    boulders_entity: Entity,
    boulders_mesh: Handle<Mesh>,
    boulders_mat: Handle<StandardMaterial>,
    dust_entity: Entity,
    dust_mesh: Handle<Mesh>,
    dust_mat: Handle<StandardMaterial>,
    corridor_entity: Entity,
    corridor_mesh: Handle<Mesh>,
    corridor_mat: Handle<StandardMaterial>,
}

impl LandslideRig {
    fn despawn(
        self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        commands.entity(self.mass_entity).despawn();
        commands.entity(self.boulders_entity).despawn();
        commands.entity(self.dust_entity).despawn();
        commands.entity(self.corridor_entity).despawn();
        meshes.remove(self.mass_mesh.id());
        meshes.remove(self.boulders_mesh.id());
        meshes.remove(self.dust_mesh.id());
        meshes.remove(self.corridor_mesh.id());
        materials.remove(self.mass_mat.id());
        materials.remove(self.boulders_mat.id());
        materials.remove(self.dust_mat.id());
        materials.remove(self.corridor_mat.id());
    }
}

const HUD_FINISH_LINGER_SEC: f32 = 4.0;

#[derive(Resource, Default)]
pub struct LandslideFxPool {
    rigs: HashMap<Uuid, LandslideRig>,
    pub shake_offset_local: Vec3,
    pub shake_roll_rad: f32,
    pub active_hud_alerts: Vec<LandslideHudAlert>,
    finished_hud_elapsed: HashMap<Uuid, f32>,
}

#[derive(Debug, Clone, Copy)]
pub struct LandslideCorridor {
    pub start_xz: Vec2,
    pub dir: Vec2,
    pub right: Vec2,
    pub length_m: f32,
    pub half_width_m: f32,
    pub start_y: f32,
    pub end_y: f32,
    pub drop_height_m: f32,
    pub slope_deg: f32,
}

impl LandslideCorridor {
    pub fn from_anim(
        anchor: &GeoAnchor,
        anim: &Anim,
        cfg: &LandslideAnimConfig,
        terrain_cache: &TerrainHeightCache,
    ) -> Option<Self> {
        if anim.geom.len() < 2 {
            return None;
        }
        let a = anim.geom[0];
        let b = anim.geom[1];
        let la = anchor.lng_lat_alt_to_local(a[0], a[1], a[2]);
        let lb = anchor.lng_lat_alt_to_local(b[0], b[1], b[2]);
        let start_xz = Vec2::new(la[0], la[2]);
        let end_xz = Vec2::new(lb[0], lb[2]);
        let delta = end_xz - start_xz;
        let length_m = delta.length().max(4.0);
        let dir = delta / length_m;
        let right = Vec2::new(-dir.y, dir.x);
        let half_width_m = (cfg.width_m as f32 * 0.5).max(2.5);

        let start_y = terrain_cache
            .sample_height_at_world_xz(start_xz.x, start_xz.y)
            .unwrap_or(a[2] as f32)
            .max(0.0);
        let end_y = terrain_cache
            .sample_height_at_world_xz(end_xz.x, end_xz.y)
            .unwrap_or(b[2] as f32)
            .max(0.0);
        let drop_height_m = (start_y - end_y).max(0.0);
        let slope_deg = (drop_height_m / length_m).atan().to_degrees();

        Some(Self {
            start_xz,
            dir,
            right,
            length_m,
            half_width_m,
            start_y,
            end_y,
            drop_height_m,
            slope_deg,
        })
    }

    #[inline]
    pub fn point_at(&self, u: f32, v_norm: f32) -> Vec2 {
        self.start_xz
            + self.dir * (u * self.length_m)
            + self.right * (v_norm * self.half_width_m)
    }

    #[inline]
    pub fn project_xz(&self, p: Vec2) -> (f32, f32) {
        let rel = p - self.start_xz;
        let u = rel.dot(self.dir) / self.length_m;
        let v = rel.dot(self.right) / self.half_width_m;
        (u, v)
    }

    #[inline]
    pub fn sample_ground_y(&self, terrain_cache: &TerrainHeightCache, xz: Vec2) -> f32 {
        if let Some(th) = terrain_cache.sample_height_at_world_xz(xz.x, xz.y) {
            return th.max(0.0);
        }
        let (u, _) = self.project_xz(xz);
        (self.start_y + (self.end_y - self.start_y) * u.clamp(0.0, 1.0)).max(0.0)
    }

    /// Evaluates deposit mound + slide sheet thickness (meters above terrain) at `(u, v_norm)`.
    pub fn eval_mass_thickness(
        &self,
        u: f32,
        v_norm: f32,
        cfg: &LandslideAnimConfig,
        eval: &LandslideEval,
    ) -> f32 {
        if eval.phase == LandslidePhase::Standby || eval.slide_front_u <= 1e-4 {
            return 0.0;
        }
        // Slight fan widening toward the deposit toe
        let fan_scale = 1.0 + 0.24 * smoothstep((u - 0.55) / 0.45);
        let v_eff = (v_norm / fan_scale).abs();
        if v_eff >= 1.0 {
            return 0.0;
        }
        let lateral = (1.0 - v_eff * v_eff).max(0.0).powf(0.65);

        let mound_max = cfg.mound_thickness_m as f32;
        let t = eval.cycle_t;

        // 1. Advancing debris sheet from scarp (u=0.04) to front (slide_front_u)
        let mut sheet = 0.0_f32;
        if u <= eval.slide_front_u + 0.05 {
            let lead = 1.0 - smoothstep((u - eval.slide_front_u) / 0.05);
            let tail = smoothstep((u - 0.04) / 0.16);
            // Active moving front bulge fades out into settled rubble trail once deposited
            let moving_factor = match eval.phase {
                LandslidePhase::MainSlide => 1.0,
                LandslidePhase::Deposition => 0.55,
                LandslidePhase::Settled => 0.28,
                _ => 0.35,
            };
            let front_bulge = (1.0 - ((u - eval.slide_front_u).abs() / 0.14).min(1.0)).powf(1.5);
            let ripple =
                0.78 + 0.22 * ((u * 24.0 - t * 3.8).sin() * (v_norm * 9.0 + u * 6.0).cos());
            sheet = mound_max
                * (0.20 + 0.32 * front_bulge)
                * moving_factor
                * lead
                * tail
                * lateral
                * ripple;
        }

        // 2. Permanent alluvial deposit mound accumulating at the toe (u in 0.62..1.05)
        let mut mound = 0.0_f32;
        if eval.mound_build > 1e-4 && u >= 0.56 {
            let mound_profile =
                (1.0 - ((u - 0.86) / 0.26).abs().min(1.0)).powf(1.35);
            let lumpy = 0.85
                + 0.15 * ((u * 32.0 + v_norm * 14.0).sin() * (v_norm * 18.0 - u * 11.0).cos());
            mound = mound_max * eval.mound_build * mound_profile * lateral * lumpy;
        }

        sheet.max(mound)
    }

    /// World-space XZ polygon covering the settled toe deposit mound (for Route/RTS road blocking).
    pub fn mound_footprint_polygon(&self) -> Vec<[f64; 2]> {
        let u0 = 0.64_f32;
        let u1 = 1.06_f32;
        let hw = 1.12_f32;
        let pts = [
            self.point_at(u0, -hw * 0.85),
            self.point_at(u0, hw * 0.85),
            self.point_at((u0 + u1) * 0.5, hw * 1.15),
            self.point_at(u1, hw * 0.78),
            self.point_at(u1, -hw * 0.78),
            self.point_at((u0 + u1) * 0.5, -hw * 1.15),
        ];
        pts.into_iter().map(|p| [p.x as f64, p.y as f64]).collect()
    }
}

#[inline]
fn smoothstep(x: f32) -> f32 {
    let u = x.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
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

/// Suggests `BuriedInPlace` if `marker` sits near the slope toe (`u > 0.72`), otherwise `TumbleDown`.
pub fn default_landslide_behavior_for_marker(
    state: &AppState,
    anim: &Anim,
    marker: &Marker,
    terrain_cache: &TerrainHeightCache,
) -> LandslideObjectBehavior {
    let cfg = parse_landslide_anim_config(anim);
    if let Some(c) = LandslideCorridor::from_anim(&state.geo_anchor, anim, &cfg, terrain_cache) {
        let ml = state
            .geo_anchor
            .lng_lat_alt_to_local(marker.lng, marker.lat, marker.altitude);
        let (u, _) = c.project_xz(Vec2::new(ml[0], ml[2]));
        if u > 0.72 {
            return LandslideObjectBehavior::BuriedInPlace;
        }
    }
    LandslideObjectBehavior::TumbleDown
}

/// Evaluates the active `LandslideEval` for a Landslide animation during Play Skenario.
fn eval_active_landslide_in_play(
    anim: &Anim,
    cfg: &LandslideAnimConfig,
    playback: &PlaybackState,
) -> Option<LandslideEval> {
    let tr = playback.tracks.get(&anim.id)?;
    let active = match tr.status {
        AnimRunStatus::Playing | AnimRunStatus::Paused => true,
        AnimRunStatus::Finished => cfg.end_behavior == LandslideEndBehavior::SettledMound,
        AnimRunStatus::Stopped => false,
    };
    if !active {
        return None;
    }
    let path_len = LandslideAnimConfig::path_length_m(anim);
    let el = tr.distance_m - cfg.delay_sec;
    if el <= 0.0 {
        return None;
    }
    Some(cfg.evaluate_at(el, path_len))
}

/// Builds obstacle polygons for all settled/depositing Landslide mounds that block surface RTS units.
pub fn build_landslide_mound_obstacles_for_unit(
    state: &AppState,
    playback: &PlaybackState,
    terrain_cache: &TerrainHeightCache,
    marker_id: Uuid,
    unit_alt: f64,
) -> Vec<ObstacleShape> {
    let mut obs = Vec::new();
    for anim in &state.anims {
        if !is_landslide_anim(anim)
            || state.hidden_entity_ids.contains(&anim.id)
            || anim.geom.len() < 2
        {
            continue;
        }
        let cfg = parse_landslide_anim_config(anim);
        if !cfg.block_roads_when_settled || cfg.find_object(marker_id).is_some() {
            continue;
        }
        let Some(eval) = eval_active_landslide_in_play(anim, &cfg, playback) else {
            continue;
        };
        if eval.mound_build < 0.35 {
            continue;
        }
        let Some(corridor) =
            LandslideCorridor::from_anim(&state.geo_anchor, anim, &cfg, terrain_cache)
        else {
            continue;
        };
        let air_threshold = corridor.end_y as f64 + cfg.mound_thickness_m + 2.5;
        if unit_alt > air_threshold {
            continue;
        }
        obs.push(ObstacleShape::Polygon {
            verts: corridor.mound_footprint_polygon(),
        });
    }
    obs
}

#[inline]
fn seg_intersect_t(a0: [f64; 2], a1: [f64; 2], b0: [f64; 2], b1: [f64; 2]) -> Option<f64> {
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

/// Clamps a surface Route animation's traveled distance so vehicles stop cleanly in front of
/// settled landslide mounds blocking a road. Airborne routes pass freely above the mound.
pub fn clamp_route_distance_for_landslide(
    geom: &[[f64; 3]],
    dist_m: f64,
    marker_id: Uuid,
    state: &AppState,
    playback: &PlaybackState,
    terrain_cache: &TerrainHeightCache,
) -> (f64, bool) {
    if geom.len() < 2 || dist_m <= 0.0 || !playback.play_test_mode {
        return (dist_m.max(0.0), false);
    }

    let mut earliest_entry: Option<f64> = None;
    for anim in &state.anims {
        if !is_landslide_anim(anim)
            || state.hidden_entity_ids.contains(&anim.id)
            || anim.geom.len() < 2
        {
            continue;
        }
        let cfg = parse_landslide_anim_config(anim);
        if !cfg.block_roads_when_settled || cfg.find_object(marker_id).is_some() {
            continue;
        }
        let Some(eval) = eval_active_landslide_in_play(anim, &cfg, playback) else {
            continue;
        };
        if eval.mound_build < 0.35 {
            continue;
        }
        let Some(corridor) =
            LandslideCorridor::from_anim(&state.geo_anchor, anim, &cfg, terrain_cache)
        else {
            continue;
        };
        let air_threshold = corridor.end_y as f64 + cfg.mound_thickness_m + 2.5;
        let poly = corridor.mound_footprint_polygon();
        let pn = poly.len();

        let mut acc_dist = 0.0_f64;
        for w in geom.windows(2) {
            let seg_len = haversine_distance_m(w[0][0], w[0][1], w[1][0], w[1][1]).max(0.01);
            if acc_dist > dist_m + 0.5 {
                break;
            }
            if w[0][2].min(w[1][2]) > air_threshold {
                acc_dist += seg_len;
                continue;
            }
            let l0 = state.geo_anchor.lng_lat_alt_to_local(w[0][0], w[0][1], 0.0);
            let l1 = state.geo_anchor.lng_lat_alt_to_local(w[1][0], w[1][1], 0.0);
            let a0 = [l0[0] as f64, l0[2] as f64];
            let a1 = [l1[0] as f64, l1[2] as f64];
            let mut min_t: Option<f64> = None;
            for i in 0..pn {
                if let Some(t) = seg_intersect_t(a0, a1, poly[i], poly[(i + 1) % pn]) {
                    let alt_at_hit = w[0][2] + (w[1][2] - w[0][2]) * t;
                    if alt_at_hit <= air_threshold {
                        min_t = Some(min_t.map_or(t, |cur| cur.min(t)));
                    }
                }
            }
            if let Some(t) = min_t {
                let hit_d = acc_dist + seg_len * t;
                earliest_entry = Some(earliest_entry.map_or(hit_d, |cur| cur.min(hit_d)));
                break;
            }
            acc_dist += seg_len;
        }
    }

    if let Some(entry_d) = earliest_entry {
        let stop_d = (entry_d - 0.6).max(0.0);
        if dist_m + 1e-4 >= stop_d {
            return (stop_d, true);
        }
    }
    (dist_m, false)
}

/// Builds the 3D terrain-hugging debris sheet, upper cliff scarp, and toe deposit mound mesh.
pub fn build_landslide_mass_mesh(
    corridor: &LandslideCorridor,
    cfg: &LandslideAnimConfig,
    eval: &LandslideEval,
    terrain_cache: &TerrainHeightCache,
) -> Mesh {
    if eval.phase == LandslidePhase::Standby || eval.scarp_open <= 1e-3 {
        return empty_mesh();
    }

    let soil_rgb = parse_hex_rgb(&cfg.soil_color_hex, [0.42, 0.29, 0.16]);
    let rock_rgb = parse_hex_rgb(&cfg.rock_color_hex, [0.34, 0.32, 0.30]);
    let scarp_rgb = [
        soil_rgb[0] * 0.52,
        soil_rgb[1] * 0.48,
        soil_rgb[2] * 0.44,
    ];

    let rows = 30usize;
    let cols = 12usize;
    let v_count = (rows + 1) * (cols + 1);
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(v_count);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(v_count);
    let mut u_grid: Vec<f32> = Vec::with_capacity(v_count);
    let mut v_grid: Vec<f32> = Vec::with_capacity(v_count);

    for r in 0..=rows {
        let u = (r as f32 / rows as f32) * 1.06;
        let fan_scale = 1.0 + 0.24 * smoothstep((u - 0.55) / 0.45);
        for c in 0..=cols {
            let v_raw = (c as f32 / cols as f32) * 2.0 - 1.0;
            let v_world = v_raw * fan_scale;
            let xz = corridor.point_at(u, v_world);
            let gy = corridor.sample_ground_y(terrain_cache, xz);
            let thick = corridor.eval_mass_thickness(u, v_world, cfg, eval);

            // Upper cliff scarp patch shows dark exposed soil right from Precursor phase
            let scarp_mask = if u < 0.24 {
                (1.0 - smoothstep((u - 0.16) / 0.08))
                    * (1.0 - v_raw * v_raw).max(0.0).powf(0.5)
                    * eval.scarp_open
            } else {
                0.0
            };

            let y = if thick > 0.02 {
                gy + thick + 0.06
            } else if scarp_mask > 0.05 {
                gy + 0.12
            } else {
                gy - 0.08
            };
            positions.push([xz.x, y, xz.y]);
            u_grid.push(u);
            v_grid.push(v_raw);

            let edge_alpha = (1.0 - v_raw.abs().powf(3.2)).clamp(0.0, 1.0);
            let visible_alpha = if thick > 0.03 {
                (0.75 + 0.24 * (thick / (cfg.mound_thickness_m as f32).max(1.0)).clamp(0.0, 1.0))
                    * edge_alpha
            } else if scarp_mask > 0.05 {
                0.86 * scarp_mask * edge_alpha
            } else {
                0.0
            };

            // Organic mottled earth + rock + dark scarp color
            let n_seed = ((r as u32) * 73 + (c as u32) * 197) ^ 0x55aa;
            let mottling = hash_u32(n_seed);
            let base = if scarp_mask > 0.2 && thick < 0.45 {
                scarp_rgb
            } else {
                let rk = (mottling * 0.42).clamp(0.0, 0.45);
                [
                    soil_rgb[0] * (1.0 - rk) + rock_rgb[0] * rk,
                    soil_rgb[1] * (1.0 - rk) + rock_rgb[1] * rk,
                    soil_rgb[2] * (1.0 - rk) + rock_rgb[2] * rk,
                ]
            };
            let height_shade = 0.78 + 0.28 * (thick / (cfg.mound_thickness_m as f32).max(1.0)).clamp(0.0, 1.0);
            colors.push([
                (base[0] * height_shade).clamp(0.0, 1.0),
                (base[1] * height_shade).clamp(0.0, 1.0),
                (base[2] * height_shade).clamp(0.0, 1.0),
                visible_alpha.clamp(0.0, 0.99),
            ]);
        }
    }

    // Compute smooth finite-difference vertex normals
    let stride = cols + 1;
    let mut normals = vec![[0.0_f32, 1.0, 0.0]; v_count];
    for r in 0..=rows {
        for c in 0..=cols {
            let idx = r * stride + c;
            let r_prev = r.saturating_sub(1);
            let r_next = (r + 1).min(rows);
            let c_prev = c.saturating_sub(1);
            let c_next = (c + 1).min(cols);
            let p_u0 = Vec3::from_array(positions[r_prev * stride + c]);
            let p_u1 = Vec3::from_array(positions[r_next * stride + c]);
            let p_v0 = Vec3::from_array(positions[r * stride + c_prev]);
            let p_v1 = Vec3::from_array(positions[r * stride + c_next]);
            let du = p_u1 - p_u0;
            let dv = p_v1 - p_v0;
            let mut n = dv.cross(du).normalize_or_zero();
            if n.y < 0.0 {
                n = -n;
            }
            if n.length_squared() < 1e-4 {
                n = Vec3::Y;
            }
            normals[idx] = n.to_array();
        }
    }

    let mut indices = Vec::with_capacity(rows * cols * 6);
    for r in 0..rows {
        for c in 0..cols {
            let i00 = (r * stride + c) as u32;
            let i10 = ((r + 1) * stride + c) as u32;
            let i11 = ((r + 1) * stride + c + 1) as u32;
            let i01 = (r * stride + c + 1) as u32;
            if colors[i00 as usize][3] <= 0.01
                && colors[i10 as usize][3] <= 0.01
                && colors[i11 as usize][3] <= 0.01
                && colors[i01 as usize][3] <= 0.01
            {
                continue;
            }
            let pa = Vec3::from_array(positions[i00 as usize]);
            let pb = Vec3::from_array(positions[i10 as usize]);
            let pc = Vec3::from_array(positions[i11 as usize]);
            if (pb - pa).cross(pc - pa).y >= 0.0 {
                indices.extend_from_slice(&[i00, i10, i11, i00, i11, i01]);
            } else {
                indices.extend_from_slice(&[i00, i11, i10, i00, i01, i11]);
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

/// Emits one faceted 3D boulder/clod octahedron centered at `center` with arbitrary spin & non-uniform radii.
#[allow(clippy::too_many_arguments)]
fn push_boulder_octahedron(
    positions: &mut Vec<[f32; 3]>,
    normals: &mut Vec<[f32; 3]>,
    colors: &mut Vec<[f32; 4]>,
    indices: &mut Vec<u32>,
    center: Vec3,
    radii: Vec3,
    rot: Quat,
    col: [f32; 4],
) {
    let local = [
        Vec3::new(0.0, radii.y, 0.0),
        Vec3::new(radii.x, 0.0, 0.0),
        Vec3::new(0.0, 0.0, radii.z),
        Vec3::new(-radii.x, 0.0, 0.0),
        Vec3::new(0.0, 0.0, -radii.z),
        Vec3::new(0.0, -radii.y, 0.0),
    ];
    let w: [Vec3; 6] = local.map(|v| center + rot * v);
    const FACES: [[usize; 3]; 8] = [
        [0, 2, 1],
        [0, 3, 2],
        [0, 4, 3],
        [0, 1, 4],
        [5, 1, 2],
        [5, 2, 3],
        [5, 3, 4],
        [5, 4, 1],
    ];
    for [a, b, c] in FACES {
        let pa = w[a];
        let pb = w[b];
        let pc = w[c];
        let n = (pb - pa).cross(pc - pa).normalize_or_zero().to_array();
        let base = positions.len() as u32;
        positions.push(pa.to_array());
        positions.push(pb.to_array());
        positions.push(pc.to_array());
        normals.push(n);
        normals.push(n);
        normals.push(n);
        colors.push(col);
        colors.push(col);
        colors.push(col);
        indices.extend_from_slice(&[base, base + 1, base + 2]);
    }
}

/// Builds 3D tumbling & bouncing boulders/earth clods rolling down the Terrain 3D slope.
pub fn build_landslide_boulders_mesh(
    corridor: &LandslideCorridor,
    cfg: &LandslideAnimConfig,
    eval: &LandslideEval,
    terrain_cache: &TerrainHeightCache,
) -> Mesh {
    if eval.phase == LandslidePhase::Standby {
        return empty_mesh();
    }

    let soil_rgb = parse_hex_rgb(&cfg.soil_color_hex, [0.42, 0.29, 0.16]);
    let rock_rgb = parse_hex_rgb(&cfg.rock_color_hex, [0.34, 0.32, 0.30]);
    let total_count = ((55.0 * cfg.boulder_density) as usize).clamp(18, 130);
    let active_count = match eval.phase {
        LandslidePhase::Precursor => (total_count / 5).max(6),
        _ => total_count,
    };

    let mut positions = Vec::with_capacity(active_count * 24);
    let mut normals = Vec::with_capacity(active_count * 24);
    let mut colors = Vec::with_capacity(active_count * 24);
    let mut indices = Vec::with_capacity(active_count * 24);

    let slope_bounce_boost = (corridor.drop_height_m / 18.0).clamp(0.45, 2.4);
    let t = eval.cycle_t;

    for i in 0..active_count {
        let seed = (i as u32).wrapping_mul(1_664_525).wrapping_add(1013904223);
        let r0 = hash_u32(seed);
        let r1 = hash_u32(seed + 1);
        let r2 = hash_u32(seed + 2);
        let r3 = hash_u32(seed + 3);
        let r4 = hash_u32(seed + 4);

        let u_start = 0.02 + r0 * 0.22;
        let u_stop = (0.72 + r1 * 0.30).clamp(0.68, 1.04);
        let v_base = (r2 * 2.0 - 1.0) * 0.92;
        let speed_var = 0.78 + r3 * 0.45;

        // Progress of this individual boulder along the slope
        let (u_cur, bounce_h, spin_phase) = if eval.phase == LandslidePhase::Precursor {
            // Early warning pebbles dropping down upper cliff
            let p = ((t * 0.65 * speed_var + r4) % 1.0).clamp(0.0, 1.0);
            let u = u_start + p * 0.42;
            let b = (p * 3.0 * PI).sin().abs() * (1.0 - p * 0.4) * 1.1 * slope_bounce_boost;
            (u, b, p * 10.0)
        } else {
            let lead = (eval.slide_front_u * speed_var).clamp(0.0, 1.05);
            let p = ((lead - u_start) / (u_stop - u_start).max(0.15)).clamp(0.0, 1.0);
            let u = u_start + (u_stop - u_start) * p;
            let moving = p > 0.005 && p < 0.995 && eval.phase != LandslidePhase::Settled;
            let b = if moving {
                let bounces = 2.5 + r4 * 3.5;
                (p * bounces * PI).sin().abs()
                    * (1.0 - p * 0.78)
                    * (0.65 + r3 * 1.45)
                    * slope_bounce_boost
            } else {
                0.0
            };
            (u, b, p * (9.0 + r4 * 12.0))
        };

        let fan_scale = 1.0 + 0.22 * smoothstep((u_cur - 0.55) / 0.45);
        let xz = corridor.point_at(u_cur, v_base * fan_scale);
        let gy = corridor.sample_ground_y(terrain_cache, xz);
        let mass_h = corridor.eval_mass_thickness(u_cur, v_base * fan_scale, cfg, eval);

        let base_r = if eval.phase == LandslidePhase::Precursor {
            0.35 + r3 * 0.45
        } else {
            0.55 + r3.powf(1.6) * (1.2 + (cfg.mound_thickness_m as f32) * 0.22).min(2.8)
        };
        let radii = Vec3::new(
            base_r * (0.85 + r0 * 0.45),
            base_r * (0.72 + r1 * 0.42),
            base_r * (0.85 + r2 * 0.45),
        );
        let center = Vec3::new(xz.x, gy + mass_h * 0.85 + radii.y * 0.65 + bounce_h, xz.y);
        let rot = Quat::from_euler(
            EulerRot::YXZ,
            r0 * TAU + spin_phase * 0.4,
            spin_phase,
            r2 * TAU + spin_phase * 0.65,
        );

        let mix = r4;
        let col = [
            (rock_rgb[0] * mix + soil_rgb[0] * (1.0 - mix)) * (0.75 + r1 * 0.35),
            (rock_rgb[1] * mix + soil_rgb[1] * (1.0 - mix)) * (0.75 + r1 * 0.35),
            (rock_rgb[2] * mix + soil_rgb[2] * (1.0 - mix)) * (0.75 + r1 * 0.35),
            1.0,
        ];
        push_boulder_octahedron(
            &mut positions,
            &mut normals,
            &mut colors,
            &mut indices,
            center,
            radii,
            rot,
            col,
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

/// Builds billowing camera-facing dust cloud quads rising along the advancing landslide front.
pub fn build_landslide_dust_mesh(
    corridor: &LandslideCorridor,
    cfg: &LandslideAnimConfig,
    eval: &LandslideEval,
    cam_pos: Vec3,
    terrain_cache: &TerrainHeightCache,
) -> Mesh {
    let intensity = eval.dust_intensity * (cfg.dust_intensity as f32);
    if intensity <= 0.02 || eval.phase == LandslidePhase::Standby {
        return empty_mesh();
    }

    let soil_rgb = parse_hex_rgb(&cfg.soil_color_hex, [0.42, 0.29, 0.16]);
    let dust_rgb = [
        (soil_rgb[0] * 0.72 + 0.34).clamp(0.0, 0.85),
        (soil_rgb[1] * 0.72 + 0.30).clamp(0.0, 0.82),
        (soil_rgb[2] * 0.72 + 0.25).clamp(0.0, 0.78),
    ];

    let count = ((42.0 * intensity.min(1.5)) as usize).clamp(10, 68);
    let mut positions = Vec::with_capacity(count * 4);
    let mut normals = Vec::with_capacity(count * 4);
    let mut colors = Vec::with_capacity(count * 4);
    let mut indices = Vec::with_capacity(count * 6);

    let t = eval.cycle_t;
    for i in 0..count {
        let seed = (i as u32).wrapping_mul(2_246_822_519).wrapping_add(3266489917);
        let r0 = hash_u32(seed);
        let r1 = hash_u32(seed + 1);
        let r2 = hash_u32(seed + 2);
        let life = (t * (0.28 + r0 * 0.25) + r1).fract();

        // Cluster dust near active leading front and toe impact zone
        let u = (eval.slide_front_u * (0.35 + 0.70 * r2)).clamp(0.04, 1.05);
        let v = (r0 * 2.0 - 1.0) * (1.05 + life * 0.45);
        let xz = corridor.point_at(u, v);
        let gy = corridor.sample_ground_y(terrain_cache, xz);
        let mass_h = corridor.eval_mass_thickness(u, v, cfg, eval);

        let rise = 1.2 + life * (6.5 + (cfg.mound_thickness_m as f32) * 1.15);
        let center = Vec3::new(xz.x, gy + mass_h + rise, xz.y);
        let to_cam = (cam_pos - center).normalize_or_zero();
        let right = Vec3::Y.cross(to_cam).normalize_or_zero();
        let up = to_cam.cross(right).normalize_or_zero();

        let sz = (2.8 + (cfg.width_m as f32) * 0.14) * (0.55 + life * 1.15);
        let fade = (life * 4.0).min(1.0) * (1.0 - life).powf(1.3);
        let alpha = (0.34 * intensity * fade).clamp(0.0, 0.48);
        if alpha <= 0.01 {
            continue;
        }

        let base = positions.len() as u32;
        let corners = [
            center - right * sz - up * sz,
            center + right * sz - up * sz,
            center + right * sz + up * sz,
            center - right * sz + up * sz,
        ];
        let shade = 0.82 + 0.24 * r2;
        let col = [dust_rgb[0] * shade, dust_rgb[1] * shade, dust_rgb[2] * shade, alpha];
        for p in corners {
            positions.push(p.to_array());
            normals.push(to_cam.to_array());
            colors.push(col);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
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

/// Builds a lightweight translucent corridor overlay hugging the Terrain 3D slope in Plot Editor.
fn build_landslide_corridor_mesh(
    corridor: &LandslideCorridor,
    terrain_cache: &TerrainHeightCache,
) -> Mesh {
    let rows = 16usize;
    let cols = 6usize;
    let mut positions = Vec::with_capacity((rows + 1) * (cols + 1));
    let mut normals = Vec::with_capacity((rows + 1) * (cols + 1));
    let mut colors = Vec::with_capacity((rows + 1) * (cols + 1));

    for r in 0..=rows {
        let u = r as f32 / rows as f32;
        for c in 0..=cols {
            let v = (c as f32 / cols as f32) * 2.0 - 1.0;
            let xz = corridor.point_at(u, v);
            let gy = corridor.sample_ground_y(terrain_cache, xz);
            positions.push([xz.x, gy + 0.22, xz.y]);
            normals.push([0.0, 1.0, 0.0]);
            // Warm terracotta at upper scarp transitioning to amber-orange at toe deposit zone
            let col = if u > 0.68 {
                [0.95, 0.56, 0.16, 0.24]
            } else {
                [0.78, 0.44, 0.20, 0.20]
            };
            colors.push(col);
        }
    }
    let stride = cols + 1;
    let mut indices = Vec::with_capacity(rows * cols * 6);
    for r in 0..rows {
        for c in 0..cols {
            let i00 = (r * stride + c) as u32;
            let i10 = ((r + 1) * stride + c) as u32;
            let i11 = ((r + 1) * stride + c + 1) as u32;
            let i01 = (r * stride + c + 1) as u32;
            let pa = Vec3::from_array(positions[i00 as usize]);
            let pb = Vec3::from_array(positions[i10 as usize]);
            let pc = Vec3::from_array(positions[i11 as usize]);
            if (pb - pa).cross(pc - pa).y >= 0.0 {
                indices.extend_from_slice(&[i00, i10, i11, i00, i11, i01]);
            } else {
                indices.extend_from_slice(&[i00, i11, i10, i00, i01, i11]);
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

fn evaluate_fall_pose_angles(
    item: &LandslideAffectedObject,
    fall_p: f64,
    seed: u32,
) -> (f64, f64, f64) {
    let sp = smoothstep(fall_p as f32) as f64;
    let s1 = (hash_u32(seed) as f64 - 0.5) * 2.0;
    let s2 = (hash_u32(seed + 1) as f64 - 0.5) * 2.0;
    match item.fall_pose {
        LandslideFallPose::FreeTumble => {
            let tumble = (fall_p * 2.2 * 360.0) * (1.0 - fall_p * 0.45);
            let final_rx = (52.0 + s1 * 32.0) * sp;
            let final_rz = (68.0 + s2 * 28.0) * sp;
            let active_spin = tumble * (1.0 - sp * 0.85);
            (
                final_rx + active_spin * 0.45,
                s1 * 110.0 * sp,
                final_rz + active_spin * 0.35,
            )
        }
        LandslideFallPose::Overturned => (
            (18.0 + s1 * 12.0) * sp,
            s2 * 45.0 * sp,
            (168.0 + s1 * 10.0) * sp,
        ),
        LandslideFallPose::ReclineSlide => (
            -84.0 * sp + (fall_p * std::f64::consts::PI * 2.0).sin() * 14.0 * (1.0 - fall_p),
            s1 * 38.0 * sp,
            s2 * 22.0 * sp,
        ),
        LandslideFallPose::UprightSlide => (
            (18.0 + s1 * 8.0) * sp,
            s2 * 24.0 * sp,
            (14.0 + s2 * 10.0) * sp,
        ),
        LandslideFallPose::Custom => (
            item.custom_rot_x * sp,
            item.custom_rot_y * sp,
            item.custom_rot_z * sp,
        ),
    }
}

/// Applies falling/tumbling from Terrain 3D height and in-place burial physics to curated 3D objects
/// registered on active Landslide animations (both Play Skenario and Plot Editor live preview).
pub fn apply_landslide_object_interactions(
    state: &AppState,
    playback: &PlaybackState,
    preview_scope: Option<&HashSet<Uuid>>,
    terrain_cache: &TerrainHeightCache,
    marker_bounds: &MarkerWorldBounds,
    overrides: &mut PlaybackOverrides,
) {
    let is_play_mode = playback.play_test_mode;
    let landslide_anims: Vec<Anim> = state
        .anims
        .iter()
        .filter(|a| is_landslide_anim(a) && !state.hidden_entity_ids.contains(&a.id) && a.geom.len() >= 2)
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

    for anim in &landslide_anims {
        let cfg = parse_landslide_anim_config(anim);
        if cfg.affected_objects.is_empty() {
            continue;
        }
        let Some(corridor) =
            LandslideCorridor::from_anim(&state.geo_anchor, anim, &cfg, terrain_cache)
        else {
            continue;
        };
        let path_len = corridor.length_m as f64;

        let (eval_opt, focus_mid_opt): (Option<LandslideEval>, Option<Uuid>) = if is_play_mode {
            (eval_active_landslide_in_play(anim, &cfg, playback), None)
        } else if let Some((paid, fmid, el)) = state.landslide_preview
            && paid == anim.id
        {
            (Some(cfg.evaluate_at(el as f64, path_len)), fmid)
        } else if preview_scope.is_some_and(|s| s.contains(&anim.id)) {
            (eval_active_landslide_in_play(anim, &cfg, playback), None)
        } else {
            (None, None)
        };

        let Some(eval) = eval_opt else {
            continue;
        };
        if eval.phase == LandslidePhase::Standby {
            continue;
        }

        for item in &cfg.affected_objects {
            if let Some(focus_mid) = focus_mid_opt
                && focus_mid != item.marker_id
            {
                // Still animate all objects during full preview; if a single object preview is requested, animate that one
                continue;
            }
            let Some(marker) = state.markers.iter().find(|m| m.id == item.marker_id) else {
                continue;
            };
            if is_terrain_marker(marker) || state.hidden_entity_ids.contains(&marker.id) {
                continue;
            }

            let base_loc = state
                .geo_anchor
                .lng_lat_alt_to_local(marker.lng, marker.lat, marker.altitude);
            let base_xz = Vec2::new(base_loc[0], base_loc[2]);
            let (raw_u, raw_v) = corridor.project_xz(base_xz);
            let u_start = raw_u.clamp(0.02, 0.90);
            let v_start = raw_v.clamp(-1.1, 1.1);

            let obj_h = marker_bounds
                .bounds
                .get(&marker.id)
                .map(|b| (b.world_max.y - b.world_min.y) as f64)
                .filter(|h| h.is_finite() && *h > 0.25)
                .unwrap_or_else(|| (marker.scale_y.abs() * 12.0).clamp(1.6, 16.0));
            let seed = (marker.id.as_u128() as u32).wrapping_mul(2654435761);

            match item.behavior {
                LandslideObjectBehavior::TumbleDown => {
                    // Wait until the advancing debris front reaches this object's slope elevation
                    let trigger_u = (u_start - 0.04).max(0.02);
                    if eval.slide_front_u < trigger_u {
                        continue;
                    }
                    let u_end = (u_start + (1.0 - u_start) * item.slide_distance_ratio as f32)
                        .clamp((u_start + 0.08).min(0.98), 0.98);
                    let denom = (u_end - trigger_u).max(0.08);
                    let fall_p = ((eval.slide_front_u - trigger_u) / denom).clamp(0.0, 1.0) as f64;
                    let ease_p = (fall_p.powf(1.22) * (1.0 - 0.25 * fall_p) + fall_p * 0.25)
                        .clamp(0.0, 1.0) as f32;

                    let u_cur = u_start + (u_end - u_start) * ease_p;
                    let v_drift = (hash_u32(seed + 7) - 0.5) * 0.38 * ease_p;
                    let v_cur = (v_start + v_drift).clamp(-1.15, 1.15);
                    let cur_xz = corridor.point_at(u_cur, v_cur);

                    let gy = corridor.sample_ground_y(terrain_cache, cur_xz);
                    let mass_h = corridor.eval_mass_thickness(u_cur, v_cur, &cfg, &eval);
                    let bounce_boost = (corridor.drop_height_m / 18.0).clamp(0.45, 2.2);
                    let bounces = 2.0 + hash_u32(seed + 3) * 2.5;
                    let bounce_y = if fall_p > 0.01 && fall_p < 0.98 {
                        ((fall_p as f32) * bounces * PI).sin().abs()
                            * (1.0 - (fall_p as f32) * 0.78)
                            * (item.bounce_intensity as f32)
                            * 2.2
                            * bounce_boost
                    } else {
                        0.0
                    };
                    // At rest, partially embedded into the top of the deposit mound
                    let settle_sink = if fall_p >= 0.85 {
                        ((fall_p - 0.85) / 0.15) * obj_h * 0.22
                    } else {
                        0.0
                    };
                    let cur_alt = (gy + mass_h * 0.72 + bounce_y) as f64 - settle_sink;

                    let (d_rx, d_ry, d_rz) = evaluate_fall_pose_angles(item, fall_p, seed);
                    let (new_lng, new_lat, _) = state
                        .geo_anchor
                        .local_to_lng_lat_alt([cur_xz.x, cur_alt as f32, cur_xz.y]);

                    overrides.markers.insert(
                        marker.id,
                        MarkerPlaybackPose {
                            lng: new_lng,
                            lat: new_lat,
                            altitude: cur_alt,
                            rot_y: (marker.rot_y + d_ry).rem_euclid(360.0),
                            moving: false,
                            move_anim: RouteMoveAnimConfig::default(),
                        },
                    );
                    overrides.marker_tilts.insert(
                        marker.id,
                        MarkerTiltOverride {
                            rot_x: marker.rot_x + d_rx,
                            rot_z: marker.rot_z + d_rz,
                        },
                    );
                }
                LandslideObjectBehavior::BuriedInPlace => {
                    let trigger_u = (u_start - 0.08).max(0.05);
                    if eval.slide_front_u < trigger_u && eval.mound_build <= 0.01 {
                        continue;
                    }
                    let pass_p =
                        ((eval.slide_front_u - trigger_u) / 0.25).clamp(0.0, 1.0) as f64;
                    let burial_p = pass_p.max(eval.mound_build as f64);
                    let gy = corridor.sample_ground_y(terrain_cache, base_xz) as f64;

                    match item.burial_mode {
                        LandslideBurialMode::HalfBuried => {
                            let sink = obj_h * 0.45 * burial_p;
                            let alt = gy.max(marker.altitude) - sink;
                            overrides.markers.insert(
                                marker.id,
                                MarkerPlaybackPose {
                                    lng: marker.lng,
                                    lat: marker.lat,
                                    altitude: alt,
                                    rot_y: marker.rot_y,
                                    moving: false,
                                    move_anim: RouteMoveAnimConfig::default(),
                                },
                            );
                            overrides.marker_tilts.insert(
                                marker.id,
                                MarkerTiltOverride {
                                    rot_x: marker.rot_x + 12.0 * burial_p,
                                    rot_z: marker.rot_z
                                        + (if seed % 2 == 0 { 16.0 } else { -16.0 }) * burial_p,
                                },
                            );
                        }
                        LandslideBurialMode::FullBuriedHide => {
                            if burial_p >= 0.92 {
                                overrides.visibility.insert(
                                    marker.id,
                                    MarkerVisibilityOverride {
                                        visible: false,
                                        scale_factor: 0.01,
                                        altitude_offset_m: -obj_h * 1.25,
                                    },
                                );
                            } else {
                                let sink = obj_h * 1.15 * (burial_p / 0.92);
                                let alt = gy.max(marker.altitude) - sink;
                                overrides.markers.insert(
                                    marker.id,
                                    MarkerPlaybackPose {
                                        lng: marker.lng,
                                        lat: marker.lat,
                                        altitude: alt,
                                        rot_y: marker.rot_y,
                                        moving: false,
                                        move_anim: RouteMoveAnimConfig::default(),
                                    },
                                );
                                overrides.marker_tilts.insert(
                                    marker.id,
                                    MarkerTiltOverride {
                                        rot_x: marker.rot_x + 18.0 * burial_p,
                                        rot_z: marker.rot_z + 22.0 * burial_p,
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Runs right after `water_object_interactions_system` and before `sync_markers_system` so Landslide
/// falling/burial overrides apply cleanly in both Play Skenario and Plot Editor live preview.
pub fn landslide_object_interactions_system(
    time: Res<Time>,
    mut state: ResMut<AppState>,
    playback: Res<PlaybackState>,
    terrain_cache: Res<TerrainHeightCache>,
    marker_bounds: Res<MarkerWorldBounds>,
    mut overrides: ResMut<PlaybackOverrides>,
) {
    if !state.is_3d_map_screen() {
        state.landslide_preview = None;
        return;
    }

    let dt = time.delta_secs().min(0.1);
    if !playback.is_playback_active() {
        if let Some((preview_aid, focus_mid, elapsed)) = state.landslide_preview {
            if state.selected == SelectedEntity::Anim(preview_aid) {
                let target_anim = state
                    .anim_edit
                    .as_ref()
                    .filter(|a| a.id == preview_aid)
                    .or_else(|| state.anims.iter().find(|a| a.id == preview_aid));
                if let Some(anim) = target_anim
                    && is_landslide_anim(anim)
                {
                    let cfg = parse_landslide_anim_config(anim);
                    let path_len = LandslideAnimConfig::path_length_m(anim);
                    let total = cfg.finite_cycle_duration_sec(path_len);
                    let next_el = elapsed + dt;
                    if next_el as f64 > total + 1.2 {
                        state.landslide_preview = None;
                    } else {
                        state.landslide_preview = Some((preview_aid, focus_mid, next_el));
                    }
                } else {
                    state.landslide_preview = None;
                }
            } else {
                state.landslide_preview = None;
            }
        }
    } else {
        state.landslide_preview = None;
    }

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

    apply_landslide_object_interactions(
        &state,
        &playback,
        preview_scope.as_ref(),
        &terrain_cache,
        &marker_bounds,
        &mut overrides,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn landslide_fx_visual_system(
    mut commands: Commands,
    time: Res<Time>,
    mut state: ResMut<AppState>,
    playback: Res<PlaybackState>,
    terrain_cache: Res<TerrainHeightCache>,
    mut pool: ResMut<LandslideFxPool>,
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

    let Ok((_, cam_gtf)) = cam_q.single() else {
        return;
    };
    let cam_pos = cam_gtf.translation();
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

    let landslide_anims: Vec<Anim> = state
        .anims
        .iter()
        .filter(|a| is_landslide_anim(a))
        .map(|a| {
            if !playback.play_test_mode
                && let Some(edit) = &state.anim_edit
                && edit.id == a.id
            {
                edit.clone()
            } else {
                a.clone()
            }
        })
        .collect();

    let mut active_ids = HashSet::new();
    let mut hud_alerts = Vec::new();
    let mut max_shake = 0.0_f32;

    for anim in &landslide_anims {
        let hidden = state.hidden_entity_ids.contains(&anim.id);
        if hidden {
            continue;
        }
        let cfg = parse_landslide_anim_config(anim);
        let Some(corridor) =
            LandslideCorridor::from_anim(&state.geo_anchor, anim, &cfg, &terrain_cache)
        else {
            state
                .environment_status
                .insert(anim.id, "Belum ada jalur 2 titik di Terrain".into());
            continue;
        };

        let is_selected = state.selected == SelectedEntity::Anim(anim.id);
        let track = playback.tracks.get(&anim.id);
        let in_scope = preview_scope.as_ref().is_none_or(|s| s.contains(&anim.id));
        let path_len = corridor.length_m as f64;
        let track_finished = track.is_some_and(|tr| tr.status == AnimRunStatus::Finished);
        let show_ls_hud = if playback.play_test_mode && track_finished {
            let linger = pool.finished_hud_elapsed.entry(anim.id).or_insert(0.0);
            *linger += dt_hud;
            *linger < HUD_FINISH_LINGER_SEC
        } else {
            pool.finished_hud_elapsed.remove(&anim.id);
            playback.play_test_mode
        };

        let (eval_opt, show_corridor, status_txt): (Option<LandslideEval>, bool, String) =
            if playback.play_test_mode {
                if let Some(tr) = track {
                    let keep_settled = tr.status == AnimRunStatus::Finished
                        && cfg.end_behavior == LandslideEndBehavior::SettledMound;
                    if matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused)
                        || keep_settled
                    {
                        if tr.distance_m < cfg.delay_sec {
                            (
                                None,
                                false,
                                format!("Jeda awal: {:.1} dtk", cfg.delay_sec - tr.distance_m),
                            )
                        } else {
                            let el = tr.distance_m - cfg.delay_sec;
                            let ev = cfg.evaluate_at(el, path_len);
                            (
                                Some(ev),
                                false,
                                format!(
                                    "{}  •  Jatuh {:.0}m  •  Timbunan {:.1}m",
                                    ev.phase.label(),
                                    corridor.drop_height_m,
                                    cfg.mound_thickness_m * ev.mound_build as f64
                                ),
                            )
                        }
                    } else {
                        (None, false, "Standby".into())
                    }
                } else {
                    (None, false, "Standby".into())
                }
            } else if let Some((paid, _, el)) = state.landslide_preview
                && paid == anim.id
            {
                let ev = cfg.evaluate_at(el as f64, path_len);
                (
                    Some(ev),
                    cfg.show_corridor_in_editor,
                    format!("Preview: {} ({:.1} dtk)", ev.phase.label(), el),
                )
            } else if is_editor_preview && in_scope {
                if let Some(ev) = eval_active_landslide_in_play(anim, &cfg, &playback) {
                    (
                        Some(ev),
                        false,
                        format!("Preview: {}", ev.phase.label()),
                    )
                } else {
                    (None, false, "Standby".into())
                }
            } else if is_selected && cfg.show_corridor_in_editor {
                (
                    None,
                    true,
                    format!(
                        "Siap  •  Tinggi Jatuh {:.1}m  •  Lereng {:.0}°",
                        corridor.drop_height_m, corridor.slope_deg
                    ),
                )
            } else {
                (None, false, "Standby".into())
            };

        state.environment_status.insert(anim.id, status_txt);

        if eval_opt.is_none() && !show_corridor {
            continue;
        }
        active_ids.insert(anim.id);

        if !pool.rigs.contains_key(&anim.id) {
            let mass_mesh = meshes.add(empty_mesh());
            let mass_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.92,
                metallic: 0.0,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let mass_entity = commands
                .spawn((
                    Mesh3d(mass_mesh.clone()),
                    MeshMaterial3d(mass_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    LandslideFxEntity,
                ))
                .id();

            let boulders_mesh = meshes.add(empty_mesh());
            let boulders_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                perceptual_roughness: 0.88,
                metallic: 0.02,
                cull_mode: None,
                ..default()
            });
            let boulders_entity = commands
                .spawn((
                    Mesh3d(boulders_mesh.clone()),
                    MeshMaterial3d(boulders_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    LandslideFxEntity,
                ))
                .id();

            let dust_mesh = meshes.add(empty_mesh());
            let dust_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let dust_entity = commands
                .spawn((
                    Mesh3d(dust_mesh.clone()),
                    MeshMaterial3d(dust_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    LandslideFxEntity,
                ))
                .id();

            let corridor_mesh = meshes.add(empty_mesh());
            let corridor_mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                ..default()
            });
            let corridor_entity = commands
                .spawn((
                    Mesh3d(corridor_mesh.clone()),
                    MeshMaterial3d(corridor_mat.clone()),
                    Transform::IDENTITY,
                    Visibility::Visible,
                    LandslideFxEntity,
                ))
                .id();

            pool.rigs.insert(
                anim.id,
                LandslideRig {
                    mass_entity,
                    mass_mesh,
                    mass_mat,
                    boulders_entity,
                    boulders_mesh,
                    boulders_mat,
                    dust_entity,
                    dust_mesh,
                    dust_mat,
                    corridor_entity,
                    corridor_mesh,
                    corridor_mat,
                },
            );
        }

        if let Some(rig) = pool.rigs.get(&anim.id) {
            if let Some(ev) = eval_opt {
                let mm = build_landslide_mass_mesh(&corridor, &cfg, &ev, &terrain_cache);
                if let Some(mut m) = meshes.get_mut(&rig.mass_mesh) {
                    *m = mm;
                }
                let bm = build_landslide_boulders_mesh(&corridor, &cfg, &ev, &terrain_cache);
                if let Some(mut m) = meshes.get_mut(&rig.boulders_mesh) {
                    *m = bm;
                }
                let dm = build_landslide_dust_mesh(&corridor, &cfg, &ev, cam_pos, &terrain_cache);
                if let Some(mut m) = meshes.get_mut(&rig.dust_mesh) {
                    *m = dm;
                }

                // Local camera shake attenuated by distance from landslide corridor center
                let mid_xz = corridor.point_at(0.55, 0.0);
                let mid_y = corridor.sample_ground_y(&terrain_cache, mid_xz);
                let cam_dist = cam_pos.distance(Vec3::new(mid_xz.x, mid_y, mid_xz.y));
                let dist_falloff = (1.0 - (cam_dist / 360.0).clamp(0.0, 1.0)).powf(1.5);
                let shake_k = ev.rumble_intensity * (cfg.camera_shake as f32) * dist_falloff;
                max_shake = max_shake.max(shake_k);

                if show_ls_hud {
                    hud_alerts.push(LandslideHudAlert {
                        name: anim.name.clone(),
                        preset_label: cfg.preset.compact_label().to_string(),
                        phase_label: ev.phase.label().to_string(),
                        drop_height_m: corridor.drop_height_m,
                        mound_thickness_m: cfg.mound_thickness_m,
                        affected_count: cfg.affected_objects.len(),
                        intensity: ev.rumble_intensity.max(ev.mound_build * 0.6),
                    });
                }
            } else {
                if let Some(mut m) = meshes.get_mut(&rig.mass_mesh) {
                    *m = empty_mesh();
                }
                if let Some(mut m) = meshes.get_mut(&rig.boulders_mesh) {
                    *m = empty_mesh();
                }
                if let Some(mut m) = meshes.get_mut(&rig.dust_mesh) {
                    *m = empty_mesh();
                }
            }

            if show_corridor && !playback.play_test_mode {
                let cm = build_landslide_corridor_mesh(&corridor, &terrain_cache);
                if let Some(mut m) = meshes.get_mut(&rig.corridor_mesh) {
                    *m = cm;
                }
                // Draw high-contrast slope guide arrows & affected object rings in Plot Editor
                let line_col = Color::srgb(0.98, 0.60, 0.16);
                let scarp_col = Color::srgb(0.96, 0.32, 0.24);
                let toe_col = Color::srgb(0.98, 0.78, 0.22);
                for side in [-1.0_f32, 0.0, 1.0] {
                    let col = if side == 0.0 {
                        Color::srgb(1.0, 0.86, 0.24)
                    } else {
                        line_col
                    };
                    let steps = 12usize;
                    let mut prev = {
                        let p = corridor.point_at(0.0, side);
                        Vec3::new(p.x, corridor.sample_ground_y(&terrain_cache, p) + 0.45, p.y)
                    };
                    for s in 1..=steps {
                        let u = s as f32 / steps as f32;
                        let p = corridor.point_at(u, side);
                        let curr = Vec3::new(
                            p.x,
                            corridor.sample_ground_y(&terrain_cache, p) + 0.45,
                            p.y,
                        );
                        gizmos.line(prev, curr, col);
                        prev = curr;
                    }
                }
                // Scarp crown bar (top) & Toe deposit ring (bottom)
                let top_l = corridor.point_at(0.0, -1.0);
                let top_r = corridor.point_at(0.0, 1.0);
                gizmos.line(
                    Vec3::new(
                        top_l.x,
                        corridor.sample_ground_y(&terrain_cache, top_l) + 0.55,
                        top_l.y,
                    ),
                    Vec3::new(
                        top_r.x,
                        corridor.sample_ground_y(&terrain_cache, top_r) + 0.55,
                        top_r.y,
                    ),
                    scarp_col,
                );
                let toe_c = corridor.point_at(0.92, 0.0);
                let toe_y = corridor.sample_ground_y(&terrain_cache, toe_c) + 0.45;
                gizmos.circle(
                    Isometry3d::new(
                        Vec3::new(toe_c.x, toe_y, toe_c.y),
                        Quat::from_rotation_x(FRAC_PI_2),
                    ),
                    corridor.half_width_m * 0.85,
                    toe_col,
                );

                // Highlight curated affected objects
                for item in &cfg.affected_objects {
                    if let Some(m) = state.markers.iter().find(|mk| mk.id == item.marker_id) {
                        let ml = state
                            .geo_anchor
                            .lng_lat_alt_to_local(m.lng, m.lat, m.altitude);
                        let gy = corridor
                            .sample_ground_y(&terrain_cache, Vec2::new(ml[0], ml[2]))
                            .max(ml[1])
                            + 0.35;
                        let col = match item.behavior {
                            LandslideObjectBehavior::TumbleDown => Color::srgb(1.0, 0.48, 0.14),
                            LandslideObjectBehavior::BuriedInPlace => Color::srgb(0.96, 0.28, 0.42),
                        };
                        let r = (m.scale_x.abs().max(m.scale_z.abs()) as f32 * 5.0).clamp(1.8, 9.0);
                        gizmos.circle(
                            Isometry3d::new(
                                Vec3::new(ml[0], gy, ml[2]),
                                Quat::from_rotation_x(FRAC_PI_2),
                            ),
                            r,
                            col,
                        );
                    }
                }
            } else if let Some(mut m) = meshes.get_mut(&rig.corridor_mesh) {
                *m = empty_mesh();
            }
        }
    }

    pool.active_hud_alerts = hud_alerts;

    if max_shake > 0.01 {
        let amp = max_shake * 0.55;
        pool.shake_offset_local = Vec3::new(
            (wall_t * 31.0).sin() * amp,
            (wall_t * 37.0).cos() * amp * 0.7,
            (wall_t * 27.0).sin() * amp,
        );
        pool.shake_roll_rad = (wall_t * 23.0).sin() * max_shake * 0.008;
    }

    // Despawn stale rigs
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
    use twg_shared::environment_anim::{
        ANIM_TYPE_LANDSLIDE_SIM, LandslidePreset, write_landslide_anim_config,
    };

    fn make_test_landslide(anchor: &GeoAnchor, terrain_id: Uuid, cfg: &LandslideAnimConfig) -> Anim {
        let now = Utc::now();
        let (lng0, lat0, _) = anchor.local_to_lng_lat_alt([0.0, 30.0, 0.0]);
        let (lng1, lat1, _) = anchor.local_to_lng_lat_alt([60.0, 0.0, 0.0]);
        let mut anim = Anim {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            marker_id: Some(terrain_id),
            name: "Tanah Longsor Test".into(),
            anim_type: ANIM_TYPE_LANDSLIDE_SIM.into(),
            sort_order: 0,
            speed: 1.0,
            duration_sec: 20.0,
            replay: false,
            autoplay: false,
            geom: vec![[lng0, lat0, 30.0], [lng1, lat1, 0.0]],
            data: serde_json::json!({}),
            allowed_user_ids: Vec::new(),
            created_by: None,
            created_at: now,
            updated_at: now,
        };
        let mut c = cfg.clone();
        c.terrain_marker_id = Some(terrain_id);
        write_landslide_anim_config(&mut anim, &c);
        anim
    }

    #[test]
    fn landslide_four_phases_and_meshes_build_cleanly() {
        let anchor = GeoAnchor::new(115.2, -8.65);
        let terrain_id = Uuid::new_v4();
        let cfg = LandslideAnimConfig::default_for(LandslidePreset::MajorLandslide);
        let anim = make_test_landslide(&anchor, terrain_id, &cfg);
        let cache = TerrainHeightCache::default();
        let corridor = LandslideCorridor::from_anim(&anchor, &anim, &cfg, &cache)
            .expect("valid landslide corridor");
        assert!(corridor.drop_height_m > 25.0);
        assert!(corridor.slope_deg > 20.0);

        let ev_pre = cfg.evaluate_at(1.0, corridor.length_m as f64);
        assert_eq!(ev_pre.phase, LandslidePhase::Precursor);
        assert!(ev_pre.scarp_open > 0.0);

        let ev_main = cfg.evaluate_at(cfg.precursor_sec + 2.0, corridor.length_m as f64);
        assert_eq!(ev_main.phase, LandslidePhase::MainSlide);
        assert!(ev_main.slide_front_u > 0.1);

        let ev_settled = cfg.evaluate_at(
            cfg.finite_cycle_duration_sec(corridor.length_m as f64) + 5.0,
            corridor.length_m as f64,
        );
        assert_eq!(ev_settled.phase, LandslidePhase::Settled);
        assert!((ev_settled.mound_build - 1.0).abs() < 1e-4);

        let mm = build_landslide_mass_mesh(&corridor, &cfg, &ev_main, &cache);
        let bm = build_landslide_boulders_mesh(&corridor, &cfg, &ev_main, &cache);
        let dm = build_landslide_dust_mesh(&corridor, &cfg, &ev_main, Vec3::new(0.0, 50.0, 80.0), &cache);
        assert!(mm.count_vertices() > 20);
        assert!(bm.count_vertices() > 20);
        assert!(dm.count_vertices() > 10);
    }

    #[test]
    fn landslide_tumble_down_and_buried_full_hide_work() {
        let mut state = AppState::new(std::path::PathBuf::new());
        state.geo_anchor = GeoAnchor::new(115.2, -8.65);
        let terrain_id = Uuid::new_v4();
        let now = Utc::now();

        let (hlng, hlat, _) = state.geo_anchor.local_to_lng_lat_alt([10.0, 25.0, 0.0]);
        let house = Marker {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            unit_id: "house".into(),
            quantity: 1,
            name: "Rumah Tebing".into(),
            category: "bangunan".into(),
            model_path: "models/house.glb".into(),
            lng: hlng,
            lat: hlat,
            altitude: 25.0,
            rot_x: 0.0,
            rot_y: 0.0,
            rot_z: 0.0,
            scale_x: 0.1,
            scale_y: 0.1,
            scale_z: 0.1,
            is_spawn: true,
            description: None,
            metadata: serde_json::json!({}),
            created_by: None,
            allowed_user_ids: Vec::new(),
            created_at: now,
            updated_at: now,
        };
        let (clng, clat, _) = state.geo_anchor.local_to_lng_lat_alt([52.0, 2.0, 0.0]);
        let car = Marker {
            id: Uuid::new_v4(),
            name: "Mobil Kaki Bukit".into(),
            lng: clng,
            lat: clat,
            altitude: 2.0,
            ..house.clone()
        };

        let mut cfg = LandslideAnimConfig::default_for(LandslidePreset::SoilSlide);
        cfg.terrain_marker_id = Some(terrain_id);
        let mut fall_item =
            LandslideAffectedObject::new(house.id, LandslideObjectBehavior::TumbleDown);
        fall_item.fall_pose = LandslideFallPose::Overturned;
        let mut bury_item =
            LandslideAffectedObject::new(car.id, LandslideObjectBehavior::BuriedInPlace);
        bury_item.burial_mode = LandslideBurialMode::FullBuriedHide;
        cfg.affected_objects = vec![fall_item, bury_item];

        let anim = make_test_landslide(&state.geo_anchor, terrain_id, &cfg);
        let aid = anim.id;
        state.anims.push(anim);
        state.markers.push(house.clone());
        state.markers.push(car.clone());

        let mut playback = PlaybackState::default();
        playback.enter_play_mode();
        playback.play_anim(aid);
        if let Some(tr) = playback.tracks.get_mut(&aid) {
            tr.distance_m = 30.0; // Settled phase
        }

        let cache = TerrainHeightCache::default();
        let bounds = MarkerWorldBounds::default();
        let mut overrides = PlaybackOverrides::default();
        apply_landslide_object_interactions(&state, &playback, None, &cache, &bounds, &mut overrides);

        let h_pose = overrides.markers.get(&house.id).expect("falling house pose");
        let h_local = state
            .geo_anchor
            .lng_lat_alt_to_local(h_pose.lng, h_pose.lat, h_pose.altitude);
        assert!(
            h_local[0] > 40.0,
            "house from x=10m should tumble down toward toe, got x={}",
            h_local[0]
        );
        assert!(
            h_pose.altitude < 12.0,
            "house from alt=25m should drop to lower slope, got alt={}",
            h_pose.altitude
        );
        let h_tilt = overrides.marker_tilts.get(&house.id).expect("house tilt");
        assert!(h_tilt.rot_z > 120.0, "overturned house should roll heavily");

        let car_vis = overrides
            .visibility
            .get(&car.id)
            .expect("fully buried car must emit visibility override");
        assert!(!car_vis.visible, "fully buried car must auto-hide");
    }
}
