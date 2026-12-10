//! Free-Flow Overtaking Corridor with Hold/Smooth Exit Control (`traffic_corridor`).
//!
//! Models a multi-lane or single-lane arterial route where:
//! - Vehicles spawn with **randomized speeds** (`min_speed_mps..=max_speed_mps`) and
//!   **overtake** slower vehicles ahead when `allow_overtaking` is enabled.
//! - Can receive vehicles at its start from **`Penghubung Bongkar Kapal`** (`traffic_link`
//!   `UnloadMerge`), or spawn its own vehicles when standalone.
//! - Provides live **Tahan** (`Hold`) and **Lancar** (`Smooth`) operator controls:
//!   - **Tahan**: Holds vehicles at the end of the line for `hold_duration_sec` seconds, then
//!     releases/exits for `release_duration_sec` seconds, repeating continuously.
//!   - **Lancar**: Releases all vehicles continuously at the end of the line without holding.
//! - Can optionally connect its end point to a **`Gate Tiket Pelabuhan`** (`traffic_gate`)
//!   spawn/approach lane (`target_gate_id`). When connected, exiting vehicles transfer into
//!   the gate's spawn lane (with physical backpressure if full); when unconnected, exiting
//!   vehicles fade out and disappear.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::geo::GeoAnchor;
use crate::models::Anim;
use crate::traffic_anim::{
    OvertakeSide, TrafficBehaviorState, TrafficLane, TrafficVehicleEntry, TrafficVehiclePose,
};
use crate::traffic_gate::{
    GateExternalRouteDecision, GateExternalTargetState, check_external_gate_route,
    reserve_external_gate_route,
};

pub const TRAFFIC_CORRIDOR_ANIM_TYPE: &str = "traffic_corridor";

const FIXED_DT: f64 = 1.0 / 30.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorridorFlowMode {
    /// Vehicles flow continuously past the end of the line.
    #[default]
    Smooth,
    /// Vehicles stop at the end of the line for `hold_duration_sec`, then release for `release_duration_sec`.
    Hold,
}

impl CorridorFlowMode {
    pub const ALL: &'static [Self] = &[Self::Smooth, Self::Hold];

    pub fn label(self) -> &'static str {
        match self {
            Self::Smooth => "Lancar",
            Self::Hold => "Tahan",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CorridorLiveAction {
    SetFlowMode {
        mode: CorridorFlowMode,
    },
    SetSpawnPaused {
        paused: bool,
    },
    SetSpawnInterval {
        interval_sec: f64,
    },
    SetSpeedRange {
        min_speed_mps: f64,
        max_speed_mps: f64,
    },
    SetAllowOvertaking {
        allow: bool,
    },
}

fn default_junction_batch_size() -> u32 {
    3
}

fn default_min_speed_mps() -> f64 {
    6.0
}
fn default_max_speed_mps() -> f64 {
    13.5
}
fn default_true() -> bool {
    true
}
fn default_overtake_offset_m() -> f64 {
    3.2
}
fn default_min_safe_gap_m() -> f64 {
    2.2
}
fn default_spawn_interval_sec() -> f64 {
    1.6
}
fn default_max_vehicles_per_lane() -> u32 {
    0
}
fn default_hold_duration_sec() -> f64 {
    5.0
}
fn default_release_duration_sec() -> f64 {
    5.0
}
fn default_seed() -> u64 {
    0x771A_C022_1D04_5EED
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficCorridorConfig {
    #[serde(default)]
    pub lanes: Vec<TrafficLane>,
    #[serde(default)]
    pub vehicle_pool: Vec<TrafficVehicleEntry>,
    #[serde(default = "default_min_speed_mps")]
    pub min_speed_mps: f64,
    #[serde(default = "default_max_speed_mps")]
    pub max_speed_mps: f64,
    #[serde(default = "default_true")]
    pub allow_overtaking: bool,
    #[serde(default)]
    pub overtake_side: OvertakeSide,
    #[serde(default = "default_overtake_offset_m")]
    pub overtake_offset_m: f64,
    #[serde(default = "default_min_safe_gap_m")]
    pub min_safe_gap_m: f64,
    #[serde(default = "default_spawn_interval_sec")]
    pub spawn_interval_sec: f64,
    #[serde(default = "default_max_vehicles_per_lane")]
    pub max_vehicles_per_lane: u32,
    #[serde(default)]
    pub initial_flow_mode: CorridorFlowMode,
    /// Duration (seconds) vehicles are held at the end of the line in `Hold` ("Tahan") mode.
    #[serde(default = "default_hold_duration_sec")]
    pub hold_duration_sec: f64,
    /// Duration (seconds) vehicles are released/exit at the end of the line in `Hold` ("Tahan") mode.
    #[serde(default = "default_release_duration_sec")]
    pub release_duration_sec: f64,
    /// Legacy single-target `Gate Tiket Pelabuhan` ID (migrated into `target_gate_ids`).
    #[serde(default)]
    pub target_gate_id: Option<Uuid>,
    /// Optional downstream `Gate Tiket Pelabuhan` (`traffic_gate`) animation IDs.
    #[serde(default)]
    pub target_gate_ids: Vec<Uuid>,
    /// Optional downstream `Rute Salip & Tahan` (`traffic_corridor`) animation IDs to merge into
    /// at the nearest point along the target corridor (start, mid-corridor T-junction, or end).
    #[serde(default)]
    pub target_corridor_ids: Vec<Uuid>,
    /// Alternating turn batch size at a corridor-to-corridor T-junction (default 3 vehicles per arm).
    #[serde(default = "default_junction_batch_size")]
    pub junction_batch_size: u32,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

impl Default for TrafficCorridorConfig {
    fn default() -> Self {
        Self {
            lanes: Vec::new(),
            vehicle_pool: Vec::new(),
            min_speed_mps: default_min_speed_mps(),
            max_speed_mps: default_max_speed_mps(),
            allow_overtaking: true,
            overtake_side: OvertakeSide::Right,
            overtake_offset_m: default_overtake_offset_m(),
            min_safe_gap_m: default_min_safe_gap_m(),
            spawn_interval_sec: default_spawn_interval_sec(),
            max_vehicles_per_lane: default_max_vehicles_per_lane(),
            initial_flow_mode: CorridorFlowMode::Smooth,
            hold_duration_sec: default_hold_duration_sec(),
            release_duration_sec: default_release_duration_sec(),
            target_gate_id: None,
            target_gate_ids: Vec::new(),
            target_corridor_ids: Vec::new(),
            junction_batch_size: default_junction_batch_size(),
            seed: default_seed(),
        }
    }
}

impl TrafficCorridorConfig {
    pub fn sanitized(&self) -> Self {
        let min_spd = if self.min_speed_mps.is_finite() {
            self.min_speed_mps.clamp(1.0, 50.0)
        } else {
            default_min_speed_mps()
        };
        let max_spd = if self.max_speed_mps.is_finite() {
            self.max_speed_mps.clamp(min_spd, 60.0)
        } else {
            default_max_speed_mps().max(min_spd)
        };
        let mut gate_ids = Vec::new();
        for &id in &self.target_gate_ids {
            if !id.is_nil() && !gate_ids.contains(&id) {
                gate_ids.push(id);
            }
        }
        if let Some(gid) = self.target_gate_id
            && !gid.is_nil()
            && !gate_ids.contains(&gid)
        {
            gate_ids.push(gid);
        }
        let mut corridor_ids = Vec::new();
        for &id in &self.target_corridor_ids {
            if !id.is_nil() && !corridor_ids.contains(&id) {
                corridor_ids.push(id);
            }
        }
        Self {
            lanes: self
                .lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(i))
                .collect(),
            vehicle_pool: self.vehicle_pool.iter().map(|v| v.sanitized()).collect(),
            min_speed_mps: min_spd,
            max_speed_mps: max_spd,
            allow_overtaking: self.allow_overtaking,
            overtake_side: self.overtake_side,
            overtake_offset_m: if self.overtake_offset_m.is_finite() {
                self.overtake_offset_m.clamp(1.2, 8.0)
            } else {
                default_overtake_offset_m()
            },
            min_safe_gap_m: if self.min_safe_gap_m.is_finite() {
                self.min_safe_gap_m.clamp(0.8, 15.0)
            } else {
                default_min_safe_gap_m()
            },
            spawn_interval_sec: if self.spawn_interval_sec.is_finite() {
                self.spawn_interval_sec.clamp(0.25, 30.0)
            } else {
                default_spawn_interval_sec()
            },
            max_vehicles_per_lane: self.max_vehicles_per_lane.min(200),
            initial_flow_mode: self.initial_flow_mode,
            hold_duration_sec: if self.hold_duration_sec.is_finite() {
                self.hold_duration_sec.clamp(0.5, 180.0)
            } else {
                default_hold_duration_sec()
            },
            release_duration_sec: if self.release_duration_sec.is_finite() {
                self.release_duration_sec.clamp(0.5, 180.0)
            } else {
                default_release_duration_sec()
            },
            target_gate_id: None,
            target_gate_ids: gate_ids,
            target_corridor_ids: corridor_ids,
            junction_batch_size: self.junction_batch_size.clamp(1, 20),
            seed: if self.seed == 0 {
                default_seed()
            } else {
                self.seed
            },
        }
    }

    pub fn has_playable_setup(&self) -> bool {
        let has_lane = self
            .lanes
            .iter()
            .any(|l| l.enabled && l.geom.len() >= 2 && l.total_length_m() >= 1.5);
        has_lane && !self.vehicle_pool.is_empty()
    }

    pub fn primary_anchor_lnglat(&self) -> Option<[f64; 3]> {
        self.lanes.iter().find_map(|l| l.geom.first().copied())
    }

    pub fn config_signature(&self, anchor: GeoAnchor) -> u64 {
        let mut h = DefaultHasher::new();
        anchor.origin_mx.to_bits().hash(&mut h);
        anchor.origin_my.to_bits().hash(&mut h);
        self.min_speed_mps.to_bits().hash(&mut h);
        self.max_speed_mps.to_bits().hash(&mut h);
        self.allow_overtaking.hash(&mut h);
        (self.overtake_side as u8).hash(&mut h);
        self.overtake_offset_m.to_bits().hash(&mut h);
        self.min_safe_gap_m.to_bits().hash(&mut h);
        self.spawn_interval_sec.to_bits().hash(&mut h);
        self.max_vehicles_per_lane.hash(&mut h);
        (self.initial_flow_mode as u8).hash(&mut h);
        self.hold_duration_sec.to_bits().hash(&mut h);
        self.release_duration_sec.to_bits().hash(&mut h);
        self.target_gate_id.hash(&mut h);
        self.target_gate_ids.hash(&mut h);
        self.target_corridor_ids.hash(&mut h);
        self.junction_batch_size.hash(&mut h);
        self.seed.hash(&mut h);
        self.lanes.len().hash(&mut h);
        for l in &self.lanes {
            l.id.hash(&mut h);
            l.enabled.hash(&mut h);
            l.geom.len().hash(&mut h);
            for pt in &l.geom {
                pt[0].to_bits().hash(&mut h);
                pt[1].to_bits().hash(&mut h);
                pt[2].to_bits().hash(&mut h);
            }
            l.max_vehicles_override.hash(&mut h);
            l.min_speed_override.map(f64::to_bits).hash(&mut h);
            l.max_speed_override.map(f64::to_bits).hash(&mut h);
            l.allowed_model_paths.hash(&mut h);
        }
        self.vehicle_pool.len().hash(&mut h);
        for v in &self.vehicle_pool {
            v.model_path.hash(&mut h);
            v.scale.to_bits().hash(&mut h);
            v.length_m.to_bits().hash(&mut h);
            v.weight.to_bits().hash(&mut h);
            v.rot_y_offset_deg.to_bits().hash(&mut h);
        }
        h.finish()
    }
}

pub fn is_traffic_corridor_anim(anim: &Anim) -> bool {
    anim.anim_type == TRAFFIC_CORRIDOR_ANIM_TYPE
}

pub fn parse_traffic_corridor_config(anim: &Anim) -> TrafficCorridorConfig {
    anim.data
        .get(TRAFFIC_CORRIDOR_ANIM_TYPE)
        .and_then(|v| serde_json::from_value::<TrafficCorridorConfig>(v.clone()).ok())
        .map(|c| c.sanitized())
        .unwrap_or_default()
}

pub fn write_traffic_corridor_config(anim: &mut Anim, cfg: &TrafficCorridorConfig) {
    let clean = cfg.sanitized();
    anim.anim_type = TRAFFIC_CORRIDOR_ANIM_TYPE.to_string();
    if let Some(first) = clean.lanes.first() {
        anim.geom = first.geom.clone();
    }
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            TRAFFIC_CORRIDOR_ANIM_TYPE.to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
}

#[derive(Debug, Clone, Default)]
pub struct TrafficCorridorLiveStatus {
    pub flow_mode: CorridorFlowMode,
    pub is_holding_now: bool,
    pub phase_remaining_sec: f64,
    pub spawn_paused: bool,
    pub allow_overtaking: bool,
    pub spawn_interval_sec: f64,
    pub min_speed_mps: f64,
    pub max_speed_mps: f64,
    pub active_vehicles: usize,
    pub total_exited: u64,
    pub external_spawn_feed: bool,
    pub external_exit_sink: bool,
    pub has_corridor_targets: bool,
}

#[derive(Debug, Clone)]
pub struct ExternalCorridorExitVehicle {
    pub target_gate_id: Uuid,
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub overflow_s: f64,
}

/// Vehicle exiting the end of a feeder `traffic_corridor` to merge into another `traffic_corridor`
/// at its nearest point `(target_lane_idx, join_s)`.
#[derive(Debug, Clone)]
pub struct CorridorToCorridorHandoff {
    pub target_corridor_id: Uuid,
    pub target_lane_idx: usize,
    pub join_s: f64,
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub overflow_s: f64,
    pub from_end_local: [f64; 3],
}

/// Per-frame snapshot of a downstream `traffic_corridor` target as seen by a feeder corridor.
#[derive(Debug, Clone)]
pub struct CorridorExternalTargetState {
    pub target_corridor_id: Uuid,
    pub target_lane_idx: usize,
    pub join_s: f64,
    pub can_enter_now: bool,
    pub max_accept_len_m: f64,
    pub from_end_local: [f64; 3],
}

/// Incoming feeder attachment point registered on a target `traffic_corridor` for T-junction
/// alternating turn arbitration.
#[derive(Debug, Clone)]
pub struct CorridorIncomingFeederSpec {
    pub feeder_anim_id: Uuid,
    pub target_lane_idx: usize,
    pub join_s: f64,
    pub batch_size: u32,
    pub feeder_waiting: bool,
}

// ---------------------------------------------------------------------------
// Geometry & Deterministic PRNG
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(if seed == 0 { default_seed() } else { seed })
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / ((1u64 << 53) as f64))
    }

    fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        if hi <= lo {
            lo
        } else {
            lo + (hi - lo) * self.next_f64()
        }
    }
}

#[derive(Debug, Clone)]
struct CompiledPoly {
    pts: Vec<[f64; 3]>,
    cum_s: Vec<f64>,
    total_len: f64,
}

struct PolySample {
    pos: [f64; 3],
    fx: f64,
    fz: f64,
}

impl CompiledPoly {
    fn from_geo(geom: &[[f64; 3]], anchor: GeoAnchor) -> Option<Self> {
        if geom.len() < 2 {
            return None;
        }
        let mut pts: Vec<[f64; 3]> = Vec::with_capacity(geom.len());
        let mut cum_s = Vec::with_capacity(geom.len());
        let mut acc = 0.0;
        for g in geom {
            let l = anchor.lng_lat_alt_to_local(g[0], g[1], g[2]);
            let p = [l[0] as f64, l[1] as f64, l[2] as f64];
            if let Some(&prev) = pts.last() {
                let d = ((p[0] - prev[0]).powi(2)
                    + (p[1] - prev[1]).powi(2)
                    + (p[2] - prev[2]).powi(2))
                .sqrt();
                if d < 0.05 {
                    continue;
                }
                acc += d;
            }
            pts.push(p);
            cum_s.push(acc);
        }
        if pts.len() < 2 || acc < 1.5 {
            return None;
        }
        Some(Self {
            pts,
            cum_s,
            total_len: acc,
        })
    }

    fn sample(&self, s: f64) -> PolySample {
        let clamped = s.clamp(0.0, self.total_len);
        let idx = match self
            .cum_s
            .binary_search_by(|v| v.partial_cmp(&clamped).unwrap_or(std::cmp::Ordering::Equal))
        {
            Ok(i) => i.min(self.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.pts.len() - 2),
        };
        let s0 = self.cum_s[idx];
        let s1 = self.cum_s[idx + 1];
        let seg_len = (s1 - s0).max(1e-6);
        let t = ((clamped - s0) / seg_len).clamp(0.0, 1.0);
        let p0 = self.pts[idx];
        let p1 = self.pts[idx + 1];
        let pos = [
            p0[0] + (p1[0] - p0[0]) * t,
            p0[1] + (p1[1] - p0[1]) * t,
            p0[2] + (p1[2] - p0[2]) * t,
        ];
        let dx = p1[0] - p0[0];
        let dz = p1[2] - p0[2];
        let horiz = (dx * dx + dz * dz).sqrt().max(1e-6);
        PolySample {
            pos,
            fx: dx / horiz,
            fz: dz / horiz,
        }
    }

    fn end_pt(&self) -> [f64; 3] {
        *self.pts.last().unwrap()
    }

