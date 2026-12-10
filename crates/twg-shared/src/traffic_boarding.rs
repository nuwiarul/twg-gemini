//! Ship / Ferry Boarding & Building Entry Queue Simulation (`traffic_boarding`).
//!
//! Unified, deterministic 30 Hz traffic queue simulation with two target modes:
//! 1. **Kapal / Dermaga (`Vessel`)**:
//!    - 3D Vessel Pool (`vessel_pool`): each ship model has its own scale, Y rotation,
//!      waterline offset, and **vehicle capacity** (e.g. Ship A = 30 cars, Ship B = 60 cars).
//!    - 2 sea polylines: **Arrival (`vessel_arrival_geom`)** -> berth, and
//!      **Departure (`vessel_departure_geom`)** -> open sea.
//!    - As soon as the docked ship reaches capacity and the Green+Red boarding zone empties,
//!      the ship closes its ramp and departs while the next ship from the pool sails in!
//! 2. **Gedung / Parkir (`Building`)**:
//!    - Static destination capacity (`building_capacity`), optional initial occupancy.
//!    - When full and Green+Red are empty, pauses automatically for a random duration
//!      (`building_full_pause_min_sec..=max_sec`), then randomly releases
//!      `building_release_min..=max` slots so the waiting queue resumes boarding!
//!
//! Lane pipeline (matching the 5-color tactical diagram):
//! - **Pink (`spawn_lanes`, 1+)**: Vehicle spawn & approach (backpressure halts spawning when full).
//! - **Orange (auto Bezier `Pink -> Blue`)**: Fan-out transition — **CAN QUEUE** when Blue is full.
//! - **Blue (`waiting_lanes`, 1+)**: Parallel waiting/holding lanes with stateful Round-Robin
//!   release (default `2` vehicles per lane, remembers last lane across pauses/ship swaps).
//! - **Green (auto Bezier `Blue -> Red`)**: Fan-in boarding transition — **MUST STAY EMPTY**
//!   while waiting for a ship to dock or building capacity to free up.
//! - **Red (`entry_lanes`, 1+)**: Final ramp / entry lanes sharing 1 total vessel/building
//!   capacity; vehicles fade smoothly into the ship/building at the end of Red (**MUST STAY EMPTY**
//!   while waiting).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::geo::GeoAnchor;
use crate::models::Anim;
use crate::traffic_anim::{TrafficBehaviorState, TrafficVehicleEntry, TrafficVehiclePose};

pub const TRAFFIC_BOARDING_ANIM_TYPE: &str = "traffic_boarding";

const FIXED_DT: f64 = 1.0 / 30.0;
/// High bit tag so 3D ships rendered through the shared `TrafficVisualPool` never collide
/// with vehicle IDs.
pub const BOARDING_VESSEL_ID_BASE: u64 = 0x4000_0000_0000_0000;

// ---------------------------------------------------------------------------
// Enums & Live Operator Actions
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoardingTargetMode {
    #[default]
    Vessel,
    Building,
}

impl BoardingTargetMode {
    pub const ALL: &'static [Self] = &[Self::Vessel, Self::Building];

    pub fn label(self) -> &'static str {
        match self {
            Self::Vessel => "Kapal / Dermaga",
            Self::Building => "Gedung / Parkir",
        }
    }

    pub fn badge(self) -> &'static str {
        match self {
            Self::Vessel => "BOARDING KAPAL",
            Self::Building => "MASUK GEDUNG",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VesselOrderMode {
    #[default]
    RoundRobin,
    WeightedRandom,
}

impl VesselOrderMode {
    pub const ALL: &'static [Self] = &[Self::RoundRobin, Self::WeightedRandom];

    pub fn label(self) -> &'static str {
        match self {
            Self::RoundRobin => "Bergiliran (A -> B)",
            Self::WeightedRandom => "Acak Berbobot",
        }
    }
}

/// Per-vessel port activity upon docking at the berth.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VesselActivityMode {
    /// Immediately load queued vehicles upon docking.
    #[default]
    LoadOnly,
    /// Unload vehicles from the ship along `unload_lanes` first; once finished, load queued vehicles.
    UnloadThenLoad,
}

impl VesselActivityMode {
    pub const ALL: &'static [Self] = &[Self::LoadOnly, Self::UnloadThenLoad];

    pub fn label(self) -> &'static str {
        match self {
            Self::LoadOnly => "Langsung Muat",
            Self::UnloadThenLoad => "Bongkar -> Muat",
        }
    }
}

/// Deterministic live operator commands for `traffic_boarding` (synced via WS to Layar Besar).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BoardingLiveAction {
    /// Immediately finish unloading the docked ship so remaining unloaded cars clear and boarding starts.
    FinishUnloadEarly,
    /// Immediately stop boarding the currently docked ship so Green+Red drain and it departs early.
    ForceDepartVessel,
    /// Immediately release a random batch of slots in Building mode so waiting cars resume entering.
    ReleaseBuildingRandom,
    /// Pause or resume spawning new vehicles at Pink Spawn lanes (ship unloading continues normally).
    SetSpawnPaused { paused: bool },
}

// ---------------------------------------------------------------------------
// Route-Edit Lane Reference Encoding
// ---------------------------------------------------------------------------

const TAG_MASK: usize = 0x00F0_0000;
const IDX_MASK: usize = 0x000F_FFFF;
const TAG_SPAWN: usize = 0x0000_0000;
const TAG_WAITING: usize = 0x0010_0000;
const TAG_ENTRY: usize = 0x0020_0000;
const TAG_VESSEL_ARRIVAL: usize = 0x0030_0000;
const TAG_VESSEL_DEPARTURE: usize = 0x0040_0000;
const TAG_UNLOAD: usize = 0x0050_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoardingLaneRef {
    Spawn(usize),
    Waiting(usize),
    Entry(usize),
    VesselArrival,
    VesselDeparture,
    Unload(usize),
}

impl BoardingLaneRef {
    pub fn encode(self) -> usize {
        match self {
            Self::Spawn(i) => TAG_SPAWN | (i & IDX_MASK),
            Self::Waiting(i) => TAG_WAITING | (i & IDX_MASK),
            Self::Entry(i) => TAG_ENTRY | (i & IDX_MASK),
            Self::VesselArrival => TAG_VESSEL_ARRIVAL,
            Self::VesselDeparture => TAG_VESSEL_DEPARTURE,
            Self::Unload(i) => TAG_UNLOAD | (i & IDX_MASK),
        }
    }

    pub fn decode(raw: usize) -> Self {
        let idx = raw & IDX_MASK;
        match raw & TAG_MASK {
            TAG_WAITING => Self::Waiting(idx),
            TAG_ENTRY => Self::Entry(idx),
            TAG_VESSEL_ARRIVAL => Self::VesselArrival,
            TAG_VESSEL_DEPARTURE => Self::VesselDeparture,
            TAG_UNLOAD => Self::Unload(idx),
            _ => Self::Spawn(idx),
        }
    }
}

// ---------------------------------------------------------------------------
// Configuration Data Structures
// ---------------------------------------------------------------------------

fn default_true() -> bool {
    true
}
fn default_vessel_scale() -> f64 {
    1.0
}
fn default_vessel_capacity() -> u32 {
    30
}
fn default_vessel_unload_count() -> u32 {
    15
}
fn default_unload_interval() -> f64 {
    1.0
}
fn default_weight() -> f32 {
    1.0
}
fn default_vessel_speed() -> f64 {
    6.0
}
fn default_vessel_maneuver_distance() -> f64 {
    25.0
}
fn default_vessel_ramp_delay() -> f64 {
    2.5
}
fn default_vessel_next_delay() -> f64 {
    2.0
}
fn default_building_capacity() -> u32 {
    30
}
fn default_building_pause_min() -> f64 {
    4.0
}
fn default_building_pause_max() -> f64 {
    8.0
}
fn default_building_release_min() -> u32 {
    6
}
fn default_building_release_max() -> u32 {
    14
}
fn default_rr_batch() -> u32 {
    2
}
fn default_spawn_interval() -> f64 {
    1.1
}
fn default_approach_speed() -> f64 {
    8.5
}
fn default_boarding_speed() -> f64 {
    6.5
}
fn default_min_safe_gap() -> f64 {
    2.0
}
fn default_special_wait_timeout() -> f64 {
    5.0
}
fn default_empty_queue_depart_timeout() -> f64 {
    8.0
}
fn default_seed() -> u64 {
    2026_09_17
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardingLane {
    pub id: Uuid,
    pub name: String,
    pub geom: Vec<[f64; 3]>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// When true (on `waiting_lanes`), this lane is reserved for special filtered vehicles
    /// (e.g. motorbikes) that board LAST once the regular vehicle quota is full!
    #[serde(default)]
    pub is_special: bool,
}

impl BoardingLane {
    pub fn new(name: impl Into<String>, geom: Vec<[f64; 3]>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            geom,
            enabled: true,
            is_special: false,
        }
    }

    pub fn is_valid(&self) -> bool {
        self.geom.len() >= 2
    }

    pub fn sanitized(&self, fallback: String) -> Self {
        Self {
            id: if self.id.is_nil() {
                Uuid::new_v4()
            } else {
                self.id
            },
            name: if self.name.trim().is_empty() {
                fallback
            } else {
                self.name.clone()
            },
            geom: self.geom.clone(),
            enabled: self.enabled,
            is_special: self.is_special,
        }
    }
}

/// Duplicates a `BoardingLane` laterally by `offset_m` meters (1-click parallel waiting/ramp lanes!).
pub fn build_parallel_boarding_lane(
    src: &BoardingLane,
    offset_m: f64,
    to_right: bool,
    new_name: impl Into<String>,
) -> Option<BoardingLane> {
    if src.geom.len() < 2 {
        return None;
    }
    let anchor = GeoAnchor::new(src.geom[0][0], src.geom[0][1]);
    let local: Vec<[f64; 3]> = src
        .geom
        .iter()
        .map(|p| {
            let l = anchor.lng_lat_alt_to_local(p[0], p[1], p[2]);
            [l[0] as f64, l[1] as f64, l[2] as f64]
        })
        .collect();
    let sign = if to_right { 1.0 } else { -1.0 };
    let dist = offset_m.clamp(1.2, 40.0) * sign;

    let n = local.len();
    let mut out_geom = Vec::with_capacity(n);
    for i in 0..n {
        let (dx, dz) = if i == 0 {
            (local[1][0] - local[0][0], local[1][2] - local[0][2])
        } else if i + 1 == n {
            (
                local[n - 1][0] - local[n - 2][0],
                local[n - 1][2] - local[n - 2][2],
            )
        } else {
            (
                local[i + 1][0] - local[i - 1][0],
                local[i + 1][2] - local[i - 1][2],
            )
        };
        let len = (dx * dx + dz * dz).sqrt().max(1e-6);
        let fx = dx / len;
        let fz = dz / len;
        // Right normal of `(fx, fz)` in Bevy Y-up XZ is `(-fz, fx)`
        let rx = -fz;
        let rz = fx;
        let nx = local[i][0] + rx * dist;
        let ny = local[i][1];
        let nz = local[i][2] + rz * dist;
        let (lng, lat, alt) = anchor.local_to_lng_lat_alt([nx as f32, ny as f32, nz as f32]);
        out_geom.push([lng, lat, alt]);
    }
    Some(BoardingLane::new(new_name, out_geom))
}

/// Builds an editable dedicated `Spawn` lane for special vehicles (e.g. motorbikes) from the
/// start of a regular spawn lane (`spawn_src.geom[0]`) to the start of a special waiting lane
/// (`special_waiting.geom[0]`), with a middle control point bowed away from regular waiting lanes
/// so users can immediately drag/edit it to bypass regular vehicle queues.
pub fn build_special_spawn_lane(
    spawn_src: &BoardingLane,
    special_waiting: &BoardingLane,
    regular_waits: &[&BoardingLane],
    new_name: impl Into<String>,
) -> Option<BoardingLane> {
    if spawn_src.geom.len() < 2 || special_waiting.geom.len() < 2 {
        return None;
    }
    let start = spawn_src.geom[0];
    let end = special_waiting.geom[0];
    let anchor = GeoAnchor::new(start[0], start[1]);
    let l0 = anchor.lng_lat_alt_to_local(start[0], start[1], start[2]);
    let l2 = anchor.lng_lat_alt_to_local(end[0], end[1], end[2]);
    let p0 = [l0[0] as f64, l0[1] as f64, l0[2] as f64];
    let p2 = [l2[0] as f64, l2[1] as f64, l2[2] as f64];
    let dx = p2[0] - p0[0];
    let dz = p2[2] - p0[2];
    let len = (dx * dx + dz * dz).sqrt();
    if len < 0.5 {
        return None;
    }

    let pm = [
        0.5 * (p0[0] + p2[0]),
        0.5 * (p0[1] + p2[1]),
        0.5 * (p0[2] + p2[2]),
    ];
    let nx = -dz / len;
    let nz = dx / len;

    // Choose the normal direction pointing away from the centroid of regular lanes.
    let mut sum_x = 0.0_f64;
    let mut sum_z = 0.0_f64;
    let mut cnt = 0usize;
    for pt in spawn_src.geom.iter().skip(1) {
        let lp = anchor.lng_lat_alt_to_local(pt[0], pt[1], pt[2]);
        sum_x += lp[0] as f64;
        sum_z += lp[2] as f64;
        cnt += 1;
    }
    for w in regular_waits {
        for pt in &w.geom {
            let lp = anchor.lng_lat_alt_to_local(pt[0], pt[1], pt[2]);
            sum_x += lp[0] as f64;
            sum_z += lp[2] as f64;
            cnt += 1;
        }
    }
    let sign = if cnt > 0 {
        let cx = sum_x / cnt as f64;
        let cz = sum_z / cnt as f64;
        let d_pos = (pm[0] + nx - cx).powi(2) + (pm[2] + nz - cz).powi(2);
        let d_neg = (pm[0] - nx - cx).powi(2) + (pm[2] - nz - cz).powi(2);
        if d_pos >= d_neg { 1.0 } else { -1.0 }
    } else {
        1.0
    };

    let detour = (len * 0.16).clamp(3.0, 10.0) * sign;
    let p1 = [pm[0] + nx * detour, pm[1], pm[2] + nz * detour];
    let (mid_lng, mid_lat, mid_alt) =
        anchor.local_to_lng_lat_alt([p1[0] as f32, p1[1] as f32, p1[2] as f32]);

    let mut lane = BoardingLane::new(new_name, vec![start, [mid_lng, mid_lat, mid_alt], end]);
    lane.is_special = true;
    Some(lane)
}

/// Ensures `cfg.spawn_lanes` has at least one valid `is_special` lane when a special waiting lane
/// is active, creating one from the first regular spawn lane to the first special waiting lane.
pub fn ensure_special_spawn_lane(cfg: &mut TrafficBoardingConfig) -> Option<usize> {
    if let Some(existing) = cfg
        .spawn_lanes
        .iter()
        .position(|l| l.is_special && l.is_valid())
    {
        return Some(existing);
    }
    let spawn_src = cfg
        .spawn_lanes
        .iter()
        .find(|l| l.enabled && l.is_valid() && !l.is_special)
        .or_else(|| cfg.spawn_lanes.iter().find(|l| l.is_valid() && !l.is_special))
        .cloned()?;
    let special_wait = cfg
        .waiting_lanes
        .iter()
        .find(|l| l.enabled && l.is_valid() && l.is_special)
        .or_else(|| cfg.waiting_lanes.iter().find(|l| l.is_valid() && l.is_special))
        .cloned()?;
    let regular_waits: Vec<&BoardingLane> = cfg
        .waiting_lanes
        .iter()
        .filter(|l| l.is_valid() && !l.is_special)
        .collect();
    let lane = build_special_spawn_lane(
        &spawn_src,
        &special_wait,
        &regular_waits,
        "Spawn Khusus (Motor)",
    )?;
    cfg.spawn_lanes.push(lane);
    Some(cfg.spawn_lanes.len() - 1)
}

/// One 3D ship entry in `vessel_pool`, each with its own vehicle capacity & activity mode!
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardingVesselEntry {
    pub id: Uuid,
    pub model_path: String,
    pub name: String,
    #[serde(default = "default_vessel_scale")]
    pub scale: f64,
    #[serde(default)]
    pub rot_y_offset_deg: f64,
    /// Relative Y rotation (degrees, `-180..=180`) applied when approaching & parked at the dock.
    /// Open-water sailing still uses the ship's intrinsic bow orientation (`rot_y_offset_deg`).
    #[serde(default)]
    pub dock_rot_y_deg: f64,
    /// Relative Y rotation (degrees, `-180..=180`) applied during the initial departure maneuver
    /// leaving the berth before aligning bow-forward for open-water cruising.
    #[serde(default)]
    pub departure_rot_y_deg: f64,
    /// Distance (meters) near the berth over which the ship smoothly pivots into docking pose
    /// on arrival and pivots out into bow-forward cruising on departure.
    #[serde(default = "default_vessel_maneuver_distance")]
    pub maneuver_distance_m: f64,
    #[serde(default)]
    pub y_offset_m: f64,
    #[serde(default = "default_vessel_capacity")]
    pub capacity: u32,
    /// Quota reserved out of `capacity` for special filtered waiting-lane vehicles (loaded LAST
    /// once the regular `capacity - special_capacity` quota is full). Only active when at least
    /// one Blue waiting lane is marked `is_special`.
    #[serde(default)]
    pub special_capacity: u32,
    #[serde(default)]
    pub activity_mode: VesselActivityMode,
    #[serde(default = "default_vessel_unload_count")]
    pub unload_count: u32,
    /// Optional special-vehicle quota unloaded LAST during `UnloadThenLoad` (`None` = auto matches `special_capacity.min(unload_count)`).
    #[serde(default)]
    pub special_unload_count: Option<u32>,
    #[serde(default = "default_weight")]
    pub weight: f32,
}

impl BoardingVesselEntry {
    pub fn new(model_path: impl Into<String>, name: impl Into<String>, capacity: u32) -> Self {
        Self {
            id: Uuid::new_v4(),
            model_path: model_path.into(),
            name: name.into(),
            scale: 1.0,
            rot_y_offset_deg: 0.0,
            dock_rot_y_deg: 0.0,
            departure_rot_y_deg: 0.0,
            maneuver_distance_m: default_vessel_maneuver_distance(),
            y_offset_m: 0.0,
            capacity: capacity.clamp(1, 500),
            special_capacity: 0,
            activity_mode: VesselActivityMode::LoadOnly,
            unload_count: default_vessel_unload_count(),
            special_unload_count: None,
            weight: 1.0,
        }
    }

    pub fn sanitized(&self, idx: usize) -> Self {
        Self {
            id: if self.id.is_nil() {
                Uuid::new_v4()
            } else {
                self.id
            },
            model_path: self.model_path.trim().to_string(),
            name: if self.name.trim().is_empty() {
                format!("Kapal {}", idx + 1)
            } else {
                self.name.clone()
            },
            scale: if self.scale.is_finite() {
                self.scale.clamp(0.01, 50.0)
            } else {
                1.0
            },
            rot_y_offset_deg: if self.rot_y_offset_deg.is_finite() {
                self.rot_y_offset_deg.rem_euclid(360.0)
            } else {
                0.0
            },
            dock_rot_y_deg: if self.dock_rot_y_deg.is_finite() {
                self.dock_rot_y_deg.clamp(-180.0, 180.0)
            } else {
                0.0
            },
            departure_rot_y_deg: if self.departure_rot_y_deg.is_finite() {
                self.departure_rot_y_deg.clamp(-180.0, 180.0)
            } else {
                0.0
            },
            maneuver_distance_m: if self.maneuver_distance_m.is_finite() {
                self.maneuver_distance_m.clamp(2.0, 200.0)
            } else {
                default_vessel_maneuver_distance()
            },
            y_offset_m: if self.y_offset_m.is_finite() {
                self.y_offset_m.clamp(-30.0, 50.0)
            } else {
                0.0
            },
            capacity: self.capacity.clamp(1, 500),
            special_capacity: self.special_capacity.min(self.capacity.clamp(1, 500)),
            activity_mode: self.activity_mode,
            unload_count: self.unload_count.clamp(1, 500),
            special_unload_count: self
                .special_unload_count
                .map(|c| c.min(self.unload_count.clamp(1, 500))),
            weight: if self.weight.is_finite() {
                self.weight.clamp(0.05, 100.0)
            } else {
                1.0
            },
        }
    }
}

