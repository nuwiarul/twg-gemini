//! Multi-Stage Cascading Queue & Bottleneck Traffic Simulation (`traffic_staging`).
//!
//! Models port/toll/staging bottlenecks with 6 connected stages:
//! - **Stage 1–2 (`stage_12_lanes`)**: Feeder / approach lanes from Point 1 to Point 2.
//!   Spawning at Point 1 automatically halts (backpressure) whenever Stage 1–2 is backed up.
//! - **Stage 2–3 (`stage_23_lanes`)**: Parallel staging / buffer lanes (e.g., D, E, F, G).
//!   Releases vehicles in stateful round-robin batches (`stage23_batch_size`, remembering the
//!   active lane & remaining batch count whenever Stage 4–5 fills up) into Stage 4–5.
//! - **Zone 3–4 (Automatic Crossing)**: Automatically builds smooth curved bridges connecting
//!   every Stage 2–3 exit to every Stage 4–5 entry. Never queues — vehicles are only dispatched
//!   into Zone 3–4 after reserving free physical space in a Stage 4–5 lane.
//! - **Stage 4–5 & 5–6 (`stage_456_lanes`)**: 1-to-1 paired corridors (e.g., A, B, C) where each
//!   corridor has an upstream `stage_45_geom` flowing into its paired `stage_56_geom`.
//!   Stage 5–6 releases into Stage 6–7 in stateful round-robin batches (`stage56_batch_size`,
//!   resuming from the exact interrupted lane/batch whenever Stage 6–7 opens space again).
//! - **Stage 6–7 (`stage_67_lanes`)**: Final bottleneck lane(s) ending at Point 7.
//!   The front vehicle stops for `exit_pause_sec` seconds, then the exit gate opens and despawns
//!   `exit_batch_count` vehicles (optionally with `exit_vehicle_dwell_sec` per vehicle), then
//!   pauses again for `exit_pause_sec` seconds and repeats continuously.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    geo::{GeoAnchor, haversine_distance_m},
    models::Anim,
    traffic_anim::{TrafficBehaviorState, TrafficVehicleEntry, TrafficVehiclePose},
    traffic_gate::{
        GateExternalRouteDecision, GateExternalTargetState, check_external_gate_route,
        reserve_external_gate_route,
    },
};

pub const TRAFFIC_STAGING_ANIM_TYPE: &str = "traffic_staging";

const FIXED_DT: f64 = 1.0 / 30.0;

// ---------------------------------------------------------------------------
// Encoded Lane Index Helpers (for RouteEditState / gizmo hit-testing)
// ---------------------------------------------------------------------------

/// Identifies one editable polyline inside a `TrafficStagingConfig`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StagingLaneRef {
    Stage12(usize),
    Stage23(usize),
    Stage45(usize),
    Stage56(usize),
    Stage67(usize),
    Bypass(usize),
    BlueFeeder(usize),
}

const STAGE_STRIDE: usize = 1000;

impl StagingLaneRef {
    pub fn encode(self) -> usize {
        match self {
            Self::Stage12(i) => i,
            Self::Stage23(i) => STAGE_STRIDE + i,
            Self::Stage45(i) => STAGE_STRIDE * 2 + i,
            Self::Stage56(i) => STAGE_STRIDE * 3 + i,
            Self::Stage67(i) => STAGE_STRIDE * 4 + i,
            Self::Bypass(i) => STAGE_STRIDE * 5 + i,
            Self::BlueFeeder(i) => STAGE_STRIDE * 6 + i,
        }
    }

    pub fn decode(encoded: usize) -> Self {
        let bucket = encoded / STAGE_STRIDE;
        let idx = encoded % STAGE_STRIDE;
        match bucket {
            0 => Self::Stage12(idx),
            1 => Self::Stage23(idx),
            2 => Self::Stage45(idx),
            3 => Self::Stage56(idx),
            4 => Self::Stage67(idx),
            5 => Self::Bypass(idx),
            _ => Self::BlueFeeder(idx),
        }
    }
}

/// Layout variant of `traffic_staging`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StagingLayoutMode {
    /// Classic 6-stage cascading queue (1-2 -> 2-3 -> 3-4 -> 4-5/5-6 -> 6-7).
    #[default]
    Cascading,
    /// 4-color Filter Buffer / Skenario Kuning:
    /// Orange (Spawn) -> Green (Filtered Bypass + Hold) OR Blue (Buffer Zone) -> Pink (Collector + Hold).
    FilterBypass,
}

impl StagingLayoutMode {
    pub const ALL: &'static [Self] = &[Self::Cascading, Self::FilterBypass];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cascading => "Antrean Berantai (6 Tahap)",
            Self::FilterBypass => "Antrean Filter Buffer (Kuning)",
        }
    }
}

/// How vehicles enter parallel Blue Buffer lanes from Orange in `FilterBypass` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BufferEntryMode {
    /// Automatic curved Bezier fan-out from Orange end directly to each Blue lane start.
    #[default]
    DirectCurves,
    /// Single editable distributor/feeder polyline from Orange end passing each Blue lane start.
    SharedFeeder,
}

impl BufferEntryMode {
    pub const ALL: &'static [Self] = &[Self::DirectCurves, Self::SharedFeeder];

    pub fn label(self) -> &'static str {
        match self {
            Self::DirectCurves => "Lengkung Otomatis ke Tiap Biru",
            Self::SharedFeeder => "1 Garis Penghubung (Bisa Edit)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::DirectCurves => "Lengkung Otomatis",
            Self::SharedFeeder => "1 Garis Penghubung",
        }
    }
}

// ---------------------------------------------------------------------------
// Serializable Config Types
// ---------------------------------------------------------------------------

/// One directional polyline lane used in Stage 1–2, Stage 2–3, or Stage 6–7.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StagingLane {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub geom: Vec<[f64; 3]>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_true() -> bool {
    true
}

impl StagingLane {
    pub fn new(name: impl Into<String>, geom: Vec<[f64; 3]>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            geom,
            enabled: true,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.geom.len() >= 2 && self.total_length_m() >= 1.5
    }

    pub fn total_length_m(&self) -> f64 {
        polyline_geo_length_m(&self.geom)
    }

    pub fn sanitized(&self, fallback_name: String) -> Self {
        Self {
            id: if self.id.is_nil() {
                Uuid::new_v4()
            } else {
                self.id
            },
            name: if self.name.trim().is_empty() {
                fallback_name
            } else {
                self.name.trim().to_string()
            },
            geom: self.geom.clone(),
            enabled: self.enabled,
        }
    }

    /// Generates default Stage 2–3 labels matching the diagram: `Jalur D`, `Jalur E`, `Jalur F`, `Jalur G`, ...
    pub fn default_stage23_label(idx: usize) -> String {
        if idx < 23 {
            let ch = (b'D' + idx as u8) as char;
            format!("Jalur {ch}")
        } else {
            format!("Jalur 2-3 #{}", idx + 1)
        }
    }
}

/// One 1-to-1 paired corridor combining Stage 4–5 (waiting lane) and Stage 5–6 (merge lane).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StagingPairedLane {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(default)]
    pub name: String,
    /// Stage 4–5 polyline (upstream queue segment, red in reference diagram).
    #[serde(default)]
    pub stage_45_geom: Vec<[f64; 3]>,
    /// Stage 5–6 polyline (paired downstream merge segment into Point 6, brown in reference diagram).
    #[serde(default)]
    pub stage_56_geom: Vec<[f64; 3]>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl StagingPairedLane {
    pub fn new(name: impl Into<String>, stage_45_geom: Vec<[f64; 3]>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            stage_45_geom,
            stage_56_geom: Vec::new(),
            enabled: true,
        }
    }

    pub fn is_complete(&self) -> bool {
        self.stage_45_geom.len() >= 2
            && polyline_geo_length_m(&self.stage_45_geom) >= 1.5
            && self.stage_56_geom.len() >= 2
            && polyline_geo_length_m(&self.stage_56_geom) >= 1.5
    }

    pub fn default_label(idx: usize) -> String {
        if idx < 26 {
            let ch = (b'A' + idx as u8) as char;
            format!("Jalur {ch}")
        } else {
            format!("Jalur {}", idx + 1)
        }
    }

    pub fn sanitized(&self, fallback_idx: usize) -> Self {
        Self {
            id: if self.id.is_nil() {
                Uuid::new_v4()
            } else {
                self.id
            },
            name: if self.name.trim().is_empty() {
                Self::default_label(fallback_idx)
            } else {
                self.name.trim().to_string()
            },
            stage_45_geom: self.stage_45_geom.clone(),
            stage_56_geom: self.stage_56_geom.clone(),
            enabled: self.enabled,
        }
    }
}

fn polyline_geo_length_m(geom: &[[f64; 3]]) -> f64 {
    if geom.len() < 2 {
        return 0.0;
    }
    geom.windows(2)
        .map(|w| haversine_distance_m(w[0][0], w[0][1], w[1][0], w[1][1]).max(0.01))
        .sum()
}

/// Duplicates a `StagingLane` laterally by `offset_m` meters to build parallel Blue Buffer lanes in 1 click.
pub fn build_parallel_staging_lane(
    source: &StagingLane,
    offset_m: f64,
    to_right: bool,
    new_name: impl Into<String>,
) -> Option<StagingLane> {
    if source.geom.len() < 2 {
        return None;
    }
    let anchor = GeoAnchor::new(source.geom[0][0], source.geom[0][1]);
    let local_pts: Vec<[f64; 3]> = source
        .geom
        .iter()
        .map(|p| {
            let l = anchor.lng_lat_alt_to_local(p[0], p[1], p[2]);
            [l[0] as f64, l[1] as f64, l[2] as f64]
        })
        .collect();
    let sign = if to_right { 1.0 } else { -1.0 };
    let dist = offset_m.clamp(1.0, 40.0) * sign;
    let n = local_pts.len();
    let mut seg_rights: Vec<(f64, f64)> = Vec::with_capacity(n - 1);
    for w in local_pts.windows(2) {
        let dx = w[1][0] - w[0][0];
        let dz = w[1][2] - w[0][2];
        let len = (dx * dx + dz * dz).sqrt().max(1e-6);
        seg_rights.push((-dz / len, dx / len));
    }
    let mut out_geom = Vec::with_capacity(n);
    for i in 0..n {
        let (nx, nz) = if i == 0 {
            seg_rights[0]
        } else if i == n - 1 {
            seg_rights[n - 2]
        } else {
            let a = seg_rights[i - 1];
            let b = seg_rights[i];
            let sx = a.0 + b.0;
            let sz = a.1 + b.1;
            let sl = (sx * sx + sz * sz).sqrt();
            if sl > 1e-4 { (sx / sl, sz / sl) } else { a }
        };
        let p = local_pts[i];
        let (lng, lat, alt) = anchor.local_to_lng_lat_alt([
            (p[0] + nx * dist) as f32,
            p[1] as f32,
            (p[2] + nz * dist) as f32,
        ]);
        out_geom.push([lng, lat, alt]);
    }
    let mut copy = source.clone();
    copy.id = Uuid::new_v4();
    copy.name = new_name.into();
    copy.geom = out_geom;
    Some(copy)
}

/// Generates a single editable feeder polyline starting from the Orange end and passing
/// through the start points of every enabled Blue buffer lane (ordered nearest-neighbor from Orange end).
pub fn build_auto_blue_feeder_lane(cfg: &TrafficStagingConfig) -> Option<StagingLane> {
    let orange_end = cfg
        .stage_12_lanes
        .iter()
        .find(|l| l.enabled && l.geom.len() >= 2)
        .or_else(|| cfg.stage_12_lanes.iter().find(|l| l.geom.len() >= 2))
        .and_then(|l| l.geom.last().copied())?;
    let mut blue_starts: Vec<[f64; 3]> = cfg
        .stage_23_lanes
        .iter()
        .filter(|l| l.enabled && l.geom.len() >= 2)
        .filter_map(|l| l.geom.first().copied())
        .collect();
    if blue_starts.is_empty() {
        blue_starts = cfg
            .stage_23_lanes
            .iter()
            .filter(|l| l.geom.len() >= 2)
            .filter_map(|l| l.geom.first().copied())
            .collect();
    }
    if blue_starts.is_empty() {
        return None;
    }

    let anchor = GeoAnchor::new(orange_end[0], orange_end[1]);
    let mut pts: Vec<[f64; 3]> = vec![orange_end];
    let mut cur_local = anchor.lng_lat_alt_to_local(orange_end[0], orange_end[1], orange_end[2]);
    let mut remaining: Vec<([f64; 3], [f32; 3])> = blue_starts
        .into_iter()
        .map(|g| (g, anchor.lng_lat_alt_to_local(g[0], g[1], g[2])))
        .collect();

    while !remaining.is_empty() {
        let mut best_idx = 0usize;
        let mut best_d2 = f64::INFINITY;
        for (idx, (_, loc)) in remaining.iter().enumerate() {
            let dx = (loc[0] - cur_local[0]) as f64;
            let dz = (loc[2] - cur_local[2]) as f64;
            let d2 = dx * dx + dz * dz;
            if d2 < best_d2 {
                best_d2 = d2;
                best_idx = idx;
            }
        }
        let (geo, loc) = remaining.remove(best_idx);
        if best_d2.sqrt() >= 0.5 {
            pts.push(geo);
            cur_local = loc;
        }
    }

    if pts.len() < 2 {
        return None;
    }
    Some(StagingLane::new("Penghubung Buffer 1", pts))
}

/// Complete configuration for an `Antrean Berantai` / `Antrean Filter Buffer` (`traffic_staging`) animation,
/// stored in `anim.data["traffic_staging"]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficStagingConfig {
    /// Layout mode: classic 6-stage `Cascading` vs 4-color `FilterBypass` (Skenario Kuning).
    #[serde(default)]
    pub layout_mode: StagingLayoutMode,
    /// How vehicles enter Blue buffer lanes from Orange in `FilterBypass` mode (`DirectCurves` vs `SharedFeeder`).
    #[serde(default)]
    pub buffer_entry_mode: BufferEntryMode,
    /// Editable distributor/feeder polyline(s) connecting Orange end to Blue buffer starts (when `SharedFeeder` is active).
    #[serde(default)]
    pub blue_feeder_lanes: Vec<StagingLane>,
    /// Stage 1–2 feeder lanes (Orange Spawn in FilterBypass mode).
    #[serde(default)]
    pub stage_12_lanes: Vec<StagingLane>,
    /// Stage 2–3 parallel queue lanes (Blue Buffer Zone in FilterBypass mode).
    #[serde(default)]
    pub stage_23_lanes: Vec<StagingLane>,
    /// Stage 4–5 & 5–6 1-to-1 paired lanes (used in `Cascading` mode).
    #[serde(default)]
    pub stage_456_lanes: Vec<StagingPairedLane>,
    /// Stage 6–7 final bottleneck lane(s) (Pink Collector & Hold in FilterBypass mode).
    #[serde(default)]
    pub stage_67_lanes: Vec<StagingLane>,
    /// Green filtered bypass lanes (FilterBypass mode: directly from Orange end, filtered by `bypass_model_paths`).
    #[serde(default)]
    pub bypass_lanes: Vec<StagingLane>,
    /// Model paths routed into Green `bypass_lanes` in `FilterBypass` mode. All other models go to Blue -> Pink.
    #[serde(default)]
    pub bypass_model_paths: Vec<String>,
    /// Shared 3D vehicle model pool.
    #[serde(default)]
    pub vehicle_pool: Vec<TrafficVehicleEntry>,

    // --- Point 7 / Pink Exit Hold Cycle ---
    /// Pause duration at Point 7 / Pink end (seconds) before releasing each wave.
    #[serde(default = "default_exit_pause_sec")]
    pub exit_pause_sec: f64,
    /// Number of vehicles that exit & despawn at Point 7 / Pink end per wave before pausing again.
    #[serde(default = "default_exit_batch_count")]
    pub exit_batch_count: u32,
    /// Optional brief per-vehicle dwell pause at Point 7 / Pink end while gate is open.
    #[serde(default = "default_exit_vehicle_dwell_sec")]
    pub exit_vehicle_dwell_sec: f64,

    // --- Green Bypass Exit Hold Cycle (FilterBypass mode) ---
    /// Pause duration at Green bypass end (seconds) before releasing each wave.
    #[serde(default = "default_green_exit_pause_sec")]
    pub green_exit_pause_sec: f64,
    /// Number of vehicles that exit & despawn at Green bypass end per wave (1 = hold per vehicle).
    #[serde(default = "default_green_exit_batch_count")]
    pub green_exit_batch_count: u32,
    /// Optional per-vehicle dwell pause at Green bypass end while open.
    #[serde(default = "default_exit_vehicle_dwell_sec")]
    pub green_exit_vehicle_dwell_sec: f64,

    // --- Stateful Round-Robin Batching ---
    /// Vehicles released per lane turn from Stage 2–3 (D–G) across automatic Zone 3–4 into Stage 4–5.
    #[serde(default = "default_stage23_batch_size")]
    pub stage23_batch_size: u32,
    /// Vehicles released per lane turn from Stage 5–6 (A–C) into Stage 6–7.
    #[serde(default = "default_stage56_batch_size")]
    pub stage56_batch_size: u32,
    /// Brief clearance pause (seconds) when switching active round-robin lane to avoid crossing overlap.
    #[serde(default = "default_rr_switch_pause_sec")]
    pub round_robin_switch_pause_sec: f64,

    // --- Flow Speeds & Spacing ---
    /// Normal driving speed along straight/queue lanes (m/s).
    #[serde(default = "default_cruise_speed_mps")]
    pub cruise_speed_mps: f64,
    /// Driving speed while traversing automatic crossing Zone 3–4 and stage bridges (m/s).
    #[serde(default = "default_crossing_speed_mps")]
    pub crossing_speed_mps: f64,
    /// Bumper-to-bumper safe clearance gap during travel & queuing (meters).
    #[serde(default = "default_min_safe_gap_m")]
    pub min_safe_gap_m: f64,
    /// Minimum time interval between consecutive spawns at Point 1 per Stage 1–2 lane (seconds).
    #[serde(default = "default_spawn_interval_sec")]
    pub spawn_interval_sec: f64,

    // --- Optional Per-Stage Lane Capacity Caps (0 = Auto from physical polyline length) ---
    #[serde(default)]
    pub max_vehicles_per_12_lane: u32,
    #[serde(default)]
    pub max_vehicles_per_23_lane: u32,
    #[serde(default)]
    pub max_vehicles_per_45_lane: u32,
    #[serde(default)]
    pub max_vehicles_per_56_lane: u32,
    #[serde(default)]
    pub max_vehicles_per_67_lane: u32,
    #[serde(default)]
    pub max_vehicles_per_bypass_lane: u32,

    /// Pre-fill queues neatly at `t = 0` so congestion is immediately visible on Play.
    #[serde(default = "default_true")]
    pub prefill_initial: bool,
    /// Deterministic PRNG seed so Operator and Layar Besar produce identical trajectories.
    #[serde(default = "default_seed")]
    pub seed: u64,
    /// Legacy single-target `Gate Tiket Pelabuhan` ID (migrated into `target_gate_ids`).
    #[serde(default)]
    pub target_gate_id: Option<Uuid>,
    /// Optional downstream `Gate Tiket Pelabuhan` (`traffic_gate`) animation IDs to feed at the end of exit lanes.
    #[serde(default)]
    pub target_gate_ids: Vec<Uuid>,
}

fn default_exit_pause_sec() -> f64 {
    5.0
}
fn default_exit_batch_count() -> u32 {
    10
}
fn default_green_exit_pause_sec() -> f64 {
    4.0
}
fn default_green_exit_batch_count() -> u32 {
    3
}
fn default_exit_vehicle_dwell_sec() -> f64 {
    0.0
}
fn default_stage23_batch_size() -> u32 {
    2
}
fn default_stage56_batch_size() -> u32 {
    2
}
fn default_rr_switch_pause_sec() -> f64 {
    0.35
}
fn default_cruise_speed_mps() -> f64 {
    8.0
}
fn default_crossing_speed_mps() -> f64 {
    6.5
}
fn default_min_safe_gap_m() -> f64 {
    2.2
}
fn default_spawn_interval_sec() -> f64 {
    1.2
}
fn default_seed() -> u64 {
    20_261_206
}

impl Default for TrafficStagingConfig {
    fn default() -> Self {
        Self {
            layout_mode: StagingLayoutMode::Cascading,
            buffer_entry_mode: BufferEntryMode::DirectCurves,
            blue_feeder_lanes: Vec::new(),
            stage_12_lanes: Vec::new(),
            stage_23_lanes: Vec::new(),
            stage_456_lanes: Vec::new(),
            stage_67_lanes: Vec::new(),
            bypass_lanes: Vec::new(),
            bypass_model_paths: Vec::new(),
            vehicle_pool: Vec::new(),
            exit_pause_sec: default_exit_pause_sec(),
            exit_batch_count: default_exit_batch_count(),
            exit_vehicle_dwell_sec: default_exit_vehicle_dwell_sec(),
            green_exit_pause_sec: default_green_exit_pause_sec(),
            green_exit_batch_count: default_green_exit_batch_count(),
            green_exit_vehicle_dwell_sec: default_exit_vehicle_dwell_sec(),
            stage23_batch_size: default_stage23_batch_size(),
            stage56_batch_size: default_stage56_batch_size(),
            round_robin_switch_pause_sec: default_rr_switch_pause_sec(),
            cruise_speed_mps: default_cruise_speed_mps(),
            crossing_speed_mps: default_crossing_speed_mps(),
            min_safe_gap_m: default_min_safe_gap_m(),
            spawn_interval_sec: default_spawn_interval_sec(),
            max_vehicles_per_12_lane: 0,
            max_vehicles_per_23_lane: 0,
            max_vehicles_per_45_lane: 0,
            max_vehicles_per_56_lane: 0,
            max_vehicles_per_67_lane: 0,
            max_vehicles_per_bypass_lane: 0,
            prefill_initial: true,
            seed: default_seed(),
            target_gate_id: None,
            target_gate_ids: Vec::new(),
        }
    }
}

impl TrafficStagingConfig {
    pub fn is_filter_bypass(&self) -> bool {
        self.layout_mode == StagingLayoutMode::FilterBypass
    }

    pub fn uses_shared_blue_feeder(&self) -> bool {
        self.is_filter_bypass() && self.buffer_entry_mode == BufferEntryMode::SharedFeeder
    }

    pub fn model_goes_to_bypass(&self, model_path: &str) -> bool {
        self.bypass_model_paths.iter().any(|p| p == model_path)
    }