    fn closest_point_xz(&self, pt: [f64; 3]) -> (f64, f64) {
        let mut best_s = 0.0_f64;
        let mut best_d2 = f64::INFINITY;
        for i in 0..self.pts.len().saturating_sub(1) {
            let a = self.pts[i];
            let b = self.pts[i + 1];
            let abx = b[0] - a[0];
            let abz = b[2] - a[2];
            let seg_sq = abx * abx + abz * abz;
            let t = if seg_sq > 1e-8 {
                (((pt[0] - a[0]) * abx + (pt[2] - a[2]) * abz) / seg_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let px = a[0] + abx * t;
            let pz = a[2] + abz * t;
            let d2 = (pt[0] - px).powi(2) + (pt[2] - pz).powi(2);
            if d2 < best_d2 {
                best_d2 = d2;
                let seg_len = self.cum_s[i + 1] - self.cum_s[i];
                best_s = self.cum_s[i] + t * seg_len;
            }
        }
        (best_s, best_d2.sqrt())
    }
}

/// Computes visual connector pairs `(feeder_end_local, nearest_point_on_target_local)`
/// for rendering corridor-to-corridor T-junction links in the 3D editor & Play map.
pub fn preview_corridor_to_corridor_connections(
    from_cfg: &TrafficCorridorConfig,
    to_cfg: &TrafficCorridorConfig,
    anchor: GeoAnchor,
) -> Vec<([f64; 3], [f64; 3])> {
    let to_polys: Vec<CompiledPoly> = to_cfg
        .lanes
        .iter()
        .filter(|l| l.enabled)
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();
    if to_polys.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for l in from_cfg.lanes.iter().filter(|l| l.enabled) {
        let Some(from_poly) = CompiledPoly::from_geo(&l.geom, anchor) else {
            continue;
        };
        let end_pt = from_poly.end_pt();
        let mut best: Option<([f64; 3], f64)> = None;
        for tp in &to_polys {
            let (s, dist) = tp.closest_point_xz(end_pt);
            let join_s = s.clamp(0.0, (tp.total_len - 2.5).max(0.0));
            let jp = tp.sample(join_s).pos;
            if best.is_none_or(|(_, bd)| dist < bd) {
                best = Some((jp, dist));
            }
        }
        if let Some((jp, _)) = best {
            out.push((end_pt, jp));
        }
    }
    out
}

#[derive(Debug, Clone)]
struct CorridorJunctionState {
    target_lane_idx: usize,
    join_s: f64,
    batch_size: u32,
    feeder_ids: Vec<Uuid>,
    feeder_waiting: Vec<bool>,
    /// 0 = Main corridor upstream (`s < join_s`), 1..=feeder_ids.len() = Feeder arm (idx - 1)
    active_arm: usize,
    /// Vehicles from `active_arm` that passed/merged past `join_s` during the current turn
    passed_in_turn: u32,
    /// Main-arm (and freshly merged feeder) vehicle IDs already counted for this junction
    counted_ids: Vec<u64>,
    /// Timer while the active arm appears empty so turn switches smoothly to a waiting arm
    empty_arm_sec: f64,
}

#[derive(Debug, Clone)]
struct CompiledCorridorLane {
    poly: CompiledPoly,
    max_vehicles_override: Option<u32>,
    allowed_indices: Vec<usize>,
    spawn_cooldown: f64,
}

#[derive(Debug, Clone)]
struct CorridorVehicle {
    id: u64,
    lane_idx: usize,
    entry: TrafficVehicleEntry,
    s: f64,
    speed: f64,
    desired_speed: f64,
    length_m: f64,
    lateral_offset: f64,
    target_lateral_offset: f64,
    is_overtaking: bool,
    is_yielding: bool,
    is_despawning: bool,
    despawn_progress: f64,
    merge_offset: [f64; 3],
    merge_blend_dist: f64,
    merge_traveled: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum HoldPhase {
    Holding { front_arrived: bool, timer_sec: f64 },
    Releasing { timer_sec: f64 },
}

#[derive(Debug, Clone)]
pub struct TrafficCorridorSimEngine {
    cfg: TrafficCorridorConfig,
    lanes: Vec<CompiledCorridorLane>,
    vehicles: Vec<CorridorVehicle>,
    flow_mode: CorridorFlowMode,
    hold_phase: HoldPhase,
    spawn_paused: bool,
    live_allow_overtaking: bool,
    live_spawn_interval_sec: f64,
    live_min_speed_mps: f64,
    live_max_speed_mps: f64,
    external_spawn_feed: bool,
    external_gate_targets: Vec<GateExternalTargetState>,
    external_corridor_targets: Vec<CorridorExternalTargetState>,
    pending_exit_handoffs: Vec<ExternalCorridorExitVehicle>,
    pending_corridor_handoffs: Vec<CorridorToCorridorHandoff>,
    incoming_junctions: Vec<CorridorJunctionState>,
    total_exited: u64,
    applied_events: Vec<(f64, CorridorLiveAction)>,
    next_event_cursor: usize,
    rng: SplitMix64,
    next_vehicle_id: u64,
    sim_time: f64,
    render_alpha_sec: f64,
}

impl TrafficCorridorSimEngine {
    pub fn new(cfg: &TrafficCorridorConfig, anchor: GeoAnchor) -> Self {
        let clean = cfg.sanitized();
        let mut lanes = Vec::new();
        for (i, l) in clean.lanes.iter().enumerate() {
            if !l.enabled {
                continue;
            }
            let Some(poly) = CompiledPoly::from_geo(&l.geom, anchor) else {
                continue;
            };
            let allowed_indices: Vec<usize> = if l.allowed_model_paths.is_empty() {
                (0..clean.vehicle_pool.len()).collect()
            } else {
                let idxs: Vec<usize> = clean
                    .vehicle_pool
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| l.allowed_model_paths.iter().any(|p| p == &e.model_path))
                    .map(|(idx, _)| idx)
                    .collect();
                if idxs.is_empty() {
                    (0..clean.vehicle_pool.len()).collect()
                } else {
                    idxs
                }
            };
            lanes.push(CompiledCorridorLane {
                poly,
                max_vehicles_override: l.max_vehicles_override.map(|v| v.clamp(1, 200)),
                allowed_indices,
                spawn_cooldown: 0.2 * i as f64,
            });
        }
        let initial_mode = clean.initial_flow_mode;
        let init_allow_overtaking = clean.allow_overtaking;
        let init_spawn_interval = clean.spawn_interval_sec;
        let init_min_speed = clean.min_speed_mps;
        let init_max_speed = clean.max_speed_mps;
        Self {
            rng: SplitMix64::new(clean.seed),
            cfg: clean,
            lanes,
            vehicles: Vec::new(),
            flow_mode: initial_mode,
            hold_phase: HoldPhase::Holding {
                front_arrived: false,
                timer_sec: 0.0,
            },
            spawn_paused: false,
            live_allow_overtaking: init_allow_overtaking,
            live_spawn_interval_sec: init_spawn_interval,
            live_min_speed_mps: init_min_speed,
            live_max_speed_mps: init_max_speed,
            external_spawn_feed: false,
            external_gate_targets: Vec::new(),
            external_corridor_targets: Vec::new(),
            pending_exit_handoffs: Vec::new(),
            pending_corridor_handoffs: Vec::new(),
            incoming_junctions: Vec::new(),
            total_exited: 0,
            applied_events: Vec::new(),
            next_event_cursor: 0,
            next_vehicle_id: 1,
            sim_time: 0.0,
            render_alpha_sec: 0.0,
        }
    }

    pub fn reset(&mut self) {
        self.vehicles.clear();
        self.flow_mode = self.cfg.initial_flow_mode;
        self.hold_phase = HoldPhase::Holding {
            front_arrived: false,
            timer_sec: 0.0,
        };
        self.spawn_paused = false;
        self.live_allow_overtaking = self.cfg.allow_overtaking;
        self.live_spawn_interval_sec = self.cfg.spawn_interval_sec;
        self.live_min_speed_mps = self.cfg.min_speed_mps;
        self.live_max_speed_mps = self.cfg.max_speed_mps;
        self.pending_exit_handoffs.clear();
        self.pending_corridor_handoffs.clear();
        for j in &mut self.incoming_junctions {
            j.active_arm = 0;
            j.passed_in_turn = 0;
            j.counted_ids.clear();
            j.empty_arm_sec = 0.0;
        }
        self.total_exited = 0;
        self.applied_events.clear();
        self.next_event_cursor = 0;
        self.rng = SplitMix64::new(self.cfg.seed);
        self.next_vehicle_id = 1;
        self.sim_time = 0.0;
        self.render_alpha_sec = 0.0;
        for (i, l) in self.lanes.iter_mut().enumerate() {
            l.spawn_cooldown = 0.2 * i as f64;
        }
    }

    pub fn set_external_spawn_feed(&mut self, enabled: bool) {
        self.external_spawn_feed = enabled;
    }

    pub fn set_external_gate_targets(&mut self, targets: Vec<GateExternalTargetState>) {
        self.external_gate_targets = targets;
        if self.external_gate_targets.is_empty() {
            self.pending_exit_handoffs.clear();
        }
    }

    pub fn set_external_corridor_targets(&mut self, targets: Vec<CorridorExternalTargetState>) {
        self.external_corridor_targets = targets;
        if self.external_corridor_targets.is_empty() {
            self.pending_corridor_handoffs.clear();
        }
    }

    pub fn take_exited_vehicles(&mut self) -> Vec<ExternalCorridorExitVehicle> {
        std::mem::take(&mut self.pending_exit_handoffs)
    }

    pub fn take_corridor_handoffs(&mut self) -> Vec<CorridorToCorridorHandoff> {
        std::mem::take(&mut self.pending_corridor_handoffs)
    }

    pub fn lane_count(&self) -> usize {
        self.lanes.len()
    }

    pub fn end_point_local(&self, lane_idx: usize) -> Option<[f64; 3]> {
        self.lanes.get(lane_idx).map(|l| l.poly.end_pt())
    }

    /// Projects a local point onto the nearest point across all compiled lanes of this corridor.
    /// Returns `(target_lane_idx, clamped_join_s, join_point_local, distance_xz_m)`.
    pub fn nearest_point_on_corridor(
        &self,
        pt_local: [f64; 3],
    ) -> Option<(usize, f64, [f64; 3], f64)> {
        let mut best: Option<(usize, f64, [f64; 3], f64)> = None;
        for (li, lane) in self.lanes.iter().enumerate() {
            let (raw_s, dist) = lane.poly.closest_point_xz(pt_local);
            let join_s = raw_s.clamp(0.0, (lane.poly.total_len - 5.5).max(0.0));
            let jp = lane.poly.sample(join_s).pos;
            if best.is_none_or(|(_, _, _, bd)| dist < bd) {
                best = Some((li, join_s, jp, dist));
            }
        }
        best
    }

    /// Returns `true` when this corridor has a vehicle near its exit ready to merge into a
    /// downstream corridor (and is not currently blocked by its own `Hold` phase).
    pub fn has_vehicle_waiting_for_exit(&self) -> bool {
        if self.is_hold_blocking_exit() {
            return false;
        }
        self.vehicles.iter().any(|v| {
            if v.is_despawning {
                return false;
            }
            let Some(lane) = self.lanes.get(v.lane_idx) else {
                return false;
            };
            (v.s + 0.5 * v.length_m) >= (lane.poly.total_len - 18.0).max(0.0)
        })
    }

    /// Length of the frontmost vehicle nearing the exit (used for physical clearance checks).
    pub fn front_exit_vehicle_len(&self) -> f64 {
        let mut best_rem = f64::INFINITY;
        let mut best_len = 4.5_f64;
        for v in &self.vehicles {
            if v.is_despawning {
                continue;
            }
            let Some(lane) = self.lanes.get(v.lane_idx) else {
                continue;
            };
            let rem = (lane.poly.total_len - (v.s + 0.5 * v.length_m)).max(0.0);
            if rem < best_rem {
                best_rem = rem;
                best_len = v.length_m;
            }
        }
        best_len
    }

    /// Registers / updates all incoming feeder corridors attached to this target corridor,
    /// preserving live alternating-turn state across frames.
    pub fn sync_incoming_feeders(&mut self, feeders: &[CorridorIncomingFeederSpec]) {
        let mut grouped: Vec<(usize, f64, u32, Vec<Uuid>, Vec<bool>)> = Vec::new();
        for f in feeders {
            if f.target_lane_idx >= self.lanes.len() {
                continue;
            }
            if let Some(g) = grouped
                .iter_mut()
                .find(|g| g.0 == f.target_lane_idx && (g.1 - f.join_s).abs() <= 6.0)
            {
                if !g.3.contains(&f.feeder_anim_id) {
                    g.3.push(f.feeder_anim_id);
                    g.4.push(f.feeder_waiting);
                }
                g.2 = g.2.max(f.batch_size.clamp(1, 20));
            } else {
                grouped.push((
                    f.target_lane_idx,
                    f.join_s,
                    f.batch_size.clamp(1, 20),
                    vec![f.feeder_anim_id],
                    vec![f.feeder_waiting],
                ));
            }
        }

        let prev = std::mem::take(&mut self.incoming_junctions);
        for (target_lane_idx, join_s, batch_size, feeder_ids, feeder_waiting) in grouped {
            if let Some(old) = prev.iter().find(|p| {
                p.target_lane_idx == target_lane_idx
                    && (p.join_s - join_s).abs() <= 6.0
                    && p.feeder_ids == feeder_ids
            }) {
                self.incoming_junctions.push(CorridorJunctionState {
                    target_lane_idx,
                    join_s,
                    batch_size,
                    feeder_ids,
                    feeder_waiting,
                    active_arm: old.active_arm.min(old.feeder_ids.len()),
                    passed_in_turn: old.passed_in_turn,
                    counted_ids: old.counted_ids.clone(),
                    empty_arm_sec: old.empty_arm_sec,
                });
            } else {
                self.incoming_junctions.push(CorridorJunctionState {
                    target_lane_idx,
                    join_s,
                    batch_size,
                    feeder_ids,
                    feeder_waiting,
                    active_arm: 0,
                    passed_in_turn: 0,
                    counted_ids: Vec::new(),
                    empty_arm_sec: 0.0,
                });
            }
        }
    }

    fn is_main_arm_waiting_for_junction(&self, j_idx: usize) -> bool {
        let Some(j) = self.incoming_junctions.get(j_idx) else {
            return false;
        };
        if j.join_s < 4.0 {
            !self.external_spawn_feed
                && !self.spawn_paused
                && !self.cfg.vehicle_pool.is_empty()
        } else {
            self.vehicles.iter().any(|v| {
                v.lane_idx == j.target_lane_idx
                    && !v.is_despawning
                    && !j.counted_ids.contains(&v.id)
                    && v.s >= (j.join_s - 26.0).max(0.0)
                    && (v.s + 0.5 * v.length_m) <= j.join_s + 0.5
            })
        }
    }

    fn join_point_clear_for_len(&self, lane_idx: usize, join_s: f64, veh_len: f64) -> bool {
        let Some(lane) = self.lanes.get(lane_idx) else {
            return false;
        };
        let gap = self.cfg.min_safe_gap_m;
        // Merging vehicle spawns with its REAR bumper at `join_s` (occupying `[join_s, join_s + veh_len]`),
        // cleanly ahead of Main-arm vehicles waiting behind `stop_line = join_s - 2.6m`!
        let center_s = (join_s + 0.5 * veh_len)
            .clamp(0.5 * veh_len, (lane.poly.total_len - 0.5 * veh_len).max(0.5 * veh_len));
        for v in &self.vehicles {
            if v.lane_idx != lane_idx || v.is_despawning {
                continue;
            }
            if v.lateral_offset.abs() >= 1.35 {
                continue;
            }
            let v_front = v.s + 0.5 * v.length_m;
            // A Main-arm vehicle stopped safely behind the junction stop line (`<= join_s - 1.2`)
            // does NOT block the merge box `[join_s, join_s + veh_len]`.
            if v_front <= join_s - 1.2 && v.speed < 0.8 {
                continue;
            }
            let min_center = 0.5 * (v.length_m + veh_len) + gap * 0.85;
            if (v.s - center_s).abs() < min_center {
                return false;
            }
        }
        true
    }

    /// Returns `true` if the T-junction currently gives the turn to `feeder_anim_id` AND
    /// the physical merge point `(target_lane_idx, join_s)` is clear of vehicles.
    pub fn feeder_can_merge_now(
        &self,
        feeder_anim_id: Uuid,
        target_lane_idx: usize,
        join_s: f64,
        veh_len: f64,
    ) -> bool {
        let len = veh_len.clamp(1.2, 24.0);
        let turn_ok = match self.incoming_junctions.iter().find(|j| {
            j.target_lane_idx == target_lane_idx
                && (j.join_s - join_s).abs() <= 6.0
                && j.feeder_ids.contains(&feeder_anim_id)
        }) {
            Some(j) => {
                let arm_idx = j
                    .feeder_ids
                    .iter()
                    .position(|id| *id == feeder_anim_id)
                    .map(|idx| idx + 1)
                    .unwrap_or(0);
                j.active_arm == arm_idx
            }
            None => true,
        };
        turn_ok && self.join_point_clear_for_len(target_lane_idx, join_s, len)
    }

    /// Accepts a vehicle handed off from a feeder `traffic_corridor` at `(target_lane_idx, join_s)`
    /// and updates the junction's batch-of-N turn counter.
    #[allow(clippy::too_many_arguments)]
    pub fn accept_from_feeder_corridor(
        &mut self,
        feeder_anim_id: Uuid,
        target_lane_idx: usize,
        join_s: f64,
        entry: &TrafficVehicleEntry,
        speed: f64,
        overflow_s: f64,
        from_end_local: [f64; 3],
    ) -> bool {
        let len = entry.length_m.clamp(1.2, 24.0);
        if !self.join_point_clear_for_len(target_lane_idx, join_s, len) {
            return false;
        }
        let Some(lane) = self.lanes.get(target_lane_idx) else {
            return false;
        };
        let min_s = 0.5 * len;
        let max_s = (lane.poly.total_len - 0.5 * len).max(min_s);
        let init_s = (join_s + 0.5 * len + overflow_s.clamp(0.0, 1.5)).clamp(min_s, max_s);
        let join_sample = lane.poly.sample(init_s);
        let dx = from_end_local[0] - join_sample.pos[0];
        let dy = from_end_local[1] - join_sample.pos[1];
        let dz = from_end_local[2] - join_sample.pos[2];
        let dist = (dx * dx + dz * dz).sqrt();
        let (merge_offset, merge_blend_dist) = if dist > 0.5 {
            ([dx, dy, dz], dist.clamp(3.0, 14.0))
        } else {
            ([0.0; 3], 0.0)
        };
        let desired_speed = self
            .rng
            .range_f64(self.live_min_speed_mps, self.live_max_speed_mps);
        let id = self.next_vehicle_id;
        self.next_vehicle_id += 1;
        self.vehicles.push(CorridorVehicle {
            id,
            lane_idx: target_lane_idx,
            entry: entry.sanitized(),
            s: init_s,
            speed: speed.clamp(1.0, self.live_max_speed_mps.max(speed)),
            desired_speed,
            length_m: len,
            lateral_offset: 0.0,
            target_lateral_offset: 0.0,
            is_overtaking: false,
            is_yielding: false,
            is_despawning: false,
            despawn_progress: 0.0,
            merge_offset,
            merge_blend_dist,
            merge_traveled: 0.0,
        });

        // Update junction turn counter & switch arm immediately if batch completed
        if let Some(j_idx) = self.incoming_junctions.iter().position(|j| {
            j.target_lane_idx == target_lane_idx
                && (j.join_s - join_s).abs() <= 6.0
                && j.feeder_ids.contains(&feeder_anim_id)
        }) {
            let main_waiting = self.is_main_arm_waiting_for_junction(j_idx);
            let j = &mut self.incoming_junctions[j_idx];
            if !j.counted_ids.contains(&id) {
                j.counted_ids.push(id);
            }
            let arm_idx = j
                .feeder_ids
                .iter()
                .position(|fid| *fid == feeder_anim_id)
                .map(|idx| idx + 1)
                .unwrap_or(0);
            if j.active_arm == arm_idx {
                j.passed_in_turn = j.passed_in_turn.saturating_add(1);
                j.empty_arm_sec = 0.0;
                if j.passed_in_turn >= j.batch_size {
                    let total_arms = 1 + j.feeder_ids.len();
                    let next_arm = (1..total_arms)
                        .map(|off| (j.active_arm + off) % total_arms)
                        .find(|&a| {
                            if a == 0 {
                                main_waiting
                            } else {
                                j.feeder_waiting.get(a - 1).copied().unwrap_or(false)
                            }
                        });
                    if let Some(na) = next_arm {
                        j.active_arm = na;
                    }
                    j.passed_in_turn = 0;
                    j.empty_arm_sec = 0.0;
                }
            }
        }
        true
    }

    pub fn has_external_spawn_space(&self, length_m: f64) -> bool {
        let len = length_m.clamp(1.2, 24.0);
        (0..self.lanes.len()).any(|li| self.lane_has_spawn_space(li, len))
    }

    pub fn accept_external_vehicle(
        &mut self,
        entry: &TrafficVehicleEntry,
        speed: f64,
        overflow_s: f64,
    ) -> bool {
        let len = entry.length_m.clamp(1.2, 24.0);
        let gap = self.cfg.min_safe_gap_m;
        let mut best: Option<(usize, f64)> = None;
        for li in 0..self.lanes.len() {
            if !self.lane_has_spawn_space(li, len) {
                continue;
            }
            let min_rear = self.lane_min_rear(li);
            if best.is_none_or(|(_, br)| min_rear > br) {
                best = Some((li, min_rear));
            }
        }
        let Some((li, min_rear)) = best else {
            return false;
        };
        let lane = &self.lanes[li];
        let desired_speed = self
            .rng
            .range_f64(self.live_min_speed_mps, self.live_max_speed_mps);
        let init_s = (0.5 * len + overflow_s.max(0.0))
            .min((min_rear - gap - 0.5 * len).max(0.5 * len))
            .min(lane.poly.total_len * 0.5);
        let id = self.next_vehicle_id;
        self.next_vehicle_id += 1;
        self.vehicles.push(CorridorVehicle {
            id,
            lane_idx: li,
            entry: entry.sanitized(),
            s: init_s,
            speed: speed.clamp(1.0, self.live_max_speed_mps.max(speed)),
            desired_speed,
            length_m: len,
            lateral_offset: 0.0,
            target_lateral_offset: 0.0,
            is_overtaking: false,
            is_yielding: false,
            is_despawning: false,
            despawn_progress: 0.0,
            merge_offset: [0.0; 3],
            merge_blend_dist: 0.0,
            merge_traveled: 0.0,
        });
        true
    }

    pub fn advance_to(&mut self, target_elapsed_sec: f64, events: &[(f64, CorridorLiveAction)]) {
        let target = target_elapsed_sec.max(0.0);
        if target + 1e-6 < self.sim_time || events.len() < self.applied_events.len() {
            self.reset();
        } else if !self.applied_events.is_empty()
            && self.applied_events != events[..self.applied_events.len()]
        {
            self.reset();
        }

        if self.lanes.is_empty() {
            self.sim_time = target;
            self.render_alpha_sec = 0.0;
            return;
        }

        while self.sim_time + FIXED_DT <= target + 1e-9 {
            while self.next_event_cursor < events.len()
                && events[self.next_event_cursor].0 <= self.sim_time + 1e-9
            {
                self.apply_action(events[self.next_event_cursor].1);
                self.applied_events.push(events[self.next_event_cursor]);
                self.next_event_cursor += 1;
            }
            self.step_one(FIXED_DT);
            self.sim_time += FIXED_DT;
        }
        while self.next_event_cursor < events.len() && events[self.next_event_cursor].0 <= target + 1e-9
        {
            self.apply_action(events[self.next_event_cursor].1);
            self.applied_events.push(events[self.next_event_cursor]);
            self.next_event_cursor += 1;
        }
        self.render_alpha_sec = (target - self.sim_time).clamp(0.0, FIXED_DT);
    }

    fn apply_action(&mut self, action: CorridorLiveAction) {
        match action {
            CorridorLiveAction::SetFlowMode { mode } => {
                if self.flow_mode != mode {
                    self.flow_mode = mode;
                    if mode == CorridorFlowMode::Hold {
                        self.hold_phase = HoldPhase::Holding {
                            front_arrived: false,
                            timer_sec: 0.0,
                        };
                    }
                }
            }
            CorridorLiveAction::SetSpawnPaused { paused } => {
                self.spawn_paused = paused;
            }
            CorridorLiveAction::SetSpawnInterval { interval_sec } => {
                if interval_sec.is_finite() {
                    let clamped = interval_sec.clamp(0.25, 30.0);
                    self.live_spawn_interval_sec = clamped;
                    for lane in &mut self.lanes {
                        if lane.spawn_cooldown > clamped {
                            lane.spawn_cooldown = clamped;
                        }
                    }
                }
            }
            CorridorLiveAction::SetSpeedRange {
                min_speed_mps,
                max_speed_mps,
            } => {
                let min_s = if min_speed_mps.is_finite() {
                    min_speed_mps.clamp(1.0, 50.0)
                } else {
                    self.live_min_speed_mps
                };
                let max_s = if max_speed_mps.is_finite() {
                    max_speed_mps.clamp(min_s, 60.0)
                } else {
                    self.live_max_speed_mps.max(min_s)
                };
                self.live_min_speed_mps = min_s;
                self.live_max_speed_mps = max_s;
            }
            CorridorLiveAction::SetAllowOvertaking { allow } => {
                self.live_allow_overtaking = allow;
            }
        }
    }

    fn lane_min_rear(&self, lane_idx: usize) -> f64 {
        let mut min_rear = self.lanes[lane_idx].poly.total_len;
        for v in &self.vehicles {
            if v.lane_idx == lane_idx && !v.is_despawning {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear
    }

    fn lane_has_spawn_space(&self, lane_idx: usize, length_m: f64) -> bool {
        let Some(lane) = self.lanes.get(lane_idx) else {
            return false;
        };
        let count = self
            .vehicles
            .iter()
            .filter(|v| v.lane_idx == lane_idx && !v.is_despawning)
            .count();
        // When externally fed from `UnloadMerge`, use physical bumper space (or explicit per-lane
        // override) rather than a low global vehicle-count cap that stalls long arterial corridors.
        let cap = if self.external_spawn_feed {
            lane.max_vehicles_override.map(|v| v as usize)
        } else if let Some(ov) = lane.max_vehicles_override {
            Some(ov as usize)
        } else if self.cfg.max_vehicles_per_lane > 0 {
            Some(self.cfg.max_vehicles_per_lane as usize)
        } else {
            let auto_cap = (lane.poly.total_len / (4.5 + self.cfg.min_safe_gap_m))
                .floor()
                .max(8.0) as usize;
            Some(auto_cap)
        };
        if let Some(max_v) = cap
            && count >= max_v
        {
            return false;
        }
        self.lane_min_rear(lane_idx) >= length_m + self.cfg.min_safe_gap_m
    }

    fn pick_entry(&mut self, lane_idx: usize) -> Option<TrafficVehicleEntry> {
        let allowed = &self.lanes.get(lane_idx)?.allowed_indices;
        if allowed.is_empty() {
            return None;
        }
        let mut total_w = 0.0_f64;
        for &idx in allowed {
            total_w += self.cfg.vehicle_pool[idx].weight.max(0.05) as f64;
        }
        let mut r = self.rng.next_f64() * total_w;
        for &idx in allowed {
            let w = self.cfg.vehicle_pool[idx].weight.max(0.05) as f64;
            if r <= w {
                return Some(self.cfg.vehicle_pool[idx].clone());
            }
            r -= w;
        }
        allowed.last().map(|&idx| self.cfg.vehicle_pool[idx].clone())
    }

    fn try_spawn(&mut self, dt: f64) {
        if self.external_spawn_feed || self.spawn_paused || self.cfg.vehicle_pool.is_empty() {
            return;
        }
        for li in 0..self.lanes.len() {
            self.lanes[li].spawn_cooldown = (self.lanes[li].spawn_cooldown - dt).max(0.0);
            if self.lanes[li].spawn_cooldown > 0.0 {
                continue;
            }
            // If a feeder corridor merges right at the START (`join_s < 4.0`) of this lane and
            // it is currently a feeder's turn, hold Main spawning until the feeder's turn ends!
            let start_j_blocks = self
                .incoming_junctions
                .iter()
                .any(|j| j.target_lane_idx == li && j.join_s < 4.0 && j.active_arm != 0);
            if start_j_blocks {
                continue;
            }
            let Some(entry) = self.pick_entry(li) else {
                continue;
            };
            let len = entry.length_m.clamp(1.2, 24.0);
            if !self.lane_has_spawn_space(li, len) {
                continue;
            }
            let lane_len = self.lanes[li].poly.total_len;
            let desired_speed = self
                .rng
                .range_f64(self.live_min_speed_mps, self.live_max_speed_mps);
            let init_s = (0.5 * len).min(lane_len * 0.5);
            let id = self.next_vehicle_id;
            self.next_vehicle_id += 1;
            self.vehicles.push(CorridorVehicle {
                id,
                lane_idx: li,
                entry,
                s: init_s,
                speed: desired_speed * 0.85,
                desired_speed,
                length_m: len,
                lateral_offset: 0.0,
                target_lateral_offset: 0.0,
                is_overtaking: false,
                is_yielding: false,
                is_despawning: false,
                despawn_progress: 0.0,
                merge_offset: [0.0; 3],
                merge_blend_dist: 0.0,
                merge_traveled: 0.0,
            });
            let jitter = self.rng.range_f64(0.75, 1.3);
            self.lanes[li].spawn_cooldown = self.live_spawn_interval_sec * jitter;

            // Count Main-arm spawns toward start-of-lane junction batch turn
            for j in &mut self.incoming_junctions {
                if j.target_lane_idx == li && j.join_s < 4.0 && j.active_arm == 0 {
                    if !j.counted_ids.contains(&id) {
                        j.counted_ids.push(id);
                    }
                    j.passed_in_turn = j.passed_in_turn.saturating_add(1);
                    j.empty_arm_sec = 0.0;
                    if j.passed_in_turn >= j.batch_size {
                        let total_arms = 1 + j.feeder_ids.len();
                        let next_arm = (1..total_arms)
                            .map(|off| (j.active_arm + off) % total_arms)
                            .find(|&a| {
                                a >= 1 && j.feeder_waiting.get(a - 1).copied().unwrap_or(false)
                            });
                        if let Some(na) = next_arm {
                            j.active_arm = na;
                        }
                        j.passed_in_turn = 0;
                    }
                }
            }
        }
    }

    fn update_incoming_junctions(&mut self, dt: f64) {
        if self.incoming_junctions.is_empty() {
            return;
        }
        let n_j = self.incoming_junctions.len();
        for j_idx in 0..n_j {
            let main_waiting = self.is_main_arm_waiting_for_junction(j_idx);
            let lane_idx = self.incoming_junctions[j_idx].target_lane_idx;
            let join_s = self.incoming_junctions[j_idx].join_s;

            // Prune despawned IDs
            let vehicles = &self.vehicles;
            let j = &mut self.incoming_junctions[j_idx];
            j.counted_ids
                .retain(|id| vehicles.iter().any(|v| v.id == *id && !v.is_despawning));

            // Count Main-arm vehicles crossing `join_s` during Main's turn (for mid-corridor junctions)
            if j.active_arm == 0 && join_s >= 4.0 {
                for v in vehicles {
                    if v.lane_idx == lane_idx
                        && !v.is_despawning
                        && v.s >= join_s - 0.4
                        && v.s <= join_s + 6.0
                        && !j.counted_ids.contains(&v.id)
                    {
                        j.counted_ids.push(v.id);
                        j.passed_in_turn = j.passed_in_turn.saturating_add(1);
                        j.empty_arm_sec = 0.0;
                    }
                }
            }

            let total_arms = 1 + j.feeder_ids.len();
            let arm_waiting = |arm: usize, fw: &[bool]| -> bool {
                if arm == 0 {
                    main_waiting
                } else {
                    fw.get(arm - 1).copied().unwrap_or(false)
                }
            };
            let next_waiting = (1..total_arms)
                .map(|off| (j.active_arm + off) % total_arms)
                .find(|&a| arm_waiting(a, &j.feeder_waiting));

            if j.passed_in_turn >= j.batch_size {
                if let Some(na) = next_waiting {
                    j.active_arm = na;
                }
                j.passed_in_turn = 0;
                j.empty_arm_sec = 0.0;
            } else if !arm_waiting(j.active_arm, &j.feeder_waiting) {
                if let Some(na) = next_waiting {
                    j.empty_arm_sec += dt;
                    if j.empty_arm_sec >= 0.35 {
                        j.active_arm = na;
                        j.passed_in_turn = 0;
                        j.empty_arm_sec = 0.0;
                    }
                } else {
                    j.empty_arm_sec = 0.0;
                }
            } else {
                // Active arm has waiting vehicles (including during a jam!): keep its turn
                // until its batch of `batch_size` clears!
                j.empty_arm_sec = 0.0;
            }
        }
    }

    fn is_hold_blocking_exit(&self) -> bool {
        if self.flow_mode == CorridorFlowMode::Hold {
            matches!(self.hold_phase, HoldPhase::Holding { .. })
        } else {
            false
        }
    }

    fn update_hold_phase(&mut self, dt: f64) {
        if self.flow_mode != CorridorFlowMode::Hold {
            return;
        }
        match self.hold_phase {
            HoldPhase::Holding {
                mut front_arrived,
                mut timer_sec,
            } => {
                if !front_arrived {
                    for (li, lane) in self.lanes.iter().enumerate() {
                        let lane_len = lane.poly.total_len;
                        for v in &self.vehicles {
                            if v.lane_idx == li
                                && !v.is_despawning
                                && (v.s + 0.5 * v.length_m) >= (lane_len - 1.5).max(0.0)
                                && v.speed <= 0.9
                            {
                                front_arrived = true;
                                break;
                            }
                        }
                        if front_arrived {
                            break;
                        }
                    }
                }
                if front_arrived {
                    timer_sec += dt;
                    if timer_sec >= self.cfg.hold_duration_sec {
                        self.hold_phase = HoldPhase::Releasing { timer_sec: 0.0 };
                        return;
                    }
                }
                self.hold_phase = HoldPhase::Holding {
                    front_arrived,
                    timer_sec,
                };
            }
            HoldPhase::Releasing { mut timer_sec } => {
                timer_sec += dt;
                if timer_sec >= self.cfg.release_duration_sec {
                    self.hold_phase = HoldPhase::Holding {
                        front_arrived: false,
                        timer_sec: 0.0,
                    };
                } else {
                    self.hold_phase = HoldPhase::Releasing { timer_sec };
                }
            }
        }
    }

    fn step_one(&mut self, dt: f64) {
        self.update_hold_phase(dt);
        self.update_incoming_junctions(dt);
        self.try_spawn(dt);

        let hold_phase_blocks = self.is_hold_blocking_exit();
        let has_corridor_targets = !self.external_corridor_targets.is_empty();
        let has_gate_targets = !self.external_gate_targets.is_empty();
        let gap = self.cfg.min_safe_gap_m;
        let lat_sign = self.cfg.overtake_side.lateral_sign();
        let overtake_lat = self.cfg.overtake_offset_m * lat_sign;

        // Per-vehicle optional mid-corridor junction stop line (when Main yields to Feeder)
        let mut junction_stop_center_s: Vec<Option<f64>> = vec![None; self.vehicles.len()];

        // Per-lane overtaking & car-following decision
        for li in 0..self.lanes.len() {
            let lane_len = self.lanes[li].poly.total_len;
            let active_yield_junctions: Vec<f64> = self
                .incoming_junctions
                .iter()
                .filter(|j| j.target_lane_idx == li && j.active_arm != 0 && j.join_s >= 4.0)
                .map(|j| j.join_s)
                .collect();
            let mut order: Vec<usize> = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| v.lane_idx == li && !v.is_despawning)
                .map(|(idx, _)| idx)
                .collect();
            order.sort_by(|&a, &b| {
                self.vehicles[b]
                    .s
                    .partial_cmp(&self.vehicles[a].s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });

            // Dynamic tail of any stopped/crawling main-lane queue on this lane so vehicles
            // approaching a jam (from Hold, T-junction, or full Gate) stay cleanly in single file.
            let rearmost_stopped_main_s: Option<f64> = order
                .iter()
                .filter_map(|&oid| {
                    let o = &self.vehicles[oid];
                    if o.lateral_offset.abs() < self.cfg.overtake_offset_m * 0.45
                        && (o.speed < 2.2 || o.is_yielding)
                    {
                        Some((o.s - 0.5 * o.length_m).max(0.0))
                    } else {
                        None
                    }
                })
                .reduce(f64::min);

            for pos_in_lane in 0..order.len() {
                let idx = order[pos_in_lane];
                let v_s = self.vehicles[idx].s;
                let v_len = self.vehicles[idx].length_m;
                let v_des = self.vehicles[idx].desired_speed;
                let v_lat = self.vehicles[idx].lateral_offset;
                let corridor_blocks_v = has_corridor_targets
                    && !self
                        .external_corridor_targets
                        .iter()
                        .any(|ct| ct.can_enter_now && v_len <= ct.max_accept_len_m);
                let gate_blocks_v = !has_corridor_targets
                    && has_gate_targets
                    && check_external_gate_route(
                        &self.external_gate_targets,
                        &self.vehicles[idx].entry.model_path,
                        v_len,
                    ) == GateExternalRouteDecision::HoldBackpressure;
                let must_hold = hold_phase_blocks || corridor_blocks_v || gate_blocks_v;

                // Check nearest active T-junction ahead where Main must yield to Feeder
                let mut nearest_j_stop_line: Option<f64> = None;
                for &js in &active_yield_junctions {
                    let stop_line = (js - 2.6).max(0.0);
                    // Only stop if front bumper has NOT already entered the junction box!
                    if (v_s + 0.5 * v_len) <= js - 0.8
                        && nearest_j_stop_line.is_none_or(|cur| stop_line < cur)
                    {
                        nearest_j_stop_line = Some(stop_line);
                    }
                }
                if let Some(sl) = nearest_j_stop_line {
                    junction_stop_center_s[idx] = Some((sl - 0.5 * v_len).max(0.0));
                }

                let mut v_target_lat = 0.0_f64;
                let mut overtaking_now = false;

                // Find nearest leader in the same lateral band (main lane vs overtake lane)
                let mut same_band_leader: Option<(usize, f64)> = None;
                let mut main_lane_leader: Option<(usize, f64)> = None;
                for &other_idx in &order[..pos_in_lane] {
                    let o = &self.vehicles[other_idx];
                    let bumper_gap = (o.s - 0.5 * o.length_m) - (v_s + 0.5 * v_len);
                    if o.lateral_offset.abs() < self.cfg.overtake_offset_m * 0.45
                        && main_lane_leader.is_none_or(|(_, g)| bumper_gap < g)
                    {
                        main_lane_leader = Some((other_idx, bumper_gap));
                    }
                    if (o.lateral_offset - v_lat).abs() < 1.35
                        && same_band_leader.is_none_or(|(_, g)| bumper_gap < g)
                    {
                        same_band_leader = Some((other_idx, bumper_gap));
                    }
                }

                // Realistic queue-aware overtaking logic:
                // 1. Any vehicle already in the overtake lane merges back cleanly once main lane clears.
                //    If a stopped queue or Hold point suddenly forms ahead while overtaking, it eases
                //    off the throttle behind the queue tail so it tucks cleanly back into single file
                //    instead of parking on the shoulder beside stopped cars!
                // 2. Starting a NEW overtake requires:
                //    - live `allow_overtaking` enabled,
                //    - leader moving normally (`speed >= 2.5 m/s` and not yielding/queuing),
                //    - enough road & free re-entry pocket ahead of the leader to FINISH the pass
                //      before reaching the next car, stopped queue tail, hold line, or T-junction.
                let stop_boundary = match (must_hold, nearest_j_stop_line) {
                    (true, Some(sl)) => sl.min(lane_len),
                    (false, Some(sl)) => sl,
                    _ => lane_len,
                };
                let effective_stop_s = match (must_hold || nearest_j_stop_line.is_some(), rearmost_stopped_main_s) {
                    (true, Some(qt)) => qt.min(stop_boundary),
                    (true, None) => stop_boundary,
                    (false, Some(qt)) => qt,
                    (false, None) => lane_len,
                };
                let near_end_hold = must_hold && v_s >= (effective_stop_s - 20.0).max(0.0);
                let near_junction_hold = nearest_j_stop_line
                    .is_some_and(|sl| v_s >= (sl - 20.0).max(0.0) && v_s <= sl + 1.0);
                let mut abort_overtake_cap_v: Option<f64> = None;
                let mut abort_overtake_stop_s: Option<f64> = None;

                if self.vehicles[idx].is_overtaking {
                    let mut blocked_main = false;
                    let mut beside_moving_speed: Option<f64> = None;
                    for &other_idx in &order {
                        if other_idx == idx {
                            continue;
                        }
                        let o = &self.vehicles[other_idx];
                        if o.lateral_offset.abs() >= self.cfg.overtake_offset_m * 0.45 {
                            continue;
                        }
                        let dist = o.s - v_s;
                        if dist > -(0.5 * v_len + 0.5 * o.length_m + gap * 1.2)
                            && dist < (0.5 * v_len + 0.5 * o.length_m + gap * 1.6)
                        {
                            blocked_main = true;
                            if o.speed > 0.8 {
                                beside_moving_speed = Some(
                                    beside_moving_speed
                                        .map_or(o.speed, |cur| cur.min(o.speed)),
                                );
                            }
                        }
                    }
                    let jam_ahead = rearmost_stopped_main_s
                        .is_some_and(|qt| qt >= v_s - 2.0 && qt - v_s < 32.0)
                        || ((must_hold || nearest_j_stop_line.is_some())
                            && (effective_stop_s - v_s) < 28.0);
                    if blocked_main {
                        v_target_lat = overtake_lat;
                        overtaking_now = true;
                        if jam_ahead || !self.live_allow_overtaking {
                            // Ease back slightly so the car beside us opens a merge-back gap
                            if let Some(bs) = beside_moving_speed {
                                abort_overtake_cap_v = Some((bs - 2.5).max(0.5));
                            }
                        }
                    }
                    // Never race past the tail of a stopped main-lane queue on the shoulder!
                    if let Some(qt) = rearmost_stopped_main_s
                        && qt > v_s + 0.5 * v_len
                    {
                        abort_overtake_stop_s = Some((qt - gap).max(0.0));
                    }
                } else if self.live_allow_overtaking
                    && !near_end_hold
                    && !near_junction_hold
                    && let Some((lead_idx, lead_gap)) = main_lane_leader
                {
                    let lead = &self.vehicles[lead_idx];
                    let lead_moving_freely = lead.speed >= 2.5 && !lead.is_yielding;
                    if lead_moving_freely && lead_gap < 14.0 && v_des > lead.desired_speed + 0.8 {
                        let lead_front = lead.s + 0.5 * lead.length_m;
                        // Find free merge-back pocket directly ahead of `lead` on main lane
                        let mut next_main_rear = effective_stop_s;
                        for &other_idx in &order[..pos_in_lane] {
                            if other_idx == lead_idx {
                                continue;
                            }
                            let o = &self.vehicles[other_idx];
                            if o.lateral_offset.abs() < self.cfg.overtake_offset_m * 0.45
                                && o.s > lead.s
                            {
                                next_main_rear = next_main_rear.min(o.s - 0.5 * o.length_m);
                            }
                        }
                        let required_pocket = v_len + gap * 2.0;
                        let has_reentry_pocket = (next_main_rear - lead_front) >= required_pocket;
                        // Estimate where our car will finish passing `lead` so we never start an
                        // overtake that runs straight into the Hold point or stopped queue tail!
                        let dv = (v_des - lead.speed.min(lead.desired_speed)).max(0.8);
                        let pass_time =
                            (lead_gap.max(0.0) + v_len + lead.length_m + gap * 1.5) / dv;
                        let est_finish_front = v_s + 0.5 * v_len + v_des * pass_time;
                        let enough_room_to_finish =
                            est_finish_front + gap * 2.0 <= effective_stop_s;

                        if has_reentry_pocket && enough_room_to_finish {
                            // Check if overtake band is clear around us and ahead
                            let pass_clear = order.iter().all(|&other_idx| {
                                if other_idx == idx {
                                    return true;
                                }
                                let o = &self.vehicles[other_idx];
                                if (o.lateral_offset - overtake_lat).abs() > 1.5
                                    && !o.is_overtaking
                                {
                                    return true;
                                }
                                let rel = o.s - v_s;
                                rel < -(0.5 * v_len + 0.5 * o.length_m + gap * 1.5)
                                    || rel > (0.5 * v_len + 0.5 * o.length_m + gap * 3.0)
                            });
                            if pass_clear {
                                v_target_lat = overtake_lat;
                                overtaking_now = true;
                            }
                        }
                    }
                }

                self.vehicles[idx].target_lateral_offset = v_target_lat;
                self.vehicles[idx].is_overtaking = overtaking_now;

                // Compute target speed from car-following + end-of-lane hold
                let mut target_v = v_des;
                if let Some(cap_v) = abort_overtake_cap_v {
                    target_v = target_v.min(cap_v);
                }
                let mut yielding = false;
                if let Some(stop_q) = abort_overtake_stop_s {
                    let dist_to_q = stop_q - (v_s + 0.5 * v_len);
                    if dist_to_q <= 0.08 {
                        target_v = 0.0;
                        yielding = true;
                    } else {
                        let stop_v = (2.0 * 4.2 * dist_to_q).sqrt();
                        if stop_v < target_v {
                            target_v = stop_v;
                            if dist_to_q < 4.0 {
                                yielding = true;
                            }
                        }
                    }
                }
                if let Some((lead_idx, bumper_gap)) = same_band_leader {
                    let lead_speed = self.vehicles[lead_idx].speed;
                    let safe_dist = bumper_gap - gap;
                    if safe_dist <= 0.05 {
                        target_v = 0.0;
                        yielding = true;
                    } else if bumper_gap < gap + 14.0 {
                        let follow_v = (2.0 * 4.5 * safe_dist).sqrt().min(lead_speed + 1.5);
                        if follow_v < target_v {
                            target_v = follow_v;
                            yielding = lead_speed < 1.0 && safe_dist < 4.0;
                        }
                    }
                }

                if must_hold {
                    let dist_to_stop = lane_len - (v_s + 0.5 * v_len);
                    if dist_to_stop <= 0.08 {
                        target_v = 0.0;
                        yielding = true;
                    } else {
                        let stop_v = (2.0 * 4.2 * dist_to_stop).sqrt();
                        if stop_v < target_v {
                            target_v = stop_v;
                            if dist_to_stop < 4.0 {
                                yielding = true;
                            }
                        }
                    }
                }
                if let Some(stop_line) = nearest_j_stop_line {
                    let dist_to_stop = stop_line - (v_s + 0.5 * v_len);
                    if dist_to_stop <= 0.08 {
                        target_v = 0.0;
                        yielding = true;
                    } else {
                        let stop_v = (2.0 * 4.5 * dist_to_stop).sqrt();
                        if stop_v < target_v {
                            target_v = stop_v;
                            if dist_to_stop < 4.5 {
                                yielding = true;
                            }
                        }
                    }
                }

                let cur_v = self.vehicles[idx].speed;
                let next_v = if target_v > cur_v {
                    (cur_v + 4.5 * dt).min(target_v)
                } else {
                    (cur_v - 7.5 * dt).max(target_v).max(0.0)
                };
                self.vehicles[idx].speed = next_v;
                self.vehicles[idx].is_yielding = yielding && next_v < 0.5;
            }
        }

        // Integrate positions, lateral offsets, and exits
        let mut to_remove = Vec::new();
        for (i, v) in self.vehicles.iter_mut().enumerate() {
            if v.is_despawning {
                v.despawn_progress += dt * 3.0;
                if v.despawn_progress >= 1.0 {
                    to_remove.push(i);
                }
                continue;
            }
            let ds = v.speed * dt;
            v.s += ds;
            if v.merge_blend_dist > 0.1 && v.merge_traveled < v.merge_blend_dist {
                v.merge_traveled = (v.merge_traveled + ds).min(v.merge_blend_dist);
            }
            if let Some(max_j_s) = junction_stop_center_s[i]
                && v.s > max_j_s
            {
                v.s = max_j_s;
                v.speed = 0.0;
            }
            let lat_diff = v.target_lateral_offset - v.lateral_offset;
            let max_lat_step = 2.8 * dt;
            if lat_diff.abs() <= max_lat_step {
                v.lateral_offset = v.target_lateral_offset;
            } else {
                v.lateral_offset += lat_diff.signum() * max_lat_step;
            }

            let lane_len = self.lanes[v.lane_idx].poly.total_len;
            if hold_phase_blocks {
                let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                if v.s > max_s {
                    v.s = max_s;
                    v.speed = 0.0;
                }
            } else if v.s + 0.5 * v.length_m >= lane_len {
                if has_corridor_targets {
                    if let Some(ct) = self
                        .external_corridor_targets
                        .iter_mut()
                        .find(|ct| ct.can_enter_now && v.length_m <= ct.max_accept_len_m)
                    {
                        let overflow = (v.s + 0.5 * v.length_m - lane_len).max(0.0);
                        self.pending_corridor_handoffs.push(CorridorToCorridorHandoff {
                            target_corridor_id: ct.target_corridor_id,
                            target_lane_idx: ct.target_lane_idx,
                            join_s: ct.join_s,
                            entry: v.entry.clone(),
                            speed: v.speed.max(self.live_min_speed_mps * 0.6),
                            overflow_s: overflow,
                            from_end_local: ct.from_end_local,
                        });
                        // Only release at most 1 vehicle per tick into the junction so headway & turn counts stay exact
                        ct.can_enter_now = false;
                        self.total_exited = self.total_exited.saturating_add(1);
                        to_remove.push(i);
                    } else {
                        let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                        if v.s > max_s {
                            v.s = max_s;
                        }
                        v.speed = 0.0;
                    }
                } else if has_gate_targets {
                    match reserve_external_gate_route(
                        &mut self.external_gate_targets,
                        &v.entry.model_path,
                        v.length_m,
                    ) {
                        GateExternalRouteDecision::TransferToGate(gid) => {
                            let overflow = (v.s + 0.5 * v.length_m - lane_len).max(0.0);
                            self.pending_exit_handoffs.push(ExternalCorridorExitVehicle {
                                target_gate_id: gid,
                                entry: v.entry.clone(),
                                speed: v.speed.max(self.live_min_speed_mps * 0.6),
                                overflow_s: overflow,
                            });
                            self.total_exited = self.total_exited.saturating_add(1);
                            to_remove.push(i);
                        }
                        GateExternalRouteDecision::NoCompatibleGate => {
                            v.is_despawning = true;
                            v.despawn_progress = 0.0;
                            self.total_exited = self.total_exited.saturating_add(1);
                        }
                        GateExternalRouteDecision::HoldBackpressure => {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                            }
                            v.speed = 0.0;
                        }
                    }
                } else {
                    v.is_despawning = true;
                    v.despawn_progress = 0.0;
                    self.total_exited = self.total_exited.saturating_add(1);
                }
            }
        }

        for idx in to_remove.into_iter().rev() {
            self.vehicles.swap_remove(idx);
        }

        // Enforce non-overlap within same lateral band
        for li in 0..self.lanes.len() {
            let mut order: Vec<usize> = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| v.lane_idx == li && !v.is_despawning)
                .map(|(idx, _)| idx)
                .collect();
            order.sort_by(|&a, &b| {
                self.vehicles[b]
                    .s
                    .partial_cmp(&self.vehicles[a].s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            for k in 1..order.len() {
                let front_idx = order[k - 1];
                let back_idx = order[k];
                if (self.vehicles[front_idx].lateral_offset - self.vehicles[back_idx].lateral_offset)
                    .abs()
                    >= 1.35
                {
                    continue;
                }
                let max_s = (self.vehicles[front_idx].s
                    - 0.5 * self.vehicles[front_idx].length_m
                    - gap * 0.85
                    - 0.5 * self.vehicles[back_idx].length_m)
                    .max(0.0);
                if self.vehicles[back_idx].s > max_s {
                    self.vehicles[back_idx].s = max_s;
                    self.vehicles[back_idx].speed =
                        self.vehicles[back_idx].speed.min(self.vehicles[front_idx].speed);
                }
            }
        }
    }

    pub fn live_status(&self) -> TrafficCorridorLiveStatus {
        let (is_holding_now, phase_remaining_sec) = match self.flow_mode {
            CorridorFlowMode::Smooth => (false, 0.0),
            CorridorFlowMode::Hold => match self.hold_phase {
                HoldPhase::Holding {
                    front_arrived,
                    timer_sec,
                } => (
                    true,
                    if front_arrived {
                        (self.cfg.hold_duration_sec - timer_sec).max(0.0)
                    } else {
                        self.cfg.hold_duration_sec
                    },
                ),
                HoldPhase::Releasing { timer_sec } => (
                    false,
                    (self.cfg.release_duration_sec - timer_sec).max(0.0),
                ),
            },
        };
        TrafficCorridorLiveStatus {
            flow_mode: self.flow_mode,
            is_holding_now,
            phase_remaining_sec,
            spawn_paused: self.spawn_paused,
            allow_overtaking: self.live_allow_overtaking,
            spawn_interval_sec: self.live_spawn_interval_sec,
            min_speed_mps: self.live_min_speed_mps,
            max_speed_mps: self.live_max_speed_mps,
            active_vehicles: self.vehicles.iter().filter(|v| !v.is_despawning).count(),
            total_exited: self.total_exited,
            external_spawn_feed: self.external_spawn_feed,
            external_exit_sink: !self.external_gate_targets.is_empty(),
            has_corridor_targets: !self.external_corridor_targets.is_empty(),
        }
    }

    pub fn active_poses(&self) -> Vec<TrafficVehiclePose> {
        let alpha = self.render_alpha_sec;
        let mut out = Vec::with_capacity(self.vehicles.len());
        for v in &self.vehicles {
            let Some(lane) = self.lanes.get(v.lane_idx) else {
                continue;
            };
            let extrap_s = if v.is_despawning {
                lane.poly.total_len
            } else {
                (v.s + v.speed * alpha).clamp(0.0, lane.poly.total_len)
            };
            let sample = lane.poly.sample(extrap_s);
            let right_x = -sample.fz;
            let right_z = sample.fx;
            let merge_w = if v.merge_blend_dist > 0.1 {
                let mt = ((v.merge_traveled + v.speed * alpha) / v.merge_blend_dist).clamp(0.0, 1.0);
                let u = 1.0 - mt;
                u * u * (1.0 + 2.0 * mt)
            } else {
                0.0
            };
            let x = (sample.pos[0] + right_x * v.lateral_offset + v.merge_offset[0] * merge_w) as f32;
            let y = (sample.pos[1] + v.merge_offset[1] * merge_w) as f32;
            let z = (sample.pos[2] + right_z * v.lateral_offset + v.merge_offset[2] * merge_w) as f32;
            let yaw_deg = sample.fx.atan2(sample.fz).to_degrees() + v.entry.rot_y_offset_deg;
            let fade_scale = if v.is_despawning {
                (1.0 - v.despawn_progress).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            let behavior = if v.is_overtaking {
                TrafficBehaviorState::Overtaking
            } else if v.is_yielding || v.speed < 0.35 {
                TrafficBehaviorState::WaitingSignal
            } else {
                TrafficBehaviorState::Cruising
            };
            out.push(TrafficVehiclePose {
                vehicle_id: v.id,
                lane_source_idx: v.lane_idx,
                model_path: v.entry.model_path.clone(),
                x,
                y,
                z,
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
