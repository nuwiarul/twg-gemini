//! Ticket Gate & Toll Plaza Traffic Simulation (`traffic_gate`).
//!
//! Models Toll Plazas (*Gerbang Tol*) and Port Ticket Gates (*Gate Tiket Pelabuhan*) with:
//! - Optional approach lanes (`approach_lanes`) that auto-fan-out to the shortest open booth queue.
//! - Parallel booth lanes (`booth_lanes`), each with an animated procedural 3D Boom Barrier
//!   (*Palang Pintu*) + status lamp (Red / Yellow / Green), optional per-booth open/close state,
//!   per-booth service duration override, and per-booth vehicle-type filtering.
//! - Optional exit lanes (`exit_lanes`) that auto-merge vehicles leaving the booths.
//! - Two switchable traffic conditions — **Antrean Lancar** (`Smooth`) and **Antrean Macet**
//!   (`Congested`) — plus live per-booth open/close and **Free Flow** (all barriers raised)
//!   commands synced deterministically via WebSocket between Operator and Layar Besar.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::{
    geo::{GeoAnchor, haversine_distance_m},
    models::Anim,
    traffic_anim::{
        TrafficBehaviorState, TrafficLightColor, TrafficVehicleEntry, TrafficVehiclePose,
    },
};

pub const TRAFFIC_GATE_ANIM_TYPE: &str = "traffic_gate";

const FIXED_DT: f64 = 1.0 / 30.0;

// ---------------------------------------------------------------------------
// Enums, Presets & Deterministic Live Commands
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateTrafficCondition {
    /// Smooth flow: quick transactions, relaxed arrivals, short queues (0-2 vehicles/booth).
    #[default]
    Smooth,
    /// Congested flow: heavy arrivals and/or slower transactions causing long backed-up queues.
    Congested,
}

impl GateTrafficCondition {
    pub const ALL: &'static [Self] = &[Self::Smooth, Self::Congested];

    pub fn label(self) -> &'static str {
        match self {
            Self::Smooth => "Antrean Lancar",
            Self::Congested => "Antrean Macet",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Smooth => "LANCAR",
            Self::Congested => "MACET",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatePresetKind {
    /// Express toll plaza (fast tap e-Toll ~2-3s, higher cruise speed).
    #[default]
    TollGate,
    /// Ferry / seaport ticket gate (Ferizy scan & vehicle check ~4-12s, heavier mix).
    PortTicketGate,
}

impl GatePresetKind {
    pub const ALL: &'static [Self] = &[Self::TollGate, Self::PortTicketGate];

    pub fn label(self) -> &'static str {
        match self {
            Self::TollGate => "Gerbang Tol",
            Self::PortTicketGate => "Gate Pelabuhan",
        }
    }
}

/// Visual structure style for each 3D Ticket/Toll Gate booth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateBarrierStyle {
    /// Palang pintu 3D + boks motor + lampu status (tanpa atap / loket).
    #[default]
    NoRoof,
    /// Palang pintu 3D lengkap dengan atap kanopi gardu + boks loket tiket.
    WithRoofAndBooth,
}

impl GateBarrierStyle {
    pub const ALL: &'static [Self] = &[Self::NoRoof, Self::WithRoofAndBooth];

    pub fn label(self) -> &'static str {
        match self {
            Self::NoRoof => "Tanpa Atap",
            Self::WithRoofAndBooth => "Dengan Atap + Loket",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::NoRoof => "Tanpa Atap",
            Self::WithRoofAndBooth => "Atap + Boks Tiket",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PortConnectorMode {
    /// Jalur Pink dijaga tetap kosong (Delay System): kendaraan ditahan di Buffer Zone (Biru),
    /// lalu dilepas bergantian lewat Pink saat antrean di semua gardu aktif tinggal `<= trigger` mobil.
    #[default]
    KeepEmpty,
    /// Jalur Pink dapat diisi antrean penuh secara kontinu dari Gate Tiket hingga Buffer Zone.
    AllowQueue,
}

impl PortConnectorMode {
    pub const ALL: &'static [Self] = &[Self::KeepEmpty, Self::AllowQueue];

    pub fn label(self) -> &'static str {
        match self {
            Self::KeepEmpty => "Pink Kosong (Tahan Buffer)",
            Self::AllowQueue => "Pink Penuh (Bisa Antre)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::KeepEmpty => "PINK KOSONG",
            Self::AllowQueue => "PINK PENUH",
        }
    }
}

/// Live deterministic operator command for `Gate Tiket` (`traffic_gate`), synced to Layar Besar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GateLiveAction {
    /// Switch traffic condition live between `Smooth` (Lancar) and `Congested` (Macet).
    SetCondition { condition: GateTrafficCondition },
    /// Open or close a specific booth lane by its original index in `cfg.booth_lanes`.
    SetBoothOpen { booth_idx: usize, is_open: bool },
    /// Toggle emergency Free Flow (all open booths keep barriers raised without service stop).
    SetFreeFlow { active: bool },
    /// Pause or resume spawning new vehicles so existing queues can drain completely to zero.
    SetSpawnPaused { paused: bool },
    /// Switch Port Ticket Gate Pink connector policy live between KeepEmpty (Delay) and AllowQueue.
    SetPortConnectorMode { mode: PortConnectorMode },
}

// ---------------------------------------------------------------------------
// Encoded Lane Index Helpers (for RouteEditState / gizmo hit-testing)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GateLaneRef {
    Approach(usize),
    Booth(usize),
    Exit(usize),
    Buffer(usize),
    Connector(usize),
}

const GATE_LANE_STRIDE: usize = 1000;

impl GateLaneRef {
    pub fn encode(self) -> usize {
        match self {
            Self::Approach(i) => i,
            Self::Booth(i) => GATE_LANE_STRIDE + i,
            Self::Exit(i) => GATE_LANE_STRIDE * 2 + i,
            Self::Buffer(i) => GATE_LANE_STRIDE * 3 + i,
            Self::Connector(i) => GATE_LANE_STRIDE * 4 + i,
        }
    }

    pub fn decode(encoded: usize) -> Self {
        let bucket = encoded / GATE_LANE_STRIDE;
        let idx = encoded % GATE_LANE_STRIDE;
        match bucket {
            0 => Self::Approach(idx),
            1 => Self::Booth(idx),
            2 => Self::Exit(idx),
            3 => Self::Buffer(idx),
            _ => Self::Connector(idx),
        }
    }
}

// ---------------------------------------------------------------------------
// Serializable Config Types
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}

fn polyline_geo_length_m(geom: &[[f64; 3]]) -> f64 {
    if geom.len() < 2 {
        return 0.0;
    }
    geom.windows(2)
        .map(|w| haversine_distance_m(w[0][0], w[0][1], w[1][0], w[1][1]).max(0.01))
        .sum()
}

/// Simple directional polyline used for optional `approach_lanes` and `exit_lanes`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateSimpleLane {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub geom: Vec<[f64; 3]>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl GateSimpleLane {
    pub fn new(name: impl Into<String>, geom: Vec<[f64; 3]>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            geom,
            enabled: true,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.geom.len() >= 2 && polyline_geo_length_m(&self.geom) >= 1.5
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
}

/// One ticket/toll booth lane with an animated 3D boom barrier along its polyline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateBoothLane {
    #[serde(default = "Uuid::new_v4")]
    pub id: Uuid,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub geom: Vec<[f64; 3]>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Whether this booth is initially OPEN (`true`) or CLOSED/red (`false`) at `t = 0`.
    #[serde(default = "default_true")]
    pub initially_open: bool,
    /// Normalized position (`0.10..=0.90`) along `geom` where the stop line & 3D boom barrier sit.
    #[serde(default = "default_gate_pos_ratio")]
    pub gate_pos_ratio: f64,
    /// Optional per-booth transaction time override in seconds (e.g. simulate a slow/troubled booth).
    #[serde(default)]
    pub service_time_override_sec: Option<f64>,
    /// Optional subset of `model_path`s allowed in this booth. Empty = allow all vehicles in pool.
    #[serde(default)]
    pub allowed_model_paths: Vec<String>,
}

fn default_gate_pos_ratio() -> f64 {
    0.55
}

impl GateBoothLane {
    pub fn new(name: impl Into<String>, geom: Vec<[f64; 3]>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            geom,
            enabled: true,
            initially_open: true,
            gate_pos_ratio: default_gate_pos_ratio(),
            service_time_override_sec: None,
            allowed_model_paths: Vec::new(),
        }
    }

    pub fn is_valid(&self) -> bool {
        self.geom.len() >= 2 && polyline_geo_length_m(&self.geom) >= 3.0
    }

    pub fn sanitized(&self, fallback_idx: usize) -> Self {
        Self {
            id: if self.id.is_nil() {
                Uuid::new_v4()
            } else {
                self.id
            },
            name: if self.name.trim().is_empty() {
                format!("Gardu {}", fallback_idx + 1)
            } else {
                self.name.trim().to_string()
            },
            geom: self.geom.clone(),
            enabled: self.enabled,
            initially_open: self.initially_open,
            gate_pos_ratio: if self.gate_pos_ratio.is_finite() {
                self.gate_pos_ratio.clamp(0.10, 0.90)
            } else {
                default_gate_pos_ratio()
            },
            service_time_override_sec: self
                .service_time_override_sec
                .filter(|v| v.is_finite())
                .map(|v| v.clamp(0.4, 60.0)),
            allowed_model_paths: self
                .allowed_model_paths
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }
}

fn offset_polyline_laterally(
    geom: &[[f64; 3]],
    offset_m: f64,
    to_right: bool,
) -> Option<Vec<[f64; 3]>> {
    if geom.len() < 2 {
        return None;
    }
    let anchor = GeoAnchor::new(geom[0][0], geom[0][1]);
    let local_pts: Vec<[f64; 3]> = geom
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
        // Right-hand normal for forward `(fx, fz)` in XZ (Y-up) is `(-fz, fx)`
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
            if sl > 1e-4 {
                (sx / sl, sz / sl)
            } else {
                a
            }
        };
        let p = local_pts[i];
        let ox = p[0] + nx * dist;
        let oz = p[2] + nz * dist;
        let (lng, lat, alt) = anchor.local_to_lng_lat_alt([ox as f32, p[1] as f32, oz as f32]);
        out_geom.push([lng, lat, alt]);
    }
    Some(out_geom)
}

/// Duplicates a simple lane (e.g. Buffer Zone / Approach / Connector) laterally by `offset_m` meters.
pub fn build_parallel_simple_lane(
    source: &GateSimpleLane,
    offset_m: f64,
    to_right: bool,
    new_name: impl Into<String>,
) -> Option<GateSimpleLane> {
    let out_geom = offset_polyline_laterally(&source.geom, offset_m, to_right)?;
    let mut copy = source.clone();
    copy.id = Uuid::new_v4();
    copy.name = new_name.into();
    copy.geom = out_geom;
    Some(copy)
}

/// Duplicates a booth lane laterally by `offset_m` (meters) to create neat parallel toll/port lanes
/// in a single click! `to_right = true` offsets to the right of travel direction.
pub fn build_parallel_booth_lane(
    source: &GateBoothLane,
    offset_m: f64,
    to_right: bool,
    new_name: impl Into<String>,
) -> Option<GateBoothLane> {
    let out_geom = offset_polyline_laterally(&source.geom, offset_m, to_right)?;
    let mut copy = source.clone();
    copy.id = Uuid::new_v4();
    copy.name = new_name.into();
    copy.geom = out_geom;
    Some(copy)
}

/// Complete configuration for a `Gate Tiket` (`traffic_gate`) animation,
/// persisted inside `anim.data["traffic_gate"]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficGateConfig {
    #[serde(default)]
    pub preset: GatePresetKind,
    #[serde(default)]
    pub initial_condition: GateTrafficCondition,
    #[serde(default)]
    pub approach_lanes: Vec<GateSimpleLane>,
    /// Blue lanes (Port Ticket Gate): Buffer Zone holding area when booths are full or Pink is held empty.
    #[serde(default)]
    pub buffer_lanes: Vec<GateSimpleLane>,
    /// Pink lanes (Port Ticket Gate): Connector between Buffer Zone (Blue) and Gate Ticket (Red).
    #[serde(default)]
    pub connector_lanes: Vec<GateSimpleLane>,
    #[serde(default)]
    pub booth_lanes: Vec<GateBoothLane>,
    #[serde(default)]
    pub exit_lanes: Vec<GateSimpleLane>,
    #[serde(default)]
    pub vehicle_pool: Vec<TrafficVehicleEntry>,

    // --- Port Ticket Gate (Buffer Zone + Pink Connector Delay System) ---
    #[serde(default)]
    pub initial_port_connector_mode: PortConnectorMode,
    /// Number of vehicles released per Blue buffer lane before rotating to the next Blue lane.
    #[serde(default = "default_buffer_rr_batch_size")]
    pub buffer_rr_batch_size: u32,
    /// In `KeepEmpty` mode, Buffer Zone opens a release wave once every open Red booth has `<= this` vehicles.
    #[serde(default = "default_pink_empty_trigger_max_per_booth")]
    pub pink_empty_trigger_max_per_booth: u32,
    /// In `KeepEmpty` mode, each release wave dispatches enough vehicles to refill open Red booths up to this count.
    #[serde(default = "default_pink_empty_refill_target_per_booth")]
    pub pink_empty_refill_target_per_booth: u32,

    // --- Smooth Mode (Antrean Lancar) ---
    #[serde(default = "default_smooth_service_min")]
    pub smooth_service_min_sec: f64,
    #[serde(default = "default_smooth_service_max")]
    pub smooth_service_max_sec: f64,
    #[serde(default = "default_smooth_spawn_interval")]
    pub smooth_spawn_interval_sec: f64,

    // --- Congested Mode (Antrean Macet) ---
    #[serde(default = "default_congested_service_min")]
    pub congested_service_min_sec: f64,
    #[serde(default = "default_congested_service_max")]
    pub congested_service_max_sec: f64,
    #[serde(default = "default_congested_spawn_interval")]
    pub congested_spawn_interval_sec: f64,

    // --- 3D Boom Barrier Visuals ---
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

    // --- Speeds & Spacing ---
    #[serde(default = "default_approach_speed_mps")]
    pub approach_speed_mps: f64,
    #[serde(default = "default_gate_pass_speed_mps")]
    pub gate_pass_speed_mps: f64,
    #[serde(default = "default_exit_speed_mps")]
    pub exit_speed_mps: f64,
    #[serde(default = "default_min_safe_gap_m")]
    pub min_safe_gap_m: f64,

    /// Pre-fill long queues immediately at `t = 0` when `initial_condition == Congested`.
    #[serde(default = "default_true")]
    pub prefill_on_congested: bool,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

fn default_smooth_service_min() -> f64 {
    1.8
}
fn default_smooth_service_max() -> f64 {
    3.2
}
fn default_smooth_spawn_interval() -> f64 {
    2.4
}
fn default_congested_service_min() -> f64 {
    5.5
}
fn default_congested_service_max() -> f64 {
    10.5
}
fn default_congested_spawn_interval() -> f64 {
    0.75
}
fn default_barrier_scale() -> f64 {
    1.0
}
fn default_barrier_width_m() -> f64 {
    3.4
}
fn default_barrier_anim_sec() -> f64 {
    0.55
}
fn default_approach_speed_mps() -> f64 {
    9.5
}
fn default_gate_pass_speed_mps() -> f64 {
    6.5
}
fn default_exit_speed_mps() -> f64 {
    11.0
}
fn default_min_safe_gap_m() -> f64 {
    2.2
}
fn default_buffer_rr_batch_size() -> u32 {
    2
}
fn default_pink_empty_trigger_max_per_booth() -> u32 {
    1
}
fn default_pink_empty_refill_target_per_booth() -> u32 {
    4
}
fn default_seed() -> u64 {
    20_261_207
}

impl Default for TrafficGateConfig {
    fn default() -> Self {
        Self {
            preset: GatePresetKind::TollGate,
            initial_condition: GateTrafficCondition::Smooth,
            approach_lanes: Vec::new(),
            buffer_lanes: Vec::new(),
            connector_lanes: Vec::new(),
            booth_lanes: Vec::new(),
            exit_lanes: Vec::new(),
            vehicle_pool: Vec::new(),
            initial_port_connector_mode: PortConnectorMode::KeepEmpty,
            buffer_rr_batch_size: default_buffer_rr_batch_size(),
            pink_empty_trigger_max_per_booth: default_pink_empty_trigger_max_per_booth(),
            pink_empty_refill_target_per_booth: default_pink_empty_refill_target_per_booth(),
            smooth_service_min_sec: default_smooth_service_min(),
            smooth_service_max_sec: default_smooth_service_max(),
            smooth_spawn_interval_sec: default_smooth_spawn_interval(),
            congested_service_min_sec: default_congested_service_min(),
            congested_service_max_sec: default_congested_service_max(),
            congested_spawn_interval_sec: default_congested_spawn_interval(),
            show_3d_barriers: true,
            barrier_style: GateBarrierStyle::NoRoof,
            barrier_scale: default_barrier_scale(),
            barrier_width_m: default_barrier_width_m(),
            barrier_anim_sec: default_barrier_anim_sec(),
            approach_speed_mps: default_approach_speed_mps(),
            gate_pass_speed_mps: default_gate_pass_speed_mps(),
            exit_speed_mps: default_exit_speed_mps(),
            min_safe_gap_m: default_min_safe_gap_m(),
            prefill_on_congested: true,
            seed: default_seed(),
        }
    }
}

impl TrafficGateConfig {
    /// Applies recommended realistic defaults for either Toll Plaza or Port Ticket Gate.
    pub fn apply_preset(&mut self, preset: GatePresetKind) {
        self.preset = preset;
        match preset {
            GatePresetKind::TollGate => {
                self.smooth_service_min_sec = 1.8;
                self.smooth_service_max_sec = 3.2;
                self.smooth_spawn_interval_sec = 2.4;
                self.congested_service_min_sec = 5.5;
                self.congested_service_max_sec = 10.5;
                self.congested_spawn_interval_sec = 0.75;
                self.approach_speed_mps = 10.5;
                self.gate_pass_speed_mps = 7.0;
                self.exit_speed_mps = 12.5;
                self.barrier_anim_sec = 0.45;
            }
            GatePresetKind::PortTicketGate => {
                self.smooth_service_min_sec = 3.5;
                self.smooth_service_max_sec = 5.5;
                self.smooth_spawn_interval_sec = 3.2;
                self.congested_service_min_sec = 8.0;
                self.congested_service_max_sec = 14.0;
                self.congested_spawn_interval_sec = 0.9;
                self.approach_speed_mps = 8.0;
                self.gate_pass_speed_mps = 5.5;
                self.exit_speed_mps = 9.0;
                self.barrier_anim_sec = 0.65;
            }
        }
    }

    pub fn sanitized(&self) -> Self {
        let s_min = if self.smooth_service_min_sec.is_finite() {
            self.smooth_service_min_sec.clamp(0.3, 60.0)
        } else {
            default_smooth_service_min()
        };
        let s_max = if self.smooth_service_max_sec.is_finite() {
            self.smooth_service_max_sec.clamp(s_min, 60.0)
        } else {
            s_min.max(default_smooth_service_max())
        };
        let c_min = if self.congested_service_min_sec.is_finite() {
            self.congested_service_min_sec.clamp(0.3, 90.0)
        } else {
            default_congested_service_min()
        };
        let c_max = if self.congested_service_max_sec.is_finite() {
            self.congested_service_max_sec.clamp(c_min, 90.0)
        } else {
            c_min.max(default_congested_service_max())
        };

        Self {
            preset: self.preset,
            initial_condition: self.initial_condition,
            approach_lanes: self
                .approach_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Pendekat {}", i + 1)))
                .collect(),
            buffer_lanes: self
                .buffer_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Buffer {}", i + 1)))
                .collect(),
            connector_lanes: self
                .connector_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Penghubung {}", i + 1)))
                .collect(),
            booth_lanes: self
                .booth_lanes
                .iter()
                .enumerate()
                .map(|(i, b)| b.sanitized(i))
                .collect(),
            exit_lanes: self
                .exit_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Keluar {}", i + 1)))
                .collect(),
            vehicle_pool: self
                .vehicle_pool
                .iter()
                .map(TrafficVehicleEntry::sanitized)
                .filter(|v| !v.model_path.is_empty())
                .collect(),
            initial_port_connector_mode: self.initial_port_connector_mode,
            buffer_rr_batch_size: self.buffer_rr_batch_size.clamp(1, 12),
            pink_empty_trigger_max_per_booth: self.pink_empty_trigger_max_per_booth.clamp(0, 6),
            pink_empty_refill_target_per_booth: self
                .pink_empty_refill_target_per_booth
                .clamp(1, 16)
                .max(self.pink_empty_trigger_max_per_booth.clamp(0, 6) + 1),
            smooth_service_min_sec: s_min,
            smooth_service_max_sec: s_max,
            smooth_spawn_interval_sec: if self.smooth_spawn_interval_sec.is_finite() {
                self.smooth_spawn_interval_sec.clamp(0.25, 30.0)
            } else {
                default_smooth_spawn_interval()
            },
            congested_service_min_sec: c_min,
            congested_service_max_sec: c_max,
            congested_spawn_interval_sec: if self.congested_spawn_interval_sec.is_finite() {
                self.congested_spawn_interval_sec.clamp(0.25, 30.0)
            } else {
                default_congested_spawn_interval()
            },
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
            approach_speed_mps: if self.approach_speed_mps.is_finite() {
                self.approach_speed_mps.clamp(1.5, 45.0)
            } else {
                default_approach_speed_mps()
            },
            gate_pass_speed_mps: if self.gate_pass_speed_mps.is_finite() {
                self.gate_pass_speed_mps.clamp(1.5, 35.0)
            } else {
                default_gate_pass_speed_mps()
            },
            exit_speed_mps: if self.exit_speed_mps.is_finite() {
                self.exit_speed_mps.clamp(1.5, 50.0)
            } else {
                default_exit_speed_mps()
            },
            min_safe_gap_m: if self.min_safe_gap_m.is_finite() {
                self.min_safe_gap_m.clamp(0.8, 25.0)
            } else {
                default_min_safe_gap_m()
            },
            prefill_on_congested: self.prefill_on_congested,
            seed: if self.seed == 0 {
                default_seed()
            } else {
                self.seed
            },
        }
    }

    pub fn is_port_ticket_layout(&self) -> bool {
        self.preset == GatePresetKind::PortTicketGate
            || !self.buffer_lanes.is_empty()
            || !self.connector_lanes.is_empty()
    }

    pub fn has_playable_setup(&self) -> bool {
        let has_booth = self.booth_lanes.iter().any(|b| b.enabled && b.is_valid());
        has_booth && !self.vehicle_pool.is_empty()
    }

    pub fn missing_parts_labels(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.booth_lanes.iter().any(|b| b.enabled && b.is_valid()) {
            out.push("Minimal 1 Jalur Gardu aktif".to_string());
        }
        if self.vehicle_pool.is_empty() {
            out.push("Pool Model Kendaraan".to_string());
        }
        out
    }

