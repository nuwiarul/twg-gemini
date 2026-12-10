//! Port Link / Corridor Connector Simulation (`traffic_link`).
//!
//! Connects separate modular port animations into a unified physical traffic flow:
//! 1. **`UnloadMerge` ("Penghubung Bongkar Kapal")**:
//!    - Connects `unload_lanes` from 1, 2, or more `traffic_boarding` animations into 1+ shared
//!      editable exit corridors (`corridor_lanes`).
//!    - Vehicles no longer disappear at the end of each boarding animation's Purple unload lane;
//!      instead they merge smoothly onto the shared corridor, queue safely when meeting, and
//!      fade out at the end of the link corridor.
//! 2. **`GateToBoarding` ("Penghubung Gate Tiket -> Boarding Kapal")**:
//!    - Connects `exit_lanes` (or `booth_lanes`) of 1+ `traffic_gate` animations to 1+
//!      `traffic_boarding` animations.
//!    - Automatically disables random internal spawning on connected `traffic_boarding` animations
//!      so they wait for real vehicles arriving from the Gate Ticket exit.
//!    - Routes arriving vehicles into any empty / shortest-queue compatible Blue `waiting_lanes`
//!      (respecting `is_special` vehicle filters), and propagates backpressure if all are full.
//!    - **Crossing Priority Rule**: When a `GateToBoarding` corridor or bridge crosses any
//!      `traffic_boarding` `unload_lanes` or `UnloadMerge` link, vehicles on `GateToBoarding`
//!      yield and wait before the crossing so unloading vehicles always have priority!

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::geo::GeoAnchor;
use crate::models::Anim;
use crate::traffic_anim::{TrafficBehaviorState, TrafficVehicleEntry, TrafficVehiclePose};
use crate::traffic_boarding::{
    BoardingLane, is_traffic_boarding_anim, parse_traffic_boarding_config,
};
use crate::traffic_gate::{is_traffic_gate_anim, parse_traffic_gate_config};

pub const TRAFFIC_LINK_ANIM_TYPE: &str = "traffic_link";

const FIXED_DT: f64 = 1.0 / 30.0;

/// High-bit tag so `traffic_link` vehicle IDs never collide with other engines in `TrafficVisualPool`.
pub const LINK_VEHICLE_ID_BASE: u64 = 0x6000_0000_0000_0000;

// ---------------------------------------------------------------------------
// Enums & Config
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrafficLinkMode {
    /// Connects 1+ `traffic_boarding` Purple unload lanes into shared exit corridor(s).
    #[default]
    UnloadMerge,
    /// Connects 1+ `traffic_gate` exits into 1+ `traffic_boarding` Blue waiting lanes.
    GateToBoarding,
}

impl TrafficLinkMode {
    pub const ALL: &'static [Self] = &[Self::UnloadMerge, Self::GateToBoarding];

    pub fn label(self) -> &'static str {
        match self {
            Self::UnloadMerge => "Penghubung Bongkar Kapal",
            Self::GateToBoarding => "Penghubung Gate -> Boarding",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::UnloadMerge => "HUBUNG BONGKAR",
            Self::GateToBoarding => "GATE -> BOARDING",
        }
    }
}

fn default_cruise_speed() -> f64 {
    8.5
}
fn default_min_safe_gap() -> f64 {
    2.0
}
fn default_crossing_yield_margin() -> f64 {
    16.0
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficLinkConfig {
    #[serde(default)]
    pub mode: TrafficLinkMode,
    /// Upstream source animations:
    /// - `UnloadMerge`: `traffic_boarding` IDs whose `unload_lanes` feed into `corridor_lanes`.
    /// - `GateToBoarding`: `traffic_gate` IDs whose exits feed into `corridor_lanes`.
    #[serde(default)]
    pub source_anim_ids: Vec<Uuid>,
    /// Downstream target animations (`GateToBoarding`: `traffic_boarding` IDs).
    #[serde(default)]
    pub target_anim_ids: Vec<Uuid>,
    /// Editable connector / exit corridor polylines (1 or more).
    #[serde(default)]
    pub corridor_lanes: Vec<BoardingLane>,
    #[serde(default = "default_cruise_speed")]
    pub cruise_speed_mps: f64,
    #[serde(default = "default_min_safe_gap")]
    pub min_safe_gap_m: f64,
    #[serde(default = "default_crossing_yield_margin")]
    pub crossing_yield_margin_m: f64,
    /// When `true` on `GateToBoarding`, corridors operate 2-way: queued vehicles U-turn from
    /// back to front toward open alternative boarding targets, and Gate exits dynamically pick
    /// uncongested corridors.
    #[serde(default = "default_true")]
    pub allow_bidirectional_reroute: bool,
}

impl Default for TrafficLinkConfig {
    fn default() -> Self {
        Self {
            mode: TrafficLinkMode::UnloadMerge,
            source_anim_ids: Vec::new(),
            target_anim_ids: Vec::new(),
            corridor_lanes: Vec::new(),
            cruise_speed_mps: default_cruise_speed(),
            min_safe_gap_m: default_min_safe_gap(),
            crossing_yield_margin_m: default_crossing_yield_margin(),
            allow_bidirectional_reroute: true,
        }
    }
}

impl TrafficLinkConfig {
    pub fn sanitized(&self) -> Self {
        let mut sources = Vec::new();
        for &id in &self.source_anim_ids {
            if !id.is_nil() && !sources.contains(&id) {
                sources.push(id);
            }
        }
        let mut targets = Vec::new();
        for &id in &self.target_anim_ids {
            if !id.is_nil() && !targets.contains(&id) {
                targets.push(id);
            }
        }
        Self {
            mode: self.mode,
            source_anim_ids: sources,
            target_anim_ids: targets,
            corridor_lanes: self
                .corridor_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Jalur Hubung {}", i + 1)))
                .collect(),
            cruise_speed_mps: if self.cruise_speed_mps.is_finite() {
                self.cruise_speed_mps.clamp(1.5, 25.0)
            } else {
                default_cruise_speed()
            },
            min_safe_gap_m: if self.min_safe_gap_m.is_finite() {
                self.min_safe_gap_m.clamp(0.8, 12.0)
            } else {
                default_min_safe_gap()
            },
            crossing_yield_margin_m: if self.crossing_yield_margin_m.is_finite() {
                self.crossing_yield_margin_m.clamp(6.0, 45.0)
            } else {
                default_crossing_yield_margin()
            },
            allow_bidirectional_reroute: self.allow_bidirectional_reroute,
        }
    }

    pub fn has_playable_setup(&self) -> bool {
        let has_corridor = self
            .corridor_lanes
            .iter()
            .any(|l| l.enabled && l.is_valid());
        if !has_corridor || self.source_anim_ids.is_empty() {
            return false;
        }
        match self.mode {
            TrafficLinkMode::UnloadMerge => true,
            TrafficLinkMode::GateToBoarding => !self.target_anim_ids.is_empty(),
        }
    }

    pub fn primary_anchor_lnglat(&self) -> Option<[f64; 3]> {
        self.corridor_lanes
            .iter()
            .find_map(|l| l.geom.first().copied())
    }

    pub fn config_signature(&self, anchor: GeoAnchor) -> u64 {
        let mut h = DefaultHasher::new();
        anchor.origin_mx.to_bits().hash(&mut h);
        anchor.origin_my.to_bits().hash(&mut h);
        (self.mode as u8).hash(&mut h);
        self.source_anim_ids.hash(&mut h);
        self.target_anim_ids.hash(&mut h);
        self.cruise_speed_mps.to_bits().hash(&mut h);
        self.min_safe_gap_m.to_bits().hash(&mut h);
        self.crossing_yield_margin_m.to_bits().hash(&mut h);
        self.allow_bidirectional_reroute.hash(&mut h);
        self.corridor_lanes.len().hash(&mut h);
        for l in &self.corridor_lanes {
            l.id.hash(&mut h);
            l.enabled.hash(&mut h);
            l.geom.len().hash(&mut h);
            for pt in &l.geom {
                pt[0].to_bits().hash(&mut h);
                pt[1].to_bits().hash(&mut h);
                pt[2].to_bits().hash(&mut h);
            }
        }
        h.finish()
    }
}

pub fn is_traffic_link_anim(anim: &Anim) -> bool {
    anim.anim_type.eq_ignore_ascii_case(TRAFFIC_LINK_ANIM_TYPE)
}

pub fn parse_traffic_link_config(anim: &Anim) -> TrafficLinkConfig {
    anim.data
        .get(TRAFFIC_LINK_ANIM_TYPE)
        .and_then(|v| serde_json::from_value::<TrafficLinkConfig>(v.clone()).ok())
        .map(|c| c.sanitized())
        .unwrap_or_default()
}

pub fn write_traffic_link_config(anim: &mut Anim, cfg: &TrafficLinkConfig) {
    let clean = cfg.sanitized();
    anim.anim_type = TRAFFIC_LINK_ANIM_TYPE.to_string();
    if let Some(first) = clean.corridor_lanes.first() {
        anim.geom = first.geom.clone();
    }
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            TRAFFIC_LINK_ANIM_TYPE.to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
}

// ---------------------------------------------------------------------------
// Live Status & Topology
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct TrafficLinkLiveStatus {
    pub mode: TrafficLinkMode,
    pub active_vehicles: usize,
    pub total_transferred: u64,
    pub yielding_at_crossing: usize,
    pub waiting_for_slot: usize,
}

#[derive(Debug, Clone)]
pub struct LinkSourcePort {
    pub anim_id: Uuid,
    pub port_idx: usize,
    pub poly_pts: Vec<[f64; 3]>,
}

#[derive(Debug, Clone)]
pub struct LinkTargetPort {
    pub anim_id: Uuid,
    pub wait_idx: usize,
    pub is_special: bool,
    pub poly_pts: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Default)]
pub struct TrafficLinkTopology {
    pub sources: Vec<LinkSourcePort>,
    pub targets: Vec<LinkTargetPort>,
}

impl TrafficLinkTopology {
    pub fn signature(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.sources.len().hash(&mut h);
        for s in &self.sources {
            s.anim_id.hash(&mut h);
            s.port_idx.hash(&mut h);
            s.poly_pts.len().hash(&mut h);
            for p in &s.poly_pts {
                p[0].to_bits().hash(&mut h);
                p[1].to_bits().hash(&mut h);
                p[2].to_bits().hash(&mut h);
            }
        }
        self.targets.len().hash(&mut h);
        for t in &self.targets {
            t.anim_id.hash(&mut h);
            t.wait_idx.hash(&mut h);
            t.is_special.hash(&mut h);
            t.poly_pts.len().hash(&mut h);
            for p in &t.poly_pts {
                p[0].to_bits().hash(&mut h);
                p[1].to_bits().hash(&mut h);
                p[2].to_bits().hash(&mut h);
            }
        }
        h.finish()
    }
}

/// Builds the connected source/target port polylines in local space from scenario `anims`.
pub fn build_link_topology(
    cfg: &TrafficLinkConfig,
    anims: &[Anim],
    anchor: GeoAnchor,
) -> TrafficLinkTopology {
    let mut topo = TrafficLinkTopology::default();
    let geo_to_local = |geom: &[[f64; 3]]| -> Vec<[f64; 3]> {
        geom.iter()
            .map(|p| {
                let l = anchor.lng_lat_alt_to_local(p[0], p[1], p[2]);
                [l[0] as f64, l[1] as f64, l[2] as f64]
            })
            .collect()
    };

    match cfg.mode {
        TrafficLinkMode::UnloadMerge => {
            for &sid in &cfg.source_anim_ids {
                let Some(anim) = anims
                    .iter()
                    .find(|a| a.id == sid && is_traffic_boarding_anim(a))
                else {
                    continue;
                };
                let bcfg = parse_traffic_boarding_config(anim);
                let mut compiled_ul_idx = 0usize;
                for ul in &bcfg.unload_lanes {
                    if ul.enabled && ul.is_valid() {
                        topo.sources.push(LinkSourcePort {
                            anim_id: sid,
                            port_idx: compiled_ul_idx,
                            poly_pts: geo_to_local(&ul.geom),
                        });
                        compiled_ul_idx += 1;
                    }
                }
            }
        }
        TrafficLinkMode::GateToBoarding => {
            for &sid in &cfg.source_anim_ids {
                let Some(anim) = anims.iter().find(|a| a.id == sid && is_traffic_gate_anim(a))
                else {
                    continue;
                };
                let gcfg = parse_traffic_gate_config(anim);
                let enabled_exits: Vec<&crate::traffic_gate::GateSimpleLane> = gcfg
                    .exit_lanes
                    .iter()
                    .filter(|l| l.enabled && l.is_valid())
                    .collect();
                if !enabled_exits.is_empty() {
                    for (ei, ex) in enabled_exits.iter().enumerate() {
                        topo.sources.push(LinkSourcePort {
                            anim_id: sid,
                            port_idx: ei,
                            poly_pts: geo_to_local(&ex.geom),
                        });
                    }
                } else {
                    let mut bi = 0usize;
                    for b in &gcfg.booth_lanes {
                        if b.is_valid() {
                            topo.sources.push(LinkSourcePort {
                                anim_id: sid,
                                port_idx: bi,
                                poly_pts: geo_to_local(&b.geom),
                            });
                            bi += 1;
                        }
                    }
                }
            }

            for &tid in &cfg.target_anim_ids {
                let Some(anim) = anims
                    .iter()
                    .find(|a| a.id == tid && is_traffic_boarding_anim(a))
                else {
                    continue;
                };
                let bcfg = parse_traffic_boarding_config(anim);
                let mut compiled_wi = 0usize;
                for wt in &bcfg.waiting_lanes {
                    if wt.enabled && wt.is_valid() {
                        topo.targets.push(LinkTargetPort {
                            anim_id: tid,
                            wait_idx: compiled_wi,
                            is_special: wt.is_special,
                            poly_pts: geo_to_local(&wt.geom),
                        });
                        compiled_wi += 1;
                    }
                }
            }
        }
    }

    topo
}

