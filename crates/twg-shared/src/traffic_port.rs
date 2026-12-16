//! Integrated Port Traffic Simulation (`traffic_port` — "Pelabuhan Terpadu").
//!
//! Unifies all three tactical traffic simulations into a single deterministic 30 Hz
//! end-to-end pipeline with real physical backpressure across 4 modular zones:
//!
//! - **Zona 1 — Antrean Luar / Buffer (Opsional, 3-Tier Status Operasi)**:
//!   - `Hijau` (Normal): Vehicles flow directly on main highway (`1–2 -> 2–3 -> Gate`) bypassing Kargo.
//!   - `Kuning` (Padat Jalan Besar): Vehicles queue on main highway (`1–2 -> 2–3 -> Gate`) WITHOUT
//!     entering Kargo/buffer pockets (`4–5` & `5–6`).
//!   - `Merah` (Buka-Tutup Kargo): Full cascading staging (`1–2 -> 2–3 -> auto 3–4 -> 4–5 -> 5–6 -> 6–7 -> Gate`)
//!     with stateful round-robin batch release.
//! - **Zona 2 — Plaza Gate Tiket / Ferizy**:
//!   - Multi-booth lanes with procedural 3D boom barriers (`GateBarrierVisualPose`), Red/Yellow/Green lamps,
//!     per-booth open/close, per-booth vehicle filter, `Lancar <-> Macet`, and `Free Flow`.
//!   - Real backpressure: if all compatible berths' waiting pockets are full, vehicles hold at the gate.
//! - **Zona 3 — Multi-Dermaga Dinamis (`PortBerthConfig`, e.g. 4 Dermaga MB + 3 Dermaga LCM)**:
//!   - Unlimited dynamic berths categorized as `MB / Ponton` or `LCM` (plus 1-click Gilimanuk 4+3 preset).
//!   - Optional manual connector polyline per berth (from Gate exit to Berth waiting pocket); falls back
//!     to an automatic smooth Bezier connector if left empty.
//!   - Per-berth vehicle filter (e.g., heavy trucks -> LCM, cars/buses/motorbikes -> MB) with optional overflow.
//!   - Independent 3D ship pool, arrival/departure sea routes, `Langsung Muat` vs `Bongkar -> Muat`,
//!     live `Buka/Tutup Dermaga`, and global `Tunda Pelayaran (Cuaca Buruk)`.
//! - **Zona 4 — Koridor Keluar Bongkar Bersama (Opsional)**:
//!   - Unloaded vehicles from all berths exit along their Purple `unload_lanes` and optionally merge into
//!     shared port exit corridors (`unload_exit_lanes`).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::geo::GeoAnchor;
use crate::models::Anim;
use crate::traffic_anim::{
    OvertakeSide, TrafficBehaviorState, TrafficLightColor, TrafficVehicleEntry, TrafficVehiclePose,
};
use crate::traffic_boarding::{
    BoardingLane, BoardingVesselEntry, VesselActivityMode, VesselManeuverStage, VesselOrderMode,
    compute_vessel_maneuver_yaw_deg,
};
use crate::traffic_gate::{
    GateBarrierStyle, GateBarrierVisualPose, GateBoothLane, GateBoothLiveInfo,
    GateTrafficCondition,
};
use crate::traffic_staging::{StagingLane, StagingPairedLane};

pub const TRAFFIC_PORT_ANIM_TYPE: &str = "traffic_port";

const FIXED_DT: f64 = 1.0 / 30.0;

/// High-bit tag so 3D ships across all berths in `traffic_port` never collide with
/// vehicle IDs or `traffic_boarding` ship IDs inside `TrafficVisualPool`.
pub const PORT_VESSEL_ID_BASE: u64 = 0x5000_0000_0000_0000;

// ---------------------------------------------------------------------------
// Enums & Live Deterministic Operator Actions
// ---------------------------------------------------------------------------

/// 3-Tier Port Operational Alert Status (modelled on Gilimanuk / ASDP Ketupat SOP).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortAlertStatus {
    /// Normal smooth flow: direct main road (`1-2 -> 2-3 -> Gate`), bypasses Kargo (`4-5`/`5-6`).
    #[default]
    Hijau,
    /// Congested main road: queues on highway (`1-2 -> 2-3 -> Gate`), does NOT enter Kargo (`4-5`/`5-6`).
    Kuning,
    /// Severe congestion: full buka-tutup cascading staging (`1-2 -> 2-3 -> 4-5 -> 5-6 -> 6-7 -> Gate`).
    Merah,
}

impl PortAlertStatus {
    pub const ALL: &'static [Self] = &[Self::Hijau, Self::Kuning, Self::Merah];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hijau => "Hijau (Normal)",
            Self::Kuning => "Kuning (Jalan Besar)",
            Self::Merah => "Merah (Buka-Tutup Kargo)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Hijau => "HIJAU",
            Self::Kuning => "KUNING",
            Self::Merah => "MERAH",
        }
    }
}

/// Berth dock type (supports Gilimanuk's 4 MB + 3 LCM and any other ferry port).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortBerthCategory {
    #[default]
    MbPonton,
    Lcm,
}

impl PortBerthCategory {
    pub const ALL: &'static [Self] = &[Self::MbPonton, Self::Lcm];

    pub fn label(self) -> &'static str {
        match self {
            Self::MbPonton => "Dermaga MB / Ponton",
            Self::Lcm => "Dermaga LCM",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::MbPonton => "MB",
            Self::Lcm => "LCM",
        }
    }
}

/// Deterministic live operator commands for `traffic_port`, synced via WS to Layar Besar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum PortLiveAction {
    /// Switch 3-tier port alert status (`Hijau` / `Kuning` / `Merah`) live.
    SetAlertStatus { status: PortAlertStatus },
    /// Override Gate Plaza traffic condition (`Smooth` / `Congested`).
    SetGateCondition { condition: GateTrafficCondition },
    /// Toggle emergency Free Flow across all open ticket booths.
    SetGateFreeFlow { active: bool },
    /// Open or close a specific ticket booth by index in `cfg.booth_lanes`.
    SetBoothOpen { booth_idx: usize, is_open: bool },
    /// Pause or resume spawning new land vehicles (existing queues drain; ships keep cycling & unloading).
    SetSpawnPaused { paused: bool },
    /// Pause or resume incoming ship dockings across all berths (bad weather / pelayaran ditunda).
    SetWeatherHold { active: bool },
    /// Open or close a specific berth live (reroutes incoming port traffic to remaining open berths).
    SetBerthOpen { berth_idx: usize, is_open: bool },
    /// Immediately finish unloading the docked ship at `berth_idx` so boarding can start.
    FinishBerthUnloadEarly { berth_idx: usize },
    /// Immediately stop boarding at `berth_idx` so Green+Red drain and the ship departs early.
    ForceDepartBerthVessel { berth_idx: usize },
}

// ---------------------------------------------------------------------------
// Route-Edit Lane Reference Encoding
// ---------------------------------------------------------------------------

const TAG_SHIFT: usize = 24;
const BERTH_SHIFT: usize = 12;
const LANE_MASK: usize = 0x0FFF;
const BERTH_MASK: usize = 0x0FFF;

const TAG_STAGE12: usize = 0;
const TAG_STAGE23: usize = 1;
const TAG_STAGE45: usize = 2;
const TAG_STAGE56: usize = 3;
const TAG_STAGE67: usize = 4;
const TAG_GATE_BOOTH: usize = 5;
const TAG_UNLOAD_EXIT: usize = 6;
const TAG_UNLOAD_CONNECTOR: usize = 7;
const TAG_BERTH_CONNECTOR: usize = 8;
const TAG_BERTH_WAITING: usize = 9;
const TAG_BERTH_ENTRY: usize = 10;
const TAG_BERTH_UNLOAD: usize = 11;
const TAG_BERTH_ARRIVAL: usize = 12;
const TAG_BERTH_DEPARTURE: usize = 13;

/// Identifies any editable polyline inside `TrafficPortConfig` for RouteEditState & gizmos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PortLaneRef {
    Stage12(usize),
    Stage23(usize),
    Stage45(usize),
    Stage56(usize),
    Stage67(usize),
    GateBooth(usize),
    UnloadConnector(usize),
    UnloadExit(usize),
    BerthConnector(usize),
    BerthWaiting(usize, usize),
    BerthEntry(usize, usize),
    BerthUnload(usize, usize),
    BerthVesselArrival(usize),
    BerthVesselDeparture(usize),
}

impl PortLaneRef {
    pub fn encode(self) -> usize {
        match self {
            Self::Stage12(i) => (TAG_STAGE12 << TAG_SHIFT) | (i & LANE_MASK),
            Self::Stage23(i) => (TAG_STAGE23 << TAG_SHIFT) | (i & LANE_MASK),
            Self::Stage45(i) => (TAG_STAGE45 << TAG_SHIFT) | (i & LANE_MASK),
            Self::Stage56(i) => (TAG_STAGE56 << TAG_SHIFT) | (i & LANE_MASK),
            Self::Stage67(i) => (TAG_STAGE67 << TAG_SHIFT) | (i & LANE_MASK),
            Self::GateBooth(i) => (TAG_GATE_BOOTH << TAG_SHIFT) | (i & LANE_MASK),
            Self::UnloadConnector(i) => (TAG_UNLOAD_CONNECTOR << TAG_SHIFT) | (i & LANE_MASK),
            Self::UnloadExit(i) => (TAG_UNLOAD_EXIT << TAG_SHIFT) | (i & LANE_MASK),
            Self::BerthConnector(b) => (TAG_BERTH_CONNECTOR << TAG_SHIFT) | ((b & BERTH_MASK) << BERTH_SHIFT),
            Self::BerthWaiting(b, l) => (TAG_BERTH_WAITING << TAG_SHIFT) | ((b & BERTH_MASK) << BERTH_SHIFT) | (l & LANE_MASK),
            Self::BerthEntry(b, l) => (TAG_BERTH_ENTRY << TAG_SHIFT) | ((b & BERTH_MASK) << BERTH_SHIFT) | (l & LANE_MASK),
            Self::BerthUnload(b, l) => (TAG_BERTH_UNLOAD << TAG_SHIFT) | ((b & BERTH_MASK) << BERTH_SHIFT) | (l & LANE_MASK),
            Self::BerthVesselArrival(b) => (TAG_BERTH_ARRIVAL << TAG_SHIFT) | ((b & BERTH_MASK) << BERTH_SHIFT),
            Self::BerthVesselDeparture(b) => (TAG_BERTH_DEPARTURE << TAG_SHIFT) | ((b & BERTH_MASK) << BERTH_SHIFT),
        }
    }

    pub fn decode(encoded: usize) -> Self {
        let tag = encoded >> TAG_SHIFT;
        let berth = (encoded >> BERTH_SHIFT) & BERTH_MASK;
        let lane = encoded & LANE_MASK;
        match tag {
            TAG_STAGE12 => Self::Stage12(lane),
            TAG_STAGE23 => Self::Stage23(lane),
            TAG_STAGE45 => Self::Stage45(lane),
            TAG_STAGE56 => Self::Stage56(lane),
            TAG_STAGE67 => Self::Stage67(lane),
            TAG_GATE_BOOTH => Self::GateBooth(lane),
            TAG_UNLOAD_CONNECTOR => Self::UnloadConnector(lane),
            TAG_UNLOAD_EXIT => Self::UnloadExit(lane),
            TAG_BERTH_CONNECTOR => Self::BerthConnector(berth),
            TAG_BERTH_WAITING => Self::BerthWaiting(berth, lane),
            TAG_BERTH_ENTRY => Self::BerthEntry(berth, lane),
            TAG_BERTH_UNLOAD => Self::BerthUnload(berth, lane),
            TAG_BERTH_ARRIVAL => Self::BerthVesselArrival(berth),
            TAG_BERTH_DEPARTURE => Self::BerthVesselDeparture(berth),
            _ => Self::GateBooth(lane),
        }
    }
}

// ---------------------------------------------------------------------------
// Serializable Config Types
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}
fn default_stage23_batch() -> u32 {
    3
}
fn default_stage56_batch() -> u32 {
    3
}
fn default_hijau_spawn_interval() -> f64 {
    2.2
}
fn default_kuning_spawn_interval() -> f64 {
    1.1
}
fn default_merah_spawn_interval() -> f64 {
    0.75
}
fn default_smooth_service_min() -> f64 {
    2.5
}
fn default_smooth_service_max() -> f64 {
    4.5
}
fn default_congested_service_min() -> f64 {
    5.5
}
fn default_congested_service_max() -> f64 {
    10.0
}
fn default_barrier_scale() -> f64 {
    1.0
}
fn default_barrier_width_m() -> f64 {
    3.6
}
fn default_barrier_anim_sec() -> f64 {
    0.65
}
fn default_approach_speed_mps() -> f64 {
    10.0
}
fn default_gate_pass_speed_mps() -> f64 {
    7.5
}
fn default_boarding_speed_mps() -> f64 {
    6.5
}
fn default_exit_speed_min_mps() -> f64 {
    7.5
}
fn default_exit_speed_max_mps() -> f64 {
    15.5
}
fn default_exit_overtake_offset_m() -> f64 {
    3.2
}
fn default_min_safe_gap_m() -> f64 {
    2.0
}
fn default_rr_batch() -> u32 {
    2
}
fn default_vessel_speed() -> f64 {
    6.0
}
fn default_vessel_ramp_delay() -> f64 {
    2.5
}
fn default_vessel_next_delay() -> f64 {
    2.5
}
fn default_seed() -> u64 {
    2026_12_06
}

/// Configuration for one independent berth (e.g., `Dermaga MB 1..4` or `Dermaga LCM 1..3`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PortBerthConfig {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub category: PortBerthCategory,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub initially_open: bool,
    /// Optional vehicle model paths allowed at this berth (empty = accept all vehicles).
    #[serde(default)]
    pub allowed_model_paths: Vec<String>,
    /// If true, non-matching vehicles may spill over into this berth when their preferred berths are full/closed.
    #[serde(default)]
    pub allow_overflow: bool,
    /// Optional manual connector polyline from Gate Plaza exit to this berth's waiting area.
    /// If empty (< 2 points), an automatic smooth Bezier connector is generated.
    #[serde(default)]
    pub connector_geom: Vec<[f64; 3]>,
    /// Blue — Parallel waiting / holding lanes for this berth.
    #[serde(default)]
    pub waiting_lanes: Vec<BoardingLane>,
    /// Red — Final ramp / entry lanes sharing 1 total ship capacity.
    #[serde(default)]
    pub entry_lanes: Vec<BoardingLane>,
    /// Purple — Ship unloading lanes leaving the docked vessel ramp.
    #[serde(default)]
    pub unload_lanes: Vec<BoardingLane>,
    /// Cyan — Ship arrival sea path (end point = berth dock).
    #[serde(default)]
    pub vessel_arrival_geom: Vec<[f64; 3]>,
    /// Gold — Ship departure sea path (start point = berth dock).
    #[serde(default)]
    pub vessel_departure_geom: Vec<[f64; 3]>,
    /// 3D Vessel pool dedicated to this berth (e.g., Ro-Ro Ferries for MB, LCT/LCM for LCM).
    #[serde(default)]
    pub vessel_pool: Vec<BoardingVesselEntry>,
    #[serde(default)]
    pub vessel_order: VesselOrderMode,
    #[serde(default = "default_vessel_speed")]
    pub vessel_speed_mps: f64,
    #[serde(default = "default_vessel_ramp_delay")]
    pub vessel_ramp_delay_sec: f64,
    #[serde(default = "default_vessel_next_delay")]
    pub vessel_next_delay_sec: f64,
    #[serde(default = "default_rr_batch")]
    pub waiting_rr_batch_size: u32,
}

impl PortBerthConfig {
    pub fn new(name: impl Into<String>, category: PortBerthCategory) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            category,
            enabled: true,
            initially_open: true,
            allowed_model_paths: Vec::new(),
            allow_overflow: false,
            connector_geom: Vec::new(),
            waiting_lanes: Vec::new(),
            entry_lanes: Vec::new(),
            unload_lanes: Vec::new(),
            vessel_arrival_geom: Vec::new(),
            vessel_departure_geom: Vec::new(),
            vessel_pool: Vec::new(),
            vessel_order: VesselOrderMode::RoundRobin,
            vessel_speed_mps: default_vessel_speed(),
            vessel_ramp_delay_sec: default_vessel_ramp_delay(),
            vessel_next_delay_sec: default_vessel_next_delay(),
            waiting_rr_batch_size: default_rr_batch(),
        }
    }

    pub fn is_playable(&self) -> bool {
        self.enabled
            && self.waiting_lanes.iter().any(|l| l.enabled && l.is_valid())
            && self.entry_lanes.iter().any(|l| l.enabled && l.is_valid())
    }

    pub fn has_vessel_routes(&self) -> bool {
        self.vessel_arrival_geom.len() >= 2 && self.vessel_departure_geom.len() >= 2
    }

    pub fn sanitized(&self, idx: usize) -> Self {
        Self {
            id: if self.id.is_nil() {
                Uuid::new_v4()
            } else {
                self.id
            },
            name: if self.name.trim().is_empty() {
                format!("Dermaga {} {}", self.category.short_label(), idx + 1)
            } else {
                self.name.clone()
            },
            category: self.category,
            enabled: self.enabled,
            initially_open: self.initially_open,
            allowed_model_paths: self
                .allowed_model_paths
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            allow_overflow: self.allow_overflow,
            connector_geom: self.connector_geom.clone(),
            waiting_lanes: self
                .waiting_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Tunggu {}", i + 1)))
                .collect(),
            entry_lanes: self
                .entry_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Masuk Ramp {}", i + 1)))
                .collect(),
            unload_lanes: self
                .unload_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Bongkar {}", i + 1)))
                .collect(),
            vessel_arrival_geom: self.vessel_arrival_geom.clone(),
            vessel_departure_geom: self.vessel_departure_geom.clone(),
            vessel_pool: self
                .vessel_pool
                .iter()
                .enumerate()
                .map(|(i, v)| v.sanitized(i))
                .filter(|v| !v.model_path.is_empty())
                .collect(),
            vessel_order: self.vessel_order,
            vessel_speed_mps: if self.vessel_speed_mps.is_finite() {
                self.vessel_speed_mps.clamp(0.5, 40.0)
            } else {
                default_vessel_speed()
            },
            vessel_ramp_delay_sec: if self.vessel_ramp_delay_sec.is_finite() {
                self.vessel_ramp_delay_sec.clamp(0.2, 30.0)
            } else {
                default_vessel_ramp_delay()
            },
            vessel_next_delay_sec: if self.vessel_next_delay_sec.is_finite() {
                self.vessel_next_delay_sec.clamp(0.2, 60.0)
            } else {
                default_vessel_next_delay()
            },
            waiting_rr_batch_size: self.waiting_rr_batch_size.clamp(1, 20),
        }
    }
}