    pub fn sanitized(&self) -> Self {
        let is_fb = self.is_filter_bypass();
        let stage_12_lanes = self
            .stage_12_lanes
            .iter()
            .enumerate()
            .map(|(i, l)| {
                l.sanitized(if is_fb {
                    format!("Spawn {}", i + 1)
                } else {
                    format!("Pendekat {}", i + 1)
                })
            })
            .collect();
        let stage_23_lanes = self
            .stage_23_lanes
            .iter()
            .enumerate()
            .map(|(i, l)| {
                l.sanitized(if is_fb {
                    format!("Buffer {}", i + 1)
                } else {
                    StagingLane::default_stage23_label(i)
                })
            })
            .collect();
        let stage_456_lanes = self
            .stage_456_lanes
            .iter()
            .enumerate()
            .map(|(i, l)| l.sanitized(i))
            .collect();
        let stage_67_lanes = self
            .stage_67_lanes
            .iter()
            .enumerate()
            .map(|(i, l)| {
                l.sanitized(if is_fb {
                    format!("Akhir Pink {}", i + 1)
                } else {
                    format!("Jalur Akhir {}", i + 1)
                })
            })
            .collect();
        let bypass_lanes = self
            .bypass_lanes
            .iter()
            .enumerate()
            .map(|(i, l)| l.sanitized(format!("Filter Hijau {}", i + 1)))
            .collect();
        let blue_feeder_lanes = self
            .blue_feeder_lanes
            .iter()
            .enumerate()
            .map(|(i, l)| l.sanitized(format!("Penghubung Buffer {}", i + 1)))
            .collect();
        let bypass_model_paths: Vec<String> = self
            .bypass_model_paths
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let vehicle_pool = self
            .vehicle_pool
            .iter()
            .map(TrafficVehicleEntry::sanitized)
            .filter(|v| !v.model_path.is_empty())
            .collect();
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

        Self {
            layout_mode: self.layout_mode,
            buffer_entry_mode: self.buffer_entry_mode,
            blue_feeder_lanes,
            stage_12_lanes,
            stage_23_lanes,
            stage_456_lanes,
            stage_67_lanes,
            bypass_lanes,
            bypass_model_paths,
            vehicle_pool,
            exit_pause_sec: if self.exit_pause_sec.is_finite() {
                self.exit_pause_sec.clamp(0.5, 180.0)
            } else {
                default_exit_pause_sec()
            },
            exit_batch_count: self.exit_batch_count.clamp(1, 200),
            exit_vehicle_dwell_sec: if self.exit_vehicle_dwell_sec.is_finite() {
                self.exit_vehicle_dwell_sec.clamp(0.0, 15.0)
            } else {
                0.0
            },
            green_exit_pause_sec: if self.green_exit_pause_sec.is_finite() {
                self.green_exit_pause_sec.clamp(0.5, 180.0)
            } else {
                default_green_exit_pause_sec()
            },
            green_exit_batch_count: self.green_exit_batch_count.clamp(1, 200),
            green_exit_vehicle_dwell_sec: if self.green_exit_vehicle_dwell_sec.is_finite() {
                self.green_exit_vehicle_dwell_sec.clamp(0.0, 15.0)
            } else {
                0.0
            },
            stage23_batch_size: self.stage23_batch_size.clamp(1, 30),
            stage56_batch_size: self.stage56_batch_size.clamp(1, 30),
            round_robin_switch_pause_sec: if self.round_robin_switch_pause_sec.is_finite() {
                self.round_robin_switch_pause_sec.clamp(0.0, 5.0)
            } else {
                default_rr_switch_pause_sec()
            },
            cruise_speed_mps: if self.cruise_speed_mps.is_finite() {
                self.cruise_speed_mps.clamp(1.5, 45.0)
            } else {
                default_cruise_speed_mps()
            },
            crossing_speed_mps: if self.crossing_speed_mps.is_finite() {
                self.crossing_speed_mps.clamp(1.5, 40.0)
            } else {
                default_crossing_speed_mps()
            },
            min_safe_gap_m: if self.min_safe_gap_m.is_finite() {
                self.min_safe_gap_m.clamp(0.8, 25.0)
            } else {
                default_min_safe_gap_m()
            },
            spawn_interval_sec: if self.spawn_interval_sec.is_finite() {
                self.spawn_interval_sec.clamp(0.25, 25.0)
            } else {
                default_spawn_interval_sec()
            },
            max_vehicles_per_12_lane: self.max_vehicles_per_12_lane.min(80),
            max_vehicles_per_23_lane: self.max_vehicles_per_23_lane.min(80),
            max_vehicles_per_45_lane: self.max_vehicles_per_45_lane.min(80),
            max_vehicles_per_56_lane: self.max_vehicles_per_56_lane.min(80),
            max_vehicles_per_67_lane: self.max_vehicles_per_67_lane.min(80),
            max_vehicles_per_bypass_lane: self.max_vehicles_per_bypass_lane.min(80),
            prefill_initial: self.prefill_initial,
            seed: if self.seed == 0 {
                default_seed()
            } else {
                self.seed
            },
            target_gate_id: None,
            target_gate_ids: gate_ids,
        }
    }

    /// Returns human-readable descriptions of any missing required stages before playback can start.
    pub fn missing_parts_labels(&self) -> Vec<String> {
        let mut missing = Vec::new();
        if self.is_filter_bypass() {
            if !self.stage_12_lanes.iter().any(|l| l.enabled && l.is_valid()) {
                missing.push("Garis Oranye (Jalur Spawn)".to_string());
            }
            if !self.bypass_lanes.iter().any(|l| l.enabled && l.is_valid()) {
                missing.push("Garis Hijau (Jalur Filter)".to_string());
            }
            if !self.stage_23_lanes.iter().any(|l| l.enabled && l.is_valid()) {
                missing.push("Garis Biru (Buffer Zone)".to_string());
            }
            if self.uses_shared_blue_feeder()
                && !self
                    .blue_feeder_lanes
                    .iter()
                    .any(|l| l.enabled && l.is_valid())
            {
                missing.push("Garis Penghubung Oranye->Biru".to_string());
            }
            if !self.stage_67_lanes.iter().any(|l| l.enabled && l.is_valid()) {
                missing.push("Garis Pink (Akhir Buffer)".to_string());
            }
            if self.vehicle_pool.is_empty() {
                missing.push("Pool Model Kendaraan".to_string());
            }
            return missing;
        }
        if !self.stage_12_lanes.iter().any(|l| l.enabled && l.is_valid()) {
            missing.push("Jalur 1-2 (Pendekat)".to_string());
        }
        if !self.stage_23_lanes.iter().any(|l| l.enabled && l.is_valid()) {
            missing.push("Jalur 2-3 (Antre D-G)".to_string());
        }
        let enabled_456: Vec<&StagingPairedLane> =
            self.stage_456_lanes.iter().filter(|l| l.enabled).collect();
        if enabled_456.is_empty() {
            missing.push("Jalur 4-5 & 5-6 (Pasangan A-C)".to_string());
        } else {
            let incomplete: Vec<String> = enabled_456
                .iter()
                .filter(|l| !l.is_complete())
                .map(|l| l.name.clone())
                .collect();
            if !incomplete.is_empty() {
                missing.push(format!("Pasangan 4-5/5-6 belum lengkap: {}", incomplete.join(", ")));
            }
        }
        if !self.stage_67_lanes.iter().any(|l| l.enabled && l.is_valid()) {
            missing.push("Jalur 6-7 (Jalur Akhir)".to_string());
        }
        if self.vehicle_pool.is_empty() {
            missing.push("Pool Model Kendaraan".to_string());
        }
        missing
    }

    pub fn has_playable_setup(&self) -> bool {
        let has_12 = self.stage_12_lanes.iter().any(|l| l.enabled && l.is_valid());
        let has_23 = self.stage_23_lanes.iter().any(|l| l.enabled && l.is_valid());
        let has_67 = self.stage_67_lanes.iter().any(|l| l.enabled && l.is_valid());
        if self.is_filter_bypass() {
            let has_bypass = self.bypass_lanes.iter().any(|l| l.enabled && l.is_valid());
            let blue_ok = has_23
                && has_67
                && (!self.uses_shared_blue_feeder()
                    || self
                        .blue_feeder_lanes
                        .iter()
                        .any(|l| l.enabled && l.is_valid()));
            return has_12 && !self.vehicle_pool.is_empty() && (has_bypass || blue_ok);
        }
        let enabled_456: Vec<&StagingPairedLane> =
            self.stage_456_lanes.iter().filter(|l| l.enabled).collect();
        let has_456 = !enabled_456.is_empty() && enabled_456.iter().all(|l| l.is_complete());
        has_12 && has_23 && has_456 && has_67 && !self.vehicle_pool.is_empty()
    }