// ---------------------------------------------------------------------------
// Polyline, Smooth Bridge & 2D Crossing Geometry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SamplePoint {
    x: f64,
    y: f64,
    z: f64,
    fx: f64,
    fz: f64,
}

#[derive(Debug, Clone)]
struct CompiledPoly {
    pts: Vec<[f64; 3]>,
    cum: Vec<f64>,
    total_len: f64,
}

impl CompiledPoly {
    fn from_geo(geom: &[[f64; 3]], anchor: GeoAnchor) -> Option<Self> {
        if geom.len() < 2 {
            return None;
        }
        let pts: Vec<[f64; 3]> = geom
            .iter()
            .map(|p| {
                let l = anchor.lng_lat_alt_to_local(p[0], p[1], p[2]);
                [l[0] as f64, l[1] as f64, l[2] as f64]
            })
            .collect();
        Self::build(pts)
    }

    fn build(raw_pts: Vec<[f64; 3]>) -> Option<Self> {
        if raw_pts.len() < 2 {
            return None;
        }
        let mut pts = Vec::with_capacity(raw_pts.len());
        pts.push(raw_pts[0]);
        for p in raw_pts.into_iter().skip(1) {
            let last = *pts.last().unwrap();
            let d = ((p[0] - last[0]).powi(2) + (p[2] - last[2]).powi(2)).sqrt();
            if d > 1e-4 {
                pts.push(p);
            }
        }
        if pts.len() < 2 {
            return None;
        }
        let mut cum = Vec::with_capacity(pts.len());
        cum.push(0.0);
        let mut acc = 0.0;
        for w in pts.windows(2) {
            acc += ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt();
            cum.push(acc);
        }
        if acc < 0.05 {
            return None;
        }
        Some(Self {
            pts,
            cum,
            total_len: acc,
        })
    }

    fn end_pt(&self) -> [f64; 3] {
        *self.pts.last().unwrap()
    }

    fn end_tangent(&self) -> (f64, f64) {
        let n = self.pts.len();
        let a = self.pts[n - 2];
        let b = self.pts[n - 1];
        let dx = b[0] - a[0];
        let dz = b[2] - a[2];
        let len = (dx * dx + dz * dz).sqrt().max(1e-6);
        (dx / len, dz / len)
    }

    fn sample(&self, s: f64) -> SamplePoint {
        let clamped = s.clamp(0.0, self.total_len);
        let idx = match self
            .cum
            .binary_search_by(|v| v.partial_cmp(&clamped).unwrap_or(std::cmp::Ordering::Equal))
        {
            Ok(i) => i.min(self.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.pts.len() - 2),
        };
        let s0 = self.cum[idx];
        let s1 = self.cum[idx + 1];
        let seg_len = (s1 - s0).max(1e-6);
        let t = ((clamped - s0) / seg_len).clamp(0.0, 1.0);
        let a = self.pts[idx];
        let b = self.pts[idx + 1];
        let dx = b[0] - a[0];
        let dz = b[2] - a[2];
        let len = (dx * dx + dz * dz).sqrt().max(1e-6);
        SamplePoint {
            x: a[0] + dx * t,
            y: a[1] + (b[1] - a[1]) * t,
            z: a[2] + dz * t,
            fx: dx / len,
            fz: dz / len,
        }
    }

    /// Projects a local 3D point onto the closest position along this polyline in XZ.
    /// Returns `(closest_s, xz_distance_m)`.
    fn closest_point_xz(&self, pt: [f64; 3]) -> (f64, f64) {
        let mut best_s = 0.0_f64;
        let mut best_d2 = f64::INFINITY;
        for i in 0..self.pts.len() - 1 {
            let a = self.pts[i];
            let b = self.pts[i + 1];
            let abx = b[0] - a[0];
            let abz = b[2] - a[2];
            let seg_len_sq = abx * abx + abz * abz;
            let t = if seg_len_sq > 1e-8 {
                (((pt[0] - a[0]) * abx + (pt[2] - a[2]) * abz) / seg_len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let px = a[0] + abx * t;
            let pz = a[2] + abz * t;
            let d2 = (pt[0] - px).powi(2) + (pt[2] - pz).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                let seg_len = self.cum[i + 1] - self.cum[i];
                best_s = self.cum[i] + t * seg_len;
            }
        }
        (best_s, best_d2.sqrt())
    }
}

fn build_smooth_bridge_to_s(
    from: &CompiledPoly,
    to: &CompiledPoly,
    to_s: f64,
    snap_dist_m: f64,
) -> Option<CompiledPoly> {
    let p0 = from.end_pt();
    let s3 = to.sample(to_s);
    let p3 = [s3.x, s3.y, s3.z];
    let dist = ((p3[0] - p0[0]).powi(2) + (p3[2] - p0[2]).powi(2)).sqrt();
    if dist < snap_dist_m {
        return None;
    }
    let (t0x, t0z) = from.end_tangent();
    let (t3x, t3z) = (s3.fx, s3.fz);
    let handle = (dist * 0.36).clamp(0.8, 24.0);
    let p1 = [p0[0] + t0x * handle, p0[1], p0[2] + t0z * handle];
    let p2 = [p3[0] - t3x * handle, p3[1], p3[2] - t3z * handle];

    let steps = ((dist / 2.2).ceil() as usize).clamp(6, 28);
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let u = 1.0 - t;
        let b0 = u * u * u;
        let b1 = 3.0 * u * u * t;
        let b2 = 3.0 * u * t * t;
        let b3 = t * t * t;
        let x = b0 * p0[0] + b1 * p1[0] + b2 * p2[0] + b3 * p3[0];
        let z = b0 * p0[2] + b1 * p1[2] + b2 * p2[2] + b3 * p3[2];
        let y = p0[1] + (p3[1] - p0[1]) * t;
        pts.push([x, y, z]);
    }
    CompiledPoly::build(pts)
}

/// Builds a smooth cubic Bezier bridge branching OFF `from` at exact arc-length `from_s`
/// into the start (`s = 0`) of `to`.
fn build_smooth_bridge_from_s(
    from: &CompiledPoly,
    from_s: f64,
    to: &CompiledPoly,
    snap_dist_m: f64,
) -> Option<CompiledPoly> {
    let s0 = from.sample(from_s);
    let p0 = [s0.x, s0.y, s0.z];
    let s3 = to.sample(0.0);
    let p3 = [s3.x, s3.y, s3.z];
    let dist = ((p3[0] - p0[0]).powi(2) + (p3[2] - p0[2]).powi(2)).sqrt();
    if dist < snap_dist_m {
        return None;
    }
    let (t0x, t0z) = (s0.fx, s0.fz);
    let (t3x, t3z) = (s3.fx, s3.fz);
    let fwd_dot = (p3[0] - p0[0]) * t0x + (p3[2] - p0[2]) * t0z;
    let handle = if fwd_dot < 0.0 {
        (dist * 0.28).clamp(0.8, 10.0)
    } else {
        (dist * 0.36).clamp(0.8, 22.0)
    };
    let p1 = [p0[0] + t0x * handle, p0[1], p0[2] + t0z * handle];
    let p2 = [p3[0] - t3x * handle, p3[1], p3[2] - t3z * handle];

    let steps = ((dist / 2.2).ceil() as usize).clamp(6, 28);
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let u = 1.0 - t;
        let b0 = u * u * u;
        let b1 = 3.0 * u * u * t;
        let b2 = 3.0 * u * t * t;
        let b3 = t * t * t;
        let x = b0 * p0[0] + b1 * p1[0] + b2 * p2[0] + b3 * p3[0];
        let z = b0 * p0[2] + b1 * p1[2] + b2 * p2[2] + b3 * p3[2];
        let y = p0[1] + (p3[1] - p0[1]) * t;
        pts.push([x, y, z]);
    }
    CompiledPoly::build(pts)
}

/// Finds the closest corridor and exact arc-length `branch_s` along that corridor where vehicles
/// should peel off toward `target.sample(0.0)` (avoids forcing vehicles to detour to the far end!).
fn nearest_corridor_branch_for_target(
    corridors: &[CompiledPoly],
    target: &CompiledPoly,
) -> (usize, f64) {
    let s_start = target.sample(0.0);
    let p_start = [s_start.x, s_start.y, s_start.z];
    let mut best_ci = 0usize;
    let mut best_s = 0.0_f64;
    let mut best_dist = f64::INFINITY;
    for (ci, cor) in corridors.iter().enumerate() {
        let (s, d) = cor.closest_point_xz(p_start);
        if d < best_dist {
            best_dist = d;
            best_ci = ci;
            best_s = if cor.total_len - s < 1.5 {
                cor.total_len
            } else if s < 0.6 {
                0.0
            } else {
                s
            };
        }
    }
    (best_ci, best_s)
}

/// Finds the closest corridor and exact arc-length `join_s` along that corridor where `src` merges.
/// Prevents looping backwards to `s = 0` when a source lane meets or snaps onto the middle of a corridor!
fn nearest_corridor_join_for_source(src: &CompiledPoly, corridors: &[CompiledPoly]) -> (usize, f64) {
    let p_end = src.end_pt();
    let mut best_ci = 0usize;
    let mut best_s = 0.0_f64;
    let mut best_dist = f64::INFINITY;
    for (ci, cor) in corridors.iter().enumerate() {
        let (s, d) = cor.closest_point_xz(p_end);
        if d < best_dist {
            best_dist = d;
            best_ci = ci;
            best_s = if s < 0.6 { 0.0 } else { s };
        }
    }
    (best_ci, best_s)
}