/// Complete configuration for `Pelabuhan Terpadu` (`traffic_port`),
/// persisted inside `anim.data["traffic_port"]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficPortConfig {
    /// Initial 3-tier operational alert status (`Hijau` / `Kuning` / `Merah`).
    #[serde(default)]
    pub initial_alert_status: PortAlertStatus,
    /// Initial Gate Plaza traffic condition (`Smooth` / `Congested`).
    #[serde(default)]
    pub initial_gate_condition: GateTrafficCondition,

    // --- Zona 1: Antrean Luar / Buffer (Opsional) ---
    #[serde(default)]
    pub stage_12_lanes: Vec<StagingLane>,
    #[serde(default)]
    pub stage_23_lanes: Vec<StagingLane>,
    #[serde(default)]
    pub stage_456_lanes: Vec<StagingPairedLane>,
    #[serde(default)]
    pub stage_67_lanes: Vec<StagingLane>,
    #[serde(default = "default_stage23_batch")]
    pub stage23_batch_size: u32,
    #[serde(default = "default_stage56_batch")]
    pub stage56_batch_size: u32,

    // --- Zona 2: Plaza Gate Tiket / Ferizy ---
    #[serde(default)]
    pub booth_lanes: Vec<GateBoothLane>,
    #[serde(default = "default_smooth_service_min")]
    pub smooth_service_min_sec: f64,
    #[serde(default = "default_smooth_service_max")]
    pub smooth_service_max_sec: f64,
    #[serde(default = "default_congested_service_min")]
    pub congested_service_min_sec: f64,
    #[serde(default = "default_congested_service_max")]
    pub congested_service_max_sec: f64,
    #[serde(default = "default_true")]
    pub show_3d_barriers: bool,
    #[serde(default)]
    pub barrier_style: GateBarrierStyle,
    #[serde(default = "default_barrier_scale")]
    pub barrier_scale: f64,
    #[serde(default = "default_barrier_width_m")]
    pub barrier_width_m: f64,
    #[serde(default = "default_barrier_anim_sec")]
    pub barrier_anim_sec: f64,

    // --- Zona 3: Multi-Dermaga (MB / Ponton & LCM) ---
    #[serde(default)]
    pub berths: Vec<PortBerthConfig>,
    /// Shared fallback 3D vessel pool used by any berth whose own `vessel_pool` is empty.
    #[serde(default)]
    pub default_vessel_pool: Vec<BoardingVesselEntry>,

    // --- Zona 4: Penghubung Bongkar (Kolektor) & Keluar Bongkar Bersama (Opsional) ---
    /// Optional collector/connector lanes connecting berth `unload_lanes` endpoints to each other
    /// (T-junctions / branches) and into `unload_exit_lanes` so unloading vehicles queue & merge cleanly.
    #[serde(default)]
    pub unload_connector_lanes: Vec<BoardingLane>,
    #[serde(default)]
    pub unload_exit_lanes: Vec<BoardingLane>,
    /// Enable randomized cruising speeds & smooth lateral overtaking once vehicles enter `unload_exit_lanes`.
    #[serde(default = "default_true")]
    pub exit_random_speed_overtake: bool,
    #[serde(default = "default_exit_speed_min_mps")]
    pub exit_speed_min_mps: f64,
    #[serde(default = "default_exit_speed_max_mps")]
    pub exit_speed_max_mps: f64,
    #[serde(default = "default_exit_overtake_offset_m")]
    pub exit_overtake_offset_m: f64,
    #[serde(default)]
    pub exit_overtake_side: OvertakeSide,

    // --- Vehicle Pool & Global Flow Parameters ---
    #[serde(default)]
    pub vehicle_pool: Vec<TrafficVehicleEntry>,
    #[serde(default = "default_hijau_spawn_interval")]
    pub hijau_spawn_interval_sec: f64,
    #[serde(default = "default_kuning_spawn_interval")]
    pub kuning_spawn_interval_sec: f64,
    #[serde(default = "default_merah_spawn_interval")]
    pub merah_spawn_interval_sec: f64,
    #[serde(default = "default_approach_speed_mps")]
    pub approach_speed_mps: f64,
    #[serde(default = "default_gate_pass_speed_mps")]
    pub gate_pass_speed_mps: f64,
    #[serde(default = "default_boarding_speed_mps")]
    pub boarding_speed_mps: f64,
    #[serde(default = "default_min_safe_gap_m")]
    pub min_safe_gap_m: f64,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

impl Default for TrafficPortConfig {
    fn default() -> Self {
        Self {
            initial_alert_status: PortAlertStatus::Hijau,
            initial_gate_condition: GateTrafficCondition::Smooth,
            stage_12_lanes: Vec::new(),
            stage_23_lanes: Vec::new(),
            stage_456_lanes: Vec::new(),
            stage_67_lanes: Vec::new(),
            stage23_batch_size: default_stage23_batch(),
            stage56_batch_size: default_stage56_batch(),
            booth_lanes: Vec::new(),
            smooth_service_min_sec: default_smooth_service_min(),
            smooth_service_max_sec: default_smooth_service_max(),
            congested_service_min_sec: default_congested_service_min(),
            congested_service_max_sec: default_congested_service_max(),
            show_3d_barriers: true,
            barrier_style: GateBarrierStyle::NoRoof,
            barrier_scale: default_barrier_scale(),
            barrier_width_m: default_barrier_width_m(),
            barrier_anim_sec: default_barrier_anim_sec(),
            berths: Vec::new(),
            default_vessel_pool: Vec::new(),
            unload_connector_lanes: Vec::new(),
            unload_exit_lanes: Vec::new(),
            exit_random_speed_overtake: true,
            exit_speed_min_mps: default_exit_speed_min_mps(),
            exit_speed_max_mps: default_exit_speed_max_mps(),
            exit_overtake_offset_m: default_exit_overtake_offset_m(),
            exit_overtake_side: OvertakeSide::Right,
            vehicle_pool: Vec::new(),
            hijau_spawn_interval_sec: default_hijau_spawn_interval(),
            kuning_spawn_interval_sec: default_kuning_spawn_interval(),
            merah_spawn_interval_sec: default_merah_spawn_interval(),
            approach_speed_mps: default_approach_speed_mps(),
            gate_pass_speed_mps: default_gate_pass_speed_mps(),
            boarding_speed_mps: default_boarding_speed_mps(),
            min_safe_gap_m: default_min_safe_gap_m(),
            seed: default_seed(),
        }
    }
}

impl TrafficPortConfig {
    /// Populates the berth list with the Pelabuhan Gilimanuk standard layout:
    /// 4 Dermaga MB/Ponton (`MB 1..4`) + 3 Dermaga LCM (`LCM 1..3`).
    pub fn apply_gilimanuk_preset(&mut self) {
        self.berths.clear();
        for i in 1..=4 {
            let mut b = PortBerthConfig::new(format!("Dermaga MB {i}"), PortBerthCategory::MbPonton);
            b.waiting_rr_batch_size = 2;
            self.berths.push(b);
        }
        for i in 1..=3 {
            let mut b = PortBerthConfig::new(format!("Dermaga LCM {i}"), PortBerthCategory::Lcm);
            b.waiting_rr_batch_size = 2;
            b.allow_overflow = true;
            self.berths.push(b);
        }
    }

    pub fn sanitized(&self) -> Self {
        let s_min = if self.smooth_service_min_sec.is_finite() {
            self.smooth_service_min_sec.clamp(0.2, 60.0)
        } else {
            default_smooth_service_min()
        };
        let s_max = if self.smooth_service_max_sec.is_finite() {
            self.smooth_service_max_sec.clamp(s_min, 120.0)
        } else {
            default_smooth_service_max().max(s_min)
        };
        let c_min = if self.congested_service_min_sec.is_finite() {
            self.congested_service_min_sec.clamp(0.2, 90.0)
        } else {
            default_congested_service_min()
        };
        let c_max = if self.congested_service_max_sec.is_finite() {
            self.congested_service_max_sec.clamp(c_min, 180.0)
        } else {
            default_congested_service_max().max(c_min)
        };

        Self {
            initial_alert_status: self.initial_alert_status,
            initial_gate_condition: self.initial_gate_condition,
            stage_12_lanes: self
                .stage_12_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Jalan Utama 1-2 ({})", i + 1)))
                .collect(),
            stage_23_lanes: self
                .stage_23_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Antrean Jalan 2-3 ({})", i + 1)))
                .collect(),
            stage_456_lanes: self
                .stage_456_lanes
                .iter()
                .enumerate()
                .map(|(i, c)| c.sanitized(i))
                .collect(),
            stage_67_lanes: self
                .stage_67_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Keluar Kargo 6-7 ({})", i + 1)))
                .collect(),
            stage23_batch_size: self.stage23_batch_size.clamp(1, 30),
            stage56_batch_size: self.stage56_batch_size.clamp(1, 30),
            booth_lanes: self
                .booth_lanes
                .iter()
                .enumerate()
                .map(|(i, b)| b.sanitized(i))
                .collect(),
            smooth_service_min_sec: s_min,
            smooth_service_max_sec: s_max,
            congested_service_min_sec: c_min,
            congested_service_max_sec: c_max,
            show_3d_barriers: self.show_3d_barriers,
            barrier_style: self.barrier_style,
            barrier_scale: if self.barrier_scale.is_finite() {
                self.barrier_scale.clamp(0.05, 20.0)
            } else {
                default_barrier_scale()
            },
            barrier_width_m: if self.barrier_width_m.is_finite() {
                self.barrier_width_m.clamp(0.5, 30.0)
            } else {
                default_barrier_width_m()
            },
            barrier_anim_sec: if self.barrier_anim_sec.is_finite() {
                self.barrier_anim_sec.clamp(0.15, 3.0)
            } else {
                default_barrier_anim_sec()
            },
            berths: self
                .berths
                .iter()
                .enumerate()
                .map(|(i, b)| b.sanitized(i))
                .collect(),
            default_vessel_pool: self
                .default_vessel_pool
                .iter()
                .enumerate()
                .map(|(i, v)| v.sanitized(i))
                .filter(|v| !v.model_path.is_empty())
                .collect(),
            unload_connector_lanes: self
                .unload_connector_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Penghubung Bongkar {}", i + 1)))
                .collect(),
            unload_exit_lanes: self
                .unload_exit_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Keluar Pelabuhan {}", i + 1)))
                .collect(),
            exit_random_speed_overtake: self.exit_random_speed_overtake,
            exit_speed_min_mps: if self.exit_speed_min_mps.is_finite() {
                self.exit_speed_min_mps.clamp(2.0, 40.0)
            } else {
                default_exit_speed_min_mps()
            },
            exit_speed_max_mps: {
                let emin = if self.exit_speed_min_mps.is_finite() {
                    self.exit_speed_min_mps.clamp(2.0, 40.0)
                } else {
                    default_exit_speed_min_mps()
                };
                if self.exit_speed_max_mps.is_finite() {
                    self.exit_speed_max_mps.clamp(emin, 50.0)
                } else {
                    default_exit_speed_max_mps().max(emin)
                }
            },
            exit_overtake_offset_m: if self.exit_overtake_offset_m.is_finite() {
                self.exit_overtake_offset_m.clamp(1.8, 8.0)
            } else {
                default_exit_overtake_offset_m()
            },
            exit_overtake_side: self.exit_overtake_side,
            vehicle_pool: self
                .vehicle_pool
                .iter()
                .map(TrafficVehicleEntry::sanitized)
                .filter(|v| !v.model_path.is_empty())
                .collect(),
            hijau_spawn_interval_sec: if self.hijau_spawn_interval_sec.is_finite() {
                self.hijau_spawn_interval_sec.clamp(0.25, 30.0)
            } else {
                default_hijau_spawn_interval()
            },
            kuning_spawn_interval_sec: if self.kuning_spawn_interval_sec.is_finite() {
                self.kuning_spawn_interval_sec.clamp(0.25, 30.0)
            } else {
                default_kuning_spawn_interval()
            },
            merah_spawn_interval_sec: if self.merah_spawn_interval_sec.is_finite() {
                self.merah_spawn_interval_sec.clamp(0.25, 30.0)
            } else {
                default_merah_spawn_interval()
            },
            approach_speed_mps: if self.approach_speed_mps.is_finite() {
                self.approach_speed_mps.clamp(1.5, 40.0)
            } else {
                default_approach_speed_mps()
            },
            gate_pass_speed_mps: if self.gate_pass_speed_mps.is_finite() {
                self.gate_pass_speed_mps.clamp(1.5, 35.0)
            } else {
                default_gate_pass_speed_mps()
            },
            boarding_speed_mps: if self.boarding_speed_mps.is_finite() {
                self.boarding_speed_mps.clamp(1.5, 30.0)
            } else {
                default_boarding_speed_mps()
            },
            min_safe_gap_m: if self.min_safe_gap_m.is_finite() {
                self.min_safe_gap_m.clamp(0.8, 25.0)
            } else {
                default_min_safe_gap_m()
            },
            seed: if self.seed == 0 {
                default_seed()
            } else {
                self.seed
            },
        }
    }

    pub fn has_playable_setup(&self) -> bool {
        let has_booth = self.booth_lanes.iter().any(|b| b.enabled && b.is_valid());
        let has_berth = self.berths.iter().any(PortBerthConfig::is_playable);
        has_booth && has_berth && !self.vehicle_pool.is_empty()
    }

    pub fn missing_parts_labels(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.booth_lanes.iter().any(|b| b.enabled && b.is_valid()) {
            out.push("Zona 2: Minimal 1 Jalur Gardu Gate Tiket".to_string());
        }
        if !self.berths.iter().any(PortBerthConfig::is_playable) {
            out.push("Zona 3: Minimal 1 Dermaga aktif (isi Jalur Tunggu Biru & Masuk Ramp Merah)".to_string());
        }
        if self.vehicle_pool.is_empty() {
            out.push("Pool Kendaraan Darat (minimal 1 model 3D)".to_string());
        }
        out
    }

    pub fn all_geoms(&self) -> Vec<&[[f64; 3]]> {
        let mut out = Vec::new();
        for l in &self.stage_12_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.stage_23_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for c in &self.stage_456_lanes {
            if c.stage_45_geom.len() >= 2 {
                out.push(c.stage_45_geom.as_slice());
            }
            if c.stage_56_geom.len() >= 2 {
                out.push(c.stage_56_geom.as_slice());
            }
        }
        for l in &self.stage_67_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for b in &self.booth_lanes {
            if b.geom.len() >= 2 {
                out.push(b.geom.as_slice());
            }
        }
        for berth in &self.berths {
            if berth.connector_geom.len() >= 2 {
                out.push(berth.connector_geom.as_slice());
            }
            for l in &berth.waiting_lanes {
                if l.geom.len() >= 2 {
                    out.push(l.geom.as_slice());
                }
            }
            for l in &berth.entry_lanes {
                if l.geom.len() >= 2 {
                    out.push(l.geom.as_slice());
                }
            }
            for l in &berth.unload_lanes {
                if l.geom.len() >= 2 {
                    out.push(l.geom.as_slice());
                }
            }
            if berth.vessel_arrival_geom.len() >= 2 {
                out.push(berth.vessel_arrival_geom.as_slice());
            }
            if berth.vessel_departure_geom.len() >= 2 {
                out.push(berth.vessel_departure_geom.as_slice());
            }
        }
        for l in &self.unload_connector_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.unload_exit_lanes {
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
        if let Ok(json) = serde_json::to_string(self) {
            json.hash(&mut h);
        }
        h.finish()
    }
}

pub fn is_traffic_port_anim(anim: &Anim) -> bool {
    anim.anim_type.eq_ignore_ascii_case(TRAFFIC_PORT_ANIM_TYPE)
}

pub fn parse_traffic_port_config(anim: &Anim) -> TrafficPortConfig {
    anim.data
        .get("traffic_port")
        .and_then(|v| serde_json::from_value::<TrafficPortConfig>(v.clone()).ok())
        .unwrap_or_default()
        .sanitized()
}

pub fn write_traffic_port_config(anim: &mut Anim, cfg: &TrafficPortConfig) {
    let clean = cfg.sanitized();
    anim.anim_type = TRAFFIC_PORT_ANIM_TYPE.to_string();
    if let Some(first) = clean.all_geoms().first() {
        anim.geom = first.to_vec();
    }
    let mut obj = anim.data.as_object().cloned().unwrap_or_default();
    if let Ok(val) = serde_json::to_value(&clean) {
        obj.insert("traffic_port".into(), val);
    }
    anim.data = serde_json::Value::Object(obj);
}

// ---------------------------------------------------------------------------
// Live Runtime Status (for Play Panel HUD)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct PortBerthLiveInfo {
    pub source_idx: usize,
    pub name: String,
    pub category: PortBerthCategory,
    pub is_open: bool,
    pub waiting_count: usize,
    pub boarding_in_transit: usize,
    pub vessel_name: String,
    pub vessel_phase: &'static str,
    pub is_unloading: bool,
    pub unloaded_count: u32,
    pub unload_target: u32,
    pub boarded_count: u32,
    pub vessel_capacity: u32,
    pub vessels_departed: u64,
}

