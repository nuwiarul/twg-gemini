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
}

// ---------------------------------------------------------------------------
// Encoded Lane Index Helpers (for RouteEditState / gizmo hit-testing)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GateLaneRef {
    Approach(usize),
    Booth(usize),
    Exit(usize),
}

const GATE_LANE_STRIDE: usize = 1000;

impl GateLaneRef {
    pub fn encode(self) -> usize {
        match self {
            Self::Approach(i) => i,
            Self::Booth(i) => GATE_LANE_STRIDE + i,
            Self::Exit(i) => GATE_LANE_STRIDE * 2 + i,
        }
    }

    pub fn decode(encoded: usize) -> Self {
        let bucket = encoded / GATE_LANE_STRIDE;
        let idx = encoded % GATE_LANE_STRIDE;
        match bucket {
            0 => Self::Approach(idx),
            1 => Self::Booth(idx),
            _ => Self::Exit(idx),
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

/// Duplicates a booth lane laterally by `offset_m` (meters) to create neat parallel toll/port lanes
/// in a single click! `to_right = true` offsets to the right of travel direction.
pub fn build_parallel_booth_lane(
    source: &GateBoothLane,
    offset_m: f64,
    to_right: bool,
    new_name: impl Into<String>,
) -> Option<GateBoothLane> {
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
    #[serde(default)]
    pub booth_lanes: Vec<GateBoothLane>,
    #[serde(default)]
    pub exit_lanes: Vec<GateSimpleLane>,
    #[serde(default)]
    pub vehicle_pool: Vec<TrafficVehicleEntry>,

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
fn default_seed() -> u64 {
    20_261_207
}

impl Default for TrafficGateConfig {
    fn default() -> Self {
        Self {
            preset: GatePresetKind::TollGate,
            initial_condition: GateTrafficCondition::Smooth,
            approach_lanes: Vec::new(),
            booth_lanes: Vec::new(),
            exit_lanes: Vec::new(),
            vehicle_pool: Vec::new(),
            smooth_service_min_sec: default_smooth_service_min(),
            smooth_service_max_sec: default_smooth_service_max(),
            smooth_spawn_interval_sec: default_smooth_spawn_interval(),
            congested_service_min_sec: default_congested_service_min(),
            congested_service_max_sec: default_congested_service_max(),
            congested_spawn_interval_sec: default_congested_spawn_interval(),
            show_3d_barriers: true,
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
            barrier_scale: if self.barrier_scale.is_finite() {
                self.barrier_scale.clamp(0.3, 4.0)
            } else {
                default_barrier_scale()
            },
            barrier_width_m: if self.barrier_width_m.is_finite() {
                self.barrier_width_m.clamp(1.5, 10.0)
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
        self.smooth_service_min_sec.to_bits().hash(&mut h);
        self.smooth_service_max_sec.to_bits().hash(&mut h);
        self.smooth_spawn_interval_sec.to_bits().hash(&mut h);
        self.congested_service_min_sec.to_bits().hash(&mut h);
        self.congested_service_max_sec.to_bits().hash(&mut h);
        self.congested_spawn_interval_sec.to_bits().hash(&mut h);
        self.show_3d_barriers.hash(&mut h);
        self.barrier_scale.to_bits().hash(&mut h);
        self.barrier_width_m.to_bits().hash(&mut h);
        self.barrier_anim_sec.to_bits().hash(&mut h);
        self.approach_speed_mps.to_bits().hash(&mut h);
        self.gate_pass_speed_mps.to_bits().hash(&mut h);
        self.exit_speed_mps.to_bits().hash(&mut h);
        self.min_safe_gap_m.to_bits().hash(&mut h);
        self.prefill_on_congested.hash(&mut h);
        self.seed.hash(&mut h);

        for list in [&self.approach_lanes, &self.exit_lanes] {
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
    open_fraction: f32,
    lamp_color: TrafficLightColor,
    is_booth_open: bool,
) -> GateBarrierVisualPose {
    let sample = poly.sample(gate_s);
    // Right-hand normal of forward `(fx, fz)` in XZ (Y-up) is `(-fz, fx)`.
    // Place cabinet on the right edge of the lane so the boom arm spans `+X` (leftward across the lane).
    let half_w = 0.5 * width_m;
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
        arm_length_m: width_m as f32,
        scale: scale as f32,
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
            0.0,
            lamp,
            b.initially_open,
        ));
    }
    out
}

/// Generates local-space preview curves for automatic Approach->Booth fan-out and Booth->Exit fan-in.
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

    let mut fan_out = Vec::new();
    for a in &app {
        for b in &booths {
            if let Some(br) = build_smooth_bridge(a, b) {
                fan_out.push(
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
    let mut fan_in = Vec::new();
    for b in &booths {
        for e in &exits {
            if let Some(br) = build_smooth_bridge(b, e) {
                fan_in.push(
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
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
}

impl CompiledBooth {
    fn allows_model(&self, model_path: &str) -> bool {
        self.allowed_model_paths.is_empty()
            || self.allowed_model_paths.iter().any(|p| p == model_path)
    }

    fn lamp_color(&self, free_flow: bool) -> TrafficLightColor {
        if !self.is_open {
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

/// Deterministic fixed-timestep (30 Hz) engine for `Gate Tiket` (`traffic_gate`).
#[derive(Debug, Clone)]
pub struct TrafficGateSimEngine {
    cfg: TrafficGateConfig,
    approach_lanes: Vec<CompiledSimpleLane>,
    booths: Vec<CompiledBooth>,
    exit_lanes: Vec<CompiledSimpleLane>,
    /// `app_idx * booths.len() + booth_idx`
    bridges_app_booth: Vec<Option<CompiledPoly>>,
    /// `booth_idx * exit_lanes.len() + exit_idx`
    bridges_booth_exit: Vec<Option<CompiledPoly>>,

    vehicles: Vec<GateVehicle>,
    condition: GateTrafficCondition,
    free_flow_active: bool,
    total_passed: u64,
    spawn_blocked_backpressure: bool,
    spawn_paused: bool,

    applied_events: Vec<(f64, GateLiveAction)>,
    next_event_cursor: usize,
    exit_merge_rr: usize,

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
        let mut bridges_booth_exit = Vec::with_capacity(booths.len() * exit_lanes.len());
        for b in &booths {
            for e in &exit_lanes {
                bridges_booth_exit.push(build_smooth_bridge(&b.poly, &e.poly));
            }
        }

        let initial_cond = clean.initial_condition;
        let mut engine = Self {
            rng: SplitMix64::new(clean.seed),
            cfg: clean,
            approach_lanes,
            booths,
            exit_lanes,
            bridges_app_booth,
            bridges_booth_exit,
            vehicles: Vec::new(),
            condition: initial_cond,
            free_flow_active: false,
            total_passed: 0,
            spawn_blocked_backpressure: false,
            spawn_paused: false,
            applied_events: Vec::new(),
            next_event_cursor: 0,
            exit_merge_rr: 0,
            next_vehicle_id: 1,
            sim_time: 0.0,
            render_alpha_sec: 0.0,
        };
        if engine.is_ready() {
            engine.seed_initial();
        }
        engine
    }

    fn is_ready(&self) -> bool {
        !self.booths.is_empty() && !self.cfg.vehicle_pool.is_empty()
    }

    pub fn reset(&mut self) {
        self.vehicles.clear();
        self.condition = self.cfg.initial_condition;
        self.free_flow_active = false;
        self.total_passed = 0;
        self.spawn_blocked_backpressure = false;
        self.spawn_paused = false;
        self.applied_events.clear();
        self.next_event_cursor = 0;
        self.exit_merge_rr = 0;
        self.rng = SplitMix64::new(self.cfg.seed);
        self.next_vehicle_id = 1;
        self.sim_time = 0.0;
        self.render_alpha_sec = 0.0;
        for (i, a) in self.approach_lanes.iter_mut().enumerate() {
            a.spawn_cooldown = 0.15 * i as f64;
        }
        for (i, b) in self.booths.iter_mut().enumerate() {
            b.is_open = b.initially_open;
            b.barrier_state = BarrierCycleState::Closed;
            b.open_fraction = 0.0;
            b.spawn_cooldown = 0.25 * i as f64;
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
            }
        }
    }

    fn poly_for_stage(&self, stage: GateVehicleStage) -> Option<&CompiledPoly> {
        match stage {
            GateVehicleStage::Approach { lane_idx } => {
                self.approach_lanes.get(lane_idx).map(|l| &l.poly)
            }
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

    fn exit_min_rear_at_entry(&self, exit_idx: usize) -> f64 {
        let exit_len = self
            .exit_lanes
            .get(exit_idx)
            .map(|e| e.poly.total_len)
            .unwrap_or(0.0);
        let mut min_rear = exit_len;
        for v in &self.vehicles {
            if v.stage == (GateVehicleStage::Exit { exit_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear
    }

    fn step(&mut self, dt: f64) {
        self.update_booths_and_barriers(dt);
        self.try_dispatch_booth_to_exit();
        self.try_dispatch_approach_to_booth();
        self.try_spawn_vehicles(dt);
        self.integrate_vehicles(dt);
    }

    fn update_booths_and_barriers(&mut self, dt: f64) {
        let lift_rate = 1.0 / self.cfg.barrier_anim_sec.max(0.15);
        let n_booths = self.booths.len();

        for bi in 0..n_booths {
            let is_open = self.booths[bi].is_open;
            let gate_s = self.booths[bi].gate_s;
            let stop_s = (gate_s - 0.9).max(0.5);

            // Emergency Free Flow mode: open booths stay fully raised and immediately clear every car!
            if self.free_flow_active && is_open {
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
                    if let Some((_, vid)) = front_waiting {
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
                        let next_rem = remaining_sec - dt;
                        if next_rem <= 0.0 {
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
        if self.spawn_paused {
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
                GateVehicleStage::Approach { .. } => self.cfg.approach_speed_mps,
                GateVehicleStage::BridgeApproachToBooth { .. } => {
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
                GateVehicleStage::BridgeApproachToBooth { booth_idx, .. } => {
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

            // (2b) Approach front-car look-ahead across the Y-split into the bridge queue
            let mut approach_can_enter_bridge = false;
            if let GateVehicleStage::Approach { lane_idx: ai } = v.stage
                && !min_headway.is_finite()
            {
                if let Some((target_bi, _, _)) =
                    self.best_booth_for_approach(ai, v.pool_idx, v.length_m)
                {
                    approach_can_enter_bridge = true;
                    let dist_to_split = lane_len - (v.s + 0.5 * v.length_m);
                    // Look ahead to the tail car on the chosen bridge (or booth if bridge is empty)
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
                                let bumper_gap = dist_to_split + (other.s - 0.5 * other.length_m);
                                if bumper_gap < min_headway {
                                    min_headway = bumper_gap;
                                    leader_speed = other.speed;
                                }
                            }
                            GateVehicleStage::Booth { booth_idx: o_bi } if o_bi == target_bi => {
                                let bumper_gap =
                                    dist_to_split + br_len + (other.s - 0.5 * other.length_m);
                                if bumper_gap < min_headway {
                                    min_headway = bumper_gap;
                                    leader_speed = other.speed;
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    // All bridges/booths are full or mouth-blocked: see any car straddling the Y-split
                    let dist_to_split = lane_len - (v.s + 0.5 * v.length_m);
                    for j in 0..n {
                        let other = &self.vehicles[j];
                        if let GateVehicleStage::BridgeApproachToBooth { app_idx: o_ai, .. } =
                            other.stage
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

            // (3) Stop line constraints: Approach end (only when all bridges/booths full),
            //     Bridge->Booth barrier look-ahead, Booth barrier stop line, or Booth end
            match v.stage {
                GateVehicleStage::Approach { .. } => {
                    if !approach_can_enter_bridge {
                        let dist = lane_len - (v.s + 0.5 * v.length_m);
                        if dist <= 0.08 {
                            desired = 0.0;
                        } else {
                            desired = desired.min((2.0 * 4.2 * dist).sqrt());
                        }
                    }
                }
                GateVehicleStage::BridgeApproachToBooth { booth_idx, .. } => {
                    let stop_s = (self.booths[booth_idx].gate_s - 0.9).max(0.5);
                    let dist = (lane_len + stop_s) - (v.s + 0.5 * v.length_m);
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
                    }
                }
                _ => {}
            }

            target_speeds[i] = desired.max(0.0);
        }

        let mut to_remove: Vec<usize> = Vec::new();
        for i in 0..n {
            let target_v = target_speeds[i];
            let lane_len = self
                .poly_for_stage(self.vehicles[i].stage)
                .map(|p| p.total_len)
                .unwrap_or(1.0);
            let can_cross_approach_split =
                if let GateVehicleStage::Approach { lane_idx: ai } = self.vehicles[i].stage {
                    let pool_idx = self.vehicles[i].pool_idx;
                    let veh_len = self.vehicles[i].length_m;
                    self.best_booth_for_approach(ai, pool_idx, veh_len)
                        .is_some()
                } else {
                    false
                };
            let can_cross_booth_exit =
                if let GateVehicleStage::Booth { booth_idx: bi } = self.vehicles[i].stage
                    && self.vehicles[i].cleared_gate
                    && has_exit_lanes
                {
                    let veh_len = self.vehicles[i].length_m;
                    self.best_exit_for_booth(bi, veh_len).is_some()
                } else {
                    false
                };
            let exit_entry_clear = if let GateVehicleStage::BridgeBoothToExit { exit_idx, .. } =
                self.vehicles[i].stage
            {
                let veh_len = self.vehicles[i].length_m;
                self.exit_min_rear_at_entry(exit_idx) >= 0.5 * veh_len + gap * 0.65
            } else {
                true
            };
            let v = &mut self.vehicles[i];
            if target_v > v.speed {
                v.speed = (v.speed + max_accel * dt).min(target_v);
            } else {
                v.speed = (v.speed - max_decel * dt).max(target_v);
            }
            v.s += v.speed * dt;

            match v.stage {
                GateVehicleStage::Approach { .. } => {
                    let max_s = if can_cross_approach_split {
                        lane_len
                    } else {
                        (lane_len - 0.5 * v.length_m).max(0.0)
                    };
                    if v.s > max_s {
                        v.s = max_s;
                        if !can_cross_approach_split {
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
                    } else if v.s - 0.5 * v.length_m >= lane_len {
                        to_remove.push(i);
                    }
                }
                GateVehicleStage::BridgeBoothToExit { exit_idx, .. } => {
                    if v.s >= lane_len {
                        if exit_entry_clear {
                            v.stage = GateVehicleStage::Exit { exit_idx };
                            v.s = (v.s - lane_len).max(0.0);
                        } else {
                            v.s = lane_len;
                            v.speed = 0.0;
                        }
                    }
                }
                GateVehicleStage::Exit { .. } => {
                    if v.s - 0.5 * v.length_m >= lane_len {
                        to_remove.push(i);
                    }
                }
            }
        }

        for idx in to_remove.into_iter().rev() {
            self.vehicles.swap_remove(idx);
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

        // Also enforce seam clearance between front-most vehicle on each BridgeApproachToBooth
        // and rear-most vehicle on its target Booth so cars queued across the seam never touch.
        let n_booths = self.booths.len();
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
                    GateVehicleStage::BridgeApproachToBooth { booth_idx, .. } => booth_idx == bi,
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
        queued_total += self
            .vehicles
            .iter()
            .filter(|v| matches!(v.stage, GateVehicleStage::Approach { .. }) && v.speed < 1.0)
            .count();

        TrafficGateLiveStatus {
            condition: self.condition,
            free_flow_active: self.free_flow_active,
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
            let fade_scale = if is_terminal {
                let rem = poly.total_len - extrap_s;
                (rem / 2.5).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };

            let lane_source_idx = match v.stage {
                GateVehicleStage::Approach { lane_idx }
                | GateVehicleStage::BridgeApproachToBooth {
                    app_idx: lane_idx, ..
                } => self
                    .approach_lanes
                    .get(lane_idx)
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
