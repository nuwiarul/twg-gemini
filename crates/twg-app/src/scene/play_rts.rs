use std::collections::{HashMap, HashSet};

use bevy::{prelude::*, window::PrimaryWindow};
use twg_shared::{
    environment_anim::{is_water_anim, parse_water_anim_config},
    models::{CategoryPlayBehavior, Marker},
    rts_nav::{
        ObstacleShape, RtsFormationKind, RtsFormationSpacing,
        clamp_goal_outside_water_toward_start, compute_formation_marching_slots,
        find_obstacle_avoiding_path, nudge_point_to_free_space, point_blocked, segment_is_clear,
    },
    ws::TacticalCommand,
};
use uuid::Uuid;

use crate::{
    map::camera::{cursor_world_ground, screen_pos_to_world_ground},
    net::ws_client::{WsClientBridge, WsOutCommand},
    scene::{
        basic_mesh::{BasicMeshShape, parse_basic_mesh_config},
        gizmo::{
            GIZMO_SCREEN_RADIUS_PX, GizmoMode, TransformGizmoState,
            begin_move_gizmo_drag_at_origin, compute_gizmo_world_radius,
            compute_move_gizmo_drag_world_pos, hit_test_gizmo, marker_quat,
        },
        markers::{MarkerWorldBounds, ScenePickParams, raycast_mesh_node},
        playback::{MarkerPlaybackPose, PlaybackOverrides},
        terrain::{TerrainHeightCache, apply_terrain_elevation, is_terrain_marker},
    },
    state::{AppScreen, AppState, PlaybackState, SelectedEntity, UiPointerState},
};

#[derive(Debug, Clone)]
pub struct RtsUnitOrder {
    pub lng: f64,
    pub lat: f64,
    pub altitude: f64,
    pub rot_y: f64,
    pub waypoints_xz: Vec<[f64; 2]>,
    pub waypoint_idx: usize,
    pub final_rot_y: f64,
    pub speed_mps: f64,
    /// Pace multiplier (`0.32..=1.0`) applied ONLY on the first assembly leg (`waypoint_idx == 1`)
    /// so all units in a squad snap into their formation slots simultaneously right at the start
    /// of movement (or mid-march formation switch), then march together at 100% speed.
    pub assemble_speed_ratio: f64,
    pub agent_radius_m: f64,
    pub moving: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct RtsMovePing {
    pub world_pos: Vec3,
    pub age_sec: f32,
    pub duration_sec: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RtsSpeedMode {
    /// Automatic speed by unit category (personnel 4.5 m/s, vehicles 11.0 m/s).
    #[default]
    Auto,
    /// Slow walk / tight patrol (2.0 m/s ≈ 7 km/h).
    Walk,
    /// Tactical jog / slow convoy (5.5 m/s ≈ 20 km/h).
    Normal,
    /// Rapid response (12.0 m/s ≈ 43 km/h).
    Fast,
    /// Emergency pursuit / high-speed deployment (22.0 m/s ≈ 79 km/h).
    Emergency,
    /// Custom user slider speed (`1.0..=40.0 m/s`).
    Custom,
}

impl RtsSpeedMode {
    pub const PRESETS: &'static [Self] = &[
        Self::Auto,
        Self::Walk,
        Self::Normal,
        Self::Fast,
        Self::Emergency,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Walk => "Pelan",
            Self::Normal => "Normal",
            Self::Fast => "Cepat",
            Self::Emergency => "Darurat",
            Self::Custom => "Custom",
        }
    }

    pub fn preset_mps(self) -> Option<f64> {
        match self {
            Self::Auto => None,
            Self::Walk => Some(2.0),
            Self::Normal => Some(5.5),
            Self::Fast => Some(12.0),
            Self::Emergency => Some(22.0),
            Self::Custom => None,
        }
    }
}

#[derive(Resource)]
pub struct PlayRtsState {
    pub active_in_play: bool,
    pub selected_unit_ids: Vec<Uuid>,
    pub selected_gizmo_marker_id: Option<Uuid>,
    pub hovered_marker_id: Option<Uuid>,
    /// Active left-drag marquee rectangle in logical viewport coordinates `(start_px, curr_px)`.
    pub marquee_drag: Option<(Vec2, Vec2)>,
    pub left_press_start_px: Option<Vec2>,
    pub right_press_start_px: Option<Vec2>,
    pub right_dragged: bool,
    /// Temporary runtime positions & active paths for RTS-controlled units in Play Skenario.
    pub unit_orders: HashMap<Uuid, RtsUnitOrder>,
    /// Temporary `(lng, lat, altitude)` overrides for `GizmoMove` (`tools`) objects in Play Skenario.
    pub gizmo_pose_overrides: HashMap<Uuid, (f64, f64, f64)>,
    /// Expanding tactical click-target ripples rendered on the ground after Right-Click move orders.
    pub move_pings: Vec<RtsMovePing>,
    /// Active RTS tactical formation geometry chosen in the bottom-right mini panel.
    pub formation_kind: RtsFormationKind,
    /// Active RTS formation spacing density (`Rapat` / `Normal` / `Lebar`).
    pub formation_spacing: RtsFormationSpacing,
    /// Active RTS movement speed mode (`Auto`, preset, or `Custom`).
    pub speed_mode: RtsSpeedMode,
    /// User-adjusted speed in m/s (`1.0..=40.0`) when `speed_mode == RtsSpeedMode::Custom`.
    pub custom_speed_mps: f64,
    /// Collapse/expand toggle for the bottom-right RTS control panel.
    pub control_panel_collapsed: bool,
    /// Last group destination `(goal_xz, unit_ids)` so changing formation or spacing mid-march
    /// immediately re-forms the squad en route toward the same destination.
    pub active_group_goal: Option<([f64; 2], Vec<Uuid>)>,
    /// Last group travel heading unit vector `[fx, fz]` preserved for in-place re-formation.
    pub active_group_heading: Option<[f64; 2]>,
    /// Flag raised by the mini RTS Control Panel when Formation or Spacing changes so
    /// `play_rts_interaction_system` re-forms moving or selected units immediately.
    pub pending_reformation: bool,
    /// Tablet/Touch toggle: when true, 1-finger drag draws a green marquee box to multi-select RTS units.
    pub touch_box_select_mode: bool,
    /// Tablet/Touch toggle: when true, tapping units adds/removes them from multi-selection (like Shift+Click).
    pub touch_multi_select_mode: bool,
    /// Internal single-touch state for Tactical tap-select, tap-to-move, long-press move, marquee & gizmo drag.
    pub touch_active_id: Option<u64>,
    pub touch_start_px: Option<Vec2>,
    pub touch_last_px: Option<Vec2>,
    pub touch_start_sec: f64,
    pub touch_moved: bool,
    pub touch_long_press_fired: bool,
    pub touch_long_press_active: bool,
}

impl Default for PlayRtsState {
    fn default() -> Self {
        Self {
            active_in_play: false,
            selected_unit_ids: Vec::new(),
            selected_gizmo_marker_id: None,
            hovered_marker_id: None,
            marquee_drag: None,
            left_press_start_px: None,
            right_press_start_px: None,
            right_dragged: false,
            unit_orders: HashMap::new(),
            gizmo_pose_overrides: HashMap::new(),
            move_pings: Vec::new(),
            formation_kind: RtsFormationKind::Grid,
            formation_spacing: RtsFormationSpacing::Normal,
            speed_mode: RtsSpeedMode::Auto,
            custom_speed_mps: 8.0,
            control_panel_collapsed: crate::platform::IS_MOBILE,
            active_group_goal: None,
            active_group_heading: None,
            pending_reformation: false,
            touch_box_select_mode: false,
            touch_multi_select_mode: false,
            touch_active_id: None,
            touch_start_px: None,
            touch_last_px: None,
            touch_start_sec: 0.0,
            touch_moved: false,
            touch_long_press_fired: false,
            touch_long_press_active: false,
        }
    }
}

impl PlayRtsState {
    /// Resolves effective movement speed (m/s) for `marker` based on current `speed_mode`.
    pub fn resolve_unit_speed(&self, marker: &Marker) -> f64 {
        match self.speed_mode {
            RtsSpeedMode::Auto => rts_unit_speed_mps(marker),
            RtsSpeedMode::Custom => self.custom_speed_mps.clamp(1.0, 40.0),
            other => other
                .preset_mps()
                .unwrap_or_else(|| rts_unit_speed_mps(marker)),
        }
    }

    /// Returns a representative speed (m/s) for displaying in the mini RTS control panel.
    pub fn display_speed_mps(&self, markers: &[Marker]) -> f64 {
        match self.speed_mode {
            RtsSpeedMode::Custom => self.custom_speed_mps.clamp(1.0, 40.0),
            RtsSpeedMode::Auto => self
                .selected_unit_ids
                .first()
                .and_then(|uid| markers.iter().find(|m| m.id == *uid))
                .map(rts_unit_speed_mps)
                .unwrap_or(4.5),
            other => other.preset_mps().unwrap_or(4.5),
        }
    }

    /// Updates `speed_mps` live for all currently moving selected RTS units (or all moving units
    /// if none are explicitly selected) so speed tweaks take effect immediately mid-move.
    pub fn sync_live_unit_speeds(&mut self, markers: &[Marker]) {
        let target_ids: Vec<Uuid> = if !self.selected_unit_ids.is_empty() {
            self.selected_unit_ids.clone()
        } else {
            self.unit_orders.keys().copied().collect()
        };
        for uid in target_ids {
            if let Some(marker) = markers.iter().find(|m| m.id == uid) {
                let spd = self.resolve_unit_speed(marker);
                if let Some(order) = self.unit_orders.get_mut(&uid) {
                    order.speed_mps = spd;
                }
            }
        }
    }

    /// Returns true if any selected unit (or any unit when none selected) is currently moving via RTS.
    pub fn has_active_moving_units(&self) -> bool {
        if !self.selected_unit_ids.is_empty() {
            self.selected_unit_ids
                .iter()
                .any(|uid| self.unit_orders.get(uid).is_some_and(|o| o.moving))
        } else {
            self.unit_orders.values().any(|o| o.moving)
        }
    }

    /// Halts currently moving selected RTS units (or all moving RTS units if none selected) right in place,
    /// broadcasting stop poses in Tactical Live mode so peers & Layar Besar halt identically.
    pub fn stop_moving_units(&mut self, state: &AppState, ws: &WsClientBridge) {
        let target_ids: Vec<Uuid> = if !self.selected_unit_ids.is_empty() {
            self.selected_unit_ids.clone()
        } else {
            self.unit_orders.keys().copied().collect()
        };
        let mut ws_units: Vec<serde_json::Value> = Vec::new();
        for uid in target_ids {
            if let Some(order) = self.unit_orders.get_mut(&uid)
                && order.moving
            {
                let loc = state
                    .geo_anchor
                    .lng_lat_alt_to_local(order.lng, order.lat, order.altitude);
                let cur_xz = [loc[0] as f64, loc[2] as f64];
                order.waypoints_xz = vec![cur_xz];
                order.waypoint_idx = 0;
                order.final_rot_y = order.rot_y;
                order.moving = false;
                if state.is_tactical_live() && !state.offline_preview {
                    ws_units.push(serde_json::json!({
                        "id": uid,
                        "waypoints_xz": [cur_xz],
                        "final_rot_y": order.rot_y,
                        "speed_mps": order.speed_mps,
                        "agent_radius_m": order.agent_radius_m,
                    }));
                }
            }
        }
        self.active_group_goal = None;
        if !ws_units.is_empty()
            && state.is_tactical_live()
            && !state.offline_preview
            && let Some(sk) = &state.active_skenario
        {
            ws.send(WsOutCommand::SendCommand(TacticalCommand {
                operasi_id: sk.operasi_id,
                skenario_id: sk.id,
                marker_id: None,
                command: "rts_move".to_string(),
                payload: serde_json::json!({ "units": ws_units }),
                save_history: false,
            }));
        }
    }

    pub fn has_runtime_changes(&self) -> bool {
        !self.unit_orders.is_empty() || !self.gizmo_pose_overrides.is_empty()
    }

    pub fn clear_selection(&mut self) {
        self.selected_unit_ids.clear();
        self.selected_gizmo_marker_id = None;
    }

    pub fn reset_positions(&mut self) {
        self.unit_orders.clear();
        self.gizmo_pose_overrides.clear();
        self.move_pings.clear();
        self.active_group_goal = None;
        self.active_group_heading = None;
        self.pending_reformation = false;
    }