#[derive(Debug, Clone, Default)]
pub struct TrafficPortLiveStatus {
    pub alert_status: PortAlertStatus,
    pub gate_condition: GateTrafficCondition,
    pub gate_free_flow: bool,
    pub spawn_paused: bool,
    pub weather_hold: bool,
    pub total_vehicles: usize,
    pub zone1_vehicles: usize,
    pub zone2_vehicles: usize,
    pub zone3_vehicles: usize,
    pub zone4_vehicles: usize,
    pub total_boarded: u64,
    pub total_unloaded: u64,
    pub total_vessels_departed: u64,
    pub booths: Vec<GateBoothLiveInfo>,
    pub berths: Vec<PortBerthLiveInfo>,
}

// ---------------------------------------------------------------------------
// Deterministic SplitMix64 PRNG & Local Polyline Math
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
        ((self.next_u64() >> 11) as f64) / ((1u64 << 53) as f64)
    }

    fn range_f64(&mut self, min_v: f64, max_v: f64) -> f64 {
        if max_v <= min_v {
            min_v
        } else {
            min_v + (max_v - min_v) * self.next_f64()
        }
    }
}

#[derive(Debug, Clone)]
struct LocalPolyline {
    pts: Vec<[f64; 3]>,
    cum_dist: Vec<f64>,
    total_len: f64,
}

impl LocalPolyline {
    fn from_geo(geom: &[[f64; 3]], anchor: GeoAnchor) -> Option<Self> {
        if geom.len() < 2 {
            return None;
        }
        let mut pts = Vec::with_capacity(geom.len());
        for p in geom {
            let l = anchor.lng_lat_alt_to_local(p[0], p[1], p[2]);
            let cur = [l[0] as f64, l[1] as f64, l[2] as f64];
            if let Some(prev) = pts.last() {
                let d = dist3(*prev, cur);
                if d < 0.05 {
                    continue;
                }
            }
            pts.push(cur);
        }
        Self::from_local_pts(pts)
    }

    fn from_local_pts(pts: Vec<[f64; 3]>) -> Option<Self> {
        if pts.len() < 2 {
            return None;
        }
        let mut cum = Vec::with_capacity(pts.len());
        cum.push(0.0);
        let mut acc = 0.0;
        for w in pts.windows(2) {
            acc += dist3(w[0], w[1]);
            cum.push(acc);
        }
        if acc < 0.5 {
            return None;
        }
        Some(Self {
            pts,
            cum_dist: cum,
            total_len: acc,
        })
    }

    fn sample(&self, s: f64) -> ([f64; 3], [f64; 3]) {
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
        let seg = (d1 - d0).max(1e-6);
        let t = ((clamped - d0) / seg).clamp(0.0, 1.0);
        let a = self.pts[idx];
        let b = self.pts[idx + 1];
        let pos = [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
        ];
        let dir = normalize3([b[0] - a[0], b[1] - a[1], b[2] - a[2]]);
        (pos, dir)
    }

    fn start_pos_dir(&self) -> ([f64; 3], [f64; 3]) {
        self.sample(0.0)
    }

    fn end_pos_dir(&self) -> ([f64; 3], [f64; 3]) {
        self.sample(self.total_len)
    }

    /// Projects point `p` onto this polyline (XZ plane + interpolated Y), returning
    /// `(arc_s, dist_xz_m, projected_pos, tangent_dir)`.
    fn project_point(&self, p: [f64; 3]) -> (f64, f64, [f64; 3], [f64; 3]) {
        let mut best_s = 0.0;
        let mut best_d2 = f64::INFINITY;
        for i in 0..(self.pts.len() - 1) {
            let a = self.pts[i];
            let b = self.pts[i + 1];
            let abx = b[0] - a[0];
            let abz = b[2] - a[2];
            let len2 = abx * abx + abz * abz;
            let t = if len2 < 1e-8 {
                0.0
            } else {
                (((p[0] - a[0]) * abx + (p[2] - a[2]) * abz) / len2).clamp(0.0, 1.0)
            };
            let px = a[0] + abx * t;
            let pz = a[2] + abz * t;
            let dx = p[0] - px;
            let dz = p[2] - pz;
            let d2 = dx * dx + dz * dz;
            if d2 < best_d2 {
                best_d2 = d2;
                let seg_len = self.cum_dist[i + 1] - self.cum_dist[i];
                best_s = self.cum_dist[i] + seg_len * t;
            }
        }
        let (pos, dir) = self.sample(best_s);
        (best_s, best_d2.sqrt(), pos, dir)
    }
}

fn dist3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let dz = b[2] - a[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if len < 1e-6 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}

fn build_bezier_bridge(
    p0: [f64; 3],
    t0: [f64; 3],
    p3: [f64; 3],
    t3: [f64; 3],
    steps: usize,
) -> Option<LocalPolyline> {
    let chord = dist3(p0, p3);
    if chord < 0.6 {
        return LocalPolyline::from_local_pts(vec![p0, p3]);
    }
    let handle = (chord * 0.36).clamp(1.5, 45.0);
    let p1 = [
        p0[0] + t0[0] * handle,
        p0[1] + (p3[1] - p0[1]) * 0.33,
        p0[2] + t0[2] * handle,
    ];
    let p2 = [
        p3[0] - t3[0] * handle,
        p0[1] + (p3[1] - p0[1]) * 0.67,
        p3[2] - t3[2] * handle,
    ];
    let n = steps.max(6);
    let mut pts = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let u = i as f64 / n as f64;
        let inv = 1.0 - u;
        let b0 = inv * inv * inv;
        let b1 = 3.0 * inv * inv * u;
        let b2 = 3.0 * inv * u * u;
        let b3 = u * u * u;
        pts.push([
            b0 * p0[0] + b1 * p1[0] + b2 * p2[0] + b3 * p3[0],
            b0 * p0[1] + b1 * p1[1] + b2 * p2[1] + b3 * p3[1],
            b0 * p0[2] + b1 * p1[2] + b2 * p2[2] + b3 * p3[2],
        ]);
    }
    LocalPolyline::from_local_pts(pts)
}

/// Builds a connector polyline from a booth exit to a berth waiting lane, optionally
/// routing through a user-drawn `manual_connector` polyline!
fn build_gate_to_berth_polyline(
    booth_poly: &LocalPolyline,
    manual_connector: Option<&LocalPolyline>,
    wait_poly: &LocalPolyline,
) -> Option<LocalPolyline> {
    let (p_start, t_start) = booth_poly.end_pos_dir();
    let (p_end, t_end) = wait_poly.start_pos_dir();
    if let Some(conn) = manual_connector {
        let mut pts = Vec::new();
        let (c0, ct0) = conn.start_pos_dir();
        if let Some(lead) = build_bezier_bridge(p_start, t_start, c0, ct0, 8) {
            pts.extend_from_slice(&lead.pts);
        }
        for p in &conn.pts {
            if pts.last().map(|last| dist3(*last, *p) > 0.1).unwrap_or(true) {
                pts.push(*p);
            }
        }
        let (c1, ct1) = conn.end_pos_dir();
        if let Some(tail) = build_bezier_bridge(c1, ct1, p_end, t_end, 8) {
            for p in &tail.pts {
                if pts.last().map(|last| dist3(*last, *p) > 0.1).unwrap_or(true) {
                    pts.push(*p);
                }
            }
        }
        LocalPolyline::from_local_pts(pts)
    } else {
        build_bezier_bridge(p_start, t_start, p_end, t_end, 14)
    }
}

// ---------------------------------------------------------------------------
// Internal Runtime State
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PortSegment {
    Stage12(usize),
    Bridge12To23(usize, usize),
    Stage23(usize),
    Bridge23To45(usize, usize),
    Stage45(usize),
    Stage56(usize),
    Bridge56To67(usize, usize),
    Stage67(usize),
    BridgeStageToBooth { from_kind: u8, from_idx: usize, booth_idx: usize },
    GateBooth(usize),
    BridgeGateToBerth { booth_idx: usize, berth_idx: usize, wait_idx: usize },
    BerthWaiting { berth_idx: usize, wait_idx: usize },
    BridgeBerthGreen { berth_idx: usize, wait_idx: usize, entry_idx: usize },
    BerthEntry { berth_idx: usize, entry_idx: usize },
    BerthUnload { berth_idx: usize, unload_idx: usize },
    BridgeUnloadToTarget { berth_idx: usize, unload_idx: usize },
    UnloadConnector(usize),
    BridgeConnectorToTarget(usize),
    SharedUnloadExit(usize),
}

#[derive(Debug, Clone)]
enum UnloadNextTarget {
    Connector {
        conn_idx: usize,
        merge_s: f64,
        bridge_poly: Option<LocalPolyline>,
    },
    Exit {
        exit_idx: usize,
        merge_s: f64,
        bridge_poly: Option<LocalPolyline>,
    },
    Despawn,
}

impl UnloadNextTarget {
    fn bridge_poly(&self) -> Option<&LocalPolyline> {
        match self {
            Self::Connector { bridge_poly, .. } | Self::Exit { bridge_poly, .. } => {
                bridge_poly.as_ref()
            }
            Self::Despawn => None,
        }
    }

    fn target_seg_and_s(&self) -> Option<(PortSegment, f64)> {
        match self {
            Self::Connector {
                conn_idx, merge_s, ..
            } => Some((PortSegment::UnloadConnector(*conn_idx), *merge_s)),
            Self::Exit {
                exit_idx, merge_s, ..
            } => Some((PortSegment::SharedUnloadExit(*exit_idx), *merge_s)),
            Self::Despawn => None,
        }
    }
}

#[derive(Debug, Clone)]
struct PortVehicle {
    id: u64,
    pool_idx: usize,
    length_m: f64,
    seg: PortSegment,
    s: f64,
    speed: f64,
    opacity: f32,
    // Gate service state
    gate_serviced: bool,
    gate_service_remaining: f64,
    // Assigned berth after gate
    target_berth: Option<usize>,
    target_wait_lane: Option<usize>,
    // Randomized cruising speed & lateral overtaking state on `SharedUnloadExit`
    exit_target_speed_mps: f64,
    lateral_offset_m: f64,
    lateral_target_m: f64,
    lateral_vel_mps: f64,
    overtaking_leader_id: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VesselPhase {
    Arriving,
    RampDelay,
    Unloading,
    Loading,
    Departing,
}

impl VesselPhase {
    fn label(self) -> &'static str {
        match self {
            Self::Arriving => "Mendekat",
            Self::RampDelay => "Buka Ramp",
            Self::Unloading => "Bongkar",
            Self::Loading => "Muat",
            Self::Departing => "Berangkat",
        }
    }
}

#[derive(Debug, Clone)]
struct ActiveShip {
    instance_id: u64,
    name: String,
    model_path: String,
    scale: f64,
    rot_y_offset_deg: f64,
    dock_rot_y_deg: f64,
    departure_rot_y_deg: f64,
    maneuver_distance_m: f64,
    y_offset_m: f64,
    capacity: u32,
    activity_mode: VesselActivityMode,
    unload_target: u32,
    phase: VesselPhase,
    s: f64,
    timer: f64,
    unloaded_spawned: u32,
    unloaded_cleared: u32,
    boarded_reserved: u32,
    boarded_completed: u32,
    unload_cooldown: f64,
    unload_rr_idx: usize,
}

#[derive(Debug, Clone)]
struct CompiledBooth {
    source_idx: usize,
    id: Uuid,
    name: String,
    poly: LocalPolyline,
    stop_s: f64,
    is_open: bool,
    service_override_sec: Option<f64>,
    allowed_model_paths: Vec<String>,
    open_fraction: f32,
    lamp_color: TrafficLightColor,
}

#[derive(Debug, Clone)]
struct CompiledBerth {
    source_idx: usize,
    name: String,
    category: PortBerthCategory,
    is_open: bool,
    allowed_model_paths: Vec<String>,
    allow_overflow: bool,
    connector_poly: Option<LocalPolyline>,
    waiting_polys: Vec<LocalPolyline>,
    entry_polys: Vec<LocalPolyline>,
    unload_polys: Vec<LocalPolyline>,
    arrival_poly: Option<LocalPolyline>,
    departure_poly: Option<LocalPolyline>,
    green_bridges: Vec<Vec<Option<LocalPolyline>>>,
    vessel_pool: Vec<BoardingVesselEntry>,
    vessel_order: VesselOrderMode,
    vessel_speed_mps: f64,
    vessel_ramp_delay_sec: f64,
    vessel_next_delay_sec: f64,
    waiting_rr_batch_size: u32,
    // Runtime state
    rr_lane_idx: usize,
    rr_batch_rem: u32,
    entry_rr_idx: usize,
    next_vessel_pool_idx: usize,
    next_ship_instance_id: u64,
    active_ship: Option<ActiveShip>,
    departing_ships: Vec<ActiveShip>,
    next_ship_timer: f64,
    vessels_departed: u64,
}

/// Deterministic 30 Hz integrated port simulation runtime.
#[derive(Debug, Clone)]
pub struct TrafficPortRuntime {
    cfg: TrafficPortConfig,
    rng: SplitMix64,
    sim_time: f64,
    next_vehicle_id: u64,

    // Compiled geometry
    stage12_polys: Vec<LocalPolyline>,
    stage23_polys: Vec<LocalPolyline>,
    stage45_polys: Vec<LocalPolyline>,
    stage56_polys: Vec<LocalPolyline>,
    stage67_polys: Vec<LocalPolyline>,
    booths: Vec<CompiledBooth>,
    berths: Vec<CompiledBerth>,
    unload_connector_polys: Vec<LocalPolyline>,
    unload_exit_polys: Vec<LocalPolyline>,

    // Bridges
    bridges_12_23: Vec<Vec<Option<LocalPolyline>>>,
    bridges_23_45: Vec<Vec<Option<LocalPolyline>>>,
    bridges_56_67: Vec<Vec<Option<LocalPolyline>>>,
    // from_kind: 0 = stage23, 1 = stage56, 2 = stage67
    bridges_23_booth: Vec<Vec<Option<LocalPolyline>>>,
    bridges_56_booth: Vec<Vec<Option<LocalPolyline>>>,
    bridges_67_booth: Vec<Vec<Option<LocalPolyline>>>,
    // [booth][berth][wait_lane]
    bridges_gate_berth: Vec<Vec<Vec<Option<LocalPolyline>>>>,
    // Directed unload routing graph: berth unload -> connector(s) -> shared exit
    berth_unload_targets: Vec<Vec<UnloadNextTarget>>,
    connector_targets: Vec<UnloadNextTarget>,

    // Live operator state
    alert_status: PortAlertStatus,
    gate_condition: GateTrafficCondition,
    gate_free_flow: bool,
    spawn_paused: bool,
    weather_hold: bool,

    // Runtime counters & RR state
    spawn_timer: f64,
    spawn_lane_rr: usize,
    stage23_rr_lane: usize,
    stage23_rr_rem: u32,
    stage56_rr_lane: usize,
    stage56_rr_rem: u32,
    unload_merge_rr: usize,
    vehicles: Vec<PortVehicle>,
    total_boarded: u64,
    total_unloaded: u64,
}

impl TrafficPortRuntime {
    pub fn new(raw_cfg: &TrafficPortConfig, anchor: GeoAnchor) -> Self {
        let cfg = raw_cfg.sanitized();
        let rng = SplitMix64::new(cfg.seed);

        let stage12_polys: Vec<LocalPolyline> = cfg
            .stage_12_lanes
            .iter()
            .filter(|l| l.enabled)
            .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
            .collect();
        let stage23_polys: Vec<LocalPolyline> = cfg
            .stage_23_lanes
            .iter()
            .filter(|l| l.enabled)
            .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
            .collect();
        let mut stage45_polys = Vec::new();
        let mut stage56_polys = Vec::new();
        for c in cfg.stage_456_lanes.iter().filter(|c| c.enabled) {
            if let (Some(p45), Some(p56)) = (
                LocalPolyline::from_geo(&c.stage_45_geom, anchor),
                LocalPolyline::from_geo(&c.stage_56_geom, anchor),
            ) {
                stage45_polys.push(p45);
                stage56_polys.push(p56);
            }
        }
        let stage67_polys: Vec<LocalPolyline> = cfg
            .stage_67_lanes
            .iter()
            .filter(|l| l.enabled)
            .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
            .collect();

        let booths: Vec<CompiledBooth> = cfg
            .booth_lanes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.enabled)
            .filter_map(|(src_idx, b)| {
                let poly = LocalPolyline::from_geo(&b.geom, anchor)?;
                let stop_s = (poly.total_len * b.gate_pos_ratio.clamp(0.15, 0.85))
                    .clamp(1.0, (poly.total_len - 1.0).max(1.0));
                Some(CompiledBooth {
                    source_idx: src_idx,
                    id: b.id,
                    name: b.name.clone(),
                    poly,
                    stop_s,
                    is_open: b.initially_open,
                    service_override_sec: b.service_time_override_sec,
                    allowed_model_paths: b.allowed_model_paths.clone(),
                    open_fraction: if b.initially_open { 0.0 } else { 0.0 },
                    lamp_color: if b.initially_open {
                        TrafficLightColor::Green
                    } else {
                        TrafficLightColor::Red
                    },
                })
            })
            .collect();

        let unload_connector_polys: Vec<LocalPolyline> = cfg
            .unload_connector_lanes
            .iter()
            .filter(|l| l.enabled)
            .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
            .collect();

        let unload_exit_polys: Vec<LocalPolyline> = cfg
            .unload_exit_lanes
            .iter()
            .filter(|l| l.enabled)
            .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
            .collect();

