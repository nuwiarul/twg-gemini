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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum CorridorLiveAction {
    SetFlowMode { mode: CorridorFlowMode },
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
    pub active_vehicles: usize,
    pub total_exited: u64,
    pub external_spawn_feed: bool,
    pub external_exit_sink: bool,
}

#[derive(Debug, Clone)]
pub struct ExternalCorridorExitVehicle {
    pub target_gate_id: Uuid,
    pub entry: TrafficVehicleEntry,
    pub speed: f64,
    pub overflow_s: f64,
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
}

#[derive(Debug, Clone)]
struct CompiledCorridorLane {
    poly: CompiledPoly,
    max_vehicles_override: Option<u32>,
    min_speed: f64,
    max_speed: f64,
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
    external_spawn_feed: bool,
    external_gate_targets: Vec<GateExternalTargetState>,
    pending_exit_handoffs: Vec<ExternalCorridorExitVehicle>,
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
            let min_s = l
                .min_speed_override
                .unwrap_or(clean.min_speed_mps)
                .clamp(1.0, 50.0);
            let max_s = l
                .max_speed_override
                .unwrap_or(clean.max_speed_mps)
                .clamp(min_s, 60.0);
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
                min_speed: min_s,
                max_speed: max_s,
                allowed_indices,
                spawn_cooldown: 0.2 * i as f64,
            });
        }
        let initial_mode = clean.initial_flow_mode;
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
            external_spawn_feed: false,
            external_gate_targets: Vec::new(),
            pending_exit_handoffs: Vec::new(),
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
        self.pending_exit_handoffs.clear();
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

    pub fn take_exited_vehicles(&mut self) -> Vec<ExternalCorridorExitVehicle> {
        std::mem::take(&mut self.pending_exit_handoffs)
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
        let desired_speed = self.rng.range_f64(lane.min_speed, lane.max_speed);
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
            speed: speed.clamp(1.0, lane.max_speed.max(speed)),
            desired_speed,
            length_m: len,
            lateral_offset: 0.0,
            target_lateral_offset: 0.0,
            is_overtaking: false,
            is_yielding: false,
            is_despawning: false,
            despawn_progress: 0.0,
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
        if self.external_spawn_feed || self.cfg.vehicle_pool.is_empty() {
            return;
        }
        for li in 0..self.lanes.len() {
            self.lanes[li].spawn_cooldown = (self.lanes[li].spawn_cooldown - dt).max(0.0);
            if self.lanes[li].spawn_cooldown > 0.0 {
                continue;
            }
            let Some(entry) = self.pick_entry(li) else {
                continue;
            };
            let len = entry.length_m.clamp(1.2, 24.0);
            if !self.lane_has_spawn_space(li, len) {
                continue;
            }
            let lane = &self.lanes[li];
            let desired_speed = self.rng.range_f64(lane.min_speed, lane.max_speed);
            let init_s = (0.5 * len).min(lane.poly.total_len * 0.5);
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
            });
            let jitter = self.rng.range_f64(0.75, 1.3);
            self.lanes[li].spawn_cooldown = self.cfg.spawn_interval_sec * jitter;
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
        self.try_spawn(dt);

        let hold_phase_blocks = self.is_hold_blocking_exit();
        let has_gate_targets = !self.external_gate_targets.is_empty();
        let gap = self.cfg.min_safe_gap_m;
        let lat_sign = self.cfg.overtake_side.lateral_sign();
        let overtake_lat = self.cfg.overtake_offset_m * lat_sign;

        // Per-lane overtaking & car-following decision
        for li in 0..self.lanes.len() {
            let lane_len = self.lanes[li].poly.total_len;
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

            for pos_in_lane in 0..order.len() {
                let idx = order[pos_in_lane];
                let v_s = self.vehicles[idx].s;
                let v_len = self.vehicles[idx].length_m;
                let v_des = self.vehicles[idx].desired_speed;
                let v_lat = self.vehicles[idx].lateral_offset;
                let gate_blocks_v = has_gate_targets
                    && check_external_gate_route(
                        &self.external_gate_targets,
                        &self.vehicles[idx].entry.model_path,
                        v_len,
                    ) == GateExternalRouteDecision::HoldBackpressure;
                let must_hold = hold_phase_blocks || gate_blocks_v;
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

                // Overtake logic: if catching a slower vehicle in main lane and overtake lane is clear
                let near_end_hold = must_hold && v_s >= (lane_len - 16.0).max(0.0);
                if self.cfg.allow_overtaking && !near_end_hold {
                    if self.vehicles[idx].is_overtaking {
                        // Keep overtaking until safely ahead of any main-lane vehicle nearby
                        let blocked_main = order.iter().any(|&other_idx| {
                            if other_idx == idx {
                                return false;
                            }
                            let o = &self.vehicles[other_idx];
                            if o.lateral_offset.abs() >= self.cfg.overtake_offset_m * 0.45 {
                                return false;
                            }
                            let dist = o.s - v_s;
                            dist > -(0.5 * v_len + 0.5 * o.length_m + gap * 1.2)
                                && dist < (0.5 * v_len + 0.5 * o.length_m + gap * 1.6)
                        });
                        if blocked_main {
                            v_target_lat = overtake_lat;
                            overtaking_now = true;
                        }
                    } else if let Some((lead_idx, lead_gap)) = main_lane_leader {
                        let lead = &self.vehicles[lead_idx];
                        if lead_gap < 14.0 && v_des > lead.desired_speed + 0.8 {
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
                let mut yielding = false;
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
            v.s += v.speed * dt;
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
                if has_gate_targets {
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
                                speed: v.speed.max(self.cfg.min_speed_mps * 0.6),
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
            active_vehicles: self.vehicles.iter().filter(|v| !v.is_despawning).count(),
            total_exited: self.total_exited,
            external_spawn_feed: self.external_spawn_feed,
            external_exit_sink: !self.external_gate_targets.is_empty(),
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
            let x = (sample.pos[0] + right_x * v.lateral_offset) as f32;
            let y = sample.pos[1] as f32;
            let z = (sample.pos[2] + right_z * v.lateral_offset) as f32;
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