/// Complete configuration for `Masuk Kapal / Gedung` (`traffic_boarding`),
/// persisted inside `anim.data["traffic_boarding"]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrafficBoardingConfig {
    #[serde(default)]
    pub target_mode: BoardingTargetMode,

    /// Pink — Spawn / Approach lanes (1 or more).
    #[serde(default)]
    pub spawn_lanes: Vec<BoardingLane>,
    /// Blue — Waiting / Holding lanes (1 or more, stateful Round-Robin release).
    #[serde(default)]
    pub waiting_lanes: Vec<BoardingLane>,
    /// Red — Final ramp / entry lanes into vessel or building (1 or more, shares 1 total capacity).
    #[serde(default)]
    pub entry_lanes: Vec<BoardingLane>,
    /// Purple — Ship Unloading / Exit lanes (from docked vessel berth to designated exit end).
    #[serde(default)]
    pub unload_lanes: Vec<BoardingLane>,

    /// Cyan — Ship Arrival sea path (start in sea -> end = docking berth).
    #[serde(default)]
    pub vessel_arrival_geom: Vec<[f64; 3]>,
    /// Teal/Amber — Ship Departure sea path (start = docking berth -> end in sea).
    #[serde(default)]
    pub vessel_departure_geom: Vec<[f64; 3]>,

    /// 3D Vehicle Pool (reuses standard calibrated `TrafficVehicleEntry`).
    #[serde(default)]
    pub vehicle_pool: Vec<TrafficVehicleEntry>,
    /// Allowed vehicle model paths that may enter this boarding animation's queue/boarding system.
    /// Empty = allow ALL vehicles; non-empty = ONLY matching vehicles (e.g. heavy trucks for LCM pier).
    #[serde(default)]
    pub allowed_model_paths: Vec<String>,
    /// Vehicle model paths routed exclusively to `waiting_lanes` marked `is_special == true`
    /// (e.g. motorbikes) and loaded at the end of each ship/building quota.
    #[serde(default)]
    pub special_model_paths: Vec<String>,
    /// 3D Vessel Pool (Mode Kapal): each vessel has its own model & capacity (e.g. 30, 60 cars).
    #[serde(default)]
    pub vessel_pool: Vec<BoardingVesselEntry>,
    #[serde(default)]
    pub vessel_order: VesselOrderMode,

    // Vessel mode parameters
    #[serde(default = "default_vessel_speed")]
    pub vessel_speed_mps: f64,
    #[serde(default = "default_vessel_ramp_delay")]
    pub vessel_ramp_delay_sec: f64,
    #[serde(default = "default_vessel_next_delay")]
    pub vessel_next_arrival_delay_sec: f64,
    #[serde(default = "default_unload_interval")]
    pub unload_interval_sec: f64,
    #[serde(default = "default_true")]
    pub vessel_start_docked: bool,

    // Building mode parameters
    #[serde(default = "default_building_capacity")]
    pub building_capacity: u32,
    /// Reserved tail-end quota out of `building_capacity` for special waiting-lane vehicles.
    #[serde(default)]
    pub building_special_quota: u32,
    #[serde(default)]
    pub building_initial_occupancy: u32,
    #[serde(default = "default_building_pause_min")]
    pub building_full_pause_min_sec: f64,
    #[serde(default = "default_building_pause_max")]
    pub building_full_pause_max_sec: f64,
    #[serde(default = "default_building_release_min")]
    pub building_release_min: u32,
    #[serde(default = "default_building_release_max")]
    pub building_release_max: u32,

    // Queue & Round-Robin parameters
    #[serde(default = "default_rr_batch")]
    pub round_robin_batch: u32,
    #[serde(default = "default_spawn_interval")]
    pub spawn_interval_sec: f64,
    #[serde(default = "default_approach_speed")]
    pub approach_speed_mps: f64,
    #[serde(default = "default_boarding_speed")]
    pub boarding_speed_mps: f64,
    #[serde(default = "default_min_safe_gap")]
    pub min_safe_gap_m: f64,
    /// Seconds to wait when special waiting lane (e.g. motorbikes) is empty during the special
    /// boarding phase before falling back to regular vehicles (`0.0` = wait indefinitely).
    #[serde(default = "default_special_wait_timeout")]
    pub special_wait_timeout_sec: f64,
    /// Seconds to wait when all waiting queues are empty while a docked vessel is not yet full
    /// before closing the ramp and departing (`0.0` = wait until full).
    #[serde(default = "default_empty_queue_depart_timeout")]
    pub empty_queue_depart_timeout_sec: f64,
    #[serde(default = "default_true")]
    pub prefill_waiting_queue: bool,
    #[serde(default = "default_seed")]
    pub seed: u64,
}

impl Default for TrafficBoardingConfig {
    fn default() -> Self {
        Self {
            target_mode: BoardingTargetMode::Vessel,
            spawn_lanes: Vec::new(),
            waiting_lanes: Vec::new(),
            entry_lanes: Vec::new(),
            unload_lanes: Vec::new(),
            vessel_arrival_geom: Vec::new(),
            vessel_departure_geom: Vec::new(),
            vehicle_pool: Vec::new(),
            allowed_model_paths: Vec::new(),
            special_model_paths: Vec::new(),
            vessel_pool: Vec::new(),
            vessel_order: VesselOrderMode::RoundRobin,
            vessel_speed_mps: default_vessel_speed(),
            vessel_ramp_delay_sec: default_vessel_ramp_delay(),
            vessel_next_arrival_delay_sec: default_vessel_next_delay(),
            unload_interval_sec: default_unload_interval(),
            vessel_start_docked: true,
            building_capacity: default_building_capacity(),
            building_special_quota: 0,
            building_initial_occupancy: 0,
            building_full_pause_min_sec: default_building_pause_min(),
            building_full_pause_max_sec: default_building_pause_max(),
            building_release_min: default_building_release_min(),
            building_release_max: default_building_release_max(),
            round_robin_batch: default_rr_batch(),
            spawn_interval_sec: default_spawn_interval(),
            approach_speed_mps: default_approach_speed(),
            boarding_speed_mps: default_boarding_speed(),
            min_safe_gap_m: default_min_safe_gap(),
            special_wait_timeout_sec: default_special_wait_timeout(),
            empty_queue_depart_timeout_sec: default_empty_queue_depart_timeout(),
            prefill_waiting_queue: true,
            seed: default_seed(),
        }
    }
}

/// Matches a vehicle model path against a filter entry (case-insensitive full path match,
/// or filename match when `filter` contains no path separator).
pub fn model_path_matches_filter(filter: &str, model_path: &str) -> bool {
    let f = filter.trim();
    if f.is_empty() {
        return false;
    }
    if f.eq_ignore_ascii_case(model_path) {
        return true;
    }
    if !f.contains('/') && !f.contains('\\') {
        let fname = model_path.rsplit(['/', '\\']).next().unwrap_or(model_path);
        return f.eq_ignore_ascii_case(fname);
    }
    false
}

impl TrafficBoardingConfig {
    pub fn has_special_waiting_lanes(&self) -> bool {
        self.waiting_lanes
            .iter()
            .any(|l| l.enabled && l.is_valid() && l.is_special)
    }

    pub fn model_is_allowed(&self, model_path: &str) -> bool {
        if self.allowed_model_paths.is_empty() {
            return true;
        }
        self.allowed_model_paths
            .iter()
            .any(|p| model_path_matches_filter(p, model_path))
    }

    pub fn has_any_allowed_pool_vehicle(&self) -> bool {
        self.vehicle_pool
            .iter()
            .any(|v| self.model_is_allowed(&v.model_path))
    }

    pub fn model_is_special(&self, model_path: &str) -> bool {
        self.special_model_paths
            .iter()
            .any(|p| model_path_matches_filter(p, model_path))
    }

    pub fn sanitized(&self) -> Self {
        let b_cap = self.building_capacity.clamp(1, 500);
        let b_spec = self.building_special_quota.min(b_cap);
        let b_init = self.building_initial_occupancy.min(b_cap.saturating_sub(1));
        let p_min = if self.building_full_pause_min_sec.is_finite() {
            self.building_full_pause_min_sec.clamp(0.5, 120.0)
        } else {
            default_building_pause_min()
        };
        let p_max = if self.building_full_pause_max_sec.is_finite() {
            self.building_full_pause_max_sec.clamp(p_min, 120.0)
        } else {
            p_min.max(default_building_pause_max())
        };
        let r_min = self.building_release_min.clamp(1, b_cap);
        let r_max = self.building_release_max.clamp(r_min, b_cap);

        Self {
            target_mode: self.target_mode,
            spawn_lanes: self
                .spawn_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Spawn {}", i + 1)))
                .collect(),
            waiting_lanes: self
                .waiting_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Antrean {}", i + 1)))
                .collect(),
            entry_lanes: self
                .entry_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Masuk {}", i + 1)))
                .collect(),
            unload_lanes: self
                .unload_lanes
                .iter()
                .enumerate()
                .map(|(i, l)| l.sanitized(format!("Bongkar {}", i + 1)))
                .collect(),
            vessel_arrival_geom: self.vessel_arrival_geom.clone(),
            vessel_departure_geom: self.vessel_departure_geom.clone(),
            vehicle_pool: self
                .vehicle_pool
                .iter()
                .map(TrafficVehicleEntry::sanitized)
                .filter(|v| !v.model_path.is_empty())
                .collect(),
            allowed_model_paths: {
                let mut dedup: Vec<String> = Vec::new();
                for s in &self.allowed_model_paths {
                    let t = s.trim();
                    if !t.is_empty() && !dedup.iter().any(|e| e.eq_ignore_ascii_case(t)) {
                        dedup.push(t.to_string());
                    }
                }
                dedup
            },
            special_model_paths: self
                .special_model_paths
                .iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            vessel_pool: self
                .vessel_pool
                .iter()
                .enumerate()
                .map(|(i, v)| v.sanitized(i))
                .filter(|v| !v.model_path.is_empty())
                .collect(),
            vessel_order: self.vessel_order,
            vessel_speed_mps: if self.vessel_speed_mps.is_finite() {
                self.vessel_speed_mps.clamp(1.0, 35.0)
            } else {
                default_vessel_speed()
            },
            vessel_ramp_delay_sec: if self.vessel_ramp_delay_sec.is_finite() {
                self.vessel_ramp_delay_sec.clamp(0.2, 30.0)
            } else {
                default_vessel_ramp_delay()
            },
            vessel_next_arrival_delay_sec: if self.vessel_next_arrival_delay_sec.is_finite() {
                self.vessel_next_arrival_delay_sec.clamp(0.0, 60.0)
            } else {
                default_vessel_next_delay()
            },
            unload_interval_sec: if self.unload_interval_sec.is_finite() {
                self.unload_interval_sec.clamp(0.25, 20.0)
            } else {
                default_unload_interval()
            },
            vessel_start_docked: self.vessel_start_docked,
            building_capacity: b_cap,
            building_special_quota: b_spec,
            building_initial_occupancy: b_init,
            building_full_pause_min_sec: p_min,
            building_full_pause_max_sec: p_max,
            building_release_min: r_min,
            building_release_max: r_max,
            round_robin_batch: self.round_robin_batch.clamp(1, 20),
            spawn_interval_sec: if self.spawn_interval_sec.is_finite() {
                self.spawn_interval_sec.clamp(0.25, 30.0)
            } else {
                default_spawn_interval()
            },
            approach_speed_mps: if self.approach_speed_mps.is_finite() {
                self.approach_speed_mps.clamp(1.5, 45.0)
            } else {
                default_approach_speed()
            },
            boarding_speed_mps: if self.boarding_speed_mps.is_finite() {
                self.boarding_speed_mps.clamp(1.5, 40.0)
            } else {
                default_boarding_speed()
            },
            min_safe_gap_m: if self.min_safe_gap_m.is_finite() {
                self.min_safe_gap_m.clamp(0.8, 25.0)
            } else {
                default_min_safe_gap()
            },
            special_wait_timeout_sec: if self.special_wait_timeout_sec.is_finite() {
                self.special_wait_timeout_sec.clamp(0.0, 120.0)
            } else {
                default_special_wait_timeout()
            },
            empty_queue_depart_timeout_sec: if self.empty_queue_depart_timeout_sec.is_finite() {
                self.empty_queue_depart_timeout_sec.clamp(0.0, 180.0)
            } else {
                default_empty_queue_depart_timeout()
            },
            prefill_waiting_queue: self.prefill_waiting_queue,
            seed: if self.seed == 0 {
                default_seed()
            } else {
                self.seed
            },
        }
    }

    pub fn missing_parts_labels(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.spawn_lanes.iter().any(|l| l.enabled && l.is_valid()) {
            out.push("Jalur Spawn (Pink)".into());
        }
        if !self.waiting_lanes.iter().any(|l| l.enabled && l.is_valid()) {
            out.push("Jalur Antrean (Biru)".into());
        }
        if !self.entry_lanes.iter().any(|l| l.enabled && l.is_valid()) {
            out.push("Jalur Masuk (Merah)".into());
        }
        if self.vehicle_pool.is_empty() {
            out.push("Pool Model Kendaraan".into());
        }
        if self.target_mode == BoardingTargetMode::Vessel {
            if self.vessel_arrival_geom.len() < 2 {
                out.push("Jalur Kapal Datang".into());
            }
            if self.vessel_departure_geom.len() < 2 {
                out.push("Jalur Kapal Pergi".into());
            }
            if self.vessel_pool.is_empty() {
                out.push("Pool Model Kapal".into());
            }
            let needs_unload = self
                .vessel_pool
                .iter()
                .any(|v| v.activity_mode == VesselActivityMode::UnloadThenLoad);
            if needs_unload && !self.unload_lanes.iter().any(|l| l.enabled && l.is_valid()) {
                out.push("Jalur Bongkar Kapal (Ungu)".into());
            }
        }
        out
    }

    pub fn has_playable_setup(&self) -> bool {
        self.missing_parts_labels().is_empty()
    }

    pub fn first_valid_geom(&self) -> Option<Vec<[f64; 3]>> {
        self.waiting_lanes
            .iter()
            .find(|l| l.enabled && l.geom.len() >= 2)
            .or_else(|| self.entry_lanes.iter().find(|l| l.enabled && l.geom.len() >= 2))
            .or_else(|| self.spawn_lanes.iter().find(|l| l.enabled && l.geom.len() >= 2))
            .map(|l| l.geom.clone())
            .or_else(|| {
                if self.vessel_arrival_geom.len() >= 2 {
                    Some(self.vessel_arrival_geom.clone())
                } else if self.vessel_departure_geom.len() >= 2 {
                    Some(self.vessel_departure_geom.clone())
                } else {
                    None
                }
            })
    }

    pub fn all_geoms(&self) -> Vec<&[[f64; 3]]> {
        let mut out = Vec::new();
        for l in &self.spawn_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.waiting_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.entry_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        for l in &self.unload_lanes {
            if l.geom.len() >= 2 {
                out.push(l.geom.as_slice());
            }
        }
        if self.vessel_arrival_geom.len() >= 2 {
            out.push(self.vessel_arrival_geom.as_slice());
        }
        if self.vessel_departure_geom.len() >= 2 {
            out.push(self.vessel_departure_geom.as_slice());
        }
        out
    }

    pub fn config_signature(&self, anchor: GeoAnchor) -> u64 {
        let mut h = DefaultHasher::new();
        anchor.origin_mx.to_bits().hash(&mut h);
        anchor.origin_my.to_bits().hash(&mut h);
        (self.target_mode as u8).hash(&mut h);
        (self.vessel_order as u8).hash(&mut h);
        self.vessel_speed_mps.to_bits().hash(&mut h);
        self.vessel_ramp_delay_sec.to_bits().hash(&mut h);
        self.vessel_next_arrival_delay_sec.to_bits().hash(&mut h);
        self.unload_interval_sec.to_bits().hash(&mut h);
        self.vessel_start_docked.hash(&mut h);
        self.building_capacity.hash(&mut h);
        self.building_special_quota.hash(&mut h);
        self.building_initial_occupancy.hash(&mut h);
        self.allowed_model_paths.hash(&mut h);
        self.special_model_paths.hash(&mut h);
        self.building_full_pause_min_sec.to_bits().hash(&mut h);
        self.building_full_pause_max_sec.to_bits().hash(&mut h);
        self.building_release_min.hash(&mut h);
        self.building_release_max.hash(&mut h);
        self.round_robin_batch.hash(&mut h);
        self.spawn_interval_sec.to_bits().hash(&mut h);
        self.approach_speed_mps.to_bits().hash(&mut h);
        self.boarding_speed_mps.to_bits().hash(&mut h);
        self.min_safe_gap_m.to_bits().hash(&mut h);
        self.special_wait_timeout_sec.to_bits().hash(&mut h);
        self.empty_queue_depart_timeout_sec.to_bits().hash(&mut h);
        self.prefill_waiting_queue.hash(&mut h);
        self.seed.hash(&mut h);

        for list in [
            &self.spawn_lanes,
            &self.waiting_lanes,
            &self.entry_lanes,
            &self.unload_lanes,
        ] {
            list.len().hash(&mut h);
            for l in list {
                l.id.hash(&mut h);
                l.enabled.hash(&mut h);
                l.is_special.hash(&mut h);
                l.geom.len().hash(&mut h);
                for pt in &l.geom {
                    pt[0].to_bits().hash(&mut h);
                    pt[1].to_bits().hash(&mut h);
                    pt[2].to_bits().hash(&mut h);
                }
            }
        }
        for g in [&self.vessel_arrival_geom, &self.vessel_departure_geom] {
            g.len().hash(&mut h);
            for pt in g {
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
        self.vessel_pool.len().hash(&mut h);
        for s in &self.vessel_pool {
            s.id.hash(&mut h);
            s.model_path.hash(&mut h);
            s.scale.to_bits().hash(&mut h);
            s.rot_y_offset_deg.to_bits().hash(&mut h);
            s.dock_rot_y_deg.to_bits().hash(&mut h);
            s.departure_rot_y_deg.to_bits().hash(&mut h);
            s.maneuver_distance_m.to_bits().hash(&mut h);
            s.y_offset_m.to_bits().hash(&mut h);
            s.capacity.hash(&mut h);
            s.special_capacity.hash(&mut h);
            (s.activity_mode as u8).hash(&mut h);
            s.unload_count.hash(&mut h);
            s.special_unload_count.hash(&mut h);
            s.weight.to_bits().hash(&mut h);
        }
        h.finish()
    }
}

pub fn is_traffic_boarding_anim(anim: &Anim) -> bool {
    anim.anim_type
        .eq_ignore_ascii_case(TRAFFIC_BOARDING_ANIM_TYPE)
}

pub fn parse_traffic_boarding_config(anim: &Anim) -> TrafficBoardingConfig {
    let mut cfg: TrafficBoardingConfig = anim
        .data
        .get("traffic_boarding")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.waiting_lanes.is_empty() && anim.geom.len() >= 2 {
        cfg.waiting_lanes
            .push(BoardingLane::new("Antrean 1", anim.geom.clone()));
    }
    cfg.sanitized()
}

pub fn write_traffic_boarding_config(anim: &mut Anim, cfg: &TrafficBoardingConfig) {
    let clean = cfg.sanitized();
    anim.anim_type = TRAFFIC_BOARDING_ANIM_TYPE.to_string();
    anim.marker_id = None;
    if let Some(first) = clean.first_valid_geom() {
        anim.geom = first;
    } else {
        anim.geom.clear();
    }
    let mut obj = anim.data.as_object().cloned().unwrap_or_default();
    if let Ok(val) = serde_json::to_value(&clean) {
        obj.insert("traffic_boarding".into(), val);
    }
    anim.data = serde_json::Value::Object(obj);
}

// ---------------------------------------------------------------------------
// Live Runtime Status for HUD / Play Panel
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct TrafficBoardingLiveStatus {
    pub target_mode: BoardingTargetMode,
    /// Human-readable phase summary (e.g. `"Boarding KMP A (18/30)"`, `"Kapal B Mendekat"`, `"Penuh — Jeda 4.2 dtk"`).
    pub phase_label: String,
    pub active_vessel_name: Option<String>,
    pub current_occupancy: u32,
    pub current_reserved: u32,
    pub current_capacity: u32,
    pub has_special_quota: bool,
    pub boarding_special_phase: bool,
    pub current_regular_boarded: u32,
    pub current_regular_quota: u32,
    pub current_special_boarded: u32,
    pub current_special_quota: u32,
    pub boarding_open: bool,
    pub is_unloading: bool,
    pub vehicles_in_boarding_zone: usize,
    pub vehicles_waiting: usize,
    pub total_boarded: u64,
    pub total_unloaded: u64,
    pub vessels_departed: u64,
    pub spawn_blocked_backpressure: bool,
    pub spawn_paused: bool,
    pub active_rr_lane_idx: usize,
    pub pause_remaining_sec: f32,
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

    fn range_u32(&mut self, lo: u32, hi: u32) -> u32 {
        if hi <= lo {
            lo
        } else {
            let span = (hi - lo) as u64 + 1;
            lo + (self.next_u64() % span) as u32
        }
    }
}

// ---------------------------------------------------------------------------
// Compiled Polylines & Smooth Bezier Auto-Bridges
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

/// Generates local-space preview curves for automatic Orange (`Pink -> Blue`) and Green (`Blue -> Red`) transitions.
pub fn preview_auto_boarding_bridges(
    cfg: &TrafficBoardingConfig,
    anchor: GeoAnchor,
) -> (Vec<Vec<[f32; 3]>>, Vec<Vec<[f32; 3]>>) {
    let spawns: Vec<(bool, CompiledPoly)> = cfg
        .spawn_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| Some((l.is_special, CompiledPoly::from_geo(&l.geom, anchor)?)))
        .collect();
    let waits: Vec<(bool, CompiledPoly)> = cfg
        .waiting_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| Some((l.is_special, CompiledPoly::from_geo(&l.geom, anchor)?)))
        .collect();
    let entries: Vec<CompiledPoly> = cfg
        .entry_lanes
        .iter()
        .filter(|l| l.enabled && l.is_valid())
        .filter_map(|l| CompiledPoly::from_geo(&l.geom, anchor))
        .collect();