        let berths: Vec<CompiledBerth> = cfg
            .berths
            .iter()
            .enumerate()
            .filter(|(_, b)| b.enabled)
            .filter_map(|(src_idx, b)| {
                let waiting_polys: Vec<LocalPolyline> = b
                    .waiting_lanes
                    .iter()
                    .filter(|l| l.enabled)
                    .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
                    .collect();
                let entry_polys: Vec<LocalPolyline> = b
                    .entry_lanes
                    .iter()
                    .filter(|l| l.enabled)
                    .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
                    .collect();
                if waiting_polys.is_empty() || entry_polys.is_empty() {
                    return None;
                }
                let unload_polys: Vec<LocalPolyline> = b
                    .unload_lanes
                    .iter()
                    .filter(|l| l.enabled)
                    .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
                    .collect();
                let connector_poly = LocalPolyline::from_geo(&b.connector_geom, anchor);
                let arrival_poly = LocalPolyline::from_geo(&b.vessel_arrival_geom, anchor);
                let departure_poly = LocalPolyline::from_geo(&b.vessel_departure_geom, anchor);
                let green_bridges = waiting_polys
                    .iter()
                    .map(|w| {
                        let (p0, t0) = w.end_pos_dir();
                        entry_polys
                            .iter()
                            .map(|e| {
                                let (p3, t3) = e.start_pos_dir();
                                build_bezier_bridge(p0, t0, p3, t3, 10)
                            })
                            .collect()
                    })
                    .collect();
                let pool = if !b.vessel_pool.is_empty() {
                    b.vessel_pool.clone()
                } else {
                    cfg.default_vessel_pool.clone()
                };
                Some(CompiledBerth {
                    source_idx: src_idx,
                    name: b.name.clone(),
                    category: b.category,
                    is_open: b.initially_open,
                    allowed_model_paths: b.allowed_model_paths.clone(),
                    allow_overflow: b.allow_overflow,
                    connector_poly,
                    waiting_polys,
                    entry_polys,
                    unload_polys,
                    arrival_poly,
                    departure_poly,
                    green_bridges,
                    vessel_pool: pool,
                    vessel_order: b.vessel_order,
                    vessel_speed_mps: b.vessel_speed_mps,
                    vessel_ramp_delay_sec: b.vessel_ramp_delay_sec,
                    vessel_next_delay_sec: b.vessel_next_delay_sec,
                    waiting_rr_batch_size: b.waiting_rr_batch_size,
                    rr_lane_idx: 0,
                    rr_batch_rem: b.waiting_rr_batch_size,
                    entry_rr_idx: 0,
                    next_vessel_pool_idx: 0,
                    next_ship_instance_id: 1,
                    active_ship: None,
                    departing_ships: Vec::new(),
                    next_ship_timer: 0.0,
                    vessels_departed: 0,
                })
            })
            .collect();

        // Build inter-stage bridges
        let bridges_12_23 = build_bridge_matrix(&stage12_polys, &stage23_polys, 10);
        let bridges_23_45 = build_bridge_matrix(&stage23_polys, &stage45_polys, 12);
        let bridges_56_67 = build_bridge_matrix(&stage56_polys, &stage67_polys, 10);
        let booth_polys: Vec<LocalPolyline> = booths.iter().map(|b| b.poly.clone()).collect();
        let bridges_23_booth = build_bridge_matrix(&stage23_polys, &booth_polys, 12);
        let bridges_56_booth = build_bridge_matrix(&stage56_polys, &booth_polys, 12);
        let bridges_67_booth = build_bridge_matrix(&stage67_polys, &booth_polys, 12);

        let bridges_gate_berth: Vec<Vec<Vec<Option<LocalPolyline>>>> = booths
            .iter()
            .map(|booth| {
                berths
                    .iter()
                    .map(|berth| {
                        berth
                            .waiting_polys
                            .iter()
                            .map(|wp| {
                                build_gate_to_berth_polyline(
                                    &booth.poly,
                                    berth.connector_poly.as_ref(),
                                    wp,
                                )
                            })
                            .collect()
                    })
                    .collect()
            })
            .collect();

        let (berth_unload_targets, connector_targets) =
            compile_unload_routing_graph(&berths, &unload_connector_polys, &unload_exit_polys);

        let mut rt = Self {
            alert_status: cfg.initial_alert_status,
            gate_condition: cfg.initial_gate_condition,
            gate_free_flow: false,
            spawn_paused: false,
            weather_hold: false,
            stage23_rr_rem: cfg.stage23_batch_size,
            stage56_rr_rem: cfg.stage56_batch_size,
            cfg,
            rng,
            sim_time: 0.0,
            next_vehicle_id: 1,
            stage12_polys,
            stage23_polys,
            stage45_polys,
            stage56_polys,
            stage67_polys,
            booths,
            berths,
            unload_connector_polys,
            unload_exit_polys,
            bridges_12_23,
            bridges_23_45,
            bridges_56_67,
            bridges_23_booth,
            bridges_56_booth,
            bridges_67_booth,
            bridges_gate_berth,
            berth_unload_targets,
            connector_targets,
            spawn_timer: 0.0,
            spawn_lane_rr: 0,
            stage23_rr_lane: 0,
            stage56_rr_lane: 0,
            unload_merge_rr: 0,
            vehicles: Vec::new(),
            total_boarded: 0,
            total_unloaded: 0,
        };

        // Spawn initial docked ship at every berth so boarding/unloading starts immediately at t = 0
        for b_idx in 0..rt.berths.len() {
            rt.spawn_berth_ship(b_idx, true);
        }