    /// Returns the first non-empty polyline in the config (for camera focus / map bounds / `anim.geom`).
    pub fn first_valid_geom(&self) -> Option<Vec<[f64; 3]>> {
        self.stage_12_lanes
            .iter()
            .find(|l| l.enabled && l.geom.len() >= 2)
            .or_else(|| self.stage_12_lanes.iter().find(|l| l.geom.len() >= 2))
            .map(|l| l.geom.clone())
            .or_else(|| {
                self.bypass_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
            .or_else(|| {
                self.blue_feeder_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
            .or_else(|| {
                self.stage_23_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
            .or_else(|| {
                self.stage_456_lanes
                    .iter()
                    .find(|l| l.stage_45_geom.len() >= 2)
                    .map(|l| l.stage_45_geom.clone())
            })
            .or_else(|| {
                self.stage_67_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
    }

    /// Collects every non-empty polyline across all stages (for bounds / camera framing).
    pub fn all_geoms(&self) -> Vec<&[[f64; 3]]> {
        let mut out = Vec::new();
        for l in &self.stage_12_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.bypass_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.blue_feeder_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.stage_23_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.stage_456_lanes {
            if l.stage_45_geom.len() >= 2 {
                out.push(l.stage_45_geom.as_slice());
            }
            if l.stage_56_geom.len() >= 2 {
                out.push(l.stage_56_geom.as_slice());
            }
        }
        for l in &self.stage_67_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        out
    }

    pub fn config_signature(&self, anchor: GeoAnchor) -> u64 {
        let mut h = DefaultHasher::new();
        anchor.origin_mx.to_bits().hash(&mut h);
        anchor.origin_my.to_bits().hash(&mut h);
        (self.layout_mode as u8).hash(&mut h);
        (self.buffer_entry_mode as u8).hash(&mut h);
        self.bypass_model_paths.hash(&mut h);
        self.exit_pause_sec.to_bits().hash(&mut h);
        self.exit_batch_count.hash(&mut h);
        self.exit_vehicle_dwell_sec.to_bits().hash(&mut h);
        self.green_exit_pause_sec.to_bits().hash(&mut h);
        self.green_exit_batch_count.hash(&mut h);
        self.green_exit_vehicle_dwell_sec.to_bits().hash(&mut h);
        self.stage23_batch_size.hash(&mut h);
        self.stage56_batch_size.hash(&mut h);
        self.round_robin_switch_pause_sec.to_bits().hash(&mut h);
        self.cruise_speed_mps.to_bits().hash(&mut h);
        self.crossing_speed_mps.to_bits().hash(&mut h);
        self.min_safe_gap_m.to_bits().hash(&mut h);
        self.spawn_interval_sec.to_bits().hash(&mut h);
        self.max_vehicles_per_12_lane.hash(&mut h);
        self.max_vehicles_per_23_lane.hash(&mut h);
        self.max_vehicles_per_45_lane.hash(&mut h);
        self.max_vehicles_per_56_lane.hash(&mut h);
        self.max_vehicles_per_67_lane.hash(&mut h);
        self.max_vehicles_per_bypass_lane.hash(&mut h);
        self.prefill_initial.hash(&mut h);
        self.seed.hash(&mut h);
        self.target_gate_id.hash(&mut h);
        self.target_gate_ids.hash(&mut h);

        for list in [
            &self.stage_12_lanes,
            &self.bypass_lanes,
            &self.blue_feeder_lanes,
            &self.stage_23_lanes,
            &self.stage_67_lanes,
        ] {
            list.len().hash(&mut h);
            for l in list {
                l.id.hash(&mut h);
                l.enabled.hash(&mut h);
                l.geom.len().hash(&mut h);
                for pt in &l.geom {
                    pt[0].to_bits().hash(&mut h);
                    pt[1].to_bits().hash(&mut h);
                    pt[2].to_bits().hash(&mut h);
                }
            }
        }
        self.stage_456_lanes.len().hash(&mut h);
        for l in &self.stage_456_lanes {
            l.id.hash(&mut h);
            l.enabled.hash(&mut h);
            for geom in [&l.stage_45_geom, &l.stage_56_geom] {
                geom.len().hash(&mut h);
                for pt in geom {
                    pt[0].to_bits().hash(&mut h);
                    pt[1].to_bits().hash(&mut h);
                    pt[2].to_bits().hash(&mut h);
                }
            }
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

pub fn is_traffic_staging_anim(anim: &Anim) -> bool {
    anim.anim_type
        .eq_ignore_ascii_case(TRAFFIC_STAGING_ANIM_TYPE)
}

pub fn parse_traffic_staging_config(anim: &Anim) -> TrafficStagingConfig {
    let mut cfg: TrafficStagingConfig = anim
        .data
        .get("traffic_staging")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.stage_12_lanes.is_empty()
        && cfg.stage_23_lanes.is_empty()
        && cfg.stage_456_lanes.is_empty()
        && cfg.stage_67_lanes.is_empty()
        && anim.geom.len() >= 2
    {
        cfg.stage_12_lanes
            .push(StagingLane::new("Pendekat 1", anim.geom.clone()));
    }
    cfg.sanitized()
}

pub fn write_traffic_staging_config(anim: &mut Anim, cfg: &TrafficStagingConfig) {
    let clean = cfg.sanitized();
    anim.anim_type = TRAFFIC_STAGING_ANIM_TYPE.to_string();
    anim.marker_id = None;
    if let Some(first) = clean.first_valid_geom() {
        anim.geom = first;
    } else {
        anim.geom.clear();
    }
    let mut obj = anim.data.as_object().cloned().unwrap_or_default();
    if let Ok(val) = serde_json::to_value(&clean) {
        obj.insert("traffic_staging".into(), val);
    }
    anim.data = serde_json::Value::Object(obj);
}

// ---------------------------------------------------------------------------
// Live Runtime Telemetry Snapshot (for Play Panel & Plot Editor Preview)
// ---------------------------------------------------------------------------

/// Live deterministic operator commands for `Antrean Berantai` / `Antrean Filter Buffer` (`traffic_staging`), synced to Layar Besar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum StagingLiveAction {
    /// Pause or resume vehicle spawning at Stage 1-2 so existing queues can drain completely.
    SetSpawnPaused { paused: bool },
    /// Live toggle Green Bypass end between normal bottleneck hold (`false`) and Free Flow (`true`).
    SetGreenFreeFlow { active: bool },
    /// Live toggle Pink Collector / Point 7 end between normal bottleneck hold (`false`) and Free Flow (`true`).
    SetPinkFreeFlow { active: bool },
}

#[derive(Debug, Clone, Default)]
pub struct TrafficStagingLiveStatus {
    pub is_filter_bypass: bool,
    pub has_bypass: bool,
    pub exit_is_draining: bool,
    pub exit_waiting_first_vehicle: bool,
    pub exit_pause_remaining_sec: f64,
    pub exit_batch_done: u32,
    pub exit_batch_target: u32,
    pub green_is_draining: bool,
    pub green_pause_remaining_sec: f64,
    pub green_free_flow: bool,
    pub pink_free_flow: bool,
    pub total_exited: u64,
    pub total_exited_green: u64,
    pub total_exited_pink: u64,
    pub total_vehicles: usize,
    pub count_12: usize,
    pub count_bypass: usize,
    pub count_23: usize,
    pub count_34_crossing: usize,
    pub count_45: usize,
    pub count_56: usize,
    pub count_67: usize,
    pub rr_23_lane_name: String,
    pub rr_23_sent_in_turn: u32,
    pub rr_23_batch_size: u32,
    pub rr_56_lane_name: String,
    pub rr_56_sent_in_turn: u32,
    pub rr_56_batch_size: u32,
    pub spawn_blocked_backpressure: bool,
    pub spawn_paused: bool,
}

// ---------------------------------------------------------------------------
// Deterministic SplitMix64 PRNG
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }
}

// ---------------------------------------------------------------------------
// Compiled Geometry & Smooth Cubic Bezier Bridge Builder
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct PolySample {
    x: f64,
    y: f64,
    z: f64,
    fx: f64,
    fz: f64,
}

#[derive(Debug, Clone)]
struct CompiledPoly {
    pts: Vec<[f64; 3]>,
    cum_dist: Vec<f64>,
    total_len: f64,
}

impl CompiledPoly {
    fn build(pts: Vec<[f64; 3]>) -> Option<Self> {
        if pts.len() < 2 {
            return None;
        }
        let mut cum = Vec::with_capacity(pts.len());
        cum.push(0.0);
        let mut total = 0.0;
        for w in pts.windows(2) {
            let seg = ((w[1][0] - w[0][0]).powi(2) + (w[1][2] - w[0][2]).powi(2)).sqrt();
            total += seg.max(1e-4);
            cum.push(total);
        }
        if total < 0.2 {
            return None;
        }
        Some(Self {
            pts,
            cum_dist: cum,
            total_len: total,
        })
    }

    fn from_geo(geom: &[[f64; 3]], anchor: GeoAnchor) -> Option<Self> {
        let local: Vec<[f64; 3]> = geom
            .iter()
            .map(|p| {
                let l = anchor.lng_lat_alt_to_local(p[0], p[1], p[2]);
                [l[0] as f64, l[1] as f64, l[2] as f64]
            })
            .collect();
        Self::build(local)
    }

    fn end_pt(&self) -> [f64; 3] {
        *self.pts.last().unwrap_or(&[0.0; 3])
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

    fn sample(&self, s: f64) -> PolySample {
        let clamped = s.clamp(0.0, self.total_len);
        let idx = match self
            .cum_dist
            .binary_search_by(|d| d.partial_cmp(&clamped).unwrap_or(std::cmp::Ordering::Equal))
        {
            Ok(i) => i.min(self.pts.len() - 2),
            Err(i) => i.saturating_sub(1).min(self.pts.len() - 2),
        };
        let d0 = self.cum_dist[idx];
        let d1 = self.cum_dist[idx + 1];
        let t = if d1 > d0 + 1e-6 {
            ((clamped - d0) / (d1 - d0)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let a = self.pts[idx];
        let b = self.pts[idx + 1];
        let dx = b[0] - a[0];
        let dz = b[2] - a[2];
        let len = (dx * dx + dz * dz).sqrt().max(1e-6);
        PolySample {
            x: a[0] + dx * t,
            y: a[1] + (b[1] - a[1]) * t,
            z: a[2] + dz * t,
            fx: dx / len,
            fz: dz / len,
        }
    }

    /// Projects an XZ world point onto this polyline, returning `(s_along_poly, dist_xz)`.
    fn project_point(&self, px: f64, pz: f64) -> (f64, f64) {
        let mut best_s = 0.0_f64;
        let mut best_dist_sq = f64::INFINITY;
        for idx in 0..(self.pts.len() - 1) {
            let a = self.pts[idx];
            let b = self.pts[idx + 1];
            let dx = b[0] - a[0];
            let dz = b[2] - a[2];
            let seg_len_sq = dx * dx + dz * dz;
            let t = if seg_len_sq > 1e-8 {
                (((px - a[0]) * dx + (pz - a[2]) * dz) / seg_len_sq).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let cx = a[0] + dx * t;
            let cz = a[2] + dz * t;
            let dsq = (px - cx).powi(2) + (pz - cz).powi(2);
            if dsq < best_dist_sq {
                best_dist_sq = dsq;
                let d0 = self.cum_dist[idx];
                let d1 = self.cum_dist[idx + 1];
                best_s = d0 + (d1 - d0) * t;
            }
        }
        (best_s, best_dist_sq.sqrt())
    }
}

/// Builds a smooth cubic Bezier polyline connecting arc-length `from_s` on `from` to `to_s` on `to`.
/// Returns `None` if endpoints already touch within 0.25 meters.
fn build_smooth_bridge_from_s_to_s(
    from: &CompiledPoly,
    from_s: f64,
    to: &CompiledPoly,
    to_s: f64,
    max_handle_m: f64,
) -> Option<CompiledPoly> {
    let s0 = from.sample(from_s);
    let s3 = to.sample(to_s);
    let p0 = [s0.x, s0.y, s0.z];
    let p3 = [s3.x, s3.y, s3.z];
    let dist = ((p3[0] - p0[0]).powi(2) + (p3[2] - p0[2]).powi(2)).sqrt();
    if dist < 0.25 {
        return None;
    }
    let handle = (dist * 0.38).clamp(0.8, max_handle_m.max(0.8));
    let p1 = [p0[0] + s0.fx * handle, p0[1], p0[2] + s0.fz * handle];
    let p2 = [p3[0] - s3.fx * handle, p3[1], p3[2] - s3.fz * handle];

    let steps = ((dist / 2.0).ceil() as usize).clamp(6, 24);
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

/// Builds a smooth cubic Bezier polyline connecting the end of `from` to arc-length `target_s` on `to`.
/// Returns `None` if endpoints already touch within 0.25 meters.
fn build_smooth_bridge_to_s(
    from: &CompiledPoly,
    to: &CompiledPoly,
    target_s: f64,
) -> Option<CompiledPoly> {
    build_smooth_bridge_from_s_to_s(from, from.total_len, to, target_s, 22.0)
}

/// Builds a smooth cubic Bezier polyline connecting the end of `from` to the start of `to`.
fn build_smooth_bridge(from: &CompiledPoly, to: &CompiledPoly) -> Option<CompiledPoly> {
    build_smooth_bridge_to_s(from, to, 0.0)
}

#[derive(Debug, Clone)]
struct CompiledFeederEntry {
    entry_s: f64,
    proj_dist: f64,
    bridge_poly: Option<CompiledPoly>,
}

#[derive(Debug, Clone)]
struct CompiledFeederTurnoff {
    leave_s: f64,
    landing_s: f64,
    bridge_poly: Option<CompiledPoly>,
}

fn compile_feeder_turnoff(feeder: &CompiledPoly, blue: &CompiledPoly) -> CompiledFeederTurnoff {
    let sp = blue.pts[0];
    let (proj_s, proj_dist) = feeder.project_point(sp[0], sp[2]);
    let turn_r = if proj_s >= 3.0 {
        3.5_f64.min(proj_s * 0.5)
    } else {
        proj_s * 0.4
    };
    let leave_s = (proj_s - turn_r).max(0.0);
    let landing_s = if proj_dist < 2.0 {
        3.0_f64.min(blue.total_len * 0.22)
    } else {
        0.0
    };
    let bridge_poly = build_smooth_bridge_from_s_to_s(feeder, leave_s, blue, landing_s, 10.0);
    CompiledFeederTurnoff {
        leave_s,
        landing_s,
        bridge_poly,
    }
}

fn compile_feeder_entry(
    orange: &CompiledPoly,
    feeder: &CompiledPoly,
    earliest_leave_s: f64,
) -> CompiledFeederEntry {
    let ep = orange.end_pt();
    let fp = feeder.pts[0];
    let dist = ((fp[0] - ep[0]).powi(2) + (fp[2] - ep[2]).powi(2)).sqrt();
    let (ox, oz) = orange.end_tangent();
    let fs = feeder.sample(0.0);
    let dot = (ox * fs.fx + oz * fs.fz).clamp(-1.0, 1.0);
    let sharp_corner = dot < 0.92; // > ~23 deg turn
    let entry_s = if dist < 2.0 && sharp_corner {
        3.5_f64
            .min(feeder.total_len * 0.2)
            .min((earliest_leave_s * 0.6).max(0.0))
    } else {
        0.0
    };
    let bridge_poly = build_smooth_bridge_from_s_to_s(orange, orange.total_len, feeder, entry_s, 12.0);
    CompiledFeederEntry {
        entry_s,
        proj_dist: dist,
        bridge_poly,
    }
}

/// Computes the nearest merge point `(merge_s, dist_m)` on `to_67` for the end of `from_56`.
/// Snaps to `0.0` when within 1.5m of the start so classic single-point merges stay exact,
/// and clamps away from Point 7 so merging vehicles still have room to exit cleanly.
fn resolve_56_to_67_merge_s(from_56: &CompiledPoly, to_67: &CompiledPoly) -> (f64, f64) {
    let ep = from_56.end_pt();
    let (raw_s, dist) = to_67.project_point(ep[0], ep[2]);
    let max_s = (to_67.total_len - 4.0).max(0.0);
    let merge_s = if raw_s < 1.5 {
        0.0
    } else {
        raw_s.min(max_s)
    };
    (merge_s, dist)
}

/// Generates local-space preview curves & merge dots into Stage 6–7 (Stage 5–6 in `Cascading`,
/// or Blue Buffer `Stage 2–3` -> Pink `Stage 6–7` in `FilterBypass` mode).
pub fn preview_auto_56_67_bridges(
    cfg: &TrafficStagingConfig,
    anchor: GeoAnchor,
) -> Vec<(Vec<[f32; 3]>, [f32; 3])> {
    let sources: Vec<CompiledPoly> = if cfg.is_filter_bypass() {
        cfg.stage_23_lanes
            .iter()
            .filter(|l| l.enabled && l.is_valid())
            .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
            .collect()
    } else {
        cfg.stage_456_lanes
            .iter()
            .filter(|l| l.enabled && l.stage_56_geom.len() >= 2)
            .filter_map(|l| CompiledPoly::from_geo(&l.stage_56_geom, anchor))
            .collect()
    };
    let s67: Vec<CompiledPoly> = cfg
        .stage_67_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();

    let mut out = Vec::new();
    for a in &sources {
        let best = s67
            .iter()
            .map(|b| {
                let (ms, d) = resolve_56_to_67_merge_s(a, b);
                (b, ms, d)
            })
            .min_by(|x, y| x.2.partial_cmp(&y.2).unwrap_or(std::cmp::Ordering::Equal));
        if let Some((b, merge_s, _)) = best {
            let sample = b.sample(merge_s);
            let merge_pt = [sample.x as f32, sample.y.max(0.45) as f32, sample.z as f32];
            let curve = build_smooth_bridge_to_s(a, b, merge_s)
                .map(|br| {
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect()
                })
                .unwrap_or_default();
            out.push((curve, merge_pt));
        }
    }
    out
}

/// Generates local-space preview polylines for automatic crossing bridges (Zone 3–4 in `Cascading`,
/// or Orange -> Blue & Orange -> Green in `FilterBypass` mode).
pub fn preview_auto_zone34_bridges(
    cfg: &TrafficStagingConfig,
    anchor: GeoAnchor,
) -> Vec<Vec<[f32; 3]>> {
    if cfg.is_filter_bypass() {
        let s12: Vec<CompiledPoly> = cfg
            .stage_12_lanes
            .iter()
            .filter(|l| l.enabled && l.is_valid())
            .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
            .collect();
        let s23: Vec<CompiledPoly> = cfg
            .stage_23_lanes
            .iter()
            .filter(|l| l.enabled && l.is_valid())
            .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
            .collect();
        let bypass: Vec<CompiledPoly> = cfg
            .bypass_lanes
            .iter()
            .filter(|l| l.enabled && l.is_valid())
            .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
            .collect();
        let feeders: Vec<CompiledPoly> = if cfg.uses_shared_blue_feeder() {
            cfg.blue_feeder_lanes
                .iter()
                .filter(|l| l.enabled && l.is_valid())
                .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
                .collect()
        } else {
            Vec::new()
        };
        let mut out = Vec::new();
        for a in &s12 {
            for b in &bypass {
                if let Some(br) = build_smooth_bridge(a, b) {
                    out.push(
                        br.pts
                            .iter()
                            .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                            .collect(),
                    );
                }
            }
        }
        if !feeders.is_empty() {
            for f in &feeders {
                let mut earliest_leave = f.total_len;
                for b in &s23 {
                    let to = compile_feeder_turnoff(f, b);
                    earliest_leave = earliest_leave.min(to.leave_s);
                    if let Some(br) = to.bridge_poly {
                        out.push(
                            br.pts
                                .iter()
                                .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                                .collect(),
                        );
                    }
                }
                for a in &s12 {
                    let ent = compile_feeder_entry(a, f, earliest_leave);
                    if let Some(br) = ent.bridge_poly {
                        out.push(
                            br.pts
                                .iter()
                                .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                                .collect(),
                        );
                    }
                }
            }
        } else {
            for a in &s12 {
                for b in &s23 {
                    if let Some(br) = build_smooth_bridge(a, b) {
                        out.push(
                            br.pts
                                .iter()
                                .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                                .collect(),
                        );
                    }
                }
            }
        }
        return out;
    }

    let s23: Vec<CompiledPoly> = cfg
        .stage_23_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();
    let s45: Vec<CompiledPoly> = cfg
        .stage_456_lanes
        .iter()
        .filter(|l| l.enabled && l.stage_45_geom.len() >= 2)
        .filter_map(|l| CompiledPoly::from_geo(&l.stage_45_geom, anchor))
        .collect();

    let mut out = Vec::with_capacity(s23.len() * s45.len());
    for a in &s23 {
        for b in &s45 {
            if let Some(br) = build_smooth_bridge(a, b) {
                out.push(
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
    if !cfg.bypass_lanes.is_empty() {
        let s12: Vec<CompiledPoly> = cfg
            .stage_12_lanes
            .iter()
            .filter(|l| l.enabled && l.is_valid())
            .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
            .collect();
        let bypass: Vec<CompiledPoly> = cfg
            .bypass_lanes
            .iter()
            .filter(|l| l.enabled && l.is_valid())
            .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
            .collect();
        for a in &s12 {
            for b in &bypass {
                if let Some(br) = build_smooth_bridge(a, b) {
                    out.push(
                        br.pts
                            .iter()
                            .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                            .collect(),
                    );
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Simulation Runtime State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CompiledLane {
    source_idx: usize,
    name: String,
    poly: CompiledPoly,
    spawn_cooldown: f64,
    pending_pool_idx: Option<usize>,
}

#[derive(Debug, Clone)]
struct CompiledPairedCorridor {
    source_idx: usize,
    name: String,
    poly_45: CompiledPoly,
    poly_56: CompiledPoly,
    bridge_45_56: Option<CompiledPoly>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VehicleStage {
    Stage12 {
        lane_idx: usize,
    },
    Bridge12To23 {
        from_12_idx: usize,
        to_23_idx: usize,
    },
    Bridge12ToFeeder {
        from_12_idx: usize,
        to_feeder_idx: usize,
    },
    BlueFeeder {
        lane_idx: usize,
    },
    BridgeFeederTo23 {
        from_feeder_idx: usize,
        to_23_idx: usize,
    },
    Bridge12ToBypass {
        from_12_idx: usize,
        to_bypass_idx: usize,
    },
    Bypass {
        lane_idx: usize,
    },
    Stage23 {
        lane_idx: usize,
    },
    Bridge23To67 {
        from_23_idx: usize,
        to_67_idx: usize,
    },
    Crossing34 {
        from_23_idx: usize,
        to_45_idx: usize,
    },
    Stage45 {
        corridor_idx: usize,
    },
    Bridge45To56 {
        corridor_idx: usize,
    },
    Stage56 {
        corridor_idx: usize,
    },
    Bridge56To67 {
        from_56_idx: usize,
        to_67_idx: usize,
    },
    Stage67 {
        lane_idx: usize,
    },
}

#[derive(Debug, Clone)]
struct StagingVehicle {
    id: u64,
    pool_idx: usize,
    stage: VehicleStage,
    /// Center-of-vehicle arc length along current polyline (`0 .. current_poly.total_len`).
    s: f64,
    speed: f64,
    length_m: f64,
    /// Target Blue Buffer lane index (`stage_23`) while traversing `Bridge12ToFeeder` / `BlueFeeder`.
    target_blue_idx: usize,
    /// Fade-out progress `[0.0 ..= 1.0]` once committed to despawn at Point 7 (for smooth disappear).
    despawning_progress: f64,
    is_despawning: bool,
}

/// Stateful round-robin batch dispatcher that remembers the exact active lane and remaining
/// batch quota whenever the downstream stage fills up!
#[derive(Debug, Clone)]
struct RoundRobinGate {
    current_lane: usize,
    dispatched_in_turn: u32,
    cooldown_sec: f64,
    /// Wait timer when `current_lane` has no vehicle ready at the front yet (prevents deadlock if a lane is empty).
    empty_wait_sec: f64,
}

impl RoundRobinGate {
    fn new() -> Self {
        Self {
            current_lane: 0,
            dispatched_in_turn: 0,
            cooldown_sec: 0.0,
            empty_wait_sec: 0.0,
        }
    }

    fn reset(&mut self) {
        self.current_lane = 0;
        self.dispatched_in_turn = 0;
        self.cooldown_sec = 0.0;
        self.empty_wait_sec = 0.0;
    }

    /// Records a dispatched vehicle from `current_lane`. Advances to next lane only after
    /// `dispatched_in_turn` reaches `batch_size`.
    fn record_dispatch(&mut self, batch_size: u32, num_lanes: usize, switch_pause_sec: f64) {
        if num_lanes == 0 {
            return;
        }
        self.dispatched_in_turn = self.dispatched_in_turn.saturating_add(1);
        self.empty_wait_sec = 0.0;
        if self.dispatched_in_turn >= batch_size.max(1) {
            self.current_lane = (self.current_lane + 1) % num_lanes;
            self.dispatched_in_turn = 0;
            self.cooldown_sec = switch_pause_sec.max(0.18);
        } else {
            // Brief headway between consecutive vehicles from the same lane
            self.cooldown_sec = 0.22;
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum ExitGatePhase {
    Holding {
        front_arrived: bool,
        timer_sec: f64,
    },
    Draining {
        exited_in_batch: u32,
        dwell_timer_sec: f64,
    },
}

#[derive(Debug, Clone)]
struct CompiledMergeBridge {
    /// Projected arc-length `s` along the target Stage 6–7 polyline where Stage 5–6 merges in.
    merge_s: f64,
    /// XZ distance from Stage 5–6 end to the merge point (used to pick nearest Stage 6–7 lane).
    proj_dist: f64,
    /// Optional smooth Bezier bridge from Stage 5–6 end into `merge_s` on Stage 6–7.
    bridge_poly: Option<CompiledPoly>,
}

#[derive(Debug, Clone)]
pub struct ExternalStagingExitVehicle {
    pub target_gate_id: Uuid,
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub overflow_s: f64,
}

/// Deterministic fixed-timestep (30 Hz) engine for `Antrean Berantai` (`traffic_staging`).
#[derive(Debug, Clone)]
pub struct TrafficStagingSimEngine {
    cfg: TrafficStagingConfig,
    stage_12: Vec<CompiledLane>,
    stage_23: Vec<CompiledLane>,
    stage_456: Vec<CompiledPairedCorridor>,
    stage_67: Vec<CompiledLane>,
    bypass_lanes: Vec<CompiledLane>,
    blue_feeders: Vec<CompiledLane>,
    /// Precompiled bridges: `i * stage_23.len() + j`
    bridges_12_23: Vec<Option<CompiledPoly>>,
    /// Precompiled bridges: `i * blue_feeders.len() + f` (FilterBypass Orange -> Shared Blue Feeder)
    bridges_12_feeder: Vec<CompiledFeederEntry>,
    /// Precompiled turn-offs: `f * stage_23.len() + j` (FilterBypass Shared Blue Feeder -> Blue Buffer)
    feeder_turnoffs: Vec<CompiledFeederTurnoff>,
    /// Precompiled bridges: `i * bypass_lanes.len() + j` (FilterBypass Orange -> Green)
    bridges_12_bypass: Vec<Option<CompiledPoly>>,
    /// Precompiled automatic Zone 3–4 crossing bridges: `i * stage_456.len() + j`
    bridges_23_45: Vec<Option<CompiledPoly>>,
    /// Precompiled Stage 2–3 -> Stage 6–7 T-junction merge bridges (FilterBypass Blue -> Pink)
    bridges_23_67: Vec<CompiledMergeBridge>,
    /// Precompiled Stage 5–6 -> Stage 6–7 T-junction merge bridges: `k * stage_67.len() + m`
    bridges_56_67: Vec<CompiledMergeBridge>,

    vehicles: Vec<StagingVehicle>,
    rr_23: RoundRobinGate,
    rr_56: RoundRobinGate,
    /// Brief per-lane cooldown for upstream T-junction backfill onto empty upper sections of Stage 6–7.
    backfill_67_cooldown: Vec<f64>,
    exit_gate: ExitGatePhase,
    green_exit_gate: ExitGatePhase,
    green_free_flow: bool,
    pink_free_flow: bool,
    total_exited: u64,
    total_exited_green: u64,
    total_exited_pink: u64,
    spawn_blocked_backpressure: bool,
    spawn_paused: bool,
    external_gate_targets: Vec<GateExternalTargetState>,
    pending_exit_handoffs: Vec<ExternalStagingExitVehicle>,
    applied_events: Vec<(f64, StagingLiveAction)>,
    next_event_cursor: usize,

    rng: SplitMix64,
    next_vehicle_id: u64,
    sim_time: f64,
    render_alpha_sec: f64,
}

impl TrafficStagingSimEngine {
    pub fn new(cfg: &TrafficStagingConfig, anchor: GeoAnchor) -> Self {
        let clean = cfg.sanitized();

        let stage_12: Vec<CompiledLane> = clean
            .stage_12_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    name: l.name.clone(),
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.1 * i as f64,
                    pending_pool_idx: None,
                })
            })
            .collect();

        let stage_23: Vec<CompiledLane> = clean
            .stage_23_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    name: l.name.clone(),
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.0,
                    pending_pool_idx: None,
                })
            })
            .collect();

        let stage_456: Vec<CompiledPairedCorridor> = clean
            .stage_456_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_complete())
            .filter_map(|(i, l)| {
                let poly_45 = CompiledPoly::from_geo(&l.stage_45_geom, anchor)?;
                let poly_56 = CompiledPoly::from_geo(&l.stage_56_geom, anchor)?;
                let bridge_45_56 = build_smooth_bridge(&poly_45, &poly_56);
                Some(CompiledPairedCorridor {
                    source_idx: i,
                    name: l.name.clone(),
                    poly_45,
                    poly_56,
                    bridge_45_56,
                })
            })
            .collect();

        let stage_67: Vec<CompiledLane> = clean
            .stage_67_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    name: l.name.clone(),
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.0,
                    pending_pool_idx: None,
                })
            })
            .collect();

        let bypass_lanes: Vec<CompiledLane> = clean
            .bypass_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    name: l.name.clone(),
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.0,
                    pending_pool_idx: None,
                })
            })
            .collect();

        let blue_feeders: Vec<CompiledLane> = if clean.uses_shared_blue_feeder() {
            clean
                .blue_feeder_lanes
                .iter()
                .enumerate()
                .filter(|(_, l)| l.enabled && l.is_valid())
                .filter_map(|(i, l)| {
                    Some(CompiledLane {
                        source_idx: i,
                        name: l.name.clone(),
                        poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                        spawn_cooldown: 0.0,
                        pending_pool_idx: None,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };

        let mut bridges_12_23 = Vec::with_capacity(stage_12.len() * stage_23.len());
        for a in &stage_12 {
            for b in &stage_23 {
                bridges_12_23.push(build_smooth_bridge(&a.poly, &b.poly));
            }
        }

        let mut feeder_turnoffs = Vec::with_capacity(blue_feeders.len() * stage_23.len());
        let mut earliest_feeder_leave = Vec::with_capacity(blue_feeders.len());
        for f in &blue_feeders {
            let mut min_leave = f.poly.total_len;
            for b in &stage_23 {
                let to = compile_feeder_turnoff(&f.poly, &b.poly);
                min_leave = min_leave.min(to.leave_s);
                feeder_turnoffs.push(to);
            }
            earliest_feeder_leave.push(min_leave);
        }

        let mut bridges_12_feeder = Vec::with_capacity(stage_12.len() * blue_feeders.len());
        for a in &stage_12 {
            for (fi, f) in blue_feeders.iter().enumerate() {
                bridges_12_feeder.push(compile_feeder_entry(
                    &a.poly,
                    &f.poly,
                    earliest_feeder_leave[fi],
                ));
            }
        }

        let mut bridges_12_bypass = Vec::with_capacity(stage_12.len() * bypass_lanes.len());
        for a in &stage_12 {
            for b in &bypass_lanes {
                bridges_12_bypass.push(build_smooth_bridge(&a.poly, &b.poly));
            }
        }

        let mut bridges_23_45 = Vec::with_capacity(stage_23.len() * stage_456.len());
        for a in &stage_23 {
            for b in &stage_456 {
                bridges_23_45.push(build_smooth_bridge(&a.poly, &b.poly_45));
            }
        }

        let mut bridges_23_67 = Vec::with_capacity(stage_23.len() * stage_67.len());
        for a in &stage_23 {
            for b in &stage_67 {
                let (merge_s, proj_dist) = resolve_56_to_67_merge_s(&a.poly, &b.poly);
                let bridge_poly = build_smooth_bridge_to_s(&a.poly, &b.poly, merge_s);
                bridges_23_67.push(CompiledMergeBridge {
                    merge_s,
                    proj_dist,
                    bridge_poly,
                });
            }
        }

        let mut bridges_56_67 = Vec::with_capacity(stage_456.len() * stage_67.len());
        for a in &stage_456 {
            for b in &stage_67 {
                let (merge_s, proj_dist) = resolve_56_to_67_merge_s(&a.poly_56, &b.poly);
                let bridge_poly = build_smooth_bridge_to_s(&a.poly_56, &b.poly, merge_s);
                bridges_56_67.push(CompiledMergeBridge {
                    merge_s,
                    proj_dist,
                    bridge_poly,
                });
            }
        }

        let backfill_len = if clean.is_filter_bypass() {
            stage_23.len()
        } else {
            stage_456.len()
        };
        let mut engine = Self {
            rng: SplitMix64::new(clean.seed),
            cfg: clean,
            stage_12,
            stage_23,
            stage_456,
            stage_67,
            bypass_lanes,
            blue_feeders,
            bridges_12_23,
            bridges_12_feeder,
            feeder_turnoffs,
            bridges_12_bypass,
            bridges_23_45,
            bridges_23_67,
            bridges_56_67,
            vehicles: Vec::new(),
            rr_23: RoundRobinGate::new(),
            rr_56: RoundRobinGate::new(),
            backfill_67_cooldown: vec![0.0; backfill_len],
            exit_gate: ExitGatePhase::Holding {
                front_arrived: false,
                timer_sec: 0.0,
            },
            green_exit_gate: ExitGatePhase::Holding {
                front_arrived: false,
                timer_sec: 0.0,
            },
            green_free_flow: false,
            pink_free_flow: false,
            total_exited: 0,
            total_exited_green: 0,
            total_exited_pink: 0,
            spawn_blocked_backpressure: false,
            spawn_paused: false,
            external_gate_targets: Vec::new(),
            pending_exit_handoffs: Vec::new(),
            applied_events: Vec::new(),
            next_event_cursor: 0,
            next_vehicle_id: 1,
            sim_time: 0.0,
            render_alpha_sec: 0.0,
        };
        if engine.cfg.prefill_initial && engine.is_ready() {
            engine.seed_prefill();
        }
        engine
    }

    pub fn set_external_gate_targets(&mut self, targets: Vec<GateExternalTargetState>) {
        self.external_gate_targets = targets;
        if self.external_gate_targets.is_empty() {
            self.pending_exit_handoffs.clear();
        }
    }

    pub fn take_exited_vehicles(&mut self) -> Vec<ExternalStagingExitVehicle> {
        std::mem::take(&mut self.pending_exit_handoffs)
    }

    fn is_ready(&self) -> bool {
        if self.cfg.is_filter_bypass() {
            return !self.stage_12.is_empty()
                && !self.cfg.vehicle_pool.is_empty()
                && (!self.bypass_lanes.is_empty()
                    || (!self.stage_23.is_empty() && !self.stage_67.is_empty()));
        }
        !self.stage_12.is_empty()
            && !self.stage_23.is_empty()
            && !self.stage_456.is_empty()
            && !self.stage_67.is_empty()
            && !self.cfg.vehicle_pool.is_empty()
    }

    pub fn reset(&mut self) {
        self.vehicles.clear();
        self.rr_23.reset();
        self.rr_56.reset();
        self.backfill_67_cooldown.fill(0.0);
        self.exit_gate = ExitGatePhase::Holding {
            front_arrived: false,
            timer_sec: 0.0,
        };
        self.green_exit_gate = ExitGatePhase::Holding {
            front_arrived: false,
            timer_sec: 0.0,
        };
        self.green_free_flow = false;
        self.pink_free_flow = false;
        self.total_exited = 0;
        self.total_exited_green = 0;
        self.total_exited_pink = 0;
        self.spawn_blocked_backpressure = false;
        self.spawn_paused = false;
        self.pending_exit_handoffs.clear();
        self.applied_events.clear();
        self.next_event_cursor = 0;
        self.rng = SplitMix64::new(self.cfg.seed);
        self.next_vehicle_id = 1;
        self.sim_time = 0.0;
        self.render_alpha_sec = 0.0;
        for (i, l) in self.stage_12.iter_mut().enumerate() {
            l.spawn_cooldown = 0.1 * i as f64;
            l.pending_pool_idx = None;
        }
        if self.cfg.prefill_initial && self.is_ready() {
            self.seed_prefill();
        }
    }

    fn pick_pool_index(&mut self) -> usize {
        let pool = &self.cfg.vehicle_pool;
        if pool.len() <= 1 {
            return 0;
        }
        let total_w: f64 = pool.iter().map(|v| (v.weight as f64).max(0.05)).sum();
        let mut r = self.rng.next_f64() * total_w;
        for (i, v) in pool.iter().enumerate() {
            r -= (v.weight as f64).max(0.05);
            if r <= 0.0 {
                return i;
            }
        }
        pool.len() - 1
    }

    /// Pre-populates queues neatly across stages 6–7, 5–6, 4–5, 2–3, and 1–2 (leaving Zone 3–4 clear!)
    /// so the congestion looks realistic immediately upon hitting Play.
    fn seed_prefill(&mut self) {
        let gap = self.cfg.min_safe_gap_m;
        if self.cfg.is_filter_bypass() {
            self.seed_prefill_filter_bypass(gap);
            return;
        }

        let has_bypass = !self.bypass_lanes.is_empty();
        let all_indices: Vec<usize> = (0..self.cfg.vehicle_pool.len()).collect();
        let green_indices: Vec<usize> = self
            .cfg
            .vehicle_pool
            .iter()
            .enumerate()
            .filter(|(_, e)| self.cfg.model_goes_to_bypass(&e.model_path))
            .map(|(i, _)| i)
            .collect();
        let main_indices: Vec<usize> = if has_bypass {
            let non_green: Vec<usize> = self
                .cfg
                .vehicle_pool
                .iter()
                .enumerate()
                .filter(|(_, e)| !self.cfg.model_goes_to_bypass(&e.model_path))
                .map(|(i, _)| i)
                .collect();
            if non_green.is_empty() {
                all_indices.clone()
            } else {
                non_green
            }
        } else {
            all_indices.clone()
        };

        // Fill helper for any straight stage lane from its front endpoint backwards using allowed pool subset
        let fill_lane = |vehicles: &mut Vec<StagingVehicle>,
                         next_id: &mut u64,
                         rng: &mut SplitMix64,
                         pool: &[TrafficVehicleEntry],
                         subset: &[usize],
                         stage: VehicleStage,
                         lane_len: f64,
                         cap: u32| {
            if subset.is_empty() {
                return;
            }
            let max_n = if cap > 0 { cap as usize } else { 80 };
            let mut cursor_front = lane_len;
            for _ in 0..max_n {
                // Pick vehicle deterministically from allowed subset
                let pool_idx = if subset.len() == 1 {
                    subset[0]
                } else {
                    let total_w: f64 = subset
                        .iter()
                        .map(|&i| (pool[i].weight as f64).max(0.05))
                        .sum();
                    let mut r = rng.next_f64() * total_w;
                    let mut picked = *subset.last().unwrap();
                    for &i in subset {
                        r -= (pool[i].weight as f64).max(0.05);
                        if r <= 0.0 {
                            picked = i;
                            break;
                        }
                    }
                    picked
                };
                let length_m = pool[pool_idx].length_m.clamp(1.2, 24.0);
                let s = cursor_front - 0.5 * length_m;
                if s < 0.5 * length_m {
                    // Always allow at least 1 vehicle on very short lanes if currently empty
                    if cursor_front == lane_len && lane_len >= 1.0 {
                        let id = *next_id;
                        *next_id += 1;
                        vehicles.push(StagingVehicle {
                            id,
                            pool_idx,
                            stage,
                            s: (lane_len * 0.5).max(0.2),
                            speed: 0.0,
                            length_m,
                            target_blue_idx: 0,
                            despawning_progress: 0.0,
                            is_despawning: false,
                        });
                    }
                    break;
                }
                let id = *next_id;
                *next_id += 1;
                vehicles.push(StagingVehicle {
                    id,
                    pool_idx,
                    stage,
                    s,
                    speed: 0.0,
                    length_m,
                    target_blue_idx: 0,
                    despawning_progress: 0.0,
                    is_despawning: false,
                });
                cursor_front = s - 0.5 * length_m - gap;
            }
        };

        // 0. Optional Green Filter Bypass lanes (fill ONLY with filtered models)
        if has_bypass && !green_indices.is_empty() {
            for i in 0..self.bypass_lanes.len() {
                let len = self.bypass_lanes[i].poly.total_len;
                fill_lane(
                    &mut self.vehicles,
                    &mut self.next_vehicle_id,
                    &mut self.rng,
                    &self.cfg.vehicle_pool,
                    &green_indices,
                    VehicleStage::Bypass { lane_idx: i },
                    len,
                    self.cfg.max_vehicles_per_bypass_lane,
                );
            }
            if self
                .vehicles
                .iter()
                .any(|v| matches!(v.stage, VehicleStage::Bypass { .. }))
            {
                self.green_exit_gate = ExitGatePhase::Holding {
                    front_arrived: true,
                    timer_sec: 0.0,
                };
            }
        }

        // 1. Stage 6–7
        for i in 0..self.stage_67.len() {
            let len = self.stage_67[i].poly.total_len;
            fill_lane(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                &self.cfg.vehicle_pool,
                &main_indices,
                VehicleStage::Stage67 { lane_idx: i },
                len,
                self.cfg.max_vehicles_per_67_lane,
            );
        }
        // Front vehicle is already stopped at Point 7 -> start initial pause countdown immediately!
        if self
            .vehicles
            .iter()
            .any(|v| matches!(v.stage, VehicleStage::Stage67 { .. }))
        {
            self.exit_gate = ExitGatePhase::Holding {
                front_arrived: true,
                timer_sec: 0.0,
            };
        }

        // 2. Stage 5–6 and Stage 4–5
        for k in 0..self.stage_456.len() {
            let len_56 = self.stage_456[k].poly_56.total_len;
            fill_lane(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                &self.cfg.vehicle_pool,
                &main_indices,
                VehicleStage::Stage56 { corridor_idx: k },
                len_56,
                self.cfg.max_vehicles_per_56_lane,
            );
            let len_45 = self.stage_456[k].poly_45.total_len;
            fill_lane(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                &self.cfg.vehicle_pool,
                &main_indices,
                VehicleStage::Stage45 { corridor_idx: k },
                len_45,
                self.cfg.max_vehicles_per_45_lane,
            );
        }

        // 3. Stage 2–3 (Zone 3–4 intentionally stays empty!)
        for i in 0..self.stage_23.len() {
            let len = self.stage_23[i].poly.total_len;
            fill_lane(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                &self.cfg.vehicle_pool,
                &main_indices,
                VehicleStage::Stage23 { lane_idx: i },
                len,
                self.cfg.max_vehicles_per_23_lane,
            );
        }

        // 4. Stage 1–2 (mixed pool)
        for i in 0..self.stage_12.len() {
            let len = self.stage_12[i].poly.total_len;
            fill_lane(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                &self.cfg.vehicle_pool,
                &all_indices,
                VehicleStage::Stage12 { lane_idx: i },
                len,
                self.cfg.max_vehicles_per_12_lane,
            );
        }
    }

    fn seed_prefill_filter_bypass(&mut self, gap: f64) {
        let pool = &self.cfg.vehicle_pool;
        let green_indices: Vec<usize> = pool
            .iter()
            .enumerate()
            .filter(|(_, e)| self.cfg.model_goes_to_bypass(&e.model_path))
            .map(|(i, _)| i)
            .collect();
        let buffer_indices: Vec<usize> = pool
            .iter()
            .enumerate()
            .filter(|(_, e)| !self.cfg.model_goes_to_bypass(&e.model_path))
            .map(|(i, _)| i)
            .collect();
        let all_indices: Vec<usize> = (0..pool.len()).collect();

        let fill_subset = |vehicles: &mut Vec<StagingVehicle>,
                           next_id: &mut u64,
                           rng: &mut SplitMix64,
                           subset: &[usize],
                           stage: VehicleStage,
                           lane_len: f64,
                           cap: u32| {
            if subset.is_empty() {
                return;
            }
            let max_n = if cap > 0 { cap as usize } else { 80 };
            let mut cursor_front = lane_len;
            let total_w: f64 = subset
                .iter()
                .map(|&i| (pool[i].weight as f64).max(0.05))
                .sum();
            for _ in 0..max_n {
                let mut r = rng.next_f64() * total_w;
                let mut picked = *subset.last().unwrap_or(&0);
                for &idx in subset {
                    r -= (pool[idx].weight as f64).max(0.05);
                    if r <= 0.0 {
                        picked = idx;
                        break;
                    }
                }
                let length_m = pool[picked].length_m.clamp(1.2, 24.0);
                let s = cursor_front - 0.5 * length_m;
                if s < 0.5 * length_m {
                    if cursor_front == lane_len && lane_len >= 1.0 {
                        let id = *next_id;
                        *next_id += 1;
                        vehicles.push(StagingVehicle {
                            id,
                            pool_idx: picked,
                            stage,
                            s: (lane_len * 0.5).max(0.2),
                            speed: 0.0,
                            length_m,
                            target_blue_idx: 0,
                            despawning_progress: 0.0,
                            is_despawning: false,
                        });
                    }
                    break;
                }
                let id = *next_id;
                *next_id += 1;
                vehicles.push(StagingVehicle {
                    id,
                    pool_idx: picked,
                    stage,
                    s,
                    speed: 0.0,
                    length_m,
                    target_blue_idx: 0,
                    despawning_progress: 0.0,
                    is_despawning: false,
                });
                cursor_front = s - 0.5 * length_m - gap;
            }
        };

        // 1. Green bypass lanes: fill ONLY with filtered bypass models!
        let green_sub = if !green_indices.is_empty() {
            green_indices.as_slice()
        } else if self.stage_23.is_empty() {
            all_indices.as_slice()
        } else {
            &[]
        };
        for i in 0..self.bypass_lanes.len() {
            let len = self.bypass_lanes[i].poly.total_len;
            fill_subset(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                green_sub,
                VehicleStage::Bypass { lane_idx: i },
                len,
                self.cfg.max_vehicles_per_bypass_lane,
            );
        }
        if self
            .vehicles
            .iter()
            .any(|v| matches!(v.stage, VehicleStage::Bypass { .. }))
        {
            self.green_exit_gate = ExitGatePhase::Holding {
                front_arrived: true,
                timer_sec: 0.0,
            };
        }

        // 2. Pink (Stage 6-7) & Blue Buffer (Stage 2-3): fill ONLY with non-bypass models!
        let buf_sub = if !buffer_indices.is_empty() {
            buffer_indices.as_slice()
        } else if self.bypass_lanes.is_empty() {
            all_indices.as_slice()
        } else {
            &[]
        };
        for i in 0..self.stage_67.len() {
            let len = self.stage_67[i].poly.total_len;
            fill_subset(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                buf_sub,
                VehicleStage::Stage67 { lane_idx: i },
                len,
                self.cfg.max_vehicles_per_67_lane,
            );
        }
        if self
            .vehicles
            .iter()
            .any(|v| matches!(v.stage, VehicleStage::Stage67 { .. }))
        {
            self.exit_gate = ExitGatePhase::Holding {
                front_arrived: true,
                timer_sec: 0.0,
            };
        }
        for i in 0..self.stage_23.len() {
            let len = self.stage_23[i].poly.total_len;
            fill_subset(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                buf_sub,
                VehicleStage::Stage23 { lane_idx: i },
                len,
                self.cfg.max_vehicles_per_23_lane,
            );
        }

        // 3. Orange Spawn (Stage 1-2): fill with mixed vehicles from full pool!
        for i in 0..self.stage_12.len() {
            let len = self.stage_12[i].poly.total_len;
            fill_subset(
                &mut self.vehicles,
                &mut self.next_vehicle_id,
                &mut self.rng,
                &all_indices,
                VehicleStage::Stage12 { lane_idx: i },
                len,
                self.cfg.max_vehicles_per_12_lane,
            );
        }
    }

    fn events_compatible(
        prev: &[(f64, StagingLiveAction)],
        next: &[(f64, StagingLiveAction)],
        sim_time: f64,
    ) -> bool {
        if next.len() < prev.len() {
            return false;
        }
        for (a, b) in prev.iter().zip(next.iter()) {
            if (a.0 - b.0).abs() > 1e-4 || a.1 != b.1 {
                return false;
            }
        }
        for &(ev_t, _) in &next[prev.len()..] {
            if ev_t + 1e-4 < sim_time {
                return false;
            }
        }
        true
    }

    pub fn advance_to(&mut self, target_elapsed_sec: f64) {
        self.advance_to_with_events(target_elapsed_sec, &[]);
    }

    pub fn advance_to_with_events(
        &mut self,
        target_elapsed_sec: f64,
        events: &[(f64, StagingLiveAction)],
    ) {
        if !self.is_ready() {
            return;
        }
        let target = target_elapsed_sec.max(0.0);
        let events_changed = !Self::events_compatible(&self.applied_events, events, self.sim_time);
        if target + 1e-4 < self.sim_time || events_changed {
            self.reset();
        }
        self.applied_events.clear();
        self.applied_events.extend_from_slice(events);

        let max_steps = 18_000;
        let mut steps = 0;
        while self.sim_time + FIXED_DT <= target + 1e-9 && steps < max_steps {
            self.apply_due_events();
            self.step(FIXED_DT);
            self.sim_time += FIXED_DT;
            steps += 1;
        }
        self.apply_due_events();
        self.render_alpha_sec = (target - self.sim_time).clamp(0.0, FIXED_DT);
    }

    fn apply_due_events(&mut self) {
        while self.next_event_cursor < self.applied_events.len() {
            let (ev_t, act) = self.applied_events[self.next_event_cursor];
            if ev_t > self.sim_time + 1e-4 {
                break;
            }
            self.next_event_cursor += 1;
            match act {
                StagingLiveAction::SetSpawnPaused { paused } => {
                    self.spawn_paused = paused;
                }
                StagingLiveAction::SetGreenFreeFlow { active } => {
                    self.green_free_flow = active;
                    if active {
                        self.green_exit_gate = ExitGatePhase::Draining {
                            exited_in_batch: 0,
                            dwell_timer_sec: 0.0,
                        };
                    } else {
                        self.green_exit_gate = ExitGatePhase::Holding {
                            front_arrived: false,
                            timer_sec: 0.0,
                        };
                    }
                }
                StagingLiveAction::SetPinkFreeFlow { active } => {
                    self.pink_free_flow = active;
                    if active {
                        self.exit_gate = ExitGatePhase::Draining {
                            exited_in_batch: 0,
                            dwell_timer_sec: 0.0,
                        };
                    } else {
                        self.exit_gate = ExitGatePhase::Holding {
                            front_arrived: false,
                            timer_sec: 0.0,
                        };
                    }
                }
            }
        }
    }

    fn poly_for_stage(&self, stage: VehicleStage) -> Option<&CompiledPoly> {
        match stage {
            VehicleStage::Stage12 { lane_idx } => self.stage_12.get(lane_idx).map(|l| &l.poly),
            VehicleStage::Bridge12To23 {
                from_12_idx,
                to_23_idx,
            } => self
                .bridges_12_23
                .get(from_12_idx * self.stage_23.len() + to_23_idx)
                .and_then(|o| o.as_ref()),
            VehicleStage::Bridge12ToFeeder {
                from_12_idx,
                to_feeder_idx,
            } => self
                .bridges_12_feeder
                .get(from_12_idx * self.blue_feeders.len() + to_feeder_idx)
                .and_then(|e| e.bridge_poly.as_ref()),
            VehicleStage::BlueFeeder { lane_idx } => {
                self.blue_feeders.get(lane_idx).map(|l| &l.poly)
            }
            VehicleStage::BridgeFeederTo23 {
                from_feeder_idx,
                to_23_idx,
            } => self
                .feeder_turnoffs
                .get(from_feeder_idx * self.stage_23.len() + to_23_idx)
                .and_then(|to| to.bridge_poly.as_ref()),
            VehicleStage::Bridge12ToBypass {
                from_12_idx,
                to_bypass_idx,
            } => self
                .bridges_12_bypass
                .get(from_12_idx * self.bypass_lanes.len() + to_bypass_idx)
                .and_then(|o| o.as_ref()),
            VehicleStage::Bypass { lane_idx } => self.bypass_lanes.get(lane_idx).map(|l| &l.poly),
            VehicleStage::Stage23 { lane_idx } => self.stage_23.get(lane_idx).map(|l| &l.poly),
            VehicleStage::Bridge23To67 {
                from_23_idx,
                to_67_idx,
            } => self
                .bridges_23_67
                .get(from_23_idx * self.stage_67.len() + to_67_idx)
                .and_then(|mb| mb.bridge_poly.as_ref()),
            VehicleStage::Crossing34 {
                from_23_idx,
                to_45_idx,
            } => self
                .bridges_23_45
                .get(from_23_idx * self.stage_456.len() + to_45_idx)
                .and_then(|o| o.as_ref()),
            VehicleStage::Stage45 { corridor_idx } => {
                self.stage_456.get(corridor_idx).map(|c| &c.poly_45)
            }
            VehicleStage::Bridge45To56 { corridor_idx } => self
                .stage_456
                .get(corridor_idx)
                .and_then(|c| c.bridge_45_56.as_ref()),
            VehicleStage::Stage56 { corridor_idx } => {
                self.stage_456.get(corridor_idx).map(|c| &c.poly_56)
            }
            VehicleStage::Bridge56To67 {
                from_56_idx,
                to_67_idx,
            } => self
                .bridges_56_67
                .get(from_56_idx * self.stage_67.len() + to_67_idx)
                .and_then(|mb| mb.bridge_poly.as_ref()),
            VehicleStage::Stage67 { lane_idx } => self.stage_67.get(lane_idx).map(|l| &l.poly),
        }
    }

    /// Computes free tail space (meters) in a destination lane, accounting for both vehicles
    /// already on the lane AND vehicles currently bridging/crossing into it!
    /// Returns `Some(available_m)` if a vehicle of `incoming_len_m` fits (and optional cap allows).
    fn available_space_in_lane(
        &self,
        target_stage: VehicleStage,
        lane_len: f64,
        cap: u32,
        incoming_len_m: f64,
    ) -> Option<f64> {
        let gap = self.cfg.min_safe_gap_m;
        let mut on_lane_count: usize = 0;
        let mut inbound_count: usize = 0;
        let mut inbound_len_sum: f64 = 0.0;
        let mut min_rear_bumper: f64 = lane_len;

        for v in &self.vehicles {
            if v.is_despawning {
                continue;
            }
            if v.stage == target_stage {
                on_lane_count += 1;
                let rear = v.s - 0.5 * v.length_m;
                if rear < min_rear_bumper {
                    min_rear_bumper = rear;
                }
            } else {
                let is_inbound = match (target_stage, v.stage) {
                    (
                        VehicleStage::Stage23 { lane_idx: t },
                        VehicleStage::Bridge12To23 { to_23_idx, .. },
                    )
                    | (
                        VehicleStage::Stage23 { lane_idx: t },
                        VehicleStage::BridgeFeederTo23 { to_23_idx, .. },
                    ) => t == to_23_idx,
                    (
                        VehicleStage::Stage23 { lane_idx: t },
                        VehicleStage::Bridge12ToFeeder { .. } | VehicleStage::BlueFeeder { .. },
                    ) => v.target_blue_idx == t,
                    (
                        VehicleStage::BlueFeeder { lane_idx: t },
                        VehicleStage::Bridge12ToFeeder { to_feeder_idx, .. },
                    ) => t == to_feeder_idx,
                    (
                        VehicleStage::Bypass { lane_idx: t },
                        VehicleStage::Bridge12ToBypass { to_bypass_idx, .. },
                    ) => t == to_bypass_idx,
                    (
                        VehicleStage::Stage45 { corridor_idx: t },
                        VehicleStage::Crossing34 { to_45_idx, .. },
                    ) => t == to_45_idx,
                    (
                        VehicleStage::Stage56 { corridor_idx: t },
                        VehicleStage::Bridge45To56 { corridor_idx, .. },
                    ) => t == corridor_idx,
                    (
                        VehicleStage::Stage67 { lane_idx: t },
                        VehicleStage::Bridge56To67 { to_67_idx, .. },
                    )
                    | (
                        VehicleStage::Stage67 { lane_idx: t },
                        VehicleStage::Bridge23To67 { to_67_idx, .. },
                    ) => t == to_67_idx,
                    _ => false,
                };
                if is_inbound {
                    inbound_count += 1;
                    inbound_len_sum += v.length_m + gap;
                }
            }
        }

        if cap > 0 && (on_lane_count + inbound_count) >= cap as usize {
            return None;
        }

        let needed = incoming_len_m + gap;
        let free_m = min_rear_bumper - inbound_len_sum;
        if free_m >= needed {
            Some(free_m)
        } else if on_lane_count == 0 && inbound_count == 0 && lane_len >= 1.0 {
            // Very short lane safety valve: always allow at least 1 vehicle if totally empty
            Some(lane_len.max(0.1))
        } else {
            None
        }
    }

    /// Finds the front-most vehicle (largest `s`) on `stage` if it is close enough to the exit stop line.
    fn front_ready_vehicle_on(&self, stage: VehicleStage, lane_len: f64) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        for (idx, v) in self.vehicles.iter().enumerate() {
            if v.stage == stage && !v.is_despawning {
                if best.is_none_or(|(_, bs)| v.s > bs) {
                    best = Some((idx, v.s));
                }
            }
        }
        let (idx, s) = best?;
        let front_bumper = s + 0.5 * self.vehicles[idx].length_m;
        if front_bumper >= (lane_len - 2.2).max(0.0) {
            Some((idx, self.vehicles[idx].length_m))
        } else {
            None
        }
    }

    /// Returns whether `stage` has ANY vehicle currently on it (or inbound to it).
    fn has_any_vehicle_on(&self, stage: VehicleStage) -> bool {
        self.vehicles
            .iter()
            .any(|v| !v.is_despawning && v.stage == stage)
    }

    /// Returns the rearmost vehicle's rear bumper position `s - 0.5*len` on `stage` (if any).
    fn rearmost_rear_on(&self, stage: VehicleStage) -> Option<f64> {
        let mut min_rear: Option<f64> = None;
        for v in &self.vehicles {
            if v.stage == stage && !v.is_despawning {
                let rear = v.s - 0.5 * v.length_m;
                if min_rear.is_none_or(|m| rear < m) {
                    min_rear = Some(rear);
                }
            }
        }
        min_rear
    }

    fn step(&mut self, dt: f64) {
        // 1. Update round-robin cooldowns & exit gate phase timers
        self.rr_23.cooldown_sec = (self.rr_23.cooldown_sec - dt).max(0.0);
        self.rr_56.cooldown_sec = (self.rr_56.cooldown_sec - dt).max(0.0);

        self.update_exit_gate(dt);
        if self.cfg.is_filter_bypass() {
            self.update_green_exit_gate(dt);
            // 2. FilterBypass pipeline: Orange -> (Green Filtered Bypass OR [Optional Shared Feeder ->] Blue Buffer -> Pink Collector)
            self.try_dispatch_23_to_67(dt);
            self.try_backfill_upstream_23_67(dt);
            if !self.blue_feeders.is_empty() {
                self.try_dispatch_blue_feeder_to_23();
            }
            self.try_dispatch_12_filter_bypass();
        } else {
            if !self.bypass_lanes.is_empty() {
                self.update_green_exit_gate(dt);
            }
            // 2. Classic Cascading 6-stage pipeline (+ optional Green Filter Bypass from Stage 1-2)
            self.try_dispatch_56_to_67(dt);
            self.try_backfill_upstream_67(dt);
            self.try_dispatch_45_to_56();
            self.try_dispatch_23_to_45(dt);
            self.try_dispatch_12_to_23();
        }
        //    Spawn new vehicles at Point 1 (Stage 1–2 / Orange) with backpressure
        self.try_spawn_stage_12(dt);

        // 3. Advance kinematics (car-following, stop lines, bridges, and exit/despawn)
        self.integrate_vehicles(dt);
    }

    fn update_exit_gate(&mut self, dt: f64) {
        if self.pink_free_flow {
            self.exit_gate = ExitGatePhase::Draining {
                exited_in_batch: 0,
                dwell_timer_sec: 0.0,
            };
            return;
        }
        match self.exit_gate {
            ExitGatePhase::Holding {
                mut front_arrived,
                mut timer_sec,
            } => {
                if !front_arrived {
                    // Check if any Stage 6–7 front vehicle has arrived near Point 7 / Pink end
                    for i in 0..self.stage_67.len() {
                        let lane_len = self.stage_67[i].poly.total_len;
                        for v in &self.vehicles {
                            if v.stage == (VehicleStage::Stage67 { lane_idx: i })
                                && !v.is_despawning
                                && (v.s + 0.5 * v.length_m) >= (lane_len - 1.2).max(0.0)
                                && v.speed <= 0.8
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
                    if timer_sec >= self.cfg.exit_pause_sec {
                        self.exit_gate = ExitGatePhase::Draining {
                            exited_in_batch: 0,
                            dwell_timer_sec: 0.0,
                        };
                        return;
                    }
                }
                self.exit_gate = ExitGatePhase::Holding {
                    front_arrived,
                    timer_sec,
                };
            }
            ExitGatePhase::Draining {
                exited_in_batch,
                dwell_timer_sec,
            } => {
                if exited_in_batch >= self.cfg.exit_batch_count {
                    self.exit_gate = ExitGatePhase::Holding {
                        front_arrived: false,
                        timer_sec: 0.0,
                    };
                } else {
                    self.exit_gate = ExitGatePhase::Draining {
                        exited_in_batch,
                        dwell_timer_sec,
                    };
                }
            }
        }
    }

    fn update_green_exit_gate(&mut self, dt: f64) {
        if self.bypass_lanes.is_empty() {
            return;
        }
        if self.green_free_flow {
            self.green_exit_gate = ExitGatePhase::Draining {
                exited_in_batch: 0,
                dwell_timer_sec: 0.0,
            };
            return;
        }
        match self.green_exit_gate {
            ExitGatePhase::Holding {
                mut front_arrived,
                mut timer_sec,
            } => {
                if !front_arrived {
                    for i in 0..self.bypass_lanes.len() {
                        let lane_len = self.bypass_lanes[i].poly.total_len;
                        for v in &self.vehicles {
                            if v.stage == (VehicleStage::Bypass { lane_idx: i })
                                && !v.is_despawning
                                && (v.s + 0.5 * v.length_m) >= (lane_len - 1.2).max(0.0)
                                && v.speed <= 0.8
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
                    if timer_sec >= self.cfg.green_exit_pause_sec {
                        self.green_exit_gate = ExitGatePhase::Draining {
                            exited_in_batch: 0,
                            dwell_timer_sec: 0.0,
                        };
                        return;
                    }
                }
                self.green_exit_gate = ExitGatePhase::Holding {
                    front_arrived,
                    timer_sec,
                };
            }
            ExitGatePhase::Draining {
                exited_in_batch,
                dwell_timer_sec,
            } => {
                if exited_in_batch >= self.cfg.green_exit_batch_count {
                    self.green_exit_gate = ExitGatePhase::Holding {
                        front_arrived: false,
                        timer_sec: 0.0,
                    };
                } else {
                    self.green_exit_gate = ExitGatePhase::Draining {
                        exited_in_batch,
                        dwell_timer_sec,
                    };
                }
            }
        }
    }

    /// Checks whether Stage 6–7 lane `lane_67_idx` has clear space to merge a vehicle of length
    /// `incoming_len_m` at arc-length `merge_s` (works both for classic `merge_s == 0` AND
    /// mid-polyline T-junction merges along a shared vertical collector street!).
    fn available_merge_space_on_67(
        &self,
        lane_67_idx: usize,
        merge_s: f64,
        incoming_len_m: f64,
    ) -> Option<f64> {
        let gap = self.cfg.min_safe_gap_m;
        let lane_len = self.stage_67.get(lane_67_idx)?.poly.total_len;
        let cap = self.cfg.max_vehicles_per_67_lane;
        let n67 = self.stage_67.len();

        let mut on_lane_count = 0usize;
        let mut inbound_count = 0usize;

        // Effective entry center along Stage 6–7
        let entry_center = if merge_s > 0.5 {
            merge_s.clamp(0.5 * incoming_len_m, (lane_len - 0.5 * incoming_len_m).max(0.0))
        } else {
            0.5 * incoming_len_m
        };
        let entry_rear = entry_center - 0.5 * incoming_len_m;
        let entry_front = entry_center + 0.5 * incoming_len_m;

        let mut nearest_downstream_rear = lane_len;
        let mut inbound_ahead_len = 0.0_f64;

        for v in &self.vehicles {
            if v.is_despawning {
                continue;
            }
            if v.stage == (VehicleStage::Stage67 { lane_idx: lane_67_idx }) {
                on_lane_count += 1;
                let v_rear = v.s - 0.5 * v.length_m;
                let v_front = v.s + 0.5 * v.length_m;

                if v.s >= entry_center - 0.35 * v.length_m {
                    // Downstream (or straddling merge point): must clear our front bumper + gap
                    if v_rear < nearest_downstream_rear {
                        nearest_downstream_rear = v_rear;
                    }
                    if v_rear < entry_front + gap {
                        return None;
                    }
                } else {
                    // Upstream of merge point: account for approaching car's braking distance + bridge transit time
                    // so we NEVER jump out directly in front of an oncoming vehicle on Stage 6–7!
                    let stopping_reach = v_front + (v.speed * v.speed) / (2.0 * 5.5) + v.speed * 0.45;
                    if stopping_reach > entry_rear - gap * 0.65 {
                        return None;
                    }
                }
            } else if let VehicleStage::Bridge56To67 {
                from_56_idx,
                to_67_idx,
            } = v.stage
                && to_67_idx == lane_67_idx
            {
                inbound_count += 1;
                let other_ms = self
                    .bridges_56_67
                    .get(from_56_idx * n67 + to_67_idx)
                    .map(|mb| mb.merge_s)
                    .unwrap_or(0.0);
                // If another vehicle is currently mid-merge right at the same spot, wait for it
                if (other_ms - merge_s).abs() < incoming_len_m + v.length_m + gap {
                    return None;
                }
                if other_ms >= merge_s {
                    inbound_ahead_len += v.length_m + gap;
                }
            } else if let VehicleStage::Bridge23To67 {
                from_23_idx,
                to_67_idx,
            } = v.stage
                && to_67_idx == lane_67_idx
            {
                inbound_count += 1;
                let other_ms = self
                    .bridges_23_67
                    .get(from_23_idx * n67 + to_67_idx)
                    .map(|mb| mb.merge_s)
                    .unwrap_or(0.0);
                if (other_ms - merge_s).abs() < incoming_len_m + v.length_m + gap {
                    return None;
                }
                if other_ms >= merge_s {
                    inbound_ahead_len += v.length_m + gap;
                }
            }
        }

        if cap > 0 && (on_lane_count + inbound_count) >= cap as usize {
            return None;
        }

        let downstream_clearance = (nearest_downstream_rear - entry_front) - inbound_ahead_len;
        if downstream_clearance >= gap {
            Some(downstream_clearance)
        } else if on_lane_count == 0 && inbound_count == 0 && lane_len >= 1.0 {
            Some(lane_len.max(0.1))
        } else {
            None
        }
    }

    /// Computes an optional polite yield stop-line `(lane_67_idx, yield_stop_s)` for upstream
    /// traffic on Stage 6–7 when the active round-robin Stage 5–6 lane merges mid-polyline
    /// (`merge_s > 1.5`), so cars rolling down from A let B/C cleanly take their turn!
    fn active_67_merge_yield_line(&self) -> Option<(usize, f64)> {
        let n67 = self.stage_67.len();
        if n67 == 0 {
            return None;
        }
        let (ready_len, target_67, mb_merge_s) = if self.cfg.is_filter_bypass() {
            let n23 = self.stage_23.len();
            if n23 == 0 {
                return None;
            }
            let cur = self.rr_23.current_lane % n23;
            let (_, ready_len) = self.front_ready_vehicle_on(
                VehicleStage::Stage23 { lane_idx: cur },
                self.stage_23[cur].poly.total_len,
            )?;
            let (target_67, mb) = (0..n67)
                .map(|m| (m, &self.bridges_23_67[cur * n67 + m]))
                .min_by(|a, b| {
                    a.1.proj_dist
                        .partial_cmp(&b.1.proj_dist)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })?;
            (ready_len, target_67, mb.merge_s)
        } else {
            let n56 = self.stage_456.len();
            if n56 == 0 {
                return None;
            }
            let cur = self.rr_56.current_lane % n56;
            let (_, ready_len) = self.front_ready_vehicle_on(
                VehicleStage::Stage56 { corridor_idx: cur },
                self.stage_456[cur].poly_56.total_len,
            )?;
            let (target_67, mb) = (0..n67)
                .map(|m| (m, &self.bridges_56_67[cur * n67 + m]))
                .min_by(|a, b| {
                    a.1.proj_dist
                        .partial_cmp(&b.1.proj_dist)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })?;
            (ready_len, target_67, mb.merge_s)
        };

        if mb_merge_s <= 1.5 {
            // Classic end-to-start merge at `s = 0`: no upstream traffic on 6–7 exists to yield!
            return None;
        }

        // Respect global Stage 6–7 cap: if full by cap, don't artificially hold upstream cars
        if self.cfg.max_vehicles_per_67_lane > 0 {
            let total_67 = self
                .vehicles
                .iter()
                .filter(|v| {
                    !v.is_despawning
                        && (matches!(
                            v.stage,
                            VehicleStage::Stage67 { lane_idx } if lane_idx == target_67
                        ) || matches!(
                            v.stage,
                            VehicleStage::Bridge56To67 { to_67_idx, .. }
                                | VehicleStage::Bridge23To67 { to_67_idx, .. }
                                if to_67_idx == target_67
                        ))
                })
                .count();
            if total_67 >= self.cfg.max_vehicles_per_67_lane as usize {
                return None;
            }
        }

        let gap = self.cfg.min_safe_gap_m;
        let gate_is_open = matches!(self.exit_gate, ExitGatePhase::Draining { .. });

        // Yield upstream cars whenever Gate 7 is actively draining OR the road downstream of
        // `merge_s` has room / is still rolling (not packed stationary right up to `merge_s`).
        let mut downstream_packed_stopped = false;
        let mut min_down_rear = f64::INFINITY;
        let mut min_down_speed = 0.0_f64;
        for v in &self.vehicles {
            if !v.is_despawning && v.stage == (VehicleStage::Stage67 { lane_idx: target_67 }) {
                if v.s >= mb_merge_s - 0.35 * v.length_m {
                    let r = v.s - 0.5 * v.length_m;
                    if r < min_down_rear {
                        min_down_rear = r;
                        min_down_speed = v.speed;
                    }
                }
            }
        }
        if !gate_is_open
            && min_down_rear.is_finite()
            && min_down_rear < mb_merge_s + 0.5 * ready_len + gap
            && min_down_speed < 0.35
        {
            downstream_packed_stopped = true;
        }

        if downstream_packed_stopped {
            return None;
        }

        let yield_stop_s = (mb_merge_s - 0.5 * ready_len - gap - 0.6).max(0.0);
        if yield_stop_s <= 0.5 {
            return None;
        }
        Some((target_67, yield_stop_s))
    }

    fn try_dispatch_56_to_67(&mut self, dt: f64) {
        let n56 = self.stage_456.len();
        let n67 = self.stage_67.len();
        if n56 == 0 || n67 == 0 || self.rr_56.cooldown_sec > 0.0 {
            return;
        }
        self.rr_56.current_lane %= n56;

        let cur = self.rr_56.current_lane;
        let ready_on_cur = self.front_ready_vehicle_on(
            VehicleStage::Stage56 { corridor_idx: cur },
            self.stage_456[cur].poly_56.total_len,
        );

        let probe_len = ready_on_cur
            .map(|(_, l)| l)
            .unwrap_or_else(|| self.cfg.vehicle_pool[0].length_m.clamp(1.2, 24.0));

        // Pick the best Stage 6–7 lane with free merge space at `cur`'s projected `merge_s`
        // (preferring the closest Stage 6–7 lane when multiple exist).
        let best_67 = (0..n67)
            .filter_map(|m| {
                let mb = &self.bridges_56_67[cur * n67 + m];
                let space = self.available_merge_space_on_67(m, mb.merge_s, probe_len)?;
                Some((m, mb.proj_dist, mb.merge_s, space))
            })
            .min_by(|a, b| {
                a.1.partial_cmp(&b.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal))
            });

        let Some((target_67, _, merge_s, _)) = best_67 else {
            // Stage 6–7 merge zone is FULL -> keep `rr_56.current_lane` and `rr_56.dispatched_in_turn` FROZEN!
            return;
        };

        // Stage 6–7 HAS space at `merge_s`! Check if our active round-robin lane has a vehicle ready.
        if let Some((veh_idx, _)) = ready_on_cur {
            let bridge_exists = self.bridges_56_67[cur * n67 + target_67]
                .bridge_poly
                .is_some();
            if bridge_exists {
                self.vehicles[veh_idx].stage = VehicleStage::Bridge56To67 {
                    from_56_idx: cur,
                    to_67_idx: target_67,
                };
                self.vehicles[veh_idx].s = 0.0;
            } else {
                let len = self.vehicles[veh_idx].length_m;
                let lane_67_len = self.stage_67[target_67].poly.total_len;
                let entry_s = if merge_s > 0.5 {
                    merge_s.clamp(0.5 * len, (lane_67_len - 0.5 * len).max(0.0))
                } else {
                    0.0
                };
                self.vehicles[veh_idx].stage = VehicleStage::Stage67 {
                    lane_idx: target_67,
                };
                self.vehicles[veh_idx].s = entry_s;
            }
            self.rr_56.record_dispatch(
                self.cfg.stage56_batch_size,
                n56,
                self.cfg.round_robin_switch_pause_sec,
            );
            return;
        }

        // Active lane has no vehicle at the stop line yet.
        // If it is completely empty (or waited > 1.8s while another lane IS ready), advance to next ready lane
        // so we never deadlock when one corridor has no cars.
        let cur_has_any = self.has_any_vehicle_on(VehicleStage::Stage56 { corridor_idx: cur });
        let another_ready = (1..n56).find(|&off| {
            let cand = (cur + off) % n56;
            self.front_ready_vehicle_on(
                VehicleStage::Stage56 { corridor_idx: cand },
                self.stage_456[cand].poly_56.total_len,
            )
            .is_some()
        });
        if let Some(off) = another_ready {
            if !cur_has_any {
                self.rr_56.current_lane = (cur + off) % n56;
                self.rr_56.dispatched_in_turn = 0;
                self.rr_56.empty_wait_sec = 0.0;
            } else {
                self.rr_56.empty_wait_sec += dt;
                if self.rr_56.empty_wait_sec >= 2.2 {
                    self.rr_56.current_lane = (cur + off) % n56;
                    self.rr_56.dispatched_in_turn = 0;
                    self.rr_56.empty_wait_sec = 0.0;
                }
            }
        } else {
            self.rr_56.empty_wait_sec = 0.0;
        }
    }

    /// Keeps empty upstream sections of Stage 6–7 filled whenever the active round-robin lane `cur`
    /// merges further downstream (e.g., `cur` is Jalur C at the bottom corner while the upper vertical
    /// stretch of 6–7 near Jalur A / Jalur B has empty road!). Never alters `rr_56`'s saved turn.
    fn try_backfill_upstream_67(&mut self, dt: f64) {
        let n56 = self.stage_456.len();
        let n67 = self.stage_67.len();
        if n56 <= 1 || n67 == 0 {
            return;
        }
        if self.backfill_67_cooldown.len() != n56 {
            self.backfill_67_cooldown.resize(n56, 0.0);
        }
        for c in &mut self.backfill_67_cooldown {
            *c = (*c - dt).max(0.0);
        }

        let cur = self.rr_56.current_lane % n56;
        let Some((cur_target_67, cur_merge_s)) = (0..n67)
            .map(|m| (m, &self.bridges_56_67[cur * n67 + m]))
            .min_by(|a, b| {
                a.1.proj_dist
                    .partial_cmp(&b.1.proj_dist)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(m, mb)| (m, mb.merge_s))
        else {
            return;
        };

        if cur_merge_s <= 2.0 {
            // `cur` is already at the very top/start of Stage 6–7; no lanes exist strictly upstream of it.
            return;
        }

        let yield_line = self.active_67_merge_yield_line();
        let gap = self.cfg.min_safe_gap_m;

        // Collect upstream Stage 5–6 lanes targeting the same Stage 6–7 line, ordered closest-to-tail first
        // (largest `merge_s` first, e.g., Jalur B then Jalur A) so lower gaps fill cleanly first.
        let mut candidates: Vec<(usize, usize, f64)> = (0..n56)
            .filter(|&u| u != cur && self.backfill_67_cooldown[u] <= 0.0)
            .filter_map(|u| {
                let (m, mb) = (0..n67)
                    .map(|m| (m, &self.bridges_56_67[u * n67 + m]))
                    .min_by(|a, b| {
                        a.1.proj_dist
                            .partial_cmp(&b.1.proj_dist)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })?;
                if m == cur_target_67 && mb.merge_s + 2.0 < cur_merge_s {
                    Some((u, m, mb.merge_s))
                } else {
                    None
                }
            })
            .collect();
        candidates.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

        for (u, target_67, merge_s_u) in candidates {
            let Some((veh_idx, veh_len)) = self.front_ready_vehicle_on(
                VehicleStage::Stage56 { corridor_idx: u },
                self.stage_456[u].poly_56.total_len,
            ) else {
                continue;
            };

            // If `cur` has an active polite yield line right upstream of `cur_merge_s`, ensure
            // backfilled vehicles enter strictly behind that yield line so `cur`'s turn stays clean!
            if let Some((y_lane, yield_stop_s)) = yield_line
                && y_lane == target_67
                && (merge_s_u + 0.5 * veh_len + gap) > yield_stop_s
            {
                continue;
            }

            if self
                .available_merge_space_on_67(target_67, merge_s_u, veh_len)
                .is_none()
            {
                continue;
            }

            let bridge_exists = self.bridges_56_67[u * n67 + target_67]
                .bridge_poly
                .is_some();
            if bridge_exists {
                self.vehicles[veh_idx].stage = VehicleStage::Bridge56To67 {
                    from_56_idx: u,
                    to_67_idx: target_67,
                };
                self.vehicles[veh_idx].s = 0.0;
            } else {
                let lane_67_len = self.stage_67[target_67].poly.total_len;
                let entry_s = if merge_s_u > 0.5 {
                    merge_s_u.clamp(0.5 * veh_len, (lane_67_len - 0.5 * veh_len).max(0.0))
                } else {
                    0.0
                };
                self.vehicles[veh_idx].stage = VehicleStage::Stage67 {
                    lane_idx: target_67,
                };
                self.vehicles[veh_idx].s = entry_s;
            }
            self.backfill_67_cooldown[u] = 0.28;
        }
    }

    fn try_dispatch_45_to_56(&mut self) {
        let n = self.stage_456.len();
        for k in 0..n {
            let len_45 = self.stage_456[k].poly_45.total_len;
            let Some((veh_idx, veh_len)) = self.front_ready_vehicle_on(
                VehicleStage::Stage45 { corridor_idx: k },
                len_45,
            ) else {
                continue;
            };
            let len_56 = self.stage_456[k].poly_56.total_len;
            if self
                .available_space_in_lane(
                    VehicleStage::Stage56 { corridor_idx: k },
                    len_56,
                    self.cfg.max_vehicles_per_56_lane,
                    veh_len,
                )
                .is_none()
            {
                continue;
            }
            if self.stage_456[k].bridge_45_56.is_some() {
                self.vehicles[veh_idx].stage = VehicleStage::Bridge45To56 { corridor_idx: k };
                self.vehicles[veh_idx].s = 0.0;
            } else {
                let entry_clear = self
                    .rearmost_rear_on(VehicleStage::Stage56 { corridor_idx: k })
                    .is_none_or(|rear| rear >= 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.5);
                if entry_clear {
                    self.vehicles[veh_idx].stage = VehicleStage::Stage56 { corridor_idx: k };
                    self.vehicles[veh_idx].s = 0.0;
                }
            }
        }
    }

    fn try_dispatch_23_to_45(&mut self, dt: f64) {
        let n23 = self.stage_23.len();
        let n45 = self.stage_456.len();
        if n23 == 0 || n45 == 0 || self.rr_23.cooldown_sec > 0.0 {
            return;
        }
        self.rr_23.current_lane %= n23;

        let cur = self.rr_23.current_lane;
        let ready_on_cur = self.front_ready_vehicle_on(
            VehicleStage::Stage23 { lane_idx: cur },
            self.stage_23[cur].poly.total_len,
        );

        let probe_len = ready_on_cur
            .map(|(_, l)| l)
            .unwrap_or_else(|| self.cfg.vehicle_pool[0].length_m.clamp(1.2, 24.0));

        // Pick the Stage 4–5 lane with the MOST free space (balanced fill, guaranteeing Zone 3–4 never queues!)
        let best_45 = (0..n45)
            .filter_map(|k| {
                let space = self.available_space_in_lane(
                    VehicleStage::Stage45 { corridor_idx: k },
                    self.stage_456[k].poly_45.total_len,
                    self.cfg.max_vehicles_per_45_lane,
                    probe_len,
                )?;
                Some((k, space))
            })
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

        let Some((target_45, _)) = best_45 else {
            // All Stage 4–5 lanes are FULL -> freeze `rr_23` cursor at exact current lane & remaining batch!
            return;
        };

        if let Some((veh_idx, veh_len)) = ready_on_cur {
            let bridge_exists = self.bridges_23_45[cur * n45 + target_45].is_some();
            if bridge_exists {
                self.vehicles[veh_idx].stage = VehicleStage::Crossing34 {
                    from_23_idx: cur,
                    to_45_idx: target_45,
                };
                self.vehicles[veh_idx].s = 0.0;
            } else {
                let entry_clear = self
                    .rearmost_rear_on(VehicleStage::Stage45 {
                        corridor_idx: target_45,
                    })
                    .is_none_or(|rear| rear >= 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.5);
                if !entry_clear {
                    return;
                }
                self.vehicles[veh_idx].stage = VehicleStage::Stage45 {
                    corridor_idx: target_45,
                };
                self.vehicles[veh_idx].s = 0.0;
            }
            self.rr_23.record_dispatch(
                self.cfg.stage23_batch_size,
                n23,
                self.cfg.round_robin_switch_pause_sec,
            );
            return;
        }

        // Skip temporarily only if current lane is empty / starved while another lane has queued vehicles
        let cur_has_any = self.has_any_vehicle_on(VehicleStage::Stage23 { lane_idx: cur });
        let another_ready = (1..n23).find(|&off| {
            let cand = (cur + off) % n23;
            self.front_ready_vehicle_on(
                VehicleStage::Stage23 { lane_idx: cand },
                self.stage_23[cand].poly.total_len,
            )
            .is_some()
        });
        if let Some(off) = another_ready {
            if !cur_has_any {
                self.rr_23.current_lane = (cur + off) % n23;
                self.rr_23.dispatched_in_turn = 0;
                self.rr_23.empty_wait_sec = 0.0;
            } else {
                self.rr_23.empty_wait_sec += dt;
                if self.rr_23.empty_wait_sec >= 2.2 {
                    self.rr_23.current_lane = (cur + off) % n23;
                    self.rr_23.dispatched_in_turn = 0;
                    self.rr_23.empty_wait_sec = 0.0;
                }
            }
        } else {
            self.rr_23.empty_wait_sec = 0.0;
        }
    }

    fn try_dispatch_23_to_67(&mut self, dt: f64) {
        let n23 = self.stage_23.len();
        let n67 = self.stage_67.len();
        if n23 == 0 || n67 == 0 || self.rr_23.cooldown_sec > 0.0 {
            return;
        }
        self.rr_23.current_lane %= n23;

        let cur = self.rr_23.current_lane;
        let ready_on_cur = self.front_ready_vehicle_on(
            VehicleStage::Stage23 { lane_idx: cur },
            self.stage_23[cur].poly.total_len,
        );
        let probe_len = ready_on_cur
            .map(|(_, l)| l)
            .unwrap_or_else(|| self.cfg.vehicle_pool[0].length_m.clamp(1.2, 24.0));

        let best_67 = (0..n67)
            .filter_map(|m| {
                let mb = &self.bridges_23_67[cur * n67 + m];
                let space = self.available_merge_space_on_67(m, mb.merge_s, probe_len)?;
                Some((m, mb.proj_dist, mb.merge_s, space))
            })
            .min_by(|a, b| {
                a.1.partial_cmp(&b.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal))
            });

        let Some((target_67, _, merge_s, _)) = best_67 else {
            return;
        };

        if let Some((veh_idx, _)) = ready_on_cur {
            let bridge_exists = self.bridges_23_67[cur * n67 + target_67]
                .bridge_poly
                .is_some();
            if bridge_exists {
                self.vehicles[veh_idx].stage = VehicleStage::Bridge23To67 {
                    from_23_idx: cur,
                    to_67_idx: target_67,
                };
                self.vehicles[veh_idx].s = 0.0;
            } else {
                let len = self.vehicles[veh_idx].length_m;
                let lane_67_len = self.stage_67[target_67].poly.total_len;
                let entry_s = if merge_s > 0.5 {
                    merge_s.clamp(0.5 * len, (lane_67_len - 0.5 * len).max(0.0))
                } else {
                    0.0
                };
                self.vehicles[veh_idx].stage = VehicleStage::Stage67 {
                    lane_idx: target_67,
                };
                self.vehicles[veh_idx].s = entry_s;
            }
            self.rr_23.record_dispatch(
                self.cfg.stage23_batch_size,
                n23,
                self.cfg.round_robin_switch_pause_sec,
            );
            return;
        }

        let cur_has_any = self.has_any_vehicle_on(VehicleStage::Stage23 { lane_idx: cur });
        let another_ready = (1..n23).find(|&off| {
            let cand = (cur + off) % n23;
            self.front_ready_vehicle_on(
                VehicleStage::Stage23 { lane_idx: cand },
                self.stage_23[cand].poly.total_len,
            )
            .is_some()
        });
        if let Some(off) = another_ready {
            if !cur_has_any {
                self.rr_23.current_lane = (cur + off) % n23;
                self.rr_23.dispatched_in_turn = 0;
                self.rr_23.empty_wait_sec = 0.0;
            } else {
                self.rr_23.empty_wait_sec += dt;
                if self.rr_23.empty_wait_sec >= 2.2 {
                    self.rr_23.current_lane = (cur + off) % n23;
                    self.rr_23.dispatched_in_turn = 0;
                    self.rr_23.empty_wait_sec = 0.0;
                }
            }
        } else {
            self.rr_23.empty_wait_sec = 0.0;
        }
    }

    fn try_backfill_upstream_23_67(&mut self, dt: f64) {
        let n23 = self.stage_23.len();
        let n67 = self.stage_67.len();
        if n23 <= 1 || n67 == 0 {
            return;
        }
        if self.backfill_67_cooldown.len() != n23 {
            self.backfill_67_cooldown.resize(n23, 0.0);
        }
        for c in &mut self.backfill_67_cooldown {
            *c = (*c - dt).max(0.0);
        }

        let cur = self.rr_23.current_lane % n23;
        let Some((cur_target_67, cur_merge_s)) = (0..n67)
            .map(|m| (m, &self.bridges_23_67[cur * n67 + m]))
            .min_by(|a, b| {
                a.1.proj_dist
                    .partial_cmp(&b.1.proj_dist)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(m, mb)| (m, mb.merge_s))
        else {
            return;
        };

        if cur_merge_s <= 2.0 {
            return;
        }

        let yield_line = self.active_67_merge_yield_line();
        let gap = self.cfg.min_safe_gap_m;

        let mut candidates: Vec<(usize, usize, f64)> = (0..n23)
            .filter(|&u| u != cur && self.backfill_67_cooldown[u] <= 0.0)
            .filter_map(|u| {
                let (m, mb) = (0..n67)
                    .map(|m| (m, &self.bridges_23_67[u * n67 + m]))
                    .min_by(|a, b| {
                        a.1.proj_dist
                            .partial_cmp(&b.1.proj_dist)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })?;
                if m == cur_target_67 && mb.merge_s + 2.0 < cur_merge_s {
                    Some((u, m, mb.merge_s))
                } else {
                    None
                }
            })
            .collect();
        candidates.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));

        for (u, target_67, merge_s_u) in candidates {
            let Some((veh_idx, veh_len)) = self.front_ready_vehicle_on(
                VehicleStage::Stage23 { lane_idx: u },
                self.stage_23[u].poly.total_len,
            ) else {
                continue;
            };
            if let Some((y_lane, yield_stop_s)) = yield_line
                && y_lane == target_67
                && (merge_s_u + 0.5 * veh_len + gap) > yield_stop_s
            {
                continue;
            }
            if self
                .available_merge_space_on_67(target_67, merge_s_u, veh_len)
                .is_none()
            {
                continue;
            }
            let bridge_exists = self.bridges_23_67[u * n67 + target_67]
                .bridge_poly
                .is_some();
            if bridge_exists {
                self.vehicles[veh_idx].stage = VehicleStage::Bridge23To67 {
                    from_23_idx: u,
                    to_67_idx: target_67,
                };
                self.vehicles[veh_idx].s = 0.0;
            } else {
                let lane_67_len = self.stage_67[target_67].poly.total_len;
                let entry_s = if merge_s_u > 0.5 {
                    merge_s_u.clamp(0.5 * veh_len, (lane_67_len - 0.5 * veh_len).max(0.0))
                } else {
                    0.0
                };
                self.vehicles[veh_idx].stage = VehicleStage::Stage67 {
                    lane_idx: target_67,
                };
                self.vehicles[veh_idx].s = entry_s;
            }
            self.backfill_67_cooldown[u] = 0.28;
        }
    }

    /// Checks 2D Y-split throat clearance at the end of Orange lane `from_12_idx` before dispatching
    /// a vehicle onto either a Green bypass bridge or a Blue buffer bridge.
    fn orange_split_mouth_clear(&self, from_12_idx: usize, incoming_len: f64) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        let min_clear = 0.5 * incoming_len + gap * 0.85;
        for v in &self.vehicles {
            if v.is_despawning {
                continue;
            }
            let same_mouth = matches!(
                v.stage,
                VehicleStage::Bridge12To23 { from_12_idx: ai, .. }
                    | VehicleStage::Bridge12ToFeeder { from_12_idx: ai, .. }
                    | VehicleStage::Bridge12ToBypass { from_12_idx: ai, .. }
                    if ai == from_12_idx
            );
            if same_mouth && (v.s - 0.5 * v.length_m) < min_clear {
                return false;
            }
        }
        true
    }

    /// Checks whether a Blue buffer lane `blue_idx` can immediately accept a vehicle of `veh_len`
    /// turning off from `BlueFeeder` (ignoring vehicles still on `BlueFeeder`, only checking
    /// vehicles already on `Stage23(blue_idx)` and `BridgeFeederTo23(blue_idx)`!).
    fn blue_lane_ready_for_turnoff(&self, blue_idx: usize, veh_len: f64, landing_s: f64) -> Option<f64> {
        let lane = self.stage_23.get(blue_idx)?;
        let lane_len = lane.poly.total_len;
        let gap = self.cfg.min_safe_gap_m;
        let cap = self.cfg.max_vehicles_per_23_lane;
        let mut on_lane_count = 0usize;
        let mut inbound_bridge_count = 0usize;
        let mut inbound_bridge_len = 0.0_f64;
        let mut min_rear = lane_len;

        for v in &self.vehicles {
            if v.is_despawning {
                continue;
            }
            if v.stage == (VehicleStage::Stage23 { lane_idx: blue_idx }) {
                on_lane_count += 1;
                let rear = v.s - 0.5 * v.length_m;
                if rear < min_rear {
                    min_rear = rear;
                }
            } else if matches!(
                v.stage,
                VehicleStage::BridgeFeederTo23 { to_23_idx, .. }
                    | VehicleStage::Bridge12To23 { to_23_idx, .. }
                    if to_23_idx == blue_idx
            ) {
                inbound_bridge_count += 1;
                inbound_bridge_len += v.length_m + gap;
            }
        }
        if cap > 0 && (on_lane_count + inbound_bridge_count) >= cap as usize {
            return None;
        }
        let free_m = (min_rear - landing_s) - inbound_bridge_len;
        if free_m >= veh_len + gap {
            Some(free_m)
        } else if on_lane_count == 0 && inbound_bridge_count == 0 && lane_len >= 1.0 {
            Some(lane_len.max(0.1))
        } else {
            None
        }
    }

    /// Dispatches vehicles along the editable `BlueFeeder` polyline into their target Blue Buffer lane
    /// at the turn-off point, dynamically re-routing to an open downstream Blue lane if their
    /// assigned lane filled up so nearer alleys never block farther open alleys!
    fn try_dispatch_blue_feeder_to_23(&mut self) {
        let nf = self.blue_feeders.len();
        let n23 = self.stage_23.len();
        if nf == 0 || n23 == 0 {
            return;
        }
        let gap = self.cfg.min_safe_gap_m;
        let nv = self.vehicles.len();
        for idx in 0..nv {
            let VehicleStage::BlueFeeder { lane_idx: f } = self.vehicles[idx].stage else {
                continue;
            };
            if self.vehicles[idx].is_despawning {
                continue;
            }
            let cur_target = self.vehicles[idx].target_blue_idx.min(n23 - 1);
            let cur_s = self.vehicles[idx].s;
            let veh_len = self.vehicles[idx].length_m;
            let feeder_len = self.blue_feeders[f].poly.total_len;
            let to = &self.feeder_turnoffs[f * n23 + cur_target];
            let eff_leave_s = to.leave_s.min((feeder_len - 0.5 * veh_len).max(0.0));
            let landing_s = to.landing_s;
            let has_bridge = to.bridge_poly.is_some();

            // Only act once the vehicle is approaching or at its assigned turn-off point
            if cur_s < eff_leave_s - 1.1 {
                continue;
            }

            let target_open = self
                .blue_lane_ready_for_turnoff(cur_target, veh_len, landing_s)
                .is_some();
            if target_open {
                // Ensure no other vehicle is still sitting at the very beginning of this turn-off bridge
                let bridge_mouth_clear = if has_bridge {
                    !self.vehicles.iter().any(|other| {
                        !other.is_despawning
                            && other.stage
                                == (VehicleStage::BridgeFeederTo23 {
                                    from_feeder_idx: f,
                                    to_23_idx: cur_target,
                                })
                            && (other.s - 0.5 * other.length_m) < 0.5 * veh_len + gap * 0.75
                    })
                } else {
                    self.rearmost_rear_on(VehicleStage::Stage23 {
                        lane_idx: cur_target,
                    })
                    .is_none_or(|rear| rear >= landing_s + 0.5 * veh_len + gap * 0.5)
                };

                if bridge_mouth_clear && cur_s >= eff_leave_s - 0.85 {
                    if has_bridge {
                        self.vehicles[idx].stage = VehicleStage::BridgeFeederTo23 {
                            from_feeder_idx: f,
                            to_23_idx: cur_target,
                        };
                        self.vehicles[idx].s = 0.0;
                    } else {
                        self.vehicles[idx].stage = VehicleStage::Stage23 {
                            lane_idx: cur_target,
                        };
                        self.vehicles[idx].s = landing_s;
                    }
                    continue;
                }
            } else {
                // Assigned Blue lane is full -> check if any downstream Blue lane along this Feeder has room!
                let alt_blue = (0..n23)
                    .filter(|&j| j != cur_target)
                    .filter_map(|j| {
                        let cand_to = &self.feeder_turnoffs[f * n23 + j];
                        let cand_eff = cand_to
                            .leave_s
                            .min((feeder_len - 0.5 * veh_len).max(0.0));
                        if cand_eff + 0.25 < cur_s {
                            return None;
                        }
                        let free = self.blue_lane_ready_for_turnoff(j, veh_len, cand_to.landing_s)?;
                        Some((j, free))
                    })
                    .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                if let Some((new_target, _)) = alt_blue {
                    self.vehicles[idx].target_blue_idx = new_target;
                }
            }
        }
    }

    /// Routes vehicles at the end of Orange (`Stage12`) in `FilterBypass` mode:
    /// - If model matches `cfg.bypass_model_paths` (and Green bypass lanes exist) -> Green `Bypass`.
    /// - Otherwise -> Blue `Stage23` Buffer Zone (most free space).
    fn try_dispatch_12_filter_bypass(&mut self) {
        let n12 = self.stage_12.len();
        let n23 = self.stage_23.len();
        let nb = self.bypass_lanes.len();
        for i in 0..n12 {
            let len_12 = self.stage_12[i].poly.total_len;
            let Some((veh_idx, veh_len)) =
                self.front_ready_vehicle_on(VehicleStage::Stage12 { lane_idx: i }, len_12)
            else {
                continue;
            };
            if !self.orange_split_mouth_clear(i, veh_len) {
                continue;
            }
            let pool_idx = self.vehicles[veh_idx].pool_idx;
            let model_path = self
                .cfg
                .vehicle_pool
                .get(pool_idx)
                .map(|e| e.model_path.as_str())
                .unwrap_or("");
            let want_green = if nb == 0 {
                false
            } else if n23 == 0 {
                true
            } else {
                self.cfg.model_goes_to_bypass(model_path)
            };

            if want_green {
                let best_green = (0..nb)
                    .filter_map(|j| {
                        let space = self.available_space_in_lane(
                            VehicleStage::Bypass { lane_idx: j },
                            self.bypass_lanes[j].poly.total_len,
                            self.cfg.max_vehicles_per_bypass_lane,
                            veh_len,
                        )?;
                        Some((j, space))
                    })
                    .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                let Some((target_b, _)) = best_green else {
                    continue;
                };
                if self.bridges_12_bypass[i * nb + target_b].is_some() {
                    self.vehicles[veh_idx].stage = VehicleStage::Bridge12ToBypass {
                        from_12_idx: i,
                        to_bypass_idx: target_b,
                    };
                    self.vehicles[veh_idx].s = 0.0;
                } else {
                    let entry_clear = self
                        .rearmost_rear_on(VehicleStage::Bypass { lane_idx: target_b })
                        .is_none_or(|rear| rear >= 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.5);
                    if entry_clear {
                        self.vehicles[veh_idx].stage = VehicleStage::Bypass { lane_idx: target_b };
                        self.vehicles[veh_idx].s = 0.0;
                    }
                }
            } else if !self.blue_feeders.is_empty() && n23 > 0 {
                // Shared editable Blue Feeder street: pick closest feeder with free entry space
                let nf = self.blue_feeders.len();
                let Some((target_f, entry_s, has_bridge)) = (0..nf)
                    .filter_map(|fi| {
                        let ent = &self.bridges_12_feeder[i * nf + fi];
                        let f_len = self.blue_feeders[fi].poly.total_len;
                        // Check Feeder itself has space near entry so cars queue neatly without overlapping
                        let free_on_feeder = self.available_space_in_lane(
                            VehicleStage::BlueFeeder { lane_idx: fi },
                            f_len,
                            0,
                            veh_len,
                        )?;
                        let entry_clear = self
                            .rearmost_rear_on(VehicleStage::BlueFeeder { lane_idx: fi })
                            .is_none_or(|rear| {
                                rear >= ent.entry_s + 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.65
                            });
                        if !entry_clear && ent.bridge_poly.is_none() {
                            return None;
                        }
                        let bridge_clear = !self.vehicles.iter().any(|other| {
                            !other.is_despawning
                                && other.stage
                                    == (VehicleStage::Bridge12ToFeeder {
                                        from_12_idx: i,
                                        to_feeder_idx: fi,
                                    })
                                && (other.s - 0.5 * other.length_m)
                                    < 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.65
                        });
                        if !bridge_clear {
                            return None;
                        }
                        Some((fi, ent.entry_s, ent.bridge_poly.is_some(), ent.proj_dist, free_on_feeder))
                    })
                    .min_by(|a, b| {
                        a.3.partial_cmp(&b.3)
                            .unwrap_or(std::cmp::Ordering::Equal)
                            .then_with(|| b.4.partial_cmp(&a.4).unwrap_or(std::cmp::Ordering::Equal))
                    })
                    .map(|(fi, es, hb, _, _)| (fi, es, hb))
                else {
                    continue;
                };

                // Pick least-loaded Blue lane (balanced fill), or farthest Blue lane if all Blue lanes are full
                // so waiting cars pack cleanly along the Feeder road from far end back toward Orange!
                let target_23 = (0..n23)
                    .filter_map(|j| {
                        let space = self.available_space_in_lane(
                            VehicleStage::Stage23 { lane_idx: j },
                            self.stage_23[j].poly.total_len,
                            self.cfg.max_vehicles_per_23_lane,
                            veh_len,
                        )?;
                        Some((j, space))
                    })
                    .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
                    .map(|(j, _)| j)
                    .unwrap_or_else(|| {
                        (0..n23)
                            .max_by(|&a, &b| {
                                self.feeder_turnoffs[target_f * n23 + a]
                                    .leave_s
                                    .partial_cmp(&self.feeder_turnoffs[target_f * n23 + b].leave_s)
                                    .unwrap_or(std::cmp::Ordering::Equal)
                            })
                            .unwrap_or(0)
                    });

                self.vehicles[veh_idx].target_blue_idx = target_23;
                if has_bridge {
                    self.vehicles[veh_idx].stage = VehicleStage::Bridge12ToFeeder {
                        from_12_idx: i,
                        to_feeder_idx: target_f,
                    };
                    self.vehicles[veh_idx].s = 0.0;
                } else {
                    self.vehicles[veh_idx].stage = VehicleStage::BlueFeeder { lane_idx: target_f };
                    self.vehicles[veh_idx].s = entry_s;
                }
            } else {
                let best_23 = (0..n23)
                    .filter_map(|j| {
                        let space = self.available_space_in_lane(
                            VehicleStage::Stage23 { lane_idx: j },
                            self.stage_23[j].poly.total_len,
                            self.cfg.max_vehicles_per_23_lane,
                            veh_len,
                        )?;
                        Some((j, space))
                    })
                    .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                let Some((target_23, _)) = best_23 else {
                    continue;
                };
                if self.bridges_12_23[i * n23 + target_23].is_some() {
                    self.vehicles[veh_idx].stage = VehicleStage::Bridge12To23 {
                        from_12_idx: i,
                        to_23_idx: target_23,
                    };
                    self.vehicles[veh_idx].s = 0.0;
                } else {
                    let entry_clear = self
                        .rearmost_rear_on(VehicleStage::Stage23 {
                            lane_idx: target_23,
                        })
                        .is_none_or(|rear| rear >= 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.5);
                    if entry_clear {
                        self.vehicles[veh_idx].stage = VehicleStage::Stage23 {
                            lane_idx: target_23,
                        };
                        self.vehicles[veh_idx].s = 0.0;
                    }
                }
            }
        }
    }

    fn try_dispatch_12_to_23(&mut self) {
        let n12 = self.stage_12.len();
        let n23 = self.stage_23.len();
        let nb = self.bypass_lanes.len();
        for i in 0..n12 {
            let len_12 = self.stage_12[i].poly.total_len;
            let Some((veh_idx, veh_len)) =
                self.front_ready_vehicle_on(VehicleStage::Stage12 { lane_idx: i }, len_12)
            else {
                continue;
            };
            if nb > 0 {
                if !self.orange_split_mouth_clear(i, veh_len) {
                    continue;
                }
                let pool_idx = self.vehicles[veh_idx].pool_idx;
                let model_path = self
                    .cfg
                    .vehicle_pool
                    .get(pool_idx)
                    .map(|e| e.model_path.as_str())
                    .unwrap_or("");
                if self.cfg.model_goes_to_bypass(model_path) {
                    let best_green = (0..nb)
                        .filter_map(|j| {
                            let space = self.available_space_in_lane(
                                VehicleStage::Bypass { lane_idx: j },
                                self.bypass_lanes[j].poly.total_len,
                                self.cfg.max_vehicles_per_bypass_lane,
                                veh_len,
                            )?;
                            Some((j, space))
                        })
                        .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));
                    let Some((target_b, _)) = best_green else {
                        continue;
                    };
                    if self.bridges_12_bypass[i * nb + target_b].is_some() {
                        self.vehicles[veh_idx].stage = VehicleStage::Bridge12ToBypass {
                            from_12_idx: i,
                            to_bypass_idx: target_b,
                        };
                        self.vehicles[veh_idx].s = 0.0;
                    } else {
                        let entry_clear = self
                            .rearmost_rear_on(VehicleStage::Bypass { lane_idx: target_b })
                            .is_none_or(|rear| {
                                rear >= 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.5
                            });
                        if entry_clear {
                            self.vehicles[veh_idx].stage =
                                VehicleStage::Bypass { lane_idx: target_b };
                            self.vehicles[veh_idx].s = 0.0;
                        }
                    }
                    continue;
                }
            }
            // Choose Stage 2–3 lane with the most available space (balances D, E, F, G naturally!)
            let best_23 = (0..n23)
                .filter_map(|j| {
                    let space = self.available_space_in_lane(
                        VehicleStage::Stage23 { lane_idx: j },
                        self.stage_23[j].poly.total_len,
                        self.cfg.max_vehicles_per_23_lane,
                        veh_len,
                    )?;
                    Some((j, space))
                })
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

            let Some((target_23, _)) = best_23 else {
                continue;
            };
            if self.bridges_12_23[i * n23 + target_23].is_some() {
                self.vehicles[veh_idx].stage = VehicleStage::Bridge12To23 {
                    from_12_idx: i,
                    to_23_idx: target_23,
                };
                self.vehicles[veh_idx].s = 0.0;
            } else {
                let entry_clear = self
                    .rearmost_rear_on(VehicleStage::Stage23 {
                        lane_idx: target_23,
                    })
                    .is_none_or(|rear| rear >= 0.5 * veh_len + self.cfg.min_safe_gap_m * 0.5);
                if entry_clear {
                    self.vehicles[veh_idx].stage = VehicleStage::Stage23 {
                        lane_idx: target_23,
                    };
                    self.vehicles[veh_idx].s = 0.0;
                }
            }
        }
    }

    fn try_spawn_stage_12(&mut self, dt: f64) {
        if self.spawn_paused {
            self.spawn_blocked_backpressure = false;
            return;
        }
        let n12 = self.stage_12.len();
        let mut any_blocked = false;
        let mut all_blocked = n12 > 0;
        for i in 0..n12 {
            self.stage_12[i].spawn_cooldown = (self.stage_12[i].spawn_cooldown - dt).max(0.0);
            let lane_len = self.stage_12[i].poly.total_len;

            // Lock in the next vehicle model once so long vehicles (Bus/Truck) are never starved
            // by shorter cars/motorbikes when Stage 1-2 has backpressure!
            let pool_idx = match self.stage_12[i].pending_pool_idx {
                Some(p) if p < self.cfg.vehicle_pool.len() => p,
                _ => {
                    let p = self.pick_pool_index();
                    self.stage_12[i].pending_pool_idx = Some(p);
                    p
                }
            };
            let length_m = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
            let exact_clear = self
                .available_space_in_lane(
                    VehicleStage::Stage12 { lane_idx: i },
                    lane_len,
                    self.cfg.max_vehicles_per_12_lane,
                    length_m,
                )
                .is_some();

            if !exact_clear {
                any_blocked = true;
                continue;
            }
            all_blocked = false;

            if self.stage_12[i].spawn_cooldown > 0.0 {
                continue;
            }

            let id = self.next_vehicle_id;
            self.next_vehicle_id += 1;
            let init_s = (0.5 * length_m).min(lane_len * 0.5);
            let init_speed = self.cfg.cruise_speed_mps * 0.6;
            self.vehicles.push(StagingVehicle {
                id,
                pool_idx,
                stage: VehicleStage::Stage12 { lane_idx: i },
                s: init_s,
                speed: init_speed,
                length_m,
                target_blue_idx: 0,
                despawning_progress: 0.0,
                is_despawning: false,
            });
            self.stage_12[i].pending_pool_idx = None;
            self.stage_12[i].spawn_cooldown = self.cfg.spawn_interval_sec;
        }
        self.spawn_blocked_backpressure = any_blocked && all_blocked;
    }

    fn integrate_vehicles(&mut self, dt: f64) {
        let gap = self.cfg.min_safe_gap_m;
        let max_accel = 4.2_f64;
        let max_decel = 9.5_f64;
        let gate_is_open = matches!(self.exit_gate, ExitGatePhase::Draining { .. });
        let green_gate_is_open = matches!(self.green_exit_gate, ExitGatePhase::Draining { .. });
        let yield_67_line = self.active_67_merge_yield_line();
        let n67 = self.stage_67.len();

        let n = self.vehicles.len();
        let mut target_speeds = vec![self.cfg.cruise_speed_mps; n];

        for i in 0..n {
            let v = &self.vehicles[i];
            if v.is_despawning {
                target_speeds[i] = self.cfg.cruise_speed_mps * 0.85;
                continue;
            }
            let Some(poly) = self.poly_for_stage(v.stage) else {
                target_speeds[i] = 0.0;
                continue;
            };
            let lane_len = poly.total_len;

            let is_bridge = matches!(
                v.stage,
                VehicleStage::Bridge12To23 { .. }
                    | VehicleStage::Bridge12ToFeeder { .. }
                    | VehicleStage::BridgeFeederTo23 { .. }
                    | VehicleStage::Bridge12ToBypass { .. }
                    | VehicleStage::Bridge23To67 { .. }
                    | VehicleStage::Crossing34 { .. }
                    | VehicleStage::Bridge45To56 { .. }
                    | VehicleStage::Bridge56To67 { .. }
            );

            let mut desired = if is_bridge {
                self.cfg.crossing_speed_mps
            } else {
                self.cfg.cruise_speed_mps
            };

            // (1) Car-following constraint against immediate leader on the SAME stage polyline
            let mut min_headway = f64::INFINITY;
            let mut leader_speed = desired;
            for j in 0..n {
                if i == j {
                    continue;
                }
                let other = &self.vehicles[j];
                if other.stage != v.stage || other.is_despawning {
                    continue;
                }
                if other.s > v.s {
                    let bumper_gap = (other.s - 0.5 * other.length_m) - (v.s + 0.5 * v.length_m);
                    if bumper_gap < min_headway {
                        min_headway = bumper_gap;
                        leader_speed = other.speed;
                    }
                }
            }

            // (1b) If on Stage 6–7, ALSO treat any vehicle currently mid-bridge (`Bridge56To67` / `Bridge23To67`)
            // merging ahead of us on the SAME Stage 6–7 lane as an active leader so we yield smoothly!
            if let VehicleStage::Stage67 { lane_idx } = v.stage {
                for j in 0..n {
                    if i == j {
                        continue;
                    }
                    let other = &self.vehicles[j];
                    if other.is_despawning {
                        continue;
                    }
                    let other_ms_opt = match other.stage {
                        VehicleStage::Bridge56To67 {
                            from_56_idx,
                            to_67_idx,
                        } if to_67_idx == lane_idx => Some(
                            self.bridges_56_67
                                .get(from_56_idx * n67 + to_67_idx)
                                .map(|mb| mb.merge_s)
                                .unwrap_or(0.0),
                        ),
                        VehicleStage::Bridge23To67 {
                            from_23_idx,
                            to_67_idx,
                        } if to_67_idx == lane_idx => Some(
                            self.bridges_23_67
                                .get(from_23_idx * n67 + to_67_idx)
                                .map(|mb| mb.merge_s)
                                .unwrap_or(0.0),
                        ),
                        _ => None,
                    };
                    if let Some(other_ms) = other_ms_opt
                        && other_ms > v.s
                    {
                        let bumper_gap =
                            (other_ms - 0.5 * other.length_m) - (v.s + 0.5 * v.length_m);
                        if bumper_gap < min_headway {
                            min_headway = bumper_gap;
                            leader_speed = 0.0;
                        }
                    }
                }
            }

            // (2) If on a bridge approaching destination lane, ALSO respect destination lane's leader ahead of entry `s`
            if is_bridge {
                let (dest_stage, dest_entry_s) = match v.stage {
                    VehicleStage::Bridge12To23 { to_23_idx, .. } => {
                        (Some(VehicleStage::Stage23 { lane_idx: to_23_idx }), 0.0)
                    }
                    VehicleStage::Bridge12ToFeeder {
                        from_12_idx,
                        to_feeder_idx,
                    } => {
                        let es = self
                            .bridges_12_feeder
                            .get(from_12_idx * self.blue_feeders.len() + to_feeder_idx)
                            .map(|e| e.entry_s)
                            .unwrap_or(0.0);
                        (
                            Some(VehicleStage::BlueFeeder {
                                lane_idx: to_feeder_idx,
                            }),
                            es,
                        )
                    }
                    VehicleStage::BridgeFeederTo23 {
                        from_feeder_idx,
                        to_23_idx,
                    } => {
                        let ls = self
                            .feeder_turnoffs
                            .get(from_feeder_idx * self.stage_23.len() + to_23_idx)
                            .map(|to| to.landing_s)
                            .unwrap_or(0.0);
                        (Some(VehicleStage::Stage23 { lane_idx: to_23_idx }), ls)
                    }
                    VehicleStage::Bridge12ToBypass { to_bypass_idx, .. } => (
                        Some(VehicleStage::Bypass {
                            lane_idx: to_bypass_idx,
                        }),
                        0.0,
                    ),
                    VehicleStage::Bridge23To67 {
                        from_23_idx,
                        to_67_idx,
                    } => {
                        let ms = self
                            .bridges_23_67
                            .get(from_23_idx * n67 + to_67_idx)
                            .map(|mb| mb.merge_s)
                            .unwrap_or(0.0);
                        (Some(VehicleStage::Stage67 { lane_idx: to_67_idx }), ms)
                    }
                    VehicleStage::Crossing34 { to_45_idx, .. } => (
                        Some(VehicleStage::Stage45 {
                            corridor_idx: to_45_idx,
                        }),
                        0.0,
                    ),
                    VehicleStage::Bridge45To56 { corridor_idx } => {
                        (Some(VehicleStage::Stage56 { corridor_idx }), 0.0)
                    }
                    VehicleStage::Bridge56To67 {
                        from_56_idx,
                        to_67_idx,
                    } => {
                        let ms = self
                            .bridges_56_67
                            .get(from_56_idx * n67 + to_67_idx)
                            .map(|mb| mb.merge_s)
                            .unwrap_or(0.0);
                        (Some(VehicleStage::Stage67 { lane_idx: to_67_idx }), ms)
                    }
                    _ => (None, 0.0),
                };
                if let Some(ds) = dest_stage {
                    let dist_to_dest_entry = (lane_len - (v.s + 0.5 * v.length_m)).max(0.0);
                    for j in 0..n {
                        let other = &self.vehicles[j];
                        if other.stage == ds
                            && !other.is_despawning
                            && other.s >= dest_entry_s - 0.35 * other.length_m
                        {
                            let bumper_gap = dist_to_dest_entry
                                + ((other.s - 0.5 * other.length_m) - dest_entry_s);
                            if bumper_gap < min_headway {
                                min_headway = bumper_gap;
                                leader_speed = other.speed;
                            }
                        }
                    }
                }
            }

            // (2b) Polite T-junction yield on Stage 6–7: let active round-robin 5–6 lane merge cleanly!
            if let (VehicleStage::Stage67 { lane_idx }, Some((y_lane, yield_stop_s))) =
                (v.stage, yield_67_line)
                && lane_idx == y_lane
            {
                let front_bumper = v.s + 0.5 * v.length_m;
                if front_bumper <= yield_stop_s + 0.6 {
                    let dist_to_yield = (yield_stop_s - front_bumper).max(0.0);
                    if dist_to_yield <= 0.08 {
                        desired = 0.0;
                    } else {
                        let yield_v = (2.0 * 4.2 * dist_to_yield).sqrt();
                        desired = desired.min(yield_v);
                    }
                }
            }

            // Smooth kinematic braking curve behind leader
            if min_headway.is_finite() {
                let net_dist = min_headway - gap;
                if net_dist <= 0.05 {
                    desired = 0.0;
                } else {
                    let safe_v = (leader_speed * leader_speed + 2.0 * 4.5 * net_dist)
                        .max(0.0)
                        .sqrt();
                    desired = desired.min(safe_v);
                }
            }

            // (3) End-of-lane / turn-off stop line constraint
            if let VehicleStage::BlueFeeder { lane_idx: f } = v.stage {
                let n23 = self.stage_23.len();
                if n23 > 0 {
                    let tb = v.target_blue_idx.min(n23 - 1);
                    let to = &self.feeder_turnoffs[f * n23 + tb];
                    let eff_leave_s = to.leave_s.min((lane_len - 0.5 * v.length_m).max(0.0));
                    let target_open = self
                        .blue_lane_ready_for_turnoff(tb, v.length_m, to.landing_s)
                        .is_some();
                    let dist_to_turn = (eff_leave_s - v.s).max(0.0);
                    if !target_open {
                        // Target Blue lane is full -> brake smoothly to a stop at turn-off point
                        if dist_to_turn <= 0.08 {
                            desired = 0.0;
                        } else {
                            let stop_v = (2.0 * 4.2 * dist_to_turn).sqrt();
                            desired = desired.min(stop_v);
                        }
                    } else if dist_to_turn < 10.0 {
                        // Smoothly match cornering speed as we approach the open turn-off
                        desired = desired.min(self.cfg.crossing_speed_mps);
                    }
                }
            }

            let must_stop_at_end = match v.stage {
                VehicleStage::Stage12 { .. }
                | VehicleStage::BlueFeeder { .. }
                | VehicleStage::Stage23 { .. }
                | VehicleStage::Stage45 { .. }
                | VehicleStage::Stage56 { .. } => true,
                VehicleStage::Stage67 { .. } | VehicleStage::Bypass { .. } => {
                    let gate_blocked = !self.external_gate_targets.is_empty()
                        && self.cfg.vehicle_pool.get(v.pool_idx).is_some_and(|e| {
                            check_external_gate_route(
                                &self.external_gate_targets,
                                &e.model_path,
                                v.length_m,
                            ) == GateExternalRouteDecision::HoldBackpressure
                        });
                    let (free_flow, gate_open, dwell) = match v.stage {
                        VehicleStage::Stage67 { .. } => (
                            self.pink_free_flow,
                            gate_is_open,
                            self.cfg.exit_vehicle_dwell_sec,
                        ),
                        _ => (
                            self.green_free_flow,
                            green_gate_is_open,
                            self.cfg.green_exit_vehicle_dwell_sec,
                        ),
                    };
                    gate_blocked || (!free_flow && (!gate_open || dwell > 0.05))
                }
                _ => false,
            };

            if must_stop_at_end {
                let dist_to_stop = lane_len - (v.s + 0.5 * v.length_m);
                if dist_to_stop <= 0.08 {
                    desired = 0.0;
                } else {
                    let stop_v = (2.0 * 4.2 * dist_to_stop).sqrt();
                    desired = desired.min(stop_v);
                }
            }

            target_speeds[i] = desired.max(0.0);
        }

        // Apply acceleration/deceleration and advance `s`
        let mut to_remove: Vec<usize> = Vec::new();
        let mut exited_pink_now: u32 = 0;
        let mut exited_green_now: u32 = 0;

        for i in 0..n {
            let target_v = target_speeds[i];
            let lane_len = self
                .poly_for_stage(self.vehicles[i].stage)
                .map(|p| p.total_len)
                .unwrap_or(1.0);
            let v = &mut self.vehicles[i];
            if target_v > v.speed {
                v.speed = (v.speed + max_accel * dt).min(target_v);
            } else {
                v.speed = (v.speed - max_decel * dt).max(target_v);
            }

            if v.is_despawning {
                v.s += v.speed * dt;
                v.despawning_progress += dt / 0.35;
                if v.despawning_progress >= 1.0 {
                    to_remove.push(i);
                }
                continue;
            }

            v.s += v.speed * dt;

            // Handle end-of-bridge arrival & Point 7 / Green exit
            match v.stage {
                VehicleStage::Bridge12To23 { to_23_idx, .. } => {
                    if v.s >= lane_len {
                        v.stage = VehicleStage::Stage23 {
                            lane_idx: to_23_idx,
                        };
                        v.s = (v.s - lane_len).max(0.0);
                    }
                }
                VehicleStage::Bridge12ToFeeder {
                    from_12_idx,
                    to_feeder_idx,
                } => {
                    if v.s >= lane_len {
                        let overshoot = (v.s - lane_len).max(0.0);
                        let es = self
                            .bridges_12_feeder
                            .get(from_12_idx * self.blue_feeders.len() + to_feeder_idx)
                            .map(|e| e.entry_s)
                            .unwrap_or(0.0);
                        let f_len = self
                            .blue_feeders
                            .get(to_feeder_idx)
                            .map(|l| l.poly.total_len)
                            .unwrap_or(1.0);
                        v.stage = VehicleStage::BlueFeeder {
                            lane_idx: to_feeder_idx,
                        };
                        v.s = (es + overshoot).clamp(0.0, (f_len - 0.5 * v.length_m).max(0.0));
                    }
                }
                VehicleStage::BlueFeeder { lane_idx: f } => {
                    let n23 = self.stage_23.len();
                    let max_lane_s = (lane_len - 0.5 * v.length_m).max(0.0);
                    let cap_s = if n23 > 0 {
                        let tb = v.target_blue_idx.min(n23 - 1);
                        self.feeder_turnoffs[f * n23 + tb].leave_s.min(max_lane_s)
                    } else {
                        max_lane_s
                    };
                    if v.s > cap_s {
                        v.s = cap_s;
                        v.speed = 0.0;
                    }
                }
                VehicleStage::BridgeFeederTo23 {
                    from_feeder_idx,
                    to_23_idx,
                } => {
                    if v.s >= lane_len {
                        let overshoot = (v.s - lane_len).max(0.0);
                        let ls = self
                            .feeder_turnoffs
                            .get(from_feeder_idx * self.stage_23.len() + to_23_idx)
                            .map(|to| to.landing_s)
                            .unwrap_or(0.0);
                        let b_len = self
                            .stage_23
                            .get(to_23_idx)
                            .map(|l| l.poly.total_len)
                            .unwrap_or(1.0);
                        v.stage = VehicleStage::Stage23 {
                            lane_idx: to_23_idx,
                        };
                        v.s = (ls + overshoot).clamp(0.0, (b_len - 0.5 * v.length_m).max(0.0));
                    }
                }
                VehicleStage::Bridge12ToBypass { to_bypass_idx, .. } => {
                    if v.s >= lane_len {
                        v.stage = VehicleStage::Bypass {
                            lane_idx: to_bypass_idx,
                        };
                        v.s = (v.s - lane_len).max(0.0);
                    }
                }
                VehicleStage::Bridge23To67 {
                    from_23_idx,
                    to_67_idx,
                } => {
                    if v.s >= lane_len {
                        let overshoot = (v.s - lane_len).max(0.0);
                        let merge_s = self
                            .bridges_23_67
                            .get(from_23_idx * n67 + to_67_idx)
                            .map(|mb| mb.merge_s)
                            .unwrap_or(0.0);
                        let lane_67_len = self
                            .stage_67
                            .get(to_67_idx)
                            .map(|l| l.poly.total_len)
                            .unwrap_or(1.0);
                        let entry_base = if merge_s > 0.5 { merge_s } else { 0.0 };
                        v.stage = VehicleStage::Stage67 {
                            lane_idx: to_67_idx,
                        };
                        v.s = (entry_base + overshoot)
                            .clamp(0.0, (lane_67_len - 0.5 * v.length_m).max(0.0));
                    }
                }
                VehicleStage::Crossing34 { to_45_idx, .. } => {
                    if v.s >= lane_len {
                        v.stage = VehicleStage::Stage45 {
                            corridor_idx: to_45_idx,
                        };
                        v.s = (v.s - lane_len).max(0.0);
                    }
                }
                VehicleStage::Bridge45To56 { corridor_idx } => {
                    if v.s >= lane_len {
                        v.stage = VehicleStage::Stage56 { corridor_idx };
                        v.s = (v.s - lane_len).max(0.0);
                    }
                }
                VehicleStage::Bridge56To67 {
                    from_56_idx,
                    to_67_idx,
                } => {
                    if v.s >= lane_len {
                        let overshoot = (v.s - lane_len).max(0.0);
                        let merge_s = self
                            .bridges_56_67
                            .get(from_56_idx * n67 + to_67_idx)
                            .map(|mb| mb.merge_s)
                            .unwrap_or(0.0);
                        let lane_67_len = self
                            .stage_67
                            .get(to_67_idx)
                            .map(|l| l.poly.total_len)
                            .unwrap_or(1.0);
                        let entry_base = if merge_s > 0.5 { merge_s } else { 0.0 };
                        v.stage = VehicleStage::Stage67 {
                            lane_idx: to_67_idx,
                        };
                        v.s = (entry_base + overshoot)
                            .clamp(0.0, (lane_67_len - 0.5 * v.length_m).max(0.0));
                    }
                }
                VehicleStage::Bypass { .. } => {
                    let front_bumper = v.s + 0.5 * v.length_m;
                    let has_gate_targets = !self.external_gate_targets.is_empty();
                    let blocked = has_gate_targets
                        && self.cfg.vehicle_pool.get(v.pool_idx).is_some_and(|e| {
                            check_external_gate_route(
                                &self.external_gate_targets,
                                &e.model_path,
                                v.length_m,
                            ) == GateExternalRouteDecision::HoldBackpressure
                        });
                    let mut should_exit = false;
                    let mut exit_overflow = 0.0_f64;
                    if self.green_free_flow {
                        if !blocked && front_bumper >= lane_len {
                            should_exit = true;
                            exit_overflow = (front_bumper - lane_len).max(0.0);
                        } else if blocked {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        }
                    } else if let ExitGatePhase::Draining {
                        exited_in_batch,
                        dwell_timer_sec,
                    } = &mut self.green_exit_gate
                    {
                        if *exited_in_batch + exited_green_now < self.cfg.green_exit_batch_count {
                            if self.cfg.green_exit_vehicle_dwell_sec > 0.05 {
                                let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                                if v.s >= max_s {
                                    v.s = max_s;
                                    v.speed = 0.0;
                                    if !blocked {
                                        *dwell_timer_sec += dt;
                                        if *dwell_timer_sec >= self.cfg.green_exit_vehicle_dwell_sec
                                        {
                                            *dwell_timer_sec = 0.0;
                                            should_exit = true;
                                        }
                                    }
                                }
                            } else if !blocked && front_bumper >= lane_len {
                                should_exit = true;
                                exit_overflow = (front_bumper - lane_len).max(0.0);
                            } else if blocked {
                                let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                                if v.s > max_s {
                                    v.s = max_s;
                                    v.speed = 0.0;
                                }
                            }
                        } else {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        }
                    } else {
                        let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                        if v.s > max_s {
                            v.s = max_s;
                            v.speed = 0.0;
                        }
                    }
                    if should_exit {
                        let mut handed_off = false;
                        if has_gate_targets
                            && let Some(entry) = self.cfg.vehicle_pool.get(v.pool_idx).cloned()
                        {
                            match reserve_external_gate_route(
                                &mut self.external_gate_targets,
                                &entry.model_path,
                                v.length_m,
                            ) {
                                GateExternalRouteDecision::TransferToGate(gid) => {
                                    self.pending_exit_handoffs.push(ExternalStagingExitVehicle {
                                        target_gate_id: gid,
                                        entry,
                                        speed: v.speed.max(self.cfg.cruise_speed_mps * 0.6),
                                        overflow_s: exit_overflow,
                                    });
                                    to_remove.push(i);
                                    handed_off = true;
                                    exited_green_now += 1;
                                }
                                GateExternalRouteDecision::NoCompatibleGate => {
                                    v.is_despawning = true;
                                    v.despawning_progress = 0.0;
                                    handed_off = true;
                                    exited_green_now += 1;
                                }
                                GateExternalRouteDecision::HoldBackpressure => {
                                    let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                                    if v.s > max_s {
                                        v.s = max_s;
                                    }
                                    v.speed = 0.0;
                                }
                            }
                        }
                        if !has_gate_targets && !handed_off {
                            v.is_despawning = true;
                            v.despawning_progress = 0.0;
                            exited_green_now += 1;
                        }
                    }
                }
                VehicleStage::Stage67 { .. } => {
                    let front_bumper = v.s + 0.5 * v.length_m;
                    let has_gate_targets = !self.external_gate_targets.is_empty();
                    let blocked = has_gate_targets
                        && self.cfg.vehicle_pool.get(v.pool_idx).is_some_and(|e| {
                            check_external_gate_route(
                                &self.external_gate_targets,
                                &e.model_path,
                                v.length_m,
                            ) == GateExternalRouteDecision::HoldBackpressure
                        });
                    let mut should_exit = false;
                    let mut exit_overflow = 0.0_f64;
                    if self.pink_free_flow {
                        if !blocked && front_bumper >= lane_len {
                            should_exit = true;
                            exit_overflow = (front_bumper - lane_len).max(0.0);
                        } else if blocked {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        }
                    } else if let ExitGatePhase::Draining {
                        exited_in_batch,
                        dwell_timer_sec,
                    } = &mut self.exit_gate
                    {
                        if *exited_in_batch + exited_pink_now < self.cfg.exit_batch_count {
                            if self.cfg.exit_vehicle_dwell_sec > 0.05 {
                                // Optional per-vehicle dwell stop at Point 7 / Pink end
                                let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                                if v.s >= max_s {
                                    v.s = max_s;
                                    v.speed = 0.0;
                                    if !blocked {
                                        *dwell_timer_sec += dt;
                                        if *dwell_timer_sec >= self.cfg.exit_vehicle_dwell_sec {
                                            *dwell_timer_sec = 0.0;
                                            should_exit = true;
                                        }
                                    }
                                }
                            } else if !blocked && front_bumper >= lane_len {
                                // Smooth continuous exit & despawn at Point 7 / Pink end!
                                should_exit = true;
                                exit_overflow = (front_bumper - lane_len).max(0.0);
                            } else if blocked {
                                let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                                if v.s > max_s {
                                    v.s = max_s;
                                    v.speed = 0.0;
                                }
                            }
                        } else {
                            // Batch quota already hit this tick -> stop cleanly at Point 7
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        }
                    } else {
                        // Holding phase -> clamp strictly behind Point 7
                        let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                        if v.s > max_s {
                            v.s = max_s;
                            v.speed = 0.0;
                        }
                    }
                    if should_exit {
                        let mut handed_off = false;
                        if has_gate_targets
                            && let Some(entry) = self.cfg.vehicle_pool.get(v.pool_idx).cloned()
                        {
                            match reserve_external_gate_route(
                                &mut self.external_gate_targets,
                                &entry.model_path,
                                v.length_m,
                            ) {
                                GateExternalRouteDecision::TransferToGate(gid) => {
                                    self.pending_exit_handoffs.push(ExternalStagingExitVehicle {
                                        target_gate_id: gid,
                                        entry,
                                        speed: v.speed.max(self.cfg.cruise_speed_mps * 0.6),
                                        overflow_s: exit_overflow,
                                    });
                                    to_remove.push(i);
                                    handed_off = true;
                                    exited_pink_now += 1;
                                }
                                GateExternalRouteDecision::NoCompatibleGate => {
                                    v.is_despawning = true;
                                    v.despawning_progress = 0.0;
                                    handed_off = true;
                                    exited_pink_now += 1;
                                }
                                GateExternalRouteDecision::HoldBackpressure => {
                                    let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                                    if v.s > max_s {
                                        v.s = max_s;
                                    }
                                    v.speed = 0.0;
                                }
                            }
                        }
                        if !has_gate_targets && !handed_off {
                            v.is_despawning = true;
                            v.despawning_progress = 0.0;
                            exited_pink_now += 1;
                        }
                    }
                }
                _ => {
                    // Straight queue lanes clamp front bumper neatly at their stop line
                    let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                    if v.s > max_s {
                        v.s = max_s;
                        v.speed = 0.0;
                    }
                }
            }
        }

        if exited_pink_now > 0 {
            self.total_exited_pink = self.total_exited_pink.saturating_add(exited_pink_now as u64);
            self.total_exited = self.total_exited.saturating_add(exited_pink_now as u64);
            if !self.pink_free_flow
                && let ExitGatePhase::Draining {
                    exited_in_batch, ..
                } = &mut self.exit_gate
            {
                *exited_in_batch = exited_in_batch.saturating_add(exited_pink_now);
                if *exited_in_batch >= self.cfg.exit_batch_count {
                    self.exit_gate = ExitGatePhase::Holding {
                        front_arrived: false,
                        timer_sec: 0.0,
                    };
                }
            }
        }
        if exited_green_now > 0 {
            self.total_exited_green = self
                .total_exited_green
                .saturating_add(exited_green_now as u64);
            self.total_exited = self.total_exited.saturating_add(exited_green_now as u64);
            if !self.green_free_flow
                && let ExitGatePhase::Draining {
                    exited_in_batch, ..
                } = &mut self.green_exit_gate
            {
                *exited_in_batch = exited_in_batch.saturating_add(exited_green_now);
                if *exited_in_batch >= self.cfg.green_exit_batch_count {
                    self.green_exit_gate = ExitGatePhase::Holding {
                        front_arrived: false,
                        timer_sec: 0.0,
                    };
                }
            }
        }

        // Remove completed despawned vehicles in reverse order
        for idx in to_remove.into_iter().rev() {
            self.vehicles.swap_remove(idx);
        }

        // Enforce strict non-overlap invariant on every straight stage (defense-in-depth)
        self.enforce_non_overlap();
    }

    fn enforce_non_overlap(&mut self) {
        let gap = self.cfg.min_safe_gap_m * 0.85;
        let stages_to_check: Vec<VehicleStage> = {
            let mut s = Vec::new();
            for i in 0..self.stage_12.len() {
                s.push(VehicleStage::Stage12 { lane_idx: i });
            }
            for i in 0..self.blue_feeders.len() {
                s.push(VehicleStage::BlueFeeder { lane_idx: i });
            }
            for i in 0..self.bypass_lanes.len() {
                s.push(VehicleStage::Bypass { lane_idx: i });
            }
            for i in 0..self.stage_23.len() {
                s.push(VehicleStage::Stage23 { lane_idx: i });
            }
            for k in 0..self.stage_456.len() {
                s.push(VehicleStage::Stage45 { corridor_idx: k });
                s.push(VehicleStage::Stage56 { corridor_idx: k });
            }
            for i in 0..self.stage_67.len() {
                s.push(VehicleStage::Stage67 { lane_idx: i });
            }
            s
        };

        let mut indices: Vec<usize> = Vec::new();
        for st in stages_to_check {
            indices.clear();
            for (i, v) in self.vehicles.iter().enumerate() {
                if v.stage == st && !v.is_despawning {
                    indices.push(i);
                }
            }
            if indices.len() < 2 {
                continue;
            }
            // Sort front-to-back (descending `s`)
            indices.sort_by(|&a, &b| {
                self.vehicles[b]
                    .s
                    .partial_cmp(&self.vehicles[a].s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            for pair in indices.windows(2) {
                let lead_i = pair[0];
                let fol_i = pair[1];
                let max_fol_s = self.vehicles[lead_i].s
                    - 0.5 * self.vehicles[lead_i].length_m
                    - 0.5 * self.vehicles[fol_i].length_m
                    - gap;
                if self.vehicles[fol_i].s > max_fol_s {
                    self.vehicles[fol_i].s = max_fol_s.max(0.0);
                    self.vehicles[fol_i].speed =
                        self.vehicles[fol_i].speed.min(self.vehicles[lead_i].speed);
                }
            }
        }
    }

    pub fn live_status(&self) -> TrafficStagingLiveStatus {
        let mut count_12 = 0;
        let mut count_bypass = 0;
        let mut count_23 = 0;
        let mut count_34_crossing = 0;
        let mut count_45 = 0;
        let mut count_56 = 0;
        let mut count_67 = 0;

        for v in &self.vehicles {
            match v.stage {
                VehicleStage::Stage12 { .. }
                | VehicleStage::Bridge12To23 { .. }
                | VehicleStage::Bridge12ToFeeder { .. } => count_12 += 1,
                VehicleStage::Bypass { .. } | VehicleStage::Bridge12ToBypass { .. } => {
                    count_bypass += 1
                }
                VehicleStage::BlueFeeder { .. }
                | VehicleStage::BridgeFeederTo23 { .. }
                | VehicleStage::Stage23 { .. }
                | VehicleStage::Bridge23To67 { .. } => count_23 += 1,
                VehicleStage::Crossing34 { .. } => count_34_crossing += 1,
                VehicleStage::Stage45 { .. } | VehicleStage::Bridge45To56 { .. } => count_45 += 1,
                VehicleStage::Stage56 { .. } | VehicleStage::Bridge56To67 { .. } => count_56 += 1,
                VehicleStage::Stage67 { .. } => count_67 += 1,
            }
        }

        let (exit_is_draining, exit_waiting_first_vehicle, exit_pause_remaining_sec, exit_batch_done) =
            match self.exit_gate {
                ExitGatePhase::Holding {
                    front_arrived,
                    timer_sec,
                } => (
                    false,
                    !front_arrived,
                    (self.cfg.exit_pause_sec - timer_sec).max(0.0),
                    0,
                ),
                ExitGatePhase::Draining {
                    exited_in_batch, ..
                } => (true, false, 0.0, exited_in_batch),
            };
        let (green_is_draining, green_pause_remaining_sec) = match self.green_exit_gate {
            ExitGatePhase::Holding { timer_sec, .. } => {
                (false, (self.cfg.green_exit_pause_sec - timer_sec).max(0.0))
            }
            ExitGatePhase::Draining { .. } => (true, 0.0),
        };

        let rr_23_lane_name = self
            .stage_23
            .get(self.rr_23.current_lane)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| "-".to_string());
        let rr_56_lane_name = self
            .stage_456
            .get(self.rr_56.current_lane)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| "-".to_string());

        TrafficStagingLiveStatus {
            is_filter_bypass: self.cfg.is_filter_bypass(),
            has_bypass: !self.bypass_lanes.is_empty(),
            exit_is_draining,
            exit_waiting_first_vehicle,
            exit_pause_remaining_sec,
            exit_batch_done,
            exit_batch_target: self.cfg.exit_batch_count,
            green_is_draining,
            green_pause_remaining_sec,
            green_free_flow: self.green_free_flow,
            pink_free_flow: self.pink_free_flow,
            total_exited: self.total_exited,
            total_exited_green: self.total_exited_green,
            total_exited_pink: self.total_exited_pink,
            total_vehicles: self.vehicles.len(),
            count_12,
            count_bypass,
            count_23,
            count_34_crossing,
            count_45,
            count_56,
            count_67,
            rr_23_lane_name,
            rr_23_sent_in_turn: self.rr_23.dispatched_in_turn,
            rr_23_batch_size: self.cfg.stage23_batch_size,
            rr_56_lane_name,
            rr_56_sent_in_turn: self.rr_56.dispatched_in_turn,
            rr_56_batch_size: self.cfg.stage56_batch_size,
            spawn_blocked_backpressure: self.spawn_blocked_backpressure,
            spawn_paused: self.spawn_paused,
        }
    }

    pub fn active_poses(&self) -> Vec<TrafficVehiclePose> {
        let mut out = Vec::with_capacity(self.vehicles.len());
        let alpha = self.render_alpha_sec;

        for v in &self.vehicles {
            let Some(entry) = self.cfg.vehicle_pool.get(v.pool_idx) else {
                continue;
            };
            let Some(poly) = self.poly_for_stage(v.stage) else {
                continue;
            };
            let extrap_s = (v.s + v.speed * alpha).clamp(0.0, poly.total_len);
            let sample = poly.sample(extrap_s);
            let yaw_deg = sample.fx.atan2(sample.fz).to_degrees() + entry.rot_y_offset_deg;

            let fade_scale = if v.is_despawning {
                (1.0 - v.despawning_progress).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };

            let lane_source_idx = match v.stage {
                VehicleStage::Stage12 { lane_idx }
                | VehicleStage::Bridge12To23 {
                    from_12_idx: lane_idx,
                    ..
                }
                | VehicleStage::Bridge12ToFeeder {
                    from_12_idx: lane_idx,
                    ..
                }
                | VehicleStage::Bridge12ToBypass {
                    from_12_idx: lane_idx,
                    ..
                } => self.stage_12.get(lane_idx).map(|l| l.source_idx).unwrap_or(0),
                VehicleStage::BlueFeeder { lane_idx }
                | VehicleStage::BridgeFeederTo23 {
                    from_feeder_idx: lane_idx,
                    ..
                } => self
                    .blue_feeders
                    .get(lane_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                VehicleStage::Bypass { lane_idx } => self
                    .bypass_lanes
                    .get(lane_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                VehicleStage::Stage23 { lane_idx }
                | VehicleStage::Bridge23To67 {
                    from_23_idx: lane_idx,
                    ..
                }
                | VehicleStage::Crossing34 {
                    from_23_idx: lane_idx,
                    ..
                } => self.stage_23.get(lane_idx).map(|l| l.source_idx).unwrap_or(0),
                VehicleStage::Stage45 { corridor_idx }
                | VehicleStage::Bridge45To56 { corridor_idx }
                | VehicleStage::Stage56 { corridor_idx }
                | VehicleStage::Bridge56To67 {
                    from_56_idx: corridor_idx,
                    ..
                } => self
                    .stage_456
                    .get(corridor_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                VehicleStage::Stage67 { lane_idx } => {
                    self.stage_67.get(lane_idx).map(|l| l.source_idx).unwrap_or(0)
                }
            };

            let behavior = if v.speed < 0.35 {
                TrafficBehaviorState::WaitingSignal
            } else if matches!(v.stage, VehicleStage::Crossing34 { .. }) {
                TrafficBehaviorState::Overtaking
            } else {
                TrafficBehaviorState::Cruising
            };

            out.push(TrafficVehiclePose {
                vehicle_id: v.id,
                lane_source_idx,
                model_path: entry.model_path.clone(),
                x: sample.x as f32,
                y: sample.y as f32,
                z: sample.z as f32,
                rot_y_deg: yaw_deg as f32,
                scale: entry.scale as f32,
                fade_scale,
                speed_mps: v.speed as f32,
                behavior,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(anchor: GeoAnchor, x: f64, z: f64) -> [f64; 3] {
        let (lng, lat, _) = anchor.local_to_lng_lat_alt([x as f32, 0.0, z as f32]);
        [lng, lat, 0.0]
    }

    fn sample_pool() -> Vec<TrafficVehicleEntry> {
        vec![TrafficVehicleEntry {
            model_path: "models/kendaraans/avanza.glb".into(),
            name: "Avanza".into(),
            scale: 1.0,
            length_m: 4.5,
            weight: 1.0,
            rot_y_offset_deg: 0.0,
        }]
    }

    /// Builds a realistic 6-stage port-like layout matching the user's diagram:
    /// 1->2 (1 lane), 2->3 (4 lanes D,E,F,G), auto 3->4, 4->5 & 5->6 (3 pairs A,B,C), 6->7 (1 lane).
    fn sample_port_config(anchor: GeoAnchor) -> TrafficStagingConfig {
        TrafficStagingConfig {
            stage_12_lanes: vec![StagingLane::new(
                "Pendekat 1",
                vec![pt(anchor, -120.0, 20.0), pt(anchor, -60.0, 0.0)],
            )],
            stage_23_lanes: vec![
                StagingLane::new("Jalur D", vec![pt(anchor, -55.0, -15.0), pt(anchor, -10.0, -15.0)]),
                StagingLane::new("Jalur E", vec![pt(anchor, -55.0, -5.0), pt(anchor, -10.0, -5.0)]),
                StagingLane::new("Jalur F", vec![pt(anchor, -55.0, 5.0), pt(anchor, -10.0, 5.0)]),
                StagingLane::new("Jalur G", vec![pt(anchor, -55.0, 15.0), pt(anchor, -10.0, 15.0)]),
            ],
            stage_456_lanes: vec![
                StagingPairedLane {
                    id: Uuid::new_v4(),
                    name: "Jalur A".into(),
                    stage_45_geom: vec![pt(anchor, 15.0, -10.0), pt(anchor, 65.0, -10.0)],
                    stage_56_geom: vec![pt(anchor, 65.0, -10.0), pt(anchor, 95.0, 0.0)],
                    enabled: true,
                },
                StagingPairedLane {
                    id: Uuid::new_v4(),
                    name: "Jalur B".into(),
                    stage_45_geom: vec![pt(anchor, 15.0, 0.0), pt(anchor, 65.0, 0.0)],
                    stage_56_geom: vec![pt(anchor, 65.0, 0.0), pt(anchor, 95.0, 0.0)],
                    enabled: true,
                },
                StagingPairedLane {
                    id: Uuid::new_v4(),
                    name: "Jalur C".into(),
                    stage_45_geom: vec![pt(anchor, 15.0, 10.0), pt(anchor, 65.0, 10.0)],
                    stage_56_geom: vec![pt(anchor, 65.0, 10.0), pt(anchor, 95.0, 0.0)],
                    enabled: true,
                },
            ],
            stage_67_lanes: vec![StagingLane::new(
                "Jalur 6-7",
                vec![pt(anchor, 96.0, 0.0), pt(anchor, 160.0, 0.0)],
            )],
            vehicle_pool: sample_pool(),
            exit_pause_sec: 4.0,
            exit_batch_count: 10,
            exit_vehicle_dwell_sec: 0.0,
            stage23_batch_size: 2,
            stage56_batch_size: 2,
            round_robin_switch_pause_sec: 0.3,
            cruise_speed_mps: 9.0,
            crossing_speed_mps: 7.5,
            min_safe_gap_m: 2.0,
            spawn_interval_sec: 1.0,
            prefill_initial: true,
            seed: 424242,
            ..Default::default()
        }
    }

    #[test]
    fn point7_pauses_then_drains_batch_then_pauses_again() {
        let anchor = GeoAnchor::new(114.435, -8.165);
        let cfg = sample_port_config(anchor);
        assert!(cfg.has_playable_setup());

        let mut eng = TrafficStagingSimEngine::new(&cfg, anchor);
        // Right after t = 0 with prefill, Point 7 must be Holding!
        let st0 = eng.live_status();
        assert!(!st0.exit_is_draining);
        assert_eq!(st0.total_exited, 0);
        assert_eq!(st0.count_34_crossing, 0, "Zone 3-4 starts completely clear");

        // At t = 2.0s (still inside 4.0s pause), still holding with 0 exited
        eng.advance_to(2.0);
        let st2 = eng.live_status();
        assert!(!st2.exit_is_draining);
        assert_eq!(st2.total_exited, 0);

        // At t = 5.0s (past 4.0s pause), gate should be Draining!
        eng.advance_to(5.0);
        let st5 = eng.live_status();
        assert!(st5.exit_is_draining);

        // Advance until first batch of 10 exits completes and cycles back to Holding
        let mut saw_return_to_holding = false;
        for sec in 6..=60 {
            eng.advance_to(sec as f64);
            let st = eng.live_status();
            if st.total_exited >= 10 && !st.exit_is_draining {
                saw_return_to_holding = true;
                break;
            }
        }
        assert!(
            saw_return_to_holding,
            "Expected gate to pause again after exiting batch of 10 (total_exited={})",
            eng.live_status().total_exited
        );

        // Advance further to verify second wave also exits (> 10 total exited)
        eng.advance_to(110.0);
        assert!(
            eng.live_status().total_exited > 10,
            "Expected second wave to drain vehicles as well"
        );
    }

    #[test]
    fn stateful_round_robin_resumes_from_interrupted_lane_b() {
        let mut rr = RoundRobinGate::new();
        // Lanes A(0), B(1), C(2), batch_size = 2
        // A sends 2 -> advances to B(1), dispatched = 0
        rr.record_dispatch(2, 3, 0.3);
        assert_eq!((rr.current_lane, rr.dispatched_in_turn), (0, 1));
        rr.record_dispatch(2, 3, 0.3);
        assert_eq!((rr.current_lane, rr.dispatched_in_turn), (1, 0));

        // B sends 1 -> downstream fills up & freezes gate!
        rr.record_dispatch(2, 3, 0.3);
        assert_eq!((rr.current_lane, rr.dispatched_in_turn), (1, 1));

        // Downstream opens again -> MUST continue from B (lane 1), sending its 2nd vehicle before C!
        assert_eq!(rr.current_lane, 1);
        rr.record_dispatch(2, 3, 0.3);
        assert_eq!((rr.current_lane, rr.dispatched_in_turn), (2, 0));
    }

    #[test]
    fn operator_and_layar_besar_are_bit_identical() {
        let anchor = GeoAnchor::new(114.435, -8.165);
        let cfg = sample_port_config(anchor);
        let mut op = TrafficStagingSimEngine::new(&cfg, anchor);
        let mut big = TrafficStagingSimEngine::new(&cfg, anchor);

        op.advance_to(25.7);
        big.advance_to(25.7);

        let p1 = op.active_poses();
        let p2 = big.active_poses();
        assert_eq!(p1.len(), p2.len());
        assert!(!p1.is_empty());
        for (a, b) in p1.iter().zip(p2.iter()) {
            assert_eq!(a.vehicle_id, b.vehicle_id);
            assert_eq!(a.x.to_bits(), b.x.to_bits());
            assert_eq!(a.z.to_bits(), b.z.to_bits());
            assert_eq!(a.rot_y_deg.to_bits(), b.rot_y_deg.to_bits());
        }
    }

    #[test]
    fn lane_ref_roundtrip_encoding() {
        for r in [
            StagingLaneRef::Stage12(0),
            StagingLaneRef::Stage12(7),
            StagingLaneRef::Stage23(3),
            StagingLaneRef::Stage45(2),
            StagingLaneRef::Stage56(5),
            StagingLaneRef::Stage67(1),
        ] {
            assert_eq!(StagingLaneRef::decode(r.encode()), r);
        }
    }
}