    let dedicated_spawn_split = spawns.iter().any(|(s, _)| *s)
        && spawns.iter().any(|(s, _)| !*s)
        && waits.iter().any(|(w, _)| *w)
        && waits.iter().any(|(w, _)| !*w);

    let mut orange = Vec::new();
    for (sp_spec, sp) in &spawns {
        for (wt_spec, wt) in &waits {
            if dedicated_spawn_split && sp_spec != wt_spec {
                continue;
            }
            if let Some(br) = build_smooth_bridge(sp, wt) {
                orange.push(
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
    let mut green = Vec::new();
    for (_, wt) in &waits {
        for en in &entries {
            if let Some(br) = build_smooth_bridge(wt, en) {
                green.push(
                    br.pts
                        .iter()
                        .map(|p| [p[0] as f32, p[1].max(0.45) as f32, p[2] as f32])
                        .collect(),
                );
            }
        }
    }
    (orange, green)
}

/// Shortest signed angular delta in degrees within `[-180, 180]`.
pub fn shortest_angle_delta_deg(from_deg: f64, to_deg: f64) -> f64 {
    let mut d = (to_deg - from_deg) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d < -180.0 {
        d += 360.0;
    }
    d
}

/// Smoothstep shortest-angle yaw interpolation in degrees.
pub fn smooth_lerp_angle_deg(from_deg: f64, to_deg: f64, t: f64) -> f64 {
    let u = t.clamp(0.0, 1.0);
    let s = u * u * (3.0 - 2.0 * u);
    from_deg + shortest_angle_delta_deg(from_deg, to_deg) * s
}

/// Stage of a vessel's motion for docking/undocking yaw maneuver calculation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VesselManeuverStage {
    Arriving,
    Docked,
    Departing,
}

/// Computes realistic maritime world yaw (degrees) for a 3D ship:
/// - In open water (`Arriving` before final `maneuver_distance_m`, or `Departing` after initial
///   `maneuver_distance_m`), the ship keeps its intrinsic 3D forward bow orientation (`route_heading + base_rot_y_deg`).
/// - Approaching the berth, it smoothly pivots into `arrival_end_heading + base_rot_y_deg + dock_rot_y_deg`.
/// - While `Docked`, it holds that exact parked orientation.
/// - On `Departing`, it starts from the exact docked orientation (zero snap!), smoothly maneuvers through
///   `departure_rot_y_deg`, and aligns bow-forward for open-water cruising.
#[allow(clippy::too_many_arguments)]
pub fn compute_vessel_maneuver_yaw_deg(
    stage: VesselManeuverStage,
    s: f64,
    route_total_len: f64,
    route_heading_deg: f64,
    arrival_end_heading_deg: f64,
    departure_start_heading_deg: f64,
    base_rot_y_deg: f64,
    dock_rot_y_deg: f64,
    departure_rot_y_deg: f64,
    maneuver_distance_m: f64,
) -> f64 {
    let cruise_yaw = route_heading_deg + base_rot_y_deg;
    let dock_yaw = arrival_end_heading_deg + base_rot_y_deg + dock_rot_y_deg;

    match stage {
        VesselManeuverStage::Docked => dock_yaw,
        VesselManeuverStage::Arriving => {
            let man_dist = maneuver_distance_m
                .clamp(2.0, 200.0)
                .min((route_total_len * 0.70).max(1.0));
            let rem = (route_total_len - s).max(0.0);
            if rem >= man_dist {
                cruise_yaw
            } else {
                let u = 1.0 - (rem / man_dist);
                smooth_lerp_angle_deg(cruise_yaw, dock_yaw, u)
            }
        }
        VesselManeuverStage::Departing => {
            let man_dist = maneuver_distance_m
                .clamp(2.0, 200.0)
                .min((route_total_len * 0.70).max(1.0));
            let s_clamped = s.max(0.0);
            if s_clamped >= man_dist {
                cruise_yaw
            } else {
                let u = s_clamped / man_dist;
                if departure_rot_y_deg.abs() < 0.5 {
                    let turn_u = ((u - 0.15) / 0.85).clamp(0.0, 1.0);
                    smooth_lerp_angle_deg(dock_yaw, cruise_yaw, turn_u)
                } else {
                    let dep_maneuver_yaw =
                        departure_start_heading_deg + base_rot_y_deg + departure_rot_y_deg;
                    if u <= 0.45 {
                        smooth_lerp_angle_deg(dock_yaw, dep_maneuver_yaw, u / 0.45)
                    } else {
                        smooth_lerp_angle_deg(dep_maneuver_yaw, cruise_yaw, (u - 0.45) / 0.55)
                    }
                }
            }
        }
    }
}

/// Resolves an idle 3D pose at the docking berth for the first ship (or selected vessel index)
/// so the user can visually calibrate ship scale/rotation/waterline in the Plot Editor.
pub fn resolve_idle_boarding_vessel_pose(
    cfg: &TrafficBoardingConfig,
    anchor: GeoAnchor,
    vessel_idx: usize,
) -> Option<TrafficVehiclePose> {
    if cfg.target_mode != BoardingTargetMode::Vessel {
        return None;
    }
    let clean = cfg.sanitized();
    let vessel = clean.vessel_pool.get(vessel_idx).or_else(|| clean.vessel_pool.first())?;
    let poly = CompiledPoly::from_geo(&clean.vessel_arrival_geom, anchor)?;
    let sample = poly.sample(poly.total_len);
    let yaw_deg = sample.fx.atan2(sample.fz).to_degrees()
        + vessel.rot_y_offset_deg
        + vessel.dock_rot_y_deg;
    Some(TrafficVehiclePose {
        vehicle_id: BOARDING_VESSEL_ID_BASE | 1,
        lane_source_idx: 0,
        model_path: vessel.model_path.clone(),
        x: sample.x as f32,
        y: (sample.y + vessel.y_offset_m) as f32,
        z: sample.z as f32,
        rot_y_deg: yaw_deg as f32,
        scale: vessel.scale as f32,
        fade_scale: 1.0,
        speed_mps: 0.0,
        behavior: TrafficBehaviorState::WaitingSignal,
    })
}

// ---------------------------------------------------------------------------
// Runtime Simulation Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct CompiledLane {
    source_idx: usize,
    poly: CompiledPoly,
    spawn_cooldown: f64,
    is_special: bool,
    pending_pool_idx: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BoardingVehicleStage {
    Spawn { lane_idx: usize },
    BridgeSpawnToWaiting { spawn_idx: usize, wait_idx: usize },
    Waiting { lane_idx: usize },
    BridgeWaitingToEntry { wait_idx: usize, entry_idx: usize },
    Entry { lane_idx: usize },
    Unload { lane_idx: usize },
}

#[derive(Debug, Clone)]
pub struct ExternalBoardingUnloadVehicle {
    pub unload_lane_idx: usize,
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub is_special: bool,
    pub overflow_s: f64,
}

#[derive(Debug, Clone)]
struct BoardingVehicle {
    id: u64,
    pool_idx: usize,
    custom_entry: Option<TrafficVehicleEntry>,
    is_special: bool,
    stage: BoardingVehicleStage,
    s: f64,
    speed: f64,
    length_m: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum VesselPhase {
    Arriving,
    OpeningRamp { remaining_sec: f64 },
    Unloading,
    Boarding,
    ClosingRamp { remaining_sec: f64 },
    Departing,
}

#[derive(Debug, Clone)]
struct ActiveVessel {
    id: u64,
    pool_idx: usize,
    capacity: u32,
    regular_quota: u32,
    special_quota: u32,
    activity_mode: VesselActivityMode,
    unload_count: u32,
    regular_unload_quota: u32,
    special_unload_quota: u32,
    unloaded_spawned: u32,
    unloaded_exited: u32,
    regular_unloaded_exited: u32,
    special_unloaded_exited: u32,
    forced_finish_unload: bool,
    phase: VesselPhase,
    s: f64,
    speed: f64,
    boarded: u32,
    regular_boarded: u32,
    special_boarded: u32,
    reserved: u32,
    regular_reserved: u32,
    special_reserved: u32,
    forced_depart: bool,
    depart_elapsed_sec: f64,
    empty_berth_idle_sec: f64,
    special_empty_wait_sec: f64,
    special_fallback_to_regular: bool,
    empty_queue_wait_sec: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum BuildingState {
    Accepting,
    FullPause { remaining_sec: f64 },
}

/// Deterministic 30 Hz engine for `Masuk Kapal / Gedung` (`traffic_boarding`).
#[derive(Debug, Clone)]
pub struct TrafficBoardingSimEngine {
    cfg: TrafficBoardingConfig,
    spawn_lanes: Vec<CompiledLane>,
    waiting_lanes: Vec<CompiledLane>,
    entry_lanes: Vec<CompiledLane>,
    unload_lanes: Vec<CompiledLane>,
    /// `spawn_idx * waiting_lanes.len() + wait_idx`
    bridges_spawn_wait: Vec<Option<CompiledPoly>>,
    /// `wait_idx * entry_lanes.len() + entry_idx`
    bridges_wait_entry: Vec<Option<CompiledPoly>>,

    vessel_arrival_poly: Option<CompiledPoly>,
    vessel_departure_poly: Option<CompiledPoly>,

    vehicles: Vec<BoardingVehicle>,
    vessels: Vec<ActiveVessel>,
    next_vessel_pool_cursor: usize,
    next_vessel_id: u64,

    // Building mode state
    building_state: BuildingState,
    building_occupancy: u32,
    building_regular_occupancy: u32,
    building_special_occupancy: u32,
    building_reserved: u32,
    building_regular_reserved: u32,
    building_special_reserved: u32,
    building_special_empty_wait_sec: f64,
    building_special_fallback_to_regular: bool,

    // Stateful Round-Robin (`Blue -> Green/Red`) & Unload lane cursor
    rr_lane_idx: usize,
    rr_sent_in_batch: u32,
    special_rr_lane_idx: usize,
    special_rr_sent_in_batch: u32,
    entry_rr_cursor: usize,
    unload_rr_cursor: usize,

    // Live metrics
    total_boarded: u64,
    total_unloaded: u64,
    vessels_departed: u64,
    spawn_blocked_backpressure: bool,
    spawn_paused: bool,
    external_spawn_feed: bool,
    external_unload_sink: bool,
    external_unload_blocked: bool,
    pending_unload_handoffs: Vec<ExternalBoardingUnloadVehicle>,

    applied_events: Vec<(f64, BoardingLiveAction)>,
    next_event_cursor: usize,

    rng: SplitMix64,
    next_vehicle_id: u64,
    sim_time: f64,
    render_alpha_sec: f64,
}

impl TrafficBoardingSimEngine {
    pub fn new(cfg: &TrafficBoardingConfig, anchor: GeoAnchor) -> Self {
        let clean = cfg.sanitized();

        let spawn_lanes: Vec<CompiledLane> = clean
            .spawn_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.15 * i as f64,
                    is_special: l.is_special,
                    pending_pool_idx: None,
                })
            })
            .collect();
        let waiting_lanes: Vec<CompiledLane> = clean
            .waiting_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.0,
                    is_special: l.is_special,
                    pending_pool_idx: None,
                })
            })
            .collect();
        let entry_lanes: Vec<CompiledLane> = clean
            .entry_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.0,
                    is_special: false,
                    pending_pool_idx: None,
                })
            })
            .collect();
        let unload_lanes: Vec<CompiledLane> = clean
            .unload_lanes
            .iter()
            .enumerate()
            .filter(|(_, l)| l.enabled && l.is_valid())
            .filter_map(|(i, l)| {
                Some(CompiledLane {
                    source_idx: i,
                    poly: CompiledPoly::from_geo(&l.geom, anchor)?,
                    spawn_cooldown: 0.0,
                    is_special: false,
                    pending_pool_idx: None,
                })
            })
            .collect();

        let dedicated_spawn_split = spawn_lanes.iter().any(|l| l.is_special)
            && spawn_lanes.iter().any(|l| !l.is_special)
            && waiting_lanes.iter().any(|l| l.is_special)
            && waiting_lanes.iter().any(|l| !l.is_special);

        let mut bridges_spawn_wait = Vec::with_capacity(spawn_lanes.len() * waiting_lanes.len());
        for sp in &spawn_lanes {
            for wt in &waiting_lanes {
                if dedicated_spawn_split && sp.is_special != wt.is_special {
                    bridges_spawn_wait.push(None);
                } else {
                    bridges_spawn_wait.push(build_smooth_bridge(&sp.poly, &wt.poly));
                }
            }
        }
        let mut bridges_wait_entry = Vec::with_capacity(waiting_lanes.len() * entry_lanes.len());
        for wt in &waiting_lanes {
            for en in &entry_lanes {
                bridges_wait_entry.push(build_smooth_bridge(&wt.poly, &en.poly));
            }
        }

        let vessel_arrival_poly = CompiledPoly::from_geo(&clean.vessel_arrival_geom, anchor);
        let vessel_departure_poly = CompiledPoly::from_geo(&clean.vessel_departure_geom, anchor);
        let init_occ = clean.building_initial_occupancy;
        let has_special_w = waiting_lanes.iter().any(|l| l.is_special);
        let has_regular_w = waiting_lanes.iter().any(|l| !l.is_special);
        let b_spec_q = if has_special_w {
            if !has_regular_w {
                clean.building_capacity
            } else {
                clean.building_special_quota.min(clean.building_capacity)
            }
        } else {
            0
        };
        let b_reg_q = clean.building_capacity.saturating_sub(b_spec_q);
        let init_reg = init_occ.min(b_reg_q);
        let init_spec = init_occ.saturating_sub(init_reg).min(b_spec_q);

        let mut engine = Self {
            rng: SplitMix64::new(clean.seed),
            cfg: clean,
            spawn_lanes,
            waiting_lanes,
            entry_lanes,
            unload_lanes,
            bridges_spawn_wait,
            bridges_wait_entry,
            vessel_arrival_poly,
            vessel_departure_poly,
            vehicles: Vec::new(),
            vessels: Vec::new(),
            next_vessel_pool_cursor: 0,
            next_vessel_id: 1,
            building_state: BuildingState::Accepting,
            building_occupancy: init_occ,
            building_regular_occupancy: init_reg,
            building_special_occupancy: init_spec,
            building_reserved: init_occ,
            building_regular_reserved: init_reg,
            building_special_reserved: init_spec,
            building_special_empty_wait_sec: 0.0,
            building_special_fallback_to_regular: false,
            rr_lane_idx: 0,
            rr_sent_in_batch: 0,
            special_rr_lane_idx: 0,
            special_rr_sent_in_batch: 0,
            entry_rr_cursor: 0,
            unload_rr_cursor: 0,
            total_boarded: 0,
            total_unloaded: 0,
            vessels_departed: 0,
            spawn_blocked_backpressure: false,
            spawn_paused: false,
            external_spawn_feed: false,
            external_unload_sink: false,
            external_unload_blocked: false,
            pending_unload_handoffs: Vec::new(),
            applied_events: Vec::new(),
            next_event_cursor: 0,
            next_vehicle_id: 1,
            sim_time: 0.0,
            render_alpha_sec: 0.0,
        };
        if engine.is_ready() {
            engine.seed_initial();
        }
        engine
    }

    pub fn set_external_spawn_feed(&mut self, enabled: bool) {
        if enabled && !self.external_spawn_feed && self.sim_time == 0.0 {
            self.vehicles.retain(|v| {
                !matches!(
                    v.stage,
                    BoardingVehicleStage::Spawn { .. }
                        | BoardingVehicleStage::BridgeSpawnToWaiting { .. }
                        | BoardingVehicleStage::Waiting { .. }
                )
            });
        }
        self.external_spawn_feed = enabled;
    }

    pub fn is_external_spawn_feed(&self) -> bool {
        self.external_spawn_feed
    }

    pub fn set_external_unload_sink(&mut self, enabled: bool, blocked: bool) {
        self.external_unload_sink = enabled;
        self.external_unload_blocked = blocked;
        if !enabled {
            self.pending_unload_handoffs.clear();
        }
    }

    pub fn take_unloaded_vehicles(&mut self) -> Vec<ExternalBoardingUnloadVehicle> {
        std::mem::take(&mut self.pending_unload_handoffs)
    }

    /// Finds the best open Blue `waiting_lanes` index for an incoming vehicle from `traffic_link`
    /// (`GateToBoarding`), preferring empty / shortest-queue lanes while respecting `is_special`.
    pub fn best_waiting_for_external(
        &self,
        model_path: &str,
        incoming_len: f64,
    ) -> Option<(usize, usize, f64)> {
        let gap = self.cfg.min_safe_gap_m;
        let has_split = self.has_special_waiting() && self.has_regular_waiting();
        let want_spec = if has_split {
            Some(self.cfg.model_is_special(model_path))
        } else {
            None
        };
        (0..self.waiting_lanes.len())
            .filter(|&wi| want_spec.is_none_or(|f| self.waiting_lanes[wi].is_special == f))
            .filter_map(|wi| {
                let wt_len = self.waiting_lanes[wi].poly.total_len;
                let mut min_rear = wt_len;
                let mut cnt = 0usize;
                for v in &self.vehicles {
                    if v.stage == (BoardingVehicleStage::Waiting { lane_idx: wi }) {
                        cnt += 1;
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_rear {
                            min_rear = r;
                        }
                    }
                }
                if min_rear >= 0.5 * incoming_len + gap {
                    Some((wi, cnt, min_rear))
                } else {
                    None
                }
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
    }

    /// Injects a vehicle arriving from an external `GateToBoarding` link directly into `waiting_lanes[wait_idx]`.
    pub fn accept_external_waiting_vehicle(
        &mut self,
        wait_idx: usize,
        entry: &TrafficVehicleEntry,
        speed: f64,
        overflow_s: f64,
    ) -> bool {
        if !self.cfg.model_is_allowed(&entry.model_path) {
            return false;
        }
        let Some(wt) = self.waiting_lanes.get(wait_idx) else {
            return false;
        };
        let len = entry.length_m.clamp(1.2, 24.0);
        let gap = self.cfg.min_safe_gap_m;
        let wt_len = wt.poly.total_len;
        let mut min_rear = wt_len;
        for v in &self.vehicles {
            if v.stage == (BoardingVehicleStage::Waiting { lane_idx: wait_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        if min_rear < 0.5 * len + gap {
            return false;
        }
        let is_spec = self.cfg.model_is_special(&entry.model_path) || wt.is_special;
        let id = self.next_vehicle_id;
        self.next_vehicle_id += 1;
        let max_s = (min_rear - gap - 0.5 * len).max(0.0);
        let init_s = overflow_s.clamp(0.0, max_s);
        self.vehicles.push(BoardingVehicle {
            id,
            pool_idx: 0,
            custom_entry: Some(entry.clone()),
            is_special: is_spec,
            stage: BoardingVehicleStage::Waiting { lane_idx: wait_idx },
            s: init_s,
            speed: speed.max(0.0),
            length_m: len,
        });
        true
    }

    /// Returns `(wait_idx, is_special, count_in_lane, free_m)` for each compiled waiting lane.
    pub fn waiting_lane_metrics(&self) -> Vec<(usize, bool, usize, f64)> {
        self.waiting_lanes
            .iter()
            .enumerate()
            .map(|(wi, lane)| {
                let mut min_rear = lane.poly.total_len;
                let mut cnt = 0usize;
                for v in &self.vehicles {
                    if v.stage == (BoardingVehicleStage::Waiting { lane_idx: wi }) {
                        cnt += 1;
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_rear {
                            min_rear = r;
                        }
                    }
                }
                (wi, lane.is_special, cnt, min_rear)
            })
            .collect()
    }

    pub fn allowed_model_paths(&self) -> &[String] {
        &self.cfg.allowed_model_paths
    }

    pub fn special_split_rule(&self) -> (Vec<String>, bool) {
        let has_split = self.has_special_waiting() && self.has_regular_waiting();
        (self.cfg.special_model_paths.clone(), has_split)
    }

    /// Returns `(unload_lane_idx, poly_pts_local, vec_of_(s, length_m, speed))` for crossing-priority checks.
    pub fn unload_lane_states(&self) -> Vec<(usize, Vec<[f64; 3]>, Vec<(f64, f64, f64)>)> {
        self.unload_lanes
            .iter()
            .enumerate()
            .map(|(ui, lane)| {
                let vehs = self
                    .vehicles
                    .iter()
                    .filter(|v| v.stage == (BoardingVehicleStage::Unload { lane_idx: ui }))
                    .map(|v| (v.s, v.length_m, v.speed))
                    .collect();
                (ui, lane.poly.pts.clone(), vehs)
            })
            .collect()
    }

    fn is_ready(&self) -> bool {
        let lanes_ok = !self.spawn_lanes.is_empty()
            && !self.waiting_lanes.is_empty()
            && !self.entry_lanes.is_empty()
            && !self.cfg.vehicle_pool.is_empty();
        if !lanes_ok {
            return false;
        }
        if self.cfg.target_mode == BoardingTargetMode::Vessel {
            let needs_unload = self
                .cfg
                .vessel_pool
                .iter()
                .any(|v| v.activity_mode == VesselActivityMode::UnloadThenLoad);
            self.vessel_arrival_poly.is_some()
                && self.vessel_departure_poly.is_some()
                && !self.cfg.vessel_pool.is_empty()
                && (!needs_unload || !self.unload_lanes.is_empty())
        } else {
            true
        }
    }

    pub fn reset(&mut self) {
        self.vehicles.clear();
        self.vessels.clear();
        self.next_vessel_pool_cursor = 0;
        self.next_vessel_id = 1;
        self.building_state = BuildingState::Accepting;
        let (b_reg_q, b_spec_q) = self.building_quotas();
        let init_occ = self.cfg.building_initial_occupancy;
        let init_reg = init_occ.min(b_reg_q);
        let init_spec = init_occ.saturating_sub(init_reg).min(b_spec_q);
        self.building_occupancy = init_occ;
        self.building_regular_occupancy = init_reg;
        self.building_special_occupancy = init_spec;
        self.building_reserved = init_occ;
        self.building_regular_reserved = init_reg;
        self.building_special_reserved = init_spec;
        self.building_special_empty_wait_sec = 0.0;
        self.building_special_fallback_to_regular = false;
        self.rr_lane_idx = 0;
        self.rr_sent_in_batch = 0;
        self.special_rr_lane_idx = 0;
        self.special_rr_sent_in_batch = 0;
        self.entry_rr_cursor = 0;
        self.unload_rr_cursor = 0;
        self.total_boarded = 0;
        self.total_unloaded = 0;
        self.vessels_departed = 0;
        self.spawn_blocked_backpressure = false;
        self.spawn_paused = false;
        self.applied_events.clear();
        self.next_event_cursor = 0;
        self.rng = SplitMix64::new(self.cfg.seed);
        self.next_vehicle_id = 1;
        self.sim_time = 0.0;
        self.render_alpha_sec = 0.0;
        for (i, l) in self.spawn_lanes.iter_mut().enumerate() {
            l.spawn_cooldown = 0.15 * i as f64;
            l.pending_pool_idx = None;
        }
        for l in &mut self.unload_lanes {
            l.spawn_cooldown = 0.0;
            l.pending_pool_idx = None;
        }
        self.pending_unload_handoffs.clear();
        if self.is_ready() {
            self.seed_initial();
        }
    }

    fn has_special_waiting(&self) -> bool {
        self.waiting_lanes.iter().any(|l| l.is_special)
    }

    fn has_regular_waiting(&self) -> bool {
        self.waiting_lanes.iter().any(|l| !l.is_special)
    }

    fn has_special_spawn(&self) -> bool {
        self.spawn_lanes.iter().any(|l| l.is_special)
    }

    fn has_regular_spawn(&self) -> bool {
        self.spawn_lanes.iter().any(|l| !l.is_special)
    }

    fn has_dedicated_spawn_split(&self) -> bool {
        self.has_special_spawn()
            && self.has_regular_spawn()
            && self.has_special_waiting()
            && self.has_regular_waiting()
    }

    fn building_quotas(&self) -> (u32, u32) {
        let cap = self.cfg.building_capacity;
        if !self.has_special_waiting() {
            return (cap, 0);
        }
        if !self.has_regular_waiting() {
            return (0, cap);
        }
        let spec_q = self.cfg.building_special_quota.min(cap);
        (cap.saturating_sub(spec_q), spec_q)
    }

    fn pool_idx_is_special(&self, pool_idx: usize) -> bool {
        self.cfg
            .vehicle_pool
            .get(pool_idx)
            .is_some_and(|e| self.cfg.model_is_special(&e.model_path))
    }

    fn pick_vehicle_pool_idx(&mut self) -> usize {
        self.pick_vehicle_pool_idx_filtered(None)
    }

    fn pick_vehicle_pool_idx_filtered(&mut self, want_special: Option<bool>) -> usize {
        let pool = &self.cfg.vehicle_pool;
        if pool.len() <= 1 {
            return 0;
        }
        let allowed_base: Vec<usize> = if self.cfg.allowed_model_paths.is_empty() {
            (0..pool.len()).collect()
        } else {
            let sub: Vec<usize> = (0..pool.len())
                .filter(|&i| self.cfg.model_is_allowed(&pool[i].model_path))
                .collect();
            if sub.is_empty() {
                (0..pool.len()).collect()
            } else {
                sub
            }
        };
        let candidates: Vec<usize> = match want_special {
            None => allowed_base,
            Some(flag) => {
                let sub: Vec<usize> = allowed_base
                    .iter()
                    .copied()
                    .filter(|&i| self.cfg.model_is_special(&pool[i].model_path) == flag)
                    .collect();
                if sub.is_empty() {
                    allowed_base
                } else {
                    sub
                }
            }
        };
        if candidates.len() == 1 {
            return candidates[0];
        }
        let total_w: f64 = candidates
            .iter()
            .map(|&i| (pool[i].weight as f64).max(0.05))
            .sum();
        let mut r = self.rng.next_f64() * total_w;
        for &i in &candidates {
            r -= (pool[i].weight as f64).max(0.05);
            if r <= 0.0 {
                return i;
            }
        }
        *candidates.last().unwrap_or(&0)
    }

    fn pick_next_vessel_pool_idx(&mut self) -> usize {
        let pool = &self.cfg.vessel_pool;
        if pool.len() <= 1 {
            return 0;
        }
        match self.cfg.vessel_order {
            VesselOrderMode::RoundRobin => {
                let idx = self.next_vessel_pool_cursor % pool.len();
                self.next_vessel_pool_cursor = self.next_vessel_pool_cursor.wrapping_add(1);
                idx
            }
            VesselOrderMode::WeightedRandom => {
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
        }
    }

    fn spawn_vessel(&mut self, docked_immediately: bool) {
        let Some(arr_len) = self.vessel_arrival_poly.as_ref().map(|p| p.total_len) else {
            return;
        };
        let pool_idx = self.pick_next_vessel_pool_idx();
        let entry = &self.cfg.vessel_pool[pool_idx];
        let capacity = entry.capacity.max(1);
        let special_quota = if self.has_special_waiting() {
            if !self.has_regular_waiting() {
                capacity
            } else {
                entry.special_capacity.min(capacity)
            }
        } else {
            0
        };
        let regular_quota = capacity.saturating_sub(special_quota);
        let activity_mode = entry.activity_mode;
        let unload_count = entry.unload_count.max(1);
        let special_unload_quota =
            if self.has_special_waiting() && !self.cfg.special_model_paths.is_empty() {
                if !self.has_regular_waiting() {
                    unload_count
                } else {
                    entry
                        .special_unload_count
                        .unwrap_or(entry.special_capacity)
                        .min(unload_count)
                }
            } else {
                0
            };
        let regular_unload_quota = unload_count.saturating_sub(special_unload_quota);
        let will_unload = activity_mode == VesselActivityMode::UnloadThenLoad
            && !self.unload_lanes.is_empty();
        let id = self.next_vessel_id;
        self.next_vessel_id += 1;
        let (phase, s, speed) = if docked_immediately {
            (
                if will_unload {
                    VesselPhase::Unloading
                } else {
                    VesselPhase::Boarding
                },
                arr_len,
                0.0,
            )
        } else {
            (VesselPhase::Arriving, 0.0, self.cfg.vessel_speed_mps * 0.7)
        };
        self.vessels.push(ActiveVessel {
            id,
            pool_idx,
            capacity,
            regular_quota,
            special_quota,
            activity_mode,
            unload_count,
            regular_unload_quota,
            special_unload_quota,
            unloaded_spawned: 0,
            unloaded_exited: 0,
            regular_unloaded_exited: 0,
            special_unloaded_exited: 0,
            forced_finish_unload: false,
            phase,
            s,
            speed,
            boarded: 0,
            regular_boarded: 0,
            special_boarded: 0,
            reserved: 0,
            regular_reserved: 0,
            special_reserved: 0,
            forced_depart: false,
            depart_elapsed_sec: 0.0,
            empty_berth_idle_sec: 0.0,
            special_empty_wait_sec: 0.0,
            special_fallback_to_regular: false,
            empty_queue_wait_sec: 0.0,
        });
    }

    fn seed_initial(&mut self) {
        if self.cfg.target_mode == BoardingTargetMode::Vessel {
            self.spawn_vessel(self.cfg.vessel_start_docked);
        }

        if self.external_spawn_feed
            || !self.cfg.prefill_waiting_queue
            || !self.cfg.has_any_allowed_pool_vehicle()
        {
            return;
        }

        // Prefill Blue (Waiting) -> Orange (Spawn->Waiting) -> Pink (Spawn) seamlessly,
        // keeping Green & Red 100% EMPTY at t=0!
        let gap = self.cfg.min_safe_gap_m;
        let n_sp = self.spawn_lanes.len();
        let n_wt = self.waiting_lanes.len();
        let mut wait_tail_rear = vec![f64::INFINITY; n_wt];

        let has_special_split = self.has_special_waiting() && !self.cfg.special_model_paths.is_empty();
        for wi in 0..n_wt {
            let has_orange = (0..n_sp).any(|si| self.bridges_spawn_wait[si * n_wt + wi].is_some());
            let lane_len = self.waiting_lanes[wi].poly.total_len;
            let lane_is_special = self.waiting_lanes[wi].is_special;
            let filter_opt = if has_special_split {
                Some(lane_is_special)
            } else {
                None
            };
            let mut cursor_front = lane_len;
            wait_tail_rear[wi] = lane_len;
            for _ in 0..40 {
                let pool_idx = self.pick_vehicle_pool_idx_filtered(filter_opt);
                let is_spec = if has_special_split {
                    lane_is_special
                } else {
                    self.pool_idx_is_special(pool_idx)
                };
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                let s = cursor_front - 0.5 * len;
                let min_s = if has_orange { 0.0 } else { 0.5 * len };
                if s < min_s {
                    break;
                }
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                self.vehicles.push(BoardingVehicle {
                    id,
                    pool_idx,
                    custom_entry: None,
                    is_special: is_spec,
                    stage: BoardingVehicleStage::Waiting { lane_idx: wi },
                    s,
                    speed: 0.0,
                    length_m: len,
                });
                wait_tail_rear[wi] = s - 0.5 * len;
                cursor_front = wait_tail_rear[wi] - gap;
            }
        }

        let dedicated_spawn_split = self.has_dedicated_spawn_split();
        let mut spawn_min_orange_rear = vec![f64::INFINITY; n_sp];
        let mut wait_feed_spawn: Vec<Option<usize>> = vec![None; n_wt];
        for wi in 0..n_wt {
            let w_start = self.waiting_lanes[wi].poly.sample(0.0);
            let wt_spec = self.waiting_lanes[wi].is_special;
            wait_feed_spawn[wi] = (0..n_sp)
                .filter(|&si| {
                    (!dedicated_spawn_split || self.spawn_lanes[si].is_special == wt_spec)
                        && self.bridges_spawn_wait[si * n_wt + wi].is_some()
                })
                .min_by(|&a, &b| {
                    let p1 = self.spawn_lanes[a].poly.end_pt();
                    let p2 = self.spawn_lanes[b].poly.end_pt();
                    let d1 = (p1[0] - w_start.x).powi(2) + (p1[2] - w_start.z).powi(2);
                    let d2 = (p2[0] - w_start.x).powi(2) + (p2[2] - w_start.z).powi(2);
                    d1.partial_cmp(&d2).unwrap_or(std::cmp::Ordering::Equal)
                });
        }

        let mut orange_cursors: Vec<Option<f64>> = (0..n_wt)
            .map(|wi| {
                let si = wait_feed_spawn[wi]?;
                let br = self.bridges_spawn_wait[si * n_wt + wi].as_ref()?;
                let cf = (br.total_len + wait_tail_rear[wi] - gap).min(br.total_len);
                if cf > 0.2 { Some(cf) } else { None }
            })
            .collect();

        for _round in 0..30 {
            let mut placed_any = false;
            for wi in 0..n_wt {
                let Some(si) = wait_feed_spawn[wi] else {
                    continue;
                };
                let Some(cursor_front) = orange_cursors[wi] else {
                    continue;
                };
                let Some(br_len) = self.bridges_spawn_wait[si * n_wt + wi]
                    .as_ref()
                    .map(|b| b.total_len)
                else {
                    orange_cursors[wi] = None;
                    continue;
                };
                let lane_is_special = self.waiting_lanes[wi].is_special;
                let filter_opt = if has_special_split {
                    Some(lane_is_special)
                } else {
                    None
                };
                let pool_idx = self.pick_vehicle_pool_idx_filtered(filter_opt);
                let is_spec = if has_special_split {
                    lane_is_special
                } else {
                    self.pool_idx_is_special(pool_idx)
                };
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                let s = cursor_front - 0.5 * len;
                let throat_res = self.orange_throat_reserve_m(br_len, lane_is_special);
                if s < 0.0 || s > br_len || (s - 0.5 * len) < throat_res {
                    orange_cursors[wi] = None;
                    continue;
                }
                if !self.orange_pose_clear_of_siblings(si, wi, s, len) {
                    orange_cursors[wi] = None;
                    continue;
                }
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                self.vehicles.push(BoardingVehicle {
                    id,
                    pool_idx,
                    is_special: is_spec,
                    custom_entry: None,
                    stage: BoardingVehicleStage::BridgeSpawnToWaiting {
                        spawn_idx: si,
                        wait_idx: wi,
                    },
                    s,
                    speed: 0.0,
                    length_m: len,
                });
                let rear = s - 0.5 * len;
                if rear < spawn_min_orange_rear[si] {
                    spawn_min_orange_rear[si] = rear;
                }
                orange_cursors[wi] = Some(rear - gap);
                placed_any = true;
            }
            if !placed_any {
                break;
            }
        }

        for si in 0..n_sp {
            let sp_len = self.spawn_lanes[si].poly.total_len;
            let mut cursor_front = if spawn_min_orange_rear[si].is_finite() {
                (sp_len + spawn_min_orange_rear[si] - gap).min(sp_len)
            } else {
                sp_len
            };
            for _ in 0..40 {
                // When special waiting lanes are already pre-filled full, pre-fill Pink Spawn
                // with regular vehicles (which board FIRST) so a special vehicle never blocks
                // regular vehicles from replenishing the regular waiting lanes!
                let spawn_filter =
                    if dedicated_spawn_split && !self.cfg.special_model_paths.is_empty() {
                        Some(self.spawn_lanes[si].is_special)
                    } else if has_special_split && self.has_regular_waiting() {
                        let free_spec = self.remaining_buffer_space_for_category(true);
                        let free_reg = self.remaining_buffer_space_for_category(false);
                        if free_spec < 4.0 {
                            Some(false)
                        } else if free_reg < 4.0 {
                            Some(true)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                let pool_idx = self.pick_vehicle_pool_idx_filtered(spawn_filter);
                let is_spec = self.pool_idx_is_special(pool_idx);
                let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
                let s = cursor_front - 0.5 * len;
                if s < 0.5 * len {
                    break;
                }
                let id = self.next_vehicle_id;
                self.next_vehicle_id += 1;
                self.vehicles.push(BoardingVehicle {
                    id,
                    pool_idx,
                    custom_entry: None,
                    is_special: is_spec,
                    stage: BoardingVehicleStage::Spawn { lane_idx: si },
                    s,
                    speed: 0.0,
                    length_m: len,
                });
                cursor_front = s - 0.5 * len - gap;
            }
        }
    }

    /// Minimum rear-bumper distance (meters) from the start of an Orange fan-out bridge so a
    /// parked queue on one branch (e.g. Special Motor lane waiting its turn) NEVER sits inside
    /// the shared Y-split mouth and chokes sibling branches!
    fn orange_throat_reserve_m(&self, br_len: f64, is_special: bool) -> f64 {
        if self.has_dedicated_spawn_split() {
            let same_cat_waits = self
                .waiting_lanes
                .iter()
                .filter(|l| l.is_special == is_special)
                .count();
            if same_cat_waits <= 1 {
                return 0.0;
            }
        }
        if !(self.has_special_waiting() && self.has_regular_waiting() && self.waiting_lanes.len() > 1)
        {
            return 0.0;
        }
        let max_pool_len = self
            .cfg
            .vehicle_pool
            .iter()
            .map(|v| v.length_m.clamp(1.2, 24.0))
            .fold(4.5_f64, f64::max);
        let base = 0.5 * max_pool_len + self.cfg.min_safe_gap_m * 0.85 + 0.5;
        if is_special {
            // Keep parked special-vehicle queues well around sharp 90-degree bends so regular
            // vehicles (including long buses) always have a clean sweeping corner!
            base.max(br_len * 0.55).min(br_len * 0.85)
        } else {
            base.min(br_len * 0.72)
        }
    }

    /// Estimates remaining buffer space (meters) across waiting lanes + Orange bridges for either
    /// special (`true`) or regular (`false`) vehicles, minus vehicles of that category already
    /// in-flight on Pink Spawn lanes. Prevents Head-of-Line deadlock on shared Pink Spawn lanes!
    fn remaining_buffer_space_for_category(&self, is_special: bool) -> f64 {
        let gap = self.cfg.min_safe_gap_m;
        let n_wt = self.waiting_lanes.len();
        let mut total_free = 0.0_f64;

        for wi in 0..n_wt {
            if self.waiting_lanes[wi].is_special != is_special {
                continue;
            }
            let wt_len = self.waiting_lanes[wi].poly.total_len;
            let min_br = (0..self.spawn_lanes.len())
                .filter_map(|si| {
                    self.bridges_spawn_wait[si * n_wt + wi]
                        .as_ref()
                        .map(|b| b.total_len)
                })
                .fold(f64::INFINITY, f64::min);
            let br_usable = if min_br.is_finite() {
                (min_br - self.orange_throat_reserve_m(min_br, is_special)).max(0.0)
            } else {
                0.0
            };
            let mut occupied = 0.0_f64;
            for v in &self.vehicles {
                match v.stage {
                    BoardingVehicleStage::Waiting { lane_idx } if lane_idx == wi => {
                        occupied += v.length_m + gap;
                    }
                    BoardingVehicleStage::BridgeSpawnToWaiting { wait_idx, .. }
                        if wait_idx == wi =>
                    {
                        occupied += v.length_m + gap;
                    }
                    _ => {}
                }
            }
            total_free += (wt_len + br_usable - occupied).max(0.0);
        }

        let mut on_spawn = 0.0_f64;
        for v in &self.vehicles {
            if matches!(v.stage, BoardingVehicleStage::Spawn { .. }) && v.is_special == is_special {
                on_spawn += v.length_m + gap;
            }
        }
        total_free - on_spawn
    }

    fn events_compatible(
        prev: &[(f64, BoardingLiveAction)],
        next: &[(f64, BoardingLiveAction)],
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

    pub fn advance_to(&mut self, target_elapsed_sec: f64, events: &[(f64, BoardingLiveAction)]) {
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
                BoardingLiveAction::FinishUnloadEarly => {
                    if self.cfg.target_mode == BoardingTargetMode::Vessel
                        && let Some(v) = self
                            .vessels
                            .iter_mut()
                            .find(|v| matches!(v.phase, VesselPhase::Unloading))
                    {
                        v.forced_finish_unload = true;
                    }
                }
                BoardingLiveAction::ForceDepartVessel => {
                    if self.cfg.target_mode == BoardingTargetMode::Vessel
                        && let Some(v) = self.vessels.iter_mut().find(|v| {
                            matches!(
                                v.phase,
                                VesselPhase::Boarding
                                    | VesselPhase::Unloading
                                    | VesselPhase::OpeningRamp { .. }
                            )
                        })
                    {
                        v.forced_finish_unload = true;
                        v.forced_depart = true;
                        if matches!(v.phase, VesselPhase::OpeningRamp { .. }) {
                            v.phase = VesselPhase::Boarding;
                        }
                    }
                }
                BoardingLiveAction::ReleaseBuildingRandom => {
                    if self.cfg.target_mode == BoardingTargetMode::Building {
                        self.trigger_building_random_release();
                    }
                }
                BoardingLiveAction::SetSpawnPaused { paused } => {
                    self.spawn_paused = paused;
                }
            }
        }
    }

    fn trigger_building_random_release(&mut self) {
        let rel = self
            .rng
            .range_u32(self.cfg.building_release_min, self.cfg.building_release_max);
        let (reg_q, spec_q) = self.building_quotas();
        let cap = self.cfg.building_capacity.max(1);
        let in_transit_reg = self
            .vehicles
            .iter()
            .filter(|v| {
                !v.is_special
                    && matches!(
                        v.stage,
                        BoardingVehicleStage::BridgeWaitingToEntry { .. }
                            | BoardingVehicleStage::Entry { .. }
                    )
            })
            .count() as u32;
        let in_transit_spec = self
            .vehicles
            .iter()
            .filter(|v| {
                v.is_special
                    && matches!(
                        v.stage,
                        BoardingVehicleStage::BridgeWaitingToEntry { .. }
                            | BoardingVehicleStage::Entry { .. }
                    )
            })
            .count() as u32;

        if spec_q > 0 && reg_q > 0 {
            let mut rem_spec = ((rel.saturating_mul(spec_q) + cap / 2) / cap)
                .max(if rel >= 2 && self.building_special_occupancy > 0 {
                    1
                } else {
                    0
                })
                .min(self.building_special_occupancy);
            let mut rem_reg = rel
                .saturating_sub(rem_spec)
                .min(self.building_regular_occupancy);
            // Spill any unused release budget to whichever bucket still has occupancy
            let left = rel.saturating_sub(rem_spec + rem_reg);
            if left > 0 {
                let extra_reg = left.min(self.building_regular_occupancy.saturating_sub(rem_reg));
                rem_reg += extra_reg;
                let left2 = left.saturating_sub(extra_reg);
                if left2 > 0 {
                    let extra_spec =
                        left2.min(self.building_special_occupancy.saturating_sub(rem_spec));
                    rem_spec += extra_spec;
                }
            }
            self.building_regular_occupancy =
                self.building_regular_occupancy.saturating_sub(rem_reg);
            self.building_special_occupancy =
                self.building_special_occupancy.saturating_sub(rem_spec);
            self.building_regular_reserved = self
                .building_regular_reserved
                .saturating_sub(rem_reg)
                .max(self.building_regular_occupancy.saturating_add(in_transit_reg));
            self.building_special_reserved = self
                .building_special_reserved
                .saturating_sub(rem_spec)
                .max(self.building_special_occupancy.saturating_add(in_transit_spec));
            self.building_occupancy =
                self.building_regular_occupancy + self.building_special_occupancy;
            self.building_reserved =
                self.building_regular_reserved + self.building_special_reserved;
        } else if spec_q > 0 {
            let removable = self.building_special_occupancy.min(rel);
            self.building_special_occupancy =
                self.building_special_occupancy.saturating_sub(removable);
            self.building_special_reserved = self
                .building_special_reserved
                .saturating_sub(removable)
                .max(self.building_special_occupancy.saturating_add(in_transit_spec));
            self.building_occupancy = self.building_special_occupancy;
            self.building_reserved = self.building_special_reserved;
        } else {
            let removable = self.building_occupancy.min(rel);
            self.building_occupancy = self.building_occupancy.saturating_sub(removable);
            self.building_regular_occupancy = self.building_occupancy;
            self.building_reserved = self
                .building_reserved
                .saturating_sub(removable)
                .max(self.building_occupancy.saturating_add(in_transit_reg + in_transit_spec));
            self.building_regular_reserved = self.building_reserved;
        }
        self.building_state = BuildingState::Accepting;
    }

    fn poly_for_stage(&self, stage: BoardingVehicleStage) -> Option<&CompiledPoly> {
        match stage {
            BoardingVehicleStage::Spawn { lane_idx } => {
                self.spawn_lanes.get(lane_idx).map(|l| &l.poly)
            }
            BoardingVehicleStage::BridgeSpawnToWaiting { spawn_idx, wait_idx } => self
                .bridges_spawn_wait
                .get(spawn_idx * self.waiting_lanes.len() + wait_idx)
                .and_then(|o| o.as_ref()),
            BoardingVehicleStage::Waiting { lane_idx } => {
                self.waiting_lanes.get(lane_idx).map(|l| &l.poly)
            }
            BoardingVehicleStage::BridgeWaitingToEntry { wait_idx, entry_idx } => self
                .bridges_wait_entry
                .get(wait_idx * self.entry_lanes.len() + entry_idx)
                .and_then(|o| o.as_ref()),
            BoardingVehicleStage::Entry { lane_idx } => {
                self.entry_lanes.get(lane_idx).map(|l| &l.poly)
            }
            BoardingVehicleStage::Unload { lane_idx } => {
                self.unload_lanes.get(lane_idx).map(|l| &l.poly)
            }
        }
    }

    fn count_vehicles_unloading(&self) -> usize {
        self.vehicles
            .iter()
            .filter(|v| matches!(v.stage, BoardingVehicleStage::Unload { .. }))
            .count()
    }

    /// Returns `true` when no unloaded vehicle is still inside the ramp clearance zone:
    /// - If `L_unload > L_entry` (long Purple unload lane): cleared once the rear of every
    ///   unloaded vehicle (`s - length_m * 0.5`) has passed `L_entry` (longest Red entry lane),
    ///   so boarding starts immediately while unloaded vehicles continue to the end of Purple.
    /// - If `L_unload <= L_entry` (short Purple unload lane): cleared once every unloaded vehicle
    ///   reaches the end of the Purple lane and exits.
    fn is_unloading_ramp_clear(&self) -> bool {
        let max_entry_len = self
            .entry_lanes
            .iter()
            .map(|l| l.poly.total_len)
            .fold(0.0_f64, f64::max);

        for v in &self.vehicles {
            if let BoardingVehicleStage::Unload { lane_idx } = v.stage {
                let unload_len = self
                    .unload_lanes
                    .get(lane_idx)
                    .map(|l| l.poly.total_len)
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

    fn count_vehicles_waiting_on_land(&self) -> usize {
        self.vehicles
            .iter()
            .filter(|v| {
                matches!(
                    v.stage,
                    BoardingVehicleStage::Spawn { .. }
                        | BoardingVehicleStage::BridgeSpawnToWaiting { .. }
                        | BoardingVehicleStage::Waiting { .. }
                )
            })
            .count()
    }

    fn count_vehicles_in_boarding_zone(&self) -> usize {
        self.vehicles
            .iter()
            .filter(|v| {
                matches!(
                    v.stage,
                    BoardingVehicleStage::BridgeWaitingToEntry { .. }
                        | BoardingVehicleStage::Entry { .. }
                )
            })
            .count()
    }

    fn has_any_special_in_waiting(&self) -> bool {
        self.vehicles.iter().any(|v| {
            matches!(v.stage, BoardingVehicleStage::Waiting { lane_idx }
                if self.waiting_lanes.get(lane_idx).is_some_and(|l| l.is_special))
        })
    }

    fn has_any_regular_on_land(&self) -> bool {
        self.vehicles.iter().any(|v| {
            !v.is_special
                && matches!(
                    v.stage,
                    BoardingVehicleStage::Spawn { .. }
                        | BoardingVehicleStage::BridgeSpawnToWaiting { .. }
                        | BoardingVehicleStage::Waiting { .. }
                )
        })
    }

    /// Determines WHICH waiting-lane group is currently permitted to board:
    /// - `Some(false)` = **Regular waiting lanes FIRST** (while regular quota has open slots).
    /// - `Some(true)`  = **Special waiting lanes LAST** (once regular quota is full, or if spawn is
    ///   paused and zero regular vehicles remain on land!).
    /// - `None`        = Boarding quota is closed/full.
    fn active_boarding_lane_phase(&self) -> Option<bool> {
        let has_spec = self.has_special_waiting();
        let has_reg = self.has_regular_waiting();
        match self.cfg.target_mode {
            BoardingTargetMode::Vessel => {
                let v = self
                    .vessels
                    .iter()
                    .find(|v| v.phase == VesselPhase::Boarding && !v.forced_depart)?;
                if v.reserved >= v.capacity {
                    return None;
                }
                if !has_spec || v.special_quota == 0 {
                    return Some(false);
                }
                if !has_reg || v.regular_quota == 0 {
                    return Some(true);
                }
                if v.regular_reserved < v.regular_quota {
                    if self.spawn_paused
                        && !self.has_any_regular_on_land()
                        && v.special_reserved < v.special_quota
                    {
                        Some(true)
                    } else {
                        Some(false)
                    }
                } else if v.special_reserved < v.special_quota {
                    if v.special_fallback_to_regular && !self.has_any_special_in_waiting() {
                        Some(false)
                    } else {
                        Some(true)
                    }
                } else if v.reserved < v.capacity {
                    if self.has_any_special_in_waiting() {
                        Some(true)
                    } else {
                        Some(false)
                    }
                } else {
                    None
                }
            }
            BoardingTargetMode::Building => {
                if self.building_state != BuildingState::Accepting
                    || self.building_reserved >= self.cfg.building_capacity
                {
                    return None;
                }
                let (reg_q, spec_q) = self.building_quotas();
                if !has_spec || spec_q == 0 {
                    return Some(false);
                }
                if !has_reg || reg_q == 0 {
                    return Some(true);
                }
                if self.building_regular_reserved < reg_q {
                    if self.spawn_paused
                        && !self.has_any_regular_on_land()
                        && self.building_special_reserved < spec_q
                    {
                        Some(true)
                    } else {
                        Some(false)
                    }
                } else if self.building_special_reserved < spec_q {
                    if self.building_special_fallback_to_regular
                        && !self.has_any_special_in_waiting()
                    {
                        Some(false)
                    } else {
                        Some(true)
                    }
                } else if self.building_reserved < self.cfg.building_capacity {
                    if self.has_any_special_in_waiting() {
                        Some(true)
                    } else {
                        Some(false)
                    }
                } else {
                    None
                }
            }
        }
    }

    /// Returns `true` iff a vehicle is currently allowed to reserve a slot and leave Blue -> Green!
    fn is_boarding_quota_open(&self) -> bool {
        self.active_boarding_lane_phase().is_some()
    }

    fn reserve_one_boarding_slot(&mut self, is_special: bool) {
        match self.cfg.target_mode {
            BoardingTargetMode::Vessel => {
                if let Some(v) = self.vessels.iter_mut().find(|v| v.phase == VesselPhase::Boarding) {
                    v.reserved = v.reserved.saturating_add(1);
                    if is_special {
                        v.special_reserved = v.special_reserved.saturating_add(1);
                    } else {
                        v.regular_reserved = v.regular_reserved.saturating_add(1);
                    }
                }
            }
            BoardingTargetMode::Building => {
                self.building_reserved = self.building_reserved.saturating_add(1);
                if is_special {
                    self.building_special_reserved =
                        self.building_special_reserved.saturating_add(1);
                } else {
                    self.building_regular_reserved =
                        self.building_regular_reserved.saturating_add(1);
                }
            }
        }
    }

    fn record_one_vehicle_boarded(&mut self, is_special: bool) {
        self.total_boarded = self.total_boarded.saturating_add(1);
        match self.cfg.target_mode {
            BoardingTargetMode::Vessel => {
                if let Some(v) = self.vessels.iter_mut().find(|v| v.phase == VesselPhase::Boarding) {
                    v.boarded = v.boarded.saturating_add(1);
                    if is_special {
                        v.special_boarded = v.special_boarded.saturating_add(1);
                    } else {
                        v.regular_boarded = v.regular_boarded.saturating_add(1);
                    }
                }
            }
            BoardingTargetMode::Building => {
                self.building_occupancy = self
                    .building_occupancy
                    .saturating_add(1)
                    .min(self.cfg.building_capacity);
                if is_special {
                    self.building_special_occupancy =
                        self.building_special_occupancy.saturating_add(1);
                } else {
                    self.building_regular_occupancy =
                        self.building_regular_occupancy.saturating_add(1);
                }
            }
        }
    }

    fn record_one_vehicle_unloaded(&mut self, is_special: bool) {
        self.total_unloaded = self.total_unloaded.saturating_add(1);
        if let Some(v) = self
            .vessels
            .iter_mut()
            .find(|v| v.phase == VesselPhase::Unloading)
        {
            v.unloaded_exited = v.unloaded_exited.saturating_add(1);
            if is_special {
                v.special_unloaded_exited = v.special_unloaded_exited.saturating_add(1);
            } else {
                v.regular_unloaded_exited = v.regular_unloaded_exited.saturating_add(1);
            }
        }
    }

    fn unload_has_space(&self, unload_idx: usize, incoming_len: f64) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        let lane_len = self.unload_lanes[unload_idx].poly.total_len;
        let mut min_rear = lane_len;
        for v in &self.vehicles {
            if v.stage == (BoardingVehicleStage::Unload { lane_idx: unload_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear >= incoming_len + gap
    }

    fn try_spawn_unloading_vehicles(&mut self, dt: f64) {
        let n_ul = self.unload_lanes.len();
        if n_ul == 0 || self.cfg.target_mode != BoardingTargetMode::Vessel {
            return;
        }
        for l in &mut self.unload_lanes {
            l.spawn_cooldown = (l.spawn_cooldown - dt).max(0.0);
        }
        let Some(v_idx) = self.vessels.iter().position(|v| {
            v.phase == VesselPhase::Unloading
                && !v.forced_finish_unload
                && v.unloaded_spawned < v.unload_count
        }) else {
            return;
        };

        let start = self.unload_rr_cursor % n_ul;
        for k in 0..n_ul {
            let ui = (start + k) % n_ul;
            if self.vessels[v_idx].unloaded_spawned >= self.vessels[v_idx].unload_count {
                break;
            }
            if self.unload_lanes[ui].spawn_cooldown > 0.0 {
                continue;
            }
            let (pool_idx, is_spec) = if self.vessels[v_idx].special_unload_quota > 0 {
                let want_spec =
                    self.vessels[v_idx].unloaded_spawned >= self.vessels[v_idx].regular_unload_quota;
                (
                    self.pick_vehicle_pool_idx_filtered(Some(want_spec)),
                    want_spec,
                )
            } else {
                let p = self.pick_vehicle_pool_idx();
                (p, self.pool_idx_is_special(p))
            };
            let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
            if !self.unload_has_space(ui, len) {
                continue;
            }
            let id = self.next_vehicle_id;
            self.next_vehicle_id += 1;
            self.vehicles.push(BoardingVehicle {
                id,
                pool_idx,
                custom_entry: None,
                is_special: is_spec,
                stage: BoardingVehicleStage::Unload { lane_idx: ui },
                s: 0.0,
                speed: self.cfg.boarding_speed_mps * 0.65,
                length_m: len,
            });
            self.vessels[v_idx].unloaded_spawned =
                self.vessels[v_idx].unloaded_spawned.saturating_add(1);
            let jitter = self.rng.range_f64(0.85, 1.15);
            self.unload_lanes[ui].spawn_cooldown = self.cfg.unload_interval_sec * jitter;
            self.unload_rr_cursor = (ui + 1) % n_ul;
        }
    }

    fn step(&mut self, dt: f64) {
        self.update_target_state(dt);
        self.try_spawn_unloading_vehicles(dt);
        self.try_dispatch_waiting_to_entry();
        self.try_dispatch_spawn_to_waiting();
        self.try_spawn_vehicles(dt);
        self.integrate_vehicles(dt);
    }

    fn update_target_state(&mut self, dt: f64) {
        let boarding_zone_empty = self.count_vehicles_in_boarding_zone() == 0;
        let unloading_ramp_clear = self.is_unloading_ramp_clear();
        let land_queue_empty = self.count_vehicles_waiting_on_land() == 0;
        let has_unload_lanes = !self.unload_lanes.is_empty();
        let has_special_w = self.has_special_waiting();
        let has_regular_w = self.has_regular_waiting();
        let has_special_waiting_veh = self.has_any_special_in_waiting();
        let spec_timeout = self.cfg.special_wait_timeout_sec;
        let empty_q_timeout = self.cfg.empty_queue_depart_timeout_sec;

        match self.cfg.target_mode {
            BoardingTargetMode::Vessel => {
                let Some(arr_len) = self.vessel_arrival_poly.as_ref().map(|p| p.total_len) else {
                    return;
                };
                let Some(dep_len) = self.vessel_departure_poly.as_ref().map(|p| p.total_len) else {
                    return;
                };
                let cruise_v = self.cfg.vessel_speed_mps;
                let ramp_delay = self.cfg.vessel_ramp_delay_sec;
                let mut remove_vessels = Vec::new();

                for (idx, v) in self.vessels.iter_mut().enumerate() {
                    match v.phase {
                        VesselPhase::Arriving => {
                            let rem = (arr_len - v.s).max(0.0);
                            let decel_v = (2.0 * 1.4 * rem).sqrt();
                            let target = cruise_v.min(decel_v);
                            if target > v.speed {
                                v.speed = (v.speed + 2.2 * dt).min(target);
                            } else {
                                v.speed = (v.speed - 3.0 * dt).max(target);
                            }
                            v.s += v.speed * dt;
                            if v.s >= arr_len - 0.12 {
                                v.s = arr_len;
                                v.speed = 0.0;
                                v.phase = VesselPhase::OpeningRamp {
                                    remaining_sec: ramp_delay,
                                };
                            }
                        }
                        VesselPhase::OpeningRamp { remaining_sec } => {
                            let next = remaining_sec - dt;
                            if next <= 0.0 {
                                if v.activity_mode == VesselActivityMode::UnloadThenLoad
                                    && has_unload_lanes
                                    && v.unload_count > 0
                                    && !v.forced_finish_unload
                                {
                                    v.phase = VesselPhase::Unloading;
                                } else {
                                    v.phase = VesselPhase::Boarding;
                                }
                            } else {
                                v.phase = VesselPhase::OpeningRamp {
                                    remaining_sec: next,
                                };
                            }
                        }
                        VesselPhase::Unloading => {
                            let done_spawn =
                                v.forced_finish_unload || v.unloaded_spawned >= v.unload_count;
                            // Wait until every unloaded vehicle has cleared the ramp zone
                            // (`min(L_unload, L_entry)`) before opening the boarding ramp so
                            // unloading & loading never collide while long unload lanes don't stall!
                            if done_spawn && unloading_ramp_clear {
                                v.phase = VesselPhase::Boarding;
                            }
                        }
                        VesselPhase::Boarding => {
                            let done_dispatch = v.forced_depart || v.reserved >= v.capacity;
                            // Special waiting-lane grace timeout: if regular quota is filled and
                            // special waiting lane has no vehicles for `special_wait_timeout_sec`,
                            // allow regular vehicles to fill the remaining vessel capacity!
                            if has_special_w
                                && has_regular_w
                                && v.special_quota > 0
                                && v.regular_reserved >= v.regular_quota
                                && v.reserved < v.capacity
                            {
                                if has_special_waiting_veh {
                                    v.special_empty_wait_sec = 0.0;
                                    v.special_fallback_to_regular = false;
                                } else if spec_timeout > 0.0 {
                                    v.special_empty_wait_sec += dt;
                                    if v.special_empty_wait_sec >= spec_timeout {
                                        v.special_fallback_to_regular = true;
                                    }
                                }
                            } else {
                                v.special_empty_wait_sec = 0.0;
                                v.special_fallback_to_regular = false;
                            }

                            // When Stop Spawn is active and all land queues + boarding ramps are empty,
                            // wait briefly (2.5s) at the empty pier and depart naturally.
                            // Otherwise, when all waiting queues are empty while the vessel is not yet full,
                            // wait `empty_queue_depart_timeout_sec` and depart if still no vehicle arrives!
                            let empty_berth_depart = if self.spawn_paused
                                && land_queue_empty
                                && boarding_zone_empty
                            {
                                v.empty_queue_wait_sec = 0.0;
                                v.empty_berth_idle_sec += dt;
                                v.empty_berth_idle_sec >= 2.5
                            } else if empty_q_timeout > 0.0
                                && land_queue_empty
                                && boarding_zone_empty
                                && v.reserved < v.capacity
                            {
                                v.empty_berth_idle_sec = 0.0;
                                v.empty_queue_wait_sec += dt;
                                v.empty_queue_wait_sec >= empty_q_timeout
                            } else {
                                v.empty_berth_idle_sec = 0.0;
                                v.empty_queue_wait_sec = 0.0;
                                false
                            };
                            // Crucial rule: Green & Red MUST be 100% empty before closing ramp & departing!
                            if (done_dispatch || empty_berth_depart) && boarding_zone_empty {
                                v.phase = VesselPhase::ClosingRamp {
                                    remaining_sec: ramp_delay,
                                };
                            }
                        }
                        VesselPhase::ClosingRamp { remaining_sec } => {
                            let next = remaining_sec - dt;
                            if next <= 0.0 {
                                v.phase = VesselPhase::Departing;
                                v.s = 0.0;
                                v.speed = 0.0;
                                v.depart_elapsed_sec = 0.0;
                                self.vessels_departed = self.vessels_departed.saturating_add(1);
                            } else {
                                v.phase = VesselPhase::ClosingRamp {
                                    remaining_sec: next,
                                };
                            }
                        }
                        VesselPhase::Departing => {
                            v.depart_elapsed_sec += dt;
                            v.speed = (v.speed + 2.2 * dt).min(cruise_v);
                            v.s += v.speed * dt;
                            if v.s >= dep_len {
                                remove_vessels.push(idx);
                            }
                        }
                    }
                }
                for idx in remove_vessels.into_iter().rev() {
                    self.vessels.remove(idx);
                }

                // Spawn next vessel along Arrival once no vessel occupies/approaches the berth
                // and any departing vessel has safely cleared the pier!
                let has_inbound_or_berth = self
                    .vessels
                    .iter()
                    .any(|v| !matches!(v.phase, VesselPhase::Departing));
                if !has_inbound_or_berth {
                    let clear_dist = (dep_len * 0.25).min(14.0);
                    let berth_clear = self.vessels.iter().all(|v| {
                        v.depart_elapsed_sec >= self.cfg.vessel_next_arrival_delay_sec
                            && v.s >= clear_dist
                    });
                    if berth_clear {
                        self.spawn_vessel(false);
                    }
                }
            }
            BoardingTargetMode::Building => match self.building_state {
                BuildingState::Accepting => {
                    let (reg_q, spec_q) = self.building_quotas();
                    if has_special_w
                        && has_regular_w
                        && spec_q > 0
                        && self.building_regular_reserved >= reg_q
                        && self.building_reserved < self.cfg.building_capacity
                    {
                        if has_special_waiting_veh {
                            self.building_special_empty_wait_sec = 0.0;
                            self.building_special_fallback_to_regular = false;
                        } else if spec_timeout > 0.0 {
                            self.building_special_empty_wait_sec += dt;
                            if self.building_special_empty_wait_sec >= spec_timeout {
                                self.building_special_fallback_to_regular = true;
                            }
                        }
                    } else {
                        self.building_special_empty_wait_sec = 0.0;
                        self.building_special_fallback_to_regular = false;
                    }
                    if self.building_reserved >= self.cfg.building_capacity && boarding_zone_empty {
                        let pause = self.rng.range_f64(
                            self.cfg.building_full_pause_min_sec,
                            self.cfg.building_full_pause_max_sec,
                        );
                        self.building_state = BuildingState::FullPause {
                            remaining_sec: pause,
                        };
                    }
                }
                BuildingState::FullPause { remaining_sec } => {
                    let next = remaining_sec - dt;
                    if next <= 0.0 {
                        self.trigger_building_random_release();
                    } else {
                        self.building_state = BuildingState::FullPause {
                            remaining_sec: next,
                        };
                    }
                }
            },
        }
    }

    // --- Orange Fan-Out (Spawn -> Waiting) Clearance & Dispatch ---

    fn orange_pose_clear_of_siblings(
        &self,
        spawn_idx: usize,
        wait_idx: usize,
        cand_s: f64,
        cand_len: f64,
    ) -> bool {
        let n_wt = self.waiting_lanes.len();
        let Some(br) = self
            .bridges_spawn_wait
            .get(spawn_idx * n_wt + wait_idx)
            .and_then(|o| o.as_ref())
        else {
            return true;
        };
        let p_cand = br.sample(cand_s);
        let w_cand_start = self.waiting_lanes[wait_idx].poly.sample(0.0);
        let gap = self.cfg.min_safe_gap_m;

        let cand_is_special = self.waiting_lanes[wait_idx].is_special;
        for v in &self.vehicles {
            let BoardingVehicleStage::BridgeSpawnToWaiting {
                spawn_idx: o_si,
                wait_idx: o_wi,
            } = v.stage
            else {
                continue;
            };
            if o_si != spawn_idx || o_wi == wait_idx {
                continue;
            }
            // A parked vehicle on a DIFFERENT category branch that has already cleared the
            // immediate split mouth must never choke the open sibling category!
            if self.waiting_lanes[o_wi].is_special != cand_is_special
                && v.speed < 0.25
                && (v.s - 0.5 * v.length_m) >= 3.0
            {
                continue;
            }
            let Some(o_br) = self
                .bridges_spawn_wait
                .get(o_si * n_wt + o_wi)
                .and_then(|o| o.as_ref())
            else {
                continue;
            };
            let p_other = o_br.sample(v.s);
            let w_other_start = self.waiting_lanes[o_wi].poly.sample(0.0);
            let pair_sep = ((w_cand_start.x - w_other_start.x).powi(2)
                + (w_cand_start.z - w_other_start.z).powi(2))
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

    fn spawn_to_waiting_entry_metrics(
        &self,
        spawn_idx: usize,
        wait_idx: usize,
        incoming_len: f64,
    ) -> Option<(usize, f64)> {
        let wt = self.waiting_lanes.get(wait_idx)?;
        let n_wt = self.waiting_lanes.len();
        let gap = self.cfg.min_safe_gap_m;
        let br_opt = self
            .bridges_spawn_wait
            .get(spawn_idx * n_wt + wait_idx)
            .and_then(|o| o.as_ref());
        let br_len = br_opt.map(|b| b.total_len).unwrap_or(0.0);

        let mut min_corridor_rear = br_len + wt.poly.total_len;
        let mut count = 0usize;
        let mut other_spawn_inbound = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                BoardingVehicleStage::Waiting { lane_idx: wi } if wi == wait_idx => {
                    count += 1;
                    let r = br_len + (v.s - 0.5 * v.length_m);
                    if r < min_corridor_rear {
                        min_corridor_rear = r;
                    }
                }
                BoardingVehicleStage::BridgeSpawnToWaiting {
                    spawn_idx: si,
                    wait_idx: wi,
                } if wi == wait_idx => {
                    count += 1;
                    if si == spawn_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < min_corridor_rear {
                            min_corridor_rear = r;
                        }
                    } else {
                        other_spawn_inbound += v.length_m + gap;
                    }
                }
                _ => {}
            }
        }

        let free_m = min_corridor_rear - other_spawn_inbound;
        let throat_res = if br_opt.is_some() {
            self.orange_throat_reserve_m(br_len, wt.is_special)
        } else {
            0.0
        };
        let required_m = if br_opt.is_some() {
            if throat_res > 0.0 {
                throat_res + incoming_len + gap
            } else {
                0.65 * incoming_len + gap * 0.85
            }
        } else {
            incoming_len + gap
        };
        if free_m < required_m {
            return None;
        }
        if br_opt.is_some() && !self.orange_pose_clear_of_siblings(spawn_idx, wait_idx, 0.0, incoming_len) {
            return None;
        }
        Some((count, free_m))
    }

    fn best_waiting_for_spawn(
        &self,
        spawn_idx: usize,
        veh_len: f64,
        want_special: Option<bool>,
    ) -> Option<(usize, usize, f64)> {
        let dedicated_split = self.has_dedicated_spawn_split();
        let sp_is_special = self
            .spawn_lanes
            .get(spawn_idx)
            .is_some_and(|s| s.is_special);
        (0..self.waiting_lanes.len())
            .filter(|&wi| {
                (!dedicated_split || self.waiting_lanes[wi].is_special == sp_is_special)
                    && want_special.is_none_or(|flag| self.waiting_lanes[wi].is_special == flag)
            })
            .filter_map(|wi| {
                let (cnt, free_m) = self.spawn_to_waiting_entry_metrics(spawn_idx, wi, veh_len)?;
                Some((wi, cnt, free_m))
            })
            .min_by(|a, b| {
                a.1.cmp(&b.1)
                    .then_with(|| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal))
            })
    }

    fn try_dispatch_spawn_to_waiting(&mut self) {
        let n_sp = self.spawn_lanes.len();
        let n_wt = self.waiting_lanes.len();
        if n_sp == 0 || n_wt == 0 {
            return;
        }
        let enforce_special_split = self.has_special_waiting() && self.has_regular_waiting();
        for si in 0..n_sp {
            let lane_len = self.spawn_lanes[si].poly.total_len;
            let front = self
                .vehicles
                .iter()
                .enumerate()
                .filter(|(_, v)| v.stage == (BoardingVehicleStage::Spawn { lane_idx: si }))
                .max_by(|a, b| {
                    a.1.s
                        .partial_cmp(&b.1.s)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .and_then(|(idx, v)| {
                    if v.s >= lane_len - 0.15 {
                        Some((idx, v.length_m, v.is_special))
                    } else {
                        None
                    }
                });
            let Some((veh_idx, veh_len, is_spec)) = front else {
                continue;
            };
            let want_special = if enforce_special_split {
                Some(is_spec)
            } else {
                None
            };
            let Some((target_wt, _, _)) =
                self.best_waiting_for_spawn(si, veh_len, want_special)
            else {
                continue;
            };
            let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
            if self.bridges_spawn_wait[si * n_wt + target_wt].is_some() {
                self.vehicles[veh_idx].stage = BoardingVehicleStage::BridgeSpawnToWaiting {
                    spawn_idx: si,
                    wait_idx: target_wt,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = BoardingVehicleStage::Waiting {
                    lane_idx: target_wt,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }
        }
    }

    // --- Green Fan-In (Waiting -> Entry) Stateful Round-Robin & Zipper Slot ---

    fn waiting_to_entry_space(
        &self,
        wait_idx: usize,
        entry_idx: usize,
        incoming_len: f64,
    ) -> Option<f64> {
        let gap = self.cfg.min_safe_gap_m;
        let n_en = self.entry_lanes.len();
        let entry_len = self.entry_lanes.get(entry_idx)?.poly.total_len;
        let br_len_opt = self
            .bridges_wait_entry
            .get(wait_idx * n_en + entry_idx)
            .and_then(|o| o.as_ref())
            .map(|b| b.total_len);

        let mut entry_min_rear = entry_len;
        let mut same_bridge_min_rear = br_len_opt.unwrap_or(0.0) + entry_len;
        let mut sibling_inbound_len = 0.0_f64;

        for v in &self.vehicles {
            match v.stage {
                BoardingVehicleStage::Entry { lane_idx: ei } if ei == entry_idx => {
                    let r = v.s - 0.5 * v.length_m;
                    if r < entry_min_rear {
                        entry_min_rear = r;
                    }
                }
                BoardingVehicleStage::BridgeWaitingToEntry {
                    wait_idx: wi,
                    entry_idx: ei,
                } if ei == entry_idx => {
                    if wi == wait_idx {
                        let r = v.s - 0.5 * v.length_m;
                        if r < same_bridge_min_rear {
                            same_bridge_min_rear = r;
                        }
                    } else {
                        sibling_inbound_len += v.length_m + gap;
                        if let Some(br_len) = br_len_opt {
                            let o_br_len = self
                                .bridges_wait_entry
                                .get(wi * n_en + ei)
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
            let combined_rear =
                same_bridge_min_rear.min(br_len + entry_min_rear - sibling_inbound_len);
            if combined_rear >= 0.75 * incoming_len + gap * 0.9 {
                Some(combined_rear)
            } else {
                None
            }
        } else {
            let free_m = entry_min_rear - sibling_inbound_len;
            if free_m >= incoming_len + gap {
                Some(free_m)
            } else {
                None
            }
        }
    }

    fn best_entry_for_waiting(&self, wait_idx: usize, veh_len: f64) -> Option<(usize, f64)> {
        let n_en = self.entry_lanes.len();
        if n_en == 0 {
            return None;
        }
        let w_end = self.waiting_lanes[wait_idx].poly.end_pt();
        let start = self.entry_rr_cursor % n_en;
        (0..n_en)
            .map(|k| (start + k) % n_en)
            .filter_map(|ei| {
                let free_m = self.waiting_to_entry_space(wait_idx, ei, veh_len)?;
                let e_start = self.entry_lanes[ei].poly.sample(0.0);
                let dist = ((e_start.x - w_end[0]).powi(2) + (e_start.z - w_end[2]).powi(2)).sqrt();
                // Prefer open entry lanes with plenty of space and shorter distance
                Some((ei, free_m, dist))
            })
            .max_by(|a, b| {
                (a.1 - a.2 * 0.15)
                    .partial_cmp(&(b.1 - b.2 * 0.15))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(ei, free_m, _)| (ei, free_m))
    }

    fn front_waiting_vehicle_in_lane(&self, wait_idx: usize) -> Option<(usize, f64)> {
        let lane_len = self.waiting_lanes[wait_idx].poly.total_len;
        self.vehicles
            .iter()
            .enumerate()
            .filter(|(_, v)| v.stage == (BoardingVehicleStage::Waiting { lane_idx: wait_idx }))
            .max_by(|a, b| {
                a.1.s
                    .partial_cmp(&b.1.s)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .and_then(|(idx, v)| {
                if v.s + 0.5 * v.length_m >= lane_len - 1.6 {
                    Some((idx, v.length_m))
                } else {
                    None
                }
            })
    }

    fn lane_has_any_waiting_vehicle(&self, wait_idx: usize) -> bool {
        self.vehicles
            .iter()
            .any(|v| v.stage == (BoardingVehicleStage::Waiting { lane_idx: wait_idx }))
    }

    fn try_dispatch_waiting_to_entry(&mut self) {
        let n_wt = self.waiting_lanes.len();
        let n_en = self.entry_lanes.len();
        if n_wt == 0 || n_en == 0 || !self.is_boarding_quota_open() {
            return;
        }
        let batch = self.cfg.round_robin_batch.max(1);
        let max_dispatches = n_en.max(1);
        let has_special_split = self.has_special_waiting() && self.has_regular_waiting();

        for _ in 0..max_dispatches {
            let Some(want_special) = self.active_boarding_lane_phase() else {
                break;
            };
            let allowed_lanes: Vec<usize> = if has_special_split {
                (0..n_wt)
                    .filter(|&wi| self.waiting_lanes[wi].is_special == want_special)
                    .collect()
            } else {
                (0..n_wt).collect()
            };
            if allowed_lanes.is_empty() {
                break;
            }
            let n_al = allowed_lanes.len();
            let (cur_pos, sent_in_batch) = if want_special && has_special_split {
                (
                    self.special_rr_lane_idx % n_al,
                    &mut self.special_rr_sent_in_batch,
                )
            } else {
                (self.rr_lane_idx % n_al, &mut self.rr_sent_in_batch)
            };
            let _ = sent_in_batch;

            // If the current RR lane is completely empty (no vehicles at all), advance to the
            // next non-empty allowed lane; if it has vehicles moving up toward the front, wait briefly
            // for its turn to finish cleanly before switching lanes.
            let mut chosen_pos: Option<usize> = None;
            if self.lane_has_any_waiting_vehicle(allowed_lanes[cur_pos]) {
                chosen_pos = Some(cur_pos);
            } else {
                for offset in 1..n_al {
                    let cand_pos = (cur_pos + offset) % n_al;
                    if self.lane_has_any_waiting_vehicle(allowed_lanes[cand_pos]) {
                        if want_special && has_special_split {
                            self.special_rr_lane_idx = cand_pos;
                            self.special_rr_sent_in_batch = 0;
                        } else {
                            self.rr_lane_idx = cand_pos;
                            self.rr_sent_in_batch = 0;
                        }
                        chosen_pos = Some(cand_pos);
                        break;
                    }
                }
            }
            let Some(pos) = chosen_pos else {
                break;
            };
            let wi = allowed_lanes[pos];
            let Some((veh_idx, veh_len)) = self.front_waiting_vehicle_in_lane(wi) else {
                // Vehicle in `wi` is still rolling up to the Blue stop line; wait for it!
                break;
            };
            let Some((target_en, _)) = self.best_entry_for_waiting(wi, veh_len) else {
                break;
            };

            let lane_len = self.waiting_lanes[wi].poly.total_len;
            let overflow_s = (self.vehicles[veh_idx].s - lane_len).max(0.0);
            if self.bridges_wait_entry[wi * n_en + target_en].is_some() {
                self.vehicles[veh_idx].stage = BoardingVehicleStage::BridgeWaitingToEntry {
                    wait_idx: wi,
                    entry_idx: target_en,
                };
                self.vehicles[veh_idx].s = overflow_s;
            } else {
                self.vehicles[veh_idx].stage = BoardingVehicleStage::Entry {
                    lane_idx: target_en,
                };
                self.vehicles[veh_idx].s = overflow_s;
            }

            // Reserve capacity immediately in the appropriate regular/special bucket so Green+Red
            // will empty cleanly once total quota hits max!
            let reserve_as_special = if has_special_split {
                want_special
            } else {
                self.waiting_lanes[wi].is_special
            };
            self.vehicles[veh_idx].is_special = reserve_as_special;
            self.reserve_one_boarding_slot(reserve_as_special);
            self.entry_rr_cursor = (target_en + 1) % n_en;

            if want_special && has_special_split {
                self.special_rr_sent_in_batch += 1;
                if self.special_rr_sent_in_batch >= batch {
                    self.special_rr_sent_in_batch = 0;
                    self.special_rr_lane_idx = (pos + 1) % n_al;
                }
            } else {
                self.rr_sent_in_batch += 1;
                if self.rr_sent_in_batch >= batch {
                    self.rr_sent_in_batch = 0;
                    self.rr_lane_idx = (pos + 1) % n_al;
                }
            }
        }
    }

    // --- Spawning with Backpressure ---

    fn spawn_has_space(&self, spawn_idx: usize, incoming_len: f64) -> bool {
        let gap = self.cfg.min_safe_gap_m;
        let lane_len = self.spawn_lanes[spawn_idx].poly.total_len;
        let mut min_rear = lane_len;
        for v in &self.vehicles {
            if v.stage == (BoardingVehicleStage::Spawn { lane_idx: spawn_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear >= incoming_len + gap
    }

    fn try_spawn_vehicles(&mut self, dt: f64) {
        if self.external_spawn_feed
            || self.spawn_paused
            || !self.cfg.has_any_allowed_pool_vehicle()
        {
            self.spawn_blocked_backpressure = false;
            return;
        }
        let n_sp = self.spawn_lanes.len();
        if n_sp == 0 {
            return;
        }
        let base_interval = self.cfg.spawn_interval_sec;
        let mut blocked_cnt = 0usize;

        let dedicated_spawn_split =
            self.has_dedicated_spawn_split() && !self.cfg.special_model_paths.is_empty();
        let has_special_split = self.has_special_waiting()
            && self.has_regular_waiting()
            && !self.cfg.special_model_paths.is_empty();

        for si in 0..n_sp {
            self.spawn_lanes[si].spawn_cooldown =
                (self.spawn_lanes[si].spawn_cooldown - dt).max(0.0);
            let spawn_filter = if dedicated_spawn_split {
                Some(self.spawn_lanes[si].is_special)
            } else if has_special_split {
                let free_spec = self.remaining_buffer_space_for_category(true);
                let free_reg = self.remaining_buffer_space_for_category(false);
                if free_spec < 4.5 && free_reg >= 4.5 {
                    Some(false)
                } else if free_reg < 4.5 && free_spec >= 4.5 {
                    Some(true)
                } else if free_spec < 4.5 && free_reg < 4.5 {
                    // Both full: prefer regular since regular boards first and opens up first
                    Some(false)
                } else {
                    None
                }
            } else {
                None
            };
            // Lock next picked model per lane so long vehicles (Bus/Truck) are never starved
            // by small motorbikes when Pink Spawn has backpressure!
            let pool_idx = match self.spawn_lanes[si].pending_pool_idx {
                Some(p)
                    if p < self.cfg.vehicle_pool.len()
                        && self.cfg.model_is_allowed(&self.cfg.vehicle_pool[p].model_path)
                        && spawn_filter.is_none_or(|f| self.pool_idx_is_special(p) == f) =>
                {
                    p
                }
                _ => {
                    let p = self.pick_vehicle_pool_idx_filtered(spawn_filter);
                    self.spawn_lanes[si].pending_pool_idx = Some(p);
                    p
                }
            };
            let len = self.cfg.vehicle_pool[pool_idx].length_m.clamp(1.2, 24.0);
            if !self.spawn_has_space(si, len) {
                blocked_cnt += 1;
                continue;
            }
            if self.spawn_lanes[si].spawn_cooldown > 0.0 {
                continue;
            }
            let is_spec = self.pool_idx_is_special(pool_idx);
            let id = self.next_vehicle_id;
            self.next_vehicle_id += 1;
            let init_s = (0.5 * len).min(self.spawn_lanes[si].poly.total_len * 0.5);
            self.vehicles.push(BoardingVehicle {
                id,
                pool_idx,
                custom_entry: None,
                is_special: is_spec,
                stage: BoardingVehicleStage::Spawn { lane_idx: si },
                s: init_s,
                speed: self.cfg.approach_speed_mps * 0.65,
                length_m: len,
            });
            self.spawn_lanes[si].pending_pool_idx = None;
            let jitter = self.rng.range_f64(0.8, 1.25);
            self.spawn_lanes[si].spawn_cooldown = base_interval * jitter;
        }
        self.spawn_blocked_backpressure = blocked_cnt == n_sp;
    }

    fn entry_min_rear(&self, entry_idx: usize) -> f64 {
        let entry_len = self
            .entry_lanes
            .get(entry_idx)
            .map(|e| e.poly.total_len)
            .unwrap_or(0.0);
        let mut min_rear = entry_len;
        for v in &self.vehicles {
            if v.stage == (BoardingVehicleStage::Entry { lane_idx: entry_idx }) {
                let r = v.s - 0.5 * v.length_m;
                if r < min_rear {
                    min_rear = r;
                }
            }
        }
        min_rear
    }

    // --- Kinematics, Look-Ahead, Zipper Merge & Non-Overlap ---

    fn integrate_vehicles(&mut self, dt: f64) {
        let gap = self.cfg.min_safe_gap_m;
        let max_accel = 4.5_f64;
        let max_decel = 9.5_f64;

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
                BoardingVehicleStage::Spawn { .. }
                | BoardingVehicleStage::BridgeSpawnToWaiting { .. }
                | BoardingVehicleStage::Waiting { .. } => self.cfg.approach_speed_mps,
                BoardingVehicleStage::BridgeWaitingToEntry { .. }
                | BoardingVehicleStage::Entry { .. }
                | BoardingVehicleStage::Unload { .. } => self.cfg.boarding_speed_mps,
            };

            // (1) Same-stage car-following
            let mut min_headway = f64::INFINITY;
            let mut leader_speed = desired;
            for j in 0..n {
                if i == j {
                    continue;
                }
                let other = &self.vehicles[j];
                if other.stage != v.stage || other.s <= v.s {
                    continue;
                }
                let bumper_gap = (other.s - 0.5 * other.length_m) - (v.s + 0.5 * v.length_m);
                if bumper_gap < min_headway {
                    min_headway = bumper_gap;
                    leader_speed = other.speed;
                }
            }

            // (2) Bridge look-ahead into destination lane
            let dest_stage = match v.stage {
                BoardingVehicleStage::BridgeSpawnToWaiting { wait_idx, .. } => {
                    Some(BoardingVehicleStage::Waiting { lane_idx: wait_idx })
                }
                BoardingVehicleStage::BridgeWaitingToEntry { entry_idx, .. } => {
                    Some(BoardingVehicleStage::Entry { lane_idx: entry_idx })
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

            // (2b) Sibling bridge throat clearance (Orange Y-split & Green Y-merge)
            match v.stage {
                BoardingVehicleStage::BridgeSpawnToWaiting {
                    spawn_idx,
                    wait_idx,
                } => {
                    let p_v = poly.sample(v.s);
                    let w_v_start = self.waiting_lanes[wait_idx].poly.sample(0.0);
                    let v_branch_special = self.waiting_lanes[wait_idx].is_special;
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let BoardingVehicleStage::BridgeSpawnToWaiting {
                            spawn_idx: o_si,
                            wait_idx: o_wi,
                        } = other.stage
                        else {
                            continue;
                        };
                        if o_si != spawn_idx || o_wi == wait_idx {
                            continue;
                        }
                        // Never let a stopped vehicle parked on a DIFFERENT category branch (e.g.
                        // waiting motorbike on Special branch) freeze a moving vehicle on an open branch!
                        if self.waiting_lanes[o_wi].is_special != v_branch_special
                            && other.speed < 0.25
                        {
                            continue;
                        }
                        // Strict antisymmetric priority so two vehicles curving around a 90-degree
                        // Orange fan-out NEVER mutually yield to each other and deadlock!
                        let other_has_priority = other.s > v.s + 0.15
                            || ((other.s - v.s).abs() <= 0.15
                                && (o_wi < wait_idx || (o_wi == wait_idx && other.id < v.id)));
                        if !other_has_priority {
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
                        let w_o_start = self.waiting_lanes[o_wi].poly.sample(0.0);
                        let pair_sep = ((w_v_start.x - w_o_start.x).powi(2)
                            + (w_v_start.z - w_o_start.z).powi(2))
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
                BoardingVehicleStage::BridgeWaitingToEntry {
                    wait_idx,
                    entry_idx,
                } => {
                    let rem_v = lane_len - v.s;
                    for j in 0..n {
                        if i == j {
                            continue;
                        }
                        let other = &self.vehicles[j];
                        let BoardingVehicleStage::BridgeWaitingToEntry {
                            wait_idx: o_wi,
                            entry_idx: o_ei,
                        } = other.stage
                        else {
                            continue;
                        };
                        if o_ei != entry_idx || o_wi == wait_idx {
                            continue;
                        }
                        let Some(o_poly) = self.poly_for_stage(other.stage) else {
                            continue;
                        };
                        let rem_o = o_poly.total_len - other.s;
                        let other_has_priority = rem_o < rem_v - 0.15
                            || ((rem_o - rem_v).abs() <= 0.15
                                && (o_wi < wait_idx
                                    || (o_wi == wait_idx && other.id < v.id)));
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

            // (2c) Spawn front-car look-ahead across the Pink -> Orange Y-split
            let enforce_special_split = self.has_special_waiting() && self.has_regular_waiting();
            let mut spawn_can_enter_orange = false;
            if let BoardingVehicleStage::Spawn { lane_idx: si } = v.stage
                && !min_headway.is_finite()
            {
                let want_spec = if enforce_special_split {
                    Some(v.is_special)
                } else {
                    None
                };
                if let Some((target_wi, _, _)) =
                    self.best_waiting_for_spawn(si, v.length_m, want_spec)
                {
                    spawn_can_enter_orange = true;
                    let dist_to_split = lane_len - (v.s + 0.5 * v.length_m);
                    let n_wt = self.waiting_lanes.len();
                    let br_len = self
                        .bridges_spawn_wait
                        .get(si * n_wt + target_wi)
                        .and_then(|o| o.as_ref())
                        .map(|b| b.total_len)
                        .unwrap_or(0.0);
                    for j in 0..n {
                        let other = &self.vehicles[j];
                        match other.stage {
                            BoardingVehicleStage::BridgeSpawnToWaiting {
                                spawn_idx: o_si,
                                wait_idx: o_wi,
                            } if o_si == si && o_wi == target_wi => {
                                let bumper_gap = dist_to_split + (other.s - 0.5 * other.length_m);
                                if bumper_gap < min_headway {
                                    min_headway = bumper_gap;
                                    leader_speed = other.speed;
                                }
                            }
                            BoardingVehicleStage::Waiting { lane_idx: o_wi }
                                if o_wi == target_wi =>
                            {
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
                    let dist_to_split = lane_len - (v.s + 0.5 * v.length_m);
                    for j in 0..n {
                        let other = &self.vehicles[j];
                        if let BoardingVehicleStage::BridgeSpawnToWaiting {
                            spawn_idx: o_si, ..
                        } = other.stage
                            && o_si == si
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

            // (3) Stop line constraints (Spawn end when Orange/Blue full, Waiting end when waiting)
            match v.stage {
                BoardingVehicleStage::Spawn { .. } => {
                    if !spawn_can_enter_orange {
                        let dist = lane_len - (v.s + 0.5 * v.length_m);
                        if dist <= 0.08 {
                            desired = 0.0;
                        } else {
                            desired = desired.min((2.0 * 4.2 * dist).sqrt());
                        }
                    }
                }
                BoardingVehicleStage::Waiting { lane_idx: wi } => {
                    let is_active_rr =
                        self.is_boarding_quota_open() && (self.rr_lane_idx % self.waiting_lanes.len()) == wi;
                    let can_go = is_active_rr
                        && !min_headway.is_finite()
                        && self.best_entry_for_waiting(wi, v.length_m).is_some();
                    if !can_go {
                        let dist = lane_len - (v.s + 0.5 * v.length_m);
                        if dist <= 0.08 {
                            desired = 0.0;
                        } else {
                            desired = desired.min((2.0 * 4.2 * dist).sqrt());
                        }
                    }
                }
                BoardingVehicleStage::Unload { .. } => {
                    if self.external_unload_sink && self.external_unload_blocked {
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
            let can_cross_spawn =
                if let BoardingVehicleStage::Spawn { lane_idx: si } = self.vehicles[i].stage {
                    let veh_len = self.vehicles[i].length_m;
                    let want_spec = if self.has_special_waiting() && self.has_regular_waiting() {
                        Some(self.vehicles[i].is_special)
                    } else {
                        None
                    };
                    self.best_waiting_for_spawn(si, veh_len, want_spec).is_some()
                } else {
                    false
                };
            let entry_clear = if let BoardingVehicleStage::BridgeWaitingToEntry { entry_idx, .. } =
                self.vehicles[i].stage
            {
                let veh_len = self.vehicles[i].length_m;
                self.entry_min_rear(entry_idx) >= 0.5 * veh_len + gap * 0.65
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
                BoardingVehicleStage::Spawn { .. } => {
                    let max_s = if can_cross_spawn {
                        lane_len
                    } else {
                        (lane_len - 0.5 * v.length_m).max(0.0)
                    };
                    if v.s > max_s {
                        v.s = max_s;
                        if !can_cross_spawn {
                            v.speed = 0.0;
                        }
                    }
                }
                BoardingVehicleStage::BridgeSpawnToWaiting { wait_idx, .. } => {
                    if v.s >= lane_len {
                        v.stage = BoardingVehicleStage::Waiting { lane_idx: wait_idx };
                        v.s = (v.s - lane_len).max(0.0);
                    }
                }
                BoardingVehicleStage::Waiting { .. } => {
                    let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                    if v.s > max_s {
                        v.s = max_s;
                        v.speed = 0.0;
                    }
                }
                BoardingVehicleStage::BridgeWaitingToEntry { entry_idx, .. } => {
                    if v.s >= lane_len {
                        if entry_clear {
                            v.stage = BoardingVehicleStage::Entry {
                                lane_idx: entry_idx,
                            };
                            v.s = (v.s - lane_len).max(0.0);
                        } else {
                            v.s = lane_len;
                            v.speed = 0.0;
                        }
                    }
                }
                BoardingVehicleStage::Entry { .. } => {
                    if v.s >= lane_len {
                        to_remove.push((i, None));
                    }
                }
                BoardingVehicleStage::Unload { lane_idx } => {
                    if self.external_unload_sink && self.external_unload_blocked {
                        let max_s = (lane_len - 0.5 * v.length_m).max(0.0);
                        if v.s > max_s {
                            v.s = max_s;
                            v.speed = 0.0;
                        }
                    } else if v.s >= lane_len {
                        to_remove.push((i, Some(lane_idx)));
                    }
                }
            }
        }

        let mut boarded_regular_now = 0usize;
        let mut boarded_special_now = 0usize;
        let mut unloaded_regular_now = 0usize;
        let mut unloaded_special_now = 0usize;
        let mut handoffs_rev = Vec::new();
        for (idx, unload_lane_opt) in to_remove.into_iter().rev() {
            let lane_len = self
                .poly_for_stage(self.vehicles[idx].stage)
                .map(|p| p.total_len)
                .unwrap_or(0.0);
            let removed = self.vehicles.swap_remove(idx);
            if let Some(ul_idx) = unload_lane_opt {
                if removed.is_special {
                    unloaded_special_now += 1;
                } else {
                    unloaded_regular_now += 1;
                }
                if self.external_unload_sink
                    && let Some(entry) = removed
                        .custom_entry
                        .as_ref()
                        .or_else(|| self.cfg.vehicle_pool.get(removed.pool_idx))
                        .cloned()
                {
                    handoffs_rev.push(ExternalBoardingUnloadVehicle {
                        unload_lane_idx: ul_idx,
                        entry,
                        speed: removed.speed,
                        is_special: removed.is_special,
                        overflow_s: (removed.s - lane_len).max(0.0),
                    });
                }
            } else if removed.is_special {
                boarded_special_now += 1;
            } else {
                boarded_regular_now += 1;
            }
        }
        for h in handoffs_rev.into_iter().rev() {
            self.pending_unload_handoffs.push(h);
        }
        for _ in 0..boarded_regular_now {
            self.record_one_vehicle_boarded(false);
        }
        for _ in 0..boarded_special_now {
            self.record_one_vehicle_boarded(true);
        }
        for _ in 0..unloaded_regular_now {
            self.record_one_vehicle_unloaded(false);
        }
        for _ in 0..unloaded_special_now {
            self.record_one_vehicle_unloaded(true);
        }

        self.enforce_non_overlap();
    }

    fn enforce_non_overlap(&mut self) {
        let gap = self.cfg.min_safe_gap_m * 0.85;
        let n_sp = self.spawn_lanes.len();
        let n_wt = self.waiting_lanes.len();
        let n_en = self.entry_lanes.len();

        let mut stages = Vec::new();
        for si in 0..n_sp {
            stages.push(BoardingVehicleStage::Spawn { lane_idx: si });
            for wi in 0..n_wt {
                if self.bridges_spawn_wait[si * n_wt + wi].is_some() {
                    stages.push(BoardingVehicleStage::BridgeSpawnToWaiting {
                        spawn_idx: si,
                        wait_idx: wi,
                    });
                }
            }
        }
        for wi in 0..n_wt {
            stages.push(BoardingVehicleStage::Waiting { lane_idx: wi });
            for ei in 0..n_en {
                if self.bridges_wait_entry[wi * n_en + ei].is_some() {
                    stages.push(BoardingVehicleStage::BridgeWaitingToEntry {
                        wait_idx: wi,
                        entry_idx: ei,
                    });
                }
            }
        }
        for ei in 0..n_en {
            stages.push(BoardingVehicleStage::Entry { lane_idx: ei });
        }
        for ui in 0..self.unload_lanes.len() {
            stages.push(BoardingVehicleStage::Unload { lane_idx: ui });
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

        // Enforce Orange -> Blue seam clearance
        for si in 0..n_sp {
            for wi in 0..n_wt {
                let Some(br_len) = self.bridges_spawn_wait[si * n_wt + wi]
                    .as_ref()
                    .map(|b| b.total_len)
                else {
                    continue;
                };
                let wait_min = self
                    .vehicles
                    .iter()
                    .filter(|v| v.stage == (BoardingVehicleStage::Waiting { lane_idx: wi }))
                    .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                    .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
                let Some((w_rear, w_spd)) = wait_min else {
                    continue;
                };
                for v in &mut self.vehicles {
                    if v.stage
                        == (BoardingVehicleStage::BridgeSpawnToWaiting {
                            spawn_idx: si,
                            wait_idx: wi,
                        })
                    {
                        let max_s = (br_len + w_rear) - 0.5 * v.length_m - gap;
                        if v.s > max_s {
                            v.s = max_s.max(0.0);
                            v.speed = v.speed.min(w_spd);
                        }
                    }
                }
            }
        }

        // Enforce Green -> Red seam & zipper spacing across converging Green bridges
        for ei in 0..n_en {
            let entry_min = self
                .vehicles
                .iter()
                .filter(|v| v.stage == (BoardingVehicleStage::Entry { lane_idx: ei }))
                .map(|v| (v.s - 0.5 * v.length_m, v.speed))
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

            let mut merging: Vec<(usize, f64, usize, u64)> = Vec::new();
            for (idx, v) in self.vehicles.iter().enumerate() {
                if let BoardingVehicleStage::BridgeWaitingToEntry {
                    wait_idx: wi,
                    entry_idx,
                } = v.stage
                    && entry_idx == ei
                    && let Some(br_len) = self.bridges_wait_entry[wi * n_en + ei]
                        .as_ref()
                        .map(|b| b.total_len)
                {
                    merging.push((idx, br_len, wi, v.id));
                }
            }
            if let Some((e_rear, e_spd)) = entry_min {
                for &(idx, br_len, _, _) in &merging {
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
                        .then_with(|| a.2.cmp(&b.2))
                        .then_with(|| a.3.cmp(&b.3))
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

    // --- Live Status & 3D Poses (Vehicles + Ships!) ---

    pub fn live_status(&self) -> TrafficBoardingLiveStatus {
        let in_boarding = self.count_vehicles_in_boarding_zone();
        let unloading_cnt = self.count_vehicles_unloading();
        let waiting = self
            .vehicles
            .len()
            .saturating_sub(in_boarding + unloading_cnt);
        let boarding_open = self.is_boarding_quota_open();

        match self.cfg.target_mode {
            BoardingTargetMode::Vessel => {
                let primary = self
                    .vessels
                    .iter()
                    .find(|v| !matches!(v.phase, VesselPhase::Departing))
                    .or_else(|| self.vessels.first());

                if let Some(v) = primary {
                    let name = self
                        .cfg
                        .vessel_pool
                        .get(v.pool_idx)
                        .map(|s| s.name.clone())
                        .unwrap_or_else(|| "Kapal".into());
                    let is_unloading = v.phase == VesselPhase::Unloading;
                    let (phase_label, cur_occ, cur_res, cur_cap, pause_rem) = match v.phase {
                        VesselPhase::Arriving => (
                            format!("{name} Mendekat ke Dermaga..."),
                            0,
                            0,
                            v.capacity,
                            0.0,
                        ),
                        VesselPhase::OpeningRamp { remaining_sec } => (
                            format!("{name} Sandar — Buka Rampa ({remaining_sec:.1} dtk)"),
                            0,
                            0,
                            v.capacity,
                            remaining_sec as f32,
                        ),
                        VesselPhase::Unloading => (
                            if v.forced_finish_unload || v.unloaded_spawned >= v.unload_count {
                                format!(
                                    "Bongkar {name}: {}/{} (Menunggu mobil terakhir keluar...)",
                                    v.unloaded_exited, v.unload_count
                                )
                            } else if v.special_unload_quota > 0 {
                                let in_spec_ul = v.unloaded_spawned >= v.regular_unload_quota;
                                let prefix = if in_spec_ul {
                                    "Bongkar Khusus"
                                } else {
                                    "Bongkar"
                                };
                                format!(
                                    "{prefix} {name}: {}/{} (Biasa {}/{} • Khusus {}/{})",
                                    v.unloaded_exited,
                                    v.unload_count,
                                    v.regular_unloaded_exited,
                                    v.regular_unload_quota,
                                    v.special_unloaded_exited,
                                    v.special_unload_quota
                                )
                            } else {
                                format!(
                                    "Bongkar {name}: {}/{} keluar",
                                    v.unloaded_exited, v.unload_count
                                )
                            },
                            v.unloaded_exited,
                            v.unloaded_spawned,
                            v.unload_count,
                            0.0,
                        ),
                        VesselPhase::Boarding => {
                            if v.forced_depart || v.reserved >= v.capacity {
                                (
                                    format!(
                                        "{name} Penuh ({}/{}) — Mengosongkan Ramp...",
                                        v.boarded, v.capacity
                                    ),
                                    v.boarded,
                                    v.reserved,
                                    v.capacity,
                                    0.0,
                                )
                            } else if v.empty_queue_wait_sec > 0.05
                                && self.cfg.empty_queue_depart_timeout_sec > 0.0
                            {
                                let rem = (self.cfg.empty_queue_depart_timeout_sec
                                    - v.empty_queue_wait_sec)
                                    .max(0.0);
                                (
                                    format!(
                                        "{name} ({}/{}) — Antrean Kosong, Tunggu {rem:.1} dtk -> Berangkat",
                                        v.boarded, v.capacity
                                    ),
                                    v.boarded,
                                    v.reserved,
                                    v.capacity,
                                    rem as f32,
                                )
                            } else if v.special_empty_wait_sec > 0.05
                                && !v.special_fallback_to_regular
                                && self.cfg.special_wait_timeout_sec > 0.0
                            {
                                let rem = (self.cfg.special_wait_timeout_sec
                                    - v.special_empty_wait_sec)
                                    .max(0.0);
                                (
                                    format!(
                                        "{name} ({}/{}) — Tunggu Jalur Khusus {rem:.1} dtk (fallback biasa)",
                                        v.boarded, v.capacity
                                    ),
                                    v.boarded,
                                    v.reserved,
                                    v.capacity,
                                    rem as f32,
                                )
                            } else if v.special_quota > 0 {
                                let in_spec = v.regular_reserved >= v.regular_quota;
                                let prefix = if in_spec { "Muat Khusus" } else { "Muat" };
                                (
                                    format!(
                                        "{prefix} {name}: {}/{} (Biasa {}/{} • Khusus {}/{})",
                                        v.boarded,
                                        v.capacity,
                                        v.regular_boarded,
                                        v.regular_quota,
                                        v.special_boarded,
                                        v.special_quota
                                    ),
                                    v.boarded,
                                    v.reserved,
                                    v.capacity,
                                    0.0,
                                )
                            } else {
                                (
                                    format!("Muat {name}: {}/{}", v.boarded, v.capacity),
                                    v.boarded,
                                    v.reserved,
                                    v.capacity,
                                    0.0,
                                )
                            }
                        }
                        VesselPhase::ClosingRamp { remaining_sec } => (
                            format!("{name} Tutup Rampa ({remaining_sec:.1} dtk)"),
                            v.boarded,
                            v.reserved,
                            v.capacity,
                            remaining_sec as f32,
                        ),
                        VesselPhase::Departing => (
                            format!("{name} Berangkat — Menunggu Kapal Berikutnya"),
                            v.boarded,
                            v.reserved,
                            v.capacity,
                            0.0,
                        ),
                    };
                    TrafficBoardingLiveStatus {
                        target_mode: BoardingTargetMode::Vessel,
                        phase_label,
                        active_vessel_name: Some(name),
                        current_occupancy: cur_occ,
                        current_reserved: cur_res,
                        current_capacity: cur_cap,
                        has_special_quota: v.special_quota > 0,
                        boarding_special_phase: v.special_quota > 0
                            && v.phase == VesselPhase::Boarding
                            && v.regular_reserved >= v.regular_quota,
                        current_regular_boarded: v.regular_boarded,
                        current_regular_quota: v.regular_quota,
                        current_special_boarded: v.special_boarded,
                        current_special_quota: v.special_quota,
                        boarding_open,
                        is_unloading,
                        vehicles_in_boarding_zone: in_boarding,
                        vehicles_waiting: waiting,
                        total_boarded: self.total_boarded,
                        total_unloaded: self.total_unloaded,
                        vessels_departed: self.vessels_departed,
                        spawn_blocked_backpressure: self.spawn_blocked_backpressure,
                        spawn_paused: self.spawn_paused,
                        active_rr_lane_idx: self.rr_lane_idx % self.waiting_lanes.len().max(1),
                        pause_remaining_sec: pause_rem,
                    }
                } else {
                    TrafficBoardingLiveStatus {
                        target_mode: BoardingTargetMode::Vessel,
                        phase_label: "Menunggu Kapal Berikutnya...".into(),
                        active_vessel_name: None,
                        current_occupancy: 0,
                        current_reserved: 0,
                        current_capacity: 0,
                        has_special_quota: false,
                        boarding_special_phase: false,
                        current_regular_boarded: 0,
                        current_regular_quota: 0,
                        current_special_boarded: 0,
                        current_special_quota: 0,
                        boarding_open: false,
                        is_unloading: false,
                        vehicles_in_boarding_zone: in_boarding,
                        vehicles_waiting: waiting,
                        total_boarded: self.total_boarded,
                        total_unloaded: self.total_unloaded,
                        vessels_departed: self.vessels_departed,
                        spawn_blocked_backpressure: self.spawn_blocked_backpressure,
                        spawn_paused: self.spawn_paused,
                        active_rr_lane_idx: self.rr_lane_idx % self.waiting_lanes.len().max(1),
                        pause_remaining_sec: 0.0,
                    }
                }
            }
            BoardingTargetMode::Building => {
                let cap = self.cfg.building_capacity;
                let (reg_q, spec_q) = self.building_quotas();
                let in_spec = spec_q > 0 && self.building_regular_reserved >= reg_q;
                let (phase_label, pause_rem) = match self.building_state {
                    BuildingState::Accepting => {
                        if self.building_reserved >= cap {
                            (
                                format!(
                                    "Gedung Penuh ({}/{}) — Mengosongkan Jalur Masuk...",
                                    self.building_occupancy, cap
                                ),
                                0.0,
                            )
                        } else if spec_q > 0 {
                            let prefix = if in_spec {
                                "Masuk Khusus Gedung"
                            } else {
                                "Masuk Gedung"
                            };
                            (
                                format!(
                                    "{prefix}: {}/{} (Biasa {}/{} • Khusus {}/{})",
                                    self.building_occupancy,
                                    cap,
                                    self.building_regular_occupancy,
                                    reg_q,
                                    self.building_special_occupancy,
                                    spec_q
                                ),
                                0.0,
                            )
                        } else {
                            (format!("Masuk Gedung: {}/{}", self.building_occupancy, cap), 0.0)
                        }
                    }
                    BuildingState::FullPause { remaining_sec } => (
                        format!(
                            "Gedung Penuh ({}/{}) — Jeda {remaining_sec:.1} dtk",
                            self.building_occupancy, cap
                        ),
                        remaining_sec as f32,
                    ),
                };
                TrafficBoardingLiveStatus {
                    target_mode: BoardingTargetMode::Building,
                    phase_label,
                    active_vessel_name: None,
                    current_occupancy: self.building_occupancy,
                    current_reserved: self.building_reserved,
                    current_capacity: cap,
                    has_special_quota: spec_q > 0,
                    boarding_special_phase: in_spec && self.building_state == BuildingState::Accepting,
                    current_regular_boarded: self.building_regular_occupancy,
                    current_regular_quota: reg_q,
                    current_special_boarded: self.building_special_occupancy,
                    current_special_quota: spec_q,
                    boarding_open,
                    is_unloading: false,
                    vehicles_in_boarding_zone: in_boarding,
                    vehicles_waiting: waiting,
                    total_boarded: self.total_boarded,
                    total_unloaded: 0,
                    vessels_departed: 0,
                    spawn_blocked_backpressure: self.spawn_blocked_backpressure,
                    spawn_paused: self.spawn_paused,
                    active_rr_lane_idx: self.rr_lane_idx % self.waiting_lanes.len().max(1),
                    pause_remaining_sec: pause_rem,
                }
            }
        }
    }

    pub fn active_poses(&self) -> Vec<TrafficVehiclePose> {
        let mut out = Vec::with_capacity(self.vehicles.len() + self.vessels.len());
        let alpha = self.render_alpha_sec;

        // 1. All queued & boarding vehicles
        for v in &self.vehicles {
            let Some(entry) = v
                .custom_entry
                .as_ref()
                .or_else(|| self.cfg.vehicle_pool.get(v.pool_idx))
            else {
                continue;
            };
            let Some(poly) = self.poly_for_stage(v.stage) else {
                continue;
            };
            let extrap_s = (v.s + v.speed * alpha).clamp(0.0, poly.total_len);
            let sample = poly.sample(extrap_s);
            let yaw_deg = sample.fx.atan2(sample.fz).to_degrees() + entry.rot_y_offset_deg;

            let fade_scale = match v.stage {
                BoardingVehicleStage::Entry { .. } => {
                    let rem = poly.total_len - extrap_s;
                    (rem / 2.2).clamp(0.0, 1.0) as f32
                }
                BoardingVehicleStage::Unload { .. } => {
                    let in_f = (extrap_s / 2.0).clamp(0.1, 1.0);
                    let out_f = if self.external_unload_sink {
                        1.0
                    } else {
                        ((poly.total_len - extrap_s) / 2.2).clamp(0.0, 1.0)
                    };
                    in_f.min(out_f) as f32
                }
                _ => 1.0,
            };

            let lane_source_idx = match v.stage {
                BoardingVehicleStage::Spawn { lane_idx }
                | BoardingVehicleStage::BridgeSpawnToWaiting {
                    spawn_idx: lane_idx, ..
                } => self
                    .spawn_lanes
                    .get(lane_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                BoardingVehicleStage::Waiting { lane_idx }
                | BoardingVehicleStage::BridgeWaitingToEntry {
                    wait_idx: lane_idx, ..
                } => self
                    .waiting_lanes
                    .get(lane_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                BoardingVehicleStage::Entry { lane_idx } => self
                    .entry_lanes
                    .get(lane_idx)
                    .map(|l| l.source_idx)
                    .unwrap_or(0),
                BoardingVehicleStage::Unload { lane_idx } => self
                    .unload_lanes
                    .get(lane_idx)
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

        // 2. Active 3D ships (Vessel Mode) rendered cleanly through the same 3D scene pool!
        if self.cfg.target_mode == BoardingTargetMode::Vessel {
            for ship in &self.vessels {
                let Some(entry) = self.cfg.vessel_pool.get(ship.pool_idx) else {
                    continue;
                };
                let (poly_opt, is_departing) = match ship.phase {
                    VesselPhase::Departing => (self.vessel_departure_poly.as_ref(), true),
                    _ => (self.vessel_arrival_poly.as_ref(), false),
                };
                let Some(poly) = poly_opt else {
                    continue;
                };
                let extrap_s = (ship.s + ship.speed * alpha).clamp(0.0, poly.total_len);
                let sample = poly.sample(extrap_s);
                let route_heading = sample.fx.atan2(sample.fz).to_degrees();
                let arrival_end_heading = self
                    .vessel_arrival_poly
                    .as_ref()
                    .map(|p| {
                        let s_end = p.sample(p.total_len);
                        s_end.fx.atan2(s_end.fz).to_degrees()
                    })
                    .unwrap_or(route_heading);
                let dep_start_heading = self
                    .vessel_departure_poly
                    .as_ref()
                    .map(|p| {
                        let s0 = p.sample(0.0);
                        s0.fx.atan2(s0.fz).to_degrees()
                    })
                    .unwrap_or(route_heading);
                let m_stage = match ship.phase {
                    VesselPhase::Arriving => VesselManeuverStage::Arriving,
                    VesselPhase::Departing => VesselManeuverStage::Departing,
                    _ => VesselManeuverStage::Docked,
                };
                let yaw_deg = compute_vessel_maneuver_yaw_deg(
                    m_stage,
                    extrap_s,
                    poly.total_len,
                    route_heading,
                    arrival_end_heading,
                    dep_start_heading,
                    entry.rot_y_offset_deg,
                    entry.dock_rot_y_deg,
                    entry.departure_rot_y_deg,
                    entry.maneuver_distance_m,
                );

                let fade_scale = if is_departing {
                    let rem = poly.total_len - extrap_s;
                    (rem / 6.0).clamp(0.0, 1.0) as f32
                } else if ship.phase == VesselPhase::Arriving {
                    (extrap_s / 5.0).clamp(0.15, 1.0) as f32
                } else {
                    1.0
                };

                out.push(TrafficVehiclePose {
                    vehicle_id: BOARDING_VESSEL_ID_BASE | ship.id,
                    lane_source_idx: ship.pool_idx,
                    model_path: entry.model_path.clone(),
                    x: sample.x as f32,
                    y: (sample.y + entry.y_offset_m) as f32,
                    z: sample.z as f32,
                    rot_y_deg: yaw_deg as f32,
                    scale: entry.scale as f32,
                    fade_scale,
                    speed_mps: ship.speed as f32,
                    behavior: if ship.speed < 0.25 {
                        TrafficBehaviorState::WaitingSignal
                    } else {
                        TrafficBehaviorState::Cruising
                    },
                });
            }
        }

        out
    }
}