        rt
    }

    pub fn sim_time(&self) -> f64 {
        self.sim_time
    }

    pub fn apply_action(&mut self, action: PortLiveAction) {
        match action {
            PortLiveAction::SetAlertStatus { status } => {
                self.alert_status = status;
                // Automatically align gate condition with alert status for realistic SOP feel
                self.gate_condition = match status {
                    PortAlertStatus::Hijau => GateTrafficCondition::Smooth,
                    PortAlertStatus::Kuning | PortAlertStatus::Merah => {
                        GateTrafficCondition::Congested
                    }
                };
            }
            PortLiveAction::SetGateCondition { condition } => {
                self.gate_condition = condition;
            }
            PortLiveAction::SetGateFreeFlow { active } => {
                self.gate_free_flow = active;
            }
            PortLiveAction::SetBoothOpen { booth_idx, is_open } => {
                if let Some(b) = self.booths.iter_mut().find(|b| b.source_idx == booth_idx) {
                    b.is_open = is_open;
                }
            }
            PortLiveAction::SetSpawnPaused { paused } => {
                self.spawn_paused = paused;
            }
            PortLiveAction::SetWeatherHold { active } => {
                self.weather_hold = active;
            }
            PortLiveAction::SetBerthOpen { berth_idx, is_open } => {
                if let Some(b) = self.berths.iter_mut().find(|b| b.source_idx == berth_idx) {
                    b.is_open = is_open;
                }
            }
            PortLiveAction::FinishBerthUnloadEarly { berth_idx } => {
                if let Some(b) = self.berths.iter_mut().find(|b| b.source_idx == berth_idx) {
                    if let Some(ship) = b.active_ship.as_mut() {
                        if ship.phase == VesselPhase::Unloading {
                            ship.unloaded_spawned = ship.unload_target;
                            ship.phase = VesselPhase::Loading;
                        }
                    }
                }
            }
            PortLiveAction::ForceDepartBerthVessel { berth_idx } => {
                if let Some(b) = self.berths.iter_mut().find(|b| b.source_idx == berth_idx) {
                    if let Some(ship) = b.active_ship.as_mut() {
                        if matches!(
                            ship.phase,
                            VesselPhase::Loading | VesselPhase::Unloading | VesselPhase::RampDelay
                        ) {
                            ship.boarded_reserved = ship.capacity;
                            ship.phase = VesselPhase::Loading;
                        }
                    }
                }
            }
        }
    }

    /// Advances the simulation deterministically up to `target_time` using fixed 30 Hz steps.
    pub fn advance_to(&mut self, target_time: f64) {
        if target_time <= self.sim_time {
            return;
        }
        let max_steps = 900; // cap 30s per call
        let mut steps = 0;
        while self.sim_time + FIXED_DT <= target_time + 1e-6 && steps < max_steps {
            self.step(FIXED_DT);
            steps += 1;
        }
    }

    pub fn step(&mut self, dt: f64) {
        self.sim_time += dt;
        if self.booths.is_empty() || self.berths.is_empty() || self.cfg.vehicle_pool.is_empty() {
            return;
        }

        // 1. Update all berths & 3D ships (arriving, unloading, boarding readiness, departing)
        self.update_berths(dt);

        // 2. Spawn new land vehicles (unless paused)
        if !self.spawn_paused {
            self.spawn_timer -= dt;
            if self.spawn_timer <= 0.0 {
                self.try_spawn_land_vehicle();
                self.spawn_timer = self.current_spawn_interval();
            }
        }

        // 3. Advance vehicles along their segments & enforce non-overlap
        self.advance_vehicles(dt);

        // 4. Transition vehicles across segment boundaries (with real backpressure!)
        self.transition_vehicles();

        // 5. Update 3D boom barrier lift animation & indicator lamps
        self.update_gate_barriers(dt);
    }

    fn current_spawn_interval(&self) -> f64 {
        match self.alert_status {
            PortAlertStatus::Hijau => self.cfg.hijau_spawn_interval_sec,
            PortAlertStatus::Kuning => self.cfg.kuning_spawn_interval_sec,
            PortAlertStatus::Merah => self.cfg.merah_spawn_interval_sec,
        }
    }

    fn sample_gate_service_time(&mut self, booth_idx: usize) -> f64 {
        if self.gate_free_flow {
            return 0.0;
        }
        if let Some(ov) = self.booths[booth_idx].service_override_sec {
            return ov.max(0.1);
        }
        match self.gate_condition {
            GateTrafficCondition::Smooth => self
                .rng
                .range_f64(self.cfg.smooth_service_min_sec, self.cfg.smooth_service_max_sec),
            GateTrafficCondition::Congested => self.rng.range_f64(
                self.cfg.congested_service_min_sec,
                self.cfg.congested_service_max_sec,
            ),
        }
    }

    fn pick_vehicle_pool_idx(&mut self) -> usize {
        let total_w: f64 = self
            .cfg
            .vehicle_pool
            .iter()
            .map(|v| (v.weight as f64).max(0.05))
            .sum();
        let mut r = self.rng.next_f64() * total_w;
        for (i, v) in self.cfg.vehicle_pool.iter().enumerate() {
            r -= (v.weight as f64).max(0.05);
            if r <= 0.0 {
                return i;
            }
        }
        0
    }

    fn sample_exit_cruising_speed(&mut self, length_m: f64) -> f64 {
        let lo = self.cfg.exit_speed_min_mps;
        let hi = self.cfg.exit_speed_max_mps.max(lo);
        let span = hi - lo;
        if span <= 0.05 {
            return lo;
        }
        // Subtle realistic bias: shorter cars/motorbikes tend faster, heavy trucks tend slower,
        // while keeping full randomness so vehicles naturally overtake on SharedUnloadExit!
        let u = self.rng.next_f64();
        let bias = if length_m >= 7.0 {
            u * 0.55 // trucks/buses: lower-to-mid band
        } else if length_m <= 3.2 {
            0.35 + u * 0.65 // motorbikes: mid-to-fast band
        } else {
            u // cars: full random spread
        };
        lo + span * bias.clamp(0.0, 1.0)
    }

    fn try_spawn_land_vehicle(&mut self) {
        let pool_idx = self.pick_vehicle_pool_idx();
        let length_m = self.cfg.vehicle_pool[pool_idx].length_m;

        // Entry point priority: Stage 1-2 -> Stage 2-3 -> Gate Booth directly
        let target_seg = if !self.stage12_polys.is_empty() {
            let n = self.stage12_polys.len();
            let mut chosen = None;
            for off in 0..n {
                let idx = (self.spawn_lane_rr + off) % n;
                let seg = PortSegment::Stage12(idx);
                if self.segment_entry_clear(seg, length_m) {
                    self.spawn_lane_rr = (idx + 1) % n;
                    chosen = Some(seg);
                    break;
                }
            }
            chosen
        } else if !self.stage23_polys.is_empty() {
            let n = self.stage23_polys.len();
            let mut chosen = None;
            for off in 0..n {
                let idx = (self.spawn_lane_rr + off) % n;
                let seg = PortSegment::Stage23(idx);
                if self.segment_entry_clear(seg, length_m) {
                    self.spawn_lane_rr = (idx + 1) % n;
                    chosen = Some(seg);
                    break;
                }
            }
            chosen
        } else {
            self.choose_best_booth(pool_idx)
                .map(PortSegment::GateBooth)
                .filter(|seg| self.segment_entry_clear(*seg, length_m))
        };

        if let Some(seg) = target_seg {
            let gate_service = if let PortSegment::GateBooth(b_idx) = seg {
                self.sample_gate_service_time(b_idx)
            } else {
                0.0
            };
            let exit_spd = self.sample_exit_cruising_speed(length_m);
            let id = self.next_vehicle_id;
            self.next_vehicle_id += 1;
            self.vehicles.push(PortVehicle {
                id,
                pool_idx,
                length_m,
                seg,
                s: 0.0,
                speed: self.cfg.approach_speed_mps * 0.6,
                opacity: 1.0,
                gate_serviced: false,
                gate_service_remaining: gate_service,
                target_berth: None,
                target_wait_lane: None,
                exit_target_speed_mps: exit_spd,
                lateral_offset_m: 0.0,
                lateral_target_m: 0.0,
                lateral_vel_mps: 0.0,
                overtaking_leader_id: None,
            });
        }
    }

    fn spawn_berth_ship(&mut self, berth_idx: usize, start_docked: bool) {
        let berth = &mut self.berths[berth_idx];
        let (
            name,
            model_path,
            scale,
            rot_y,
            dock_rot_y,
            dep_rot_y,
            man_dist,
            y_off,
            cap,
            act_mode,
            unload_target,
        ) = if !berth.vessel_pool.is_empty() {
            let idx = match berth.vessel_order {
                VesselOrderMode::RoundRobin => {
                    let i = berth.next_vessel_pool_idx % berth.vessel_pool.len();
                    berth.next_vessel_pool_idx = (i + 1) % berth.vessel_pool.len();
                    i
                }
                VesselOrderMode::WeightedRandom => {
                    let total_w: f64 = berth
                        .vessel_pool
                        .iter()
                        .map(|v| (v.weight as f64).max(0.05))
                        .sum();
                    let mut r = self.rng.next_f64() * total_w;
                    let mut pick = 0;
                    for (i, v) in berth.vessel_pool.iter().enumerate() {
                        r -= (v.weight as f64).max(0.05);
                        if r <= 0.0 {
                            pick = i;
                            break;
                        }
                    }
                    pick
                }
            };
            let v = &berth.vessel_pool[idx];
            (
                v.name.clone(),
                v.model_path.clone(),
                v.scale,
                v.rot_y_offset_deg,
                v.dock_rot_y_deg,
                v.departure_rot_y_deg,
                v.maneuver_distance_m,
                v.y_offset_m,
                v.capacity.max(1),
                v.activity_mode,
                v.unload_count.max(1),
            )
        } else {
            // Virtual vessel if no 3D ship model assigned yet
            let cap = match berth.category {
                PortBerthCategory::MbPonton => 30,
                PortBerthCategory::Lcm => 18,
            };
            (
                format!("Kapal {}", berth.name),
                String::new(),
                1.0,
                0.0,
                0.0,
                0.0,
                25.0,
                0.0,
                cap,
                VesselActivityMode::LoadOnly,
                10,
            )
        };

        let instance_id = berth.next_ship_instance_id;
        berth.next_ship_instance_id += 1;

        let arrival_len = berth.arrival_poly.as_ref().map(|p| p.total_len).unwrap_or(0.0);
        let has_unload = !berth.unload_polys.is_empty() && act_mode == VesselActivityMode::UnloadThenLoad;
        let phase = if start_docked || arrival_len < 1.0 {
            if has_unload {
                VesselPhase::Unloading
            } else {
                VesselPhase::Loading
            }
        } else {
            VesselPhase::Arriving
        };

        berth.active_ship = Some(ActiveShip {
            instance_id,
            name,
            model_path,
            scale,
            rot_y_offset_deg: rot_y,
            dock_rot_y_deg: dock_rot_y,
            departure_rot_y_deg: dep_rot_y,
            maneuver_distance_m: man_dist,
            y_offset_m: y_off,
            capacity: cap,
            activity_mode: act_mode,
            unload_target,
            phase,
            s: if start_docked { arrival_len } else { 0.0 },
            timer: berth.vessel_ramp_delay_sec,
            unloaded_spawned: 0,
            unloaded_cleared: 0,
            boarded_reserved: 0,
            boarded_completed: 0,
            unload_cooldown: 0.0,
            unload_rr_idx: 0,
        });
    }

    fn update_berths(&mut self, dt: f64) {
        let num_berths = self.berths.len();
        for b_idx in 0..num_berths {
            // 1. Advance departing ships
            let dep_len = self.berths[b_idx]
                .departure_poly
                .as_ref()
                .map(|p| p.total_len)
                .unwrap_or(0.0);
            let ship_speed = self.berths[b_idx].vessel_speed_mps;
            self.berths[b_idx].departing_ships.retain_mut(|ship| {
                if dep_len < 1.0 {
                    return false;
                }
                ship.s += ship_speed * dt;
                ship.s < dep_len
            });

            // 2. If no active ship, count down to spawn next ship (unless Weather Hold is active)
            if self.berths[b_idx].active_ship.is_none() {
                if !self.weather_hold {
                    self.berths[b_idx].next_ship_timer -= dt;
                    if self.berths[b_idx].next_ship_timer <= 0.0 {
                        self.spawn_berth_ship(b_idx, false);
                    }
                }
                continue;
            }

            let green_red_count = self.count_berth_green_red_vehicles(b_idx);
            let waiting_count = self.count_berth_waiting_vehicles(b_idx);
            let unload_ramp_clear = self.is_berth_unloading_ramp_clear(b_idx);
            let arrival_len = self.berths[b_idx]
                .arrival_poly
                .as_ref()
                .map(|p| p.total_len)
                .unwrap_or(0.0);
            let n_unload = self.berths[b_idx].unload_polys.len();
            let has_unload_lanes = n_unload > 0;
            let ramp_delay = self.berths[b_idx].vessel_ramp_delay_sec;
            let next_delay = self.berths[b_idx].vessel_next_delay_sec;

            let mut should_depart = false;
            let mut spawn_unload_lane: Option<usize> = None;

            if let Some(ship) = self.berths[b_idx].active_ship.as_mut() {
                match ship.phase {
                    VesselPhase::Arriving => {
                        if !self.weather_hold {
                            ship.s += ship_speed * dt;
                            if ship.s >= arrival_len {
                                ship.s = arrival_len;
                                ship.phase = VesselPhase::RampDelay;
                                ship.timer = ramp_delay;
                            }
                        }
                    }
                    VesselPhase::RampDelay => {
                        ship.timer -= dt;
                        if ship.timer <= 0.0 {
                            if ship.activity_mode == VesselActivityMode::UnloadThenLoad
                                && has_unload_lanes
                            {
                                ship.phase = VesselPhase::Unloading;
                            } else {
                                ship.phase = VesselPhase::Loading;
                            }
                        }
                    }
                    VesselPhase::Unloading => {
                        ship.unload_cooldown -= dt;
                        if ship.unloaded_spawned < ship.unload_target && ship.unload_cooldown <= 0.0
                        {
                            if n_unload > 0 {
                                let lane = ship.unload_rr_idx % n_unload;
                                ship.unload_rr_idx = (lane + 1) % n_unload;
                                spawn_unload_lane = Some(lane);
                            }
                        } else if ship.unloaded_spawned >= ship.unload_target && unload_ramp_clear {
                            // Done unloading and last unloaded vehicle cleared `min(L_unload, L_entry)`!
                            if self.spawn_paused && waiting_count == 0 && green_red_count == 0 {
                                should_depart = true;
                            } else {
                                ship.phase = VesselPhase::Loading;
                            }
                        }
                    }
                    VesselPhase::Loading => {
                        let full = ship.boarded_reserved >= ship.capacity;
                        let empty_on_pause =
                            self.spawn_paused && waiting_count == 0 && green_red_count == 0;
                        if (full && green_red_count == 0) || empty_on_pause {
                            should_depart = true;
                        }
                    }
                    VesselPhase::Departing => {}
                }
            }

            if let Some(unload_idx) = spawn_unload_lane {
                let pool_idx = self.pick_vehicle_pool_idx();
                let length_m = self.cfg.vehicle_pool[pool_idx].length_m;
                let seg = PortSegment::BerthUnload {
                    berth_idx: b_idx,
                    unload_idx,
                };
                if self.segment_entry_clear(seg, length_m) {
                    let exit_spd = self.sample_exit_cruising_speed(length_m);
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(PortVehicle {
                        id,
                        pool_idx,
                        length_m,
                        seg,
                        s: 0.0,
                        speed: self.cfg.boarding_speed_mps * 0.8,
                        opacity: 1.0,
                        gate_serviced: true,
                        gate_service_remaining: 0.0,
                        target_berth: Some(b_idx),
                        target_wait_lane: None,
                        exit_target_speed_mps: exit_spd,
                        lateral_offset_m: 0.0,
                        lateral_target_m: 0.0,
                        lateral_vel_mps: 0.0,
                        overtaking_leader_id: None,
                    });
                    if let Some(ship) = self.berths[b_idx].active_ship.as_mut() {
                        ship.unloaded_spawned += 1;
                        ship.unload_cooldown = 0.85;
                    }
                }
            }

            if should_depart {
                if let Some(mut ship) = self.berths[b_idx].active_ship.take() {
                    ship.phase = VesselPhase::Departing;
                    ship.s = 0.0;
                    self.berths[b_idx].vessels_departed += 1;
                    self.berths[b_idx].departing_ships.push(ship);
                    self.berths[b_idx].next_ship_timer = next_delay;
                }
            }
        }
    }

    fn count_berth_green_red_vehicles(&self, berth_idx: usize) -> usize {
        self.vehicles
            .iter()
            .filter(|v| {
                matches!(
                    v.seg,
                    PortSegment::BridgeBerthGreen { berth_idx: b, .. }
                        | PortSegment::BerthEntry { berth_idx: b, .. }
                        if b == berth_idx
                )
            })
            .count()
    }

    fn count_berth_waiting_vehicles(&self, berth_idx: usize) -> usize {
        self.vehicles
            .iter()
            .filter(|v| {
                matches!(
                    v.seg,
                    PortSegment::BerthWaiting { berth_idx: b, .. }
                        | PortSegment::BridgeGateToBerth { berth_idx: b, .. }
                        if b == berth_idx
                )
            })
            .count()
    }

    /// Returns `true` when no unloaded vehicle at `berth_idx` is still obstructing the ship ramp:
    /// - If `L_unload > L_entry` (long unload lane): cleared once rear (`s - length_m * 0.5`) >= `L_entry`.
    /// - If `L_unload <= L_entry` (short unload lane): cleared once all unloaded vehicles leave `BerthUnload`.
    fn is_berth_unloading_ramp_clear(&self, berth_idx: usize) -> bool {
        let Some(berth) = self.berths.get(berth_idx) else {
            return true;
        };
        let max_entry_len = berth
            .entry_polys
            .iter()
            .map(|p| p.total_len)
            .fold(0.0_f64, f64::max);

        for v in &self.vehicles {
            if let PortSegment::BerthUnload {
                berth_idx: b,
                unload_idx,
            } = v.seg
            {
                if b != berth_idx {
                    continue;
                }
                let unload_len = berth
                    .unload_polys
                    .get(unload_idx)
                    .map(|p| p.total_len)
                    .unwrap_or(0.0);
                if unload_len > max_entry_len && max_entry_len > 0.5 {
                    let rear_s = v.s - v.length_m * 0.5;
                    if rear_s < max_entry_len {
                        return false;
                    }
                } else {
                    return false;
                }
            }
        }
        true
    }

    fn berth_can_board(&self, berth_idx: usize) -> bool {
        if let Some(ship) = &self.berths[berth_idx].active_ship {
            ship.phase == VesselPhase::Loading && ship.boarded_reserved < ship.capacity
        } else {
            false
        }
    }

    fn polyline_for_segment(&self, seg: PortSegment) -> Option<&LocalPolyline> {
        match seg {
            PortSegment::Stage12(i) => self.stage12_polys.get(i),
            PortSegment::Bridge12To23(a, b) => {
                self.bridges_12_23.get(a).and_then(|r| r.get(b)).and_then(|o| o.as_ref())
            }
            PortSegment::Stage23(i) => self.stage23_polys.get(i),
            PortSegment::Bridge23To45(a, b) => {
                self.bridges_23_45.get(a).and_then(|r| r.get(b)).and_then(|o| o.as_ref())
            }
            PortSegment::Stage45(i) => self.stage45_polys.get(i),
            PortSegment::Stage56(i) => self.stage56_polys.get(i),
            PortSegment::Bridge56To67(a, b) => {
                self.bridges_56_67.get(a).and_then(|r| r.get(b)).and_then(|o| o.as_ref())
            }
            PortSegment::Stage67(i) => self.stage67_polys.get(i),
            PortSegment::BridgeStageToBooth {
                from_kind,
                from_idx,
                booth_idx,
            } => {
                let mat = match from_kind {
                    0 => &self.bridges_23_booth,
                    1 => &self.bridges_56_booth,
                    _ => &self.bridges_67_booth,
                };
                mat.get(from_idx)
                    .and_then(|r| r.get(booth_idx))
                    .and_then(|o| o.as_ref())
            }
            PortSegment::GateBooth(i) => self.booths.get(i).map(|b| &b.poly),
            PortSegment::BridgeGateToBerth {
                booth_idx,
                berth_idx,
                wait_idx,
            } => self
                .bridges_gate_berth
                .get(booth_idx)
                .and_then(|r| r.get(berth_idx))
                .and_then(|w| w.get(wait_idx))
                .and_then(|o| o.as_ref()),
            PortSegment::BerthWaiting {
                berth_idx,
                wait_idx,
            } => self
                .berths
                .get(berth_idx)
                .and_then(|b| b.waiting_polys.get(wait_idx)),
            PortSegment::BridgeBerthGreen {
                berth_idx,
                wait_idx,
                entry_idx,
            } => self
                .berths
                .get(berth_idx)
                .and_then(|b| b.green_bridges.get(wait_idx))
                .and_then(|r| r.get(entry_idx))
                .and_then(|o| o.as_ref()),
            PortSegment::BerthEntry {
                berth_idx,
                entry_idx,
            } => self
                .berths
                .get(berth_idx)
                .and_then(|b| b.entry_polys.get(entry_idx)),
            PortSegment::BerthUnload {
                berth_idx,
                unload_idx,
            } => self
                .berths
                .get(berth_idx)
                .and_then(|b| b.unload_polys.get(unload_idx)),
            PortSegment::BridgeUnloadToTarget {
                berth_idx,
                unload_idx,
            } => self
                .berth_unload_targets
                .get(berth_idx)
                .and_then(|r| r.get(unload_idx))
                .and_then(UnloadNextTarget::bridge_poly),
            PortSegment::UnloadConnector(i) => self.unload_connector_polys.get(i),
            PortSegment::BridgeConnectorToTarget(i) => self
                .connector_targets
                .get(i)
                .and_then(UnloadNextTarget::bridge_poly),
            PortSegment::SharedUnloadExit(i) => self.unload_exit_polys.get(i),
        }
    }

    fn segment_speed(&self, seg: PortSegment) -> f64 {
        match seg {
            PortSegment::Stage12(_)
            | PortSegment::Bridge12To23(_, _)
            | PortSegment::Stage23(_)
            | PortSegment::Bridge23To45(_, _)
            | PortSegment::Stage45(_)
            | PortSegment::Stage56(_)
            | PortSegment::Bridge56To67(_, _)
            | PortSegment::Stage67(_)
            | PortSegment::BridgeStageToBooth { .. } => self.cfg.approach_speed_mps,
            PortSegment::GateBooth(_) | PortSegment::BridgeGateToBerth { .. } => {
                self.cfg.gate_pass_speed_mps
            }
            PortSegment::BerthWaiting { .. }
            | PortSegment::BridgeBerthGreen { .. }
            | PortSegment::BerthEntry { .. }
            | PortSegment::BerthUnload { .. }
            | PortSegment::BridgeUnloadToTarget { .. }
            | PortSegment::UnloadConnector(_)
            | PortSegment::BridgeConnectorToTarget(_)
            | PortSegment::SharedUnloadExit(_) => self.cfg.boarding_speed_mps,
        }
    }

    fn segment_entry_clear(&self, seg: PortSegment, new_len: f64) -> bool {
        let required = new_len + self.cfg.min_safe_gap_m;
        for v in &self.vehicles {
            if v.seg == seg && v.s < required {
                return false;
            }
        }
        true
    }

    /// Checks 1D longitudinal clearance around `merge_s` on `target_seg` so vehicles merging
    /// from multiple berths or T-junction collector branches NEVER overlap or drive side-by-side —
    /// they queue cleanly at the junction and zipper-merge one-by-one via `unload_merge_rr`!
    fn segment_merge_clear(
        &self,
        target_seg: PortSegment,
        merge_s: f64,
        v_len: f64,
        my_idx: usize,
    ) -> bool {
        self.segment_merge_clear_with_lookahead(target_seg, merge_s, v_len, my_idx, 0.0)
    }

    fn downstream_unload_merge_for(&self, seg: PortSegment) -> Option<(PortSegment, f64)> {
        match seg {
            PortSegment::BerthUnload {
                berth_idx,
                unload_idx,
            } => self
                .berth_unload_targets
                .get(berth_idx)
                .and_then(|r| r.get(unload_idx))
                .and_then(|t| {
                    if t.bridge_poly().is_some() {
                        None
                    } else {
                        t.target_seg_and_s()
                    }
                }),
            PortSegment::BridgeUnloadToTarget {
                berth_idx,
                unload_idx,
            } => self
                .berth_unload_targets
                .get(berth_idx)
                .and_then(|r| r.get(unload_idx))
                .and_then(UnloadNextTarget::target_seg_and_s),
            PortSegment::UnloadConnector(c_idx) => self
                .connector_targets
                .get(c_idx)
                .and_then(|t| {
                    if t.bridge_poly().is_some() {
                        None
                    } else {
                        t.target_seg_and_s()
                    }
                }),
            PortSegment::BridgeConnectorToTarget(c_idx) => self
                .connector_targets
                .get(c_idx)
                .and_then(UnloadNextTarget::target_seg_and_s),
            _ => None,
        }
    }

    fn segment_merge_clear_with_lookahead(
        &self,
        target_seg: PortSegment,
        merge_s: f64,
        v_len: f64,
        my_idx: usize,
        upstream_lookahead_m: f64,
    ) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        for (i, v) in self.vehicles.iter().enumerate() {
            if i == my_idx {
                continue;
            }
            if v.seg == target_seg {
                let min_sep = v.length_m * 0.5 + v_len * 0.5 + gap;
                let upstream_sep = min_sep.max(upstream_lookahead_m);
                let delta = v.s - merge_s;
                if delta >= -upstream_sep && delta <= min_sep {
                    return false;
                }
            }
        }
        true
    }

    fn choose_best_booth(&self, pool_idx: usize) -> Option<usize> {
        let model_path = &self.cfg.vehicle_pool[pool_idx].model_path;
        let mut best: Option<(usize, usize)> = None;
        for (idx, b) in self.booths.iter().enumerate() {
            if !b.is_open {
                continue;
            }
            if !b.allowed_model_paths.is_empty()
                && !b.allowed_model_paths.iter().any(|p| p == model_path)
            {
                continue;
            }
            let q = self
                .vehicles
                .iter()
                .filter(|v| v.seg == PortSegment::GateBooth(idx))
                .count();
            if best.map(|(_, bq)| q < bq).unwrap_or(true) {
                best = Some((idx, q));
            }
        }
        best.map(|(i, _)| i)
    }

    /// Selects the best open berth + waiting lane for a vehicle leaving a Gate Booth:
    /// 1) Prefers open berths whose `allowed_model_paths` matches the vehicle (or empty = all).
    /// 2) Falls back to open berths with `allow_overflow == true` if preferred berths are full/closed.
    /// 3) Among candidates, picks the one with the shortest waiting queue that has entry space!
    fn choose_target_berth_and_wait(
        &self,
        booth_idx: usize,
        pool_idx: usize,
        length_m: f64,
    ) -> Option<(usize, usize)> {
        let model_path = &self.cfg.vehicle_pool[pool_idx].model_path;

        let find_best = |overflow_pass: bool| -> Option<(usize, usize)> {
            let mut best: Option<(usize, usize, usize)> = None; // (berth, wait, queue_count)
            for (b_idx, berth) in self.berths.iter().enumerate() {
                if !berth.is_open {
                    continue;
                }
                let matches = berth.allowed_model_paths.is_empty()
                    || berth.allowed_model_paths.iter().any(|p| p == model_path);
                if !overflow_pass && !matches {
                    continue;
                }
                if overflow_pass && (matches || !berth.allow_overflow) {
                    continue;
                }
                for w_idx in 0..berth.waiting_polys.len() {
                    let bridge_seg = PortSegment::BridgeGateToBerth {
                        booth_idx,
                        berth_idx: b_idx,
                        wait_idx: w_idx,
                    };
                    if !self.segment_entry_clear(bridge_seg, length_m) {
                        continue;
                    }
                    let q = self
                        .vehicles
                        .iter()
                        .filter(|v| {
                            v.seg
                                == PortSegment::BerthWaiting {
                                    berth_idx: b_idx,
                                    wait_idx: w_idx,
                                }
                                || v.seg == bridge_seg
                        })
                        .count();
                    if best.map(|(_, _, bq)| q < bq).unwrap_or(true) {
                        best = Some((b_idx, w_idx, q));
                    }
                }
            }
            best.map(|(b, w, _)| (b, w))
        };

        find_best(false).or_else(|| find_best(true))
    }

    fn update_exit_overtaking(&mut self, dt: f64) {
        let pass_sign = match self.cfg.exit_overtake_side {
            OvertakeSide::Right => 1.0,
            OvertakeSide::Left => -1.0,
        };
        let pass_offset = pass_sign * self.cfg.exit_overtake_offset_m;
        let max_lat_speed = 2.6;
        let n = self.vehicles.len();

        for idx in 0..n {
            let PortSegment::SharedUnloadExit(exit_idx) = self.vehicles[idx].seg else {
                self.vehicles[idx].lateral_offset_m = 0.0;
                self.vehicles[idx].lateral_target_m = 0.0;
                self.vehicles[idx].lateral_vel_mps = 0.0;
                self.vehicles[idx].overtaking_leader_id = None;
                continue;
            };

            let seg = PortSegment::SharedUnloadExit(exit_idx);
            let exit_len = self
                .unload_exit_polys
                .get(exit_idx)
                .map(|p| p.total_len)
                .unwrap_or(0.0);

            if !self.cfg.exit_random_speed_overtake {
                self.vehicles[idx].lateral_target_m = 0.0;
                self.vehicles[idx].overtaking_leader_id = None;
            } else {
                let my_s = self.vehicles[idx].s;
                let my_len = self.vehicles[idx].length_m;
                let my_lat = self.vehicles[idx].lateral_offset_m;
                let my_target = self.vehicles[idx].lateral_target_m;
                let my_want_v = self.vehicles[idx].exit_target_speed_mps;

                if my_target.abs() < 0.1 {
                    // Currently in main lane -> check if blocked by a slower leader ahead
                    let mut closest_leader: Option<(u64, f64, f64)> = None; // (id, s, speed)
                    for (j, other) in self.vehicles.iter().enumerate() {
                        if j == idx || other.seg != seg || other.s <= my_s {
                            continue;
                        }
                        if (other.lateral_offset_m - my_lat).abs() < 1.8 {
                            if closest_leader.map(|(_, bs, _)| other.s < bs).unwrap_or(true) {
                                closest_leader = Some((other.id, other.s, other.speed));
                            }
                        }
                    }

                    if let Some((lead_id, lead_s, lead_spd)) = closest_leader {
                        let dist_to_lead = lead_s - my_s;
                        let wants_pass = dist_to_lead < 20.0
                            && my_want_v > lead_spd + 1.15
                            && my_s > 4.0
                            && (exit_len - my_s) > 18.0;
                        if wants_pass {
                            // Verify passing lane is clear before pulling out
                            let mut pass_clear = true;
                            for (j, other) in self.vehicles.iter().enumerate() {
                                if j == idx || other.seg != seg {
                                    continue;
                                }
                                let other_in_pass =
                                    (other.lateral_offset_m - pass_offset).abs() < 2.2
                                        || (other.lateral_target_m - pass_offset).abs() < 2.2;
                                if other_in_pass
                                    && other.s >= my_s - 10.0
                                    && other.s <= my_s + 20.0
                                {
                                    pass_clear = false;
                                    break;
                                }
                            }
                            if pass_clear {
                                self.vehicles[idx].lateral_target_m = pass_offset;
                                self.vehicles[idx].overtaking_leader_id = Some(lead_id);
                            }
                        }
                    }
                } else {
                    // Currently in passing lane -> check if we can return smoothly to main lane
                    let passed_target = match self.vehicles[idx].overtaking_leader_id {
                        Some(lid) => self
                            .vehicles
                            .iter()
                            .find(|v| v.id == lid && v.seg == seg)
                            .map(|lead| {
                                my_s - lead.s >= (my_len + lead.length_m) * 0.5 + 3.0
                            })
                            .unwrap_or(true),
                        None => true,
                    };
                    let near_exit_end = (exit_len - my_s) < 14.0;
                    if passed_target || near_exit_end {
                        let mut main_clear = true;
                        for (j, other) in self.vehicles.iter().enumerate() {
                            if j == idx || other.seg != seg {
                                continue;
                            }
                            if other.lateral_offset_m.abs() < 1.8 {
                                let sep = (my_len + other.length_m) * 0.5 + 3.2;
                                if (other.s - my_s).abs() < sep {
                                    main_clear = false;
                                    break;
                                }
                            }
                        }
                        if main_clear {
                            self.vehicles[idx].lateral_target_m = 0.0;
                            self.vehicles[idx].overtaking_leader_id = None;
                        }
                    }
                }
            }

            let cur_lat = self.vehicles[idx].lateral_offset_m;
            let tgt_lat = self.vehicles[idx].lateral_target_m;
            let diff = tgt_lat - cur_lat;
            let step = (max_lat_speed * dt).min(diff.abs());
            let next_lat = cur_lat + diff.signum() * step;
            self.vehicles[idx].lateral_offset_m = next_lat;
            self.vehicles[idx].lateral_vel_mps = (next_lat - cur_lat) / dt.max(1e-6);
        }
    }

    fn advance_vehicles(&mut self, dt: f64) {
        self.update_exit_overtaking(dt);

        let gap = self.cfg.min_safe_gap_m;
        let n = self.vehicles.len();

        // Compute desired max `s` per vehicle on its own segment (ordered by `s` descending per segment)
        let mut order: Vec<usize> = (0..n).collect();
        order.sort_by(|&a, &b| {
            self.vehicles[b]
                .s
                .partial_cmp(&self.vehicles[a].s)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Track leaders per `(segment, lateral_band)` where band 0 = main lane, band 1 = passing lane
        let mut leader_rear_by_seg_band: std::collections::HashMap<(PortSegment, u8), f64> =
            std::collections::HashMap::new();

        // Collect any Zone-4 branch vehicle that has already committed past its yield stop line
        // and is actively pulling into `(next_seg, merge_s)`, so oncoming trunk cars smoothly yield
        // behind the merge point instead of T-boning a vehicle already inside the T-junction!
        let mut committed_merge_blockers: Vec<(PortSegment, f64)> = Vec::new();
        for v in &self.vehicles {
            if let Some((next_seg, merge_s)) = self.downstream_unload_merge_for(v.seg)
                && let Some(poly) = self.polyline_for_segment(v.seg)
            {
                let yield_stop_s = (poly.total_len - (v.length_m * 0.5 + 3.2)).max(0.0);
                if v.s > yield_stop_s + 0.35 {
                    let blocker_rear = (merge_s - v.length_m * 0.5).max(0.0);
                    committed_merge_blockers.push((next_seg, blocker_rear));
                }
            }
        }

        for idx in order {
            let seg = self.vehicles[idx].seg;
            let seg_len = match self.polyline_for_segment(seg) {
                Some(p) => p.total_len,
                None => continue,
            };
            let target_v = if matches!(seg, PortSegment::SharedUnloadExit(_))
                && self.cfg.exit_random_speed_overtake
            {
                self.vehicles[idx].exit_target_speed_mps
            } else {
                self.segment_speed(seg)
            };
            let v_len = self.vehicles[idx].length_m;
            let lat_abs = self.vehicles[idx].lateral_offset_m.abs();
            let my_band: u8 = if lat_abs >= 1.6 { 1 } else { 0 };
            let mid_lane_change = lat_abs > 0.65 && lat_abs < 2.25;

            let mut max_s = seg_len;

            // Leader in same lateral band (and check both bands while mid-lane-change for safety)
            if let Some(&leader_rear) = leader_rear_by_seg_band.get(&(seg, my_band)) {
                max_s = max_s.min((leader_rear - gap - v_len * 0.5).max(0.0));
            }
            if mid_lane_change {
                let other_band = 1 - my_band;
                if let Some(&leader_rear) = leader_rear_by_seg_band.get(&(seg, other_band)) {
                    max_s = max_s.min((leader_rear - gap - v_len * 0.5).max(0.0));
                }
            }
            // Yield to any branch vehicle already committed inside a downstream T-junction on `seg`
            let cur_s_before = self.vehicles[idx].s;
            for &(blk_seg, blk_rear) in &committed_merge_blockers {
                if blk_seg == seg && cur_s_before < blk_rear {
                    max_s = max_s.min((blk_rear - gap - v_len * 0.5).max(0.0));
                }
            }

            // Gate Booth ticket service stop at `stop_s`
            if let PortSegment::GateBooth(b_idx) = seg {
                let stop_s = self.booths[b_idx].stop_s;
                let booth_open = self.booths[b_idx].is_open;
                if !self.vehicles[idx].gate_serviced {
                    if !booth_open {
                        max_s = max_s.min(stop_s);
                    } else if self.vehicles[idx].s + 0.35 >= stop_s {
                        if self.gate_free_flow {
                            self.vehicles[idx].gate_serviced = true;
                        } else {
                            self.vehicles[idx].gate_service_remaining -= dt;
                            if self.vehicles[idx].gate_service_remaining <= 0.0 {
                                self.vehicles[idx].gate_serviced = true;
                            } else {
                                max_s = max_s.min(stop_s);
                            }
                        }
                    } else {
                        max_s = max_s.min(stop_s);
                    }
                }
            }

            // Zone-4 T-Junction / Merge Yield Stop Line:
            // Stop cleanly before the trunk centerline (`seg_len - (v_len * 0.5 + 3.2)`)
            // whenever cross-traffic is approaching/passing the downstream merge point,
            // so yielding vehicles never poke their nose into passing trunk vehicles!
            if let Some((next_seg, merge_s)) = self.downstream_unload_merge_for(seg) {
                let yield_stop_s = (seg_len - (v_len * 0.5 + 3.2)).max(0.0);
                if self.vehicles[idx].s <= yield_stop_s + 0.35
                    && !self.segment_merge_clear_with_lookahead(
                        next_seg, merge_s, v_len, idx, 20.0,
                    )
                {
                    max_s = max_s.min(yield_stop_s);
                }
            }

            let cur_s = self.vehicles[idx].s;
            let dist_avail = (max_s - cur_s).max(0.0);
            let desired_speed = if dist_avail < 0.08 {
                0.0
            } else if dist_avail < 4.5 {
                target_v * (dist_avail / 4.5).clamp(0.15, 1.0)
            } else {
                target_v
            };

            let accel = if desired_speed > self.vehicles[idx].speed {
                6.5
            } else {
                12.0
            };
            let new_speed = self.vehicles[idx].speed
                + (desired_speed - self.vehicles[idx].speed).clamp(-accel * dt, accel * dt);
            let next_s = (cur_s + new_speed * dt).min(max_s);
            self.vehicles[idx].s = next_s;
            self.vehicles[idx].speed = (next_s - cur_s) / dt.max(1e-6);

            // Fade smoothly at the very end of BerthEntry (boarding into ship)
            if let PortSegment::BerthEntry { .. } = seg {
                let rem = (seg_len - next_s).max(0.0);
                self.vehicles[idx].opacity = (rem / 3.0).clamp(0.0, 1.0) as f32;
            } else {
                self.vehicles[idx].opacity = 1.0;
            }

            let rear = (next_s - v_len * 0.5).max(0.0);
            leader_rear_by_seg_band.insert((seg, my_band), rear);
            if mid_lane_change {
                leader_rear_by_seg_band.insert((seg, 1 - my_band), rear);
            }
        }
    }

    fn transition_vehicles(&mut self) {
        let mut to_remove = Vec::new();
        let n = self.vehicles.len();
        if n == 0 {
            return;
        }
        // Rotate starting index using `unload_merge_rr` so multiple berths / collector branches
        // merging into the same T-junction or shared exit take fair alternating turns (zipper merge)!
        let start_off = self.unload_merge_rr % n;
        let mut any_unload_merged = false;

        for step_k in 0..n {
            let idx = (start_off + step_k) % n;
            let seg = self.vehicles[idx].seg;
            let seg_len = match self.polyline_for_segment(seg) {
                Some(p) => p.total_len,
                None => {
                    to_remove.push(idx);
                    continue;
                }
            };
            if self.vehicles[idx].s + 0.15 < seg_len {
                continue;
            }

            let pool_idx = self.vehicles[idx].pool_idx;
            let v_len = self.vehicles[idx].length_m;

            match seg {
                PortSegment::Stage12(l12) => {
                    if !self.stage23_polys.is_empty() {
                        // Pick shortest Stage 2-3 lane with clear bridge & entry
                        let mut best = None;
                        for l23 in 0..self.stage23_polys.len() {
                            let br = PortSegment::Bridge12To23(l12, l23);
                            if !self.segment_entry_clear(br, v_len) {
                                continue;
                            }
                            let q = self
                                .vehicles
                                .iter()
                                .filter(|v| v.seg == PortSegment::Stage23(l23) || v.seg == br)
                                .count();
                            if best.map(|(_, bq)| q < bq).unwrap_or(true) {
                                best = Some((l23, q));
                            }
                        }
                        if let Some((l23, _)) = best {
                            self.vehicles[idx].seg = PortSegment::Bridge12To23(l12, l23);
                            self.vehicles[idx].s = 0.0;
                        }
                    } else if let Some(b_idx) = self.choose_best_booth(pool_idx) {
                        let next = PortSegment::GateBooth(b_idx);
                        if self.segment_entry_clear(next, v_len) {
                            self.vehicles[idx].seg = next;
                            self.vehicles[idx].s = 0.0;
                            self.vehicles[idx].gate_serviced = false;
                            self.vehicles[idx].gate_service_remaining =
                                self.sample_gate_service_time(b_idx);
                        }
                    }
                }
                PortSegment::Bridge12To23(_, l23) => {
                    let next = PortSegment::Stage23(l23);
                    if self.segment_entry_clear(next, v_len) {
                        self.vehicles[idx].seg = next;
                        self.vehicles[idx].s = 0.0;
                    }
                }
                PortSegment::Stage23(l23) => {
                    let use_kargo =
                        self.alert_status == PortAlertStatus::Merah && !self.stage45_polys.is_empty();
                    if use_kargo {
                        // Stateful round-robin release from Stage 2-3 into Kargo (Stage 4-5)
                        let n23 = self.stage23_polys.len();
                        let active_l23 = self.stage23_rr_lane % n23;
                        if l23 == active_l23 || !self.has_front_vehicle_on(PortSegment::Stage23(active_l23)) {
                            // Find Stage 4-5 corridor with free space (3-4 bridge never queues)
                            let mut chosen = None;
                            for c_idx in 0..self.stage45_polys.len() {
                                let s45 = PortSegment::Stage45(c_idx);
                                let br = PortSegment::Bridge23To45(l23, c_idx);
                                if self.segment_entry_clear(s45, v_len)
                                    && self.segment_entry_clear(br, v_len)
                                {
                                    chosen = Some(c_idx);
                                    break;
                                }
                            }
                            if let Some(c_idx) = chosen {
                                self.vehicles[idx].seg = PortSegment::Bridge23To45(l23, c_idx);
                                self.vehicles[idx].s = 0.0;
                                if self.stage23_rr_rem <= 1 {
                                    self.stage23_rr_lane = (l23 + 1) % n23;
                                    self.stage23_rr_rem = self.cfg.stage23_batch_size;
                                } else {
                                    self.stage23_rr_rem -= 1;
                                }
                            }
                        }
                    } else {
                        // Hijau or Kuning: bypass Kargo and go directly to Gate Plaza!
                        if let Some(b_idx) = self.choose_best_booth(pool_idx) {
                            let br = PortSegment::BridgeStageToBooth {
                                from_kind: 0,
                                from_idx: l23,
                                booth_idx: b_idx,
                            };
                            if self.segment_entry_clear(br, v_len) {
                                self.vehicles[idx].seg = br;
                                self.vehicles[idx].s = 0.0;
                            }
                        }
                    }
                }
                PortSegment::Bridge23To45(_, c_idx) => {
                    let next = PortSegment::Stage45(c_idx);
                    if self.segment_entry_clear(next, v_len) {
                        self.vehicles[idx].seg = next;
                        self.vehicles[idx].s = 0.0;
                    }
                }
                PortSegment::Stage45(c_idx) => {
                    let next = PortSegment::Stage56(c_idx);
                    if self.segment_entry_clear(next, v_len) {
                        self.vehicles[idx].seg = next;
                        self.vehicles[idx].s = 0.0;
                    }
                }
                PortSegment::Stage56(c_idx) => {
                    let n56 = self.stage56_polys.len().max(1);
                    let active_c = self.stage56_rr_lane % n56;
                    if c_idx == active_c || !self.has_front_vehicle_on(PortSegment::Stage56(active_c)) {
                        if !self.stage67_polys.is_empty() {
                            let mut chosen = None;
                            for l67 in 0..self.stage67_polys.len() {
                                let br = PortSegment::Bridge56To67(c_idx, l67);
                                if self.segment_entry_clear(br, v_len)
                                    && self.segment_entry_clear(PortSegment::Stage67(l67), v_len)
                                {
                                    chosen = Some(l67);
                                    break;
                                }
                            }
                            if let Some(l67) = chosen {
                                self.vehicles[idx].seg = PortSegment::Bridge56To67(c_idx, l67);
                                self.vehicles[idx].s = 0.0;
                                if self.stage56_rr_rem <= 1 {
                                    self.stage56_rr_lane = (c_idx + 1) % n56;
                                    self.stage56_rr_rem = self.cfg.stage56_batch_size;
                                } else {
                                    self.stage56_rr_rem -= 1;
                                }
                            }
                        } else if let Some(b_idx) = self.choose_best_booth(pool_idx) {
                            let br = PortSegment::BridgeStageToBooth {
                                from_kind: 1,
                                from_idx: c_idx,
                                booth_idx: b_idx,
                            };
                            if self.segment_entry_clear(br, v_len) {
                                self.vehicles[idx].seg = br;
                                self.vehicles[idx].s = 0.0;
                                if self.stage56_rr_rem <= 1 {
                                    self.stage56_rr_lane = (c_idx + 1) % n56;
                                    self.stage56_rr_rem = self.cfg.stage56_batch_size;
                                } else {
                                    self.stage56_rr_rem -= 1;
                                }
                            }
                        }
                    }
                }
                PortSegment::Bridge56To67(_, l67) => {
                    let next = PortSegment::Stage67(l67);
                    if self.segment_entry_clear(next, v_len) {
                        self.vehicles[idx].seg = next;
                        self.vehicles[idx].s = 0.0;
                    }
                }
                PortSegment::Stage67(l67) => {
                    if let Some(b_idx) = self.choose_best_booth(pool_idx) {
                        let br = PortSegment::BridgeStageToBooth {
                            from_kind: 2,
                            from_idx: l67,
                            booth_idx: b_idx,
                        };
                        if self.segment_entry_clear(br, v_len) {
                            self.vehicles[idx].seg = br;
                            self.vehicles[idx].s = 0.0;
                        }
                    }
                }
                PortSegment::BridgeStageToBooth { booth_idx, .. } => {
                    let next = PortSegment::GateBooth(booth_idx);
                    if self.segment_entry_clear(next, v_len) {
                        self.vehicles[idx].seg = next;
                        self.vehicles[idx].s = 0.0;
                        self.vehicles[idx].gate_serviced = false;
                        self.vehicles[idx].gate_service_remaining =
                            self.sample_gate_service_time(booth_idx);
                    }
                }
                PortSegment::GateBooth(booth_idx) => {
                    // Leaving Gate Plaza -> route to best open compatible Berth (MB or LCM)!
                    if let Some((berth_idx, wait_idx)) =
                        self.choose_target_berth_and_wait(booth_idx, pool_idx, v_len)
                    {
                        self.vehicles[idx].seg = PortSegment::BridgeGateToBerth {
                            booth_idx,
                            berth_idx,
                            wait_idx,
                        };
                        self.vehicles[idx].s = 0.0;
                        self.vehicles[idx].target_berth = Some(berth_idx);
                        self.vehicles[idx].target_wait_lane = Some(wait_idx);
                    }
                }
                PortSegment::BridgeGateToBerth {
                    berth_idx,
                    wait_idx,
                    ..
                } => {
                    let next = PortSegment::BerthWaiting {
                        berth_idx,
                        wait_idx,
                    };
                    if self.segment_entry_clear(next, v_len) {
                        self.vehicles[idx].seg = next;
                        self.vehicles[idx].s = 0.0;
                    }
                }
                PortSegment::BerthWaiting {
                    berth_idx,
                    wait_idx,
                } => {
                    // Release into Green+Red ONLY if this berth's ship is Loading and has capacity!
                    if !self.berth_can_board(berth_idx) {
                        continue;
                    }
                    let n_wait = self.berths[berth_idx].waiting_polys.len().max(1);
                    let active_w = self.berths[berth_idx].rr_lane_idx % n_wait;
                    let active_seg = PortSegment::BerthWaiting {
                        berth_idx,
                        wait_idx: active_w,
                    };
                    if wait_idx != active_w && self.has_front_vehicle_on(active_seg) {
                        continue;
                    }
                    let n_entry = self.berths[berth_idx].entry_polys.len().max(1);
                    let entry_idx = self.berths[berth_idx].entry_rr_idx % n_entry;
                    let green_seg = PortSegment::BridgeBerthGreen {
                        berth_idx,
                        wait_idx,
                        entry_idx,
                    };
                    if self.segment_entry_clear(green_seg, v_len) {
                        self.vehicles[idx].seg = green_seg;
                        self.vehicles[idx].s = 0.0;
                        self.berths[berth_idx].entry_rr_idx = (entry_idx + 1) % n_entry;
                        if let Some(ship) = self.berths[berth_idx].active_ship.as_mut() {
                            ship.boarded_reserved += 1;
                        }
                        if self.berths[berth_idx].rr_batch_rem <= 1 {
                            self.berths[berth_idx].rr_lane_idx = (wait_idx + 1) % n_wait;
                            self.berths[berth_idx].rr_batch_rem =
                                self.berths[berth_idx].waiting_rr_batch_size;
                        } else {
                            self.berths[berth_idx].rr_batch_rem -= 1;
                        }
                    }
                }
                PortSegment::BridgeBerthGreen {
                    berth_idx,
                    entry_idx,
                    ..
                } => {
                    let next = PortSegment::BerthEntry {
                        berth_idx,
                        entry_idx,
                    };
                    if self.segment_entry_clear(next, v_len) {
                        self.vehicles[idx].seg = next;
                        self.vehicles[idx].s = 0.0;
                    }
                }
                PortSegment::BerthEntry { berth_idx, .. } => {
                    if let Some(ship) = self.berths[berth_idx].active_ship.as_mut() {
                        ship.boarded_completed += 1;
                    }
                    self.total_boarded += 1;
                    to_remove.push(idx);
                }
                PortSegment::BerthUnload {
                    berth_idx,
                    unload_idx,
                } => {
                    let target = self
                        .berth_unload_targets
                        .get(berth_idx)
                        .and_then(|r| r.get(unload_idx))
                        .cloned()
                        .unwrap_or(UnloadNextTarget::Despawn);
                    if target.bridge_poly().is_some() {
                        let br = PortSegment::BridgeUnloadToTarget {
                            berth_idx,
                            unload_idx,
                        };
                        if self.segment_entry_clear(br, v_len) {
                            self.vehicles[idx].seg = br;
                            self.vehicles[idx].s = 0.0;
                        }
                    } else if let Some((next_seg, merge_s)) = target.target_seg_and_s() {
                        if self.segment_merge_clear(next_seg, merge_s, v_len, idx) {
                            self.vehicles[idx].seg = next_seg;
                            self.vehicles[idx].s = merge_s;
                            any_unload_merged = true;
                        }
                    } else {
                        if let Some(ship) = self.berths[berth_idx].active_ship.as_mut() {
                            ship.unloaded_cleared += 1;
                        }
                        self.total_unloaded += 1;
                        to_remove.push(idx);
                    }
                }
                PortSegment::BridgeUnloadToTarget {
                    berth_idx,
                    unload_idx,
                } => {
                    let target = self
                        .berth_unload_targets
                        .get(berth_idx)
                        .and_then(|r| r.get(unload_idx))
                        .cloned()
                        .unwrap_or(UnloadNextTarget::Despawn);
                    if let Some((next_seg, merge_s)) = target.target_seg_and_s() {
                        if self.segment_merge_clear(next_seg, merge_s, v_len, idx) {
                            self.vehicles[idx].seg = next_seg;
                            self.vehicles[idx].s = merge_s;
                            any_unload_merged = true;
                        }
                    } else {
                        if let Some(ship) = self.berths[berth_idx].active_ship.as_mut() {
                            ship.unloaded_cleared += 1;
                        }
                        self.total_unloaded += 1;
                        to_remove.push(idx);
                    }
                }
                PortSegment::UnloadConnector(conn_idx) => {
                    let target = self
                        .connector_targets
                        .get(conn_idx)
                        .cloned()
                        .unwrap_or(UnloadNextTarget::Despawn);
                    if target.bridge_poly().is_some() {
                        let br = PortSegment::BridgeConnectorToTarget(conn_idx);
                        if self.segment_entry_clear(br, v_len) {
                            self.vehicles[idx].seg = br;
                            self.vehicles[idx].s = 0.0;
                        }
                    } else if let Some((next_seg, merge_s)) = target.target_seg_and_s() {
                        if self.segment_merge_clear(next_seg, merge_s, v_len, idx) {
                            self.vehicles[idx].seg = next_seg;
                            self.vehicles[idx].s = merge_s;
                            any_unload_merged = true;
                        }
                    } else {
                        if let Some(b_idx) = self.vehicles[idx].target_berth {
                            if let Some(ship) = self.berths[b_idx].active_ship.as_mut() {
                                ship.unloaded_cleared += 1;
                            }
                        }
                        self.total_unloaded += 1;
                        to_remove.push(idx);
                    }
                }
                PortSegment::BridgeConnectorToTarget(conn_idx) => {
                    let target = self
                        .connector_targets
                        .get(conn_idx)
                        .cloned()
                        .unwrap_or(UnloadNextTarget::Despawn);
                    if let Some((next_seg, merge_s)) = target.target_seg_and_s() {
                        if self.segment_merge_clear(next_seg, merge_s, v_len, idx) {
                            self.vehicles[idx].seg = next_seg;
                            self.vehicles[idx].s = merge_s;
                            any_unload_merged = true;
                        }
                    } else {
                        if let Some(b_idx) = self.vehicles[idx].target_berth {
                            if let Some(ship) = self.berths[b_idx].active_ship.as_mut() {
                                ship.unloaded_cleared += 1;
                            }
                        }
                        self.total_unloaded += 1;
                        to_remove.push(idx);
                    }
                }
                PortSegment::SharedUnloadExit(_) => {
                    if let Some(b_idx) = self.vehicles[idx].target_berth {
                        if let Some(ship) = self.berths[b_idx].active_ship.as_mut() {
                            ship.unloaded_cleared += 1;
                        }
                    }
                    self.total_unloaded += 1;
                    to_remove.push(idx);
                }
            }
        }

        if any_unload_merged {
            self.unload_merge_rr = self.unload_merge_rr.wrapping_add(1);
        }

        // Sort descending before swap_remove because rotated iteration order isn't monotonic!
        to_remove.sort_unstable();
        to_remove.dedup();
        for idx in to_remove.into_iter().rev() {
            self.vehicles.swap_remove(idx);
        }
    }

    fn has_front_vehicle_on(&self, seg: PortSegment) -> bool {
        let seg_len = match self.polyline_for_segment(seg) {
            Some(p) => p.total_len,
            None => return false,
        };
        self.vehicles
            .iter()
            .any(|v| v.seg == seg && v.s + 1.5 >= seg_len)
    }

    fn update_gate_barriers(&mut self, dt: f64) {
        let rate = 1.0 / self.cfg.barrier_anim_sec.max(0.15);
        for (b_idx, booth) in self.booths.iter_mut().enumerate() {
            let stop_s = booth.stop_s;
            let mut has_servicing = false;
            let mut has_passing = false;
            for v in &self.vehicles {
                if v.seg == PortSegment::GateBooth(b_idx) {
                    if !v.gate_serviced && v.s + 1.2 >= stop_s {
                        has_servicing = true;
                    } else if v.gate_serviced && v.s >= stop_s - 2.0 && v.s <= stop_s + 7.0 {
                        has_passing = true;
                    }
                }
            }

            let target_open = if !booth.is_open {
                0.0
            } else if self.gate_free_flow || has_passing {
                1.0
            } else {
                0.0
            };

            let diff = target_open - booth.open_fraction as f64;
            let step = (rate * dt).min(diff.abs());
            booth.open_fraction = (booth.open_fraction as f64 + diff.signum() * step)
                .clamp(0.0, 1.0) as f32;

            booth.lamp_color = if !booth.is_open {
                TrafficLightColor::Red
            } else if self.gate_free_flow || has_passing {
                TrafficLightColor::Green
            } else if has_servicing {
                TrafficLightColor::Yellow
            } else {
                TrafficLightColor::Red
            };
        }
    }

    /// Emits all 3D vehicle poses AND all 3D ship poses across every berth (for `TrafficVisualPool`).
    pub fn sample_poses(&self) -> Vec<TrafficVehiclePose> {
        let mut out = Vec::with_capacity(self.vehicles.len() + self.berths.len() * 2);

        // 1. Land vehicles
        for v in &self.vehicles {
            let Some(poly) = self.polyline_for_segment(v.seg) else {
                continue;
            };
            let Some(entry) = self.cfg.vehicle_pool.get(v.pool_idx) else {
                continue;
            };
            let (pos, dir) = poly.sample(v.s);
            // Driver's right perpendicular in Bevy (+X East, +Y Up, +Z South): (-dir.z, 0, dir.x)
            let rx_raw = -dir[2];
            let rz_raw = dir[0];
            let r_len = (rx_raw * rx_raw + rz_raw * rz_raw).sqrt().max(1e-6);
            let rx = rx_raw / r_len;
            let rz = rz_raw / r_len;

            let wx = pos[0] + rx * v.lateral_offset_m;
            let wz = pos[2] + rz * v.lateral_offset_m;
            let fwd_v = v.speed.max(2.0);
            let steer_x = dir[0] * fwd_v + rx * v.lateral_vel_mps;
            let steer_z = dir[2] * fwd_v + rz * v.lateral_vel_mps;
            let yaw_deg =
                steer_x.atan2(steer_z).to_degrees() as f32 + entry.rot_y_offset_deg as f32;
            let behavior = if v.speed < 0.35 {
                TrafficBehaviorState::WaitingSignal
            } else if v.lateral_offset_m.abs() > 0.35 {
                TrafficBehaviorState::Overtaking
            } else {
                TrafficBehaviorState::Cruising
            };
            out.push(TrafficVehiclePose {
                vehicle_id: v.id,
                model_path: entry.model_path.clone(),
                scale: entry.scale as f32,
                lane_source_idx: 0,
                x: wx as f32,
                y: pos[1] as f32,
                z: wz as f32,
                rot_y_deg: yaw_deg,
                fade_scale: v.opacity,
                speed_mps: v.speed as f32,
                behavior,
            });
        }

        // 2. 3D Ships across all berths
        for (b_idx, berth) in self.berths.iter().enumerate() {
            let push_ship = |ship: &ActiveShip,
                             poly: &LocalPolyline,
                             out: &mut Vec<TrafficVehiclePose>| {
                if ship.model_path.is_empty() {
                    return;
                }
                let (pos, dir) = poly.sample(ship.s);
                let route_heading = dir[0].atan2(dir[2]).to_degrees();
                let arrival_end_heading = berth
                    .arrival_poly
                    .as_ref()
                    .map(|p| {
                        let (_, d) = p.end_pos_dir();
                        d[0].atan2(d[2]).to_degrees()
                    })
                    .unwrap_or(route_heading);
                let dep_start_heading = berth
                    .departure_poly
                    .as_ref()
                    .map(|p| {
                        let (_, d) = p.start_pos_dir();
                        d[0].atan2(d[2]).to_degrees()
                    })
                    .unwrap_or(route_heading);
                let m_stage = match ship.phase {
                    VesselPhase::Arriving => VesselManeuverStage::Arriving,
                    VesselPhase::Departing => VesselManeuverStage::Departing,
                    _ => VesselManeuverStage::Docked,
                };
                let yaw_deg = compute_vessel_maneuver_yaw_deg(
                    m_stage,
                    ship.s,
                    poly.total_len,
                    route_heading,
                    arrival_end_heading,
                    dep_start_heading,
                    ship.rot_y_offset_deg,
                    ship.dock_rot_y_deg,
                    ship.departure_rot_y_deg,
                    ship.maneuver_distance_m,
                ) as f32;
                let ship_uid = PORT_VESSEL_ID_BASE
                    | (((b_idx as u64) & 0xFF) << 24)
                    | (ship.instance_id & 0x00FF_FFFF);
                out.push(TrafficVehiclePose {
                    vehicle_id: ship_uid,
                    model_path: ship.model_path.clone(),
                    scale: ship.scale as f32,
                    lane_source_idx: b_idx,
                    x: pos[0] as f32,
                    y: (pos[1] + ship.y_offset_m) as f32,
                    z: pos[2] as f32,
                    rot_y_deg: yaw_deg,
                    fade_scale: 1.0,
                    speed_mps: if matches!(
                        ship.phase,
                        VesselPhase::Arriving | VesselPhase::Departing
                    ) {
                        berth.vessel_speed_mps as f32
                    } else {
                        0.0
                    },
                    behavior: TrafficBehaviorState::Cruising,
                });
            };

            if let Some(ship) = &berth.active_ship {
                if let Some(poly) = berth.arrival_poly.as_ref() {
                    push_ship(ship, poly, &mut out);
                }
            }
            for ship in &berth.departing_ships {
                if let Some(poly) = berth.departure_poly.as_ref() {
                    push_ship(ship, poly, &mut out);
                }
            }
        }

        out
    }

    /// Emits 3D Boom Barrier poses for the Gate Plaza (reuses `sync_procedural_gate_barriers` directly!).
    pub fn sample_barrier_poses(&self) -> Vec<GateBarrierVisualPose> {
        if !self.cfg.show_3d_barriers {
            return Vec::new();
        }
        let sc = self.cfg.barrier_scale.clamp(0.05, 20.0);
        let effective_width = (self.cfg.barrier_width_m * sc).clamp(0.1, 200.0);
        let half_w = effective_width * 0.5;
        self.booths
            .iter()
            .map(|b| {
                let (pos, dir) = b.poly.sample(b.stop_s);
                // Right perpendicular in Bevy (+X right, +Z forward): right = (-dir.z, 0, dir.x)
                let rx = -dir[2];
                let rz = dir[0];
                let r_len = (rx * rx + rz * rz).sqrt().max(1e-6);
                let rx = rx / r_len;
                let rz = rz / r_len;
                let cab_pos = [
                    (pos[0] + rx * half_w) as f32,
                    pos[1] as f32,
                    (pos[2] + rz * half_w) as f32,
                ];
                let yaw_deg = dir[0].atan2(dir[2]).to_degrees() as f32;
                GateBarrierVisualPose {
                    booth_id: b.id,
                    booth_source_idx: b.source_idx,
                    name: b.name.clone(),
                    cabinet_pos: cab_pos,
                    yaw_deg,
                    open_fraction: b.open_fraction,
                    lamp_color: b.lamp_color,
                    is_booth_open: b.is_open,
                    arm_length_m: effective_width as f32,
                    scale: sc as f32,
                    style: self.cfg.barrier_style,
                    stop_center: [pos[0] as f32, pos[1] as f32, pos[2] as f32],
                }
            })
            .collect()
    }

    /// Returns live tactical status snapshot for the Play Panel UI.
    pub fn live_status(&self) -> TrafficPortLiveStatus {
        let mut z1 = 0;
        let mut z2 = 0;
        let mut z3 = 0;
        let mut z4 = 0;
        for v in &self.vehicles {
            match v.seg {
                PortSegment::Stage12(_)
                | PortSegment::Bridge12To23(_, _)
                | PortSegment::Stage23(_)
                | PortSegment::Bridge23To45(_, _)
                | PortSegment::Stage45(_)
                | PortSegment::Stage56(_)
                | PortSegment::Bridge56To67(_, _)
                | PortSegment::Stage67(_)
                | PortSegment::BridgeStageToBooth { .. } => z1 += 1,
                PortSegment::GateBooth(_) => z2 += 1,
                PortSegment::BridgeGateToBerth { .. }
                | PortSegment::BerthWaiting { .. }
                | PortSegment::BridgeBerthGreen { .. }
                | PortSegment::BerthEntry { .. } => z3 += 1,
                PortSegment::BerthUnload { .. }
                | PortSegment::BridgeUnloadToTarget { .. }
                | PortSegment::UnloadConnector(_)
                | PortSegment::BridgeConnectorToTarget(_)
                | PortSegment::SharedUnloadExit(_) => z4 += 1,
            }
        }

        let booths = self
            .booths
            .iter()
            .enumerate()
            .map(|(idx, b)| {
                let queued = self
                    .vehicles
                    .iter()
                    .filter(|v| v.seg == PortSegment::GateBooth(idx))
                    .count();
                GateBoothLiveInfo {
                    source_idx: b.source_idx,
                    name: b.name.clone(),
                    is_open: b.is_open,
                    queued_count: queued,
                    lamp_color: b.lamp_color,
                    open_fraction: b.open_fraction,
                }
            })
            .collect();

        let mut total_vessels_departed = 0;
        let berths = self
            .berths
            .iter()
            .enumerate()
            .map(|(b_idx, b)| {
                total_vessels_departed += b.vessels_departed;
                let (v_name, v_phase, is_unloading, unl_c, unl_t, brd_c, cap) =
                    if let Some(ship) = &b.active_ship {
                        (
                            ship.name.clone(),
                            ship.phase.label(),
                            ship.phase == VesselPhase::Unloading,
                            ship.unloaded_spawned,
                            ship.unload_target,
                            ship.boarded_completed,
                            ship.capacity,
                        )
                    } else {
                        (
                            "-".to_string(),
                            if self.weather_hold {
                                "Cuaca Buruk"
                            } else {
                                "Menunggu Kapal"
                            },
                            false,
                            0,
                            0,
                            0,
                            0,
                        )
                    };
                PortBerthLiveInfo {
                    source_idx: b.source_idx,
                    name: b.name.clone(),
                    category: b.category,
                    is_open: b.is_open,
                    waiting_count: self.count_berth_waiting_vehicles(b_idx),
                    boarding_in_transit: self.count_berth_green_red_vehicles(b_idx),
                    vessel_name: v_name,
                    vessel_phase: v_phase,
                    is_unloading,
                    unloaded_count: unl_c,
                    unload_target: unl_t,
                    boarded_count: brd_c,
                    vessel_capacity: cap,
                    vessels_departed: b.vessels_departed,
                }
            })
            .collect();

        TrafficPortLiveStatus {
            alert_status: self.alert_status,
            gate_condition: self.gate_condition,
            gate_free_flow: self.gate_free_flow,
            spawn_paused: self.spawn_paused,
            weather_hold: self.weather_hold,
            total_vehicles: self.vehicles.len(),
            zone1_vehicles: z1,
            zone2_vehicles: z2,
            zone3_vehicles: z3,
            zone4_vehicles: z4,
            total_boarded: self.total_boarded,
            total_unloaded: self.total_unloaded,
            total_vessels_departed,
            booths,
            berths,
        }
    }

    /// Returns static 3D boom barrier poses for edit-mode preview (before Play is pressed).
    pub fn sample_static_barrier_preview(
        cfg: &TrafficPortConfig,
        anchor: GeoAnchor,
    ) -> Vec<GateBarrierVisualPose> {
        if !cfg.show_3d_barriers {
            return Vec::new();
        }
        let clean = cfg.sanitized();
        let sc = clean.barrier_scale.clamp(0.05, 20.0);
        let effective_width = (clean.barrier_width_m * sc).clamp(0.1, 200.0);
        let half_w = effective_width * 0.5;
        clean
            .booth_lanes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.enabled)
            .filter_map(|(src_idx, b)| {
                let poly = LocalPolyline::from_geo(&b.geom, anchor)?;
                let stop_s = (poly.total_len * b.gate_pos_ratio.clamp(0.15, 0.85))
                    .clamp(1.0, (poly.total_len - 1.0).max(1.0));
                let (pos, dir) = poly.sample(stop_s);
                let rx = -dir[2];
                let rz = dir[0];
                let r_len = (rx * rx + rz * rz).sqrt().max(1e-6);
                let rx = rx / r_len;
                let rz = rz / r_len;
                Some(GateBarrierVisualPose {
                    booth_id: b.id,
                    booth_source_idx: src_idx,
                    name: b.name.clone(),
                    cabinet_pos: [
                        (pos[0] + rx * half_w) as f32,
                        pos[1] as f32,
                        (pos[2] + rz * half_w) as f32,
                    ],
                    yaw_deg: dir[0].atan2(dir[2]).to_degrees() as f32,
                    open_fraction: 0.0,
                    lamp_color: if b.initially_open {
                        TrafficLightColor::Green
                    } else {
                        TrafficLightColor::Red
                    },
                    is_booth_open: b.initially_open,
                    arm_length_m: effective_width as f32,
                    scale: sc as f32,
                    style: clean.barrier_style,
                    stop_center: [pos[0] as f32, pos[1] as f32, pos[2] as f32],
                })
            })
            .collect()
    }
}