/// Generates local-space preview curves `(entry_bridges, exit_bridges)` for `lines.rs`.
pub fn preview_auto_link_bridges(
    cfg: &TrafficLinkConfig,
    anims: &[Anim],
    anchor: GeoAnchor,
) -> (Vec<Vec<[f32; 3]>>, Vec<Vec<[f32; 3]>>) {
    let corridors: Vec<CompiledPoly> = cfg
        .corridor_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();
    if corridors.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let topo = build_link_topology(cfg, anims, anchor);
    let mut entry_br = Vec::new();
    for sp in &topo.sources {
        let Some(sp_poly) = CompiledPoly::build(sp.poly_pts.clone()) else {
            continue;
        };
        if cfg.mode == TrafficLinkMode::GateToBoarding && cfg.allow_bidirectional_reroute {
            for (ci, cor) in corridors.iter().enumerate() {
                let (s, _) = cor.closest_point_xz(sp_poly.end_pt());
                let join_s = if s < 0.6 { 0.0 } else { s };
                if let Some(br) = build_smooth_bridge_to_s(&sp_poly, &corridors[ci], join_s, 1.25)
                {
                    entry_br.push(
                        br.pts
                            .iter()
                            .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                            .collect(),
                    );
                }
            }
        } else {
            let (ci, join_s) = nearest_corridor_join_for_source(&sp_poly, &corridors);
            if let Some(br) = build_smooth_bridge_to_s(&sp_poly, &corridors[ci], join_s, 1.25) {
                entry_br.push(
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
    let mut exit_br = Vec::new();
    if cfg.mode == TrafficLinkMode::GateToBoarding {
        for tp in &topo.targets {
            let Some(tp_poly) = CompiledPoly::build(tp.poly_pts.clone()) else {
                continue;
            };
            let (ci, branch_s) = nearest_corridor_branch_for_target(&corridors, &tp_poly);
            if let Some(br) = build_smooth_bridge_from_s(&corridors[ci], branch_s, &tp_poly, 0.85) {
                exit_br.push(
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
    (entry_br, exit_br)
}

/// 2D XZ segment-segment intersection returning `(t_on_a, u_on_b)` in `0..=1`.
fn seg_intersect_xz(a0: [f64; 3], a1: [f64; 3], b0: [f64; 3], b1: [f64; 3]) -> Option<(f64, f64)> {
    let r_x = a1[0] - a0[0];
    let r_z = a1[2] - a0[2];
    let s_x = b1[0] - b0[0];
    let s_z = b1[2] - b0[2];
    let denom = r_x * s_z - r_z * s_x;
    if denom.abs() < 1e-8 {
        return None;
    }
    let qpx = b0[0] - a0[0];
    let qpz = b0[2] - a0[2];
    let t = (qpx * s_z - qpz * s_x) / denom;
    let u = (qpx * r_z - qpz * r_x) / denom;
    if (-0.015..=1.015).contains(&t) && (-0.015..=1.015).contains(&u) {
        Some((t.clamp(0.0, 1.0), u.clamp(0.0, 1.0)))
    } else {
        None
    }
}

/// Finds all 2D XZ crossings between polyline `a` and polyline `b`, returning `(s_on_a, s_on_b)`.
fn poly_crossings_xz(a: &CompiledPoly, b: &CompiledPoly) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for i in 0..a.pts.len() - 1 {
        let a_s0 = a.cum[i];
        let a_seg = a.cum[i + 1] - a_s0;
        for j in 0..b.pts.len() - 1 {
            let b_s0 = b.cum[j];
            let b_seg = b.cum[j + 1] - b_s0;
            if let Some((t, u)) = seg_intersect_xz(a.pts[i], a.pts[i + 1], b.pts[j], b.pts[j + 1]) {
                let sa = a_s0 + t * a_seg;
                let sb = b_s0 + u * b_seg;
                // Deduplicate vertex-adjacent double hits
                if !out
                    .iter()
                    .any(|&(ea, eb): &(f64, f64)| (ea - sa).abs() < 0.8 && (eb - sb).abs() < 0.8)
                {
                    out.push((sa, sb));
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Cross-Engine Exchange Structs
// ---------------------------------------------------------------------------

/// Priority lane snapshot (a `traffic_boarding` unload lane or `UnloadMerge` corridor/bridge)
/// used for crossing yield checks so unloading vehicles ALWAYS have right-of-way over
/// `GateToBoarding` connectors!
#[derive(Debug, Clone)]
pub struct PriorityLaneSnapshot {
    pub pts: Vec<[f64; 3]>,
    /// `(s, length_m, speed)` of vehicles currently on this priority lane.
    pub vehicles: Vec<(f64, f64, f64)>,
}

/// One Blue waiting lane's current availability inside a target `traffic_boarding` animation.
#[derive(Debug, Clone)]
pub struct LinkTargetSlot {
    pub anim_id: Uuid,
    pub wait_idx: usize,
    pub is_special: bool,
    pub count: usize,
    pub free_m: f64,
}

#[derive(Debug, Clone, Default)]
pub struct LinkTargetAvailability {
    pub slots: Vec<LinkTargetSlot>,
    /// `(boarding_anim_id, special_model_paths, has_both_special_and_regular_waiting)`
    pub special_rules: Vec<(Uuid, Vec<String>, bool)>,
    /// `(boarding_anim_id, allowed_model_paths)` — empty vec means ALL vehicles allowed.
    pub allowed_rules: Vec<(Uuid, Vec<String>)>,
}

impl LinkTargetAvailability {
    pub fn model_is_allowed(&self, anim_id: Uuid, model_path: &str) -> bool {
        let Some((_, paths)) = self.allowed_rules.iter().find(|(id, _)| *id == anim_id) else {
            return true;
        };
        if paths.is_empty() {
            return true;
        }
        paths
            .iter()
            .any(|p| crate::traffic_boarding::model_path_matches_filter(p, model_path))
    }

    fn model_is_special(&self, anim_id: Uuid, model_path: &str) -> Option<bool> {
        let (_, paths, has_split) = self
            .special_rules
            .iter()
            .find(|(id, _, _)| *id == anim_id)?;
        if !has_split {
            return None;
        }
        Some(
            paths
                .iter()
                .any(|p| crate::traffic_boarding::model_path_matches_filter(p, model_path)),
        )
    }
}

/// A vehicle that finished traveling along a `GateToBoarding` link and is ready to enter
/// a target `traffic_boarding` animation's Blue `waiting_lanes[wait_idx]`.
#[derive(Debug, Clone)]
pub struct LinkDeliveredVehicle {
    pub target_anim_id: Uuid,
    pub wait_idx: usize,
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub overflow_s: f64,
}

/// Delivered vehicle from `UnloadMerge` ready to enter a downstream `traffic_corridor` animation.
#[derive(Debug, Clone)]
pub struct LinkUnloadHandoffVehicle {
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub overflow_s: f64,
}

// ---------------------------------------------------------------------------
// Deterministic 30 Hz Link Simulation Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinkVehicleStage {
    EntryBridge { source_idx: usize, corridor_idx: usize },
    Corridor { corridor_idx: usize },
    ExitBridge { corridor_idx: usize, target_idx: usize },
    ReturnBridge { from_ci: usize, to_ci: usize },
}

#[derive(Debug, Clone)]
struct LinkVehicle {
    id: u64,
    entry: TrafficVehicleEntry,
    stage: LinkVehicleStage,
    s: f64,
    speed: f64,
    length_m: f64,
    assigned_target: Option<usize>,
    yielding: bool,
    waiting_slot: bool,
    lateral_offset: f64,
    target_lateral_offset: f64,
    reversed: bool,
    return_target_corridor: Option<usize>,
}

#[derive(Debug, Clone)]
struct CompiledSourceCandidate {
    corridor_idx: usize,
    join_s: f64,
    entry_bridge: Option<CompiledPoly>,
    dist_m: f64,
}

#[derive(Debug, Clone)]
struct CompiledSourceLink {
    anim_id: Uuid,
    port_idx: usize,
    candidates: Vec<CompiledSourceCandidate>,
}

#[derive(Debug, Clone)]
struct CorridorOpenTargetHint {
    is_special: bool,
    allowed_paths: Vec<String>,
    special_paths: Vec<String>,
    has_split: bool,
    anim_load: usize,
    is_open: bool,
}

impl CorridorOpenTargetHint {
    fn accepts_model(&self, model_path: &str) -> bool {
        if !self.allowed_paths.is_empty()
            && !self
                .allowed_paths
                .iter()
                .any(|p| crate::traffic_boarding::model_path_matches_filter(p, model_path))
        {
            return false;
        }
        if self.has_split {
            let is_spec = self
                .special_paths
                .iter()
                .any(|p| crate::traffic_boarding::model_path_matches_filter(p, model_path));
            if self.is_special != is_spec {
                return false;
            }
        }
        true
    }
}

#[derive(Debug, Clone, Default)]
struct CorridorOpenHint {
    targets: Vec<CorridorOpenTargetHint>,
    initialized: bool,
}

impl CorridorOpenHint {
    fn accepts_model(&self, model_path: &str) -> bool {
        if !self.initialized || self.targets.is_empty() {
            return true;
        }
        self.targets.iter().any(|t| t.accepts_model(model_path))
    }

    fn open_load_for_model(&self, model_path: &str) -> Option<usize> {
        if !self.initialized {
            return Some(0);
        }
        self.targets
            .iter()
            .filter(|t| t.is_open && t.accepts_model(model_path))
            .map(|t| t.anim_load)
            .min()
    }
}

#[derive(Debug, Clone)]
struct CompiledExitBranch {
    /// Exact arc-length along `corridors[corridor_idx]` where vehicles peel off toward this target.
    branch_s: f64,
    bridge: Option<CompiledPoly>,
}

#[derive(Debug, Clone)]
struct CompiledTargetLink {
    anim_id: Uuid,
    wait_idx: usize,
    is_special: bool,
    /// Indexed by `corridor_idx`: `Some(branch)` on the nearest corridor serving this target.
    exit_branches: Vec<Option<CompiledExitBranch>>,
}

#[derive(Debug, Clone)]
pub struct TrafficLinkSimEngine {
    cfg: TrafficLinkConfig,
    corridors: Vec<CompiledPoly>,
    sources: Vec<CompiledSourceLink>,
    targets: Vec<CompiledTargetLink>,
    /// Precompiled U-turn return bridges: `from_ci * corridors.len() + to_ci`
    return_bridges: Vec<Option<CompiledPoly>>,
    corridor_return_s: Vec<f64>,
    corridor_hints: Vec<CorridorOpenHint>,
    uturn_cooldown: Vec<f64>,
    vehicles: Vec<LinkVehicle>,
    pending_deliveries: Vec<LinkDeliveredVehicle>,
    external_unload_sink: bool,
    external_unload_sink_blocked: bool,
    pending_unload_handoffs: Vec<LinkUnloadHandoffVehicle>,
    gate_hold_latched: HashMap<Uuid, bool>,
    total_transferred: u64,
    next_vehicle_id: u64,
    sim_time: f64,
    render_alpha_sec: f64,
}

impl TrafficLinkSimEngine {
    pub fn new(
        cfg: &TrafficLinkConfig,
        topo: &TrafficLinkTopology,
        anchor: GeoAnchor,
    ) -> Self {
        let clean = cfg.sanitized();
        let corridors: Vec<CompiledPoly> = clean
            .corridor_lanes
            .iter()
            .filter(|l| l.enabled && l.is_valid())
            .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
            .collect();

        let mut sources = Vec::new();
        if !corridors.is_empty() {
            for sp in &topo.sources {
                let Some(sp_poly) = CompiledPoly::build(sp.poly_pts.clone()) else {
                    continue;
                };
                let mut candidates = Vec::new();
                if clean.mode == TrafficLinkMode::GateToBoarding && clean.allow_bidirectional_reroute
                {
                    let p_end = sp_poly.end_pt();
                    for (ci, cor) in corridors.iter().enumerate() {
                        let (s, dist_m) = cor.closest_point_xz(p_end);
                        let join_s = if s < 0.6 { 0.0 } else { s };
                        let br = build_smooth_bridge_to_s(&sp_poly, cor, join_s, 1.25);
                        candidates.push(CompiledSourceCandidate {
                            corridor_idx: ci,
                            join_s,
                            entry_bridge: br,
                            dist_m,
                        });
                    }
                    candidates.sort_by(|a, b| {
                        a.dist_m
                            .partial_cmp(&b.dist_m)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                } else {
                    let (ci, join_s) = nearest_corridor_join_for_source(&sp_poly, &corridors);
                    let dist_m = corridors[ci].closest_point_xz(sp_poly.end_pt()).1;
                    let br = build_smooth_bridge_to_s(&sp_poly, &corridors[ci], join_s, 1.25);
                    candidates.push(CompiledSourceCandidate {
                        corridor_idx: ci,
                        join_s,
                        entry_bridge: br,
                        dist_m,
                    });
                }
                sources.push(CompiledSourceLink {
                    anim_id: sp.anim_id,
                    port_idx: sp.port_idx,
                    candidates,
                });
            }
        }

        let n_cor = corridors.len();
        let mut corridor_return_s = vec![0.0_f64; n_cor];
        for ci in 0..n_cor {
            let mut min_join = f64::INFINITY;
            for src in &sources {
                if let Some(c) = src.candidates.iter().find(|c| c.corridor_idx == ci)
                    && c.dist_m < 45.0
                {
                    min_join = min_join.min(c.join_s);
                }
            }
            if min_join.is_finite() {
                corridor_return_s[ci] = min_join;
            }
        }
        let mut return_bridges = vec![None; n_cor * n_cor];
        if clean.mode == TrafficLinkMode::GateToBoarding && n_cor > 1 {
            for from_ci in 0..n_cor {
                let rs = corridor_return_s[from_ci];
                let fs = corridors[from_ci].sample(rs);
                let rev_pts = vec![
                    [
                        fs.x + (-fs.fz) * 3.6 + fs.fx * 6.0,
                        fs.y,
                        fs.z + fs.fx * 3.6 + fs.fz * 6.0,
                    ],
                    [
                        fs.x + (-fs.fz) * 3.6,
                        fs.y,
                        fs.z + fs.fx * 3.6,
                    ],
                ];
                let Some(rev_poly) = CompiledPoly::build(rev_pts) else {
                    continue;
                };
                for to_ci in 0..n_cor {
                    if from_ci == to_ci {
                        continue;
                    }
                    let to_s = corridor_return_s[to_ci];
                    return_bridges[from_ci * n_cor + to_ci] =
                        build_smooth_bridge_to_s(&rev_poly, &corridors[to_ci], to_s, 1.2);
                }
            }
        }

        let mut targets = Vec::new();
        if clean.mode == TrafficLinkMode::GateToBoarding && !corridors.is_empty() {
            for tp in &topo.targets {
                let Some(tp_poly) = CompiledPoly::build(tp.poly_pts.clone()) else {
                    continue;
                };
                let (best_ci, branch_s) = nearest_corridor_branch_for_target(&corridors, &tp_poly);
                let mut exit_branches: Vec<Option<CompiledExitBranch>> = vec![None; corridors.len()];
                let bridge =
                    build_smooth_bridge_from_s(&corridors[best_ci], branch_s, &tp_poly, 0.85);
                exit_branches[best_ci] = Some(CompiledExitBranch { branch_s, bridge });
                targets.push(CompiledTargetLink {
                    anim_id: tp.anim_id,
                    wait_idx: tp.wait_idx,
                    is_special: tp.is_special,
                    exit_branches,
                });
            }
        }

        Self {
            cfg: clean,
            corridors,
            sources,
            targets,
            return_bridges,
            corridor_return_s,
            corridor_hints: vec![CorridorOpenHint::default(); n_cor],
            uturn_cooldown: vec![0.0; n_cor],
            vehicles: Vec::new(),
            pending_deliveries: Vec::new(),
            external_unload_sink: false,
            external_unload_sink_blocked: false,
            pending_unload_handoffs: Vec::new(),
            gate_hold_latched: HashMap::new(),
            total_transferred: 0,
            next_vehicle_id: 1,
            sim_time: 0.0,
            render_alpha_sec: 0.0,
        }
    }

    pub fn mode(&self) -> TrafficLinkMode {
        self.cfg.mode
    }

    pub fn sim_time(&self) -> f64 {
        self.sim_time
    }

    pub fn reset(&mut self) {
        self.vehicles.clear();
        self.pending_deliveries.clear();
        self.gate_hold_latched.clear();
        for h in &mut self.corridor_hints {
            *h = CorridorOpenHint::default();
        }
        self.uturn_cooldown.fill(0.0);
        self.total_transferred = 0;
        self.next_vehicle_id = 1;
        self.sim_time = 0.0;
        self.render_alpha_sec = 0.0;
    }

    /// Returns `true` if `corridors[corridor_idx]` has a safe merge window around `join_s` for a vehicle of `veh_len`.
    fn corridor_join_is_clear(&self, corridor_idx: usize, join_s: f64, veh_len: f64) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        let back_bound = join_s - 0.5 * veh_len - gap;
        let front_bound = join_s + 0.5 * veh_len + gap;
        for v in &self.vehicles {
            if v.stage == (LinkVehicleStage::Corridor { corridor_idx }) {
                let v_rear = v.s - 0.5 * v.length_m;
                let v_front = v.s + 0.5 * v.length_m;
                if v_front > back_bound && v_rear < front_bound {
                    return false;
                }
            }
        }
        true
    }

    /// Free longitudinal distance ahead of `join_s` on `corridors[corridor_idx]` (0 if occupied right at `join_s`).
    fn corridor_free_at_join(&self, corridor_idx: usize, join_s: f64) -> f64 {
        let Some(cor_len) = self.corridors.get(corridor_idx).map(|c| c.total_len) else {
            return 0.0;
        };
        let mut free = (cor_len - join_s).max(0.0);
        for v in &self.vehicles {
            if v.stage == (LinkVehicleStage::Corridor { corridor_idx }) {
                let v_rear = v.s - 0.5 * v.length_m;
                let v_front = v.s + 0.5 * v.length_m;
                if v_front > join_s - 2.0 && v_rear < join_s + 2.0 {
                    return 0.0;
                }
                if v_rear >= join_s {
                    free = free.min(v_rear - join_s);
                }
            }
        }
        free
    }

    /// Returns `true` if ALL `ExitBridge`s peeling off `corridor_idx` near `branch_s` are clear at their throat (`s ~ 0`).
    fn exit_bridge_throat_clear(&self, corridor_idx: usize, branch_s: f64, veh_len: f64) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        for v in &self.vehicles {
            if let LinkVehicleStage::ExitBridge {
                corridor_idx: v_ci,
                target_idx: v_ti,
            } = v.stage
                && v_ci == corridor_idx
            {
                let v_branch_s = self
                    .targets
                    .get(v_ti)
                    .and_then(|t| t.exit_branches.get(v_ci))
                    .and_then(|o| o.as_ref())
                    .map(|b| b.branch_s)
                    .unwrap_or(0.0);
                if (v_branch_s - branch_s).abs() > 6.0 {
                    continue;
                }
                let rear = v.s - 0.5 * v.length_m;
                if rear < 0.5 * veh_len + gap {
                    return false;
                }
            }
        }
        true
    }

    /// Hysteresis hold signal for upstream `traffic_gate` barriers:
    /// latches `true` when the link corridor or entry port is full, and stays `true` until
    /// the queue drains so the Gate barrier remains closed until space opens up!
    pub fn gate_should_hold(&self, gate_anim_id: Uuid) -> bool {
        self.gate_hold_latched
            .get(&gate_anim_id)
            .copied()
            .unwrap_or(false)
    }

    fn update_gate_hold_latches(&mut self) {
        if self.cfg.mode != TrafficLinkMode::GateToBoarding {
            self.gate_hold_latched.clear();
            return;
        }
        let gap = self.cfg.min_safe_gap_m;
        let mut gate_ids: Vec<Uuid> = Vec::new();
        for s in &self.sources {
            if !gate_ids.contains(&s.anim_id) {
                gate_ids.push(s.anim_id);
            }
        }
        for gid in gate_ids {
            let mut port_cnt = 0usize;
            let mut blocked_cnt = 0usize;
            let mut cor_idxs: Vec<usize> = Vec::new();
            for s in &self.sources {
                if s.anim_id == gid {
                    port_cnt += 1;
                    if self.is_source_blocked(gid, s.port_idx) {
                        blocked_cnt += 1;
                    }
                    for c in &s.candidates {
                        if !cor_idxs.contains(&c.corridor_idx) {
                            cor_idxs.push(c.corridor_idx);
                        }
                    }
                }
            }
            let all_ports_blocked = port_cnt > 0 && blocked_cnt == port_cnt;
            let mut total_cor_len = 0.0_f64;
            let mut occ_m = 0.0_f64;
            let mut any_stopped = false;
            for &ci in &cor_idxs {
                if let Some(c) = self.corridors.get(ci) {
                    total_cor_len += c.total_len;
                }
                for v in &self.vehicles {
                    match v.stage {
                        LinkVehicleStage::Corridor { corridor_idx } if corridor_idx == ci => {
                            occ_m += v.length_m + gap;
                            if v.speed < 0.5 || v.yielding || v.waiting_slot {
                                any_stopped = true;
                            }
                        }
                        LinkVehicleStage::ExitBridge { corridor_idx, .. } if corridor_idx == ci => {
                            if v.speed < 0.5 || v.yielding {
                                any_stopped = true;
                            }
                        }
                        _ => {}
                    }
                }
            }
            let fill_ratio = if total_cor_len > 1.0 {
                occ_m / total_cor_len
            } else {
                0.0
            };
            let prev = self.gate_hold_latched.get(&gid).copied().unwrap_or(false);
            let next = if !prev {
                // Only latch gate closed when traffic is genuinely backed up (NOT when a moving car
                // momentarily passes a mid-corridor merge point while the corridor is mostly empty!).
                (all_ports_blocked && any_stopped) || (fill_ratio >= 0.72 && any_stopped)
            } else {
                // Keep gate closed until corridor queue has cleared out!
                (all_ports_blocked && any_stopped) || fill_ratio > 0.25
            };
            self.gate_hold_latched.insert(gid, next);
        }
    }

    fn candidate_entry_free(
        &self,
        si: usize,
        cand: &CompiledSourceCandidate,
        incoming_len: f64,
    ) -> Option<(LinkVehicleStage, f64)> {
        let gap = self.cfg.min_safe_gap_m;
        if let Some(br) = &cand.entry_bridge {
            let st = LinkVehicleStage::EntryBridge {
                source_idx: si,
                corridor_idx: cand.corridor_idx,
            };
            let cor_free = self.corridor_free_at_join(cand.corridor_idx, cand.join_s);
            let mut min_rear = br.total_len + cor_free;
            for v in &self.vehicles {
                if v.stage == st {
                    let r = v.s - 0.5 * v.length_m;
                    if r < min_rear {
                        min_rear = r;
                    }
                }
            }
            if min_rear < 0.5 * incoming_len + gap * 0.5 {
                None
            } else {
                Some((st, (min_rear - gap - 0.5 * incoming_len).clamp(0.0, br.total_len)))
            }
        } else if self.corridor_join_is_clear(cand.corridor_idx, cand.join_s, incoming_len) {
            Some((
                LinkVehicleStage::Corridor {
                    corridor_idx: cand.corridor_idx,
                },
                cand.join_s,
            ))
        } else {
            None
        }
    }

    /// Returns `true` if the upstream source port `(anim_id, port_idx)` should hold vehicles due
    /// to backpressure on this link's entry bridge or corridor merge point `join_s`.
    pub fn is_source_blocked(&self, anim_id: Uuid, port_idx: usize) -> bool {
        let Some((si, src)) = self
            .sources
            .iter()
            .enumerate()
            .find(|(_, s)| s.anim_id == anim_id && s.port_idx == port_idx)
        else {
            return false;
        };
        !src.candidates
            .iter()
            .any(|cand| self.candidate_entry_free(si, cand, 4.8).is_some())
    }

    /// Accepts a vehicle handed off from an upstream `traffic_boarding` unload lane or `traffic_gate` exit.
    pub fn accept_from_source(
        &mut self,
        anim_id: Uuid,
        port_idx: usize,
        entry: TrafficVehicleEntry,
        speed: f64,
        overflow_s: f64,
    ) -> bool {
        let Some((si, src)) = self
            .sources
            .iter()
            .enumerate()
            .find(|(_, s)| s.anim_id == anim_id && s.port_idx == port_idx)
        else {
            return false;
        };
        let len = entry.length_m.clamp(1.2, 24.0);

        let mut chosen: Option<(LinkVehicleStage, f64, bool, bool, usize, usize, f64)> = None;
        for cand in &src.candidates {
            let Some((st, max_s_or_join)) = self.candidate_entry_free(si, cand, len) else {
                continue;
            };
            let ci = cand.corridor_idx;
            let init_s = match st {
                LinkVehicleStage::EntryBridge { .. } => overflow_s.clamp(0.0, max_s_or_join),
                LinkVehicleStage::Corridor { .. } => {
                    let cor_len = self.corridors.get(ci).map(|c| c.total_len).unwrap_or(0.0);
                    (max_s_or_join + overflow_s).clamp(0.0, cor_len)
                }
                _ => 0.0,
            };
            let hint = self.corridor_hints.get(ci).cloned().unwrap_or_default();
            let accepts_model = hint.accepts_model(&entry.model_path);
            let open_load_opt = hint.open_load_for_model(&entry.model_path);
            let has_open_target = open_load_opt.is_some();
            let min_load = open_load_opt.unwrap_or(999);
            let queued_on_cor = self
                .vehicles
                .iter()
                .filter(|v| {
                    !v.reversed
                        && v.stage == (LinkVehicleStage::Corridor { corridor_idx: ci })
                        && (v.waiting_slot || v.speed < 0.8)
                })
                .count();
            let better = match chosen {
                None => true,
                Some((_, _, b_open, b_acc, b_q, b_load, b_dist)) => {
                    (has_open_target && !b_open)
                        || (has_open_target == b_open
                            && ((accepts_model && !b_acc)
                                || (accepts_model == b_acc
                                    && (queued_on_cor < b_q
                                        || (queued_on_cor == b_q
                                            && (min_load < b_load
                                                || (min_load == b_load
                                                    && cand.dist_m < b_dist)))))))
                }
            };
            if better {
                chosen = Some((
                    st,
                    init_s,
                    has_open_target,
                    accepts_model,
                    queued_on_cor,
                    min_load,
                    cand.dist_m,
                ));
            }
        }
        let Some((stage, init_s, _, _, _, _, _)) = chosen else {
            return false;
        };

        let id = LINK_VEHICLE_ID_BASE | self.next_vehicle_id;
        self.next_vehicle_id += 1;
        self.vehicles.push(LinkVehicle {
            id,
            entry,
            stage,
            s: init_s,
            speed: speed.clamp(0.0, self.cfg.cruise_speed_mps),
            length_m: len,
            assigned_target: None,
            yielding: false,
            waiting_slot: false,
            lateral_offset: 0.0,
            target_lateral_offset: 0.0,
            reversed: false,
            return_target_corridor: None,
        });
        true
    }

    pub fn take_delivered_vehicles(&mut self) -> Vec<LinkDeliveredVehicle> {
        std::mem::take(&mut self.pending_deliveries)
    }

    pub fn set_external_unload_sink(&mut self, enabled: bool, blocked: bool) {
        self.external_unload_sink = enabled;
        self.external_unload_sink_blocked = blocked;
        if !enabled {
            self.pending_unload_handoffs.clear();
        }
    }

    pub fn take_unload_handoff_vehicles(&mut self) -> Vec<LinkUnloadHandoffVehicle> {
        std::mem::take(&mut self.pending_unload_handoffs)
    }

    pub fn front_unload_exit_vehicle_len(&self) -> f64 {
        let mut best_rem = f64::INFINITY;
        let mut best_len = 2.5_f64;
        for v in &self.vehicles {
            if let LinkVehicleStage::Corridor { corridor_idx } = v.stage
                && let Some(c) = self.corridors.get(corridor_idx)
            {
                let rem = (c.total_len - v.s).max(0.0);
                if rem < best_rem {
                    best_rem = rem;
                    best_len = v.length_m;
                }
            }
        }
        best_len
    }

    /// Exports all polylines & active vehicles of this link as priority lanes (used when
    /// `self.mode == TrafficLinkMode::UnloadMerge` so `GateToBoarding` links yield to it).
    pub fn priority_lane_snapshots(&self) -> Vec<PriorityLaneSnapshot> {
        let mut out = Vec::new();
        for (si, src) in self.sources.iter().enumerate() {
            for cand in &src.candidates {
                if let Some(br) = &cand.entry_bridge {
                    let stage = LinkVehicleStage::EntryBridge {
                        source_idx: si,
                        corridor_idx: cand.corridor_idx,
                    };
                    let vehs = self
                        .vehicles
                        .iter()
                        .filter(|v| v.stage == stage)
                        .map(|v| (v.s, v.length_m, v.speed))
                        .collect();
                    out.push(PriorityLaneSnapshot {
                        pts: br.pts.clone(),
                        vehicles: vehs,
                    });
                }
            }
        }
        for (ci, cor) in self.corridors.iter().enumerate() {
            let stage = LinkVehicleStage::Corridor { corridor_idx: ci };
            let vehs = self
                .vehicles
                .iter()
                .filter(|v| v.stage == stage)
                .map(|v| (v.s, v.length_m, v.speed))
                .collect();
            out.push(PriorityLaneSnapshot {
                pts: cor.pts.clone(),
                vehicles: vehs,
            });
        }
        out
    }

    pub fn advance_to(
        &mut self,
        target_time_sec: f64,
        target_avail: Option<&LinkTargetAvailability>,
        priority_lanes: &[PriorityLaneSnapshot],
    ) {
        let target = target_time_sec.max(0.0);
        if target + 1e-4 < self.sim_time {
            self.reset();
        }
        let max_steps = 1800usize;
        let mut steps = 0usize;
        while self.sim_time + FIXED_DT <= target + 1e-9 && steps < max_steps {
            self.step(FIXED_DT, target_avail, priority_lanes);
            self.sim_time += FIXED_DT;
            steps += 1;
        }
        self.render_alpha_sec = (target - self.sim_time).clamp(0.0, FIXED_DT);
    }

    fn poly_for_stage(&self, stage: LinkVehicleStage) -> Option<&CompiledPoly> {
        match stage {
            LinkVehicleStage::EntryBridge {
                source_idx,
                corridor_idx,
            } => self
                .sources
                .get(source_idx)
                .and_then(|s| s.candidates.iter().find(|c| c.corridor_idx == corridor_idx))
                .and_then(|c| c.entry_bridge.as_ref()),
            LinkVehicleStage::Corridor { corridor_idx } => self.corridors.get(corridor_idx),
            LinkVehicleStage::ExitBridge {
                corridor_idx,
                target_idx,
            } => self
                .targets
                .get(target_idx)
                .and_then(|t| t.exit_branches.get(corridor_idx))
                .and_then(|o| o.as_ref())
                .and_then(|b| b.bridge.as_ref()),
            LinkVehicleStage::ReturnBridge { from_ci, to_ci } => self
                .return_bridges
                .get(from_ci * self.corridors.len() + to_ci)
                .and_then(|o| o.as_ref()),
        }
    }

    fn target_branch_for_corridor(
        &self,
        corridor_idx: usize,
        target_idx: usize,
    ) -> Option<&CompiledExitBranch> {
        self.targets
            .get(target_idx)
            .and_then(|t| t.exit_branches.get(corridor_idx))
            .and_then(|o| o.as_ref())
    }

    fn evaluate_target_candidate(
        &self,
        corridor_idx: usize,
        ti: usize,
        veh_s: f64,
        model_path: &str,
        veh_len: f64,
        exclude_veh_idx: usize,
        avail: &LinkTargetAvailability,
        prio_compiled: &[(CompiledPoly, &[(f64, f64, f64)])],
    ) -> Option<(usize, f64, f64)> {
        let gap = self.cfg.min_safe_gap_m;
        let t = self.targets.get(ti)?;
        let branch = t.exit_branches.get(corridor_idx)?.as_ref()?;
        // Only consider branches ahead of the vehicle (never force a backward U-turn!)
        if branch.branch_s + 1.5 < veh_s {
            return None;
        }
        if !avail.model_is_allowed(t.anim_id, model_path) {
            return None;
        }
        if let Some(want_spec) = avail.model_is_special(t.anim_id, model_path)
            && t.is_special != want_spec
        {
            return None;
        }
        let slot = avail
            .slots
            .iter()
            .find(|s| s.anim_id == t.anim_id && s.wait_idx == t.wait_idx)?;

        let br_opt = branch.bridge.as_ref();
        let mut inflight_cnt = 0usize;
        let mut inflight_m = 0.0_f64;
        let mut br_min_rear = br_opt.map(|b| b.total_len).unwrap_or(f64::INFINITY);
        for (vi, v) in self.vehicles.iter().enumerate() {
            if vi == exclude_veh_idx {
                continue;
            }
            match v.stage {
                LinkVehicleStage::ExitBridge {
                    corridor_idx: v_ci,
                    target_idx: v_ti,
                } if v_ti == ti => {
                    inflight_cnt += 1;
                    inflight_m += v.length_m + gap;
                    if v_ci == corridor_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < br_min_rear {
                            br_min_rear = r;
                        }
                    }
                }
                LinkVehicleStage::Corridor { corridor_idx: v_ci }
                    if v_ci == corridor_idx && v.assigned_target == Some(ti) =>
                {
                    inflight_cnt += 1;
                    inflight_m += v.length_m + gap;
                }
                _ => {}
            }
        }
        for d in &self.pending_deliveries {
            if d.target_anim_id == t.anim_id && d.wait_idx == t.wait_idx {
                inflight_cnt += 1;
                inflight_m += d.entry.length_m.clamp(1.2, 24.0) + gap;
            }
        }

        // Allow queuing onto the safe downstream portion of ExitBridge ONLY for single-boarding
        // single-corridor links (or when 2-way reroute is off). When multiple Boarding targets or
        // corridors exist with 2-way rerouting enabled, keep vehicles out of a FULL ExitBridge so
        // they wait on the Corridor and can cleanly U-turn to another empty Boarding!
        let mut multi_boarding = self.corridors.len() > 1;
        if !multi_boarding {
            let first_anim = self.targets.first().map(|tgt| tgt.anim_id);
            multi_boarding = first_anim.is_some_and(|fa| {
                self.targets.iter().any(|tgt| tgt.anim_id != fa)
            });
        }
        let allow_bridge_queue = !(self.cfg.allow_bidirectional_reroute && multi_boarding);
        let br_queue_usable = if allow_bridge_queue && let Some(br) = br_opt {
            let mut max_cross_s: Option<f64> = None;
            for (prio_poly, _) in prio_compiled {
                for (gate_s, _) in poly_crossings_xz(br, prio_poly) {
                    max_cross_s = Some(max_cross_s.map_or(gate_s, |cur| cur.max(gate_s)));
                }
            }
            match max_cross_s {
                Some(cs) => (br.total_len - (cs + 4.0)).max(0.0),
                None => (br.total_len - 2.0).max(0.0),
            }
        } else {
            0.0
        };

        let effective_free = (slot.free_m + br_queue_usable) - inflight_m;
        if effective_free < 0.5 * veh_len + gap {
            return None;
        }
        // Only check throat clearance when vehicle is close to this branch point
        if (branch.branch_s - veh_s) < 6.0
            && br_min_rear.is_finite()
            && br_min_rear < veh_len * 0.7 + gap * 0.7
        {
            return None;
        }
        let effective_cnt = slot.count + inflight_cnt;
        Some((effective_cnt, effective_free, (branch.branch_s - veh_s).max(0.0)))
    }

    fn best_target_for_corridor(
        &self,
        corridor_idx: usize,
        veh_s: f64,
        model_path: &str,
        veh_len: f64,
        exclude_veh_idx: usize,
        avail: &LinkTargetAvailability,
        prio_compiled: &[(CompiledPoly, &[(f64, f64, f64)])],
    ) -> Option<usize> {
        // Precompute total load per boarding animation so multiple connected boarding anims
        // (e.g. Boarding 1 + Boarding 2) balance fairly instead of starving one!
        let mut anim_load: HashMap<Uuid, usize> = HashMap::new();
        for s in &avail.slots {
            *anim_load.entry(s.anim_id).or_insert(0) += s.count;
        }
        for (vi, v) in self.vehicles.iter().enumerate() {
            if vi == exclude_veh_idx {
                continue;
            }
            let ti_opt = match v.stage {
                LinkVehicleStage::ExitBridge { target_idx, .. } => Some(target_idx),
                LinkVehicleStage::Corridor { .. } => v.assigned_target,
                _ => None,
            };
            if let Some(ti) = ti_opt
                && let Some(t) = self.targets.get(ti)
            {
                *anim_load.entry(t.anim_id).or_insert(0) += 1;
            }
        }

        let mut best: Option<(usize, usize, usize, f64, f64)> = None;
        for ti in 0..self.targets.len() {
            let Some((eff_cnt, eff_free, dist_ahead)) = self.evaluate_target_candidate(
                corridor_idx,
                ti,
                veh_s,
                model_path,
                veh_len,
                exclude_veh_idx,
                avail,
                prio_compiled,
            ) else {
                continue;
            };
            let a_load = anim_load
                .get(&self.targets[ti].anim_id)
                .copied()
                .unwrap_or(0);
            let better = match best {
                None => true,
                Some((_, b_cnt, b_aload, b_free, b_dist)) => {
                    eff_cnt < b_cnt
                        || (eff_cnt == b_cnt && a_load < b_aload)
                        || (eff_cnt == b_cnt
                            && a_load == b_aload
                            && (eff_free > b_free + 1.0
                                || ((eff_free - b_free).abs() <= 1.0 && dist_ahead < b_dist)))
                }
            };
            if better {
                best = Some((ti, eff_cnt, a_load, eff_free, dist_ahead));
            }
        }
        best.map(|(ti, _, _, _, _)| ti)
    }

    fn find_alternative_open_target(
        &self,
        from_ci: usize,
        veh_s: f64,
        model_path: &str,
        veh_len: f64,
        exclude_veh_idx: usize,
        avail: &LinkTargetAvailability,
        prio_compiled: &[(CompiledPoly, &[(f64, f64, f64)])],
    ) -> Option<Option<usize>> {
        // First check if there is an open compatible branch BEHIND `veh_s` on the SAME corridor
        for ti in 0..self.targets.len() {
            if let Some(br) = self.target_branch_for_corridor(from_ci, ti)
                && br.branch_s + 1.5 < veh_s
                && self
                    .evaluate_target_candidate(
                        from_ci,
                        ti,
                        0.0,
                        model_path,
                        veh_len,
                        exclude_veh_idx,
                        avail,
                        prio_compiled,
                    )
                    .is_some()
            {
                return Some(None);
            }
        }
        // Otherwise check OTHER corridors for an open compatible target
        let mut best_ci: Option<(usize, usize)> = None;
        for other_ci in 0..self.corridors.len() {
            if other_ci == from_ci {
                continue;
            }
            if let Some(ti) = self.best_target_for_corridor(
                other_ci,
                0.0,
                model_path,
                veh_len,
                exclude_veh_idx,
                avail,
                prio_compiled,
            ) {
                let queued = self
                    .vehicles
                    .iter()
                    .filter(|v| {
                        !v.reversed
                            && v.stage == (LinkVehicleStage::Corridor { corridor_idx: other_ci })
                    })
                    .count();
                let _ = ti;
                if best_ci.is_none_or(|(_, bq)| queued < bq) {
                    best_ci = Some((other_ci, queued));
                }
            }
        }
        best_ci.map(|(ci, _)| Some(ci))
    }

    fn update_corridor_hints(
        &mut self,
        avail: &LinkTargetAvailability,
        prio_compiled: &[(CompiledPoly, &[(f64, f64, f64)])],
    ) {
        let mut anim_load: HashMap<Uuid, usize> = HashMap::new();
        for s in &avail.slots {
            *anim_load.entry(s.anim_id).or_insert(0) += s.count;
        }
        let mut multi_boarding = self.corridors.len() > 1;
        if !multi_boarding {
            let first_anim = self.targets.first().map(|tgt| tgt.anim_id);
            multi_boarding =
                first_anim.is_some_and(|fa| self.targets.iter().any(|tgt| tgt.anim_id != fa));
        }
        let allow_bridge_queue = !(self.cfg.allow_bidirectional_reroute && multi_boarding);
        let _ = prio_compiled;
        for ci in 0..self.corridors.len() {
            let mut target_hints: Vec<CorridorOpenTargetHint> = Vec::new();
            for ti in 0..self.targets.len() {
                let Some(br) = self.target_branch_for_corridor(ci, ti) else {
                    continue;
                };
                let t = &self.targets[ti];
                let slot = avail
                    .slots
                    .iter()
                    .find(|s| s.anim_id == t.anim_id && s.wait_idx == t.wait_idx);
                if let Some(sl) = slot {
                    let mut inflight_m = 0.0;
                    for v in &self.vehicles {
                        match v.stage {
                            LinkVehicleStage::ExitBridge { target_idx, .. } if target_idx == ti => {
                                inflight_m += v.length_m + self.cfg.min_safe_gap_m;
                            }
                            LinkVehicleStage::Corridor { corridor_idx }
                                if corridor_idx == ci && v.assigned_target == Some(ti) =>
                            {
                                inflight_m += v.length_m + self.cfg.min_safe_gap_m;
                            }
                            _ => {}
                        }
                    }
                    let br_usable = if allow_bridge_queue {
                        br.bridge
                            .as_ref()
                            .map(|b| (b.total_len - 2.0).max(0.0))
                            .unwrap_or(0.0)
                    } else {
                        0.0
                    };
                    let is_open = (sl.free_m + br_usable) - inflight_m
                        >= 2.2 + self.cfg.min_safe_gap_m;
                    let allowed_paths = avail
                        .allowed_rules
                        .iter()
                        .find(|(id, _)| *id == t.anim_id)
                        .map(|(_, p)| p.clone())
                        .unwrap_or_default();
                    let (special_paths, has_split) = avail
                        .special_rules
                        .iter()
                        .find(|(id, _, _)| *id == t.anim_id)
                        .map(|(_, p, s)| (p.clone(), *s))
                        .unwrap_or_else(|| (Vec::new(), false));
                    let aload = anim_load.get(&t.anim_id).copied().unwrap_or(0);
                    target_hints.push(CorridorOpenTargetHint {
                        is_special: t.is_special,
                        allowed_paths,
                        special_paths,
                        has_split,
                        anim_load: aload,
                        is_open,
                    });
                }
            }
            if let Some(h) = self.corridor_hints.get_mut(ci) {
                h.targets = target_hints;
                h.initialized = true;
            }
        }
    }

    fn step(
        &mut self,
        dt: f64,
        target_avail: Option<&LinkTargetAvailability>,
        priority_lanes: &[PriorityLaneSnapshot],
    ) {
        let gap = self.cfg.min_safe_gap_m;
        let max_accel = 4.5_f64;
        let max_decel = 9.5_f64;
        let cruise = self.cfg.cruise_speed_mps;

        for cd in &mut self.uturn_cooldown {
            *cd = (*cd - dt).max(0.0);
        }

        // Precompile priority lane polylines for GateToBoarding crossing checks
        let prio_compiled: Vec<(CompiledPoly, &[(f64, f64, f64)])> =
            if self.cfg.mode == TrafficLinkMode::GateToBoarding && !priority_lanes.is_empty() {
                priority_lanes
                    .iter()
                    .filter_map(|p| {
                        Some((CompiledPoly::build(p.pts.clone())?, p.vehicles.as_slice()))
                    })
                    .collect()
            } else {
                Vec::new()
            };

        let n = self.vehicles.len();
        let mut target_speeds = vec![cruise; n];
        let mut crossing_stop_s: Vec<Option<f64>> = vec![None; n];
        let mut chosen_targets: Vec<Option<usize>> = vec![None; n];
        let mut yielding_flags = vec![false; n];
        let mut waiting_slot_flags = vec![false; n];
        let mut next_target_lat: Vec<f64> = self.vehicles.iter().map(|v| v.target_lateral_offset).collect();

        // Pre-pass: assign GateToBoarding Corridor targets (front-to-back) so car-following
        // & bypass logic immediately know which vehicles are waiting on a full special/regular lane!
        if self.cfg.mode == TrafficLinkMode::GateToBoarding {
            let mut cor_forward: Vec<usize> = (0..n)
                .filter(|&i| {
                    !self.vehicles[i].reversed
                        && matches!(self.vehicles[i].stage, LinkVehicleStage::Corridor { .. })
                })
                .collect();
            cor_forward.sort_by(|&a, &b| {
                self.vehicles[b]
                    .s
                    .partial_cmp(&self.vehicles[a].s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            for i in cor_forward {
                let v = &self.vehicles[i];
                let LinkVehicleStage::Corridor { corridor_idx } = v.stage else {
                    continue;
                };
                let chosen = target_avail.and_then(|av| {
                    if let Some(prev_ti) = v.assigned_target
                        && self
                            .evaluate_target_candidate(
                                corridor_idx,
                                prev_ti,
                                v.s,
                                &v.entry.model_path,
                                v.length_m,
                                i,
                                av,
                                &prio_compiled,
                            )
                            .is_some()
                    {
                        return Some(prev_ti);
                    }
                    self.best_target_for_corridor(
                        corridor_idx,
                        v.s,
                        &v.entry.model_path,
                        v.length_m,
                        i,
                        av,
                        &prio_compiled,
                    )
                });
                chosen_targets[i] = chosen;
                if chosen.is_none() {
                    waiting_slot_flags[i] = true;
                }
            }

            // Back-to-front U-turn trigger when queued on a full Boarding corridor while another
            // Boarding corridor/branch has open space!
            if self.cfg.allow_bidirectional_reroute && let Some(av) = target_avail {
                for ci in 0..self.corridors.len() {
                    if self.uturn_cooldown.get(ci).copied().unwrap_or(0.0) > 0.0 {
                        continue;
                    }
                    let mut fwd_on_ci: Vec<usize> = (0..n)
                        .filter(|&i| {
                            !self.vehicles[i].reversed
                                && self.vehicles[i].stage
                                    == (LinkVehicleStage::Corridor { corridor_idx: ci })
                        })
                        .collect();
                    fwd_on_ci.sort_by(|&a, &b| {
                        self.vehicles[a]
                            .s
                            .partial_cmp(&self.vehicles[b].s)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });
                    // Check the rearmost forward vehicle in a queued cluster (`waiting_slot` OR
                    // stopped behind a `waiting_slot` vehicle ahead with no valid target).
                    let any_waiting_ahead = fwd_on_ci.iter().any(|&idx| waiting_slot_flags[idx]);
                    if !any_waiting_ahead {
                        continue;
                    }
                    // Check from rearmost forward vehicle toward front: the first stopped vehicle
                    // that has an open compatible alternative Boarding U-turns into the return lane.
                    for &cand_idx in &fwd_on_ci {
                        let rv = &self.vehicles[cand_idx];
                        if rv.speed < 1.2 && chosen_targets[cand_idx].is_none() {
                            if let Some(alt_cor) = self.find_alternative_open_target(
                                ci,
                                rv.s,
                                &rv.entry.model_path,
                                rv.length_m,
                                cand_idx,
                                av,
                                &prio_compiled,
                            ) {
                                let rev_lane_clear = self.vehicles.iter().all(|o| {
                                    if !o.reversed
                                        || o.stage != (LinkVehicleStage::Corridor { corridor_idx: ci })
                                    {
                                        return true;
                                    }
                                    (o.s - rv.s).abs() > (rv.length_m + o.length_m) * 0.5 + gap + 1.5
                                });
                                if rev_lane_clear {
                                    self.vehicles[cand_idx].reversed = true;
                                    self.vehicles[cand_idx].assigned_target = None;
                                    self.vehicles[cand_idx].speed = 0.0;
                                    self.vehicles[cand_idx].target_lateral_offset = 3.6;
                                    self.vehicles[cand_idx].return_target_corridor = alt_cor;
                                    waiting_slot_flags[cand_idx] = false;
                                    next_target_lat[cand_idx] = 3.6;
                                    if let Some(cd) = self.uturn_cooldown.get_mut(ci) {
                                        *cd = 0.50;
                                    }
                                }
                                // Preserve strict back-to-front U-turn order among eligible vehicles:
                                // if the rearmost eligible vehicle is momentarily waiting for `rev_lane_clear`,
                                // do not let a vehicle further ahead cut in front of it!
                                break;
                            }
                        }
                    }
                }
            }
        }

        for i in 0..n {
            let v = &self.vehicles[i];
            let Some(poly) = self.poly_for_stage(v.stage) else {
                target_speeds[i] = 0.0;
                continue;
            };
            let lane_len = poly.total_len;
            let mut desired = cruise;
            let mut min_headway = f64::INFINITY;
            let mut leader_speed = desired;

            // Bypass decision for forward Corridor vehicles with an open target catching a stopped
            // `waiting_slot` vehicle (e.g., Motorbike stopped on full Special lane while Regular lanes are empty!).
            if self.cfg.mode == TrafficLinkMode::GateToBoarding
                && !v.reversed
                && let LinkVehicleStage::Corridor { corridor_idx } = v.stage
            {
                if chosen_targets[i].is_some() {
                    let blocked_ahead_in_main = (0..n).any(|j| {
                        if i == j {
                            return false;
                        }
                        let o = &self.vehicles[j];
                        !o.reversed
                            && o.stage == (LinkVehicleStage::Corridor { corridor_idx })
                            && o.lateral_offset.abs() < 1.35
                            && o.s > v.s
                            && (o.s - v.s) < 22.0
                            && (waiting_slot_flags[j]
                                || (o.speed < 0.6 && chosen_targets[j].is_none()))
                    });
                    if blocked_ahead_in_main {
                        next_target_lat[i] = -2.8;
                    } else if v.lateral_offset < -0.1 {
                        let still_passing = (0..n).any(|j| {
                            if i == j {
                                return false;
                            }
                            let o = &self.vehicles[j];
                            !o.reversed
                                && o.stage == (LinkVehicleStage::Corridor { corridor_idx })
                                && o.lateral_offset.abs() < 1.35
                                && (o.s - v.s) > -4.5
                                && (o.s - v.s) < 10.0
                                && (waiting_slot_flags[j] || o.speed < 0.6)
                        });
                        if !still_passing {
                            next_target_lat[i] = 0.0;
                        }
                    }
                } else if v.lateral_offset < -0.1 {
                    next_target_lat[i] = 0.0;
                }
            }

            // (1) Same-stage car-following (lateral-band & direction aware)
            for j in 0..n {
                if i == j {
                    continue;
                }
                let other = &self.vehicles[j];
                if other.stage != v.stage || other.reversed != v.reversed {
                    continue;
                }
                if matches!(v.stage, LinkVehicleStage::Corridor { .. })
                    && (other.lateral_offset - v.lateral_offset).abs() >= 1.35
                    && (other.target_lateral_offset - next_target_lat[i]).abs() >= 1.35
                {
                    continue;
                }
                let bumper_gap = if v.reversed {
                    if other.s >= v.s {
                        continue;
                    }
                    (v.s - 0.5 * v.length_m) - (other.s + 0.5 * other.length_m)
                } else {
                    if other.s <= v.s {
                        continue;
                    }
                    (other.s - 0.5 * other.length_m) - (v.s + 0.5 * v.length_m)
                };
                if bumper_gap < min_headway {
                    min_headway = bumper_gap;
                    leader_speed = other.speed;
                }
            }

            // (2) EntryBridge -> Corridor merge (at exact `join_s`!) & sibling zipper priority
            if let LinkVehicleStage::EntryBridge {
                source_idx,
                corridor_idx,
            } = v.stage
            {
                let join_s = self
                    .sources
                    .get(source_idx)
                    .and_then(|s| s.candidates.iter().find(|c| c.corridor_idx == corridor_idx))
                    .map(|c| c.join_s)
                    .unwrap_or(0.0);
                let dist_to_cor = lane_len - (v.s + 0.5 * v.length_m);
                for j in 0..n {
                    if i == j {
                        continue;
                    }
                    let other = &self.vehicles[j];
                    match other.stage {
                        LinkVehicleStage::Corridor { corridor_idx: o_ci }
                            if o_ci == corridor_idx =>
                        {
                            let o_rear = other.s - 0.5 * other.length_m;
                            let o_front = other.s + 0.5 * other.length_m;
                            if o_front > join_s - 0.5 * v.length_m - gap && o_rear < join_s {
                                // A corridor car is currently passing across our merge point `join_s`!
                                let bumper_gap = dist_to_cor - 0.4;
                                if bumper_gap < min_headway {
                                    min_headway = bumper_gap;
                                    leader_speed = 0.0;
                                }
                            } else if o_rear >= join_s {
                                let bumper_gap = dist_to_cor + (o_rear - join_s);
                                if bumper_gap < min_headway {
                                    min_headway = bumper_gap;
                                    leader_speed = other.speed;
                                }
                            }
                        }
                        LinkVehicleStage::EntryBridge {
                            source_idx: o_si,
                            corridor_idx: o_ci,
                        } if o_ci == corridor_idx && o_si != source_idx => {
                            let o_join_s = self
                                .sources
                                .get(o_si)
                                .and_then(|s| s.candidates.iter().find(|c| c.corridor_idx == o_ci))
                                .map(|c| c.join_s)
                                .unwrap_or(0.0);
                            if (o_join_s - join_s).abs() > 6.0 {
                                continue;
                            }
                            let Some(o_poly) = self.poly_for_stage(other.stage) else {
                                continue;
                            };
                            let rem_v = lane_len - v.s;
                            let rem_o = o_poly.total_len - other.s;
                            let other_has_prio = rem_o < rem_v - 0.15
                                || ((rem_o - rem_v).abs() <= 0.15
                                    && (o_si < source_idx
                                        || (o_si == source_idx && other.id < v.id)));
                            if other_has_prio {
                                let merge_gap =
                                    (rem_v - rem_o) - 0.5 * (v.length_m + other.length_m);
                                if merge_gap < min_headway {
                                    min_headway = merge_gap;
                                    leader_speed = other.speed;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }

            // (2c) Sibling ExitBridge 2D spatial car-following (vehicles fanning to different Blue lanes
            //      share the same throat & crossing box, so they MUST queue single-file!)
            if let LinkVehicleStage::ExitBridge {
                corridor_idx,
                target_idx,
            } = v.stage
            {
                let p_v = poly.sample(v.s);
                for j in 0..n {
                    if i == j {
                        continue;
                    }
                    let other = &self.vehicles[j];
                    let LinkVehicleStage::ExitBridge {
                        corridor_idx: o_ci,
                        target_idx: o_ti,
                    } = other.stage
                    else {
                        continue;
                    };
                    if o_ci != corridor_idx || o_ti == target_idx {
                        continue;
                    }
                    // Never let a stopped vehicle waiting for its own category (e.g. Motorbike on
                    // full Special ExitBridge) freeze a moving vehicle on a different category branch!
                    if self.targets[o_ti].is_special != self.targets[target_idx].is_special
                        && other.speed < 0.25
                    {
                        continue;
                    }
                    let Some(o_poly) = self.poly_for_stage(other.stage) else {
                        continue;
                    };
                    let p_o = o_poly.sample(other.s);
                    let dx = p_o.x - p_v.x;
                    let dz = p_o.z - p_v.z;
                    let fwd = dx * p_v.fx + dz * p_v.fz;
                    let across = (dx * (-p_v.fz) + dz * p_v.fx).abs();
                    if across < 2.5 {
                        let other_ahead = fwd > 0.15
                            || (fwd.abs() <= 0.15
                                && (other.s > v.s + 0.05
                                    || ((other.s - v.s).abs() <= 0.05
                                        && (o_ti < target_idx
                                            || (o_ti == target_idx && other.id < v.id)))));
                        if other_ahead {
                            let bumper_gap = fwd - 0.5 * (v.length_m + other.length_m);
                            if bumper_gap < min_headway {
                                min_headway = bumper_gap;
                                leader_speed = other.speed;
                            }
                        }
                    }
                }
            }

            // (2d) ExitBridge -> Target Blue Waiting Lane look-ahead (smoothly brake & queue on ExitBridge
            //      when the destination Blue waiting lane fills up instead of dropping vehicles!)
            if let LinkVehicleStage::ExitBridge { target_idx, .. } = v.stage
                && let Some(t) = self.targets.get(target_idx)
                && let Some(av) = target_avail
                && let Some(slot) = av
                    .slots
                    .iter()
                    .find(|s| s.anim_id == t.anim_id && s.wait_idx == t.wait_idx)
            {
                let mut pending_m = 0.0_f64;
                for d in &self.pending_deliveries {
                    if d.target_anim_id == t.anim_id && d.wait_idx == t.wait_idx {
                        pending_m += d.entry.length_m.clamp(1.2, 24.0) + gap;
                    }
                }
                let rem_wait_free = slot.free_m - pending_m;
                let dist_to_wait_start = lane_len - (v.s + 0.5 * v.length_m);
                let bumper_gap = dist_to_wait_start + rem_wait_free;
                if bumper_gap < min_headway {
                    min_headway = bumper_gap;
                    leader_speed = 0.0;
                }
            }

            // (3) GateToBoarding Corridor -> sticky target assignment & mid-corridor branch selection
            if self.cfg.mode == TrafficLinkMode::GateToBoarding
                && !v.reversed
                && let LinkVehicleStage::Corridor { corridor_idx } = v.stage
            {
                let chosen = chosen_targets[i];
                if let Some(target_idx) = chosen
                    && let Some(br_info) = self.target_branch_for_corridor(corridor_idx, target_idx)
                {
                    let my_branch_s = br_info.branch_s;
                    let dist_to_branch = my_branch_s - (v.s + 0.5 * v.length_m);
                    // Look-ahead into ExitBridges peeling off at THIS same branch junction!
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        if let LinkVehicleStage::ExitBridge {
                            corridor_idx: o_ci,
                            target_idx: o_ti,
                        } = other.stage
                            && o_ci == corridor_idx
                        {
                            if self.targets[o_ti].is_special != self.targets[target_idx].is_special
                                && other.speed < 0.25
                            {
                                continue;
                            }
                            let o_branch_s = self
                                .target_branch_for_corridor(o_ci, o_ti)
                                .map(|b| b.branch_s)
                                .unwrap_or(lane_len);
                            if (o_branch_s - my_branch_s).abs() <= 6.0 {
                                let bumper_gap =
                                    dist_to_branch + (other.s - 0.5 * other.length_m);
                                if bumper_gap < min_headway {
                                    min_headway = bumper_gap;
                                    leader_speed = other.speed;
                                }
                            }
                        }
                    }
                } else {
                    waiting_slot_flags[i] = true;
                    let dist = lane_len - (v.s + 0.5 * v.length_m);
                    if dist <= 0.08 {
                        desired = 0.0;
                    } else {
                        desired = desired.min((2.0 * 4.2 * dist).sqrt());
                    }
                }
            }
            if self.cfg.mode == TrafficLinkMode::UnloadMerge
                && self.external_unload_sink
                && self.external_unload_sink_blocked
                && matches!(v.stage, LinkVehicleStage::Corridor { .. })
            {
                waiting_slot_flags[i] = true;
                let dist = lane_len - (v.s + 0.5 * v.length_m);
                if dist <= 0.08 {
                    desired = 0.0;
                } else {
                    desired = desired.min((2.0 * 4.2 * dist).sqrt());
                }
            }

            // (4) Crossing Yield Check: GateToBoarding MUST yield to Unload / UnloadMerge!
            if !prio_compiled.is_empty() {
                let veh_front = v.s + 0.5 * v.length_m;
                for (prio_poly, prio_vehs) in &prio_compiled {
                    if prio_vehs.is_empty() {
                        continue;
                    }
                    let crossings = poly_crossings_xz(poly, prio_poly);
                    for (gate_s, prio_s) in crossings {
                        // Only yield if vehicle has NOT already entered the crossing box!
                        let stop_line = (gate_s - 2.6).max(0.0);
                        if veh_front > gate_s - 0.3 {
                            continue;
                        }
                        let prio_busy = prio_vehs.iter().any(|&(ps, plen, pspeed)| {
                            let approach_m = (pspeed * 2.2 + 7.5).max(self.cfg.crossing_yield_margin_m);
                            let clear_m = 0.5 * plen + 3.2;
                            ps >= prio_s - approach_m && ps <= prio_s + clear_m
                        });
                        if prio_busy {
                            yielding_flags[i] = true;
                            let dist = stop_line - veh_front;
                            if dist <= 0.08 {
                                desired = 0.0;
                            } else {
                                desired = desired.min((2.0 * 4.8 * dist).sqrt());
                            }
                            let max_center_s = (stop_line - 0.5 * v.length_m).max(0.0);
                            crossing_stop_s[i] = Some(
                                crossing_stop_s[i]
                                    .map(|cur| cur.min(max_center_s))
                                    .unwrap_or(max_center_s),
                            );
                        }
                    }
                }
            }

            // Apply car-following spacing
            if min_headway.is_finite() {
                let effective = min_headway - gap;
                if effective <= 0.05 {
                    desired = 0.0;
                } else {
                    let safe_v = (2.0 * 4.0 * effective + leader_speed * leader_speed * 0.45)
                        .max(0.0)
                        .sqrt();
                    desired = desired.min(safe_v);
                }
            }

            target_speeds[i] = desired.max(0.0);
        }

        let mut to_remove: Vec<(usize, Option<usize>)> = Vec::new();
        let mut reserved_delivery_m: Vec<(Uuid, usize, f64)> = Vec::new();
        let mut emitted_unload_this_tick = false;
        for i in 0..n {
            let target_v = target_speeds[i];
            let lane_len = self
                .poly_for_stage(self.vehicles[i].stage)
                .map(|p| p.total_len)
                .unwrap_or(1.0);
            let veh_len = self.vehicles[i].length_m;
            let exit_dest_accepts = match self.vehicles[i].stage {
                LinkVehicleStage::ExitBridge { target_idx, .. } => {
                    if let Some(t) = self.targets.get(target_idx)
                        && let Some(av) = target_avail
                        && let Some(slot) = av
                            .slots
                            .iter()
                            .find(|s| s.anim_id == t.anim_id && s.wait_idx == t.wait_idx)
                    {
                        let already: f64 = self
                            .pending_deliveries
                            .iter()
                            .filter(|d| d.target_anim_id == t.anim_id && d.wait_idx == t.wait_idx)
                            .map(|d| d.entry.length_m.clamp(1.2, 24.0) + gap)
                            .sum::<f64>()
                            + reserved_delivery_m
                                .iter()
                                .filter(|(aid, wi, _)| *aid == t.anim_id && *wi == t.wait_idx)
                                .map(|(_, _, m)| *m)
                                .sum::<f64>();
                        (slot.free_m - already) >= 0.5 * veh_len + gap
                    } else {
                        false
                    }
                }
                _ => true,
            };
            let cor_entry_ok = match self.vehicles[i].stage {
                LinkVehicleStage::EntryBridge {
                    source_idx,
                    corridor_idx,
                } => {
                    let join_s = self
                        .sources
                        .get(source_idx)
                        .and_then(|s| s.candidates.iter().find(|c| c.corridor_idx == corridor_idx))
                        .map(|c| c.join_s)
                        .unwrap_or(0.0);
                    self.corridor_join_is_clear(corridor_idx, join_s, veh_len)
                }
                _ => true,
            };
            let target_branch_s = match (self.vehicles[i].stage, chosen_targets[i]) {
                (LinkVehicleStage::Corridor { corridor_idx }, Some(ti)) => self
                    .target_branch_for_corridor(corridor_idx, ti)
                    .map(|b| b.branch_s)
                    .unwrap_or(lane_len),
                _ => lane_len,
            };
            let exit_throat_ok = match self.vehicles[i].stage {
                LinkVehicleStage::Corridor { corridor_idx } => {
                    self.exit_bridge_throat_clear(corridor_idx, target_branch_s, veh_len)
                }
                _ => true,
            };
            let target_has_bridge = match (self.vehicles[i].stage, chosen_targets[i]) {
                (LinkVehicleStage::Corridor { corridor_idx }, Some(ti)) => self
                    .target_branch_for_corridor(corridor_idx, ti)
                    .is_some_and(|b| b.bridge.is_some()),
                _ => false,
            };
            let entry_join_s = match self.vehicles[i].stage {
                LinkVehicleStage::EntryBridge {
                    source_idx,
                    corridor_idx,
                } => self
                    .sources
                    .get(source_idx)
                    .and_then(|s| s.candidates.iter().find(|c| c.corridor_idx == corridor_idx))
                    .map(|c| c.join_s)
                    .unwrap_or(0.0),
                _ => 0.0,
            };

            let v = &mut self.vehicles[i];
            if matches!(v.stage, LinkVehicleStage::Corridor { .. }) && !v.reversed {
                v.assigned_target = chosen_targets[i];
            }
            v.target_lateral_offset = next_target_lat[i];
            let lat_diff = v.target_lateral_offset - v.lateral_offset;
            let lat_step = 3.2 * dt;
            if lat_diff.abs() <= lat_step {
                v.lateral_offset = v.target_lateral_offset;
            } else {
                v.lateral_offset += lat_diff.signum() * lat_step;
            }
            v.yielding = yielding_flags[i];
            v.waiting_slot = waiting_slot_flags[i];
            if target_v > v.speed {
                v.speed = (v.speed + max_accel * dt).min(target_v);
            } else {
                v.speed = (v.speed - max_decel * dt).max(target_v);
            }
            if v.reversed {
                v.s -= v.speed * dt;
            } else {
                v.s += v.speed * dt;
            }

            if let Some(stop_c) = crossing_stop_s[i]
                && !v.reversed
                && v.s > stop_c
            {
                v.s = stop_c;
                v.speed = 0.0;
            }

            let stage_now = v.stage;
            let veh_model_path = if matches!(stage_now, LinkVehicleStage::Corridor { .. })
                && v.reversed
                && v.return_target_corridor.is_none()
            {
                Some(v.entry.model_path.clone())
            } else {
                None
            };

            match stage_now {
                LinkVehicleStage::EntryBridge { corridor_idx, .. } => {
                    let v = &mut self.vehicles[i];
                    if v.s >= lane_len {
                        if cor_entry_ok {
                            v.stage = LinkVehicleStage::Corridor { corridor_idx };
                            v.s = (entry_join_s + (v.s - lane_len)).max(0.0);
                        } else {
                            v.s = lane_len;
                            v.speed = 0.0;
                        }
                    }
                }
                LinkVehicleStage::ReturnBridge { to_ci, .. } => {
                    let to_join = self.corridor_return_s.get(to_ci).copied().unwrap_or(0.0);
                    let v = &mut self.vehicles[i];
                    if v.s >= lane_len {
                        let overflow = (v.s - lane_len).max(0.0);
                        v.stage = LinkVehicleStage::Corridor {
                            corridor_idx: to_ci,
                        };
                        v.s = to_join + overflow;
                        v.reversed = false;
                        v.lateral_offset = 0.0;
                        v.target_lateral_offset = 0.0;
                        v.return_target_corridor = None;
                    }
                }
                LinkVehicleStage::Corridor { corridor_idx } => match self.cfg.mode {
                    TrafficLinkMode::UnloadMerge => {
                        let v = &mut self.vehicles[i];
                        if self.external_unload_sink
                            && (self.external_unload_sink_blocked || emitted_unload_this_tick)
                        {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        } else if v.s >= lane_len {
                            if self.external_unload_sink {
                                emitted_unload_this_tick = true;
                            }
                            to_remove.push((i, None));
                        }
                    }
                    TrafficLinkMode::GateToBoarding => {
                        let v_reversed = self.vehicles[i].reversed;
                        let v_ret_cor = self.vehicles[i].return_target_corridor;
                        if v_reversed {
                            match v_ret_cor {
                                None => {
                                    // Returning on the SAME corridor toward an open branch behind us
                                    let mut matched_ti: Option<(usize, f64, bool)> = None;
                                    if let Some(av) = target_avail
                                        && let Some(ref mpath) = veh_model_path
                                        && let Some(ti) = self.best_target_for_corridor(
                                            corridor_idx,
                                            0.0,
                                            mpath,
                                            veh_len,
                                            i,
                                            av,
                                            &prio_compiled,
                                        )
                                        && let Some(br) =
                                            self.target_branch_for_corridor(corridor_idx, ti)
                                    {
                                        matched_ti =
                                            Some((ti, br.branch_s, br.bridge.is_some()));
                                    }
                                    let v = &mut self.vehicles[i];
                                    if let Some((ti, br_s, has_br)) = matched_ti
                                        && v.s <= br_s + 0.8
                                    {
                                        v.reversed = false;
                                        v.lateral_offset = 0.0;
                                        v.target_lateral_offset = 0.0;
                                        if has_br {
                                            v.stage = LinkVehicleStage::ExitBridge {
                                                corridor_idx,
                                                target_idx: ti,
                                            };
                                            v.s = 0.0;
                                        } else {
                                            to_remove.push((i, Some(ti)));
                                        }
                                    } else if v.s < 0.0 {
                                        v.s = 0.0;
                                        v.speed = 0.0;
                                    }
                                }
                                Some(to_ci) => {
                                    let ret_s = self
                                        .corridor_return_s
                                        .get(corridor_idx)
                                        .copied()
                                        .unwrap_or(0.0);
                                    let n_cor = self.corridors.len();
                                    let has_ret_br = self
                                        .return_bridges
                                        .get(corridor_idx * n_cor + to_ci)
                                        .and_then(|o| o.as_ref())
                                        .is_some();
                                    let to_join =
                                        self.corridor_return_s.get(to_ci).copied().unwrap_or(0.0);
                                    let v = &mut self.vehicles[i];
                                    if v.s <= ret_s + 0.8 {
                                        if has_ret_br {
                                            v.stage = LinkVehicleStage::ReturnBridge {
                                                from_ci: corridor_idx,
                                                to_ci,
                                            };
                                            v.s = 0.0;
                                        } else {
                                            v.stage = LinkVehicleStage::Corridor {
                                                corridor_idx: to_ci,
                                            };
                                            v.s = to_join;
                                        }
                                        v.reversed = false;
                                        v.lateral_offset = 0.0;
                                        v.target_lateral_offset = 0.0;
                                        v.return_target_corridor = None;
                                    }
                                }
                            }
                        } else if let Some(target_idx) = chosen_targets[i] {
                            let v = &mut self.vehicles[i];
                            if v.s >= target_branch_s {
                                if exit_throat_ok {
                                    let overflow = (v.s - target_branch_s).max(0.0);
                                    if target_has_bridge {
                                        v.stage = LinkVehicleStage::ExitBridge {
                                            corridor_idx,
                                            target_idx,
                                        };
                                        v.s = overflow;
                                        v.lateral_offset = 0.0;
                                        v.target_lateral_offset = 0.0;
                                    } else {
                                        to_remove.push((i, Some(target_idx)));
                                    }
                                } else {
                                    let max_s = (target_branch_s - 0.5 * v.length_m).max(0.0);
                                    if v.s > max_s {
                                        v.s = max_s;
                                        v.speed = 0.0;
                                    }
                                }
                            }
                        } else {
                            let v = &mut self.vehicles[i];
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        }
                    }
                },
                LinkVehicleStage::ExitBridge { target_idx, .. } => {
                    let v = &mut self.vehicles[i];
                    if v.s >= lane_len {
                        if exit_dest_accepts {
                            if let Some(t) = self.targets.get(target_idx) {
                                reserved_delivery_m.push((
                                    t.anim_id,
                                    t.wait_idx,
                                    v.length_m + gap,
                                ));
                            }
                            to_remove.push((i, Some(target_idx)));
                        } else {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                            }
                            v.speed = 0.0;
                        }
                    }
                }
            }
        }

        let mut deliveries_rev = Vec::new();
        for (idx, delivered_target) in to_remove.into_iter().rev() {
            let lane_len = self
                .poly_for_stage(self.vehicles[idx].stage)
                .map(|p| p.total_len)
                .unwrap_or(0.0);
            let removed = self.vehicles.swap_remove(idx);
            self.total_transferred = self.total_transferred.saturating_add(1);
            if self.cfg.mode == TrafficLinkMode::UnloadMerge && self.external_unload_sink {
                self.pending_unload_handoffs.push(LinkUnloadHandoffVehicle {
                    entry: removed.entry,
                    speed: removed.speed,
                    overflow_s: (removed.s - lane_len).max(0.0),
                });
            } else if let Some(ti) = delivered_target
                && let Some(t) = self.targets.get(ti)
            {
                deliveries_rev.push(LinkDeliveredVehicle {
                    target_anim_id: t.anim_id,
                    wait_idx: t.wait_idx,
                    entry: removed.entry,
                    speed: removed.speed,
                    overflow_s: (removed.s - lane_len).max(0.0),
                });
            }
        }
        for d in deliveries_rev.into_iter().rev() {
            self.pending_deliveries.push(d);
        }

        self.enforce_non_overlap();
        if let Some(av) = target_avail {
            self.update_corridor_hints(av, &prio_compiled);
        }
        self.update_gate_hold_latches();
    }

    fn enforce_non_overlap(&mut self) {
        let gap = self.cfg.min_safe_gap_m * 0.85;
        let mut groups: Vec<(LinkVehicleStage, bool, i8)> = Vec::new();
        for v in &self.vehicles {
            let band = if matches!(v.stage, LinkVehicleStage::Corridor { .. }) {
                if v.lateral_offset < -1.35 {
                    -1
                } else if v.lateral_offset > 1.35 {
                    1
                } else {
                    0
                }
            } else {
                0
            };
            let key = (v.stage, v.reversed, band);
            if !groups.contains(&key) {
                groups.push(key);
            }
        }
        for (stage, is_rev, band) in groups {
            let mut idxs: Vec<usize> = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| {
                    let v_band = if matches!(v.stage, LinkVehicleStage::Corridor { .. }) {
                        if v.lateral_offset < -1.35 {
                            -1
                        } else if v.lateral_offset > 1.35 {
                            1
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    v.stage == stage && v.reversed == is_rev && v_band == band
                })
                .map(|(i, _)| i)
                .collect();
            if idxs.len() < 2 {
                continue;
            }
            if is_rev {
                idxs.sort_by(|&a, &b| {
                    self.vehicles[a]
                        .s
                        .partial_cmp(&self.vehicles[b].s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                for pair in idxs.windows(2) {
                    let lead = pair[0];
                    let fol = pair[1];
                    let min_center_dist =
                        0.5 * (self.vehicles[lead].length_m + self.vehicles[fol].length_m) + gap;
                    let min_s = self.vehicles[lead].s + min_center_dist;
                    if self.vehicles[fol].s < min_s {
                        self.vehicles[fol].s = min_s;
                        self.vehicles[fol].speed =
                            self.vehicles[fol].speed.min(self.vehicles[lead].speed);
                    }
                }
            } else {
                idxs.sort_by(|&a, &b| {
                    self.vehicles[b]
                        .s
                        .partial_cmp(&self.vehicles[a].s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                });
                for pair in idxs.windows(2) {
                    let lead = pair[0];
                    let fol = pair[1];
                    let min_center_dist =
                        0.5 * (self.vehicles[lead].length_m + self.vehicles[fol].length_m) + gap;
                    let max_s = self.vehicles[lead].s - min_center_dist;
                    if self.vehicles[fol].s > max_s {
                        self.vehicles[fol].s = max_s.max(0.0);
                        self.vehicles[fol].speed =
                            self.vehicles[fol].speed.min(self.vehicles[lead].speed);
                    }
                }
            }
        }

        // Cross-branch spatial anti-overlap for sibling ExitBridges leaving the same corridor
        for ci in 0..self.corridors.len() {
            let mut idxs: Vec<usize> = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| {
                    matches!(
                        v.stage,
                        LinkVehicleStage::ExitBridge {
                            corridor_idx, ..
                        } if corridor_idx == ci
                    )
                })
                .map(|(i, _)| i)
                .collect();
            if idxs.len() < 2 {
                continue;
            }
            idxs.sort_by(|&a, &b| {
                self.vehicles[b]
                    .s
                    .partial_cmp(&self.vehicles[a].s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            for k in 0..idxs.len() {
                let lead = idxs[k];
                let Some(lead_pt) = self
                    .poly_for_stage(self.vehicles[lead].stage)
                    .map(|p| p.sample(self.vehicles[lead].s))
                else {
                    continue;
                };
                for &fol in &idxs[(k + 1)..] {
                    if self.vehicles[fol].stage == self.vehicles[lead].stage {
                        continue;
                    }
                    let Some(fol_pt) = self
                        .poly_for_stage(self.vehicles[fol].stage)
                        .map(|p| p.sample(self.vehicles[fol].s))
                    else {
                        continue;
                    };
                    let dx = lead_pt.x - fol_pt.x;
                    let dz = lead_pt.z - fol_pt.z;
                    let fwd = dx * fol_pt.fx + dz * fol_pt.fz;
                    let across = (dx * (-fol_pt.fz) + dz * fol_pt.fx).abs();
                    let min_center_dist =
                        0.5 * (self.vehicles[lead].length_m + self.vehicles[fol].length_m) + gap;
                    if across < 2.2 && fwd >= -0.5 && fwd < min_center_dist {
                        let push_back = min_center_dist - fwd;
                        self.vehicles[fol].s = (self.vehicles[fol].s - push_back).max(0.0);
                        self.vehicles[fol].speed =
                            self.vehicles[fol].speed.min(self.vehicles[lead].speed);
                    }
                }
            }
        }
    }

    pub fn live_status(&self) -> TrafficLinkLiveStatus {
        TrafficLinkLiveStatus {
            mode: self.cfg.mode,
            active_vehicles: self.vehicles.len(),
            total_transferred: self.total_transferred,
            yielding_at_crossing: self.vehicles.iter().filter(|v| v.yielding).count(),
            waiting_for_slot: self.vehicles.iter().filter(|v| v.waiting_slot).count(),
        }
    }

    pub fn active_poses(&self) -> Vec<TrafficVehiclePose> {
        let mut out = Vec::with_capacity(self.vehicles.len());
        let alpha = self.render_alpha_sec;
        for v in &self.vehicles {
            let Some(poly) = self.poly_for_stage(v.stage) else {
                continue;
            };
            let extrap_s = if v.reversed {
                (v.s - v.speed * alpha).clamp(0.0, poly.total_len)
            } else {
                (v.s + v.speed * alpha).clamp(0.0, poly.total_len)
            };
            let sample = poly.sample(extrap_s);
            let right_x = -sample.fz;
            let right_z = sample.fx;
            let px = sample.x + right_x * v.lateral_offset;
            let pz = sample.z + right_z * v.lateral_offset;
            let (fx, fz) = if v.reversed {
                (-sample.fx, -sample.fz)
            } else {
                (sample.fx, sample.fz)
            };
            let yaw_deg = fx.atan2(fz).to_degrees() + v.entry.rot_y_offset_deg;
            let fade_scale = match (self.cfg.mode, v.stage) {
                (TrafficLinkMode::UnloadMerge, LinkVehicleStage::Corridor { .. })
                    if !self.external_unload_sink =>
                {
                    let rem = poly.total_len - extrap_s;
                    (rem / 2.2).clamp(0.0, 1.0) as f32
                }
                _ => 1.0,
            };
            let lane_source_idx = match v.stage {
                LinkVehicleStage::EntryBridge { corridor_idx, .. }
                | LinkVehicleStage::Corridor { corridor_idx }
                | LinkVehicleStage::ExitBridge { corridor_idx, .. } => corridor_idx,
                LinkVehicleStage::ReturnBridge { from_ci, .. } => from_ci,
            };
            let behavior = if v.lateral_offset < -1.0 {
                TrafficBehaviorState::Overtaking
            } else if v.yielding || v.waiting_slot || v.speed < 0.35 {
                TrafficBehaviorState::WaitingSignal
            } else {
                TrafficBehaviorState::Cruising
            };
            out.push(TrafficVehiclePose {
                vehicle_id: v.id,
                lane_source_idx,
                model_path: v.entry.model_path.clone(),
                x: px as f32,
                y: sample.y as f32,
                z: pz as f32,
                rot_y_deg: yaw_deg as f32,
                scale: v.entry.scale as f32,
                fade_scale,
                speed_mps: v.speed as f32,
                behavior,
            });
        }
        out
    }
}