    pub fn first_valid_geom(&self) -> Option<Vec<[f64; 3]>> {
        self.booth_lanes
            .iter()
            .find(|b| b.enabled && b.geom.len() >= 2)
            .or_else(|| self.booth_lanes.iter().find(|b| b.geom.len() >= 2))
            .map(|b| b.geom.clone())
            .or_else(|| {
                self.buffer_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
            .or_else(|| {
                self.connector_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
            .or_else(|| {
                self.approach_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
            .or_else(|| {
                self.exit_lanes
                    .iter()
                    .find(|l| l.geom.len() >= 2)
                    .map(|l| l.geom.clone())
            })
    }

    pub fn all_geoms(&self) -> Vec<&[[f64; 3]]> {
        let mut out = Vec::new();
        for l in &self.approach_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.buffer_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.connector_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for b in &self.booth_lanes {
            if b.geom.len() >= 2 {
                out.push(b.geom.as_slice());
            }
        }
        for l in &self.exit_lanes {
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
        (self.preset as u8).hash(&mut h);
        (self.initial_condition as u8).hash(&mut h);
        (self.initial_port_connector_mode as u8).hash(&mut h);
        self.buffer_rr_batch_size.hash(&mut h);
        self.pink_empty_trigger_max_per_booth.hash(&mut h);
        self.pink_empty_refill_target_per_booth.hash(&mut h);
        self.smooth_service_min_sec.to_bits().hash(&mut h);
        self.smooth_service_max_sec.to_bits().hash(&mut h);
        self.smooth_spawn_interval_sec.to_bits().hash(&mut h);
        self.congested_service_min_sec.to_bits().hash(&mut h);
        self.congested_service_max_sec.to_bits().hash(&mut h);
        self.congested_spawn_interval_sec.to_bits().hash(&mut h);
        self.show_3d_barriers.hash(&mut h);
        self.barrier_style.hash(&mut h);
        self.barrier_scale.to_bits().hash(&mut h);
        self.barrier_width_m.to_bits().hash(&mut h);
        self.barrier_anim_sec.to_bits().hash(&mut h);
        self.approach_speed_mps.to_bits().hash(&mut h);
        self.gate_pass_speed_mps.to_bits().hash(&mut h);
        self.exit_speed_mps.to_bits().hash(&mut h);
        self.min_safe_gap_m.to_bits().hash(&mut h);
        self.prefill_on_congested.hash(&mut h);
        self.seed.hash(&mut h);

        for list in [
            &self.approach_lanes,
            &self.buffer_lanes,
            &self.connector_lanes,
            &self.exit_lanes,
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
        self.booth_lanes.len().hash(&mut h);
        for b in &self.booth_lanes {
            b.id.hash(&mut h);
            b.enabled.hash(&mut h);
            b.initially_open.hash(&mut h);
            b.gate_pos_ratio.to_bits().hash(&mut h);
            b.service_time_override_sec.map(f64::to_bits).hash(&mut h);
            b.allowed_model_paths.hash(&mut h);
            b.geom.len().hash(&mut h);
            for pt in &b.geom {
                pt[0].to_bits().hash(&mut h);
                pt[1].to_bits().hash(&mut h);
                pt[2].to_bits().hash(&mut h);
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

pub fn is_traffic_gate_anim(anim: &Anim) -> bool {
    anim.anim_type.eq_ignore_ascii_case(TRAFFIC_GATE_ANIM_TYPE)
}

pub fn parse_traffic_gate_config(anim: &Anim) -> TrafficGateConfig {
    let mut cfg: TrafficGateConfig = anim
        .data
        .get("traffic_gate")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.booth_lanes.is_empty() && anim.geom.len() >= 2 {
        cfg.booth_lanes
            .push(GateBoothLane::new("Gardu 1", anim.geom.clone()));
    }
    cfg.sanitized()
}

pub fn write_traffic_gate_config(anim: &mut Anim, cfg: &TrafficGateConfig) {
    let clean = cfg.sanitized();
    anim.anim_type = TRAFFIC_GATE_ANIM_TYPE.to_string();
    anim.marker_id = None;
    if let Some(first) = clean.first_valid_geom() {
        anim.geom = first;
    } else {
        anim.geom.clear();
    }
    let mut obj = anim.data.as_object().cloned().unwrap_or_default();
    if let Ok(val) = serde_json::to_value(&clean) {
        obj.insert("traffic_gate".into(), val);
    }
    anim.data = serde_json::Value::Object(obj);
}

// ---------------------------------------------------------------------------
// 3D Boom Barrier Visual Pose & Live Runtime Status
// ---------------------------------------------------------------------------

/// Resolved 3D pose & live animation state of one procedural Boom Barrier (*Palang Pintu*).
#[derive(Debug, Clone)]
pub struct GateBarrierVisualPose {
    pub booth_id: Uuid,
    pub booth_source_idx: usize,
    pub name: String,
    /// World position `[x, y, z]` of the barrier cabinet base (placed neatly on the right side of the lane).
    pub cabinet_pos: [f32; 3],
    /// Road forward yaw in degrees (`atan2(fx, fz)`), so local `+Z` = forward, local `+X` = across lane to left.
    pub yaw_deg: f32,
    /// Barrier lift fraction `[0.0 = flat/closed ..= 1.0 = raised ~82° open]`.
    pub open_fraction: f32,
    /// Overhead indicator lamp color (Red = closed/stopped, Yellow = scanning ticket, Green = open/passing).
    pub lamp_color: TrafficLightColor,
    pub is_booth_open: bool,
    pub arm_length_m: f32,
    pub scale: f32,
    /// Visual structure style (`NoRoof` = barrier only, `WithRoofAndBooth` = canopy roof + ticket booth).
    pub style: GateBarrierStyle,
    /// Stop line world center `[x, y, z]` directly across the lane at the barrier.
    pub stop_center: [f32; 3],
}

#[derive(Debug, Clone)]
pub struct GateBoothLiveInfo {
    pub source_idx: usize,
    pub name: String,
    pub is_open: bool,
    pub queued_count: usize,
    pub lamp_color: TrafficLightColor,
    pub open_fraction: f32,
}

#[derive(Debug, Clone, Default)]
pub struct TrafficGateLiveStatus {
    pub condition: GateTrafficCondition,
    pub free_flow_active: bool,
    pub is_port_buffer_mode: bool,
    pub port_connector_mode: PortConnectorMode,
    pub buffer_release_wave_active: bool,
    pub buffer_queued_vehicles: usize,
    pub pink_vehicles: usize,
    pub total_vehicles: usize,
    pub queued_vehicles: usize,
    pub total_passed: u64,
    pub spawn_blocked_backpressure: bool,
    pub spawn_paused: bool,
    pub booths: Vec<GateBoothLiveInfo>,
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

    fn range_f64(&mut self, lo: f64, hi: f64) -> f64 {
        if hi <= lo {
            lo
        } else {
            lo + (hi - lo) * self.next_f64()
        }
    }
}

// ---------------------------------------------------------------------------
// Compiled Geometry & Smooth Bezier Fan-Out / Fan-In Bridges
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
}

fn build_smooth_bridge(from: &CompiledPoly, to: &CompiledPoly) -> Option<CompiledPoly> {
    let p0 = from.end_pt();
    let s3 = to.sample(0.0);
    let p3 = [s3.x, s3.y, s3.z];
    let dist = ((p3[0] - p0[0]).powi(2) + (p3[2] - p0[2]).powi(2)).sqrt();
    if dist < 0.25 {
        return None;
    }
    let (t0x, t0z) = from.end_tangent();
    let (t3x, t3z) = (s3.fx, s3.fz);
    let handle = (dist * 0.36).clamp(0.8, 22.0);
    let p1 = [p0[0] + t0x * handle, p0[1], p0[2] + t0z * handle];
    let p2 = [p3[0] - t3x * handle, p3[1], p3[2] - t3z * handle];

    let steps = ((dist / 2.2).ceil() as usize).clamp(6, 24);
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

fn build_barrier_pose(
    booth_id: Uuid,
    booth_source_idx: usize,
    name: String,
    poly: &CompiledPoly,
    gate_s: f64,
    width_m: f64,
    scale: f64,
    style: GateBarrierStyle,
    open_fraction: f32,
    lamp_color: TrafficLightColor,
    is_booth_open: bool,
) -> GateBarrierVisualPose {
    let sample = poly.sample(gate_s);
    // Right-hand normal of forward `(fx, fz)` in XZ (Y-up) is `(-fz, fx)`.
    // Place cabinet on the right edge of the lane so the boom arm spans `+X` (leftward across the lane).
    // Scale the effective width proportionally with `scale` so shrinking/enlarging `barrier_scale`
    // resizes the entire 3D gate barrier (cabinet, lamp, arm, lateral offset) uniformly!
    let sc = scale.clamp(0.05, 20.0);
    let effective_width = (width_m * sc).clamp(0.1, 200.0);
    let half_w = 0.5 * effective_width;
    let rx = -sample.fz;
    let rz = sample.fx;
    let cab_x = sample.x + rx * half_w;
    let cab_z = sample.z + rz * half_w;
    let yaw_deg = sample.fx.atan2(sample.fz).to_degrees() as f32;
    GateBarrierVisualPose {
        booth_id,
        booth_source_idx,
        name,
        cabinet_pos: [cab_x as f32, sample.y as f32, cab_z as f32],
        yaw_deg,
        open_fraction: open_fraction.clamp(0.0, 1.0),
        lamp_color,
        is_booth_open,
        arm_length_m: effective_width as f32,
        scale: sc as f32,
        style,
        stop_center: [sample.x as f32, sample.y as f32, sample.z as f32],
    }
}

/// Resolves idle 3D boom barrier poses for Plot Editor display (before playback starts).
pub fn resolve_idle_gate_barrier_poses(
    cfg: &TrafficGateConfig,
    anchor: GeoAnchor,
) -> Vec<GateBarrierVisualPose> {
    if !cfg.show_3d_barriers {
        return Vec::new();
    }
    let clean = cfg.sanitized();
    let mut out = Vec::new();
    for (idx, b) in clean.booth_lanes.iter().enumerate() {
        if !b.enabled || !b.is_valid() {
            continue;
        }
        let Some(poly) = CompiledPoly::from_geo(&b.geom, anchor) else {
            continue;
        };
        let gate_s = (poly.total_len * b.gate_pos_ratio).clamp(2.0, (poly.total_len - 1.5).max(2.0));
        let lamp = if b.initially_open {
            TrafficLightColor::Green
        } else {
            TrafficLightColor::Red
        };
        out.push(build_barrier_pose(
            b.id,
            idx,
            b.name.clone(),
            &poly,
            gate_s,
            clean.barrier_width_m,
            clean.barrier_scale,
            clean.barrier_style,
            0.0,
            lamp,
            b.initially_open,
        ));
    }
    out
}

/// Generates local-space preview curves for automatic upstream fan-out/fan-in and Booth->Exit fan-in.
pub fn preview_auto_gate_bridges(
    cfg: &TrafficGateConfig,
    anchor: GeoAnchor,
) -> (Vec<Vec<[f32; 3]>>, Vec<Vec<[f32; 3]>>) {
    let app: Vec<CompiledPoly> = cfg
        .approach_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();
    let buffers: Vec<CompiledPoly> = cfg
        .buffer_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();
    let connectors: Vec<CompiledPoly> = cfg
        .connector_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();
    let booths: Vec<CompiledPoly> = cfg
        .booth_lanes
        .iter()
        .filter(|b| b.enabled && b.is_valid())
        .filter_map(|b| CompiledPoly::from_geo(&b.geom, anchor))
        .collect();
    let exits: Vec<CompiledPoly> = cfg
        .exit_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();

    let push_bridges = |froms: &[CompiledPoly], tos: &[CompiledPoly], out: &mut Vec<Vec<[f32; 3]>>| {
        for a in froms {
            for b in tos {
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
    };

    let mut fan_out = Vec::new();
    if !buffers.is_empty() {
        push_bridges(&app, &buffers, &mut fan_out);
        if !connectors.is_empty() {
            push_bridges(&buffers, &connectors, &mut fan_out);
            push_bridges(&connectors, &booths, &mut fan_out);
        } else {
            push_bridges(&buffers, &booths, &mut fan_out);
        }
    } else if !connectors.is_empty() {
        push_bridges(&app, &connectors, &mut fan_out);
        push_bridges(&connectors, &booths, &mut fan_out);
    } else {
        push_bridges(&app, &booths, &mut fan_out);
    }

    let mut fan_in = Vec::new();
    push_bridges(&booths, &exits, &mut fan_in);
    (fan_out, fan_in)
}

// ---------------------------------------------------------------------------
// Simulation Runtime Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CompiledSimpleLane {
    source_idx: usize,
    poly: CompiledPoly,
    spawn_cooldown: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum BarrierCycleState {
    Closed,
    Processing { vehicle_id: u64, remaining_sec: f64 },
    Opening { vehicle_id: u64 },
    Passing { vehicle_id: u64 },
    Closing,
}

#[derive(Debug, Clone)]
struct CompiledBooth {
    id: Uuid,
    source_idx: usize,
    name: String,
    poly: CompiledPoly,
    gate_s: f64,
    initially_open: bool,
    is_open: bool,
    service_time_override_sec: Option<f64>,
    allowed_model_paths: Vec<String>,
    barrier_state: BarrierCycleState,
    open_fraction: f64,
    spawn_cooldown: f64,
    /// Latched `true` when downstream exit lane or connected Gate->Boarding link is full;
    /// keeps the boom barrier CLOSED until downstream queue clears!
    downstream_hold: bool,
}

impl CompiledBooth {
    fn allows_model(&self, model_path: &str) -> bool {
        self.allowed_model_paths.is_empty()
            || self.allowed_model_paths.iter().any(|p| p == model_path)
    }

    fn lamp_color(&self, free_flow: bool) -> TrafficLightColor {
        if !self.is_open || self.downstream_hold {
            return TrafficLightColor::Red;
        }
        if free_flow {
            return TrafficLightColor::Green;
        }
        match self.barrier_state {
            BarrierCycleState::Opening { .. } | BarrierCycleState::Passing { .. } => {
                TrafficLightColor::Green
            }
            BarrierCycleState::Processing { .. } => TrafficLightColor::Yellow,
            BarrierCycleState::Closed | BarrierCycleState::Closing => TrafficLightColor::Red,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GateVehicleStage {
    Approach { lane_idx: usize },
    BridgeApproachToBuffer { app_idx: usize, buf_idx: usize },
    Buffer { buf_idx: usize },
    BridgeBufferToConnector { buf_idx: usize, conn_idx: usize },
    Connector { conn_idx: usize },
    BridgeConnectorToBooth { conn_idx: usize, booth_idx: usize },
    BridgeBufferToBooth { buf_idx: usize, booth_idx: usize },
    BridgeApproachToConnector { app_idx: usize, conn_idx: usize },
    BridgeApproachToBooth { app_idx: usize, booth_idx: usize },
    Booth { booth_idx: usize },
    BridgeBoothToExit { booth_idx: usize, exit_idx: usize },
    Exit { exit_idx: usize },
}

#[derive(Debug, Clone)]
struct GateVehicle {
    id: u64,
    pool_idx: usize,
    stage: GateVehicleStage,
    s: f64,
    speed: f64,
    length_m: f64,
    /// `true` once cleared by the booth barrier so it continues smoothly past the barrier.
    cleared_gate: bool,
}

#[derive(Debug, Clone)]
pub struct ExternalGateExitVehicle {
    pub source_port_idx: usize,
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub overflow_s: f64,
}

/// Availability and booth vehicle-type filter snapshot for one target `Gate Tiket Pelabuhan`.
#[derive(Debug, Clone)]
pub struct GateExternalTargetState {
    pub gate_id: Uuid,
    /// Per-enabled-booth `allowed_model_paths` (`[]` = allow all models).
    pub booth_filters: Vec<Vec<String>>,
    /// Maximum incoming vehicle length (m) that fits at the start of the best approach/buffer lane
    /// (`max_min_rear - min_safe_gap_m`).
    pub free_for_len_m: f64,
    pub min_safe_gap_m: f64,
}

impl GateExternalTargetState {
    /// Returns:
    /// - `Some(true)` if at least one enabled booth explicitly filters for `model_path`
    /// - `Some(false)` if at least one enabled booth has an empty filter (accepts all models)
    /// - `None` if all enabled booths have non-empty filters that exclude `model_path`
    pub fn model_match(&self, model_path: &str) -> Option<bool> {
        if self.booth_filters.is_empty() {
            return Some(false);
        }
        let mut has_open = false;
        for allowed in &self.booth_filters {
            if allowed.iter().any(|p| p == model_path) {
                return Some(true);
            }
            if allowed.is_empty() {
                has_open = true;
            }
        }
        if has_open { Some(false) } else { None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GateExternalRouteDecision {
    TransferToGate(Uuid),
    HoldBackpressure,
    NoCompatibleGate,
}

pub fn check_external_gate_route(
    targets: &[GateExternalTargetState],
    model_path: &str,
    length_m: f64,
) -> GateExternalRouteDecision {
    let len = length_m.clamp(1.2, 24.0);
    let mut explicit_any = false;
    let mut open_any = false;
    for t in targets {
        match t.model_match(model_path) {
            Some(true) => explicit_any = true,
            Some(false) => open_any = true,
            None => {}
        }
    }
    if !explicit_any && !open_any {
        return GateExternalRouteDecision::NoCompatibleGate;
    }
    let want_explicit = explicit_any;
    let best = targets
        .iter()
        .filter(|t| t.model_match(model_path) == Some(want_explicit))
        .filter(|t| t.free_for_len_m >= len)
        .max_by(|a, b| {
            a.free_for_len_m
                .partial_cmp(&b.free_for_len_m)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    match best {
        Some(t) => GateExternalRouteDecision::TransferToGate(t.gate_id),
        None => GateExternalRouteDecision::HoldBackpressure,
    }
}

pub fn reserve_external_gate_route(
    targets: &mut [GateExternalTargetState],
    model_path: &str,
    length_m: f64,
) -> GateExternalRouteDecision {
    let decision = check_external_gate_route(targets, model_path, length_m);
    if let GateExternalRouteDecision::TransferToGate(gid) = decision
        && let Some(t) = targets.iter_mut().find(|t| t.gate_id == gid)
    {
        let len = length_m.clamp(1.2, 24.0);
        t.free_for_len_m = (t.free_for_len_m - (len + t.min_safe_gap_m)).max(-100.0);
    }
    decision
}

/// Deterministic fixed-timestep (30 Hz) engine for `Gate Tiket` (`traffic_gate`).
#[derive(Debug, Clone)]
pub struct TrafficGateSimEngine {
    cfg: TrafficGateConfig,
    approach_lanes: Vec<CompiledSimpleLane>,
    buffer_lanes: Vec<CompiledSimpleLane>,
    connector_lanes: Vec<CompiledSimpleLane>,
    booths: Vec<CompiledBooth>,
    exit_lanes: Vec<CompiledSimpleLane>,
    /// `app_idx * booths.len() + booth_idx` (classic TollGate)
    bridges_app_booth: Vec<Option<CompiledPoly>>,
    /// `app_idx * buffer_lanes.len() + buf_idx` (Orange -> Blue)
    bridges_app_buf: Vec<Option<CompiledPoly>>,
    /// `buf_idx * connector_lanes.len() + conn_idx` (Blue -> Pink)
    bridges_buf_conn: Vec<Option<CompiledPoly>>,
    /// `conn_idx * booths.len() + booth_idx` (Pink -> Red)
    bridges_conn_booth: Vec<Option<CompiledPoly>>,
    /// `buf_idx * booths.len() + booth_idx` (Blue -> Red fallback when no Pink drawn)
    bridges_buf_booth: Vec<Option<CompiledPoly>>,
    /// `app_idx * connector_lanes.len() + conn_idx` (Orange -> Pink fallback when no Blue drawn)
    bridges_app_conn: Vec<Option<CompiledPoly>>,
    /// `booth_idx * exit_lanes.len() + exit_idx`
    bridges_booth_exit: Vec<Option<CompiledPoly>>,

    vehicles: Vec<GateVehicle>,
    condition: GateTrafficCondition,
    free_flow_active: bool,
    port_connector_mode: PortConnectorMode,
    buffer_release_wave_active: bool,
    buffer_rr_lane: usize,
    buffer_rr_rem: u32,
    total_passed: u64,
    spawn_blocked_backpressure: bool,
    spawn_paused: bool,

    applied_events: Vec<(f64, GateLiveAction)>,
    next_event_cursor: usize,
    exit_merge_rr: usize,
    external_exit_sink: bool,
    external_exit_blocked_ports: Vec<bool>,
    external_gate_hold: bool,
    pending_exit_handoffs: Vec<ExternalGateExitVehicle>,
    external_spawn_feed: bool,

    rng: SplitMix64,
    next_vehicle_id: u64,
    sim_time: f64,
    render_alpha_sec: f64,
}

impl TrafficGateSimEngine {
    pub fn new(cfg: &TrafficGateConfig, anchor: GeoAnchor) -> Self {
        let clean = cfg.sanitized();

        let approach_lanes: Vec<CompiledSimpleLane> = clean
            .approach_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledSimpleLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.15 * i as f64,
                })
            })
            .collect();

        let buffer_lanes: Vec<CompiledSimpleLane> = clean
            .buffer_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledSimpleLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.18 * i as f64,
                })
            })
            .collect();

        let connector_lanes: Vec<CompiledSimpleLane> = clean
            .connector_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledSimpleLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.18 * i as f64,
                })
            })
            .collect();

        let booths: Vec<CompiledBooth> = clean
            .booth_lanes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.enabled && b.is_valid())
            .filter_map(|(i, b)| {
                let poly = CompiledPoly::from_geo(&b.geom, anchor)?;
                let gate_s =
                    (poly.total_len * b.gate_pos_ratio).clamp(2.0, (poly.total_len - 1.5).max(2.0));
                Some(CompiledBooth {
                    id: b.id,
                    source_idx: i,
                    name: b.name.clone(),
                    poly,
                    gate_s,
                    initially_open: b.initially_open,
                    is_open: b.initially_open,
                    service_time_override_sec: b.service_time_override_sec,
                    allowed_model_paths: b.allowed_model_paths.clone(),
                    barrier_state: BarrierCycleState::Closed,
                    open_fraction: 0.0,
                    spawn_cooldown: 0.25 * i as f64,
                    downstream_hold: false,
                })
            })
            .collect();

        let exit_lanes: Vec<CompiledSimpleLane> = clean
            .exit_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledSimpleLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.0,
                })
            })
            .collect();

        let mut bridges_app_booth = Vec::with_capacity(approach_lanes.len() * booths.len());
        for a in &approach_lanes {
            for b in &booths {
                bridges_app_booth.push(build_smooth_bridge(&a.poly, &b.poly));
            }
        }
        let mut bridges_app_buf = Vec::with_capacity(approach_lanes.len() * buffer_lanes.len());
        for a in &approach_lanes {
            for buf in &buffer_lanes {
                bridges_app_buf.push(build_smooth_bridge(&a.poly, &buf.poly));
            }
        }
        let mut bridges_buf_conn = Vec::with_capacity(buffer_lanes.len() * connector_lanes.len());
        for buf in &buffer_lanes {
            for c in &connector_lanes {
                bridges_buf_conn.push(build_smooth_bridge(&buf.poly, &c.poly));
            }
        }
        let mut bridges_conn_booth = Vec::with_capacity(connector_lanes.len() * booths.len());
        for c in &connector_lanes {
            for b in &booths {
                bridges_conn_booth.push(build_smooth_bridge(&c.poly, &b.poly));
            }
        }
        let mut bridges_buf_booth = Vec::with_capacity(buffer_lanes.len() * booths.len());
        for buf in &buffer_lanes {
            for b in &booths {
                bridges_buf_booth.push(build_smooth_bridge(&buf.poly, &b.poly));
            }
        }
        let mut bridges_app_conn = Vec::with_capacity(approach_lanes.len() * connector_lanes.len());
        for a in &approach_lanes {
            for c in &connector_lanes {
                bridges_app_conn.push(build_smooth_bridge(&a.poly, &c.poly));
            }
        }
        let mut bridges_booth_exit = Vec::with_capacity(booths.len() * exit_lanes.len());
        for b in &booths {
            for e in &exit_lanes {
                bridges_booth_exit.push(build_smooth_bridge(&b.poly, &e.poly));
            }
        }

        let initial_cond = clean.initial_condition;
        let initial_pink_mode = clean.initial_port_connector_mode;
        let initial_batch = clean.buffer_rr_batch_size.max(1);
        let mut engine = Self {
            rng: SplitMix64::new(clean.seed),
            cfg: clean,
            approach_lanes,
            buffer_lanes,
            connector_lanes,
            booths,
            exit_lanes,
            bridges_app_booth,
            bridges_app_buf,
            bridges_buf_conn,
            bridges_conn_booth,
            bridges_buf_booth,
            bridges_app_conn,
            bridges_booth_exit,
            vehicles: Vec::new(),
            condition: initial_cond,
            free_flow_active: false,
            port_connector_mode: initial_pink_mode,
            buffer_release_wave_active: initial_pink_mode == PortConnectorMode::AllowQueue
                || initial_cond == GateTrafficCondition::Smooth,
            buffer_rr_lane: 0,
            buffer_rr_rem: initial_batch,
            total_passed: 0,
            spawn_blocked_backpressure: false,
            spawn_paused: false,
            applied_events: Vec::new(),
            next_event_cursor: 0,
            exit_merge_rr: 0,
            external_exit_sink: false,
            external_exit_blocked_ports: Vec::new(),
            external_gate_hold: false,
            pending_exit_handoffs: Vec::new(),
            external_spawn_feed: false,
            next_vehicle_id: 1,
            sim_time: 0.0,
            render_alpha_sec: 0.0,
        };
        if engine.is_ready() {
            engine.seed_initial();
        }
        engine
    }

    pub fn set_external_exit_sink(
        &mut self,
        enabled: bool,
        blocked_ports: Vec<bool>,
        gate_hold: bool,
    ) {
        self.external_exit_sink = enabled;
        self.external_exit_blocked_ports = blocked_ports;
        self.external_gate_hold = gate_hold;
        if !enabled {
            self.pending_exit_handoffs.clear();
        }
    }

    fn is_external_port_blocked(&self, port_idx: usize) -> bool {
        self.external_exit_blocked_ports
            .get(port_idx)
            .copied()
            .unwrap_or(false)
    }

    pub fn take_exited_vehicles(&mut self) -> Vec<ExternalGateExitVehicle> {
        std::mem::take(&mut self.pending_exit_handoffs)
    }

    pub fn set_external_spawn_feed(&mut self, enabled: bool) {
        if enabled && !self.external_spawn_feed && self.sim_time == 0.0 {
            self.vehicles.retain(|v| {
                !matches!(
                    v.stage,
                    GateVehicleStage::Approach { .. }
                        | GateVehicleStage::BridgeApproachToBuffer { .. }
                        | GateVehicleStage::BridgeApproachToConnector { .. }
                        | GateVehicleStage::BridgeApproachToBooth { .. }
                )
            });
        }
        self.external_spawn_feed = enabled;
    }

    pub fn is_external_spawn_feed(&self) -> bool {
        self.external_spawn_feed
    }

    /// Returns `true` if at least one `approach_lane` (or fallback buffer/booth if no approach
    /// lanes exist) has enough physical space at its start to accept a vehicle of `length_m`.
    pub fn has_external_approach_space(&self, length_m: f64) -> bool {
        let len = length_m.clamp(1.2, 24.0);
        if !self.approach_lanes.is_empty() {
            return (0..self.approach_lanes.len())
                .any(|ai| self.approach_has_spawn_space(ai, len));
        }
        if !self.buffer_lanes.is_empty() {
            let gap = self.cfg.min_safe_gap_m;
            return (0..self.buffer_lanes.len()).any(|bi| {
                let mut min_rear = self.buffer_lanes[bi].poly.total_len;
                for v in &self.vehicles {
                    if v.stage == (GateVehicleStage::Buffer { buf_idx: bi }) {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_rear {
                            min_rear = r;
                        }
                    }
                }
                min_rear >= len + gap
            });
        }
        false
    }

    pub fn external_target_state(&self, gate_id: Uuid) -> GateExternalTargetState {
        let gap = self.cfg.min_safe_gap_m;
        let mut max_rear = 0.0_f64;
        let mut has_lane = false;
        if !self.approach_lanes.is_empty() {
            for ai in 0..self.approach_lanes.len() {
                has_lane = true;
                let mut min_r = self.approach_lanes[ai].poly.total_len;
                for v in &self.vehicles {
                    if v.stage == (GateVehicleStage::Approach { lane_idx: ai }) {
                        min_r = min_r.min(v.s - 0.5 * v.length_m);
                    }
                }
                max_rear = max_rear.max(min_r);
            }
        } else if !self.buffer_lanes.is_empty() {
            for bi in 0..self.buffer_lanes.len() {
                has_lane = true;
                let mut min_r = self.buffer_lanes[bi].poly.total_len;
                for v in &self.vehicles {
                    if v.stage == (GateVehicleStage::Buffer { buf_idx: bi }) {
                        min_r = min_r.min(v.s - 0.5 * v.length_m);
                    }
                }
                max_rear = max_rear.max(min_r);
            }
        }
        GateExternalTargetState {
            gate_id,
            booth_filters: self
                .booths
                .iter()
                .map(|b| b.allowed_model_paths.clone())
                .collect(),
            free_for_len_m: if has_lane { max_rear - gap } else { -1.0 },
            min_safe_gap_m: gap,
        }
    }

    /// Injects an externally arriving vehicle into the start of the best available `approach_lane`
    /// (Garis Oranye / Jalur Spawn), or falls back to `buffer_lanes` if no approach lanes exist.
    pub fn accept_external_approach_vehicle(
        &mut self,
        entry: &TrafficVehicleEntry,
        speed: f64,
        overflow_s: f64,
    ) -> bool {
        let len = entry.length_m.clamp(1.2, 24.0);
        let gap = self.cfg.min_safe_gap_m;
        let pool_idx = if let Some(idx) = self
            .cfg
            .vehicle_pool
            .iter()
            .position(|e| e.model_path == entry.model_path)
        {
            idx
        } else {
            self.cfg.vehicle_pool.push(entry.sanitized());
            self.cfg.vehicle_pool.len() - 1
        };

        if !self.approach_lanes.is_empty() {
            // Pick the approach lane with the largest clear rear distance at its start.
            let mut best: Option<(usize, f64)> = None;
            for ai in 0..self.approach_lanes.len() {
                if !self.approach_has_spawn_space(ai, len) {
                    continue;
                }
                let lane_len = self.approach_lanes[ai].poly.total_len;
                let mut min_rear = lane_len;
                for v in &self.vehicles {
                    if v.stage == (GateVehicleStage::Approach { lane_idx: ai }) {
                        min_rear = min_rear.min(v.s - 0.5 * v.length_m);
                    }
                }
                if best.is_none_or(|(_, b_rear)| min_rear > b_rear) {
                    best = Some((ai, min_rear));
                }
            }
            if let Some((ai, min_rear)) = best {
                let lane_len = self.approach_lanes[ai].poly.total_len;
                let init_s = (0.5 * len + overflow_s.max(0.0))
                    .min((min_rear - gap - 0.5 * len).max(0.5 * len))
                    .min(lane_len * 0.5);
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                self.vehicles.push(GateVehicle {
                    id,
                    pool_idx,
                    stage: GateVehicleStage::Approach { lane_idx: ai },
                    s: init_s,
                    speed: speed.clamp(1.0, self.cfg.approach_speed_mps.max(1.0)),
                    length_m: len,
                    cleared_gate: false,
                });
                return true;
            }
            return false;
        }

        if !self.buffer_lanes.is_empty() {
            let mut best: Option<(usize, f64)> = None;
            for bi in 0..self.buffer_lanes.len() {
                let lane_len = self.buffer_lanes[bi].poly.total_len;
                let mut min_rear = lane_len;
                for v in &self.vehicles {
                    if v.stage == (GateVehicleStage::Buffer { buf_idx: bi }) {
                        min_rear = min_rear.min(v.s - 0.5 * v.length_m);
                    }
                }
                if min_rear >= len + gap && best.is_none_or(|(_, b_rear)| min_rear > b_rear) {
                    best = Some((bi, min_rear));
                }
            }
            if let Some((bi, min_rear)) = best {
                let lane_len = self.buffer_lanes[bi].poly.total_len;
                let init_s = (0.5 * len + overflow_s.max(0.0))
                    .min((min_rear - gap - 0.5 * len).max(0.5 * len))
                    .min(lane_len * 0.5);
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                self.vehicles.push(GateVehicle {
                    id,
                    pool_idx,
                    stage: GateVehicleStage::Buffer { buf_idx: bi },
                    s: init_s,
                    speed: speed.clamp(1.0, self.cfg.approach_speed_mps.max(1.0)),
                    length_m: len,
                    cleared_gate: false,
                });
                return true;
            }
        }
        false
    }

    fn is_ready(&self) -> bool {
        !self.booths.is_empty() && !self.cfg.vehicle_pool.is_empty()
    }

    pub fn reset(&mut self) {
        self.vehicles.clear();
        self.condition = self.cfg.initial_condition;
        self.free_flow_active = false;
        self.port_connector_mode = self.cfg.initial_port_connector_mode;
        self.buffer_release_wave_active = self.port_connector_mode == PortConnectorMode::AllowQueue
            || self.condition == GateTrafficCondition::Smooth;
        self.buffer_rr_lane = 0;
        self.buffer_rr_rem = self.cfg.buffer_rr_batch_size.max(1);
        self.total_passed = 0;
        self.spawn_blocked_backpressure = false;
        self.spawn_paused = false;
        self.applied_events.clear();
        self.next_event_cursor = 0;
        self.exit_merge_rr = 0;
        self.pending_exit_handoffs.clear();
        self.rng = SplitMix64::new(self.cfg.seed);
        self.next_vehicle_id = 1;
        self.sim_time = 0.0;
        self.render_alpha_sec = 0.0;
        for (i, a) in self.approach_lanes.iter_mut().enumerate() {
            a.spawn_cooldown = 0.15 * i as f64;
        }
        for (i, buf) in self.buffer_lanes.iter_mut().enumerate() {
            buf.spawn_cooldown = 0.18 * i as f64;
        }
        for (i, conn) in self.connector_lanes.iter_mut().enumerate() {
            conn.spawn_cooldown = 0.18 * i as f64;
        }
        for (i, b) in self.booths.iter_mut().enumerate() {
            b.is_open = b.initially_open;
            b.barrier_state = BarrierCycleState::Closed;
            b.open_fraction = 0.0;
            b.spawn_cooldown = 0.25 * i as f64;
            b.downstream_hold = false;
        }
        if self.is_ready() {
            self.seed_initial();
        }
    }

    fn pick_pool_index_for_booth(&mut self, booth_idx: Option<usize>) -> usize {
        let pool = &self.cfg.vehicle_pool;
        if pool.len() <= 1 {
            return 0;
        }
        let eligible: Vec<usize> = match booth_idx {
            Some(bi) if !self.booths[bi].allowed_model_paths.is_empty() => pool
                .iter()
                .enumerate()
                .filter(|(_, e)| self.booths[bi].allows_model(&e.model_path))
                .map(|(i, _)| i)
                .collect(),
            _ => (0..pool.len()).collect(),
        };
        let list = if eligible.is_empty() {
            (0..pool.len()).collect()
        } else {
            eligible
        };
        let total_w: f64 = list
            .iter()
            .map(|&i| (pool[i].weight as f64).max(0.05))
            .sum();
        let mut r = self.rng.next_f64() * total_w;
        for &i in &list {
            r -= (pool[i].weight as f64).max(0.05);
            if r <= 0.0 {
                return i;
            }
        }
        *list.last().unwrap_or(&0)
    }

    fn seed_initial(&mut self) {
        let gap = self.cfg.min_safe_gap_m;
        if !self.buffer_lanes.is_empty() {
            self.seed_initial_port_buffer(gap);
            return;
        }
        if self.condition == GateTrafficCondition::Congested && self.cfg.prefill_on_congested {
            let n_app = self.approach_lanes.len();
            let n_booths = self.booths.len();
            let mut booth_tail_rear = vec![f64::INFINITY; n_booths];

            // 1. Fill every open booth neatly from its barrier backwards!
            for bi in 0..n_booths {
                if !self.booths[bi].is_open {
                    continue;
                }
                let has_inbound_bridge = (0..n_app)
                    .any(|ai| self.bridges_app_booth[ai * n_booths + bi].is_some());
                let stop_line = (self.booths[bi].gate_s - 1.0).max(0.5);
                let mut cursor_front = stop_line;
                booth_tail_rear[bi] = stop_line;
                for _ in 0..40 {
                    let pool_idx = self.pick_pool_index_for_booth(Some(bi));
                    let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                    let s = cursor_front - 0.5 * len;
                    let min_s = if has_inbound_bridge { 0.0 } else { 0.5 * len };
                    if s < min_s {
                        break;
                    }
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(GateVehicle {
                        id,
                        pool_idx,
                        stage: GateVehicleStage::Booth { booth_idx: bi },
                        s,
                        speed: 0.0,
                        length_m: len,
                        cleared_gate: false,
                    });
                    booth_tail_rear[bi] = s - 0.5 * len;
                    cursor_front = booth_tail_rear[bi] - gap;
                }
            }

            // 2. Continue filling backwards along the light-blue fan-out transition bridges
            //    (Approach -> Booth) so there is NO empty gap between booths and approach lanes!
            let mut approach_min_bridge_rear = vec![f64::INFINITY; n_app];
            if n_app > 0 {
                // Pair each open booth with its closest feeding approach lane
                let mut booth_feed_app: Vec<Option<usize>> = vec![None; n_booths];
                for bi in 0..n_booths {
                    if !self.booths[bi].is_open {
                        continue;
                    }
                    let b_start = self.booths[bi].poly.sample(0.0);
                    let best_ai = (0..n_app)
                        .filter(|&ai| self.bridges_app_booth[ai * n_booths + bi].is_some())
                        .min_by(|&a1, &a2| {
                            let p1 = self.approach_lanes[a1].poly.end_pt();
                            let p2 = self.approach_lanes[a2].poly.end_pt();
                            let d1 = (p1[0] - b_start.x).powi(2) + (p1[2] - b_start.z).powi(2);
                            let d2 = (p2[0] - b_start.x).powi(2) + (p2[2] - b_start.z).powi(2);
                            d1.partial_cmp(&d2).unwrap_or(std::cmp::Ordering::Equal)
                        });
                    booth_feed_app[bi] = best_ai;
                }

                // Round-robin fill bridges backwards from booth tail toward approach split so
                // parallel fan-out lanes fill evenly and stagger cleanly at the narrow throat.
                let mut bridge_cursors: Vec<Option<f64>> = (0..n_booths)
                    .map(|bi| {
                        let ai = booth_feed_app[bi]?;
                        let br = self.bridges_app_booth[ai * n_booths + bi].as_ref()?;
                        let tail_r = booth_tail_rear[bi];
                        let cf = (br.total_len + tail_r - gap).min(br.total_len);
                        if cf > 0.2 { Some(cf) } else { None }
                    })
                    .collect();

                for _round in 0..30 {
                    let mut placed_any = false;
                    for bi in 0..n_booths {
                        let Some(ai) = booth_feed_app[bi] else {
                            continue;
                        };
                        let Some(cursor_front) = bridge_cursors[bi] else {
                            continue;
                        };
                        let Some(br_len) = self.bridges_app_booth[ai * n_booths + bi]
                            .as_ref()
                            .map(|b| b.total_len)
                        else {
                            bridge_cursors[bi] = None;
                            continue;
                        };
                        let pool_idx = self.pick_pool_index_for_booth(Some(bi));
                        let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                        let s = cursor_front - 0.5 * len;
                        if s < 0.0 || s > br_len {
                            bridge_cursors[bi] = None;
                            continue;
                        }
                        if !self.bridge_pose_clear_of_siblings(ai, bi, s, len) {
                            bridge_cursors[bi] = None;
                            continue;
                        }
                        let id = self.next_vehicle_id;
                        self.next_vehicle_id += 1;
                        self.vehicles.push(GateVehicle {
                            id,
                            pool_idx,
                            stage: GateVehicleStage::BridgeApproachToBooth {
                                app_idx: ai,
                                booth_idx: bi,
                            },
                            s,
                            speed: 0.0,
                            length_m: len,
                            cleared_gate: false,
                        });
                        let rear = s - 0.5 * len;
                        if rear < approach_min_bridge_rear[ai] {
                            approach_min_bridge_rear[ai] = rear;
                        }
                        bridge_cursors[bi] = Some(rear - gap);
                        placed_any = true;
                    }
                    if !placed_any {
                        break;
                    }
                }
            }

            // 3. Fill approach lanes seamlessly right behind the bridge queue tail!
            for ai in 0..n_app {
                let app_len = self.approach_lanes[ai].poly.total_len;
                let mut cursor_front = if approach_min_bridge_rear[ai].is_finite() {
                    (app_len + approach_min_bridge_rear[ai] - gap).min(app_len)
                } else {
                    app_len
                };
                for _ in 0..40 {
                    let pool_idx = self.pick_pool_index_for_booth(None);
                    let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                    let s = cursor_front - 0.5 * len;
                    if s < 0.5 * len {
                        break;
                    }
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(GateVehicle {
                        id,
                        pool_idx,
                        stage: GateVehicleStage::Approach { lane_idx: ai },
                        s,
                        speed: 0.0,
                        length_m: len,
                        cleared_gate: false,
                    });
                    cursor_front = s - 0.5 * len - gap;
                }
            }
        } else {
            // Smooth mode: place 1 approaching car per open booth so the plaza immediately shows barrier lift!
            for bi in 0..self.booths.len() {
                if !self.booths[bi].is_open {
                    continue;
                }
                let stop_line = (self.booths[bi].gate_s - 1.0).max(0.5);
                let pool_idx = self.pick_pool_index_for_booth(Some(bi));
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                let start_s = (stop_line - 0.5 * len - 3.0 * (bi as f64)).max(0.5 * len);
                if start_s + 0.5 * len <= stop_line + 0.2 {
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(GateVehicle {
                        id,
                        pool_idx,
                        stage: GateVehicleStage::Booth { booth_idx: bi },
                        s: start_s,
                        speed: self.cfg.gate_pass_speed_mps * 0.5,
                        length_m: len,
                        cleared_gate: false,
                    });
                }
            }
        }
    }

    fn seed_initial_port_buffer(&mut self, gap: f64) {
        let n_booths = self.booths.len();
        let n_buf = self.buffer_lanes.len();
        let n_conn = self.connector_lanes.len();
        let n_app = self.approach_lanes.len();

        if self.condition == GateTrafficCondition::Congested && self.cfg.prefill_on_congested {
            // 1. Fill every open Red booth lane neatly from its barrier backwards.
            let mut booth_tail_rear = vec![f64::INFINITY; n_booths];
            for bi in 0..n_booths {
                if !self.booths[bi].is_open {
                    continue;
                }
                let stop_line = (self.booths[bi].gate_s - 1.0).max(0.5);
                let mut cursor_front = stop_line;
                booth_tail_rear[bi] = stop_line;
                for _ in 0..40 {
                    let pool_idx = self.pick_pool_index_for_booth(Some(bi));
                    let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                    let s = cursor_front - 0.5 * len;
                    if s < 0.5 * len {
                        break;
                    }
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(GateVehicle {
                        id,
                        pool_idx,
                        stage: GateVehicleStage::Booth { booth_idx: bi },
                        s,
                        speed: 0.0,
                        length_m: len,
                        cleared_gate: false,
                    });
                    booth_tail_rear[bi] = s - 0.5 * len;
                    cursor_front = booth_tail_rear[bi] - gap;
                }
            }

            // 2. If Pink starts in `AllowQueue` ("PINK: PENUH"), pre-fill Pink connectors too;
            //    if Pink starts in `KeepEmpty` ("PINK: KOSONG"), leave Pink 100% clear!
            if self.port_connector_mode == PortConnectorMode::AllowQueue && n_conn > 0 {
                for ci in 0..n_conn {
                    let c_len = self.connector_lanes[ci].poly.total_len;
                    let mut cursor_front = c_len;
                    for _ in 0..40 {
                        let pool_idx = self.pick_pool_index_for_booth(None);
                        let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                        let s = cursor_front - 0.5 * len;
                        if s < 0.5 * len {
                            break;
                        }
                        let id = self.next_vehicle_id;
                        self.next_vehicle_id += 1;
                        self.vehicles.push(GateVehicle {
                            id,
                            pool_idx,
                            stage: GateVehicleStage::Connector { conn_idx: ci },
                            s,
                            speed: 0.0,
                            length_m: len,
                            cleared_gate: false,
                        });
                        cursor_front = s - 0.5 * len - gap;
                    }
                }
            }

            // 3. Fill every Blue Buffer Zone lane cleanly backwards from its stop line!
            for bi in 0..n_buf {
                let buf_len = self.buffer_lanes[bi].poly.total_len;
                let mut cursor_front = buf_len;
                for _ in 0..40 {
                    let pool_idx = self.pick_pool_index_for_booth(None);
                    let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                    let s = cursor_front - 0.5 * len;
                    if s < 0.5 * len {
                        break;
                    }
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(GateVehicle {
                        id,
                        pool_idx,
                        stage: GateVehicleStage::Buffer { buf_idx: bi },
                        s,
                        speed: 0.0,
                        length_m: len,
                        cleared_gate: false,
                    });
                    cursor_front = s - 0.5 * len - gap;
                }
            }

            // 4. Fill Orange Approach lanes behind Blue Buffer Zone!
            for ai in 0..n_app {
                let app_len = self.approach_lanes[ai].poly.total_len;
                let mut cursor_front = app_len;
                for _ in 0..40 {
                    let pool_idx = self.pick_pool_index_for_booth(None);
                    let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                    let s = cursor_front - 0.5 * len;
                    if s < 0.5 * len {
                        break;
                    }
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(GateVehicle {
                        id,
                        pool_idx,
                        stage: GateVehicleStage::Approach { lane_idx: ai },
                        s,
                        speed: 0.0,
                        length_m: len,
                        cleared_gate: false,
                    });
                    cursor_front = s - 0.5 * len - gap;
                }
            }

            self.buffer_release_wave_active =
                self.port_connector_mode == PortConnectorMode::AllowQueue;
        } else {
            // Smooth mode: 1 car approaching each open Red booth; wave starts open so incoming cars
            // flow smoothly through Blue -> Pink -> Red unless Red backs up.
            for bi in 0..n_booths {
                if !self.booths[bi].is_open {
                    continue;
                }
                let stop_line = (self.booths[bi].gate_s - 1.0).max(0.5);
                let pool_idx = self.pick_pool_index_for_booth(Some(bi));
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                let start_s = (stop_line - 0.5 * len - 3.0 * (bi as f64)).max(0.5 * len);
                if start_s + 0.5 * len <= stop_line + 0.2 {
                    let id = self.next_vehicle_id;
                    self.next_vehicle_id += 1;
                    self.vehicles.push(GateVehicle {
                        id,
                        pool_idx,
                        stage: GateVehicleStage::Booth { booth_idx: bi },
                        s: start_s,
                        speed: self.cfg.gate_pass_speed_mps * 0.5,
                        length_m: len,
                        cleared_gate: false,
                    });
                }
            }
            self.buffer_release_wave_active = true;
        }
    }

    fn events_compatible(
        prev: &[(f64, GateLiveAction)],
        next: &[(f64, GateLiveAction)],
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

    pub fn advance_to(&mut self, target_elapsed_sec: f64, events: &[(f64, GateLiveAction)]) {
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
                GateLiveAction::SetCondition { condition } => {
                    self.condition = condition;
                }
                GateLiveAction::SetBoothOpen { booth_idx, is_open } => {
                    if let Some(b) = self.booths.iter_mut().find(|b| b.source_idx == booth_idx) {
                        b.is_open = is_open;
                        if !is_open && matches!(b.barrier_state, BarrierCycleState::Processing { .. })
                        {
                            b.barrier_state = BarrierCycleState::Closing;
                        }
                    }
                }
                GateLiveAction::SetFreeFlow { active } => {
                    self.free_flow_active = active;
                }
                GateLiveAction::SetSpawnPaused { paused } => {
                    self.spawn_paused = paused;
                }
                GateLiveAction::SetPortConnectorMode { mode } => {
                    self.port_connector_mode = mode;
                    match mode {
                        PortConnectorMode::AllowQueue => {
                            self.buffer_release_wave_active = true;
                        }
                        PortConnectorMode::KeepEmpty => {
                            // Immediately close release wave until Pink drains empty & open booths
                            // satisfy the trigger threshold!
                            self.buffer_release_wave_active = false;
                        }
                    }
                }
            }
        }
    }

    fn poly_for_stage(&self, stage: GateVehicleStage) -> Option<&CompiledPoly> {
        match stage {
            GateVehicleStage::Approach { lane_idx } => {
                self.approach_lanes.get(lane_idx).map(|l| &l.poly)
            }
            GateVehicleStage::BridgeApproachToBuffer { app_idx, buf_idx } => self
                .bridges_app_buf
                .get(app_idx * self.buffer_lanes.len() + buf_idx)
                .and_then(|o| o.as_ref()),
            GateVehicleStage::Buffer { buf_idx } => {
                self.buffer_lanes.get(buf_idx).map(|l| &l.poly)
            }
            GateVehicleStage::BridgeBufferToConnector { buf_idx, conn_idx } => self
                .bridges_buf_conn
                .get(buf_idx * self.connector_lanes.len() + conn_idx)
                .and_then(|o| o.as_ref()),
            GateVehicleStage::Connector { conn_idx } => {
                self.connector_lanes.get(conn_idx).map(|l| &l.poly)
            }
            GateVehicleStage::BridgeConnectorToBooth { conn_idx, booth_idx } => self
                .bridges_conn_booth
                .get(conn_idx * self.booths.len() + booth_idx)
                .and_then(|o| o.as_ref()),
            GateVehicleStage::BridgeBufferToBooth { buf_idx, booth_idx } => self
                .bridges_buf_booth
                .get(buf_idx * self.booths.len() + booth_idx)
                .and_then(|o| o.as_ref()),
            GateVehicleStage::BridgeApproachToConnector { app_idx, conn_idx } => self
                .bridges_app_conn
                .get(app_idx * self.connector_lanes.len() + conn_idx)
                .and_then(|o| o.as_ref()),
            GateVehicleStage::BridgeApproachToBooth { app_idx, booth_idx } => self
                .bridges_app_booth
                .get(app_idx * self.booths.len() + booth_idx)
                .and_then(|o| o.as_ref()),
            GateVehicleStage::Booth { booth_idx } => self.booths.get(booth_idx).map(|b| &b.poly),
            GateVehicleStage::BridgeBoothToExit { booth_idx, exit_idx } => self
                .bridges_booth_exit
                .get(booth_idx * self.exit_lanes.len() + exit_idx)
                .and_then(|o| o.as_ref()),
            GateVehicleStage::Exit { exit_idx } => self.exit_lanes.get(exit_idx).map(|l| &l.poly),
        }
    }

    fn active_spawn_interval_sec(&self) -> f64 {
        match self.condition {
            GateTrafficCondition::Smooth => self.cfg.smooth_spawn_interval_sec,
            GateTrafficCondition::Congested => self.cfg.congested_spawn_interval_sec,
        }
    }

    fn sample_service_time_sec(&mut self, booth_idx: usize) -> f64 {
        if let Some(ov) = self.booths[booth_idx].service_time_override_sec {
            return match self.condition {
                GateTrafficCondition::Smooth => ov,
                GateTrafficCondition::Congested => (ov * 1.65).min(60.0),
            };
        }
        match self.condition {
            GateTrafficCondition::Smooth => self
                .rng
                .range_f64(self.cfg.smooth_service_min_sec, self.cfg.smooth_service_max_sec),
            GateTrafficCondition::Congested => self.rng.range_f64(
                self.cfg.congested_service_min_sec,
                self.cfg.congested_service_max_sec,
            ),
        }
    }

    /// Checks 2D clearance between a candidate vehicle at `s` on `Bridge(app_idx -> booth_idx)`
    /// and any existing vehicle currently sitting on a sibling fan-out bridge from the same `app_idx`
    /// (prevents lateral fender clipping right at the narrow Y-split throat while allowing full
    /// parallel queuing once the fan-out curves separate).
    fn bridge_pose_clear_of_siblings(
        &self,
        app_idx: usize,
        booth_idx: usize,
        cand_s: f64,
        cand_len: f64,
    ) -> bool {
        let n_booths = self.booths.len();
        let Some(br) = self
            .bridges_app_booth
            .get(app_idx * n_booths + booth_idx)
            .and_then(|o| o.as_ref())
        else {
            return true;
        };
        let p_cand = br.sample(cand_s);
        let b_cand_start = self.booths[booth_idx].poly.sample(0.0);
        let gap = self.cfg.min_safe_gap_m;

        for v in &self.vehicles {
            let GateVehicleStage::BridgeApproachToBooth {
                app_idx: o_ai,
                booth_idx: o_bi,
            } = v.stage
            else {
                continue;
            };
            if o_ai != app_idx || o_bi == booth_idx {
                continue;
            }
            let Some(o_br) = self
                .bridges_app_booth
                .get(o_ai * n_booths + o_bi)
                .and_then(|o| o.as_ref())
            else {
                continue;
            };
            let p_other = o_br.sample(v.s);
            let b_other_start = self.booths[o_bi].poly.sample(0.0);
            let pair_sep = ((b_cand_start.x - b_other_start.x).powi(2)
                + (b_cand_start.z - b_other_start.z).powi(2))
            .sqrt();
            let lateral_clear = (pair_sep * 0.72).clamp(1.2, 2.25);

            let dx = p_other.x - p_cand.x;
            let dz = p_other.z - p_cand.z;
            let along = (dx * p_cand.fx + dz * p_cand.fz).abs();
            let across = (dx * (-p_cand.fz) + dz * p_cand.fx).abs();
            let min_along = 0.5 * (cand_len + v.length_m) + gap * 0.55;
            if across < lateral_clear && along < min_along {
                return false;
            }
        }
        true
    }

    /// Evaluates whether a vehicle arriving at the end of `Approach[app_idx]` can enter the
    /// fan-out corridor (`Bridge + Booth`) for `booth_idx`, returning `(queued_count, free_m)`.
    /// Unlike `booth_queue_metrics`, this includes the entire light-blue transition bridge length
    /// so vehicles naturally fill and queue along the transition curves during congestion.
    fn approach_to_booth_entry_metrics(
        &self,
        app_idx: usize,
        booth_idx: usize,
        incoming_len: f64,
    ) -> Option<(usize, f64)> {
        let b = self.booths.get(booth_idx)?;
        if !b.is_open {
            return None;
        }
        let n_booths = self.booths.len();
        let Some(br) = self
            .bridges_app_booth
            .get(app_idx * n_booths + booth_idx)
            .and_then(|o| o.as_ref())
        else {
            return self.booth_queue_metrics(booth_idx, incoming_len);
        };

        let gap = self.cfg.min_safe_gap_m;
        let br_len = br.total_len;
        let stop_s = (b.gate_s - 0.8).max(0.5);
        let mut min_corridor_rear = br_len + stop_s;
        let mut count = 0usize;
        let mut other_app_inbound = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Booth { booth_idx: bi } if bi == booth_idx => {
                    if !v.cleared_gate {
                        count += 1;
                    }
                    let r = br_len + (v.s - 0.5 * v.length_m);
                    if r < min_corridor_rear {
                        min_corridor_rear = r;
                    }
                }
                GateVehicleStage::BridgeApproachToBooth {
                    app_idx: ai,
                    booth_idx: bi,
                } if bi == booth_idx => {
                    count += 1;
                    if ai == app_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_corridor_rear {
                            min_corridor_rear = r;
                        }
                    } else {
                        other_app_inbound += v.length_m + gap;
                    }
                }
                _ => {}
            }
        }

        let free_m = min_corridor_rear - other_app_inbound;
        // Require enough room from the bridge start (`s = 0`) so the car's front half + safe gap
        // fits cleanly onto the bridge without overlapping the tail vehicle.
        let required_m = 0.65 * incoming_len + gap * 0.85;
        if free_m < required_m {
            return None;
        }
        // Prevent lateral fender clipping at the narrow Y-split mouth against sibling bridges.
        if !self.bridge_pose_clear_of_siblings(app_idx, booth_idx, 0.0, incoming_len) {
            return None;
        }
        Some((count, free_m))
    }

    fn best_booth_for_approach(
        &self,
        app_idx: usize,
        pool_idx: usize,
        veh_len: f64,
    ) -> Option<(usize, usize, f64)> {
        let model_path = self.cfg.vehicle_pool[pool_idx].model_path.as_str();
        let n_booths = self.booths.len();
        (0..n_booths)
            .filter(|&bi| self.booths[bi].allows_model(model_path))
            .filter_map(|bi| {
                let (q_cnt, free_m) =
                    self.approach_to_booth_entry_metrics(app_idx, bi, veh_len)?;
                Some((bi, q_cnt, free_m))
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
    }

    /// Computes `(queued_plus_inbound_count, free_tail_space_m)` for a booth lane's upstream section.
    fn booth_queue_metrics(&self, booth_idx: usize, incoming_len: f64) -> Option<(usize, f64)> {
        let b = self.booths.get(booth_idx)?;
        if !b.is_open {
            return None;
        }
        let gap = self.cfg.min_safe_gap_m;
        let stop_s = (b.gate_s - 0.8).max(0.5);
        let mut min_rear = stop_s;
        let mut count = 0usize;
        let mut inbound_len = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Booth { booth_idx: bi } if bi == booth_idx => {
                    if !v.cleared_gate {
                        count += 1;
                    }
                    let r = v.s - 0.5 * v.length_m;
                    if r < min_rear {
                        min_rear = r;
                    }
                }
                GateVehicleStage::BridgeApproachToBooth { booth_idx: bi, .. }
                    if bi == booth_idx =>
                {
                    count += 1;
                    inbound_len += v.length_m + gap;
                }
                _ => {}
            }
        }
        let free_m = min_rear - inbound_len;
        if free_m >= incoming_len + gap {
            Some((count, free_m))
        } else if count == 0 && stop_s >= 1.0 {
            Some((0, stop_s))
        } else {
            None
        }
    }

    fn approach_has_spawn_space(&self, app_idx: usize, incoming_len: f64) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        let lane_len = self.approach_lanes[app_idx].poly.total_len;
        let mut min_rear = lane_len;
        for v in &self.vehicles {
            if v.stage == (GateVehicleStage::Approach { lane_idx: app_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear >= incoming_len + gap
    }

    /// Checks whether a cleared vehicle leaving `booth_idx` can safely enter `Bridge(booth->exit)`
    /// (or directly `Exit[exit_idx]` if no bridge exists) without colliding at the converging exit merge.
    fn booth_to_exit_entry_space(
        &self,
        booth_idx: usize,
        exit_idx: usize,
        incoming_len: f64,
    ) -> Option<f64> {
        let gap = self.cfg.min_safe_gap_m;
        let n_exits = self.exit_lanes.len();
        let exit_len = self.exit_lanes.get(exit_idx)?.poly.total_len;
        let br_len_opt = self
            .bridges_booth_exit
            .get(booth_idx * n_exits + exit_idx)
            .and_then(|o| o.as_ref())
            .map(|b| b.total_len);

        let mut exit_min_rear = exit_len;
        let mut same_bridge_min_rear = br_len_opt.unwrap_or(0.0) + exit_len;
        let mut sibling_inbound_len = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Exit { exit_idx: ei } if ei == exit_idx => {
                    let r = v.s - 0.5 * v.length_m;
                    if r < exit_min_rear {
                        exit_min_rear = r;
                    }
                }
                GateVehicleStage::BridgeBoothToExit {
                    booth_idx: bi,
                    exit_idx: ei,
                } if ei == exit_idx => {
                    if bi == booth_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < same_bridge_min_rear {
                            same_bridge_min_rear = r;
                        }
                    } else {
                        sibling_inbound_len += v.length_m + gap;
                        // Zipper slot reservation: if a sibling booth's car is currently at the
                        // same remaining distance to the exit merge point (`br_len`), wait briefly
                        // so the two cars naturally stagger 1-by-1 instead of converging side-by-side!
                        if let Some(br_len) = br_len_opt {
                            let o_br_len = self
                                .bridges_booth_exit
                                .get(bi * n_exits + ei)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            let rem_other = o_br_len - v.s;
                            let slot_margin = 0.5 * (incoming_len + v.length_m) + gap * 0.9;
                            if (rem_other - br_len).abs() < slot_margin {
                                return None;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        if let Some(br_len) = br_len_opt {
            // Check both same-bridge rear clearance and combined (Bridge + Exit) capacity
            let combined_rear = same_bridge_min_rear.min(br_len + exit_min_rear - sibling_inbound_len);
            let required = 0.75 * incoming_len + gap * 0.9;
            if combined_rear >= required {
                Some(combined_rear)
            } else {
                None
            }
        } else {
            let free_m = exit_min_rear - sibling_inbound_len;
            if free_m >= incoming_len + gap {
                Some(free_m)
            } else {
                None
            }
        }
    }

    fn best_exit_for_booth(&self, booth_idx: usize, veh_len: f64) -> Option<(usize, f64)> {
        let n_exits = self.exit_lanes.len();
        (0..n_exits)
            .filter_map(|ei| Some((ei, self.booth_to_exit_entry_space(booth_idx, ei, veh_len)?)))
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    }

    fn buffer_min_rear_at_entry(&self, buf_idx: usize) -> f64 {
        let lane_len = self
            .buffer_lanes
            .get(buf_idx)
            .map(|l| l.poly.total_len)
            .unwrap_or(0.0);
        let mut min_rear = lane_len;
        for v in &self.vehicles {
            if v.stage == (GateVehicleStage::Buffer { buf_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear
    }

    fn connector_min_rear_at_entry(&self, conn_idx: usize) -> f64 {
        let lane_len = self
            .connector_lanes
            .get(conn_idx)
            .map(|l| l.poly.total_len)
            .unwrap_or(0.0);
        let mut min_rear = lane_len;
        for v in &self.vehicles {
            if v.stage == (GateVehicleStage::Connector { conn_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear
    }

    fn stage_entry_clear(&self, stage: GateVehicleStage, incoming_len: f64) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        let min_existing_rear = self
            .vehicles
            .iter()
            .filter(|v| v.stage == stage)
            .map(|v| v.s - 0.5 * v.length_m)
            .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        match min_existing_rear {
            None => true,
            Some(rear) => rear >= 0.5 * incoming_len + gap * 0.65,
        }
    }

    fn crossing_other_has_priority(
        p_v: PolySample,
        p_o: PolySample,
        rem_v: f64,
        rem_o: f64,
        v_id: u64,
        o_id: u64,
    ) -> (bool, f64) {
        let dx = p_o.x - p_v.x;
        let dz = p_o.z - p_v.z;
        let fwd_v = dx * p_v.fx + dz * p_v.fz;
        let fwd_o = (-dx) * p_o.fx + (-dz) * p_o.fz;
        let has_prio = if fwd_v > 0.15 && fwd_o <= 0.15 {
            true
        } else if fwd_v > 0.15 && fwd_o > 0.15 {
            rem_o < rem_v - 0.15 || ((rem_o - rem_v).abs() <= 0.15 && o_id < v_id)
        } else if fwd_v.abs() <= 0.15 && fwd_o.abs() <= 0.15 {
            o_id < v_id
        } else {
            false
        };
        (has_prio, fwd_v)
    }

    fn pink_inflight_count(&self) -> usize {
        self.vehicles
            .iter()
            .filter(|v| {
                matches!(
                    v.stage,
                    GateVehicleStage::BridgeBufferToConnector { .. }
                        | GateVehicleStage::Connector { .. }
                        | GateVehicleStage::BridgeConnectorToBooth { .. }
                        | GateVehicleStage::BridgeBufferToBooth { .. }
                )
            })
            .count()
    }

    fn booth_uncleared_on_booth(&self, booth_idx: usize) -> usize {
        self.vehicles
            .iter()
            .filter(|v| {
                v.stage == (GateVehicleStage::Booth { booth_idx }) && !v.cleared_gate
            })
            .count()
    }

    fn avg_pool_vehicle_len(&self) -> f64 {
        if self.cfg.vehicle_pool.is_empty() {
            return 4.8;
        }
        let mut w_sum = 0.0_f64;
        let mut len_sum = 0.0_f64;
        for e in &self.cfg.vehicle_pool {
            let w = (e.weight as f64).max(0.05);
            w_sum += w;
            len_sum += e.length_m.clamp(1.2, 24.0) * w;
        }
        if w_sum > 1e-6 { len_sum / w_sum } else { 4.8 }
    }

    /// Updates the Port Ticket Gate Buffer Zone release wave state (`KeepEmpty` vs `AllowQueue`).
    fn update_port_buffer_wave(&mut self) {
        if self.buffer_lanes.is_empty() {
            return;
        }
        if self.free_flow_active || self.port_connector_mode == PortConnectorMode::AllowQueue {
            self.buffer_release_wave_active = true;
            return;
        }

        // PortConnectorMode::KeepEmpty (Delay System):
        // Hold vehicles in Blue Buffer Zone while all open Red booths still have > trigger cars;
        // the moment ANY open Red booth drops to `<= eff_trigger` (default 1), immediately release
        // round-robin vehicles sized to refill the hungry booth(s) without waiting for other booths!
        let open_booths: Vec<usize> = (0..self.booths.len())
            .filter(|&bi| self.booths[bi].is_open)
            .collect();
        if open_booths.is_empty() {
            self.buffer_release_wave_active = false;
            return;
        }

        let pink_count = self.pink_inflight_count();
        let trigger_max = self.cfg.pink_empty_trigger_max_per_booth as usize;
        let refill_cfg = (self.cfg.pink_empty_refill_target_per_booth as usize)
            .max(trigger_max.saturating_add(1));
        let avg_len = self.avg_pool_vehicle_len();
        let slot_stride = (avg_len + self.cfg.min_safe_gap_m).max(3.0);

        let mut hungry_demand = 0usize;
        for &bi in &open_booths {
            let q_b = self.booth_uncleared_on_booth(bi);
            let stop_len = (self.booths[bi].gate_s - 0.9).max(1.0);
            // Leading car does not require a trailing gap in front of it; allow a slight
            // entry-straddle tolerance so realistic 15-25m booth lines aren't crushed to 1 car.
            let phys_cap = (((stop_len + self.cfg.min_safe_gap_m + 0.45 * avg_len) / slot_stride)
                .floor() as usize)
                .max(1);
            let eff_target = if self.connector_lanes.is_empty() {
                refill_cfg.min(phys_cap.max(2)).max(2)
            } else {
                refill_cfg.min(phys_cap).max(1)
            };
            // Always guarantee `eff_trigger < eff_target` so hitting the trigger yields demand > 0!
            let eff_trigger = trigger_max.min(eff_target.saturating_sub(1));
            if q_b <= eff_trigger {
                hungry_demand += eff_target.saturating_sub(q_b);
            }
        }

        self.buffer_release_wave_active = hungry_demand > 0 && pink_count < hungry_demand;
    }

    /// Returns the currently active Blue Buffer lane allowed to release next under stateful round-robin.
    /// Prefers lanes that actually have a vehicle near their exit (within 18m) so queued lanes never
    /// freeze waiting on a newly-spawned vehicle 80m upstream on another lane!
    fn active_buffer_rr_lane(&self) -> Option<usize> {
        let n_buf = self.buffer_lanes.len();
        if n_buf == 0 {
            return None;
        }
        if !self.free_flow_active
            && self.port_connector_mode == PortConnectorMode::KeepEmpty
            && !self.buffer_release_wave_active
        {
            return None;
        }
        let start = self.buffer_rr_lane % n_buf;
        // Pass 1: pick the active RR lane (or next non-stalled lane) with a vehicle within 18m of exit
        for step in 0..n_buf {
            let bi = (start + step) % n_buf;
            let lane_len = self.buffer_lanes[bi].poly.total_len;
            let near_exit = self.vehicles.iter().any(|v| {
                v.stage == (GateVehicleStage::Buffer { buf_idx: bi })
                    && (v.s + 0.5 * v.length_m) >= (lane_len - 18.0)
            });
            if near_exit {
                return Some(bi);
            }
        }
        // Pass 2: fallback to any non-empty Blue lane (closest car to its exit first)
        (0..n_buf)
            .filter_map(|step| {
                let bi = (start + step) % n_buf;
                let lane_len = self.buffer_lanes[bi].poly.total_len;
                let rem = self
                    .vehicles
                    .iter()
                    .filter(|v| v.stage == (GateVehicleStage::Buffer { buf_idx: bi }))
                    .map(|v| (lane_len - (v.s + 0.5 * v.length_m)).max(0.0))
                    .min_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal))?;
                Some((bi, rem))
            })
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(bi, _)| bi)
    }

    fn buffer_lane_has_release_turn(&self, buf_idx: usize) -> bool {
        if self.free_flow_active {
            return true;
        }
        if self.port_connector_mode == PortConnectorMode::KeepEmpty
            && !self.buffer_release_wave_active
        {
            return false;
        }
        self.active_buffer_rr_lane() == Some(buf_idx)
    }

    fn approach_to_buffer_entry_metrics(
        &self,
        app_idx: usize,
        buf_idx: usize,
        incoming_len: f64,
    ) -> Option<(usize, f64)> {
        let buf = self.buffer_lanes.get(buf_idx)?;
        let gap = self.cfg.min_safe_gap_m;
        let n_buf = self.buffer_lanes.len();
        let br_opt = self
            .bridges_app_buf
            .get(app_idx * n_buf + buf_idx)
            .and_then(|o| o.as_ref());
        let br_len = br_opt.map(|b| b.total_len).unwrap_or(0.0);
        let buf_len = buf.poly.total_len;

        let mut min_corridor_rear = br_len + buf_len;
        let mut count = 0usize;
        let mut other_app_inbound = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Buffer { buf_idx: bi } if bi == buf_idx => {
                    count += 1;
                    let r = br_len + (v.s - 0.5 * v.length_m);
                    if r < min_corridor_rear {
                        min_corridor_rear = r;
                    }
                }
                GateVehicleStage::BridgeApproachToBuffer {
                    app_idx: ai,
                    buf_idx: bi,
                } if bi == buf_idx => {
                    count += 1;
                    if ai == app_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_corridor_rear {
                            min_corridor_rear = r;
                        }
                    } else {
                        other_app_inbound += v.length_m + gap;
                        if let Some(br) = br_opt {
                            let o_br_len = self
                                .bridges_app_buf
                                .get(ai * n_buf + bi)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            let rem_other = o_br_len - v.s;
                            let slot_margin = 0.5 * (incoming_len + v.length_m) + gap * 0.85;
                            if (rem_other - br.total_len).abs() < slot_margin {
                                return None;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let free_m = min_corridor_rear - other_app_inbound;
        let required_m = if br_opt.is_some() {
            0.65 * incoming_len + gap * 0.85
        } else {
            incoming_len + gap
        };
        if free_m < required_m && count > 0 {
            return None;
        }
        // Prevent Y-split throat overlap at s=0 against vehicles on sibling/crossing Orange->Blue bridges
        if let Some(br) = br_opt {
            let p_cand = br.sample(0.0);
            let target_start = buf.poly.sample(0.0);
            for v in &self.vehicles {
                let GateVehicleStage::BridgeApproachToBuffer {
                    app_idx: o_ai,
                    buf_idx: o_bi,
                } = v.stage
                else {
                    continue;
                };
                if o_ai == app_idx && o_bi == buf_idx {
                    continue;
                }
                let Some(o_br) = self
                    .bridges_app_buf
                    .get(o_ai * n_buf + o_bi)
                    .and_then(|o| o.as_ref())
                else {
                    continue;
                };
                let p_o = o_br.sample(v.s);
                let lateral_clear = if o_bi == buf_idx {
                    2.45
                } else {
                    let o_start = self.buffer_lanes[o_bi].poly.sample(0.0);
                    let pair_sep = ((target_start.x - o_start.x).powi(2)
                        + (target_start.z - o_start.z).powi(2))
                    .sqrt();
                    (pair_sep * 0.72).clamp(1.4, 2.45)
                };
                let dx = p_o.x - p_cand.x;
                let dz = p_o.z - p_cand.z;
                let along = (dx * p_cand.fx + dz * p_cand.fz).abs();
                let across = (dx * (-p_cand.fz) + dz * p_cand.fx).abs();
                let min_along = 0.5 * (incoming_len + v.length_m) + gap * 0.7;
                if across < lateral_clear && along < min_along {
                    return None;
                }
            }
        }
        Some((count, free_m))
    }

    fn best_buffer_for_approach(&self, app_idx: usize, veh_len: f64) -> Option<(usize, usize, f64)> {
        let n_buf = self.buffer_lanes.len();
        (0..n_buf)
            .filter_map(|bi| {
                let (cnt, free_m) = self.approach_to_buffer_entry_metrics(app_idx, bi, veh_len)?;
                Some((bi, cnt, free_m))
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
    }

    fn buffer_to_connector_entry_metrics(
        &self,
        buf_idx: usize,
        conn_idx: usize,
        incoming_len: f64,
    ) -> Option<(usize, f64, f64)> {
        let conn = self.connector_lanes.get(conn_idx)?;
        let gap = self.cfg.min_safe_gap_m;
        let n_conn = self.connector_lanes.len();
        let br_opt = self
            .bridges_buf_conn
            .get(buf_idx * n_conn + conn_idx)
            .and_then(|o| o.as_ref());
        let br_len = br_opt.map(|b| b.total_len).unwrap_or(0.0);
        let conn_len = conn.poly.total_len;

        let mut min_corridor_rear = br_len + conn_len;
        let mut count = 0usize;
        let mut other_buf_inbound = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Connector { conn_idx: ci } if ci == conn_idx => {
                    count += 1;
                    let r = br_len + (v.s - 0.5 * v.length_m);
                    if r < min_corridor_rear {
                        min_corridor_rear = r;
                    }
                }
                GateVehicleStage::BridgeBufferToConnector {
                    buf_idx: bi,
                    conn_idx: ci,
                } if ci == conn_idx => {
                    count += 1;
                    if bi == buf_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_corridor_rear {
                            min_corridor_rear = r;
                        }
                    } else {
                        other_buf_inbound += v.length_m + gap;
                        if let Some(br) = br_opt {
                            let o_br_len = self
                                .bridges_buf_conn
                                .get(bi * n_conn + ci)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            let rem_other = o_br_len - v.s;
                            let slot_margin = 0.5 * (incoming_len + v.length_m) + gap * 0.9;
                            if (rem_other - br.total_len).abs() < slot_margin {
                                return None;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let free_m = min_corridor_rear - other_buf_inbound;
        let required_m = if br_opt.is_some() {
            0.70 * incoming_len + gap * 0.9
        } else {
            incoming_len + gap
        };
        if free_m < required_m && count > 0 {
            return None;
        }
        // Check 2D throat clearance against sibling/crossing Blue->Pink bridges
        if let Some(br) = br_opt {
            let p_cand = br.sample(0.0);
            let target_start = conn.poly.sample(0.0);
            for v in &self.vehicles {
                let GateVehicleStage::BridgeBufferToConnector {
                    buf_idx: o_bi,
                    conn_idx: o_ci,
                } = v.stage
                else {
                    continue;
                };
                if o_bi == buf_idx && o_ci == conn_idx {
                    continue;
                }
                let Some(o_br) = self
                    .bridges_buf_conn
                    .get(o_bi * n_conn + o_ci)
                    .and_then(|o| o.as_ref())
                else {
                    continue;
                };
                let p_o = o_br.sample(v.s);
                let lateral_clear = if o_ci == conn_idx {
                    2.4
                } else {
                    let o_start = self.connector_lanes[o_ci].poly.sample(0.0);
                    let pair_sep = ((target_start.x - o_start.x).powi(2)
                        + (target_start.z - o_start.z).powi(2))
                    .sqrt();
                    (pair_sep * 0.72).clamp(1.4, 2.4)
                };
                let dx = p_o.x - p_cand.x;
                let dz = p_o.z - p_cand.z;
                let along = (dx * p_cand.fx + dz * p_cand.fz).abs();
                let across = (dx * (-p_cand.fz) + dz * p_cand.fx).abs();
                if across < lateral_clear && along < 0.5 * (incoming_len + v.length_m) + gap * 0.65
                {
                    return None;
                }
            }
        }
        // Geometric proximity tie-breaker (end of Blue -> start of Pink)
        let b_end = self.buffer_lanes[buf_idx].poly.end_pt();
        let c_start = conn.poly.sample(0.0);
        let dist = ((b_end[0] - c_start.x).powi(2) + (b_end[2] - c_start.z).powi(2)).sqrt();
        Some((count, free_m, dist))
    }

    fn best_connector_for_buffer(
        &self,
        buf_idx: usize,
        veh_len: f64,
    ) -> Option<(usize, usize, f64)> {
        let n_conn = self.connector_lanes.len();
        (0..n_conn)
            .filter_map(|ci| {
                let (cnt, free_m, dist) =
                    self.buffer_to_connector_entry_metrics(buf_idx, ci, veh_len)?;
                Some((ci, cnt, free_m, dist))
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
            .map(|(ci, cnt, free_m, _)| (ci, cnt, free_m))
    }

    fn approach_to_connector_entry_metrics(
        &self,
        app_idx: usize,
        conn_idx: usize,
        incoming_len: f64,
    ) -> Option<(usize, f64)> {
        let conn = self.connector_lanes.get(conn_idx)?;
        let gap = self.cfg.min_safe_gap_m;
        let n_conn = self.connector_lanes.len();
        let br_opt = self
            .bridges_app_conn
            .get(app_idx * n_conn + conn_idx)
            .and_then(|o| o.as_ref());
        let br_len = br_opt.map(|b| b.total_len).unwrap_or(0.0);
        let conn_len = conn.poly.total_len;

        let mut min_corridor_rear = br_len + conn_len;
        let mut count = 0usize;
        let mut other_inbound = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Connector { conn_idx: ci } if ci == conn_idx => {
                    count += 1;
                    let r = br_len + (v.s - 0.5 * v.length_m);
                    if r < min_corridor_rear {
                        min_corridor_rear = r;
                    }
                }
                GateVehicleStage::BridgeApproachToConnector {
                    app_idx: ai,
                    conn_idx: ci,
                } if ci == conn_idx => {
                    count += 1;
                    if ai == app_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_corridor_rear {
                            min_corridor_rear = r;
                        }
                    } else {
                        other_inbound += v.length_m + gap;
                    }
                }
                _ => {}
            }
        }
        let free_m = min_corridor_rear - other_inbound;
        let required_m = if br_opt.is_some() {
            0.70 * incoming_len + gap * 0.9
        } else {
            incoming_len + gap
        };
        if free_m < required_m && count > 0 {
            None
        } else {
            Some((count, free_m))
        }
    }

    fn best_connector_for_approach(
        &self,
        app_idx: usize,
        veh_len: f64,
    ) -> Option<(usize, usize, f64)> {
        let n_conn = self.connector_lanes.len();
        (0..n_conn)
            .filter_map(|ci| {
                let (cnt, free_m) =
                    self.approach_to_connector_entry_metrics(app_idx, ci, veh_len)?;
                Some((ci, cnt, free_m))
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
    }

    fn connector_to_booth_entry_metrics(
        &self,
        conn_idx: usize,
        booth_idx: usize,
        incoming_len: f64,
    ) -> Option<(usize, f64, f64)> {
        let b = self.booths.get(booth_idx)?;
        if !b.is_open {
            return None;
        }
        let n_booths = self.booths.len();
        let br_opt = self
            .bridges_conn_booth
            .get(conn_idx * n_booths + booth_idx)
            .and_then(|o| o.as_ref());
        let gap = self.cfg.min_safe_gap_m;
        let br_len = br_opt.map(|br| br.total_len).unwrap_or(0.0);
        let stop_s = (b.gate_s - 0.8).max(0.5);

        let mut min_corridor_rear = br_len + stop_s;
        let mut count = 0usize;
        let mut other_inbound = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Booth { booth_idx: bi } if bi == booth_idx => {
                    if !v.cleared_gate {
                        count += 1;
                    }
                    let r = br_len + (v.s - 0.5 * v.length_m);
                    if r < min_corridor_rear {
                        min_corridor_rear = r;
                    }
                }
                GateVehicleStage::BridgeConnectorToBooth {
                    conn_idx: ci,
                    booth_idx: bi,
                } if bi == booth_idx => {
                    count += 1;
                    if ci == conn_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_corridor_rear {
                            min_corridor_rear = r;
                        }
                    } else {
                        other_inbound += v.length_m + gap;
                        if let Some(br) = br_opt {
                            let o_br_len = self
                                .bridges_conn_booth
                                .get(ci * n_booths + bi)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            let rem_other = o_br_len - v.s;
                            let slot_margin = 0.5 * (incoming_len + v.length_m) + gap * 0.9;
                            if (rem_other - br.total_len).abs() < slot_margin {
                                return None;
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        let free_m = min_corridor_rear - other_inbound;
        let required_m = if br_opt.is_some() {
            0.65 * incoming_len + gap * 0.85
        } else {
            incoming_len + gap
        };
        // Never reject an EMPTY open Red booth (count == 0) just because a long bus exceeds a short booth's stop_s!
        if free_m < required_m && count > 0 {
            return None;
        }
        // Prevent Y-split throat overlap at s=0 against sibling/crossing Pink->Red bridges
        if let Some(br) = br_opt {
            let p_cand = br.sample(0.0);
            let target_start = b.poly.sample(0.0);
            for v in &self.vehicles {
                let GateVehicleStage::BridgeConnectorToBooth {
                    conn_idx: o_ci,
                    booth_idx: o_bi,
                } = v.stage
                else {
                    continue;
                };
                if o_ci == conn_idx && o_bi == booth_idx {
                    continue;
                }
                let Some(o_br) = self
                    .bridges_conn_booth
                    .get(o_ci * n_booths + o_bi)
                    .and_then(|o| o.as_ref())
                else {
                    continue;
                };
                let p_o = o_br.sample(v.s);
                let lateral_clear = if o_bi == booth_idx {
                    2.4
                } else {
                    let o_start = self.booths[o_bi].poly.sample(0.0);
                    let pair_sep = ((target_start.x - o_start.x).powi(2)
                        + (target_start.z - o_start.z).powi(2))
                    .sqrt();
                    (pair_sep * 0.72).clamp(1.4, 2.4)
                };
                let dx = p_o.x - p_cand.x;
                let dz = p_o.z - p_cand.z;
                let along = (dx * p_cand.fx + dz * p_cand.fz).abs();
                let across = (dx * (-p_cand.fz) + dz * p_cand.fx).abs();
                if across < lateral_clear && along < 0.5 * (incoming_len + v.length_m) + gap * 0.65
                {
                    return None;
                }
            }
        }
        let c_end = self.connector_lanes[conn_idx].poly.end_pt();
        let b_start = b.poly.sample(0.0);
        let dist = ((c_end[0] - b_start.x).powi(2) + (c_end[2] - b_start.z).powi(2)).sqrt();
        Some((count, free_m, dist))
    }

    fn best_booth_for_connector(
        &self,
        conn_idx: usize,
        pool_idx: usize,
        veh_len: f64,
    ) -> Option<(usize, usize, f64)> {
        let model_path = self.cfg.vehicle_pool[pool_idx].model_path.as_str();
        let n_booths = self.booths.len();
        (0..n_booths)
            .filter(|&bi| self.booths[bi].allows_model(model_path))
            .filter_map(|bi| {
                let (cnt, free_m, dist) =
                    self.connector_to_booth_entry_metrics(conn_idx, bi, veh_len)?;
                Some((bi, cnt, free_m, dist))
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
            .map(|(bi, cnt, free_m, _)| (bi, cnt, free_m))
    }

    fn buffer_to_booth_entry_metrics(
        &self,
        buf_idx: usize,
        booth_idx: usize,
        incoming_len: f64,
    ) -> Option<(usize, f64, f64)> {
        let b = self.booths.get(booth_idx)?;
        if !b.is_open {
            return None;
        }
        let n_booths = self.booths.len();
        let br_opt = self
            .bridges_buf_booth
            .get(buf_idx * n_booths + booth_idx)
            .and_then(|o| o.as_ref());
        let gap = self.cfg.min_safe_gap_m;
        let br_len = br_opt.map(|br| br.total_len).unwrap_or(0.0);
        let stop_s = (b.gate_s - 0.8).max(0.5);

        let mut min_corridor_rear = br_len + stop_s;
        let mut count = 0usize;
        let mut other_inbound = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                GateVehicleStage::Booth { booth_idx: bi } if bi == booth_idx => {
                    if !v.cleared_gate {
                        count += 1;
                    }
                    let r = br_len + (v.s - 0.5 * v.length_m);
                    if r < min_corridor_rear {
                        min_corridor_rear = r;
                    }
                }
                GateVehicleStage::BridgeBufferToBooth {
                    buf_idx: bufi,
                    booth_idx: bi,
                } if bi == booth_idx => {
                    count += 1;
                    if bufi == buf_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_corridor_rear {
                            min_corridor_rear = r;
                        }
                    } else {
                        other_inbound += v.length_m + gap;
                        if let Some(br) = br_opt {
                            let o_br_len = self
                                .bridges_buf_booth
                                .get(bufi * n_booths + bi)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            let rem_other = o_br_len - v.s;
                            let slot_margin = 0.5 * (incoming_len + v.length_m) + gap * 0.9;
                            if (rem_other - br.total_len).abs() < slot_margin {
                                return None;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let free_m = min_corridor_rear - other_inbound;
        let required_m = if br_opt.is_some() {
            0.65 * incoming_len + gap * 0.85
        } else {
            incoming_len + gap
        };
        if free_m < required_m && count > 0 {
            return None;
        }
        // Check 2D entry clearance against any vehicle on a crossing/adjacent BridgeBufferToBooth
        if let Some(br) = br_opt {
            let p_cand = br.sample(0.0);
            for v in &self.vehicles {
                let GateVehicleStage::BridgeBufferToBooth {
                    buf_idx: o_bi,
                    booth_idx: o_bo,
                } = v.stage
                else {
                    continue;
                };
                if o_bi == buf_idx && o_bo == booth_idx {
                    continue;
                }
                let Some(o_br) = self
                    .bridges_buf_booth
                    .get(o_bi * n_booths + o_bo)
                    .and_then(|o| o.as_ref())
                else {
                    continue;
                };
                let p_o = o_br.sample(v.s);
                let dx = p_o.x - p_cand.x;
                let dz = p_o.z - p_cand.z;
                let along = (dx * p_cand.fx + dz * p_cand.fz).abs();
                let across = (dx * (-p_cand.fz) + dz * p_cand.fx).abs();
                if across < 2.25 && along < 0.5 * (incoming_len + v.length_m) + gap * 0.6 {
                    return None;
                }
            }
        }
        let b_end = self.buffer_lanes[buf_idx].poly.end_pt();
        let bo_start = b.poly.sample(0.0);
        let dist = ((b_end[0] - bo_start.x).powi(2) + (b_end[2] - bo_start.z).powi(2)).sqrt();
        Some((count, free_m, dist))
    }

    fn best_booth_for_buffer(
        &self,
        buf_idx: usize,
        pool_idx: usize,
        veh_len: f64,
    ) -> Option<(usize, usize, f64)> {
        let model_path = self.cfg.vehicle_pool[pool_idx].model_path.as_str();
        let n_booths = self.booths.len();
        (0..n_booths)
            .filter(|&bi| self.booths[bi].allows_model(model_path))
            .filter_map(|bi| {
                let (cnt, free_m, dist) =
                    self.buffer_to_booth_entry_metrics(buf_idx, bi, veh_len)?;
                Some((bi, cnt, free_m, dist))
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal))
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
            .map(|(bi, cnt, free_m, _)| (bi, cnt, free_m))
    }

    fn step(&mut self, dt: f64) {
        self.update_booths_and_barriers(dt);
        self.update_port_buffer_wave();
        self.try_dispatch_booth_to_exit();
        if !self.connector_lanes.is_empty() {
            self.try_dispatch_connector_to_booth();
        }
        if !self.buffer_lanes.is_empty() {
            self.try_dispatch_buffer_out();
            self.try_dispatch_approach_to_buffer();
        } else if !self.connector_lanes.is_empty() {
            self.try_dispatch_approach_to_connector();
        } else {
            self.try_dispatch_approach_to_booth();
        }
        self.try_spawn_vehicles(dt);
        self.integrate_vehicles(dt);
    }

    fn update_booth_downstream_hold(&mut self, bi: usize) {
        let gap = self.cfg.min_safe_gap_m;
        let gate_s = self.booths[bi].gate_s;
        // Only treat post-barrier space as blocked if a cleared vehicle is STOPPED/STUCK past the arm
        let post_barrier_blocked = self.vehicles.iter().any(|v| {
            v.stage == (GateVehicleStage::Booth { booth_idx: bi })
                && v.cleared_gate
                && v.speed < 0.5
                && (v.s - 0.5 * v.length_m) < gate_s + 5.0 + gap
        });
        let ext_hold = self.external_exit_sink && self.external_gate_hold;
        let has_exits = !self.exit_lanes.is_empty();
        // Exit lanes are genuinely full only when ALL exit lanes are backed up by stopped/queued cars
        let exit_full = if has_exits {
            (0..self.exit_lanes.len()).all(|ei| {
                let ex_len = self.exit_lanes[ei].poly.total_len;
                let mut min_rear = ex_len;
                let mut has_stopped = false;
                for v in &self.vehicles {
                    if v.stage == (GateVehicleStage::Exit { exit_idx: ei }) {
                        min_rear = min_rear.min(v.s - 0.5 * v.length_m);
                        if v.speed < 0.8 {
                            has_stopped = true;
                        }
                    }
                }
                has_stopped && min_rear < 5.0 + gap
            })
        } else {
            self.external_exit_sink && self.is_external_port_blocked(bi)
        };

        let prev = self.booths[bi].downstream_hold;
        if !prev {
            if ext_hold || exit_full || post_barrier_blocked {
                self.booths[bi].downstream_hold = true;
            }
        } else {
            let exit_cleared = if has_exits {
                (0..self.exit_lanes.len()).any(|ei| {
                    let ex_len = self.exit_lanes[ei].poly.total_len;
                    let mut min_rear = ex_len;
                    let mut cnt = 0usize;
                    for v in &self.vehicles {
                        if v.stage == (GateVehicleStage::Exit { exit_idx: ei }) {
                            cnt += 1;
                            min_rear = min_rear.min(v.s - 0.5 * v.length_m);
                        }
                    }
                    let port_blocked =
                        self.external_exit_sink && self.is_external_port_blocked(ei);
                    !port_blocked && (cnt == 0 || min_rear >= (ex_len * 0.5).max(10.0 + gap))
                })
            } else {
                !(self.external_exit_sink && self.is_external_port_blocked(bi))
            };
            if !ext_hold && !post_barrier_blocked && exit_cleared {
                self.booths[bi].downstream_hold = false;
            }
        }
    }

    fn update_booths_and_barriers(&mut self, dt: f64) {
        let lift_rate = 1.0 / self.cfg.barrier_anim_sec.max(0.15);
        let n_booths = self.booths.len();

        for bi in 0..n_booths {
            self.update_booth_downstream_hold(bi);
            let is_open = self.booths[bi].is_open;
            let hold_closed = self.booths[bi].downstream_hold;
            let gate_s = self.booths[bi].gate_s;
            let stop_s = (gate_s - 0.9).max(0.5);

            // Emergency Free Flow mode: open booths stay fully raised unless downstream queue is full!
            if self.free_flow_active && is_open {
                if hold_closed {
                    self.booths[bi].open_fraction =
                        (self.booths[bi].open_fraction - lift_rate * dt).max(0.0);
                    self.booths[bi].barrier_state = BarrierCycleState::Closed;
                    continue;
                }
                self.booths[bi].open_fraction =
                    (self.booths[bi].open_fraction + lift_rate * dt).min(1.0);
                self.booths[bi].barrier_state = BarrierCycleState::Closed;
                for v in &mut self.vehicles {
                    if v.stage == (GateVehicleStage::Booth { booth_idx: bi })
                        && !v.cleared_gate
                        && (v.s + 0.5 * v.length_m) >= stop_s - 3.5
                    {
                        v.cleared_gate = true;
                        self.total_passed = self.total_passed.saturating_add(1);
                    }
                }
                continue;
            }

            // If booth is closed, lower barrier smoothly and do not process waiting vehicles
            if !is_open {
                self.booths[bi].open_fraction =
                    (self.booths[bi].open_fraction - lift_rate * dt).max(0.0);
                self.booths[bi].barrier_state = BarrierCycleState::Closed;
                continue;
            }

            // Find front-most uncleared vehicle waiting at this booth's stop line
            let front_waiting: Option<(usize, u64)> = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| {
                    v.stage == (GateVehicleStage::Booth { booth_idx: bi }) && !v.cleared_gate
                })
                .max_by(|a, b| {
                    a.1.s
                        .partial_cmp(&b.1.s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .and_then(|(idx, v)| {
                    let front_b = v.s + 0.5 * v.length_m;
                    if front_b >= stop_s - 1.2 && v.speed <= 1.2 {
                        Some((idx, v.id))
                    } else {
                        None
                    }
                });

            match self.booths[bi].barrier_state {
                BarrierCycleState::Closed => {
                    self.booths[bi].open_fraction =
                        (self.booths[bi].open_fraction - lift_rate * dt).max(0.0);
                    if !hold_closed
                        && let Some((_, vid)) = front_waiting
                    {
                        let dur = self.sample_service_time_sec(bi);
                        self.booths[bi].barrier_state = BarrierCycleState::Processing {
                            vehicle_id: vid,
                            remaining_sec: dur,
                        };
                    }
                }
                BarrierCycleState::Processing {
                    vehicle_id,
                    remaining_sec,
                } => {
                    self.booths[bi].open_fraction =
                        (self.booths[bi].open_fraction - lift_rate * dt).max(0.0);
                    let still_present = self.vehicles.iter().any(|v| {
                        v.id == vehicle_id && v.stage == (GateVehicleStage::Booth { booth_idx: bi })
                    });
                    if !still_present {
                        self.booths[bi].barrier_state = BarrierCycleState::Closed;
                    } else {
                        let next_rem = (remaining_sec - dt).max(0.0);
                        if next_rem <= 0.0 && !hold_closed {
                            self.booths[bi].barrier_state =
                                BarrierCycleState::Opening { vehicle_id };
                        } else {
                            self.booths[bi].barrier_state = BarrierCycleState::Processing {
                                vehicle_id,
                                remaining_sec: next_rem,
                            };
                        }
                    }
                }
                BarrierCycleState::Opening { vehicle_id } => {
                    self.booths[bi].open_fraction =
                        (self.booths[bi].open_fraction + lift_rate * dt).min(1.0);
                    if self.booths[bi].open_fraction >= 0.72 {
                        if let Some(v) = self.vehicles.iter_mut().find(|v| v.id == vehicle_id) {
                            if !v.cleared_gate {
                                v.cleared_gate = true;
                                self.total_passed = self.total_passed.saturating_add(1);
                            }
                            self.booths[bi].barrier_state =
                                BarrierCycleState::Passing { vehicle_id };
                        } else {
                            self.booths[bi].barrier_state = BarrierCycleState::Closing;
                        }
                    }
                }
                BarrierCycleState::Passing { vehicle_id } => {
                    self.booths[bi].open_fraction =
                        (self.booths[bi].open_fraction + lift_rate * dt).min(1.0);
                    let cleared_barrier = match self.vehicles.iter().find(|v| v.id == vehicle_id) {
                        Some(v) if v.stage == (GateVehicleStage::Booth { booth_idx: bi }) => {
                            (v.s - 0.5 * v.length_m) > gate_s + 1.0
                        }
                        _ => true,
                    };
                    if cleared_barrier {
                        self.booths[bi].barrier_state = BarrierCycleState::Closing;
                    }
                }
                BarrierCycleState::Closing => {
                    self.booths[bi].open_fraction =
                        (self.booths[bi].open_fraction - lift_rate * dt).max(0.0);
                    if self.booths[bi].open_fraction <= 0.02 {
                        self.booths[bi].open_fraction = 0.0;
                        self.booths[bi].barrier_state = BarrierCycleState::Closed;
                    }
                }
            }
        }
    }

    fn try_dispatch_booth_to_exit(&mut self) {
        let n_exits = self.exit_lanes.len();
        let n_booths = self.booths.len();
        if n_exits == 0 || n_booths == 0 {
            return;
        }
        // Fair round-robin scan order so parallel booths releasing simultaneously (e.g. Free Flow)
        // alternate cleanly 1-by-1 into the converging exit lane instead of piling up or starving.
        let start_rr = self.exit_merge_rr % n_booths;
        for step in 0..n_booths {
            let bi = (start_rr + step) % n_booths;
            let lane_len = self.booths[bi].poly.total_len;
            let front = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| {
                    v.stage == (GateVehicleStage::Booth { booth_idx: bi }) && v.cleared_gate
                })
                .max_by(|a, b| {
                    a.1.s
                        .partial_cmp(&b.1.s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .and_then(|(idx, v)| {
                    if v.s >= lane_len - 0.15 {
                        Some((idx, v.length_m))
                    } else {
                        None
                    }
                });
            let Some((veh_idx, veh_len)) = front else {
                continue;
            };
            let Some((target_exit, _)) = self.best_exit_for_booth(bi, veh_len) else {
                continue;
            };
            let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
            if self.bridges_booth_exit[bi * n_exits + target_exit].is_some() {
                self.vehicles[veh_idx].stage = GateVehicleStage::BridgeBoothToExit {
                    booth_idx: bi,
                    exit_idx: target_exit,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = GateVehicleStage::Exit {
                    exit_idx: target_exit,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }
            self.exit_merge_rr = (bi + 1) % n_booths;
        }
    }

    fn try_dispatch_connector_to_booth(&mut self) {
        let n_conn = self.connector_lanes.len();
        let n_booths = self.booths.len();
        if n_conn == 0 || n_booths == 0 {
            return;
        }
        for ci in 0..n_conn {
            let lane_len = self.connector_lanes[ci].poly.total_len;
            let front = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| v.stage == (GateVehicleStage::Connector { conn_idx: ci }))
                .max_by(|a, b| {
                    a.1.s
                        .partial_cmp(&b.1.s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .and_then(|(idx, v)| {
                    if v.s >= lane_len - 0.15 {
                        Some((idx, v.pool_idx, v.length_m))
                    } else {
                        None
                    }
                });
            let Some((veh_idx, pool_idx, veh_len)) = front else {
                continue;
            };
            let Some((target_booth, _, _)) = self.best_booth_for_connector(ci, pool_idx, veh_len)
            else {
                continue;
            };
            let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
            if self.bridges_conn_booth[ci * n_booths + target_booth].is_some() {
                self.vehicles[veh_idx].stage = GateVehicleStage::BridgeConnectorToBooth {
                    conn_idx: ci,
                    booth_idx: target_booth,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = GateVehicleStage::Booth {
                    booth_idx: target_booth,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }
        }
    }

    fn try_dispatch_buffer_out(&mut self) {
        let n_buf = self.buffer_lanes.len();
        if n_buf == 0 {
            return;
        }
        let Some(bi) = self.active_buffer_rr_lane() else {
            return;
        };
        let lane_len = self.buffer_lanes[bi].poly.total_len;
        let front = self
            .vehicles
            .iter()
            .enumerate()
            .filter(|(_, v)| v.stage == (GateVehicleStage::Buffer { buf_idx: bi }))
            .max_by(|a, b| {
                a.1.s
                    .partial_cmp(&b.1.s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .and_then(|(idx, v)| {
                if v.s >= lane_len - 0.20 {
                    Some((idx, v.pool_idx, v.length_m))
                } else {
                    None
                }
            });
        let Some((veh_idx, pool_idx, veh_len)) = front else {
            return;
        };

        let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
        let dispatched = if !self.connector_lanes.is_empty() {
            if let Some((target_conn, _, _)) = self.best_connector_for_buffer(bi, veh_len) {
                let n_conn = self.connector_lanes.len();
                if self.bridges_buf_conn[bi * n_conn + target_conn].is_some() {
                    self.vehicles[veh_idx].stage = GateVehicleStage::BridgeBufferToConnector {
                        buf_idx: bi,
                        conn_idx: target_conn,
                    };
                    self.vehicles[veh_idx].s = overflow_s;
                } else {
                    self.vehicles[veh_idx].stage = GateVehicleStage::Connector {
                        conn_idx: target_conn,
                    };
                    self.vehicles[veh_idx].s = overflow_s;
                }
                true
            } else {
                false
            }
        } else if let Some((target_booth, _, _)) = self.best_booth_for_buffer(bi, pool_idx, veh_len)
        {
            let n_booths = self.booths.len();
            if self.bridges_buf_booth[bi * n_booths + target_booth].is_some() {
                self.vehicles[veh_idx].stage = GateVehicleStage::BridgeBufferToBooth {
                    buf_idx: bi,
                    booth_idx: target_booth,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = GateVehicleStage::Booth {
                    booth_idx: target_booth,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }
            true
        } else {
            false
        };

        if dispatched {
            let batch = self.cfg.buffer_rr_batch_size.max(1);
            if bi != (self.buffer_rr_lane % n_buf) {
                self.buffer_rr_lane = bi;
                self.buffer_rr_rem = batch;
            }
            self.buffer_rr_rem = self.buffer_rr_rem.saturating_sub(1);
            if self.buffer_rr_rem == 0 {
                self.buffer_rr_lane = (bi + 1) % n_buf;
                self.buffer_rr_rem = batch;
            }
            // Immediately re-evaluate wave quota so we never over-dispatch into Pink!
            self.update_port_buffer_wave();
        }
    }

    fn try_dispatch_approach_to_buffer(&mut self) {
        let n_app = self.approach_lanes.len();
        let n_buf = self.buffer_lanes.len();
        if n_app == 0 || n_buf == 0 {
            return;
        }
        for ai in 0..n_app {
            let lane_len = self.approach_lanes[ai].poly.total_len;
            let front = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| v.stage == (GateVehicleStage::Approach { lane_idx: ai }))
                .max_by(|a, b| {
                    a.1.s
                        .partial_cmp(&b.1.s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .and_then(|(idx, v)| {
                    if v.s >= lane_len - 0.15 {
                        Some((idx, v.length_m))
                    } else {
                        None
                    }
                });
            let Some((veh_idx, veh_len)) = front else {
                continue;
            };
            let Some((target_buf, _, _)) = self.best_buffer_for_approach(ai, veh_len) else {
                continue;
            };
            let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
            if self.bridges_app_buf[ai * n_buf + target_buf].is_some() {
                self.vehicles[veh_idx].stage = GateVehicleStage::BridgeApproachToBuffer {
                    app_idx: ai,
                    buf_idx: target_buf,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = GateVehicleStage::Buffer {
                    buf_idx: target_buf,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }
        }
    }

    fn try_dispatch_approach_to_connector(&mut self) {
        let n_app = self.approach_lanes.len();
        let n_conn = self.connector_lanes.len();
        if n_app == 0 || n_conn == 0 {
            return;
        }
        for ai in 0..n_app {
            let lane_len = self.approach_lanes[ai].poly.total_len;
            let front = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| v.stage == (GateVehicleStage::Approach { lane_idx: ai }))
                .max_by(|a, b| {
                    a.1.s
                        .partial_cmp(&b.1.s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .and_then(|(idx, v)| {
                    if v.s >= lane_len - 0.15 {
                        Some((idx, v.length_m))
                    } else {
                        None
                    }
                });
            let Some((veh_idx, veh_len)) = front else {
                continue;
            };
            let Some((target_conn, _, _)) = self.best_connector_for_approach(ai, veh_len) else {
                continue;
            };
            let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
            if self.bridges_app_conn[ai * n_conn + target_conn].is_some() {
                self.vehicles[veh_idx].stage = GateVehicleStage::BridgeApproachToConnector {
                    app_idx: ai,
                    conn_idx: target_conn,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = GateVehicleStage::Connector {
                    conn_idx: target_conn,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }
        }
    }

    fn try_dispatch_approach_to_booth(&mut self) {
        let n_app = self.approach_lanes.len();
        let n_booths = self.booths.len();
        if n_app == 0 || n_booths == 0 {
            return;
        }
        for ai in 0..n_app {
            let lane_len = self.approach_lanes[ai].poly.total_len;
            let front = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| v.stage == (GateVehicleStage::Approach { lane_idx: ai }))
                .max_by(|a, b| {
                    a.1.s
                        .partial_cmp(&b.1.s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .and_then(|(idx, v)| {
                    if v.s >= lane_len - 0.15 {
                        Some((idx, v.pool_idx, v.length_m))
                    } else {
                        None
                    }
                });
            let Some((veh_idx, pool_idx, veh_len)) = front else {
                continue;
            };

            let Some((target_booth, _, _)) = self.best_booth_for_approach(ai, pool_idx, veh_len)
            else {
                continue;
            };
            let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
            if self.bridges_app_booth[ai * n_booths + target_booth].is_some() {
                self.vehicles[veh_idx].stage = GateVehicleStage::BridgeApproachToBooth {
                    app_idx: ai,
                    booth_idx: target_booth,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = GateVehicleStage::Booth {
                    booth_idx: target_booth,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }
        }
    }

    fn try_spawn_vehicles(&mut self, dt: f64) {
        if self.external_spawn_feed || self.spawn_paused {
            self.spawn_blocked_backpressure = false;
            return;
        }
        let base_interval = self.active_spawn_interval_sec();

        if !self.approach_lanes.is_empty() {
            let n_app = self.approach_lanes.len();
            let mut blocked_cnt = 0usize;
            for ai in 0..n_app {
                self.approach_lanes[ai].spawn_cooldown =
                    (self.approach_lanes[ai].spawn_cooldown - dt).max(0.0);
                let probe_len = self.cfg.vehicle_pool[0].length_m.clamp(1.2, 24.0);
                if !self.approach_has_spawn_space(ai, probe_len) {
                    blocked_cnt += 1;
                    continue;
                }
                if self.approach_lanes[ai].spawn_cooldown > 0.0 {
                    continue;
                }
                let pool_idx = self.pick_pool_index_for_booth(None);
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                if !self.approach_has_spawn_space(ai, len) {
                    blocked_cnt += 1;
                    continue;
                }
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                let init_s = (0.5 * len).min(self.approach_lanes[ai].poly.total_len * 0.5);
                self.vehicles.push(GateVehicle {
                    id,
                    pool_idx,
                    stage: GateVehicleStage::Approach { lane_idx: ai },
                    s: init_s,
                    speed: self.cfg.approach_speed_mps * 0.6,
                    length_m: len,
                    cleared_gate: false,
                });
                let jitter = self.rng.range_f64(0.8, 1.25);
                self.approach_lanes[ai].spawn_cooldown = base_interval * jitter;
            }
            self.spawn_blocked_backpressure = blocked_cnt == n_app;
        } else if !self.buffer_lanes.is_empty() {
            // Spawn directly into Blue Buffer Zone lanes when no Orange Approach lanes are drawn
            let n_buf = self.buffer_lanes.len();
            let mut blocked_cnt = 0usize;
            let per_lane_interval = (base_interval * (n_buf as f64).sqrt()).clamp(0.4, 30.0);
            let gap = self.cfg.min_safe_gap_m;
            for bi in 0..n_buf {
                self.buffer_lanes[bi].spawn_cooldown =
                    (self.buffer_lanes[bi].spawn_cooldown - dt).max(0.0);
                let probe_len = self.cfg.vehicle_pool[0].length_m.clamp(1.2, 24.0);
                if self.buffer_min_rear_at_entry(bi) < probe_len + gap {
                    blocked_cnt += 1;
                    continue;
                }
                if self.buffer_lanes[bi].spawn_cooldown > 0.0 {
                    continue;
                }
                let pool_idx = self.pick_pool_index_for_booth(None);
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                if self.buffer_min_rear_at_entry(bi) < len + gap {
                    blocked_cnt += 1;
                    continue;
                }
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                let init_s = (0.5 * len).min(self.buffer_lanes[bi].poly.total_len * 0.5);
                self.vehicles.push(GateVehicle {
                    id,
                    pool_idx,
                    stage: GateVehicleStage::Buffer { buf_idx: bi },
                    s: init_s,
                    speed: self.cfg.approach_speed_mps * 0.6,
                    length_m: len,
                    cleared_gate: false,
                });
                let jitter = self.rng.range_f64(0.8, 1.25);
                self.buffer_lanes[bi].spawn_cooldown = per_lane_interval * jitter;
            }
            self.spawn_blocked_backpressure = blocked_cnt == n_buf;
        } else if !self.connector_lanes.is_empty() {
            // Spawn directly into Pink Connector lanes when neither Orange nor Blue are drawn
            let n_conn = self.connector_lanes.len();
            let mut blocked_cnt = 0usize;
            let per_lane_interval = (base_interval * (n_conn as f64).sqrt()).clamp(0.4, 30.0);
            let gap = self.cfg.min_safe_gap_m;
            for ci in 0..n_conn {
                self.connector_lanes[ci].spawn_cooldown =
                    (self.connector_lanes[ci].spawn_cooldown - dt).max(0.0);
                let probe_len = self.cfg.vehicle_pool[0].length_m.clamp(1.2, 24.0);
                if self.connector_min_rear_at_entry(ci) < probe_len + gap {
                    blocked_cnt += 1;
                    continue;
                }
                if self.connector_lanes[ci].spawn_cooldown > 0.0 {
                    continue;
                }
                let pool_idx = self.pick_pool_index_for_booth(None);
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                if self.connector_min_rear_at_entry(ci) < len + gap {
                    blocked_cnt += 1;
                    continue;
                }
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                let init_s = (0.5 * len).min(self.connector_lanes[ci].poly.total_len * 0.5);
                self.vehicles.push(GateVehicle {
                    id,
                    pool_idx,
                    stage: GateVehicleStage::Connector { conn_idx: ci },
                    s: init_s,
                    speed: self.cfg.approach_speed_mps * 0.6,
                    length_m: len,
                    cleared_gate: false,
                });
                let jitter = self.rng.range_f64(0.8, 1.25);
                self.connector_lanes[ci].spawn_cooldown = per_lane_interval * jitter;
            }
            self.spawn_blocked_backpressure = blocked_cnt == n_conn;
        } else {
            // Direct booth spawning (when user drew only booth lanes without approach lanes!)
            let n_booths = self.booths.len();
            let mut open_cnt = 0usize;
            let mut blocked_cnt = 0usize;
            // Scale per-booth interval cleanly so total arrival feels natural with multiple booths
            let per_booth_interval = (base_interval * (n_booths as f64).sqrt()).clamp(0.4, 30.0);
            for bi in 0..n_booths {
                if !self.booths[bi].is_open {
                    continue;
                }
                open_cnt += 1;
                self.booths[bi].spawn_cooldown = (self.booths[bi].spawn_cooldown - dt).max(0.0);
                let probe_len = self.cfg.vehicle_pool[0].length_m.clamp(1.2, 24.0);
                if self.booth_queue_metrics(bi, probe_len).is_none() {
                    blocked_cnt += 1;
                    continue;
                }
                if self.booths[bi].spawn_cooldown > 0.0 {
                    continue;
                }
                let pool_idx = self.pick_pool_index_for_booth(Some(bi));
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                if self.booth_queue_metrics(bi, len).is_none() {
                    blocked_cnt += 1;
                    continue;
                }
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                let init_s = (0.5 * len).min(self.booths[bi].gate_s * 0.5);
                self.vehicles.push(GateVehicle {
                    id,
                    pool_idx,
                    stage: GateVehicleStage::Booth { booth_idx: bi },
                    s: init_s,
                    speed: self.cfg.gate_pass_speed_mps * 0.65,
                    length_m: len,
                    cleared_gate: false,
                });
                let jitter = self.rng.range_f64(0.75, 1.3);
                self.booths[bi].spawn_cooldown = per_booth_interval * jitter;
            }
            self.spawn_blocked_backpressure = open_cnt > 0 && blocked_cnt == open_cnt;
        }
    }

    fn integrate_vehicles(&mut self, dt: f64) {
        let gap = self.cfg.min_safe_gap_m;
        let max_accel = 4.5_f64;
        let max_decel = 9.5_f64;
        let has_exit_lanes = !self.exit_lanes.is_empty();
        let has_buffer_lanes = !self.buffer_lanes.is_empty();
        let has_connector_lanes = !self.connector_lanes.is_empty();

        let n = self.vehicles.len();
        let mut target_speeds = vec![self.cfg.approach_speed_mps; n];

        for i in 0..n {
            let v = &self.vehicles[i];
            let Some(poly) = self.poly_for_stage(v.stage) else {
                target_speeds[i] = 0.0;
                continue;
            };
            let lane_len = poly.total_len;

            let mut desired = match v.stage {
                GateVehicleStage::Approach { .. } | GateVehicleStage::Buffer { .. } => {
                    self.cfg.approach_speed_mps
                }
                GateVehicleStage::BridgeApproachToBuffer { .. }
                | GateVehicleStage::BridgeBufferToConnector { .. }
                | GateVehicleStage::BridgeApproachToConnector { .. }
                | GateVehicleStage::Connector { .. } => {
                    self.cfg.approach_speed_mps.min(self.cfg.gate_pass_speed_mps + 2.0)
                }
                GateVehicleStage::BridgeApproachToBooth { .. }
                | GateVehicleStage::BridgeConnectorToBooth { .. }
                | GateVehicleStage::BridgeBufferToBooth { .. } => {
                    self.cfg.approach_speed_mps.min(self.cfg.gate_pass_speed_mps + 1.5)
                }
                GateVehicleStage::Booth { .. } => {
                    if v.cleared_gate {
                        self.cfg.exit_speed_mps
                    } else {
                        self.cfg.gate_pass_speed_mps
                    }
                }
                GateVehicleStage::BridgeBoothToExit { .. } | GateVehicleStage::Exit { .. } => {
                    self.cfg.exit_speed_mps
                }
            };

            // (1) Car-following on same stage
            let mut min_headway = f64::INFINITY;
            let mut leader_speed = desired;
            for j in 0..n {
                if i == j {
                    continue;
                }
                let other = &self.vehicles[j];
                if other.stage != v.stage {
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

            // (2) Bridge look-ahead into destination lane (exact signed seam distance!)
            let dest_stage = match v.stage {
                GateVehicleStage::BridgeApproachToBuffer { buf_idx, .. } => {
                    Some(GateVehicleStage::Buffer { buf_idx })
                }
                GateVehicleStage::BridgeBufferToConnector { conn_idx, .. }
                | GateVehicleStage::BridgeApproachToConnector { conn_idx, .. } => {
                    Some(GateVehicleStage::Connector { conn_idx })
                }
                GateVehicleStage::BridgeApproachToBooth { booth_idx, .. }
                | GateVehicleStage::BridgeConnectorToBooth { booth_idx, .. }
                | GateVehicleStage::BridgeBufferToBooth { booth_idx, .. } => {
                    Some(GateVehicleStage::Booth { booth_idx })
                }
                GateVehicleStage::BridgeBoothToExit { exit_idx, .. } => {
                    Some(GateVehicleStage::Exit { exit_idx })
                }
                _ => None,
            };
            if let Some(ds) = dest_stage {
                let dist_to_dest = lane_len - (v.s + 0.5 * v.length_m);
                for j in 0..n {
                    let other = &self.vehicles[j];
                    if other.stage == ds {
                        let bumper_gap = dist_to_dest + (other.s - 0.5 * other.length_m);
                        if bumper_gap < min_headway {
                            min_headway = bumper_gap;
                            leader_speed = other.speed;
                        }
                    }
                }
            }

            // (2c) Sibling bridge throat clearance (fan-out Y-split & fan-in merge):
            // While two sibling curves are still laterally closer than one vehicle width,
            // the trailing vehicle smoothly yields behind the leading vehicle until they diverge.
            match v.stage {
                GateVehicleStage::BridgeApproachToBooth { app_idx, booth_idx } => {
                    let p_v = poly.sample(v.s);
                    let b_v_start = self.booths[booth_idx].poly.sample(0.0);
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let GateVehicleStage::BridgeApproachToBooth {
                            app_idx: o_ai,
                            booth_idx: o_bi,
                        } = other.stage
                        else {
                            continue;
                        };
                        if o_ai != app_idx || o_bi == booth_idx {
                            continue;
                        }
                        let Some(o_poly) = self.poly_for_stage(other.stage) else {
                            continue;
                        };
                        let p_o = o_poly.sample(other.s);
                        let dx = p_o.x - p_v.x;
                        let dz = p_o.z - p_v.z;
                        let fwd = dx * p_v.fx + dz * p_v.fz;
                        if fwd <= 0.0 {
                            continue;
                        }
                        let across = (dx * (-p_v.fz) + dz * p_v.fx).abs();
                        let b_o_start = self.booths[o_bi].poly.sample(0.0);
                        let pair_sep = ((b_v_start.x - b_o_start.x).powi(2)
                            + (b_v_start.z - b_o_start.z).powi(2))
                        .sqrt();
                        let lateral_clear = (pair_sep * 0.72).clamp(1.2, 2.25);
                        if across < lateral_clear {
                            let bumper_gap = fwd - 0.5 * (v.length_m + other.length_m);
                            if bumper_gap < min_headway {
                                min_headway = bumper_gap;
                                leader_speed = other.speed;
                            }
                        }
                    }
                }
                GateVehicleStage::BridgeApproachToBuffer { app_idx, buf_idx } => {
                    let rem_v = lane_len - v.s;
                    let p_v = poly.sample(v.s);
                    let b_v_start = self.buffer_lanes[buf_idx].poly.sample(0.0);
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let GateVehicleStage::BridgeApproachToBuffer {
                            app_idx: o_ai,
                            buf_idx: o_bi,
                        } = other.stage
                        else {
                            continue;
                        };
                        let Some(o_poly) = self.poly_for_stage(other.stage) else {
                            continue;
                        };
                        if o_bi == buf_idx && o_ai != app_idx {
                            let rem_o = o_poly.total_len - other.s;
                            let other_has_priority = rem_o < rem_v - 0.15
                                || ((rem_o - rem_v).abs() <= 0.15
                                    && (o_ai < app_idx || (o_ai == app_idx && other.id < v.id)));
                            if other_has_priority {
                                let merge_gap =
                                    (rem_v - rem_o) - 0.5 * (v.length_m + other.length_m);
                                if merge_gap < min_headway {
                                    min_headway = merge_gap;
                                    leader_speed = other.speed;
                                }
                            }
                        } else if !(o_ai == app_idx && o_bi == buf_idx) {
                            // 2D Y-split diverging & crossing bridge clearance (Orange -> Blue)
                            let p_o = o_poly.sample(other.s);
                            let rem_o = o_poly.total_len - other.s;
                            let (other_has_prio, fwd) = Self::crossing_other_has_priority(
                                p_v, p_o, rem_v, rem_o, v.id, other.id,
                            );
                            if other_has_prio {
                                let dx = p_o.x - p_v.x;
                                let dz = p_o.z - p_v.z;
                                let across = (dx * (-p_v.fz) + dz * p_v.fx).abs();
                                let b_o_start = self.buffer_lanes[o_bi].poly.sample(0.0);
                                let pair_sep = ((b_v_start.x - b_o_start.x).powi(2)
                                    + (b_v_start.z - b_o_start.z).powi(2))
                                .sqrt();
                                let lateral_clear = (pair_sep * 0.72).clamp(1.4, 2.45);
                                if across < lateral_clear {
                                    let bumper_gap = fwd - 0.5 * (v.length_m + other.length_m);
                                    if bumper_gap < min_headway {
                                        min_headway = bumper_gap;
                                        leader_speed = other.speed;
                                    }
                                }
                            }
                        }
                    }
                }
                GateVehicleStage::BridgeBufferToConnector { buf_idx, conn_idx } => {
                    let rem_v = lane_len - v.s;
                    let p_v = poly.sample(v.s);
                    let c_v_start = self.connector_lanes[conn_idx].poly.sample(0.0);
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let GateVehicleStage::BridgeBufferToConnector {
                            buf_idx: o_bi,
                            conn_idx: o_ci,
                        } = other.stage
                        else {
                            continue;
                        };
                        let Some(o_poly) = self.poly_for_stage(other.stage) else {
                            continue;
                        };
                        if o_ci == conn_idx && o_bi != buf_idx {
                            let rem_o = o_poly.total_len - other.s;
                            let other_has_priority = rem_o < rem_v - 0.15
                                || ((rem_o - rem_v).abs() <= 0.15
                                    && (o_bi < buf_idx || (o_bi == buf_idx && other.id < v.id)));
                            if other_has_priority {
                                let merge_gap =
                                    (rem_v - rem_o) - 0.5 * (v.length_m + other.length_m);
                                if merge_gap < min_headway {
                                    min_headway = merge_gap;
                                    leader_speed = other.speed;
                                }
                            }
                        } else if !(o_bi == buf_idx && o_ci == conn_idx) {
                            let p_o = o_poly.sample(other.s);
                            let rem_o = o_poly.total_len - other.s;
                            let (other_has_prio, fwd) = Self::crossing_other_has_priority(
                                p_v, p_o, rem_v, rem_o, v.id, other.id,
                            );
                            if other_has_prio {
                                let dx = p_o.x - p_v.x;
                                let dz = p_o.z - p_v.z;
                                let across = (dx * (-p_v.fz) + dz * p_v.fx).abs();
                                let c_o_start = self.connector_lanes[o_ci].poly.sample(0.0);
                                let pair_sep = ((c_v_start.x - c_o_start.x).powi(2)
                                    + (c_v_start.z - c_o_start.z).powi(2))
                                .sqrt();
                                let lateral_clear = (pair_sep * 0.72).clamp(1.4, 2.4);
                                if across < lateral_clear {
                                    let bumper_gap = fwd - 0.5 * (v.length_m + other.length_m);
                                    if bumper_gap < min_headway {
                                        min_headway = bumper_gap;
                                        leader_speed = other.speed;
                                    }
                                }
                            }
                        }
                    }
                }
                GateVehicleStage::BridgeConnectorToBooth {
                    conn_idx,
                    booth_idx,
                } => {
                    let rem_v = lane_len - v.s;
                    let p_v = poly.sample(v.s);
                    let b_v_start = self.booths[booth_idx].poly.sample(0.0);
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let GateVehicleStage::BridgeConnectorToBooth {
                            conn_idx: o_ci,
                            booth_idx: o_bi,
                        } = other.stage
                        else {
                            continue;
                        };
                        let Some(o_poly) = self.poly_for_stage(other.stage) else {
                            continue;
                        };
                        if o_bi == booth_idx && o_ci != conn_idx {
                            let rem_o = o_poly.total_len - other.s;
                            let other_has_priority = rem_o < rem_v - 0.15
                                || ((rem_o - rem_v).abs() <= 0.15
                                    && (o_ci < conn_idx || (o_ci == conn_idx && other.id < v.id)));
                            if other_has_priority {
                                let merge_gap =
                                    (rem_v - rem_o) - 0.5 * (v.length_m + other.length_m);
                                if merge_gap < min_headway {
                                    min_headway = merge_gap;
                                    leader_speed = other.speed;
                                }
                            }
                        } else if !(o_ci == conn_idx && o_bi == booth_idx) {
                            let p_o = o_poly.sample(other.s);
                            let rem_o = o_poly.total_len - other.s;
                            let (other_has_prio, fwd) = Self::crossing_other_has_priority(
                                p_v, p_o, rem_v, rem_o, v.id, other.id,
                            );
                            if other_has_prio {
                                let dx = p_o.x - p_v.x;
                                let dz = p_o.z - p_v.z;
                                let across = (dx * (-p_v.fz) + dz * p_v.fx).abs();
                                let b_o_start = self.booths[o_bi].poly.sample(0.0);
                                let pair_sep = ((b_v_start.x - b_o_start.x).powi(2)
                                    + (b_v_start.z - b_o_start.z).powi(2))
                                .sqrt();
                                let lateral_clear = (pair_sep * 0.72).clamp(1.4, 2.4);
                                if across < lateral_clear {
                                    let bumper_gap = fwd - 0.5 * (v.length_m + other.length_m);
                                    if bumper_gap < min_headway {
                                        min_headway = bumper_gap;
                                        leader_speed = other.speed;
                                    }
                                }
                            }
                        }
                    }
                }
                GateVehicleStage::BridgeBufferToBooth { buf_idx, booth_idx } => {
                    let rem_v = lane_len - v.s;
                    let p_v = poly.sample(v.s);
                    let b_v_start = self.booths[booth_idx].poly.sample(0.0);
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let GateVehicleStage::BridgeBufferToBooth {
                            buf_idx: o_bi,
                            booth_idx: o_bo,
                        } = other.stage
                        else {
                            continue;
                        };
                        let Some(o_poly) = self.poly_for_stage(other.stage) else {
                            continue;
                        };
                        if o_bo == booth_idx && o_bi != buf_idx {
                            let rem_o = o_poly.total_len - other.s;
                            let other_has_priority = rem_o < rem_v - 0.15
                                || ((rem_o - rem_v).abs() <= 0.15
                                    && (o_bi < buf_idx || (o_bi == buf_idx && other.id < v.id)));
                            if other_has_priority {
                                let merge_gap =
                                    (rem_v - rem_o) - 0.5 * (v.length_m + other.length_m);
                                if merge_gap < min_headway {
                                    min_headway = merge_gap;
                                    leader_speed = other.speed;
                                }
                            }
                        } else if !(o_bi == buf_idx && o_bo == booth_idx) {
                            // 2D crossing / narrow-throat clearance between adjacent Blue->Red bridges
                            let p_o = o_poly.sample(other.s);
                            let rem_o = o_poly.total_len - other.s;
                            let (other_has_prio, fwd) = Self::crossing_other_has_priority(
                                p_v, p_o, rem_v, rem_o, v.id, other.id,
                            );
                            if other_has_prio {
                                let dx = p_o.x - p_v.x;
                                let dz = p_o.z - p_v.z;
                                let across = (dx * (-p_v.fz) + dz * p_v.fx).abs();
                                let b_o_start = self.booths[o_bo].poly.sample(0.0);
                                let pair_sep = ((b_v_start.x - b_o_start.x).powi(2)
                                    + (b_v_start.z - b_o_start.z).powi(2))
                                .sqrt();
                                let lateral_clear = (pair_sep * 0.72).clamp(1.4, 2.35);
                                if across < lateral_clear {
                                    let bumper_gap = fwd - 0.5 * (v.length_m + other.length_m);
                                    if bumper_gap < min_headway {
                                        min_headway = bumper_gap;
                                        leader_speed = other.speed;
                                    }
                                }
                            }
                        }
                    }
                }
                GateVehicleStage::BridgeBoothToExit { booth_idx, exit_idx } => {
                    // Converging fan-in merge zipper priority:
                    // Compare remaining distance to the merge point (`Exit s = 0`) with a strict
                    // deterministic tie-breaker `(booth_idx, vehicle_id)` so two side-by-side cars
                    // released simultaneously in Free Flow NEVER ignore each other and collide.
                    let rem_v = lane_len - v.s;
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let GateVehicleStage::BridgeBoothToExit {
                            booth_idx: o_bi,
                            exit_idx: o_ei,
                        } = other.stage
                        else {
                            continue;
                        };
                        if o_ei != exit_idx || o_bi == booth_idx {
                            continue;
                        }
                        let Some(o_poly) = self.poly_for_stage(other.stage) else {
                            continue;
                        };
                        let rem_o = o_poly.total_len - other.s;
                        let other_has_priority = rem_o < rem_v - 0.15
                            || ((rem_o - rem_v).abs() <= 0.15
                                && (o_bi < booth_idx
                                    || (o_bi == booth_idx && other.id < v.id)));
                        if other_has_priority {
                            let merge_gap = (rem_v - rem_o) - 0.5 * (v.length_m + other.length_m);
                            if merge_gap < min_headway {
                                min_headway = merge_gap;
                                leader_speed = other.speed;
                            }
                        }
                    }
                }
                _ => {}
            }

            // (2b) Front-car look-ahead across lane exits into downstream bridge/lane queues
            let mut lane_can_cross_exit = false;
            match v.stage {
                GateVehicleStage::Approach { lane_idx: ai } if !min_headway.is_finite() => {
                    let dist_to_split = lane_len - (v.s + 0.5 * v.length_m);
                    if has_buffer_lanes {
                        if let Some((target_buf, _, _)) =
                            self.best_buffer_for_approach(ai, v.length_m)
                        {
                            lane_can_cross_exit = true;
                            let n_buf = self.buffer_lanes.len();
                            let br_len = self
                                .bridges_app_buf
                                .get(ai * n_buf + target_buf)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            for j in 0..n {
                                let other = &self.vehicles[j];
                                match other.stage {
                                    GateVehicleStage::BridgeApproachToBuffer {
                                        app_idx: o_ai,
                                        buf_idx: o_bi,
                                    } if o_ai == ai && o_bi == target_buf => {
                                        let bg = dist_to_split + (other.s - 0.5 * other.length_m);
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                    GateVehicleStage::BridgeApproachToBuffer {
                                        app_idx: o_ai, ..
                                    } if o_ai == ai => {
                                        let other_rear = other.s - 0.5 * other.length_m;
                                        if other_rear < gap + 3.5 {
                                            let bg = dist_to_split + other_rear;
                                            if bg < min_headway {
                                                min_headway = bg;
                                                leader_speed = other.speed;
                                            }
                                        }
                                    }
                                    GateVehicleStage::Buffer { buf_idx: o_bi }
                                        if o_bi == target_buf =>
                                    {
                                        let bg = dist_to_split
                                            + br_len
                                            + (other.s - 0.5 * other.length_m);
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        } else {
                            // All Blue buffers or Y-split mouth are busy: smoothly stop behind any car straddling the Y-split!
                            for j in 0..n {
                                let other = &self.vehicles[j];
                                if let GateVehicleStage::BridgeApproachToBuffer {
                                    app_idx: o_ai, ..
                                } = other.stage
                                    && o_ai == ai
                                {
                                    let other_rear = other.s - 0.5 * other.length_m;
                                    if other_rear < gap + 3.5 {
                                        let bg = dist_to_split + other_rear;
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                }
                            }
                        }
                    } else if has_connector_lanes {
                        if let Some((target_conn, _, _)) =
                            self.best_connector_for_approach(ai, v.length_m)
                        {
                            lane_can_cross_exit = true;
                            let n_conn = self.connector_lanes.len();
                            let br_len = self
                                .bridges_app_conn
                                .get(ai * n_conn + target_conn)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            for j in 0..n {
                                let other = &self.vehicles[j];
                                match other.stage {
                                    GateVehicleStage::BridgeApproachToConnector {
                                        app_idx: o_ai,
                                        conn_idx: o_ci,
                                    } if o_ai == ai && o_ci == target_conn => {
                                        let bg = dist_to_split + (other.s - 0.5 * other.length_m);
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                    GateVehicleStage::Connector { conn_idx: o_ci }
                                        if o_ci == target_conn =>
                                    {
                                        let bg = dist_to_split
                                            + br_len
                                            + (other.s - 0.5 * other.length_m);
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    } else if let Some((target_bi, _, _)) =
                        self.best_booth_for_approach(ai, v.pool_idx, v.length_m)
                    {
                        lane_can_cross_exit = true;
                        let n_booths = self.booths.len();
                        let br_len = self
                            .bridges_app_booth
                            .get(ai * n_booths + target_bi)
                            .and_then(|o| o.as_ref())
                            .map(|b| b.total_len)
                            .unwrap_or(0.0);
                        for j in 0..n {
                            let other = &self.vehicles[j];
                            match other.stage {
                                GateVehicleStage::BridgeApproachToBooth {
                                    app_idx: o_ai,
                                    booth_idx: o_bi,
                                } if o_ai == ai && o_bi == target_bi => {
                                    let bumper_gap =
                                        dist_to_split + (other.s - 0.5 * other.length_m);
                                    if bumper_gap < min_headway {
                                        min_headway = bumper_gap;
                                        leader_speed = other.speed;
                                    }
                                }
                                GateVehicleStage::Booth { booth_idx: o_bi }
                                    if o_bi == target_bi =>
                                {
                                    let bumper_gap = dist_to_split
                                        + br_len
                                        + (other.s - 0.5 * other.length_m);
                                    if bumper_gap < min_headway {
                                        min_headway = bumper_gap;
                                        leader_speed = other.speed;
                                    }
                                }
                                _ => {}
                            }
                        }
                    } else {
                        for j in 0..n {
                            let other = &self.vehicles[j];
                            if let GateVehicleStage::BridgeApproachToBooth {
                                app_idx: o_ai, ..
                            } = other.stage
                                && o_ai == ai
                            {
                                let other_rear = other.s - 0.5 * other.length_m;
                                if other_rear < gap + 3.0 {
                                    let bumper_gap = dist_to_split + other_rear;
                                    if bumper_gap < min_headway {
                                        min_headway = bumper_gap;
                                        leader_speed = other.speed;
                                    }
                                }
                            }
                        }
                    }
                }
                GateVehicleStage::Buffer { buf_idx: bi } if !min_headway.is_finite() => {
                    if self.buffer_lane_has_release_turn(bi) {
                        let dist_to_split = lane_len - (v.s + 0.5 * v.length_m);
                        if has_connector_lanes {
                            if let Some((target_conn, _, _)) =
                                self.best_connector_for_buffer(bi, v.length_m)
                            {
                                lane_can_cross_exit = true;
                                let n_conn = self.connector_lanes.len();
                                let br_len = self
                                    .bridges_buf_conn
                                    .get(bi * n_conn + target_conn)
                                    .and_then(|o| o.as_ref())
                                    .map(|b| b.total_len)
                                    .unwrap_or(0.0);
                                for j in 0..n {
                                    let other = &self.vehicles[j];
                                    match other.stage {
                                        GateVehicleStage::BridgeBufferToConnector {
                                            buf_idx: o_bi,
                                            conn_idx: o_ci,
                                        } if o_bi == bi && o_ci == target_conn => {
                                            let bg =
                                                dist_to_split + (other.s - 0.5 * other.length_m);
                                            if bg < min_headway {
                                                min_headway = bg;
                                                leader_speed = other.speed;
                                            }
                                        }
                                        GateVehicleStage::Connector { conn_idx: o_ci }
                                            if o_ci == target_conn =>
                                        {
                                            let bg = dist_to_split
                                                + br_len
                                                + (other.s - 0.5 * other.length_m);
                                            if bg < min_headway {
                                                min_headway = bg;
                                                leader_speed = other.speed;
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        } else if let Some((target_booth, _, _)) =
                            self.best_booth_for_buffer(bi, v.pool_idx, v.length_m)
                        {
                            lane_can_cross_exit = true;
                            let n_booths = self.booths.len();
                            let br_len = self
                                .bridges_buf_booth
                                .get(bi * n_booths + target_booth)
                                .and_then(|o| o.as_ref())
                                .map(|b| b.total_len)
                                .unwrap_or(0.0);
                            for j in 0..n {
                                let other = &self.vehicles[j];
                                match other.stage {
                                    GateVehicleStage::BridgeBufferToBooth {
                                        buf_idx: o_bi,
                                        booth_idx: o_bo,
                                    } if o_bi == bi && o_bo == target_booth => {
                                        let bg = dist_to_split + (other.s - 0.5 * other.length_m);
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                    GateVehicleStage::Booth { booth_idx: o_bo }
                                        if o_bo == target_booth =>
                                    {
                                        let bg = dist_to_split
                                            + br_len
                                            + (other.s - 0.5 * other.length_m);
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                GateVehicleStage::Connector { conn_idx: ci } if !min_headway.is_finite() => {
                    let dist_to_split = lane_len - (v.s + 0.5 * v.length_m);
                    if let Some((target_bi, _, _)) =
                        self.best_booth_for_connector(ci, v.pool_idx, v.length_m)
                    {
                        lane_can_cross_exit = true;
                        let n_booths = self.booths.len();
                        let br_len = self
                            .bridges_conn_booth
                            .get(ci * n_booths + target_bi)
                            .and_then(|o| o.as_ref())
                            .map(|b| b.total_len)
                            .unwrap_or(0.0);
                        for j in 0..n {
                            let other = &self.vehicles[j];
                            match other.stage {
                                GateVehicleStage::BridgeConnectorToBooth {
                                    conn_idx: o_ci,
                                    booth_idx: o_bi,
                                } if o_ci == ci && o_bi == target_bi => {
                                    let bg = dist_to_split + (other.s - 0.5 * other.length_m);
                                    if bg < min_headway {
                                        min_headway = bg;
                                        leader_speed = other.speed;
                                    }
                                }
                                GateVehicleStage::BridgeConnectorToBooth {
                                    conn_idx: o_ci, ..
                                } if o_ci == ci => {
                                    let other_rear = other.s - 0.5 * other.length_m;
                                    if other_rear < gap + 3.5 {
                                        let bg = dist_to_split + other_rear;
                                        if bg < min_headway {
                                            min_headway = bg;
                                            leader_speed = other.speed;
                                        }
                                    }
                                }
                                GateVehicleStage::Booth { booth_idx: o_bi }
                                    if o_bi == target_bi =>
                                {
                                    let bg = dist_to_split
                                        + br_len
                                        + (other.s - 0.5 * other.length_m);
                                    if bg < min_headway {
                                        min_headway = bg;
                                        leader_speed = other.speed;
                                    }
                                }
                                _ => {}
                            }
                        }
                    } else {
                        for j in 0..n {
                            let other = &self.vehicles[j];
                            if let GateVehicleStage::BridgeConnectorToBooth {
                                conn_idx: o_ci, ..
                            } = other.stage
                                && o_ci == ci
                            {
                                let other_rear = other.s - 0.5 * other.length_m;
                                if other_rear < gap + 3.5 {
                                    let bg = dist_to_split + other_rear;
                                    if bg < min_headway {
                                        min_headway = bg;
                                        leader_speed = other.speed;
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }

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

            // (3) Stop line constraints: Approach/Buffer/Connector end (when held or downstream full),
            //     Bridge->Booth barrier look-ahead, Booth barrier stop line, or Booth end
            match v.stage {
                GateVehicleStage::Approach { .. }
                | GateVehicleStage::Buffer { .. }
                | GateVehicleStage::Connector { .. } => {
                    if !lane_can_cross_exit {
                        let dist = lane_len - (v.s + 0.5 * v.length_m);
                        if dist <= 0.08 {
                            desired = 0.0;
                        } else {
                            desired = desired.min((2.0 * 4.2 * dist).sqrt());
                        }
                    }
                }
                GateVehicleStage::BridgeApproachToBooth { booth_idx, .. }
                | GateVehicleStage::BridgeConnectorToBooth { booth_idx, .. }
                | GateVehicleStage::BridgeBufferToBooth { booth_idx, .. } => {
                    let stop_s = (self.booths[booth_idx].gate_s - 0.9).max(0.5);
                    // Ensure target_booth_s >= 0.25 so long buses/trucks on compact booths NEVER
                    // brake to zero on the bridge before crossing `v.s >= lane_len` onto `Booth`!
                    let target_booth_s = (stop_s - 0.5 * v.length_m).max(0.25);
                    let dist = (lane_len + target_booth_s) - v.s;
                    if dist <= 0.08 {
                        desired = 0.0;
                    } else {
                        desired = desired.min((2.0 * 4.2 * dist).sqrt());
                    }
                }
                GateVehicleStage::Booth { booth_idx } => {
                    if !v.cleared_gate {
                        let stop_s = (self.booths[booth_idx].gate_s - 0.9).max(0.5);
                        let dist = stop_s - (v.s + 0.5 * v.length_m);
                        if dist <= 0.08 {
                            desired = 0.0;
                        } else {
                            desired = desired.min((2.0 * 4.2 * dist).sqrt());
                        }
                    } else if has_exit_lanes {
                        let exit_ready = self.best_exit_for_booth(booth_idx, v.length_m).is_some();
                        if !exit_ready {
                            let dist = lane_len - (v.s + 0.5 * v.length_m);
                            if dist <= 0.08 {
                                desired = 0.0;
                            } else {
                                desired = desired.min((2.0 * 4.2 * dist).sqrt());
                            }
                        }
                    } else if self.external_exit_sink && self.is_external_port_blocked(booth_idx) {
                        let dist = lane_len - (v.s + 0.5 * v.length_m);
                        if dist <= 0.08 {
                            desired = 0.0;
                        } else {
                            desired = desired.min((2.0 * 4.2 * dist).sqrt());
                        }
                    }
                }
                GateVehicleStage::Exit { exit_idx } => {
                    if self.external_exit_sink && self.is_external_port_blocked(exit_idx) {
                        let dist = lane_len - (v.s + 0.5 * v.length_m);
                        if dist <= 0.08 {
                            desired = 0.0;
                        } else {
                            desired = desired.min((2.0 * 4.2 * dist).sqrt());
                        }
                    }
                }
                _ => {}
            }

            target_speeds[i] = desired.max(0.0);
        }

        let mut to_remove: Vec<(usize, Option<usize>)> = Vec::new();
        for i in 0..n {
            let target_v = target_speeds[i];
            let lane_len = self
                .poly_for_stage(self.vehicles[i].stage)
                .map(|p| p.total_len)
                .unwrap_or(1.0);
            let veh_len = self.vehicles[i].length_m;
            let pool_idx = self.vehicles[i].pool_idx;

            let can_cross_lane_exit = match self.vehicles[i].stage {
                GateVehicleStage::Approach { lane_idx: ai } => {
                    if has_buffer_lanes {
                        self.best_buffer_for_approach(ai, veh_len).is_some()
                    } else if has_connector_lanes {
                        self.best_connector_for_approach(ai, veh_len).is_some()
                    } else {
                        self.best_booth_for_approach(ai, pool_idx, veh_len).is_some()
                    }
                }
                GateVehicleStage::Buffer { buf_idx: bi } => {
                    self.buffer_lane_has_release_turn(bi)
                        && if has_connector_lanes {
                            self.best_connector_for_buffer(bi, veh_len).is_some()
                        } else {
                            self.best_booth_for_buffer(bi, pool_idx, veh_len).is_some()
                        }
                }
                GateVehicleStage::Connector { conn_idx: ci } => {
                    self.best_booth_for_connector(ci, pool_idx, veh_len)
                        .is_some()
                }
                _ => false,
            };
            let can_cross_booth_exit =
                if let GateVehicleStage::Booth { booth_idx: bi } = self.vehicles[i].stage
                    && self.vehicles[i].cleared_gate
                    && has_exit_lanes
                {
                    self.best_exit_for_booth(bi, veh_len).is_some()
                } else {
                    false
                };
            let bridge_dest_entry_clear = match self.vehicles[i].stage {
                GateVehicleStage::BridgeApproachToBuffer { buf_idx, .. } => {
                    self.stage_entry_clear(GateVehicleStage::Buffer { buf_idx }, veh_len)
                }
                GateVehicleStage::BridgeBufferToConnector { conn_idx, .. }
                | GateVehicleStage::BridgeApproachToConnector { conn_idx, .. } => {
                    self.stage_entry_clear(GateVehicleStage::Connector { conn_idx }, veh_len)
                }
                GateVehicleStage::BridgeConnectorToBooth { booth_idx, .. }
                | GateVehicleStage::BridgeBufferToBooth { booth_idx, .. } => {
                    self.stage_entry_clear(GateVehicleStage::Booth { booth_idx }, veh_len)
                }
                GateVehicleStage::BridgeBoothToExit { exit_idx, .. } => {
                    self.stage_entry_clear(GateVehicleStage::Exit { exit_idx }, veh_len)
                }
                _ => true,
            };
            let ext_port_blocked = match self.vehicles[i].stage {
                GateVehicleStage::Booth { booth_idx } => self.is_external_port_blocked(booth_idx),
                GateVehicleStage::Exit { exit_idx } => self.is_external_port_blocked(exit_idx),
                _ => false,
            };
            let v = &mut self.vehicles[i];
            if target_v > v.speed {
                v.speed = (v.speed + max_accel * dt).min(target_v);
            } else {
                v.speed = (v.speed - max_decel * dt).max(target_v);
            }
            v.s += v.speed * dt;

            match v.stage {
                GateVehicleStage::Approach { .. }
                | GateVehicleStage::Buffer { .. }
                | GateVehicleStage::Connector { .. } => {
                    let max_s = if can_cross_lane_exit {
                        lane_len
                    } else {
                        (lane_len - 0.5 * v.length_m).max(0.0)
                    };
                    if v.s > max_s {
                        v.s = max_s;
                        if !can_cross_lane_exit {
                            v.speed = 0.0;
                        }
                    }
                }
                GateVehicleStage::BridgeApproachToBuffer { buf_idx, .. } => {
                    if v.s >= lane_len {
                        if bridge_dest_entry_clear {
                            v.stage = GateVehicleStage::Buffer { buf_idx };
                            v.s = (v.s - lane_len).max(0.0);
                        } else {
                            v.s = lane_len;
                            v.speed = 0.0;
                        }
                    }
                }
                GateVehicleStage::BridgeBufferToConnector { conn_idx, .. }
                | GateVehicleStage::BridgeApproachToConnector { conn_idx, .. } => {
                    if v.s >= lane_len {
                        if bridge_dest_entry_clear {
                            v.stage = GateVehicleStage::Connector { conn_idx };
                            v.s = (v.s - lane_len).max(0.0);
                        } else {
                            v.s = lane_len;
                            v.speed = 0.0;
                        }
                    }
                }
                GateVehicleStage::BridgeApproachToBooth { booth_idx, .. } => {
                    if v.s >= lane_len {
                        v.stage = GateVehicleStage::Booth { booth_idx };
                        v.s = (v.s - lane_len).max(0.0);
                    }
                }
                GateVehicleStage::BridgeConnectorToBooth { booth_idx, .. }
                | GateVehicleStage::BridgeBufferToBooth { booth_idx, .. } => {
                    if v.s >= lane_len {
                        if bridge_dest_entry_clear {
                            v.stage = GateVehicleStage::Booth { booth_idx };
                            v.s = (v.s - lane_len).max(0.0);
                        } else {
                            v.s = lane_len;
                            v.speed = 0.0;
                        }
                    }
                }
                GateVehicleStage::Booth { booth_idx } => {
                    if !v.cleared_gate {
                        let stop_s = (self.booths[booth_idx].gate_s - 0.9).max(0.5);
                        let max_s = (stop_s - 0.5 * v.length_m).max(0.0);
                        if v.s > max_s {
                            v.s = max_s;
                            v.speed = 0.0;
                        }
                    } else if has_exit_lanes {
                        let max_s = if can_cross_booth_exit {
                            lane_len
                        } else {
                            (lane_len - 0.5 * v.length_m).max(0.0)
                        };
                        if v.s > max_s {
                            v.s = max_s;
                            if !can_cross_booth_exit {
                                v.speed = 0.0;
                            }
                        }
                    } else if self.external_exit_sink {
                        if ext_port_blocked {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        } else if v.s >= lane_len {
                            to_remove.push((i, Some(booth_idx)));
                        }
                    } else if v.s - 0.5 * v.length_m >= lane_len {
                        to_remove.push((i, None));
                    }
                }
                GateVehicleStage::BridgeBoothToExit { exit_idx, .. } => {
                    if v.s >= lane_len {
                        if bridge_dest_entry_clear {
                            v.stage = GateVehicleStage::Exit { exit_idx };
                            v.s = (v.s - lane_len).max(0.0);
                        } else {
                            v.s = lane_len;
                            v.speed = 0.0;
                        }
                    }
                }
                GateVehicleStage::Exit { exit_idx } => {
                    if self.external_exit_sink {
                        if ext_port_blocked {
                            let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                            if v.s > max_s {
                                v.s = max_s;
                                v.speed = 0.0;
                            }
                        } else if v.s >= lane_len {
                            to_remove.push((i, Some(exit_idx)));
                        }
                    } else if v.s - 0.5 * v.length_m >= lane_len {
                        to_remove.push((i, None));
                    }
                }
            }
        }

        let mut handoffs_rev = Vec::new();
        for (idx, handoff_port) in to_remove.into_iter().rev() {
            let lane_len = self
                .poly_for_stage(self.vehicles[idx].stage)
                .map(|p| p.total_len)
                .unwrap_or(0.0);
            let removed = self.vehicles.swap_remove(idx);
            if let Some(port_idx) = handoff_port
                && let Some(entry) = self.cfg.vehicle_pool.get(removed.pool_idx).cloned()
            {
                handoffs_rev.push(ExternalGateExitVehicle {
                    source_port_idx: port_idx,
                    entry,
                    speed: removed.speed,
                    overflow_s: (removed.s - lane_len).max(0.0),
                });
            }
        }
        for h in handoffs_rev.into_iter().rev() {
            self.pending_exit_handoffs.push(h);
        }

        self.enforce_non_overlap();
    }

    fn enforce_non_overlap(&mut self) {
        let gap = self.cfg.min_safe_gap_m * 0.85;
        let mut stages = Vec::new();
        for i in 0..self.approach_lanes.len() {
            stages.push(GateVehicleStage::Approach { lane_idx: i });
        }
        for ai in 0..self.approach_lanes.len() {
            for bi in 0..self.buffer_lanes.len() {
                if self.bridges_app_buf[ai * self.buffer_lanes.len() + bi].is_some() {
                    stages.push(GateVehicleStage::BridgeApproachToBuffer {
                        app_idx: ai,
                        buf_idx: bi,
                    });
                }
            }
        }
        for i in 0..self.buffer_lanes.len() {
            stages.push(GateVehicleStage::Buffer { buf_idx: i });
        }
        for bi in 0..self.buffer_lanes.len() {
            for ci in 0..self.connector_lanes.len() {
                if self.bridges_buf_conn[bi * self.connector_lanes.len() + ci].is_some() {
                    stages.push(GateVehicleStage::BridgeBufferToConnector {
                        buf_idx: bi,
                        conn_idx: ci,
                    });
                }
            }
        }
        for ai in 0..self.approach_lanes.len() {
            for ci in 0..self.connector_lanes.len() {
                if self.bridges_app_conn[ai * self.connector_lanes.len() + ci].is_some() {
                    stages.push(GateVehicleStage::BridgeApproachToConnector {
                        app_idx: ai,
                        conn_idx: ci,
                    });
                }
            }
        }
        for i in 0..self.connector_lanes.len() {
            stages.push(GateVehicleStage::Connector { conn_idx: i });
        }
        for ci in 0..self.connector_lanes.len() {
            for bi in 0..self.booths.len() {
                if self.bridges_conn_booth[ci * self.booths.len() + bi].is_some() {
                    stages.push(GateVehicleStage::BridgeConnectorToBooth {
                        conn_idx: ci,
                        booth_idx: bi,
                    });
                }
            }
        }
        for bufi in 0..self.buffer_lanes.len() {
            for bi in 0..self.booths.len() {
                if self.bridges_buf_booth[bufi * self.booths.len() + bi].is_some() {
                    stages.push(GateVehicleStage::BridgeBufferToBooth {
                        buf_idx: bufi,
                        booth_idx: bi,
                    });
                }
            }
        }
        for ai in 0..self.approach_lanes.len() {
            for bi in 0..self.booths.len() {
                if self.bridges_app_booth[ai * self.booths.len() + bi].is_some() {
                    stages.push(GateVehicleStage::BridgeApproachToBooth {
                        app_idx: ai,
                        booth_idx: bi,
                    });
                }
            }
        }
        for i in 0..self.booths.len() {
            stages.push(GateVehicleStage::Booth { booth_idx: i });
        }
        for bi in 0..self.booths.len() {
            for ei in 0..self.exit_lanes.len() {
                if self.bridges_booth_exit[bi * self.exit_lanes.len() + ei].is_some() {
                    stages.push(GateVehicleStage::BridgeBoothToExit {
                        booth_idx: bi,
                        exit_idx: ei,
                    });
                }
            }
        }
        for i in 0..self.exit_lanes.len() {
            stages.push(GateVehicleStage::Exit { exit_idx: i });
        }
        let mut idxs = Vec::new();
        for st in stages {
            idxs.clear();
            for (i, v) in self.vehicles.iter().enumerate() {
                if v.stage == st {
                    idxs.push(i);
                }
            }
            if idxs.len() < 2 {
                continue;
            }
            idxs.sort_by(|&a, &b| {
                self.vehicles[b]
                    .s
                    .partial_cmp(&self.vehicles[a].s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            for pair in idxs.windows(2) {
                let lead = pair[0];
                let fol = pair[1];
                let max_s = self.vehicles[lead].s
                    - 0.5 * self.vehicles[lead].length_m
                    - 0.5 * self.vehicles[fol].length_m
                    - gap;
                if self.vehicles[fol].s > max_s {
                    self.vehicles[fol].s = max_s.max(0.0);
                    self.vehicles[fol].speed =
                        self.vehicles[fol].speed.min(self.vehicles[lead].speed);
                }
            }
        }

        // Enforce seam clearance for Port Ticket Gate bridges into Buffer, Connector, and Booth!
        let n_buf = self.buffer_lanes.len();
        // Also enforce Y-split mouth seam clearance: front vehicle on Orange Approach must never
        // overlap the rear of a vehicle straddling `s < len + gap` on any outbound BridgeApproachToBuffer!
        for ai in 0..self.approach_lanes.len() {
            let app_len = self.approach_lanes[ai].poly.total_len;
            let mouth_min = self
                .vehicles
                .iter()
                .filter(|v| {
                    matches!(
                        v.stage,
                        GateVehicleStage::BridgeApproachToBuffer { app_idx, .. } if app_idx == ai
                    )
                })
                .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            if let Some((br_rear, br_spd)) = mouth_min
                && br_rear < gap + 3.0
            {
                for v in &mut self.vehicles {
                    if v.stage == (GateVehicleStage::Approach { lane_idx: ai }) {
                        let max_s = (app_len + br_rear) - 0.5 * v.length_m - gap;
                        if v.s > max_s {
                            v.s = max_s.max(0.0);
                            v.speed = v.speed.min(br_spd);
                        }
                    }
                }
            }
        }
        for bufi in 0..n_buf {
            let buf_min = self
                .vehicles
                .iter()
                .filter(|v| v.stage == (GateVehicleStage::Buffer { buf_idx: bufi }))
                .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut merging: Vec<(usize, f64, usize, u64)> = Vec::new();
            for (idx, v) in self.vehicles.iter().enumerate() {
                if let GateVehicleStage::BridgeApproachToBuffer { app_idx, buf_idx } = v.stage
                    && buf_idx == bufi
                    && let Some(br_len) = self.bridges_app_buf[app_idx * n_buf + bufi]
                        .as_ref()
                        .map(|b| b.total_len)
                {
                    merging.push((idx, br_len, app_idx, v.id));
                }
            }
            if let Some((rear, spd)) = buf_min {
                for &(idx, br_len, _, _) in &merging {
                    let max_s = (br_len + rear) - 0.5 * self.vehicles[idx].length_m - gap;
                    if self.vehicles[idx].s > max_s {
                        self.vehicles[idx].s = max_s.max(0.0);
                        self.vehicles[idx].speed = self.vehicles[idx].speed.min(spd);
                    }
                }
            }
            if merging.len() >= 2 {
                merging.sort_by(|a, b| {
                    let ra = a.1 - self.vehicles[a.0].s;
                    let rb = b.1 - self.vehicles[b.0].s;
                    ra.partial_cmp(&rb)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.2.cmp(&b.2))
                        .then_with(|| a.3.cmp(&b.3))
                });
                for pair in merging.windows(2) {
                    let l = pair[0].0;
                    let f = pair[1].0;
                    let lead_rem = pair[0].1 - self.vehicles[l].s;
                    let min_fol_rem = lead_rem
                        + 0.5 * (self.vehicles[l].length_m + self.vehicles[f].length_m)
                        + gap;
                    let max_s = pair[1].1 - min_fol_rem;
                    if self.vehicles[f].s > max_s {
                        self.vehicles[f].s = max_s.max(0.0);
                        self.vehicles[f].speed = self.vehicles[f].speed.min(self.vehicles[l].speed);
                    }
                }
            }
        }

        let n_conn = self.connector_lanes.len();
        // Mouth seam clearance for Pink Connector -> BridgeConnectorToBooth
        for ci in 0..n_conn {
            let conn_len = self.connector_lanes[ci].poly.total_len;
            let mouth_min = self
                .vehicles
                .iter()
                .filter(|v| {
                    matches!(
                        v.stage,
                        GateVehicleStage::BridgeConnectorToBooth { conn_idx, .. } if conn_idx == ci
                    )
                })
                .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            if let Some((br_rear, br_spd)) = mouth_min
                && br_rear < gap + 3.0
            {
                for v in &mut self.vehicles {
                    if v.stage == (GateVehicleStage::Connector { conn_idx: ci }) {
                        let max_s = (conn_len + br_rear) - 0.5 * v.length_m - gap;
                        if v.s > max_s {
                            v.s = max_s.max(0.0);
                            v.speed = v.speed.min(br_spd);
                        }
                    }
                }
            }
        }
        for ci in 0..n_conn {
            let conn_min = self
                .vehicles
                .iter()
                .filter(|v| v.stage == (GateVehicleStage::Connector { conn_idx: ci }))
                .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut merging: Vec<(usize, f64, usize, u64)> = Vec::new();
            for (idx, v) in self.vehicles.iter().enumerate() {
                match v.stage {
                    GateVehicleStage::BridgeBufferToConnector { buf_idx, conn_idx }
                        if conn_idx == ci =>
                    {
                        if let Some(br_len) = self.bridges_buf_conn[buf_idx * n_conn + ci]
                            .as_ref()
                            .map(|b| b.total_len)
                        {
                            merging.push((idx, br_len, buf_idx, v.id));
                        }
                    }
                    GateVehicleStage::BridgeApproachToConnector { app_idx, conn_idx }
                        if conn_idx == ci =>
                    {
                        if let Some(br_len) = self.bridges_app_conn[app_idx * n_conn + ci]
                            .as_ref()
                            .map(|b| b.total_len)
                        {
                            merging.push((idx, br_len, app_idx, v.id));
                        }
                    }
                    _ => {}
                }
            }
            if let Some((rear, spd)) = conn_min {
                for &(idx, br_len, _, _) in &merging {
                    let max_s = (br_len + rear) - 0.5 * self.vehicles[idx].length_m - gap;
                    if self.vehicles[idx].s > max_s {
                        self.vehicles[idx].s = max_s.max(0.0);
                        self.vehicles[idx].speed = self.vehicles[idx].speed.min(spd);
                    }
                }
            }
            if merging.len() >= 2 {
                merging.sort_by(|a, b| {
                    let ra = a.1 - self.vehicles[a.0].s;
                    let rb = b.1 - self.vehicles[b.0].s;
                    ra.partial_cmp(&rb)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.2.cmp(&b.2))
                        .then_with(|| a.3.cmp(&b.3))
                });
                for pair in merging.windows(2) {
                    let l = pair[0].0;
                    let f = pair[1].0;
                    let lead_rem = pair[0].1 - self.vehicles[l].s;
                    let min_fol_rem = lead_rem
                        + 0.5 * (self.vehicles[l].length_m + self.vehicles[f].length_m)
                        + gap;
                    let max_s = pair[1].1 - min_fol_rem;
                    if self.vehicles[f].s > max_s {
                        self.vehicles[f].s = max_s.max(0.0);
                        self.vehicles[f].speed = self.vehicles[f].speed.min(self.vehicles[l].speed);
                    }
                }
            }
        }

        let n_booths = self.booths.len();
        for bi in 0..n_booths {
            let booth_min = self
                .vehicles
                .iter()
                .filter(|v| v.stage == (GateVehicleStage::Booth { booth_idx: bi }))
                .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let mut merging: Vec<(usize, f64, usize, u64)> = Vec::new();
            for (idx, v) in self.vehicles.iter().enumerate() {
                match v.stage {
                    GateVehicleStage::BridgeConnectorToBooth {
                        conn_idx,
                        booth_idx,
                    } if booth_idx == bi => {
                        if let Some(br_len) = self.bridges_conn_booth[conn_idx * n_booths + bi]
                            .as_ref()
                            .map(|b| b.total_len)
                        {
                            merging.push((idx, br_len, conn_idx, v.id));
                        }
                    }
                    GateVehicleStage::BridgeBufferToBooth { buf_idx, booth_idx }
                        if booth_idx == bi =>
                    {
                        if let Some(br_len) = self.bridges_buf_booth[buf_idx * n_booths + bi]
                            .as_ref()
                            .map(|b| b.total_len)
                        {
                            merging.push((idx, br_len, buf_idx, v.id));
                        }
                    }
                    _ => {}
                }
            }
            if let Some((rear, spd)) = booth_min {
                for &(idx, br_len, _, _) in &merging {
                    let max_s = (br_len + rear) - 0.5 * self.vehicles[idx].length_m - gap;
                    if self.vehicles[idx].s > max_s {
                        self.vehicles[idx].s = max_s.max(0.0);
                        self.vehicles[idx].speed = self.vehicles[idx].speed.min(spd);
                    }
                }
            }
            if merging.len() >= 2 {
                merging.sort_by(|a, b| {
                    let ra = a.1 - self.vehicles[a.0].s;
                    let rb = b.1 - self.vehicles[b.0].s;
                    ra.partial_cmp(&rb)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.2.cmp(&b.2))
                        .then_with(|| a.3.cmp(&b.3))
                });
                for pair in merging.windows(2) {
                    let l = pair[0].0;
                    let f = pair[1].0;
                    let lead_rem = pair[0].1 - self.vehicles[l].s;
                    let min_fol_rem = lead_rem
                        + 0.5 * (self.vehicles[l].length_m + self.vehicles[f].length_m)
                        + gap;
                    let max_s = pair[1].1 - min_fol_rem;
                    if self.vehicles[f].s > max_s {
                        self.vehicles[f].s = max_s.max(0.0);
                        self.vehicles[f].speed = self.vehicles[f].speed.min(self.vehicles[l].speed);
                    }
                }
            }
        }

        // Also enforce seam clearance between front-most vehicle on each BridgeApproachToBooth
        // and rear-most vehicle on its target Booth so cars queued across the seam never touch.
        for ai in 0..self.approach_lanes.len() {
            for bi in 0..n_booths {
                let Some(br_len) = self.bridges_app_booth[ai * n_booths + bi]
                    .as_ref()
                    .map(|b| b.total_len)
                else {
                    continue;
                };
                let booth_min_rear = self
                    .vehicles
                    .iter()
                    .filter(|v| v.stage == (GateVehicleStage::Booth { booth_idx: bi }))
                    .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                    .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                let Some((b_rear, b_spd)) = booth_min_rear else {
                    continue;
                };
                for v in &mut self.vehicles {
                    if v.stage
                        == (GateVehicleStage::BridgeApproachToBooth {
                            app_idx: ai,
                            booth_idx: bi,
                        })
                    {
                        let max_s = (br_len + b_rear) - 0.5 * v.length_m - gap;
                        if v.s > max_s {
                            v.s = max_s.max(0.0);
                            v.speed = v.speed.min(b_spd);
                        }
                    }
                }
            }
        }

        // Enforce seam clearance between BridgeBoothToExit and Exit, plus zipper spacing
        // across sibling BridgeBoothToExit curves converging onto the same Exit lane.
        let n_exits = self.exit_lanes.len();
        for ei in 0..n_exits {
            let exit_min = self
                .vehicles
                .iter()
                .filter(|v| v.stage == (GateVehicleStage::Exit { exit_idx: ei }))
                .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

            // Collect all vehicles currently on any BridgeBoothToExit merging into `ei`, sorted
            // by remaining distance to merge point (closest to Exit first, tie-break by booth/id).
            let mut merging: Vec<(usize, f64, f64, usize, u64)> = Vec::new();
            for (idx, v) in self.vehicles.iter().enumerate() {
                if let GateVehicleStage::BridgeBoothToExit {
                    booth_idx: bi,
                    exit_idx,
                } = v.stage
                    && exit_idx == ei
                    && let Some(br_len) = self.bridges_booth_exit[bi * n_exits + ei]
                        .as_ref()
                        .map(|b| b.total_len)
                {
                    if let Some((e_rear, e_spd)) = exit_min {
                        let max_s = (br_len + e_rear) - 0.5 * v.length_m - gap;
                        let clamped_s = v.s.min(max_s.max(0.0));
                        merging.push((idx, br_len, br_len - clamped_s, bi, v.id));
                        let _ = e_spd;
                    } else {
                        merging.push((idx, br_len, br_len - v.s, bi, v.id));
                    }
                }
            }
            if let Some((e_rear, e_spd)) = exit_min {
                for &(idx, br_len, _, _, _) in &merging {
                    let max_s = (br_len + e_rear) - 0.5 * self.vehicles[idx].length_m - gap;
                    if self.vehicles[idx].s > max_s {
                        self.vehicles[idx].s = max_s.max(0.0);
                        self.vehicles[idx].speed = self.vehicles[idx].speed.min(e_spd);
                    }
                }
            }
            if merging.len() >= 2 {
                merging.sort_by(|a, b| {
                    let rem_a = a.1 - self.vehicles[a.0].s;
                    let rem_b = b.1 - self.vehicles[b.0].s;
                    rem_a
                        .partial_cmp(&rem_b)
                        .unwrap_or(std::cmp::Ordering::Equal)
                        .then_with(|| a.3.cmp(&b.3))
                        .then_with(|| a.4.cmp(&b.4))
                });
                for pair in merging.windows(2) {
                    let lead_idx = pair[0].0;
                    let lead_br = pair[0].1;
                    let fol_idx = pair[1].0;
                    let fol_br = pair[1].1;
                    let lead_rem = lead_br - self.vehicles[lead_idx].s;
                    let min_fol_rem = lead_rem
                        + 0.5 * (self.vehicles[lead_idx].length_m + self.vehicles[fol_idx].length_m)
                        + gap;
                    let max_fol_s = fol_br - min_fol_rem;
                    if self.vehicles[fol_idx].s > max_fol_s {
                        self.vehicles[fol_idx].s = max_fol_s.max(0.0);
                        self.vehicles[fol_idx].speed =
                            self.vehicles[fol_idx].speed.min(self.vehicles[lead_idx].speed);
                    }
                }
            }
        }
    }

    pub fn barrier_poses(&self) -> Vec<GateBarrierVisualPose> {
        if !self.cfg.show_3d_barriers {
            return Vec::new();
        }
        self.booths
            .iter()
            .map(|b| {
                build_barrier_pose(
                    b.id,
                    b.source_idx,
                    b.name.clone(),
                    &b.poly,
                    b.gate_s,
                    self.cfg.barrier_width_m,
                    self.cfg.barrier_scale,
                    self.cfg.barrier_style,
                    b.open_fraction as f32,
                    b.lamp_color(self.free_flow_active),
                    b.is_open,
                )
            })
            .collect()
    }

    pub fn live_status(&self) -> TrafficGateLiveStatus {
        let mut queued_total = 0usize;
        let mut booth_infos = Vec::with_capacity(self.booths.len());
        for (bi, b) in self.booths.iter().enumerate() {
            let q = self
                .vehicles
                .iter()
                .filter(|v| match v.stage {
                    GateVehicleStage::Booth { booth_idx } => booth_idx == bi && !v.cleared_gate,
                    GateVehicleStage::BridgeApproachToBooth { booth_idx, .. }
                    | GateVehicleStage::BridgeConnectorToBooth { booth_idx, .. }
                    | GateVehicleStage::BridgeBufferToBooth { booth_idx, .. } => booth_idx == bi,
                    _ => false,
                })
                .count();
            queued_total += q;
            booth_infos.push(GateBoothLiveInfo {
                source_idx: b.source_idx,
                name: b.name.clone(),
                is_open: b.is_open,
                queued_count: q,
                lamp_color: b.lamp_color(self.free_flow_active),
                open_fraction: b.open_fraction as f32,
            });
        }
        let buffer_queued = self
            .vehicles
            .iter()
            .filter(|v| {
                matches!(
                    v.stage,
                    GateVehicleStage::Buffer { .. }
                        | GateVehicleStage::BridgeApproachToBuffer { .. }
                )
            })
            .count();
        let pink_vehicles = self.pink_inflight_count();
        queued_total += buffer_queued;
        queued_total += self
            .vehicles
            .iter()
            .filter(|v| {
                matches!(
                    v.stage,
                    GateVehicleStage::Approach { .. } | GateVehicleStage::Connector { .. }
                ) && v.speed < 1.0
            })
            .count();

        TrafficGateLiveStatus {
            condition: self.condition,
            free_flow_active: self.free_flow_active,
            is_port_buffer_mode: self.cfg.is_port_ticket_layout(),
            port_connector_mode: self.port_connector_mode,
            buffer_release_wave_active: self.buffer_release_wave_active,
            buffer_queued_vehicles: buffer_queued,
            pink_vehicles,
            total_vehicles: self.vehicles.len(),
            queued_vehicles: queued_total,
            total_passed: self.total_passed,
            spawn_blocked_backpressure: self.spawn_blocked_backpressure,
            spawn_paused: self.spawn_paused,
            booths: booth_infos,
        }
    }

    pub fn active_poses(&self) -> Vec<TrafficVehiclePose> {
        let mut out = Vec::with_capacity(self.vehicles.len());
        let alpha = self.render_alpha_sec;
        let has_exits = !self.exit_lanes.is_empty();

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

            // Smooth fade-out at the very end of the final exit lane
            let is_terminal = matches!(v.stage, GateVehicleStage::Exit { .. })
                || (!has_exits && matches!(v.stage, GateVehicleStage::Booth { .. }) && v.cleared_gate);
            let fade_scale = if is_terminal && !self.external_exit_sink {
                let rem = poly.total_len - extrap_s;
                (rem / 2.5).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };

            let lane_source_idx = match v.stage {
                GateVehicleStage::Approach { lane_idx }
                | GateVehicleStage::BridgeApproachToBooth {
                    app_idx: lane_idx, ..
                }
                | GateVehicleStage::BridgeApproachToBuffer {
                    app_idx: lane_idx, ..
                }
                | GateVehicleStage::BridgeApproachToConnector {
                    app_idx: lane_idx, ..
                } => self
                    .approach_lanes
                    .get(lane_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                GateVehicleStage::Buffer { buf_idx }
                | GateVehicleStage::BridgeBufferToConnector { buf_idx, .. }
                | GateVehicleStage::BridgeBufferToBooth { buf_idx, .. } => self
                    .buffer_lanes
                    .get(buf_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                GateVehicleStage::Connector { conn_idx }
                | GateVehicleStage::BridgeConnectorToBooth { conn_idx, .. } => self
                    .connector_lanes
                    .get(conn_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                GateVehicleStage::Booth { booth_idx }
                | GateVehicleStage::BridgeBoothToExit { booth_idx, .. } => self
                    .booths
                    .get(booth_idx)
                    .map(|b| b.source_idx)
                    .unwrap_or(0),
                GateVehicleStage::Exit { exit_idx } => self
                    .exit_lanes
                    .get(exit_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
            };

            let behavior = if v.speed < 0.35 {
                TrafficBehaviorState::WaitingSignal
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