/// Resolves an idle 3D pose at a berth's docking point so the user can visually calibrate
/// ship scale, docking rotation (`rot_y_offset_deg + dock_rot_y_deg`), and waterline height
/// (`y_offset_m`) right in the Plot Editor — matching `resolve_idle_boarding_vessel_pose`.
pub fn resolve_idle_port_vessel_pose(
    cfg: &TrafficPortConfig,
    anchor: GeoAnchor,
    berth_idx: usize,
    vessel_idx: usize,
    use_default_pool: bool,
) -> Option<TrafficVehiclePose> {
    let clean = cfg.sanitized();
    let berth = clean
        .berths
        .get(berth_idx)
        .filter(|b| b.vessel_arrival_geom.len() >= 2)
        .or_else(|| {
            if use_default_pool {
                clean.berths.iter().find(|b| b.vessel_arrival_geom.len() >= 2)
            } else {
                None
            }
        })?;
    let vessel = if use_default_pool {
        clean
            .default_vessel_pool
            .get(vessel_idx)
            .or_else(|| clean.default_vessel_pool.first())?
    } else {
        berth
            .vessel_pool
            .get(vessel_idx)
            .or_else(|| berth.vessel_pool.first())?
    };
    if vessel.model_path.is_empty() {
        return None;
    }
    let poly = LocalPolyline::from_geo(&berth.vessel_arrival_geom, anchor)?;
    let (pos, dir) = poly.end_pos_dir();
    let yaw_deg = dir[0].atan2(dir[2]).to_degrees()
        + vessel.rot_y_offset_deg
        + vessel.dock_rot_y_deg;
    Some(TrafficVehiclePose {
        vehicle_id: PORT_VESSEL_ID_BASE | 1,
        lane_source_idx: berth_idx,
        model_path: vessel.model_path.clone(),
        x: pos[0] as f32,
        y: (pos[1] + vessel.y_offset_m) as f32,
        z: pos[2] as f32,
        rot_y_deg: yaw_deg as f32,
        scale: vessel.scale as f32,
        fade_scale: 1.0,
        speed_mps: 0.0,
        behavior: TrafficBehaviorState::WaitingSignal,
    })
}