    pub fn reset_all(&mut self) {
        *self = Self::default();
    }

    /// Returns the effective `(lng, lat, altitude, rot_y)` of `marker` in Play Skenario,
    /// factoring in live `GizmoMove` overrides, RTS movement orders, and scripted playback poses.
    pub fn marker_runtime_pose(
        &self,
        marker: &Marker,
        overrides: &PlaybackOverrides,
    ) -> (f64, f64, f64, f64) {
        if let Some(&(lng, lat, alt)) = self.gizmo_pose_overrides.get(&marker.id) {
            return (lng, lat, alt, marker.rot_y);
        }
        if let Some(order) = self.unit_orders.get(&marker.id) {
            return (order.lng, order.lat, order.altitude, order.rot_y);
        }
        if let Some(ov) = overrides.markers.get(&marker.id) {
            return (ov.lng, ov.lat, ov.altitude, ov.rot_y);
        }
        (marker.lng, marker.lat, marker.altitude, marker.rot_y)
    }

    pub fn marker_runtime_world_origin(
        &self,
        state: &AppState,
        overrides: &PlaybackOverrides,
        marker: &Marker,
    ) -> Vec3 {
        let (lng, lat, alt, _) = self.marker_runtime_pose(marker, overrides);
        Vec3::from_array(state.geo_anchor.lng_lat_alt_to_local(lng, lat, alt))
    }