fn build_bridge_matrix(
    from: &[LocalPolyline],
    to: &[LocalPolyline],
    steps: usize,
) -> Vec<Vec<Option<LocalPolyline>>> {
    from.iter()
        .map(|f| {
            let (p0, t0) = f.end_pos_dir();
            to.iter()
                .map(|t| {
                    let (p3, t3) = t.start_pos_dir();
                    build_bezier_bridge(p0, t0, p3, t3, steps)
                })
                .collect()
        })
        .collect()
}

/// Compiles the directed Zone-4 unloading graph:
/// - Each `unload_connector_lanes[c]` connects to either the nearest `unload_exit_lanes[e]`
///   or another acyclic `unload_connector_lanes[other]` (T-junction projection along body or start).
/// - Each berth's `unload_lanes[u]` connects to the nearest `unload_connector_lanes[c]` (if any are drawn)
///   at its closest projected T-junction point, or falls back to the nearest `unload_exit_lanes[e]`.
fn compile_unload_routing_graph(
    berths: &[CompiledBerth],
    connectors: &[LocalPolyline],
    exits: &[LocalPolyline],
) -> (Vec<Vec<UnloadNextTarget>>, Vec<UnloadNextTarget>) {
    const DIRECT_SNAP_TOL_M: f64 = 1.5;

    let find_best_exit = |p: [f64; 3]| -> Option<(usize, f64, f64, [f64; 3], [f64; 3])> {
        let mut best: Option<(usize, f64, f64, [f64; 3], [f64; 3])> = None;
        for (e_idx, ep) in exits.iter().enumerate() {
            let (s_pos, s_dir) = ep.start_pos_dir();
            let d_start = dist3(p, s_pos);
            let (proj_s, d_proj, proj_pos, proj_dir) = ep.project_point(p);
            let max_s = (ep.total_len - 2.0).max(0.0);
            let (use_s, use_d, use_pos, use_dir) = if d_start <= d_proj + 3.0 || proj_s >= max_s {
                (0.0, d_start, s_pos, s_dir)
            } else {
                (proj_s.clamp(0.0, max_s), d_proj, proj_pos, proj_dir)
            };
            if best.map(|(_, _, bd, _, _)| use_d < bd).unwrap_or(true) {
                best = Some((e_idx, use_s, use_d, use_pos, use_dir));
            }
        }
        best
    };

    let find_best_connector =
        |p: [f64; 3], skip_idx: Option<usize>| -> Option<(usize, f64, f64, [f64; 3], [f64; 3])> {
            let mut best: Option<(usize, f64, f64, [f64; 3], [f64; 3])> = None;
            for (c_idx, cp) in connectors.iter().enumerate() {
                if skip_idx == Some(c_idx) {
                    continue;
                }
                let (s_pos, s_dir) = cp.start_pos_dir();
                let d_start = dist3(p, s_pos);
                let (proj_s, d_proj, proj_pos, proj_dir) = cp.project_point(p);
                let max_s = (cp.total_len - 1.5).max(0.0);
                // Avoid projecting onto the very dead-end of another connector unless it is super short
                if proj_s > max_s && d_start > d_proj + 6.0 {
                    continue;
                }
                let (use_s, use_d, use_pos, use_dir) = if d_start <= d_proj + 2.0 {
                    (0.0, d_start, s_pos, s_dir)
                } else {
                    (proj_s.clamp(0.0, max_s), d_proj, proj_pos, proj_dir)
                };
                if best.map(|(_, _, bd, _, _)| use_d < bd).unwrap_or(true) {
                    best = Some((c_idx, use_s, use_d, use_pos, use_dir));
                }
            }
            best
        };

    // 1. Resolve each connector's downstream target (preventing cycles!)
    let mut conn_next_idx: Vec<Option<usize>> = vec![None; connectors.len()];
    let mut connector_targets: Vec<UnloadNextTarget> = Vec::with_capacity(connectors.len());
    for (c_idx, cp) in connectors.iter().enumerate() {
        let (end_pos, end_dir) = cp.end_pos_dir();
        let best_exit = find_best_exit(end_pos);
        let best_conn = find_best_connector(end_pos, Some(c_idx));

        // Prefer chaining to another connector if it is strictly closer than any exit AND acyclic
        let pick_conn = if let Some((other_idx, _, d_conn, _, _)) = best_conn {
            let exit_d = best_exit.map(|x| x.2).unwrap_or(f64::INFINITY);
            let mut creates_cycle = false;
            let mut cur = Some(other_idx);
            let mut hops = 0;
            while let Some(k) = cur {
                if k == c_idx {
                    creates_cycle = true;
                    break;
                }
                if hops > connectors.len() {
                    creates_cycle = true;
                    break;
                }
                cur = conn_next_idx.get(k).copied().flatten();
                hops += 1;
            }
            !creates_cycle && d_conn + 1.0 < exit_d && (exits.is_empty() || d_conn <= 35.0)
        } else {
            false
        };

        if pick_conn {
            let (other_idx, merge_s, d_conn, tgt_pos, tgt_dir) = best_conn.unwrap();
            conn_next_idx[c_idx] = Some(other_idx);
            let bridge_poly = if d_conn > DIRECT_SNAP_TOL_M {
                build_bezier_bridge(end_pos, end_dir, tgt_pos, tgt_dir, 8)
            } else {
                None
            };
            connector_targets.push(UnloadNextTarget::Connector {
                conn_idx: other_idx,
                merge_s,
                bridge_poly,
            });
        } else if let Some((exit_idx, merge_s, d_exit, tgt_pos, tgt_dir)) = best_exit {
            let bridge_poly = if d_exit > DIRECT_SNAP_TOL_M {
                build_bezier_bridge(end_pos, end_dir, tgt_pos, tgt_dir, 8)
            } else {
                None
            };
            connector_targets.push(UnloadNextTarget::Exit {
                exit_idx,
                merge_s,
                bridge_poly,
            });
        } else {
            connector_targets.push(UnloadNextTarget::Despawn);
        }
    }

    // 2. Resolve each berth's unload lane downstream target
    let mut berth_unload_targets: Vec<Vec<UnloadNextTarget>> = Vec::with_capacity(berths.len());
    for berth in berths {
        let mut row = Vec::with_capacity(berth.unload_polys.len());
        for up in &berth.unload_polys {
            let (end_pos, end_dir) = up.end_pos_dir();
            let best_conn = find_best_connector(end_pos, None);
            let best_exit = find_best_exit(end_pos);

            let pick_conn = if let Some((_, _, d_conn, _, _)) = best_conn {
                let d_exit = best_exit.map(|x| x.2).unwrap_or(f64::INFINITY);
                exits.is_empty() || d_conn <= d_exit + 15.0
            } else {
                false
            };

            if pick_conn {
                let (conn_idx, merge_s, d_conn, tgt_pos, tgt_dir) = best_conn.unwrap();
                let bridge_poly = if d_conn > DIRECT_SNAP_TOL_M {
                    build_bezier_bridge(end_pos, end_dir, tgt_pos, tgt_dir, 8)
                } else {
                    None
                };
                row.push(UnloadNextTarget::Connector {
                    conn_idx,
                    merge_s,
                    bridge_poly,
                });
            } else if let Some((exit_idx, merge_s, d_exit, tgt_pos, tgt_dir)) = best_exit {
                let bridge_poly = if d_exit > DIRECT_SNAP_TOL_M {
                    build_bezier_bridge(end_pos, end_dir, tgt_pos, tgt_dir, 10)
                } else {
                    None
                };
                row.push(UnloadNextTarget::Exit {
                    exit_idx,
                    merge_s,
                    bridge_poly,
                });
            } else {
                row.push(UnloadNextTarget::Despawn);
            }
        }
        berth_unload_targets.push(row);
    }

    (berth_unload_targets, connector_targets)
}