    /// Applies an incoming realtime `rts_move` WS payload from another Tactical participant so
    /// peers & Layar Besar walk the exact same formation paths & play Walk -> Idle seamlessly.
    pub fn apply_remote_rts_move(
        &mut self,
        state: &AppState,
        overrides: &PlaybackOverrides,
        payload: &serde_json::Value,
    ) {
        if let Some(units) = payload.get("units").and_then(|v| v.as_array()) {
            for u in units {
                let Some(uid) = u
                    .get("id")
                    .and_then(|v| v.as_str())
                    .and_then(|s| Uuid::parse_str(s).ok())
                else {
                    continue;
                };
                let Some(marker) = state.markers.iter().find(|m| m.id == uid) else {
                    continue;
                };
                let waypoints_xz: Vec<[f64; 2]> = u
                    .get("waypoints_xz")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|p| {
                                let pair = p.as_array()?;
                                Some([pair.first()?.as_f64()?, pair.get(1)?.as_f64()?])
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if waypoints_xz.is_empty() {
                    continue;
                }
                let (cur_lng, cur_lat, alt, cur_rot_y) = self.marker_runtime_pose(marker, overrides);
                let final_rot_y = u
                    .get("final_rot_y")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(cur_rot_y);
                let speed_mps = u.get("speed_mps").and_then(|v| v.as_f64()).unwrap_or(4.5);
                let assemble_speed_ratio = u
                    .get("assemble_speed_ratio")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(1.0)
                    .clamp(0.32, 1.0);
                let agent_radius_m = u
                    .get("agent_radius_m")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(1.0);
                let wp_idx = if waypoints_xz.len() > 1 { 1 } else { 0 };
                let last_wp = *waypoints_xz.last().unwrap();
                let start_loc = state.geo_anchor.lng_lat_alt_to_local(cur_lng, cur_lat, alt);
                let dist = (last_wp[0] - start_loc[0] as f64).hypot(last_wp[1] - start_loc[2] as f64);

                self.unit_orders.insert(
                    uid,
                    RtsUnitOrder {
                        lng: cur_lng,
                        lat: cur_lat,
                        altitude: alt,
                        rot_y: cur_rot_y,
                        waypoints_xz,
                        waypoint_idx: wp_idx,
                        final_rot_y,
                        speed_mps,
                        assemble_speed_ratio,
                        agent_radius_m,
                        moving: dist > 0.25,
                    },
                );
            }
        }
        if let Some(ping) = payload.get("ping_xz").and_then(|v| v.as_array())
            && let (Some(x), Some(z)) = (
                ping.first().and_then(|v| v.as_f64()),
                ping.get(1).and_then(|v| v.as_f64()),
            )
        {
            self.move_pings.push(RtsMovePing {
                world_pos: Vec3::new(x as f32, 0.14, z as f32),
                age_sec: 0.0,
                duration_sec: 0.95,
            });
        }
    }

    /// Applies an incoming realtime `gizmo_move` WS payload for a `tools` / `GizmoMove` object.
    pub fn apply_remote_gizmo_move(&mut self, marker_id: Uuid, payload: &serde_json::Value) {
        if let (Some(lng), Some(lat), Some(alt)) = (
            payload.get("lng").and_then(|v| v.as_f64()),
            payload.get("lat").and_then(|v| v.as_f64()),
            payload.get("altitude").and_then(|v| v.as_f64()),
        ) {
            self.gizmo_pose_overrides.insert(marker_id, (lng, lat, alt));
        }
    }
}

fn round_clean(val: f64, decimals: i32) -> f64 {
    let factor = 10_f64.powi(decimals);
    let r = (val * factor).round() / factor;
    if r.abs() < 1e-9 { 0.0 } else { r }
}

fn marker_agent_radius(marker: &Marker, marker_bounds: &MarkerWorldBounds) -> f64 {
    if let Some(b) = marker_bounds.bounds.get(&marker.id) {
        let hx = (b.world_max.x - b.world_min.x) * 0.5;
        let hz = (b.world_max.z - b.world_min.z) * 0.5;
        ((hx.hypot(hz) * 0.80) as f64).clamp(0.55, 4.2)
    } else {
        (marker.scale_x.max(marker.scale_z) * 1.4).clamp(0.65, 3.2)
    }
}

fn rts_unit_speed_mps(marker: &Marker) -> f64 {
    match marker.category.trim().to_ascii_lowercase().as_str() {
        "kendaraans" | "kendaraan" | "kendaraan_umums" | "kendaraan_umum" => 11.0,
        _ => 4.5,
    }
}

/// Builds polygon obstacles for every visible Water (Ocean/River/Flood) animation that blocks
/// `marker_id` (i.e. `effective_block_unlisted_routes() == true`, `marker_id` is NOT registered in
/// `water_objects`, and `unit_alt` is not flying above the water surface).
pub(crate) fn build_water_obstacles_for_unit(
    state: &AppState,
    marker_id: Uuid,
    unit_alt: f64,
) -> Vec<ObstacleShape> {
    let mut water_obs = Vec::new();
    for anim in &state.anims {
        if !is_water_anim(anim)
            || state.hidden_entity_ids.contains(&anim.id)
            || anim.geom.len() < 3
        {
            continue;
        }
        let cfg = parse_water_anim_config(anim);
        if !cfg.effective_block_unlisted_routes() || cfg.find_object(marker_id).is_some() {
            continue;
        }
        let air_threshold =
            cfg.base_altitude_m + cfg.start_level_m.max(cfg.target_level_m).max(0.0) + 2.5;
        if unit_alt > air_threshold {
            continue;
        }
        let verts: Vec<[f64; 2]> = anim
            .geom
            .iter()
            .map(|p| {
                let loc = state.geo_anchor.lng_lat_alt_to_local(p[0], p[1], 0.0);
                [loc[0] as f64, loc[2] as f64]
            })
            .collect();
        water_obs.push(ObstacleShape::Polygon { verts });
    }
    water_obs
}

/// Plans an RTS movement path for `marker_id` from `start_xz` to `raw_target_xz`:
/// - Units NOT registered in blocking Ocean/River polygons stop right at the shoreline when clicked
///   inside water, or automatically detour around the water polygon when clicked on dry land across it.
/// - Registered water objects & airborne units pass freely over water.
#[cfg(test)]
pub(crate) fn plan_rts_unit_path_with_water(
    state: &AppState,
    marker_id: Uuid,
    unit_alt: f64,
    start_xz: [f64; 2],
    raw_target_xz: [f64; 2],
    agent_radius_m: f64,
    base_obstacles: &[ObstacleShape],
    claimed_shore_slots: &mut Vec<[f64; 2]>,
) -> Vec<[f64; 2]> {
    let water_obs = build_water_obstacles_for_unit(state, marker_id, unit_alt);
    if water_obs.is_empty() {
        return find_obstacle_avoiding_path(start_xz, raw_target_xz, agent_radius_m, base_obstacles);
    }

    let clearance = (agent_radius_m + 0.35).clamp(0.6, 8.0);
    let mut unit_obs = Vec::with_capacity(base_obstacles.len() + water_obs.len());
    unit_obs.extend_from_slice(base_obstacles);
    unit_obs.extend_from_slice(&water_obs);

    let target_xz = if let Some(shore_pt) = clamp_goal_outside_water_toward_start(
        start_xz,
        raw_target_xz,
        clearance,
        &water_obs,
    ) {
        let spaced = nudge_point_to_free_space(
            shore_pt,
            clearance,
            &unit_obs,
            claimed_shore_slots,
            (agent_radius_m * 2.2).clamp(1.8, 8.0),
        );
        // Ensure spacing nudge never slips back into water
        let safe = if point_blocked(spaced, clearance * 0.8, &water_obs) {
            shore_pt
        } else {
            spaced
        };
        claimed_shore_slots.push(safe);
        safe
    } else {
        raw_target_xz
    };

    find_obstacle_avoiding_path(start_xz, target_xz, agent_radius_m, &unit_obs)
}

fn polyline_length(pts: &[[f64; 2]]) -> f64 {
    pts.windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum()
}

/// Samples a point and unit forward heading `[fx, fz]` at arc-length `dist_m` along `pts`.
fn sample_polyline_with_heading(pts: &[[f64; 2]], dist_m: f64) -> ([f64; 2], [f64; 2]) {
    if pts.is_empty() {
        return ([0.0, 0.0], [0.0, 1.0]);
    }
    if pts.len() == 1 {
        return (pts[0], [0.0, 1.0]);
    }
    let mut accum = 0.0_f64;
    let mut last_dir = [0.0, 1.0];
    for w in pts.windows(2) {
        let dx = w[1][0] - w[0][0];
        let dz = w[1][1] - w[0][1];
        let seg = dx.hypot(dz);
        if seg > 1e-6 {
            last_dir = [dx / seg, dz / seg];
            if accum + seg >= dist_m {
                let t = ((dist_m - accum) / seg).clamp(0.0, 1.0);
                return ([w[0][0] + dx * t, w[0][1] + dz * t], last_dir);
            }
            accum += seg;
        }
    }
    (*pts.last().unwrap(), last_dir)
}

/// Builds a formation-preserving marching waypoint path for one unit in a squad.
///
/// Inserts an early assembly waypoint (`wp_1`) along `centroid_path` plus marching checkpoints
/// every ~12m rotated to the local segment heading, keeping only obstacle/water-clear points
/// and running A* detour on any obstructed leg.
pub(crate) fn build_marching_formation_path(
    start_xz: [f64; 2],
    final_target_xz: [f64; 2],
    local_lat_lon: [f64; 2],
    centroid_path: &[[f64; 2]],
    agent_radius_m: f64,
    unit_obs: &[ObstacleShape],
) -> Vec<[f64; 2]> {
    let total_len = polyline_length(centroid_path);
    if centroid_path.len() < 2 || total_len < 5.0 {
        return find_obstacle_avoiding_path(start_xz, final_target_xz, agent_radius_m, unit_obs);
    }

    let clearance = (agent_radius_m + 0.35).clamp(0.6, 8.0);
    let [lat, lon] = local_lat_lon;

    // Early assembly checkpoint so the entire squad snaps into formation right at departure,
    // followed by regular marching checkpoints so the formation holds all the way to the goal.
    let d_assemble = (total_len * 0.14).clamp(2.5, 7.5).min(total_len * 0.45);
    let mut sample_dists: Vec<f64> = vec![d_assemble];
    let mut d = d_assemble + 12.0;
    while d < total_len - 4.5 {
        sample_dists.push(d);
        d += 12.0;
    }

    let mut checkpoints: Vec<[f64; 2]> = Vec::with_capacity(sample_dists.len() + 1);
    for sd in sample_dists {
        let (base_p, [fx, fz]) = sample_polyline_with_heading(centroid_path, sd);
        let (rx, rz) = (-fz, fx);
        let cand = [base_p[0] + rx * lat + fx * lon, base_p[1] + rz * lat + fz * lon];
        if !point_blocked(cand, clearance, unit_obs) {
            checkpoints.push(cand);
        }
    }
    checkpoints.push(final_target_xz);

    let mut path: Vec<[f64; 2]> = Vec::with_capacity(checkpoints.len() + 2);
    path.push(start_xz);
    let mut prev = start_xz;
    for wp in checkpoints {
        if (wp[0] - prev[0]).hypot(wp[1] - prev[1]) < 0.35 {
            continue;
        }
        if segment_is_clear(prev, wp, clearance, unit_obs) {
            path.push(wp);
        } else {
            let leg = find_obstacle_avoiding_path(prev, wp, agent_radius_m, unit_obs);
            for pt in leg.into_iter().skip(1) {
                if let Some(&last) = path.last()
                    && (pt[0] - last[0]).hypot(pt[1] - last[1]) < 0.25
                {
                    continue;
                }
                path.push(pt);
            }
        }
        prev = *path.last().unwrap_or(&prev);
    }

    if path.len() == 1 {
        path.push(final_target_xz);
    }
    path
}

/// Plans & issues an RTS tactical formation move order for `unit_ids` toward `goal_xz`,
/// assembling into `play_rts.formation_kind` & `play_rts.formation_spacing` from the start
/// of movement (and supporting live mid-march or in-place re-formation).
#[allow(clippy::too_many_arguments)]
fn issue_rts_formation_move(
    state: &AppState,
    playback: &PlaybackState,
    overrides: &PlaybackOverrides,
    marker_bounds: &MarkerWorldBounds,
    terrain_cache: &TerrainHeightCache,
    ws: &WsClientBridge,
    play_rts: &mut PlayRtsState,
    unit_ids: &[Uuid],
    goal_xz: [f64; 2],
    emit_ping: bool,
) {
    let selected_set: HashSet<Uuid> = unit_ids.iter().copied().collect();
    let obstacles = build_play_obstacles(state, overrides, marker_bounds, play_rts, &selected_set);

    let mut unit_inputs: Vec<(Uuid, [f64; 2], f64)> = Vec::new();
    let mut unit_meta: HashMap<Uuid, (f64, f64, f64, f64)> = HashMap::new(); // (alt, rot_y, speed, radius)

    for &uid in unit_ids {
        let Some(marker) = state.markers.iter().find(|m| m.id == uid) else {
            continue;
        };
        if !overrides.is_marker_visible(marker, true)
            || state.marker_play_behavior(marker) != CategoryPlayBehavior::RtsUnit
        {
            continue;
        }
        let (lng, lat, alt, rot_y) = play_rts.marker_runtime_pose(marker, overrides);
        let loc = state.geo_anchor.lng_lat_alt_to_local(lng, lat, alt);
        let r = marker_agent_radius(marker, marker_bounds);
        let spd = play_rts.resolve_unit_speed(marker);
        unit_inputs.push((uid, [loc[0] as f64, loc[2] as f64], r));
        unit_meta.insert(uid, (alt, rot_y, spd, r));
    }

    if unit_inputs.is_empty() {
        return;
    }

    // Group centroid & heading (falls back to active_group_heading or average unit facing when re-forming in place)
    let inv_n = 1.0 / unit_inputs.len() as f64;
    let start_centroid = [
        unit_inputs.iter().map(|u| u.1[0]).sum::<f64>() * inv_n,
        unit_inputs.iter().map(|u| u.1[1]).sum::<f64>() * inv_n,
    ];
    let avg_rot_heading = {
        let mut sx = 0.0_f64;
        let mut sz = 0.0_f64;
        for &(uid, _, _) in &unit_inputs {
            if let Some(&(_, rot_y, _, _)) = unit_meta.get(&uid) {
                let rad = rot_y.to_radians();
                sx += rad.sin();
                sz += rad.cos();
            }
        }
        let len = sx.hypot(sz);
        if len > 1e-4 {
            Some([sx / len, sz / len])
        } else {
            None
        }
    };
    let fallback_heading = play_rts.active_group_heading.or(avg_rot_heading);

    let gdx = goal_xz[0] - start_centroid[0];
    let gdz = goal_xz[1] - start_centroid[1];
    let glen = gdx.hypot(gdz);
    if glen > 0.25 {
        play_rts.active_group_heading = Some([gdx / glen, gdz / glen]);
    } else if play_rts.active_group_heading.is_none() {
        play_rts.active_group_heading = avg_rot_heading;
    }

    let start_map: HashMap<Uuid, [f64; 2]> =
        unit_inputs.iter().map(|&(id, p, _)| (id, p)).collect();
    let slots = compute_formation_marching_slots(
        &unit_inputs,
        goal_xz,
        fallback_heading,
        &obstacles,
        play_rts.formation_kind,
        play_rts.formation_spacing,
    );

    // Compute group centroid obstacle-avoiding spine for multi-unit marching
    let max_group_r = unit_inputs
        .iter()
        .map(|u| u.2)
        .fold(0.8_f64, f64::max);
    let centroid_path = if unit_inputs.len() >= 2 && glen >= 5.0 {
        find_obstacle_avoiding_path(start_centroid, goal_xz, max_group_r, &obstacles)
    } else {
        vec![start_centroid, goal_xz]
    };

    // Pass 1: Plan per-unit paths (with water shoreline clamp + landslide mound + marching formation)
    struct PlannedUnit {
        uid: Uuid,
        start_xz: [f64; 2],
        alt: f64,
        cur_rot_y: f64,
        speed_mps: f64,
        agent_radius_m: f64,
        waypoints_xz: Vec<[f64; 2]>,
        eff_facing_deg: f64,
    }

    let mut planned: Vec<PlannedUnit> = Vec::with_capacity(slots.len());
    let mut claimed_shore_slots: Vec<[f64; 2]> = Vec::new();
    let multi_unit_march = unit_inputs.len() >= 2 && polyline_length(&centroid_path) >= 5.0;

    for (uid, raw_target_xz, facing_deg, local_lat_lon) in slots {
        let Some(&start_xz) = start_map.get(&uid) else {
            continue;
        };
        let Some(&(alt, cur_rot_y, speed_mps, agent_radius_m)) = unit_meta.get(&uid) else {
            continue;
        };
        let mut unit_obs = obstacles.clone();
        let ls_obs = crate::scene::landslide_fx::build_landslide_mound_obstacles_for_unit(
            state,
            playback,
            terrain_cache,
            uid,
            alt,
        );
        unit_obs.extend(ls_obs);
        let water_obs = build_water_obstacles_for_unit(state, uid, alt);
        let clearance = (agent_radius_m + 0.35).clamp(0.6, 8.0);
        let mut water_clamped = false;
        let final_target_xz = if !water_obs.is_empty() {
            unit_obs.extend(water_obs.iter().cloned());
            if let Some(shore_pt) = clamp_goal_outside_water_toward_start(
                start_xz,
                raw_target_xz,
                clearance,
                &water_obs,
            ) {
                water_clamped = true;
                let spaced = nudge_point_to_free_space(
                    shore_pt,
                    clearance,
                    &unit_obs,
                    &claimed_shore_slots,
                    (agent_radius_m * 2.2).clamp(1.8, 8.0),
                );
                let safe = if point_blocked(spaced, clearance * 0.8, &water_obs) {
                    shore_pt
                } else {
                    spaced
                };
                claimed_shore_slots.push(safe);
                safe
            } else {
                raw_target_xz
            }
        } else {
            raw_target_xz
        };

        let waypoints_xz = if multi_unit_march && !water_clamped {
            build_marching_formation_path(
                start_xz,
                final_target_xz,
                local_lat_lon,
                &centroid_path,
                agent_radius_m,
                &unit_obs,
            )
        } else {
            find_obstacle_avoiding_path(start_xz, final_target_xz, agent_radius_m, &unit_obs)
        };

        let final_goal_xz = waypoints_xz.last().copied().unwrap_or(start_xz);
        let eff_facing_deg = if glen > 0.25 && waypoints_xz.len() >= 2 {
            let prev = waypoints_xz[waypoints_xz.len() - 2];
            let fdx = final_goal_xz[0] - prev[0];
            let fdz = final_goal_xz[1] - prev[1];
            if fdx.hypot(fdz) > 0.1 {
                fdx.atan2(fdz).to_degrees().rem_euclid(360.0)
            } else {
                facing_deg
            }
        } else {
            facing_deg
        };

        planned.push(PlannedUnit {
            uid,
            start_xz,
            alt,
            cur_rot_y,
            speed_mps,
            agent_radius_m,
            waypoints_xz,
            eff_facing_deg,
        });
    }

    // Pass 2: Synchronize the first assembly leg (`wp_0 -> wp_1`) across the squad so units
    // taking shorter formation adjustments pace smoothly and arrive in formation together!
    let mut max_assemble_dist = 0.0_f64;
    if planned.len() >= 2 {
        for p in &planned {
            if p.waypoints_xz.len() >= 3 {
                let d0 = (p.waypoints_xz[1][0] - p.waypoints_xz[0][0])
                    .hypot(p.waypoints_xz[1][1] - p.waypoints_xz[0][1]);
                max_assemble_dist = max_assemble_dist.max(d0);
            }
        }
    }

    let mut ws_units_payload: Vec<serde_json::Value> = Vec::new();
    let mut ordered_ids: Vec<Uuid> = Vec::with_capacity(planned.len());
    for p in planned {
        let assemble_speed_ratio = if max_assemble_dist > 0.5 && p.waypoints_xz.len() >= 3 {
            let d0 = (p.waypoints_xz[1][0] - p.waypoints_xz[0][0])
                .hypot(p.waypoints_xz[1][1] - p.waypoints_xz[0][1]);
            (d0 / max_assemble_dist).clamp(0.32, 1.0)
        } else {
            1.0
        };

        if state.is_tactical_live() && !state.offline_preview {
            ws_units_payload.push(serde_json::json!({
                "id": p.uid,
                "waypoints_xz": &p.waypoints_xz,
                "final_rot_y": p.eff_facing_deg,
                "speed_mps": p.speed_mps,
                "assemble_speed_ratio": assemble_speed_ratio,
                "agent_radius_m": p.agent_radius_m,
            }));
        }

        let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([
            p.start_xz[0] as f32,
            p.alt as f32,
            p.start_xz[1] as f32,
        ]);
        let wp_idx = if p.waypoints_xz.len() > 1 { 1 } else { 0 };
        let final_goal_xz = p.waypoints_xz.last().copied().unwrap_or(p.start_xz);
        let dist_to_goal =
            (final_goal_xz[0] - p.start_xz[0]).hypot(final_goal_xz[1] - p.start_xz[1]);

        ordered_ids.push(p.uid);
        play_rts.unit_orders.insert(
            p.uid,
            RtsUnitOrder {
                lng,
                lat,
                altitude: p.alt,
                rot_y: p.cur_rot_y,
                waypoints_xz: p.waypoints_xz,
                waypoint_idx: wp_idx,
                final_rot_y: p.eff_facing_deg,
                speed_mps: p.speed_mps,
                assemble_speed_ratio,
                agent_radius_m: p.agent_radius_m,
                moving: dist_to_goal > 0.25,
            },
        );
    }

    if !ordered_ids.is_empty() {
        play_rts.active_group_goal = Some((goal_xz, ordered_ids));
    }

    if emit_ping {
        play_rts.move_pings.push(RtsMovePing {
            world_pos: Vec3::new(goal_xz[0] as f32, 0.14, goal_xz[1] as f32),
            age_sec: 0.0,
            duration_sec: 0.95,
        });
    }

    if state.is_tactical_live()
        && !state.offline_preview
        && !ws_units_payload.is_empty()
        && let Some(sk) = &state.active_skenario
    {
        let mut payload = serde_json::json!({
            "units": ws_units_payload,
        });
        if emit_ping {
            payload["ping_xz"] = serde_json::json!([goal_xz[0], goal_xz[1]]);
        }
        ws.send(WsOutCommand::SendCommand(TacticalCommand {
            operasi_id: sk.operasi_id,
            skenario_id: sk.id,
            marker_id: None,
            command: "rts_move".to_string(),
            payload,
            save_history: false,
        }));
    }
}

fn build_play_obstacles(
    state: &AppState,
    overrides: &PlaybackOverrides,
    marker_bounds: &MarkerWorldBounds,
    play_rts: &PlayRtsState,
    ignore_marker_ids: &HashSet<Uuid>,
) -> Vec<ObstacleShape> {
    let mut obstacles = Vec::new();

    // 1. Extruded 3D Buildings -> exact ground footprint polygons
    for b in &state.buildings {
        if state.hidden_entity_ids.contains(&b.id) || b.geom.len() < 3 {
            continue;
        }
        let verts: Vec<[f64; 2]> = b
            .geom
            .iter()
            .map(|p| {
                let loc = state.geo_anchor.lng_lat_alt_to_local(p[0], p[1], 0.0);
                [loc[0] as f64, loc[2] as f64]
            })
            .collect();
        obstacles.push(ObstacleShape::Polygon { verts });
    }

    // 2. Visible markers not currently excluded:
    //    - StaticObstacle (`bangunans`, `Basic Mesh`, custom static categories)
    //    - GizmoMove (`tools`)
    //    - Stationary other `RtsUnit`s
    for m in &state.markers {
        if ignore_marker_ids.contains(&m.id)
            || !overrides.is_marker_visible(m, true)
            || is_terrain_marker(m)
        {
            continue;
        }
        let behavior = state.marker_play_behavior(m);

        // Basic Mesh Polygon -> exact world-space polygon obstacle (transformed by marker pose)!
        if let Some(cfg) = parse_basic_mesh_config(m)
            && cfg.shape == BasicMeshShape::Polygon
            && cfg.polygon_points.len() >= 3
        {
            let origin = play_rts.marker_runtime_world_origin(state, overrides, m);
            let rot = marker_quat(m);
            let scale = Vec3::new(m.scale_x as f32, m.scale_y as f32, m.scale_z as f32);
            let verts: Vec<[f64; 2]> = cfg
                .polygon_points
                .iter()
                .map(|p| {
                    let wp = origin + rot * (Vec3::new(p[0], 0.0, p[1]) * scale);
                    [wp.x as f64, wp.z as f64]
                })
                .collect();
            obstacles.push(ObstacleShape::Polygon { verts });
            continue;
        }

        if let Some(b) = marker_bounds.bounds.get(&m.id) {
            let hx = ((b.world_max.x - b.world_min.x) * 0.5) as f64;
            let hz = ((b.world_max.z - b.world_min.z) * 0.5) as f64;
            let max_h = hx.max(hz);
            let min_h = hx.min(hz);
            // Elongated static structures (walls, barricades, buildings) use tight rectangular polygon
            if behavior == CategoryPlayBehavior::StaticObstacle
                && max_h > 0.8
                && max_h > min_h * 1.35
            {
                let min_x = b.world_min.x as f64;
                let max_x = b.world_max.x as f64;
                let min_z = b.world_min.z as f64;
                let max_z = b.world_max.z as f64;
                obstacles.push(ObstacleShape::Polygon {
                    verts: vec![
                        [min_x, min_z],
                        [max_x, min_z],
                        [max_x, max_z],
                        [min_x, max_z],
                    ],
                });
            } else {
                let cap = if behavior == CategoryPlayBehavior::StaticObstacle {
                    24.0
                } else {
                    4.5
                };
                let r = (hx.hypot(hz) * 0.84).clamp(0.55, cap);
                obstacles.push(ObstacleShape::Circle {
                    x: b.footprint_center.x as f64,
                    z: b.footprint_center.z as f64,
                    radius: r,
                });
            }
        } else {
            let world = play_rts.marker_runtime_world_origin(state, overrides, m);
            let r = marker_agent_radius(m, marker_bounds);
            obstacles.push(ObstacleShape::Circle {
                x: world.x as f64,
                z: world.z as f64,
                radius: r,
            });
        }
    }

    obstacles
}

/// Picks ONLY visible 3D markers whose resolved `CategoryPlayBehavior` is `RtsUnit` or `GizmoMove`.
/// `Building`, `Line`, `TextMarker`, `Basic Mesh`, `Anim`, and `StaticObstacle` (`bangunans`)
/// are strictly non-selectable in Play Skenario.
#[allow(clippy::too_many_arguments)]
fn pick_play_selectable_marker(
    state: &AppState,
    overrides: &PlaybackOverrides,
    marker_bounds: &MarkerWorldBounds,
    play_rts: &PlayRtsState,
    cursor_px: Vec2,
    ground_hit: Option<Vec3>,
    camera: &Camera,
    cam_gtf: &GlobalTransform,
    pick: &ScenePickParams,
) -> Option<(Uuid, CategoryPlayBehavior)> {
    // Priority 1: Exact 3D mesh / AABB raycast across selectable visible markers
    if let Ok(world_ray) = camera.viewport_to_world(cam_gtf, cursor_px) {
        let mut best_hit: Option<(Uuid, CategoryPlayBehavior, f32)> = None;
        let mut stack: Vec<Entity> = Vec::with_capacity(16);

        for (root_entity, marker_comp, vis) in &pick.marker_roots {
            if *vis == Visibility::Hidden {
                continue;
            }
            let Some(marker) = state.markers.iter().find(|m| m.id == marker_comp.id) else {
                continue;
            };
            if !overrides.is_marker_visible(marker, true)
                || state.hidden_entity_ids.contains(&marker.id)
                || !state.can_edit_marker(marker)
            {
                continue;
            }
            let behavior = state.marker_play_behavior(marker);
            if behavior == CategoryPlayBehavior::StaticObstacle {
                continue;
            }

            stack.clear();
            stack.push(root_entity);
            while let Some(e) = stack.pop() {
                if marker_comp.is_branch_hidden(e) {
                    continue;
                }
                if let Ok((gtf, aabb_opt, mesh3d_opt)) = pick.mesh_nodes.get(e)
                    && (aabb_opt.is_some() || mesh3d_opt.is_some())
                    && let Some(t) = raycast_mesh_node(
                        world_ray,
                        gtf,
                        aabb_opt,
                        mesh3d_opt,
                        &pick.meshes,
                        true,
                    )
                    && best_hit.is_none_or(|cur| t < cur.2)
                {
                    best_hit = Some((marker.id, behavior, t));
                }
                if let Ok(children) = pick.children.get(e) {
                    for child in children.iter() {
                        stack.push(child);
                    }
                }
            }
        }

        if let Some((id, beh, _)) = best_hit {
            return Some((id, beh));
        }
    }

    // Priority 2: Ground footprint / screen-pivot fallback for small or distant selectable markers
    let mut best_fallback: Option<(Uuid, CategoryPlayBehavior, f32)> = None;
    for m in &state.markers {
        if !overrides.is_marker_visible(m, true)
            || state.hidden_entity_ids.contains(&m.id)
            || !state.can_edit_marker(m)
        {
            continue;
        }
        let behavior = state.marker_play_behavior(m);
        if behavior == CategoryPlayBehavior::StaticObstacle {
            continue;
        }
        let (center_3d, ring_r) = if let Some(b) = marker_bounds.bounds.get(&m.id) {
            (b.footprint_center, b.footprint_radius)
        } else {
            let p = play_rts.marker_runtime_world_origin(state, overrides, m);
            (p, (m.scale_x.max(m.scale_z) as f32 * 2.2).max(0.75))
        };

        let hit_ground_ring = ground_hit.is_some_and(|hit| {
            Vec2::new(center_3d.x - hit.x, center_3d.z - hit.z).length() <= ring_r
        });
        let hit_pivot_px = camera
            .world_to_viewport(cam_gtf, center_3d)
            .ok()
            .filter(|scr| cursor_px.distance(*scr) <= 16.0);

        if hit_ground_ring || hit_pivot_px.is_some() {
            let score = hit_pivot_px
                .map(|scr| cursor_px.distance(scr))
                .unwrap_or(8.0);
            if best_fallback.is_none_or(|cur| score < cur.2) {
                best_fallback = Some((m.id, behavior, score));
            }
        }
    }

    best_fallback.map(|(id, beh, _)| (id, beh))
}

/// Interactive RTS unit selection (single click & marquee box drag), Right-Click formation move
/// orders with A* obstacle avoidance, and 3D Move Gizmo manipulation for `GizmoMove` (`tools`)
/// during `Play Skenario`.
#[allow(clippy::too_many_arguments)]
pub fn play_rts_interaction_system(
    time: Res<Time>,
    (keys, mouse_buttons, touches): (
        Res<ButtonInput<KeyCode>>,
        Res<ButtonInput<MouseButton>>,
        Res<Touches>,
    ),
    window: Single<&Window, With<PrimaryWindow>>,
    ui_state: Res<UiPointerState>,
    mut state: ResMut<AppState>,
    playback: Res<PlaybackState>,
    (overrides, marker_bounds, terrain_cache, ws): (
        Res<PlaybackOverrides>,
        Res<MarkerWorldBounds>,
        Res<TerrainHeightCache>,
        Res<WsClientBridge>,
    ),
    mut gizmo_state: ResMut<TransformGizmoState>,
    mut play_rts: ResMut<PlayRtsState>,
    cam_q: Query<(&Camera, &GlobalTransform), With<crate::map::camera::TacticalCamera>>,
    pick: ScenePickParams,
    mut last_gizmo_sync_sec: Local<f64>,
) {
    // Layar Besar is strictly read-only — never process local selection/drag/click input there,
    // and keep remote unit_orders / gizmo_pose_overrides intact!
    if state.is_big_screen() {
        return;
    }

    let in_play = state.screen == AppScreen::PlotSkenario && playback.play_test_mode;
    if !in_play {
        if play_rts.active_in_play {
            play_rts.reset_all();
            gizmo_state.cancel();
        }
        return;
    }

    // One-time clean transition into Play Skenario
    if !play_rts.active_in_play {
        play_rts.reset_all();
        play_rts.active_in_play = true;
        gizmo_state.cancel();
    }

    // Prune stale, hidden, or unauthorized selections
    play_rts.selected_unit_ids.retain(|uid| {
        state.markers.iter().any(|m| {
            m.id == *uid
                && overrides.is_marker_visible(m, true)
                && !state.hidden_entity_ids.contains(&m.id)
                && state.can_edit_marker(m)
                && state.marker_play_behavior(m) == CategoryPlayBehavior::RtsUnit
        })
    });
    if let Some(gid) = play_rts.selected_gizmo_marker_id {
        let valid = state.markers.iter().any(|m| {
            m.id == gid
                && overrides.is_marker_visible(m, true)
                && !state.hidden_entity_ids.contains(&m.id)
                && state.can_edit_marker(m)
                && state.marker_play_behavior(m) == CategoryPlayBehavior::GizmoMove
        });
        if !valid {
            play_rts.selected_gizmo_marker_id = None;
            gizmo_state.cancel();
        }
    }

    // Apply live formation / spacing changes requested from the bottom-right RTS Control Panel:
    // - If units are currently marching toward a goal, immediately re-route them en route in the
    //   new formation/spacing toward that same destination!
    // - If >= 2 units are stationary, immediately rearrange them in place around their centroid!
    if play_rts.pending_reformation {
        play_rts.pending_reformation = false;
        let target_ids: Vec<Uuid> = if !play_rts.selected_unit_ids.is_empty() {
            play_rts.selected_unit_ids.clone()
        } else if let Some((_, ref group_ids)) = play_rts.active_group_goal {
            group_ids.clone()
        } else {
            play_rts.unit_orders.keys().copied().collect()
        };

        let any_moving = target_ids
            .iter()
            .any(|uid| play_rts.unit_orders.get(uid).is_some_and(|o| o.moving));

        if any_moving {
            if let Some((goal_xz, _)) = play_rts.active_group_goal {
                issue_rts_formation_move(
                    &state,
                    &playback,
                    &overrides,
                    &marker_bounds,
                    &terrain_cache,
                    &ws,
                    &mut play_rts,
                    &target_ids,
                    goal_xz,
                    false,
                );
            }
        } else if target_ids.len() >= 2 {
            let mut cx = 0.0_f64;
            let mut cz = 0.0_f64;
            let mut cnt = 0usize;
            for &uid in &target_ids {
                if let Some(m) = state.markers.iter().find(|m| m.id == uid)
                    && overrides.is_marker_visible(m, true)
                    && state.marker_play_behavior(m) == CategoryPlayBehavior::RtsUnit
                {
                    let (lng, lat, alt, _) = play_rts.marker_runtime_pose(m, &overrides);
                    let loc = state.geo_anchor.lng_lat_alt_to_local(lng, lat, alt);
                    cx += loc[0] as f64;
                    cz += loc[2] as f64;
                    cnt += 1;
                }
            }
            if cnt >= 2 {
                let centroid_xz = [cx / cnt as f64, cz / cnt as f64];
                issue_rts_formation_move(
                    &state,
                    &playback,
                    &overrides,
                    &marker_bounds,
                    &terrain_cache,
                    &ws,
                    &mut play_rts,
                    &target_ids,
                    centroid_xz,
                    false,
                );
            }
        }
    }

    // Escape clears Play Skenario selection & active drags
    if !ui_state.wants_keyboard && keys.just_pressed(KeyCode::Escape) {
        play_rts.clear_selection();
        play_rts.marquee_drag = None;
        play_rts.left_press_start_px = None;
        gizmo_state.cancel();
        return;
    }

    let Ok((camera, cam_gtf)) = cam_q.single() else {
        return;
    };

    // -------------------------------------------------------------------------
    // 0. Tablet / Touch Tactical RTS Interaction (iPadOS & Android Tablet)
    //    - 1-finger drag (normal mode): handled by camera.rs for smooth map pan
    //    - 1-finger drag (Kotak Pilih mode): marquee box multi-select RTS units
    //    - 1-finger tap on 3D unit: select (or toggle in +Multi mode)
    //    - 1-finger tap on empty ground while unit(s) selected: Auto Tap-to-Move
    //    - 1-finger long-press (~0.35s) while unit(s) selected: Move to point
    //    - 1-finger drag on Move Gizmo handles (`tools`): moves tool live
    //    - 2-finger pinch/twist/tilt: cancels single-touch RTS gesture for camera
    // -------------------------------------------------------------------------
    let active_touch_count = touches.iter().count();
    let any_touch_event = active_touch_count > 0
        || touches.iter_just_released().next().is_some()
        || touches.iter_just_canceled().next().is_some()
        || play_rts.touch_active_id.is_some();

    if any_touch_event {
        let now_sec = time.elapsed_secs_f64();

        if active_touch_count >= 2 {
            // Yield immediately to 2-finger camera pinch/twist/tilt
            play_rts.touch_active_id = None;
            play_rts.touch_start_px = None;
            play_rts.touch_last_px = None;
            play_rts.touch_moved = false;
            play_rts.touch_long_press_fired = false;
            play_rts.touch_long_press_active = false;
            play_rts.marquee_drag = None;
            if gizmo_state.active_drag.is_some() {
                gizmo_state.active_drag = None;
                gizmo_state.suppress_camera_pan = false;
            }
            return;
        }

        // Start tracking a new single-finger touch inside the open 3D viewport
        if play_rts.touch_active_id.is_none()
            && active_touch_count == 1
            && let Some(t) = touches.iter_just_pressed().next()
        {
            let pos = t.position();
            if ui_state.touch_in_3d_viewport(pos) {
                // First check if the finger touched a Move Gizmo handle for a selected `tools` object
                let mut started_gizmo = false;
                if let Some(gid) = play_rts.selected_gizmo_marker_id
                    && let Some(marker) = state.markers.iter().find(|m| m.id == gid)
                {
                    let origin = play_rts.marker_runtime_world_origin(&state, &overrides, marker);
                    let radius = compute_gizmo_world_radius(
                        camera,
                        cam_gtf,
                        origin,
                        GIZMO_SCREEN_RADIUS_PX,
                    );
                    if let Some(handle) = hit_test_gizmo(
                        pos,
                        GizmoMode::Move,
                        origin,
                        Quat::IDENTITY,
                        radius,
                        camera,
                        cam_gtf,
                    ) {
                        gizmo_state.active_drag = begin_move_gizmo_drag_at_origin(
                            gid, origin, handle, pos, camera, cam_gtf,
                        );
                        gizmo_state.suppress_camera_pan = true;
                        started_gizmo = true;
                    }
                }

                play_rts.touch_active_id = Some(t.id());
                play_rts.touch_start_px = Some(pos);
                play_rts.touch_last_px = Some(pos);
                play_rts.touch_start_sec = now_sec;
                play_rts.touch_moved = started_gizmo;
                play_rts.touch_long_press_fired = false;
                play_rts.touch_long_press_active = false;
                play_rts.marquee_drag = None;
            }
        }

        if let Some(tid) = play_rts.touch_active_id {
            if let Some(t) = touches.get_pressed(tid) {
                let pos = t.position();
                play_rts.touch_last_px = Some(pos);

                // 1) Continue Move Gizmo drag
                if let Some(gid) = play_rts.selected_gizmo_marker_id
                    && let Some(mut drag) = gizmo_state.active_drag.take()
                {
                    if drag.marker_id == gid
                        && let Some(new_pos) =
                            compute_move_gizmo_drag_world_pos(&mut drag, pos, camera, cam_gtf)
                    {
                        let (lng, lat, alt) = state
                            .geo_anchor
                            .local_to_lng_lat_alt([new_pos.x, new_pos.y, new_pos.z]);
                        let clean_alt = round_clean(alt, 2);
                        play_rts
                            .gizmo_pose_overrides
                            .insert(gid, (lng, lat, clean_alt));
                        drag.moved = true;

                        if state.is_tactical_live()
                            && !state.offline_preview
                            && now_sec - *last_gizmo_sync_sec >= 0.05
                            && let Some(sk) = &state.active_skenario
                        {
                            *last_gizmo_sync_sec = now_sec;
                            ws.send(WsOutCommand::SendCommand(TacticalCommand {
                                operasi_id: sk.operasi_id,
                                skenario_id: sk.id,
                                marker_id: Some(gid),
                                command: "gizmo_move".to_string(),
                                payload: serde_json::json!({
                                    "lng": lng,
                                    "lat": lat,
                                    "altitude": clean_alt,
                                }),
                                save_history: false,
                            }));
                        }
                    }
                    gizmo_state.active_drag = Some(drag);
                    gizmo_state.suppress_camera_pan = true;
                    return;
                }

                // 2) Marquee box multi-select when `Kotak Pilih` mode is active
                if play_rts.touch_box_select_mode {
                    if let Some(start_px) = play_rts.touch_start_px
                        && start_px.distance(pos) >= 6.0
                    {
                        play_rts.marquee_drag = Some((start_px, pos));
                        play_rts.touch_moved = true;
                    }
                    return;
                }

                // 3) Normal mode: detect drag-to-pan vs stationary long-press Move
                if let Some(start_px) = play_rts.touch_start_px {
                    if start_px.distance(pos) >= 14.0 {
                        play_rts.touch_moved = true;
                    } else if !play_rts.touch_moved
                        && !play_rts.touch_long_press_fired
                        && !play_rts.selected_unit_ids.is_empty()
                        && now_sec - play_rts.touch_start_sec >= 0.35
                        && let Some(hit) = screen_pos_to_world_ground(pos, camera, cam_gtf)
                    {
                        let selected_ids = play_rts.selected_unit_ids.clone();
                        issue_rts_formation_move(
                            &state,
                            &playback,
                            &overrides,
                            &marker_bounds,
                            &terrain_cache,
                            &ws,
                            &mut play_rts,
                            &selected_ids,
                            [hit.x as f64, hit.z as f64],
                            true,
                        );
                        play_rts.touch_long_press_fired = true;
                        play_rts.touch_long_press_active = true;
                    }
                }
                return;
            }

            // Touch released or canceled
            let release_pos = touches
                .get_released(tid)
                .map(|t| t.position())
                .or(play_rts.touch_last_px);
            let was_canceled = touches.just_canceled(tid);
            let was_moved = play_rts.touch_moved;
            let was_long_press = play_rts.touch_long_press_fired;

            play_rts.touch_active_id = None;
            play_rts.touch_start_px = None;
            play_rts.touch_last_px = None;
            play_rts.touch_moved = false;
            play_rts.touch_long_press_fired = false;
            play_rts.touch_long_press_active = false;

            // Finish Gizmo drag
            if let Some(drag) = gizmo_state.active_drag.take() {
                gizmo_state.suppress_camera_pan = false;
                if drag.moved
                    && state.is_tactical_live()
                    && !state.offline_preview
                    && let Some(gid) = play_rts.selected_gizmo_marker_id
                    && let Some(&(lng, lat, alt)) = play_rts.gizmo_pose_overrides.get(&gid)
                    && let Some(sk) = &state.active_skenario
                {
                    ws.send(WsOutCommand::SendCommand(TacticalCommand {
                        operasi_id: sk.operasi_id,
                        skenario_id: sk.id,
                        marker_id: Some(gid),
                        command: "gizmo_move".to_string(),
                        payload: serde_json::json!({
                            "lng": lng,
                            "lat": lat,
                            "altitude": alt,
                        }),
                        save_history: false,
                    }));
                }
                return;
            }

            // Finish Marquee Box Select
            if let Some((a, b)) = play_rts.marquee_drag.take() {
                play_rts.touch_box_select_mode = false;
                if !was_canceled {
                    let min_x = a.x.min(b.x);
                    let max_x = a.x.max(b.x);
                    let min_y = a.y.min(b.y);
                    let max_y = a.y.max(b.y);

                    let mut boxed: Vec<Uuid> = Vec::new();
                    for m in &state.markers {
                        if !overrides.is_marker_visible(m, true)
                            || state.hidden_entity_ids.contains(&m.id)
                            || !state.can_edit_marker(m)
                            || state.marker_play_behavior(m) != CategoryPlayBehavior::RtsUnit
                        {
                            continue;
                        }
                        let world_pt = if let Some(bounds) = marker_bounds.bounds.get(&m.id) {
                            Vec3::new(
                                bounds.footprint_center.x,
                                (bounds.world_min.y + bounds.world_max.y) * 0.5,
                                bounds.footprint_center.z,
                            )
                        } else {
                            play_rts.marker_runtime_world_origin(&state, &overrides, m)
                        };
                        if let Ok(scr) = camera.world_to_viewport(cam_gtf, world_pt)
                            && scr.x >= min_x
                            && scr.x <= max_x
                            && scr.y >= min_y
                            && scr.y <= max_y
                        {
                            boxed.push(m.id);
                        }
                    }

                    play_rts.selected_gizmo_marker_id = None;
                    if play_rts.touch_multi_select_mode {
                        for uid in boxed {
                            if !play_rts.selected_unit_ids.contains(&uid) {
                                play_rts.selected_unit_ids.push(uid);
                            }
                        }
                    } else {
                        play_rts.selected_unit_ids = boxed;
                    }

                    if !play_rts.selected_unit_ids.is_empty() {
                        state.status_banner = Some(format!(
                            "{} unit terseleksi — Tap peta atau tahan untuk menggerakkan formasi.",
                            play_rts.selected_unit_ids.len()
                        ));
                    }
                }
                return;
            }

            // Short Tap: pick 3D unit OR Auto Tap-to-Move when unit(s) already selected
            if !was_canceled
                && !was_moved
                && !was_long_press
                && let Some(tap_px) = release_pos
                && ui_state.touch_in_3d_viewport(tap_px)
            {
                let tap_ground = screen_pos_to_world_ground(tap_px, camera, cam_gtf);
                match pick_play_selectable_marker(
                    &state,
                    &overrides,
                    &marker_bounds,
                    &play_rts,
                    tap_px,
                    tap_ground,
                    camera,
                    cam_gtf,
                    &pick,
                ) {
                    Some((mid, CategoryPlayBehavior::GizmoMove)) => {
                        play_rts.selected_unit_ids.clear();
                        play_rts.selected_gizmo_marker_id = Some(mid);
                        if let Some(m) = state.markers.iter().find(|x| x.id == mid) {
                            state.status_banner = Some(format!(
                                "Peralatan '{}' terseleksi — Seret panah Gizmo Move 3D dengan 1 jari.",
                                m.name
                            ));
                        }
                    }
                    Some((mid, CategoryPlayBehavior::RtsUnit)) => {
                        play_rts.selected_gizmo_marker_id = None;
                        if play_rts.touch_multi_select_mode {
                            if let Some(pos) =
                                play_rts.selected_unit_ids.iter().position(|x| *x == mid)
                            {
                                play_rts.selected_unit_ids.remove(pos);
                            } else {
                                play_rts.selected_unit_ids.push(mid);
                            }
                        } else {
                            play_rts.selected_unit_ids = vec![mid];
                        }
                        if play_rts.selected_unit_ids.len() == 1
                            && let Some(m) = state
                                .markers
                                .iter()
                                .find(|x| x.id == play_rts.selected_unit_ids[0])
                        {
                            state.status_banner = Some(format!(
                                "Unit '{}' terseleksi — Tap lokasi di peta untuk menggerakkan.",
                                m.name
                            ));
                        } else if !play_rts.selected_unit_ids.is_empty() {
                            state.status_banner = Some(format!(
                                "{} unit terseleksi — Tap lokasi di peta untuk menggerakkan formasi.",
                                play_rts.selected_unit_ids.len()
                            ));
                        }
                    }
                    Some((_, CategoryPlayBehavior::StaticObstacle)) | None => {
                        if !play_rts.selected_unit_ids.is_empty()
                            && !play_rts.touch_multi_select_mode
                            && let Some(hit) = tap_ground
                        {
                            // Auto Tap-to-Move when unit(s) are selected
                            let selected_ids = play_rts.selected_unit_ids.clone();
                            issue_rts_formation_move(
                                &state,
                                &playback,
                                &overrides,
                                &marker_bounds,
                                &terrain_cache,
                                &ws,
                                &mut play_rts,
                                &selected_ids,
                                [hit.x as f64, hit.z as f64],
                                true,
                            );
                        } else if play_rts.selected_gizmo_marker_id.is_some() {
                            play_rts.selected_gizmo_marker_id = None;
                        }
                    }
                }
            }
            return;
        }
        return;
    }

    let cursor_px_opt = window.cursor_position();
    let shift_held = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    let space_held = !ui_state.wants_keyboard && keys.pressed(KeyCode::Space);
    let alt_held = keys.pressed(KeyCode::AltLeft) || keys.pressed(KeyCode::AltRight);

    // -------------------------------------------------------------------------
    // 1. Active 3D Move Gizmo interaction for selected `GizmoMove` (`tools`)
    // -------------------------------------------------------------------------
    if let Some(gid) = play_rts.selected_gizmo_marker_id {
        if let Some(mut drag) = gizmo_state.active_drag.take() {
            if drag.marker_id == gid && mouse_buttons.pressed(MouseButton::Left) {
                if let Some(cursor_px) = cursor_px_opt
                    && let Some(new_pos) =
                        compute_move_gizmo_drag_world_pos(&mut drag, cursor_px, camera, cam_gtf)
                {
                    let (lng, lat, alt) = state
                        .geo_anchor
                        .local_to_lng_lat_alt([new_pos.x, new_pos.y, new_pos.z]);
                    let clean_alt = round_clean(alt, 2);
                    play_rts
                        .gizmo_pose_overrides
                        .insert(gid, (lng, lat, clean_alt));
                    drag.moved = true;

                    // Broadcast live Gizmo Move updates (~20 Hz) in Tactical Live mode
                    let now_sec = time.elapsed_secs_f64();
                    if state.is_tactical_live()
                        && !state.offline_preview
                        && now_sec - *last_gizmo_sync_sec >= 0.05
                        && let Some(sk) = &state.active_skenario
                    {
                        *last_gizmo_sync_sec = now_sec;
                        ws.send(WsOutCommand::SendCommand(TacticalCommand {
                            operasi_id: sk.operasi_id,
                            skenario_id: sk.id,
                            marker_id: Some(gid),
                            command: "gizmo_move".to_string(),
                            payload: serde_json::json!({
                                "lng": lng,
                                "lat": lat,
                                "altitude": clean_alt,
                            }),
                            save_history: false,
                        }));
                    }
                }
                gizmo_state.active_drag = Some(drag);
                gizmo_state.suppress_camera_pan = true;
                play_rts.marquee_drag = None;
                play_rts.left_press_start_px = None;
                return;
            } else {
                // Drag released — send final exact gizmo pose if Tactical Live
                if drag.moved
                    && state.is_tactical_live()
                    && !state.offline_preview
                    && let Some(&(lng, lat, alt)) = play_rts.gizmo_pose_overrides.get(&gid)
                    && let Some(sk) = &state.active_skenario
                {
                    ws.send(WsOutCommand::SendCommand(TacticalCommand {
                        operasi_id: sk.operasi_id,
                        skenario_id: sk.id,
                        marker_id: Some(gid),
                        command: "gizmo_move".to_string(),
                        payload: serde_json::json!({
                            "lng": lng,
                            "lat": lat,
                            "altitude": alt,
                        }),
                        save_history: false,
                    }));
                }
                gizmo_state.active_drag = None;
                gizmo_state.suppress_camera_pan = false;
                play_rts.marquee_drag = None;
                play_rts.left_press_start_px = None;
                return;
            }
        }

        // Hover & press test against the Move Gizmo handles
        if !ui_state.wants_pointer
            && let Some(cursor_px) = cursor_px_opt
            && let Some(marker) = state.markers.iter().find(|m| m.id == gid)
        {
            let origin = play_rts.marker_runtime_world_origin(&state, &overrides, marker);
            let radius =
                compute_gizmo_world_radius(camera, cam_gtf, origin, GIZMO_SCREEN_RADIUS_PX);
            let hit_handle = hit_test_gizmo(
                cursor_px,
                GizmoMode::Move,
                origin,
                Quat::IDENTITY,
                radius,
                camera,
                cam_gtf,
            );
            gizmo_state.hovered_handle = hit_handle;

            if let Some(handle) = hit_handle
                && mouse_buttons.just_pressed(MouseButton::Left)
                && !space_held
                && !alt_held
            {
                gizmo_state.active_drag = begin_move_gizmo_drag_at_origin(
                    gid, origin, handle, cursor_px, camera, cam_gtf,
                );
                gizmo_state.suppress_camera_pan = true;
                play_rts.marquee_drag = None;
                play_rts.left_press_start_px = None;
                return;
            }
        } else {
            gizmo_state.hovered_handle = None;
        }
    } else {
        gizmo_state.hovered_handle = None;
        gizmo_state.active_drag = None;
    }

    // -------------------------------------------------------------------------
    // 2. Hover highlight on selectable markers (`RtsUnit` & `GizmoMove`)
    // -------------------------------------------------------------------------
    let ground_hit = if !ui_state.wants_pointer {
        cursor_world_ground(&window, camera, cam_gtf)
    } else {
        None
    };

    if !ui_state.wants_pointer
        && play_rts.marquee_drag.is_none()
        && gizmo_state.hovered_handle.is_none()
        && !space_held
        && !alt_held
        && let Some(cursor_px) = cursor_px_opt
    {
        play_rts.hovered_marker_id = pick_play_selectable_marker(
            &state,
            &overrides,
            &marker_bounds,
            &play_rts,
            cursor_px,
            ground_hit,
            camera,
            cam_gtf,
            &pick,
        )
        .map(|(id, _)| id);
        gizmo_state.hovered_entity = play_rts.hovered_marker_id.map(SelectedEntity::Marker);
    } else {
        play_rts.hovered_marker_id = None;
        gizmo_state.hovered_entity = None;
    }

    // -------------------------------------------------------------------------
    // 3. Left Click (single pick) & Left Drag (marquee box multi-select)
    // -------------------------------------------------------------------------
    if space_held || alt_held {
        // Space + Left Drag = Trackpad Pan; Alt + Left Drag = Trackpad Orbit
        play_rts.marquee_drag = None;
        play_rts.left_press_start_px = None;
    } else {
        if mouse_buttons.just_pressed(MouseButton::Left) && !ui_state.wants_pointer {
            play_rts.left_press_start_px = cursor_px_opt;
            play_rts.marquee_drag = None;
        }

        if mouse_buttons.pressed(MouseButton::Left)
            && let (Some(start_px), Some(curr_px)) = (play_rts.left_press_start_px, cursor_px_opt)
            && start_px.distance(curr_px) >= 6.0
        {
            play_rts.marquee_drag = Some((start_px, curr_px));
        }

        if mouse_buttons.just_released(MouseButton::Left) {
            if let Some((a, b)) = play_rts.marquee_drag.take() {
                play_rts.left_press_start_px = None;
                let min_x = a.x.min(b.x);
                let max_x = a.x.max(b.x);
                let min_y = a.y.min(b.y);
                let max_y = a.y.max(b.y);

                let mut boxed: Vec<Uuid> = Vec::new();
                for m in &state.markers {
                    if !overrides.is_marker_visible(m, true)
                        || state.hidden_entity_ids.contains(&m.id)
                        || !state.can_edit_marker(m)
                    {
                        continue;
                    }
                    if state.marker_play_behavior(m) != CategoryPlayBehavior::RtsUnit {
                        continue;
                    }
                    let world_pt = if let Some(bounds) = marker_bounds.bounds.get(&m.id) {
                        Vec3::new(
                            bounds.footprint_center.x,
                            (bounds.world_min.y + bounds.world_max.y) * 0.5,
                            bounds.footprint_center.z,
                        )
                    } else {
                        play_rts.marker_runtime_world_origin(&state, &overrides, m)
                    };
                    if let Ok(scr) = camera.world_to_viewport(cam_gtf, world_pt)
                        && scr.x >= min_x
                        && scr.x <= max_x
                        && scr.y >= min_y
                        && scr.y <= max_y
                    {
                        boxed.push(m.id);
                    }
                }

                play_rts.selected_gizmo_marker_id = None;
                if shift_held {
                    for uid in boxed {
                        if !play_rts.selected_unit_ids.contains(&uid) {
                            play_rts.selected_unit_ids.push(uid);
                        }
                    }
                } else {
                    play_rts.selected_unit_ids = boxed;
                }

                if !play_rts.selected_unit_ids.is_empty() {
                    state.status_banner = Some(format!(
                        "{} unit terseleksi — Klik Kanan di peta untuk menggerakkan formasi.",
                        play_rts.selected_unit_ids.len()
                    ));
                }
            } else if play_rts.left_press_start_px.take().is_some()
                && !ui_state.wants_pointer
                && let Some(cursor_px) = cursor_px_opt
            {
                match pick_play_selectable_marker(
                    &state,
                    &overrides,
                    &marker_bounds,
                    &play_rts,
                    cursor_px,
                    ground_hit,
                    camera,
                    cam_gtf,
                    &pick,
                ) {
                    Some((mid, CategoryPlayBehavior::GizmoMove)) => {
                        play_rts.selected_unit_ids.clear();
                        play_rts.selected_gizmo_marker_id = Some(mid);
                        if let Some(m) = state.markers.iter().find(|x| x.id == mid) {
                            state.status_banner = Some(format!(
                                "Peralatan '{}' terseleksi — Geser pakai Gizmo Move 3D (X / Y / Z / Free).",
                                m.name
                            ));
                        }
                    }
                    Some((mid, CategoryPlayBehavior::RtsUnit)) => {
                        play_rts.selected_gizmo_marker_id = None;
                        if shift_held {
                            if let Some(pos) =
                                play_rts.selected_unit_ids.iter().position(|x| *x == mid)
                            {
                                play_rts.selected_unit_ids.remove(pos);
                            } else {
                                play_rts.selected_unit_ids.push(mid);
                            }
                        } else {
                            play_rts.selected_unit_ids = vec![mid];
                        }
                        if play_rts.selected_unit_ids.len() == 1
                            && let Some(m) = state
                                .markers
                                .iter()
                                .find(|x| x.id == play_rts.selected_unit_ids[0])
                        {
                            state.status_banner = Some(format!(
                                "Unit '{}' terseleksi — Klik Kanan di peta untuk menggerakkan.",
                                m.name
                            ));
                        } else if !play_rts.selected_unit_ids.is_empty() {
                            state.status_banner = Some(format!(
                                "{} unit terseleksi — Klik Kanan di peta untuk menggerakkan formasi.",
                                play_rts.selected_unit_ids.len()
                            ));
                        }
                    }
                    Some((_, CategoryPlayBehavior::StaticObstacle)) | None => {
                        if !shift_held {
                            play_rts.clear_selection();
                        }
                    }
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // 4. Right Click short (< 5 px): Issue Formation Move Order with A* Avoidance
    // -------------------------------------------------------------------------
    if mouse_buttons.just_pressed(MouseButton::Right) {
        if !ui_state.wants_pointer {
            play_rts.right_press_start_px = cursor_px_opt;
            play_rts.right_dragged = false;
        } else {
            play_rts.right_press_start_px = None;
            play_rts.right_dragged = false;
        }
    } else if mouse_buttons.pressed(MouseButton::Right)
        && !play_rts.right_dragged
        && let (Some(start_px), Some(curr_px)) = (play_rts.right_press_start_px, cursor_px_opt)
        && start_px.distance(curr_px) >= 5.0
    {
        play_rts.right_dragged = true;
    }

    if mouse_buttons.just_released(MouseButton::Right) {
        let had_press = play_rts.right_press_start_px.take().is_some();
        let was_drag = play_rts.right_dragged;
        play_rts.right_dragged = false;

        if had_press
            && !was_drag
            && !ui_state.wants_pointer
            && !play_rts.selected_unit_ids.is_empty()
            && let Some(hit) = ground_hit
        {
            let selected_ids = play_rts.selected_unit_ids.clone();
            issue_rts_formation_move(
                &state,
                &playback,
                &overrides,
                &marker_bounds,
                &terrain_cache,
                &ws,
                &mut play_rts,
                &selected_ids,
                [hit.x as f64, hit.z as f64],
                true,
            );
        }
    }
}

/// Runs right after `playback_system` and before `sync_markers_system`.
/// Advances active Play Skenario RTS unit movement (with smooth local separation & obstacle
/// sliding) and injects both RTS poses and `GizmoMove` (`tools`) overrides into `PlaybackOverrides`
/// so `sync_markers_system` and `animate_markers_system` handle rendering + Walk/Idle seamlessly.
pub fn play_rts_movement_system(
    time: Res<Time>,
    state: Res<AppState>,
    playback: Res<PlaybackState>,
    marker_bounds: Res<MarkerWorldBounds>,
    terrain_cache: Res<TerrainHeightCache>,
    mut play_rts: ResMut<PlayRtsState>,
    mut overrides: ResMut<PlaybackOverrides>,
) {
    if !state.is_3d_map_screen() || (!playback.play_test_mode && !state.is_big_screen()) {
        return;
    }

    let dt = time.delta_secs().min(0.1) as f64;
    let speed_mult = playback.speed_multiplier.max(0.1) as f64;

    // 1. Tick visual destination ripple pings
    for ping in &mut play_rts.move_pings {
        ping.age_sec += dt as f32;
    }
    play_rts.move_pings.retain(|p| p.age_sec < p.duration_sec);

    // 2. Yield to any actively moving scripted Route animation & prune deleted/hidden markers
    play_rts.gizmo_pose_overrides.retain(|mid, _| {
        let scripted_moving = overrides.markers.get(mid).is_some_and(|ov| ov.moving);
        !scripted_moving
            && state
                .markers
                .iter()
                .any(|m| m.id == *mid && overrides.is_marker_visible(m, true))
    });
    play_rts.unit_orders.retain(|mid, _| {
        let scripted_moving = overrides.markers.get(mid).is_some_and(|ov| ov.moving);
        !scripted_moving
            && state
                .markers
                .iter()
                .any(|m| m.id == *mid && overrides.is_marker_visible(m, true))
    });

    // 3. Apply temporary 3D Move Gizmo overrides for `GizmoMove` (`tools`) objects
    for (&mid, &(lng, lat, alt)) in &play_rts.gizmo_pose_overrides {
        if let Some(m) = state.markers.iter().find(|x| x.id == mid) {
            overrides.markers.insert(
                mid,
                MarkerPlaybackPose {
                    lng,
                    lat,
                    altitude: alt,
                    rot_y: m.rot_y,
                    moving: false,
                    move_anim: Default::default(),
                },
            );
        }
    }

    if play_rts.unit_orders.is_empty() {
        return;
    }

    // 4. Snapshot static obstacles & live unit positions for smooth local collision avoidance
    let any_moving = play_rts.unit_orders.values().any(|o| o.moving);
    let mut unit_positions: HashMap<Uuid, ([f64; 2], f64, bool)> = HashMap::new();
    let mut static_obstacles: Vec<ObstacleShape> = Vec::new();

    if any_moving {
        let mut rts_unit_ids: HashSet<Uuid> = HashSet::new();
        for m in &state.markers {
            if !overrides.is_marker_visible(m, true) {
                continue;
            }
            if state.marker_play_behavior(m) == CategoryPlayBehavior::RtsUnit {
                rts_unit_ids.insert(m.id);
                let (lng, lat, alt, _) = play_rts.marker_runtime_pose(m, &overrides);
                let loc = state.geo_anchor.lng_lat_alt_to_local(lng, lat, alt);
                let r = marker_agent_radius(m, &marker_bounds);
                let is_moving = play_rts
                    .unit_orders
                    .get(&m.id)
                    .is_some_and(|o| o.moving);
                unit_positions.insert(m.id, ([loc[0] as f64, loc[2] as f64], r, is_moving));
            }
        }
        // Static obstacles = Buildings + StaticObstacle markers + GizmoMove markers
        static_obstacles = build_play_obstacles(
            &state,
            &overrides,
            &marker_bounds,
            &play_rts,
            &rts_unit_ids,
        );
    }

    // 5. Advance each moving RTS order & inject resulting pose into `overrides.markers`
    let active_spacing = play_rts.formation_spacing;
    let order_ids: Vec<Uuid> = play_rts.unit_orders.keys().copied().collect();
    for uid in order_ids {
        let Some(order) = play_rts.unit_orders.get_mut(&uid) else {
            continue;
        };

        let is_sinking_or_sunk = playback.water_sink_runs.iter().any(|(&(_, mid), run)| {
            mid == uid
                && matches!(
                    run.state,
                    crate::state::WaterSinkRunState::Sinking | crate::state::WaterSinkRunState::Sunk
                )
        });
        if is_sinking_or_sunk {
            order.moving = false;
        }

        if order.moving {
            let water_obs = build_water_obstacles_for_unit(&state, uid, order.altitude);
            let ls_obs = crate::scene::landslide_fx::build_landslide_mound_obstacles_for_unit(
                &state,
                &playback,
                &terrain_cache,
                uid,
                order.altitude,
            );
            let is_blocked_for_unit = |p: [f64; 2], clr: f64| -> bool {
                point_blocked(p, clr, &static_obstacles)
                    || (!water_obs.is_empty() && point_blocked(p, clr, &water_obs))
                    || (!ls_obs.is_empty() && point_blocked(p, clr, &ls_obs))
            };
            let loc = state
                .geo_anchor
                .lng_lat_alt_to_local(order.lng, order.lat, order.altitude);
            let cur_xz = [loc[0] as f64, loc[2] as f64];

            // Advance past intermediate waypoints once close
            while order.waypoint_idx + 1 < order.waypoints_xz.len() {
                let wp = order.waypoints_xz[order.waypoint_idx];
                let d = (wp[0] - cur_xz[0]).hypot(wp[1] - cur_xz[1]);
                if d <= (order.agent_radius_m * 0.75).clamp(0.55, 1.4) {
                    order.waypoint_idx += 1;
                } else {
                    break;
                }
            }

            let target_wp = order
                .waypoints_xz
                .get(order.waypoint_idx)
                .copied()
                .unwrap_or(cur_xz);
            let is_last_wp = order.waypoint_idx + 1 >= order.waypoints_xz.len();
            let dx = target_wp[0] - cur_xz[0];
            let dz = target_wp[1] - cur_xz[1];
            let dist = dx.hypot(dz);
            let assemble_pace = if order.waypoint_idx == 1 && order.waypoints_xz.len() >= 3 {
                order.assemble_speed_ratio.clamp(0.32, 1.0)
            } else {
                1.0
            };
            let step_max = order.speed_mps * assemble_pace * speed_mult * dt;

            if is_last_wp && dist <= step_max.max(0.22) {
                let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([
                    target_wp[0] as f32,
                    order.altitude as f32,
                    target_wp[1] as f32,
                ]);
                order.lng = lng;
                order.lat = lat;
                order.rot_y = order.final_rot_y;
                order.moving = false;
            } else if dist > 1e-4 {
                let mut dir_x = dx / dist;
                let mut dir_z = dz / dist;

                // Smooth local separation against other units, scaled to respect `Rapat`/`Normal`/`Lebar`
                // so tight formations are never pushed apart by repulsion!
                let mut sep_x = 0.0_f64;
                let mut sep_z = 0.0_f64;
                let (min_goal_fade, sep_gain) = match active_spacing {
                    RtsFormationSpacing::Tight => (0.06, 0.65),
                    RtsFormationSpacing::Normal => (0.10, 1.05),
                    RtsFormationSpacing::Wide => (0.12, 1.15),
                };
                let near_goal_fade = if is_last_wp {
                    (dist / (order.agent_radius_m * 2.5).max(1.5)).clamp(min_goal_fade, 1.0)
                } else {
                    1.0
                };
                for (&other_id, &(other_xz, other_r, other_moving)) in &unit_positions {
                    if other_id == uid {
                        continue;
                    }
                    let ox = cur_xz[0] - other_xz[0];
                    let oz = cur_xz[1] - other_xz[1];
                    let od = ox.hypot(oz);
                    let desired_sep = match active_spacing {
                        RtsFormationSpacing::Tight => {
                            ((order.agent_radius_m + other_r) * 0.52).max(0.60)
                        }
                        RtsFormationSpacing::Normal => order.agent_radius_m + other_r + 0.30,
                        RtsFormationSpacing::Wide => order.agent_radius_m + other_r + 0.90,
                    };
                    if od < desired_sep {
                        let weight = if other_moving { 1.0 } else { 1.35 } * near_goal_fade;
                        let push = ((desired_sep - od) / desired_sep.max(0.1)).powf(1.2) * weight;
                        if od > 1e-4 {
                            sep_x += (ox / od) * push;
                            sep_z += (oz / od) * push;
                        } else {
                            // Deterministic tiny tie-breaker if two units started overlapping
                            let ang = (uid.as_u128() % 360) as f64 * std::f64::consts::PI / 180.0;
                            sep_x += ang.cos() * push;
                            sep_z += ang.sin() * push;
                        }
                    }
                }

                dir_x += sep_x * sep_gain;
                dir_z += sep_z * sep_gain;
                let dlen = dir_x.hypot(dir_z);
                if dlen > 1e-4 {
                    dir_x /= dlen;
                    dir_z /= dlen;
                }

                let move_step = if is_last_wp { step_max.min(dist) } else { step_max };
                let mut next_xz = [cur_xz[0] + dir_x * move_step, cur_xz[1] + dir_z * move_step];

                // Ensure local separation never pushes a unit inside a static or blocking water obstacle
                let obs_clr = order.agent_radius_m * 0.78;
                if is_blocked_for_unit(next_xz, obs_clr) {
                    // Try steering left/right around obstacle corner
                    let mut found_clear = false;
                    for deg in [35.0_f64, -35.0, 70.0, -70.0, 110.0, -110.0] {
                        let rad = deg.to_radians();
                        let rx = dir_x * rad.cos() - dir_z * rad.sin();
                        let rz = dir_x * rad.sin() + dir_z * rad.cos();
                        let cand = [cur_xz[0] + rx * move_step, cur_xz[1] + rz * move_step];
                        if !is_blocked_for_unit(cand, obs_clr) {
                            next_xz = cand;
                            found_clear = true;
                            break;
                        }
                    }
                    if !found_clear {
                        // Fall back strictly to raw waypoint direction if already grazing an edge
                        let raw_x = dx / dist;
                        let raw_z = dz / dist;
                        let cand = [
                            cur_xz[0] + raw_x * move_step,
                            cur_xz[1] + raw_z * move_step,
                        ];
                        if !is_blocked_for_unit(cand, obs_clr * 0.5) {
                            next_xz = cand;
                        } else {
                            next_xz = cur_xz;
                        }
                    }
                }

                let moved_dx = next_xz[0] - cur_xz[0];
                let moved_dz = next_xz[1] - cur_xz[1];
                if moved_dx.hypot(moved_dz) > 1e-4 {
                    let desired_yaw = moved_dx.atan2(moved_dz).to_degrees().rem_euclid(360.0);
                    let mut yaw_diff = (desired_yaw - order.rot_y + 540.0).rem_euclid(360.0) - 180.0;
                    let max_turn = 380.0 * dt * speed_mult;
                    yaw_diff = yaw_diff.clamp(-max_turn, max_turn);
                    order.rot_y = (order.rot_y + yaw_diff).rem_euclid(360.0);
                }

                let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([
                    next_xz[0] as f32,
                    order.altitude as f32,
                    next_xz[1] as f32,
                ]);
                order.lng = lng;
                order.lat = lat;
            }
        }

        let elev_alt = apply_terrain_elevation(
            0.0,
            terrain_cache.sample_height_at_lnglat(&state.geo_anchor, order.lng, order.lat),
        );
        order.altitude = elev_alt;

        overrides.markers.insert(
            uid,
            MarkerPlaybackPose {
                lng: order.lng,
                lat: order.lat,
                altitude: order.altitude,
                rot_y: order.rot_y,
                moving: order.moving,
                move_anim: Default::default(),
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use twg_shared::{
        environment_anim::{
            ANIM_TYPE_WATER_SIM, WaterAnimConfig, WaterObjectBehavior, WaterSimKind,
            WaterTrackedObject, write_water_anim_config,
        },
        geo::GeoAnchor,
        models::Anim,
        rts_nav::compute_formation_targets_ex,
        rts_nav::segment_is_clear,
    };

    fn make_ocean_anim(
        anchor: &GeoAnchor,
        local_ring: &[[f32; 2]],
        listed_ids: &[Uuid],
    ) -> Anim {
        let now = Utc::now();
        let geom = local_ring
            .iter()
            .map(|&[x, z]| {
                let (lng, lat, _) = anchor.local_to_lng_lat_alt([x, 0.0, z]);
                [lng, lat, 0.0]
            })
            .collect();
        let mut cfg = WaterAnimConfig::default_for(WaterSimKind::Ocean);
        for &id in listed_ids {
            cfg.water_objects
                .push(WaterTrackedObject::new(id, WaterObjectBehavior::Float));
        }
        let mut anim = Anim {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            marker_id: None,
            name: "Laut RTS Test".into(),
            anim_type: ANIM_TYPE_WATER_SIM.into(),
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
        write_water_anim_config(&mut anim, &cfg);
        anim
    }

    #[test]
    fn rts_click_inside_water_stops_unlisted_unit_at_shoreline_while_listed_enters() {
        let mut state = AppState::new(std::path::PathBuf::new());
        state.geo_anchor = GeoAnchor::new(115.2, -8.65);

        let boat_id = Uuid::new_v4();
        let car_id = Uuid::new_v4();
        let ocean = make_ocean_anim(
            &state.geo_anchor,
            &[[20.0, -60.0], [160.0, -60.0], [160.0, 60.0], [20.0, 60.0]],
            &[boat_id],
        );
        state.anims.push(ocean);

        let mut claimed = Vec::new();
        let car_path = plan_rts_unit_path_with_water(
            &state,
            car_id,
            0.0,
            [0.0, 0.0],
            [90.0, 0.0],
            1.0,
            &[],
            &mut claimed,
        );
        let car_end = *car_path.last().unwrap();
        assert!(
            car_end[0] < 20.0 && car_end[0] > 15.0,
            "unlisted unit clicked in mid-ocean must stop at shoreline (<20m), got {:?}",
            car_end
        );

        let mut claimed2 = Vec::new();
        let boat_path = plan_rts_unit_path_with_water(
            &state,
            boat_id,
            0.0,
            [0.0, 0.0],
            [90.0, 0.0],
            1.0,
            &[],
            &mut claimed2,
        );
        let boat_end = *boat_path.last().unwrap();
        assert!(
            (boat_end[0] - 90.0).abs() < 1e-3,
            "listed boat must move freely into ocean, got {:?}",
            boat_end
        );
    }

    #[test]
    fn rts_click_across_water_detours_around_shoreline_without_entering_water() {
        let mut state = AppState::new(std::path::PathBuf::new());
        state.geo_anchor = GeoAnchor::new(115.2, -8.65);

        let car_id = Uuid::new_v4();
        // Water body blocking direct path between (0, 0) and (80, 0)
        let river = make_ocean_anim(
            &state.geo_anchor,
            &[[20.0, -35.0], [60.0, -35.0], [60.0, 35.0], [20.0, 35.0]],
            &[],
        );
        state.anims.push(river);

        let water_obs = build_water_obstacles_for_unit(&state, car_id, 0.0);
        assert_eq!(water_obs.len(), 1);

        let mut claimed = Vec::new();
        let path = plan_rts_unit_path_with_water(
            &state,
            car_id,
            0.0,
            [0.0, 0.0],
            [80.0, 0.0],
            1.0,
            &[],
            &mut claimed,
        );

        assert!(
            path.len() >= 3,
            "expected detour path around water polygon, got {:?}",
            path
        );
        let end = *path.last().unwrap();
        assert!(
            (end[0] - 80.0).abs() < 1e-3 && end[1].abs() < 1e-3,
            "detour should reach dry land goal (80, 0), got {:?}",
            end
        );
        for seg in path.windows(2) {
            assert!(
                segment_is_clear(seg[0], seg[1], 0.9, &water_obs),
                "detour segment {:?} -> {:?} crossed into water polygon",
                seg[0],
                seg[1]
            );
        }
    }

    #[test]
    fn rts_all_six_formations_and_spacing_compute_expected_layouts() {
        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();
        let u3 = Uuid::new_v4();
        let u4 = Uuid::new_v4();
        // Group starts near (0, 0), moves toward (0, 40) -> heading +Z (fx=0, fz=1, rx=-1, rz=0)
        let units = vec![
            (u1, [-3.0, 0.0], 1.0),
            (u2, [3.0, 0.0], 1.0),
            (u3, [-3.0, -4.0], 1.0),
            (u4, [3.0, -4.0], 1.0),
        ];
        let goal = [0.0, 40.0];

        // Column: all X ~ 0, trailing along -Z
        let col = compute_formation_targets_ex(
            &units,
            goal,
            &[],
            RtsFormationKind::Column,
            RtsFormationSpacing::Normal,
        );
        assert_eq!(col.len(), 4);
        for &(_, p, _) in &col {
            assert!(p[0].abs() < 1e-4, "column slot should align on x=0, got {:?}", p);
            assert!(p[1] <= 40.01);
        }

        // Line: all Z ~ 40, spread along X
        let line = compute_formation_targets_ex(
            &units,
            goal,
            &[],
            RtsFormationKind::Line,
            RtsFormationSpacing::Normal,
        );
        let line_wide = compute_formation_targets_ex(
            &units,
            goal,
            &[],
            RtsFormationKind::Line,
            RtsFormationSpacing::Wide,
        );
        for &(_, p, _) in &line {
            assert!((p[1] - 40.0).abs() < 1e-4, "line slot should align on z=40, got {:?}", p);
        }
        let span_norm = line.iter().map(|t| t.1[0]).fold(f64::NEG_INFINITY, f64::max)
            - line.iter().map(|t| t.1[0]).fold(f64::INFINITY, f64::min);
        let span_wide = line_wide.iter().map(|t| t.1[0]).fold(f64::NEG_INFINITY, f64::max)
            - line_wide.iter().map(|t| t.1[0]).fold(f64::INFINITY, f64::min);
        assert!(span_wide > span_norm * 1.4, "Wide spacing should exceed Normal");

        // Circle: all slots equidistant from goal
        let circ = compute_formation_targets_ex(
            &units,
            goal,
            &[],
            RtsFormationKind::Circle,
            RtsFormationSpacing::Normal,
        );
        let r0 = (circ[0].1[0] - goal[0]).hypot(circ[0].1[1] - goal[1]);
        assert!(r0 > 2.0);
        for &(_, p, _) in &circ {
            let r = (p[0] - goal[0]).hypot(p[1] - goal[1]);
            assert!((r - r0).abs() < 1e-3, "circle slots should share radius");
        }

        // Wedge & KeepRelative return 4 distinct slots
        let wedge = compute_formation_targets_ex(
            &units,
            goal,
            &[],
            RtsFormationKind::Wedge,
            RtsFormationSpacing::Normal,
        );
        assert!(wedge.iter().any(|t| (t.1[0] - goal[0]).abs() < 1e-4 && (t.1[1] - goal[1]).abs() < 1e-4));

        let keep = compute_formation_targets_ex(
            &units,
            goal,
            &[],
            RtsFormationKind::KeepRelative,
            RtsFormationSpacing::Normal,
        );
        // u1 was at (-3, 0) relative to centroid (0, -2) -> offset (-3, +2) -> target (-3, 42)
        let k1 = keep.iter().find(|t| t.0 == u1).unwrap();
        assert!((k1.1[0] - (-3.0)).abs() < 1e-4);
        assert!((k1.1[1] - 42.0).abs() < 1e-4);
    }

    #[test]
    fn rts_speed_modes_and_live_sync_update_orders() {
        let now = Utc::now();
        let person = Marker {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            unit_id: "p1".into(),
            quantity: 1,
            name: "Personel 1".into(),
            category: "personel".into(),
            model_path: "models/p.glb".into(),
            lng: 115.2,
            lat: -8.65,
            altitude: 0.0,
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
        let car = Marker {
            id: Uuid::new_v4(),
            name: "Mobil 1".into(),
            category: "kendaraan".into(),
            ..person.clone()
        };
        let markers = vec![person.clone(), car.clone()];

        let mut rts = PlayRtsState::default();
        assert!((rts.resolve_unit_speed(&person) - 4.5).abs() < 1e-6);
        assert!((rts.resolve_unit_speed(&car) - 11.0).abs() < 1e-6);

        rts.selected_unit_ids = vec![person.id];
        rts.unit_orders.insert(
            person.id,
            RtsUnitOrder {
                lng: person.lng,
                lat: person.lat,
                altitude: 0.0,
                rot_y: 0.0,
                waypoints_xz: vec![[0.0, 0.0], [30.0, 0.0]],
                waypoint_idx: 1,
                final_rot_y: 90.0,
                speed_mps: 4.5,
                assemble_speed_ratio: 1.0,
                agent_radius_m: 1.0,
                moving: true,
            },
        );

        rts.speed_mode = RtsSpeedMode::Emergency;
        rts.sync_live_unit_speeds(&markers);
        assert!((rts.unit_orders[&person.id].speed_mps - 22.0).abs() < 1e-6);

        rts.speed_mode = RtsSpeedMode::Custom;
        rts.custom_speed_mps = 16.5;
        rts.formation_kind = RtsFormationKind::Wedge;
        rts.formation_spacing = RtsFormationSpacing::Wide;
        rts.sync_live_unit_speeds(&markers);
        assert!((rts.unit_orders[&person.id].speed_mps - 16.5).abs() < 1e-6);

        // Reopening Play Skenario / Play Tactical calls reset_all() -> returns formation/spacing/speed to defaults
        rts.reset_all();
        assert_eq!(rts.formation_kind, RtsFormationKind::Grid);
        assert_eq!(rts.formation_spacing, RtsFormationSpacing::Normal);
        assert_eq!(rts.speed_mode, RtsSpeedMode::Auto);
        assert!((rts.custom_speed_mps - 8.0).abs() < 1e-6);
    }

    #[test]
    fn rts_marching_formation_assembles_early_and_respects_spacing() {
        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();
        let u3 = Uuid::new_v4();
        let u4 = Uuid::new_v4();
        let units = vec![
            (u1, [-3.0, 0.0], 1.0),
            (u2, [3.0, 0.0], 1.0),
            (u3, [-3.0, -4.0], 1.0),
            (u4, [3.0, -4.0], 1.0),
        ];
        let goal = [0.0, 50.0];
        let centroid_path = vec![[0.0, -2.0], goal];

        // 1. Column marching path should snap all 4 units onto x ~ 0 right from waypoint #1 (not only at z = 50)
        let col_slots = compute_formation_marching_slots(
            &units,
            goal,
            None,
            &[],
            RtsFormationKind::Column,
            RtsFormationSpacing::Normal,
        );
        assert_eq!(col_slots.len(), 4);
        for (idx, &(_, final_xz, _, local_lat_lon)) in col_slots.iter().enumerate() {
            let start_xz = units[idx].1;
            let path = build_marching_formation_path(
                start_xz,
                final_xz,
                local_lat_lon,
                &centroid_path,
                1.0,
                &[],
            );
            assert!(
                path.len() >= 4,
                "expected early assembly + marching waypoints, got {:?}",
                path
            );
            // Waypoint #1 (early assembly) must already align on x ~ 0 well before destination!
            assert!(
                path[1][0].abs() < 1e-3 && path[1][1] < 20.0,
                "unit should assemble into Column early near start, got wp1={:?}",
                path[1]
            );
        }

        // 2. Spacing density Tight < Normal < Wide must show unmistakable separation
        let span_for = |sp: RtsFormationSpacing| -> f64 {
            let s = compute_formation_marching_slots(
                &units,
                goal,
                None,
                &[],
                RtsFormationKind::Line,
                sp,
            );
            let min_x = s.iter().map(|t| t.1[0]).fold(f64::INFINITY, f64::min);
            let max_x = s.iter().map(|t| t.1[0]).fold(f64::NEG_INFINITY, f64::max);
            max_x - min_x
        };
        let span_tight = span_for(RtsFormationSpacing::Tight);
        let span_norm = span_for(RtsFormationSpacing::Normal);
        let span_wide = span_for(RtsFormationSpacing::Wide);
        assert!(
            span_norm > span_tight * 1.6,
            "Normal ({span_norm}) should be clearly wider than Tight ({span_tight})"
        );
        assert!(
            span_wide > span_norm * 2.0,
            "Wide ({span_wide}) should be clearly wider than Normal ({span_norm})"
        );
    }
}