/// Auto-snaps endpoints of a newly drawn unload/connector/exit polyline to nearby unload endpoints,
/// connector start/body/end points (T-junction snap!), or shared exit start points.
pub fn snap_port_unload_geom(
    cfg: &TrafficPortConfig,
    anchor: GeoAnchor,
    geom: &mut Vec<[f64; 3]>,
    snap_start: bool,
    snap_end: bool,
    snap_radius_m: f64,
) -> (bool, bool) {
    if geom.len() < 2 {
        return (false, false);
    }
    let clean = cfg.sanitized();
    let conn_polys: Vec<LocalPolyline> = clean
        .unload_connector_lanes
        .iter()
        .filter(|l| l.enabled)
        .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
        .collect();
    let exit_polys: Vec<LocalPolyline> = clean
        .unload_exit_lanes
        .iter()
        .filter(|l| l.enabled)
        .filter_map(|l| LocalPolyline::from_geo(&l.geom, anchor))
        .collect();

    let mut unload_end_pts: Vec<[f64; 3]> = Vec::new();
    for b in &clean.berths {
        for u in &b.unload_lanes {
            if let Some(last) = u.geom.last() {
                let l = anchor.lng_lat_alt_to_local(last[0], last[1], last[2]);
                unload_end_pts.push([l[0] as f64, l[1] as f64, l[2] as f64]);
            }
        }
    }

    let snap_point = |geo_pt: &mut [f64; 3], allow_unload_ends: bool, allow_exit_starts: bool| -> bool {
        let l = anchor.lng_lat_alt_to_local(geo_pt[0], geo_pt[1], geo_pt[2]);
        let p = [l[0] as f64, l[1] as f64, l[2] as f64];
        let mut best: Option<(f64, [f64; 3])> = None;

        if allow_unload_ends {
            for &ue in &unload_end_pts {
                let d = dist3(p, ue);
                if d <= snap_radius_m && best.map(|(bd, _)| d < bd).unwrap_or(true) {
                    best = Some((d, ue));
                }
            }
        }
        if allow_exit_starts {
            for ep in &exit_polys {
                let (sp, _) = ep.start_pos_dir();
                let d = dist3(p, sp);
                if d <= snap_radius_m && best.map(|(bd, _)| d < bd).unwrap_or(true) {
                    best = Some((d, sp));
                }
            }
        }
        for cp in &conn_polys {
            let (_, d, proj_pos, _) = cp.project_point(p);
            if d <= snap_radius_m && best.map(|(bd, _)| d < bd).unwrap_or(true) {
                best = Some((d, proj_pos));
            }
        }
        if let Some((_, snapped_local)) = best {
            let (lng, lat, alt) = anchor.local_to_lng_lat_alt([
                snapped_local[0] as f32,
                snapped_local[1] as f32,
                snapped_local[2] as f32,
            ]);
            *geo_pt = [lng, lat, alt];
            true
        } else {
            false
        }
    };

    let snapped_s = if snap_start {
        snap_point(&mut geom[0], true, false)
    } else {
        false
    };
    let last_idx = geom.len() - 1;
    let snapped_e = if snap_end {
        snap_point(&mut geom[last_idx], false, true)
    } else {
        false
    };
    (snapped_s, snapped_e)
}

/// Returns preview local-space polylines of auto-generated short transition curves & T-junction points
/// for Zone 4 unloading (berth unload -> collector -> shared exit) so the user can visually verify
/// every connection directly on the map.
pub fn preview_port_unload_connections(
    cfg: &TrafficPortConfig,
    anchor: GeoAnchor,
) -> Vec<Vec<[f32; 3]>> {
    let clean = cfg.sanitized();
    let rt = TrafficPortRuntime::new(&clean, anchor);
    let mut out = Vec::new();
    for row in &rt.berth_unload_targets {
        for t in row {
            if let Some(poly) = t.bridge_poly() {
                out.push(
                    poly.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
    for t in &rt.connector_targets {
        if let Some(poly) = t.bridge_poly() {
            out.push(
                poly.pts
                    .iter()
                    .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                    .collect(),
            );
        }
    }
    out
}
