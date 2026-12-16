use std::collections::{HashMap, HashSet};

use bevy::{camera::primitives::Aabb, prelude::*};
use twg_shared::{
    group_anim::collect_group_descendant_ids,
    traffic_anim::{
        TrafficLightColor, TrafficLightVisualPose, TrafficSignalLiveStatus, TrafficSimEngine,
        TrafficVehiclePose, is_traffic_flow_or_signal, is_traffic_signal_anim,
        parse_traffic_anim_config, resolve_traffic_light_visual_poses,
    },
    traffic_diversion::{
        TrafficDiversionSimEngine, is_traffic_diversion_anim, parse_traffic_diversion_config,
    },
    traffic_queue::{
        TrafficQueueSimEngine, is_traffic_queue_anim, parse_traffic_queue_config,
    },
    traffic_staging::{
        TrafficStagingSimEngine, is_traffic_staging_anim, parse_traffic_staging_config,
    },
    traffic_gate::{
        GateBarrierStyle, GateBarrierVisualPose, GateExternalTargetState, TrafficGateSimEngine,
        is_traffic_gate_anim, parse_traffic_gate_config, resolve_idle_gate_barrier_poses,
    },
    traffic_boarding::{
        TrafficBoardingSimEngine, is_traffic_boarding_anim, parse_traffic_boarding_config,
        resolve_idle_boarding_vessel_pose,
    },
    traffic_corridor::{
        CorridorExternalTargetState, CorridorIncomingFeederSpec, CorridorLiveAction,
        TrafficCorridorConfig, TrafficCorridorLiveStatus, TrafficCorridorSimEngine,
        is_traffic_corridor_anim, parse_traffic_corridor_config,
    },
    traffic_link::{
        LinkTargetAvailability, LinkTargetSlot, PriorityLaneSnapshot, TrafficLinkConfig,
        TrafficLinkLiveStatus, TrafficLinkMode, TrafficLinkSimEngine, build_link_topology,
        is_traffic_link_anim, parse_traffic_link_config,
    },
    traffic_port::{
        TrafficPortRuntime, is_traffic_port_anim, parse_traffic_port_config,
        resolve_idle_port_vessel_pose,
    },
};
use uuid::Uuid;

use crate::state::{AnimRunStatus, AppState, PlaybackState, SelectedEntity, TrafficPreviewLayout};

/// Computes road-aligned `(width_m, height_m, length_m)` of a Traffic pool model using its
/// measured unscaled 3D mesh extents (`traffic_model_unit_dims`), accounting for `scale` and `rot_y_offset_deg`.
pub fn measured_vehicle_scaled_dims(
    state: &AppState,
    model_path: &str,
    scale: f32,
    rot_y_offset_deg: f64,
) -> Option<[f32; 3]> {
    let [uw, uh, ul] = *state.traffic_model_unit_dims.get(model_path)?;
    let rad = (rot_y_offset_deg as f32).to_radians();
    let c = rad.cos().abs();
    let s = rad.sin().abs();
    let scaled_w = (uw * c + ul * s) * scale.max(0.01);
    let scaled_h = uh * scale.max(0.01);
    let scaled_l = (ul * c + uw * s) * scale.max(0.01);
    Some([scaled_w, scaled_h, scaled_l])
}

/// World pose of one Traffic pool vehicle placed directly on the map for
/// interactive scale & orientation calibration in Plot Editor (up to 2 models).
#[derive(Debug, Clone)]
pub struct TrafficScalePreviewPose {
    pub anim_id: Uuid,
    pub pool_idx: usize,
    pub is_active_gizmo: bool,
    pub model_path: String,
    pub world_pos: Vec3,
    pub lng: f64,
    pub lat: f64,
    pub alt: f64,
    pub road_yaw_deg: f32,
    pub model_yaw_deg: f32,
    pub scale: f32,
    /// Actual measured 3D mesh width (if loaded) or lane-derived fallback width.
    pub visual_width_m: f32,
    /// Actual measured 3D mesh length (if loaded) or configured `length_m`.
    pub visual_length_m: f32,
}

/// Samples a local 3D point and road yaw (glTF `+Z` forward, degrees) at arc-length `dist_m` along a lane.
/// Extrapolates straight past the end of short lanes so preview vehicles never pile up at the endpoint.
fn sample_lane_local_at_distance(
    state: &AppState,
    geom: &[[f64; 3]],
    dist_m: f32,
) -> Option<(Vec3, f32)> {
    if geom.len() < 2 {
        return None;
    }
    let pts: Vec<Vec3> = geom
        .iter()
        .map(|p| Vec3::from_array(state.geo_anchor.lng_lat_alt_to_local(p[0], p[1], p[2])))
        .collect();
    let mut seg_lens = Vec::with_capacity(pts.len() - 1);
    let mut total_len = 0.0_f32;
    for w in pts.windows(2) {
        let l = Vec2::new(w[1].x - w[0].x, w[1].z - w[0].z).length().max(0.01);
        seg_lens.push(l);
        total_len += l;
    }
    if total_len <= 0.01 {
        return None;
    }
    if dist_m > total_len {
        let p0 = pts[pts.len() - 2];
        let p1 = pts[pts.len() - 1];
        let seg = p1 - p0;
        let len = Vec2::new(seg.x, seg.z).length().max(0.01);
        let dir = Vec3::new(seg.x / len, 0.0, seg.z / len);
        let pos = p1 + dir * (dist_m - total_len);
        let yaw_deg = dir.x.atan2(dir.z).to_degrees();
        return Some((pos, yaw_deg));
    }
    let target = dist_m.max(0.0);
    let mut acc = 0.0_f32;
    for (idx, &seg_len) in seg_lens.iter().enumerate() {
        if acc + seg_len >= target || idx == seg_lens.len() - 1 {
            let t = ((target - acc) / seg_len).clamp(0.0, 1.0);
            let p0 = pts[idx];
            let p1 = pts[idx + 1];
            let pos = p0.lerp(p1, t);
            let seg = p1 - p0;
            let yaw_deg = seg.x.atan2(seg.z).to_degrees();
            return Some((pos, yaw_deg));
        }
        acc += seg_len;
    }
    None
}

/// Resolves up to 2 on-map preview poses placed either Front-to-Back or Side-by-Side
/// using real measured 3D mesh extents (`traffic_model_unit_dims`) + user `traffic_preview_gap_m`
/// so vehicles never overlap regardless of scale!
pub fn resolve_traffic_scale_preview_poses(state: &AppState) -> Vec<TrafficScalePreviewPose> {
    let Some(ref preview) = state.traffic_scale_preview else {
        return Vec::new();
    };
    if state.selected != SelectedEntity::Anim(preview.anim_id) || preview.pool_indices.is_empty() {
        return Vec::new();
    }
    let Some(anim) = state.anims.iter().find(|a| {
        a.id == preview.anim_id
            && (is_traffic_flow_or_signal(a)
                || is_traffic_queue_anim(a)
                || is_traffic_diversion_anim(a)
                || is_traffic_staging_anim(a)
                || is_traffic_gate_anim(a)
                || is_traffic_boarding_anim(a)
                || is_traffic_port_anim(a)
                || is_traffic_corridor_anim(a))
    }) else {
        return Vec::new();
    };
    let (lane_geom, vehicle_pool, lane_w, side_sign): (
        Vec<[f64; 3]>,
        Vec<twg_shared::traffic_anim::TrafficVehicleEntry>,
        f32,
        f32,
    ) = if is_traffic_port_anim(anim) {
        let cfg = parse_traffic_port_config(anim);
        let Some(geom) = cfg.all_geoms().first().map(|g| g.to_vec()) else {
            return Vec::new();
        };
        (geom, cfg.vehicle_pool, 3.6_f32, 1.0_f32)
    } else if is_traffic_corridor_anim(anim) {
        let cfg = parse_traffic_corridor_config(anim);
        let Some(lane) = cfg
            .lanes
            .iter()
            .find(|l| l.enabled && l.geom.len() >= 2)
            .or_else(|| cfg.lanes.iter().find(|l| l.geom.len() >= 2))
        else {
            return Vec::new();
        };
        (
            lane.geom.clone(),
            cfg.vehicle_pool,
            (cfg.overtake_offset_m as f32).clamp(2.4, 6.0),
            cfg.overtake_side.lateral_sign() as f32,
        )
    } else if is_traffic_boarding_anim(anim) {
        let cfg = parse_traffic_boarding_config(anim);
        let Some(geom) = cfg.first_valid_geom() else {
            return Vec::new();
        };
        (geom, cfg.vehicle_pool, 3.6_f32, 1.0_f32)
    } else if is_traffic_gate_anim(anim) {
        let cfg = parse_traffic_gate_config(anim);
        let Some(geom) = cfg.first_valid_geom() else {
            return Vec::new();
        };
        (geom, cfg.vehicle_pool, 3.6_f32, 1.0_f32)
    } else if is_traffic_staging_anim(anim) {
        let cfg = parse_traffic_staging_config(anim);
        let Some(geom) = cfg.first_valid_geom() else {
            return Vec::new();
        };
        (geom, cfg.vehicle_pool, 3.6_f32, 1.0_f32)
    } else if is_traffic_diversion_anim(anim) {
        let cfg = parse_traffic_diversion_config(anim);
        let Some(cor) = cfg
            .corridors
            .iter()
            .find(|c| c.enabled && c.approach_geom.len() >= 2)
            .or_else(|| cfg.corridors.iter().find(|c| c.approach_geom.len() >= 2))
        else {
            return Vec::new();
        };
        (cor.approach_geom.clone(), cfg.vehicle_pool, 3.6_f32, 1.0_f32)
    } else if is_traffic_queue_anim(anim) {
        let cfg = parse_traffic_queue_config(anim);
        let Some(cor) = cfg
            .corridors
            .iter()
            .find(|c| c.enabled && c.queue_geom.len() >= 2)
            .or_else(|| cfg.corridors.iter().find(|c| c.queue_geom.len() >= 2))
        else {
            return Vec::new();
        };
        (cor.queue_geom.clone(), cfg.vehicle_pool, 3.6_f32, 1.0_f32)
    } else {
        let cfg = parse_traffic_anim_config(anim);
        let Some(lane) = cfg
            .lanes
            .iter()
            .find(|l| l.enabled && l.geom.len() >= 2)
            .or_else(|| cfg.lanes.iter().find(|l| l.geom.len() >= 2))
        else {
            return Vec::new();
        };
        (
            lane.geom.clone(),
            cfg.vehicle_pool,
            cfg.lane_width_m as f32,
            cfg.overtake_side.lateral_sign() as f32,
        )
    };

    let valid_indices: Vec<usize> = preview
        .pool_indices
        .iter()
        .copied()
        .filter(|&i| i < vehicle_pool.len())
        .take(2)
        .collect();
    if valid_indices.is_empty() {
        return Vec::new();
    }

    let gap_m = (state.traffic_preview_gap_m as f32).clamp(0.0, 50.0);

    // Resolve actual 3D width & length for each preview slot (fallback to configured length if still loading)
    let dims: Vec<(f32, f32)> = valid_indices
        .iter()
        .map(|&pi| {
            let e = &vehicle_pool[pi];
            if let Some([mw, _mh, ml]) =
                measured_vehicle_scaled_dims(state, &e.model_path, e.scale as f32, e.rot_y_offset_deg)
            {
                (mw.max(0.8), ml.max(1.2))
            } else {
                ((lane_w * 0.65).clamp(1.6, 3.2), (e.length_m as f32).max(1.5))
            }
        })
        .collect();

    // Compute longitudinal distance `s` and lateral offset `lat` for each slot
    let placements: Vec<(f32, f32)> = if valid_indices.len() == 1 {
        vec![(8.0, 0.0)]
    } else {
        let (w0, l0) = dims[0];
        let (w1, l1) = dims[1];
        match state.traffic_preview_layout {
            TrafficPreviewLayout::FrontBack => {
                // Slot 0 ahead, Slot 1 directly behind with exact clear bumper-to-bumper `gap_m`!
                let spacing = 0.5 * (l0 + l1) + gap_m;
                let s_back = (0.5 * l1 + 3.0).max(5.0);
                let s_front = s_back + spacing;
                vec![(s_front, 0.0), (s_back, 0.0)]
            }
            TrafficPreviewLayout::SideBySide => {
                // Both aligned longitudinally at the same `s`, separated cleanly left/right by `gap_m`!
                let s = (0.5 * l0.max(l1) + 4.0).max(8.0);
                let lat_spacing = 0.5 * (w0 + w1) + gap_m;
                vec![(s, 0.0), (s, side_sign * lat_spacing)]
            }
        }
    };

    let mut out = Vec::with_capacity(valid_indices.len());
    for (slot_i, &pool_idx) in valid_indices.iter().enumerate() {
        let entry = &vehicle_pool[pool_idx];
        let (dist_s, lat_off) = placements[slot_i];
        let Some((base_pos, road_yaw_deg)) =
            sample_lane_local_at_distance(state, &lane_geom, dist_s)
        else {
            continue;
        };
        let yaw_rad = road_yaw_deg.to_radians();
        let fwd = Vec3::new(yaw_rad.sin(), 0.0, yaw_rad.cos());
        let right = Vec3::new(-fwd.z, 0.0, fwd.x);
        let world_pos = base_pos + right * lat_off;

        let (lng, lat, alt) = state
            .geo_anchor
            .local_to_lng_lat_alt([world_pos.x, world_pos.y, world_pos.z]);
        let model_yaw_deg = road_yaw_deg + entry.rot_y_offset_deg as f32;
        let (vis_w, vis_l) = dims[slot_i];
        out.push(TrafficScalePreviewPose {
            anim_id: preview.anim_id,
            pool_idx,
            is_active_gizmo: pool_idx == preview.active_gizmo_pool_idx,
            model_path: entry.model_path.clone(),
            world_pos,
            lng,
            lat,
            alt,
            road_yaw_deg,
            model_yaw_deg,
            scale: entry.scale as f32,
            visual_width_m: vis_w,
            visual_length_m: vis_l,
        });
    }
    out
}

/// Resolves the single preview pose that currently owns the interactive 3D Scale Gizmo.
pub fn resolve_active_traffic_scale_gizmo_pose(
    state: &AppState,
) -> Option<TrafficScalePreviewPose> {
    let poses = resolve_traffic_scale_preview_poses(state);
    poses
        .iter()
        .find(|p| p.is_active_gizmo)
        .cloned()
        .or_else(|| poses.into_iter().next())
}

/// World pose of a selected 3D Traffic Light currently owning the Move/Rotate/Scale Gizmo.
#[derive(Debug, Clone)]
pub struct TrafficLightGizmoPose {
    pub anim_id: Uuid,
    pub light_id: Uuid,
    pub world_pos: Vec3,
    pub lng: f64,
    pub lat: f64,
    pub alt: f64,
    pub rot_deg: [f64; 3],
    pub scale: [f64; 3],
}

/// Resolves the currently selected 3D Traffic Light for interactive Move / Rotate / Scale Gizmo editing.
pub fn resolve_active_traffic_light_gizmo_pose(state: &AppState) -> Option<TrafficLightGizmoPose> {
    let (anim_id, light_id) = state.selected_traffic_light?;
    if state.selected != SelectedEntity::Anim(anim_id)
        || state.locked_entity_ids.contains(&anim_id)
        || state.hidden_entity_ids.contains(&anim_id)
    {
        return None;
    }
    let anim = state
        .anims
        .iter()
        .find(|a| a.id == anim_id && is_traffic_signal_anim(a))?;
    let cfg = parse_traffic_anim_config(anim);
    let tl = cfg.traffic_lights.iter().find(|l| l.id == light_id)?;
    let world_pos = Vec3::from_array(state.geo_anchor.lng_lat_alt_to_local(
        tl.pos_lnglat[0],
        tl.pos_lnglat[1],
        tl.pos_lnglat[2],
    ));
    Some(TrafficLightGizmoPose {
        anim_id,
        light_id,
        world_pos,
        lng: tl.pos_lnglat[0],
        lat: tl.pos_lnglat[1],
        alt: tl.pos_lnglat[2],
        rot_deg: tl.rot_deg,
        scale: tl.scale,
    })
}

fn dist_pt_seg_2d(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let lsq = ab.length_squared();
    if lsq < 1e-5 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / lsq).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

/// Screen-space hit-test against all visible, unlocked 3D Traffic Light poles on the map.
pub fn hit_test_traffic_light(
    cursor_px: Vec2,
    state: &AppState,
    camera: &Camera,
    cam_gtf: &GlobalTransform,
) -> Option<(Uuid, Uuid)> {
    let mut best: Option<((Uuid, Uuid), f32)> = None;
    for anim in &state.anims {
        if !is_traffic_signal_anim(anim)
            || state.hidden_entity_ids.contains(&anim.id)
            || state.locked_entity_ids.contains(&anim.id)
        {
            continue;
        }
        let cfg = parse_traffic_anim_config(anim);
        for tl in &cfg.traffic_lights {
            let base = Vec3::from_array(state.geo_anchor.lng_lat_alt_to_local(
                tl.pos_lnglat[0],
                tl.pos_lnglat[1],
                tl.pos_lnglat[2],
            ));
            let rot = Quat::from_euler(
                EulerRot::YXZ,
                (tl.rot_deg[1] as f32).to_radians(),
                (tl.rot_deg[0] as f32).to_radians(),
                (tl.rot_deg[2] as f32).to_radians(),
            );
            let top = base + rot * Vec3::new(0.0, 5.6 * (tl.scale[1] as f32).max(0.25), 0.0);
            let Ok(a2) = camera.world_to_viewport(cam_gtf, base) else {
                continue;
            };
            let b2 = camera.world_to_viewport(cam_gtf, top).unwrap_or(a2);
            let d = dist_pt_seg_2d(cursor_px, a2, b2);
            if d <= 16.0 && best.is_none_or(|cur| d < cur.1) {
                best = Some(((anim.id, tl.id), d));
            }
        }
    }
    best.map(|(ids, _)| ids)
}

/// World pose of a selected 3D Gate Ticket Boom Barrier currently owning the Scale Gizmo.
#[derive(Debug, Clone)]
pub struct GateBarrierGizmoPose {
    pub anim_id: Uuid,
    pub booth_id: Uuid,
    pub world_pos: Vec3,
    pub lng: f64,
    pub lat: f64,
    pub alt: f64,
    pub yaw_deg: f32,
    pub scale: f32,
}

/// Resolves the active 3D Gate Ticket Boom Barrier pose (for `traffic_gate` and `traffic_port`)
/// when the user selects a gate barrier or activates the Scale tool (`ToolMode::ScaleMarker`).
pub fn resolve_active_gate_barrier_gizmo_pose(state: &AppState) -> Option<GateBarrierGizmoPose> {
    let SelectedEntity::Anim(anim_id) = state.selected else {
        return None;
    };
    if state.locked_entity_ids.contains(&anim_id)
        || state.hidden_entity_ids.contains(&anim_id)
        || state.traffic_scale_preview.is_some()
    {
        return None;
    }
    let explicit_booth_id = state
        .selected_gate_barrier
        .filter(|(aid, _)| *aid == anim_id)
        .map(|(_, bid)| bid);
    let show_for_scale_tool = state.tool_mode == crate::state::ToolMode::ScaleMarker;
    if explicit_booth_id.is_none() && !show_for_scale_tool {
        return None;
    }

    let anim = state
        .anims
        .iter()
        .find(|a| a.id == anim_id && (is_traffic_gate_anim(a) || is_traffic_port_anim(a)))?;

    let poses = if is_traffic_gate_anim(anim) {
        let cfg = parse_traffic_gate_config(anim);
        resolve_idle_gate_barrier_poses(&cfg, state.geo_anchor)
    } else {
        let cfg = parse_traffic_port_config(anim);
        TrafficPortRuntime::sample_static_barrier_preview(&cfg, state.geo_anchor)
    };
    let bp = explicit_booth_id
        .and_then(|bid| poses.iter().find(|p| p.booth_id == bid))
        .or_else(|| poses.first())?;

    let world_pos = Vec3::from_array(bp.stop_center);
    let (lng, lat, alt) = state
        .geo_anchor
        .local_to_lng_lat_alt([world_pos.x, world_pos.y, world_pos.z]);
    Some(GateBarrierGizmoPose {
        anim_id,
        booth_id: bp.booth_id,
        world_pos,
        lng,
        lat,
        alt,
        yaw_deg: bp.yaw_deg,
        scale: bp.scale.clamp(0.05, 20.0),
    })
}

/// Screen-space hit-test against all visible, unlocked 3D Gate Ticket Boom Barriers on the map
/// (supports both `traffic_gate` Toll/Port gates and `traffic_port` Plaza Gate Tiket).
pub fn hit_test_gate_barrier(
    cursor_px: Vec2,
    state: &AppState,
    camera: &Camera,
    cam_gtf: &GlobalTransform,
) -> Option<(Uuid, Uuid)> {
    let mut best: Option<((Uuid, Uuid), f32)> = None;
    for anim in &state.anims {
        if (!is_traffic_gate_anim(anim) && !is_traffic_port_anim(anim))
            || state.hidden_entity_ids.contains(&anim.id)
            || state.locked_entity_ids.contains(&anim.id)
        {
            continue;
        }
        let poses = if is_traffic_gate_anim(anim) {
            let cfg = parse_traffic_gate_config(anim);
            resolve_idle_gate_barrier_poses(&cfg, state.geo_anchor)
        } else {
            let cfg = parse_traffic_port_config(anim);
            TrafficPortRuntime::sample_static_barrier_preview(&cfg, state.geo_anchor)
        };
        for bp in poses {
            let sc = bp.scale.clamp(0.05, 20.0);
            let cab = Vec3::from_array(bp.cabinet_pos);
            let rot = Quat::from_rotation_y(bp.yaw_deg.to_radians());
            let cab_top = cab + Vec3::Y * (1.85 * sc).max(0.45);
            let arm_start = cab + Vec3::Y * (1.02 * sc);
            let arm_end = arm_start + rot * Vec3::X * bp.arm_length_m.max(0.25);

            let mut d = f32::MAX;
            if let Ok(a2) = camera.world_to_viewport(cam_gtf, cab) {
                let b2 = camera.world_to_viewport(cam_gtf, cab_top).unwrap_or(a2);
                d = d.min(dist_pt_seg_2d(cursor_px, a2, b2));
            }
            if let (Ok(s2), Ok(e2)) = (
                camera.world_to_viewport(cam_gtf, arm_start),
                camera.world_to_viewport(cam_gtf, arm_end),
            ) {
                d = d.min(dist_pt_seg_2d(cursor_px, s2, e2));
            }
            if bp.style == GateBarrierStyle::WithRoofAndBooth {
                // Also hit-test the overhead canopy beam and ticket booth box!
                let roof_l = cab + rot * Vec3::new(-1.5 * sc, 4.72 * sc, -0.55 * sc);
                let roof_r =
                    cab + rot * Vec3::new(bp.arm_length_m + 0.5 * sc, 4.72 * sc, -0.55 * sc);
                if let (Ok(rl2), Ok(rr2)) = (
                    camera.world_to_viewport(cam_gtf, roof_l),
                    camera.world_to_viewport(cam_gtf, roof_r),
                ) {
                    d = d.min(dist_pt_seg_2d(cursor_px, rl2, rr2));
                }
                let booth_base = cab + rot * Vec3::new(-0.92 * sc, 0.2 * sc, -0.85 * sc);
                let booth_top = cab + rot * Vec3::new(-0.92 * sc, 2.3 * sc, -0.85 * sc);
                if let (Ok(bb2), Ok(bt2)) = (
                    camera.world_to_viewport(cam_gtf, booth_base),
                    camera.world_to_viewport(cam_gtf, booth_top),
                ) {
                    d = d.min(dist_pt_seg_2d(cursor_px, bb2, bt2));
                }
            }
            if d <= 16.0 && best.is_none_or(|cur| d < cur.1) {
                best = Some(((anim.id, bp.booth_id), d));
            }
        }
    }
    best.map(|(ids, _)| ids)
}

#[derive(Component)]
pub struct TrafficVehicleEntity;

#[derive(Component)]
pub struct TrafficLightVisualEntity;

#[derive(Component)]
pub struct TrafficLightLampPart;

struct TrafficLightAssets {
    base_mesh: Handle<Mesh>,
    collar_mesh: Handle<Mesh>,
    pole_mesh: Handle<Mesh>,
    housing_mesh: Handle<Mesh>,
    cap_mesh: Handle<Mesh>,
    visor_mesh: Handle<Mesh>,
    lens_mesh: Handle<Mesh>,
    beacon_mesh: Handle<Mesh>,
    stop_line_mesh: Handle<Mesh>,
    pole_mat: Handle<StandardMaterial>,
    collar_mat: Handle<StandardMaterial>,
    housing_mat: Handle<StandardMaterial>,
    red_on: Handle<StandardMaterial>,
    red_off: Handle<StandardMaterial>,
    yellow_on: Handle<StandardMaterial>,
    yellow_off: Handle<StandardMaterial>,
    green_on: Handle<StandardMaterial>,
    green_off: Handle<StandardMaterial>,
    stop_line_mat: Handle<StandardMaterial>,
}

struct TrafficLightVisualSlot {
    root: Entity,
    red_lamp: Entity,
    yellow_lamp: Entity,
    green_lamp: Entity,
    beacon_lamp: Entity,
    stop_line: Entity,
    last_color: Option<TrafficLightColor>,
}

struct PooledVehicleSlot {
    entity: Entity,
    model_path: String,
    in_use_by: Option<(Uuid, u64)>,
}

struct ActiveTrafficSim {
    config_sig: u64,
    engine: TrafficSimEngine,
}

struct ActiveTrafficQueueSim {
    config_sig: u64,
    engine: TrafficQueueSimEngine,
}

struct ActiveTrafficDiversionSim {
    config_sig: u64,
    engine: TrafficDiversionSimEngine,
}

struct ActiveTrafficStagingSim {
    config_sig: u64,
    engine: TrafficStagingSimEngine,
}

struct ActiveTrafficGateSim {
    config_sig: u64,
    engine: TrafficGateSimEngine,
}

struct ActiveTrafficBoardingSim {
    config_sig: u64,
    engine: TrafficBoardingSimEngine,
}

struct ActiveTrafficLinkSim {
    config_sig: u64,
    engine: TrafficLinkSimEngine,
}

struct ActiveTrafficPortSim {
    config_sig: u64,
    applied_events: usize,
    engine: TrafficPortRuntime,
}

struct ActiveTrafficCorridorSim {
    config_sig: u64,
    engine: TrafficCorridorSimEngine,
}

/// Shared procedural 3D meshes & materials for animated `Gate Tiket` Boom Barriers (*Palang Pintu*).
struct GateBarrierAssets {
    plinth_mesh: Handle<Mesh>,
    cabinet_mesh: Handle<Mesh>,
    cap_mesh: Handle<Mesh>,
    lamp_post_mesh: Handle<Mesh>,
    lamp_orb_mesh: Handle<Mesh>,
    arm_seg_mesh: Handle<Mesh>,
    stop_line_mesh: Handle<Mesh>,
    // Canopy roof & ticket booth meshes (shown when `GateBarrierStyle::WithRoofAndBooth`)
    unit_cube_mesh: Handle<Mesh>,
    island_mesh: Handle<Mesh>,
    booth_body_mesh: Handle<Mesh>,
    booth_stripe_mesh: Handle<Mesh>,
    booth_glass_mesh: Handle<Mesh>,
    booth_counter_mesh: Handle<Mesh>,
    booth_roof_mesh: Handle<Mesh>,
    booth_mullion_mesh: Handle<Mesh>,
    pillar_mesh: Handle<Mesh>,
    pillar_foot_mesh: Handle<Mesh>,
    sign_box_mesh: Handle<Mesh>,
    sign_lamp_mesh: Handle<Mesh>,
    // Materials
    cabinet_mat: Handle<StandardMaterial>,
    dark_mat: Handle<StandardMaterial>,
    stripe_red_mat: Handle<StandardMaterial>,
    stripe_white_mat: Handle<StandardMaterial>,
    stop_line_mat: Handle<StandardMaterial>,
    concrete_mat: Handle<StandardMaterial>,
    booth_body_mat: Handle<StandardMaterial>,
    booth_glass_mat: Handle<StandardMaterial>,
    canopy_roof_mat: Handle<StandardMaterial>,
    canopy_fascia_mat: Handle<StandardMaterial>,
}

struct GateBarrierVisualSlot {
    root: Entity,
    arm_pivot: Entity,
    lamp_orb: Entity,
    stop_line: Entity,
    canopy_root: Entity,
    left_pillar: Entity,
    canopy_roof: Entity,
    canopy_fascia: Entity,
    canopy_sign: Entity,
    canopy_sign_lamp: Entity,
    last_color: Option<TrafficLightColor>,
}

/// Reusable Bevy entity & scene-handle pool for all active Traffic simulations
/// (`traffic_flow`, `traffic_queue`, `traffic_gridlock`, `traffic_manual`, `traffic_diversion`, `traffic_staging`, `traffic_gate`).
/// Vehicles recycle idle `Entity` slots (`Visibility::Hidden` <-> `Visible`) instead of
/// spawning/despawning glTF hierarchies every cycle, keeping frame times smooth.
#[derive(Resource, Default)]
pub struct TrafficVisualPool {
    sims: HashMap<Uuid, ActiveTrafficSim>,
    queue_sims: HashMap<Uuid, ActiveTrafficQueueSim>,
    diversion_sims: HashMap<Uuid, ActiveTrafficDiversionSim>,
    staging_sims: HashMap<Uuid, ActiveTrafficStagingSim>,
    gate_sims: HashMap<Uuid, ActiveTrafficGateSim>,
    boarding_sims: HashMap<Uuid, ActiveTrafficBoardingSim>,
    link_sims: HashMap<Uuid, ActiveTrafficLinkSim>,
    port_sims: HashMap<Uuid, ActiveTrafficPortSim>,
    corridor_sims: HashMap<Uuid, ActiveTrafficCorridorSim>,
    scene_handles: HashMap<String, Handle<WorldAsset>>,
    fallback_body_mesh: Option<Handle<Mesh>>,
    fallback_cabin_mesh: Option<Handle<Mesh>>,
    fallback_mat: Option<Handle<StandardMaterial>>,
    slots: Vec<PooledVehicleSlot>,
    light_assets: Option<TrafficLightAssets>,
    light_slots: HashMap<(Uuid, Uuid), TrafficLightVisualSlot>,
    barrier_assets: Option<GateBarrierAssets>,
    barrier_slots: HashMap<(Uuid, Uuid), GateBarrierVisualSlot>,
}

impl TrafficVisualPool {
    fn get_or_load_scene(
        &mut self,
        model_path: &str,
        asset_server: &AssetServer,
    ) -> Handle<WorldAsset> {
        self.scene_handles
            .entry(model_path.to_string())
            .or_insert_with(|| {
                asset_server.load(GltfAssetLabel::Scene(0).from_asset(model_path.to_string()))
            })
            .clone()
    }

    fn ensure_fallback_assets(
        &mut self,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) -> (Handle<Mesh>, Handle<Mesh>, Handle<StandardMaterial>) {
        let body = self
            .fallback_body_mesh
            .get_or_insert_with(|| meshes.add(Cuboid::new(1.85, 0.9, 4.2)))
            .clone();
        let cabin = self
            .fallback_cabin_mesh
            .get_or_insert_with(|| meshes.add(Cuboid::new(1.55, 0.65, 2.1)))
            .clone();
        let mat = self
            .fallback_mat
            .get_or_insert_with(|| {
                materials.add(StandardMaterial {
                    base_color: Color::srgb(0.22, 0.62, 0.94),
                    metallic: 0.3,
                    perceptual_roughness: 0.45,
                    ..default()
                })
            })
            .clone();
        (body, cabin, mat)
    }

    fn spawn_pooled_slot(
        &mut self,
        commands: &mut Commands,
        asset_server: &AssetServer,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        state: &AppState,
        model_path: &str,
    ) -> usize {
        let has_glb = !model_path.is_empty()
            && (state.available_model_paths.contains(model_path)
                || state.assets_root.join(model_path).exists());

        let parent = commands
            .spawn((
                Transform::default(),
                Visibility::Hidden,
                TrafficVehicleEntity,
            ))
            .id();

        if has_glb {
            let scene_handle = self.get_or_load_scene(model_path, asset_server);
            let child = commands
                .spawn((
                    WorldAssetRoot(scene_handle),
                    Transform::IDENTITY,
                    Visibility::Inherited,
                ))
                .id();
            commands.entity(parent).add_child(child);
        } else {
            let (body, cabin, mat) = self.ensure_fallback_assets(meshes, materials);
            commands.entity(parent).with_children(|child| {
                child.spawn((
                    Mesh3d(body),
                    MeshMaterial3d(mat.clone()),
                    Transform::from_xyz(0.0, 0.55, 0.0),
                ));
                child.spawn((
                    Mesh3d(cabin),
                    MeshMaterial3d(mat),
                    Transform::from_xyz(0.0, 1.25, -0.25),
                ));
            });
        }

        let idx = self.slots.len();
        self.slots.push(PooledVehicleSlot {
            entity: parent,
            model_path: model_path.to_string(),
            in_use_by: None,
        });
        idx
    }

    fn ensure_light_assets(
        &mut self,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        if self.light_assets.is_some() {
            return;
        }
        self.light_assets = Some(TrafficLightAssets {
            base_mesh: meshes.add(Cylinder::new(0.28, 0.30)),
            collar_mesh: meshes.add(Cylinder::new(0.145, 0.72)),
            pole_mesh: meshes.add(Cylinder::new(0.11, 4.45)),
            housing_mesh: meshes.add(Cuboid::new(0.62, 1.72, 0.44)),
            cap_mesh: meshes.add(Cuboid::new(0.68, 0.08, 0.50)),
            visor_mesh: meshes.add(Cuboid::new(0.46, 0.055, 0.28)),
            lens_mesh: meshes.add(Sphere::new(0.175)),
            beacon_mesh: meshes.add(Sphere::new(0.20)),
            stop_line_mesh: meshes.add(Cuboid::new(1.0, 0.05, 0.42)),
            pole_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.22, 0.25, 0.30),
                metallic: 0.65,
                perceptual_roughness: 0.38,
                ..default()
            }),
            collar_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.96, 0.76, 0.12),
                metallic: 0.15,
                perceptual_roughness: 0.45,
                ..default()
            }),
            housing_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.08, 0.09, 0.12),
                metallic: 0.3,
                perceptual_roughness: 0.55,
                ..default()
            }),
            red_on: materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.18, 0.14),
                emissive: LinearRgba::rgb(9.5, 0.45, 0.28),
                perceptual_roughness: 0.2,
                ..default()
            }),
            red_off: materials.add(StandardMaterial {
                base_color: Color::srgb(0.22, 0.05, 0.05),
                perceptual_roughness: 0.6,
                ..default()
            }),
            yellow_on: materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.84, 0.12),
                emissive: LinearRgba::rgb(9.0, 6.2, 0.25),
                perceptual_roughness: 0.2,
                ..default()
            }),
            yellow_off: materials.add(StandardMaterial {
                base_color: Color::srgb(0.22, 0.17, 0.04),
                perceptual_roughness: 0.6,
                ..default()
            }),
            green_on: materials.add(StandardMaterial {
                base_color: Color::srgb(0.14, 1.0, 0.36),
                emissive: LinearRgba::rgb(0.32, 9.2, 1.5),
                perceptual_roughness: 0.2,
                ..default()
            }),
            green_off: materials.add(StandardMaterial {
                base_color: Color::srgb(0.04, 0.19, 0.07),
                perceptual_roughness: 0.6,
                ..default()
            }),
            stop_line_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.96, 0.97, 0.99),
                emissive: LinearRgba::rgb(0.42, 0.44, 0.48),
                perceptual_roughness: 0.85,
                ..default()
            }),
        });
    }

    fn spawn_traffic_light_slot(
        &mut self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        key: (Uuid, Uuid),
    ) {
        self.ensure_light_assets(meshes, materials);
        let a = self.light_assets.as_ref().unwrap();

        let root = commands
            .spawn((
                Transform::default(),
                Visibility::Visible,
                TrafficLightVisualEntity,
            ))
            .id();

        let mut red_lamp = Entity::PLACEHOLDER;
        let mut yellow_lamp = Entity::PLACEHOLDER;
        let mut green_lamp = Entity::PLACEHOLDER;
        let mut beacon_lamp = Entity::PLACEHOLDER;

        commands.entity(root).with_children(|child| {
            // Base plinth
            child.spawn((
                Mesh3d(a.base_mesh.clone()),
                MeshMaterial3d(a.pole_mat.clone()),
                Transform::from_xyz(0.0, 0.15, 0.0),
            ));
            // Yellow reflective collar near pole base
            child.spawn((
                Mesh3d(a.collar_mesh.clone()),
                MeshMaterial3d(a.collar_mat.clone()),
                Transform::from_xyz(0.0, 0.72, 0.0),
            ));
            // Main upright pole
            child.spawn((
                Mesh3d(a.pole_mesh.clone()),
                MeshMaterial3d(a.pole_mat.clone()),
                Transform::from_xyz(0.0, 2.40, 0.0),
            ));
            // Signal head housing box
            child.spawn((
                Mesh3d(a.housing_mesh.clone()),
                MeshMaterial3d(a.housing_mat.clone()),
                Transform::from_xyz(0.0, 4.46, 0.06),
            ));
            // Top cap trim
            child.spawn((
                Mesh3d(a.cap_mesh.clone()),
                MeshMaterial3d(a.collar_mat.clone()),
                Transform::from_xyz(0.0, 5.36, 0.08),
            ));
            // 3 Visors above Red / Yellow / Green lenses (facing local +Z)
            for vy in [5.14_f32, 4.64, 4.14] {
                child.spawn((
                    Mesh3d(a.visor_mesh.clone()),
                    MeshMaterial3d(a.housing_mat.clone()),
                    Transform::from_xyz(0.0, vy, 0.34),
                ));
            }
            // Red lens (top)
            red_lamp = child
                .spawn((
                    Mesh3d(a.lens_mesh.clone()),
                    MeshMaterial3d(a.red_on.clone()),
                    Transform::from_xyz(0.0, 4.96, 0.25).with_scale(Vec3::new(1.0, 1.0, 0.45)),
                    TrafficLightLampPart,
                ))
                .id();
            // Yellow lens (middle)
            yellow_lamp = child
                .spawn((
                    Mesh3d(a.lens_mesh.clone()),
                    MeshMaterial3d(a.yellow_off.clone()),
                    Transform::from_xyz(0.0, 4.46, 0.25).with_scale(Vec3::new(1.0, 1.0, 0.45)),
                    TrafficLightLampPart,
                ))
                .id();
            // Green lens (bottom)
            green_lamp = child
                .spawn((
                    Mesh3d(a.lens_mesh.clone()),
                    MeshMaterial3d(a.green_off.clone()),
                    Transform::from_xyz(0.0, 3.96, 0.25).with_scale(Vec3::new(1.0, 1.0, 0.45)),
                    TrafficLightLampPart,
                ))
                .id();
            // 360-degree top beacon orb for high-angle / top-down tactical visibility
            beacon_lamp = child
                .spawn((
                    Mesh3d(a.beacon_mesh.clone()),
                    MeshMaterial3d(a.red_on.clone()),
                    Transform::from_xyz(0.0, 5.62, 0.06),
                    TrafficLightLampPart,
                ))
                .id();
        });

        let stop_line = commands
            .spawn((
                Mesh3d(a.stop_line_mesh.clone()),
                MeshMaterial3d(a.stop_line_mat.clone()),
                Transform::default(),
                Visibility::Visible,
                TrafficLightVisualEntity,
            ))
            .id();

        self.light_slots.insert(
            key,
            TrafficLightVisualSlot {
                root,
                red_lamp,
                yellow_lamp,
                green_lamp,
                beacon_lamp,
                stop_line,
                last_color: None,
            },
        );
    }

    fn clear_all_traffic_lights(&mut self, commands: &mut Commands) {
        for (_, slot) in self.light_slots.drain() {
            commands.entity(slot.root).despawn();
            commands.entity(slot.stop_line).despawn();
        }
    }

    fn ensure_barrier_assets(
        &mut self,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
    ) {
        self.ensure_light_assets(meshes, materials);
        if self.barrier_assets.is_some() {
            return;
        }
        let seg_w = 1.0_f32 / 6.0;
        self.barrier_assets = Some(GateBarrierAssets {
            plinth_mesh: meshes.add(Cuboid::new(0.48, 0.16, 0.48)),
            cabinet_mesh: meshes.add(Cuboid::new(0.38, 1.06, 0.36)),
            cap_mesh: meshes.add(Cuboid::new(0.44, 0.08, 0.42)),
            lamp_post_mesh: meshes.add(Cylinder::new(0.05, 0.34)),
            lamp_orb_mesh: meshes.add(Sphere::new(0.18)),
            arm_seg_mesh: meshes.add(Cuboid::new(seg_w, 0.11, 0.075)),
            stop_line_mesh: meshes.add(Cuboid::new(1.0, 0.05, 0.36)),
            unit_cube_mesh: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
            island_mesh: meshes.add(Cuboid::new(1.68, 0.20, 3.10)),
            booth_body_mesh: meshes.add(Cuboid::new(1.30, 1.04, 1.92)),
            booth_stripe_mesh: meshes.add(Cuboid::new(1.36, 0.10, 1.98)),
            booth_glass_mesh: meshes.add(Cuboid::new(1.24, 0.94, 1.84)),
            booth_counter_mesh: meshes.add(Cuboid::new(0.22, 0.08, 0.96)),
            booth_roof_mesh: meshes.add(Cuboid::new(1.44, 0.16, 2.08)),
            booth_mullion_mesh: meshes.add(Cuboid::new(0.08, 0.98, 0.08)),
            pillar_mesh: meshes.add(Cuboid::new(0.34, 4.55, 0.38)),
            pillar_foot_mesh: meshes.add(Cuboid::new(0.62, 0.20, 0.72)),
            sign_box_mesh: meshes.add(Cuboid::new(1.40, 0.38, 0.16)),
            sign_lamp_mesh: meshes.add(Cuboid::new(1.16, 0.14, 0.19)),
            cabinet_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.96, 0.68, 0.10),
                metallic: 0.25,
                perceptual_roughness: 0.40,
                ..default()
            }),
            dark_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.14, 0.17, 0.22),
                metallic: 0.55,
                perceptual_roughness: 0.45,
                ..default()
            }),
            stripe_red_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.95, 0.16, 0.16),
                emissive: LinearRgba::rgb(0.35, 0.04, 0.04),
                perceptual_roughness: 0.35,
                ..default()
            }),
            stripe_white_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.98, 0.98, 0.99),
                emissive: LinearRgba::rgb(0.28, 0.28, 0.30),
                perceptual_roughness: 0.35,
                ..default()
            }),
            stop_line_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.96, 0.97, 0.99),
                emissive: LinearRgba::rgb(0.38, 0.40, 0.45),
                perceptual_roughness: 0.85,
                ..default()
            }),
            concrete_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.56, 0.59, 0.64),
                metallic: 0.05,
                perceptual_roughness: 0.88,
                ..default()
            }),
            booth_body_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.11, 0.26, 0.44),
                metallic: 0.22,
                perceptual_roughness: 0.42,
                ..default()
            }),
            booth_glass_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.24, 0.62, 0.84),
                emissive: LinearRgba::rgb(0.05, 0.16, 0.24),
                metallic: 0.65,
                perceptual_roughness: 0.14,
                ..default()
            }),
            canopy_roof_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.91, 0.94, 0.97),
                metallic: 0.20,
                perceptual_roughness: 0.38,
                ..default()
            }),
            canopy_fascia_mat: materials.add(StandardMaterial {
                base_color: Color::srgb(0.04, 0.48, 0.76),
                emissive: LinearRgba::rgb(0.02, 0.12, 0.22),
                metallic: 0.28,
                perceptual_roughness: 0.36,
                ..default()
            }),
        });
    }

    fn spawn_gate_barrier_slot(
        &mut self,
        commands: &mut Commands,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        key: (Uuid, Uuid),
    ) {
        self.ensure_barrier_assets(meshes, materials);
        let ba = self.barrier_assets.as_ref().unwrap();
        let la = self.light_assets.as_ref().unwrap();

        let root = commands
            .spawn((
                Transform::default(),
                Visibility::Visible,
                TrafficLightVisualEntity,
            ))
            .id();

        let mut arm_pivot = Entity::PLACEHOLDER;
        let mut lamp_orb = Entity::PLACEHOLDER;
        let mut canopy_root = Entity::PLACEHOLDER;
        let mut left_pillar = Entity::PLACEHOLDER;
        let mut canopy_roof = Entity::PLACEHOLDER;
        let mut canopy_fascia = Entity::PLACEHOLDER;
        let mut canopy_sign = Entity::PLACEHOLDER;
        let mut canopy_sign_lamp = Entity::PLACEHOLDER;
        let seg_w = 1.0_f32 / 6.0;

        commands.entity(root).with_children(|child| {
            // Base plinth
            child.spawn((
                Mesh3d(ba.plinth_mesh.clone()),
                MeshMaterial3d(ba.dark_mat.clone()),
                Transform::from_xyz(0.0, 0.08, 0.0),
            ));
            // Yellow barrier motor cabinet
            child.spawn((
                Mesh3d(ba.cabinet_mesh.clone()),
                MeshMaterial3d(ba.cabinet_mat.clone()),
                Transform::from_xyz(0.0, 0.69, 0.0),
            ));
            // Top cap
            child.spawn((
                Mesh3d(ba.cap_mesh.clone()),
                MeshMaterial3d(ba.dark_mat.clone()),
                Transform::from_xyz(0.0, 1.26, 0.0),
            ));
            // Status lamp post + glowing orb
            child.spawn((
                Mesh3d(ba.lamp_post_mesh.clone()),
                MeshMaterial3d(ba.dark_mat.clone()),
                Transform::from_xyz(0.0, 1.44, 0.0),
            ));
            lamp_orb = child
                .spawn((
                    Mesh3d(ba.lamp_orb_mesh.clone()),
                    MeshMaterial3d(la.green_on.clone()),
                    Transform::from_xyz(0.0, 1.72, 0.0),
                    TrafficLightLampPart,
                ))
                .id();

            // Animated boom arm pivot extending from local x = 0 toward +X (leftward across lane).
            // Rotating around +Z by +angle lifts the +X arm cleanly UPWARD (+Y)!
            arm_pivot = child
                .spawn((
                    Transform::from_xyz(0.0, 1.02, 0.0),
                    Visibility::Visible,
                    TrafficLightVisualEntity,
                ))
                .with_children(|arm| {
                    for k in 0..6 {
                        let mat = if k % 2 == 0 {
                            ba.stripe_red_mat.clone()
                        } else {
                            ba.stripe_white_mat.clone()
                        };
                        arm.spawn((
                            Mesh3d(ba.arm_seg_mesh.clone()),
                            MeshMaterial3d(mat),
                            Transform::from_xyz((k as f32 + 0.5) * seg_w, 0.0, 0.0),
                        ));
                    }
                })
                .id();

            // Optional 3D Canopy Roof + Ticket Booth Box (`GateBarrierStyle::WithRoofAndBooth`).
            // Hidden by default when `NoRoof` is selected; inherits root position/yaw/scale automatically.
            canopy_root = child
                .spawn((
                    Transform::default(),
                    Visibility::Hidden,
                    TrafficLightVisualEntity,
                ))
                .with_children(|canopy| {
                    // Raised concrete curb island supporting ticket booth & motor cabinet
                    canopy.spawn((
                        Mesh3d(ba.island_mesh.clone()),
                        MeshMaterial3d(ba.concrete_mat.clone()),
                        Transform::from_xyz(-0.78, 0.10, -0.58),
                    ));
                    // Ticket booth lower cabin wall (positioned cleanly outside right lane edge)
                    canopy.spawn((
                        Mesh3d(ba.booth_body_mesh.clone()),
                        MeshMaterial3d(ba.booth_body_mat.clone()),
                        Transform::from_xyz(-0.92, 0.72, -0.88),
                    ));
                    // Bright amber-yellow accent band at counter level
                    canopy.spawn((
                        Mesh3d(ba.booth_stripe_mesh.clone()),
                        MeshMaterial3d(ba.cabinet_mat.clone()),
                        Transform::from_xyz(-0.92, 1.24, -0.88),
                    ));
                    // Panoramic tinted glass booth cabin
                    canopy.spawn((
                        Mesh3d(ba.booth_glass_mesh.clone()),
                        MeshMaterial3d(ba.booth_glass_mat.clone()),
                        Transform::from_xyz(-0.92, 1.74, -0.88),
                    ));
                    // 4 dark corner window mullions around glass cabin
                    for (mx, mz) in [
                        (-1.53_f32, -1.79_f32),
                        (-0.31, -1.79),
                        (-1.53, 0.03),
                        (-0.31, 0.03),
                    ] {
                        canopy.spawn((
                            Mesh3d(ba.booth_mullion_mesh.clone()),
                            MeshMaterial3d(ba.dark_mat.clone()),
                            Transform::from_xyz(mx, 1.74, mz),
                        ));
                    }
                    // Service counter shelf facing driver (+X toward lane)
                    canopy.spawn((
                        Mesh3d(ba.booth_counter_mesh.clone()),
                        MeshMaterial3d(ba.stripe_white_mat.clone()),
                        Transform::from_xyz(-0.22, 1.26, -0.88),
                    ));
                    // Booth top cap cornice
                    canopy.spawn((
                        Mesh3d(ba.booth_roof_mesh.clone()),
                        MeshMaterial3d(ba.canopy_roof_mat.clone()),
                        Transform::from_xyz(-0.92, 2.29, -0.88),
                    ));

                    // Right structural canopy column (anchored behind the booth island)
                    canopy.spawn((
                        Mesh3d(ba.pillar_mesh.clone()),
                        MeshMaterial3d(ba.dark_mat.clone()),
                        Transform::from_xyz(-1.42, 2.38, -0.88),
                    ));

                    // Left structural canopy column + concrete footing (X updated dynamically for lane width)
                    left_pillar = canopy
                        .spawn((
                            Transform::from_xyz(3.70, 0.0, -0.88),
                            Visibility::Inherited,
                            TrafficLightVisualEntity,
                        ))
                        .with_children(|lp| {
                            lp.spawn((
                                Mesh3d(ba.pillar_foot_mesh.clone()),
                                MeshMaterial3d(ba.concrete_mat.clone()),
                                Transform::from_xyz(0.0, 0.10, 0.0),
                            ));
                            lp.spawn((
                                Mesh3d(ba.pillar_mesh.clone()),
                                MeshMaterial3d(ba.dark_mat.clone()),
                                Transform::from_xyz(0.0, 2.38, 0.0),
                            ));
                        })
                        .id();

                    // Overhead white steel canopy roof deck (X center & width updated dynamically)
                    canopy_roof = canopy
                        .spawn((
                            Mesh3d(ba.unit_cube_mesh.clone()),
                            MeshMaterial3d(ba.canopy_roof_mat.clone()),
                            Transform::from_xyz(1.20, 4.76, -0.62)
                                .with_scale(Vec3::new(5.80, 0.36, 3.45)),
                            TrafficLightVisualEntity,
                        ))
                        .id();

                    // Colored fascia trim wrapping the canopy perimeter
                    canopy_fascia = canopy
                        .spawn((
                            Mesh3d(ba.unit_cube_mesh.clone()),
                            MeshMaterial3d(ba.canopy_fascia_mat.clone()),
                            Transform::from_xyz(1.20, 4.74, -0.62)
                                .with_scale(Vec3::new(5.88, 0.22, 3.53)),
                            TrafficLightVisualEntity,
                        ))
                        .id();

                    // Overhead lane status indicator board facing oncoming drivers
                    canopy_sign = canopy
                        .spawn((
                            Transform::from_xyz(1.70, 4.34, -2.35),
                            Visibility::Inherited,
                            TrafficLightVisualEntity,
                        ))
                        .with_children(|sign| {
                            sign.spawn((
                                Mesh3d(ba.sign_box_mesh.clone()),
                                MeshMaterial3d(ba.dark_mat.clone()),
                                Transform::IDENTITY,
                            ));
                            canopy_sign_lamp = sign
                                .spawn((
                                    Mesh3d(ba.sign_lamp_mesh.clone()),
                                    MeshMaterial3d(la.green_on.clone()),
                                    Transform::from_xyz(0.0, 0.0, -0.02),
                                    TrafficLightLampPart,
                                ))
                                .id();
                        })
                        .id();
                })
                .id();
        });

        let stop_line = commands
            .spawn((
                Mesh3d(ba.stop_line_mesh.clone()),
                MeshMaterial3d(ba.stop_line_mat.clone()),
                Transform::default(),
                Visibility::Visible,
                TrafficLightVisualEntity,
            ))
            .id();

        self.barrier_slots.insert(
            key,
            GateBarrierVisualSlot {
                root,
                arm_pivot,
                lamp_orb,
                stop_line,
                canopy_root,
                left_pillar,
                canopy_roof,
                canopy_fascia,
                canopy_sign,
                canopy_sign_lamp,
                last_color: None,
            },
        );
    }

    fn clear_all_gate_barriers(&mut self, commands: &mut Commands) {
        for (_, slot) in self.barrier_slots.drain() {
            commands.entity(slot.root).despawn();
            commands.entity(slot.stop_line).despawn();
        }
    }
}

/// Advances deterministic Traffic simulations, measures unscaled 3D mesh extents for loaded
/// vehicle models, and synchronizes pooled Bevy vehicle entities across Play Skenario,
/// Layar Besar, and Plot Editor Live / Scale Preview.
#[allow(clippy::too_many_arguments)]
pub fn traffic_visual_system(
    mut commands: Commands,
    mut state: ResMut<AppState>,
    mut playback: ResMut<PlaybackState>,
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut pool: ResMut<TrafficVisualPool>,
    mut tf_vis_q: Query<(&mut Transform, &mut Visibility, &GlobalTransform), With<TrafficVehicleEntity>>,
    mut light_tf_q: Query<
        (&mut Transform, &mut Visibility),
        (With<TrafficLightVisualEntity>, Without<TrafficVehicleEntity>),
    >,
    mut lamp_mat_q: Query<&mut MeshMaterial3d<StandardMaterial>, With<TrafficLightLampPart>>,
    children_q: Query<&Children>,
    mesh_aabb_q: Query<(&GlobalTransform, &Aabb), Without<TrafficVehicleEntity>>,
) {
    // Measure unscaled local 3D mesh extents `[width_x, height_y, length_z]` for any spawned
    // vehicle model not yet recorded in `state.traffic_model_unit_dims`.
    let mut stack: Vec<Entity> = Vec::with_capacity(16);
    for slot in &pool.slots {
        if slot.in_use_by.is_none() || state.traffic_model_unit_dims.contains_key(&slot.model_path)
        {
            continue;
        }
        let Ok((_, vis, root_gtf)) = tf_vis_q.get(slot.entity) else {
            continue;
        };
        if *vis == Visibility::Hidden {
            continue;
        }
        let root_inv = root_gtf.affine().inverse();
        let mut lmin = Vec3::splat(f32::INFINITY);
        let mut lmax = Vec3::splat(f32::NEG_INFINITY);
        let mut found = false;
        stack.clear();
        stack.push(slot.entity);
        while let Some(e) = stack.pop() {
            if let Ok((gtf, aabb)) = mesh_aabb_q.get(e) {
                let c = Vec3::from(aabb.center);
                let h = Vec3::from(aabb.half_extents);
                let local_aff = root_inv * gtf.affine();
                for sx in [-1.0_f32, 1.0] {
                    for sy in [-1.0_f32, 1.0] {
                        for sz in [-1.0_f32, 1.0] {
                            let pt = local_aff
                                .transform_point3(c + Vec3::new(sx * h.x, sy * h.y, sz * h.z));
                            lmin = lmin.min(pt);
                            lmax = lmax.max(pt);
                            found = true;
                        }
                    }
                }
            }
            if let Ok(children) = children_q.get(e) {
                for child in children.iter() {
                    stack.push(child);
                }
            }
        }
        if found {
            let ext = lmax - lmin;
            if ext.x.is_finite()
                && ext.y.is_finite()
                && ext.z.is_finite()
                && ext.x.max(ext.z) > 0.05
            {
                state
                    .traffic_model_unit_dims
                    .insert(slot.model_path.clone(), [ext.x, ext.y, ext.z]);
            }
        }
    }

    if !state.is_3d_map_screen() {
        pool.sims.clear();
        pool.queue_sims.clear();
        pool.diversion_sims.clear();
        pool.staging_sims.clear();
        pool.gate_sims.clear();
        pool.corridor_sims.clear();
        pool.clear_all_traffic_lights(&mut commands);
        pool.clear_all_gate_barriers(&mut commands);
        state.traffic_queue_live_status.clear();
        state.traffic_diversion_live_status.clear();
        state.traffic_staging_live_status.clear();
        state.traffic_gate_live_status.clear();
        state.traffic_corridor_live_status.clear();
        state.traffic_signal_live_status.clear();
        for slot in &mut pool.slots {
            slot.in_use_by = None;
            if let Ok((_, mut vis, _)) = tf_vis_q.get_mut(slot.entity) {
                *vis = Visibility::Hidden;
            }
        }
        return;
    }

    let is_editor_preview =
        !playback.play_test_mode && playback.editor_preview_anim_id.is_some();
    let scale_preview_poses = if !playback.play_test_mode && !is_editor_preview {
        resolve_traffic_scale_preview_poses(&state)
    } else {
        Vec::new()
    };
    let idle_vessel_preview: Option<(Uuid, TrafficVehiclePose)> =
        if !playback.play_test_mode && !is_editor_preview {
            state
                .boarding_vessel_preview
                .and_then(|(aid, v_idx)| {
                    let anim = state
                        .anims
                        .iter()
                        .find(|a| a.id == aid && is_traffic_boarding_anim(a))?;
                    let cfg = parse_traffic_boarding_config(anim);
                    let pose = resolve_idle_boarding_vessel_pose(&cfg, state.geo_anchor, v_idx)?;
                    Some((aid, pose))
                })
                .or_else(|| {
                    state
                        .port_vessel_preview
                        .and_then(|(aid, b_idx, v_idx, is_default)| {
                            let anim = state
                                .anims
                                .iter()
                                .find(|a| a.id == aid && is_traffic_port_anim(a))?;
                            let cfg = parse_traffic_port_config(anim);
                            let pose = resolve_idle_port_vessel_pose(
                                &cfg,
                                state.geo_anchor,
                                b_idx,
                                v_idx,
                                is_default,
                            )?;
                            Some((aid, pose))
                        })
                })
        } else {
            None
        };

    let mut live_signal_statuses: HashMap<Uuid, TrafficSignalLiveStatus> = HashMap::new();
    let mut live_gate_barriers: HashMap<Uuid, Vec<GateBarrierVisualPose>> = HashMap::new();

    if !playback.play_test_mode
        && !is_editor_preview
        && scale_preview_poses.is_empty()
        && idle_vessel_preview.is_none()
    {
        pool.sims.clear();
        pool.queue_sims.clear();
        pool.diversion_sims.clear();
        pool.staging_sims.clear();
        pool.gate_sims.clear();
        pool.boarding_sims.clear();
        pool.link_sims.clear();
        pool.corridor_sims.clear();
        state.traffic_queue_live_status.clear();
        state.traffic_diversion_live_status.clear();
        state.traffic_staging_live_status.clear();
        state.traffic_gate_live_status.clear();
        state.traffic_boarding_live_status.clear();
        state.traffic_link_live_status.clear();
        state.traffic_port_live_status.clear();
        state.traffic_corridor_live_status.clear();
        state.traffic_signal_live_status.clear();
        for slot in &mut pool.slots {
            slot.in_use_by = None;
            if let Ok((_, mut vis, _)) = tf_vis_q.get_mut(slot.entity) {
                *vis = Visibility::Hidden;
            }
        }
        // Keep procedural 3D traffic lights & gate boom barriers visible in Plot Editor even when idle!
        sync_procedural_traffic_lights(
            &mut commands,
            &state,
            &live_signal_statuses,
            &mut meshes,
            &mut materials,
            &mut pool,
            &mut light_tf_q,
            &mut lamp_mat_q,
        );
        sync_procedural_gate_barriers(
            &mut commands,
            &state,
            &live_gate_barriers,
            &mut meshes,
            &mut materials,
            &mut pool,
            &mut light_tf_q,
            &mut lamp_mat_q,
        );
        return;
    }

    let preview_scope: Option<HashSet<Uuid>> = if is_editor_preview {
        playback.editor_preview_anim_id.map(|pid| {
            let mut set: HashSet<Uuid> = collect_group_descendant_ids(pid, &state.anims)
                .into_iter()
                .collect();
            set.insert(pid);
            // Include connected downstream/upstream corridors so T-junctions work in Editor Preview!
            for _ in 0..3 {
                let mut added = false;
                for anim in &state.anims {
                    if is_traffic_corridor_anim(anim) {
                        let ccfg = parse_traffic_corridor_config(anim);
                        if set.contains(&anim.id) {
                            for &tid in &ccfg.target_corridor_ids {
                                if set.insert(tid) {
                                    added = true;
                                }
                            }
                            for &gid in &ccfg.target_gate_ids {
                                if set.insert(gid) {
                                    added = true;
                                }
                            }
                        } else if ccfg.target_corridor_ids.iter().any(|tid| set.contains(tid))
                            && set.insert(anim.id)
                        {
                            added = true;
                        }
                    }
                }
                if !added {
                    break;
                }
            }
            set
        })
    } else {
        None
    };

    let mut active_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_queue_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_diversion_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_staging_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_gate_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_boarding_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_link_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_port_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut active_corridor_anim_ids: HashSet<Uuid> = HashSet::new();
    let mut completed_queue_anim_ids: Vec<Uuid> = Vec::new();
    let mut live_queue_statuses: HashMap<Uuid, twg_shared::traffic_queue::TrafficQueueLiveStatus> =
        HashMap::new();
    let mut live_diversion_statuses: HashMap<
        Uuid,
        twg_shared::traffic_diversion::TrafficDiversionLiveStatus,
    > = HashMap::new();
    let mut live_staging_statuses: HashMap<
        Uuid,
        twg_shared::traffic_staging::TrafficStagingLiveStatus,
    > = HashMap::new();
    let mut live_gate_statuses: HashMap<Uuid, twg_shared::traffic_gate::TrafficGateLiveStatus> =
        HashMap::new();
    let mut live_boarding_statuses: HashMap<
        Uuid,
        twg_shared::traffic_boarding::TrafficBoardingLiveStatus,
    > = HashMap::new();
    let mut live_link_statuses: HashMap<Uuid, TrafficLinkLiveStatus> = HashMap::new();
    let mut live_port_statuses: HashMap<
        Uuid,
        twg_shared::traffic_port::TrafficPortLiveStatus,
    > = HashMap::new();
    let mut live_corridor_statuses: HashMap<Uuid, TrafficCorridorLiveStatus> = HashMap::new();
    let mut active_poses: Vec<(Uuid, TrafficVehiclePose)> = Vec::new();

    if let Some((aid, pose)) = idle_vessel_preview {
        active_poses.push((aid, pose));
    }

    for sp in scale_preview_poses {
        active_poses.push((
            sp.anim_id,
            TrafficVehiclePose {
                vehicle_id: u64::MAX - sp.pool_idx as u64,
                lane_source_idx: 0,
                model_path: sp.model_path,
                x: sp.world_pos.x,
                y: sp.world_pos.y,
                z: sp.world_pos.z,
                rot_y_deg: sp.model_yaw_deg,
                scale: sp.scale,
                fade_scale: 1.0,
                speed_mps: 0.0,
                behavior: twg_shared::traffic_anim::TrafficBehaviorState::Cruising,
            },
        ));
    }

    // Pre-pass: discover active `traffic_link` connectors (UnloadMerge & GateToBoarding).
    // A link activates when its own track OR any connected source/target track is Playing/Paused.
    let mut active_links: Vec<(Uuid, TrafficLinkConfig, f64)> = Vec::new();
    let mut boarding_fed_by_gate: HashSet<Uuid> = HashSet::new();
    let mut boarding_unload_link: HashMap<Uuid, Uuid> = HashMap::new();
    let mut gate_exit_link: HashMap<Uuid, Uuid> = HashMap::new();
    let mut corridor_fed_by_unload: HashMap<Uuid, f64> = HashMap::new();
    let mut corridor_fed_by_corridor: HashMap<Uuid, f64> = HashMap::new();
    let mut gate_fed_by_upstream: HashMap<Uuid, f64> = HashMap::new();

    for anim in &state.anims {
        if !is_traffic_link_anim(anim) || state.hidden_entity_ids.contains(&anim.id) {
            continue;
        }
        let cfg = parse_traffic_link_config(anim);
        if !cfg.has_playable_setup() {
            continue;
        }
        let mut best_t: Option<f64> = None;
        let check_track = |aid: Uuid, best: &mut Option<f64>| {
            if let Some(tr) = playback.tracks.get(&aid)
                && matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused)
            {
                *best = Some(best.map_or(tr.distance_m, |cur| cur.max(tr.distance_m)));
            }
        };
        check_track(anim.id, &mut best_t);
        for &sid in &cfg.source_anim_ids {
            check_track(sid, &mut best_t);
        }
        for &tid in &cfg.target_anim_ids {
            check_track(tid, &mut best_t);
        }
        let Some(sim_t) = best_t else {
            continue;
        };

        active_link_anim_ids.insert(anim.id);
        let topo = build_link_topology(&cfg, &state.anims, state.geo_anchor);
        let sig = cfg.config_signature(state.geo_anchor) ^ topo.signature().rotate_left(13);
        let sim = pool
            .link_sims
            .entry(anim.id)
            .or_insert_with(|| ActiveTrafficLinkSim {
                config_sig: sig,
                engine: TrafficLinkSimEngine::new(&cfg, &topo, state.geo_anchor),
            });
        if sim.config_sig != sig {
            sim.config_sig = sig;
            sim.engine = TrafficLinkSimEngine::new(&cfg, &topo, state.geo_anchor);
        }

        match cfg.mode {
            TrafficLinkMode::UnloadMerge => {
                for &sid in &cfg.source_anim_ids {
                    boarding_unload_link.insert(sid, anim.id);
                }
                for &tid in &cfg.target_anim_ids {
                    if state
                        .anims
                        .iter()
                        .any(|a| a.id == tid && is_traffic_corridor_anim(a))
                    {
                        corridor_fed_by_unload
                            .entry(tid)
                            .and_modify(|cur| *cur = cur.max(sim_t))
                            .or_insert(sim_t);
                    }
                }
            }
            TrafficLinkMode::GateToBoarding => {
                for &sid in &cfg.source_anim_ids {
                    gate_exit_link.insert(sid, anim.id);
                }
                for &tid in &cfg.target_anim_ids {
                    boarding_fed_by_gate.insert(tid);
                }
            }
        }
        active_links.push((anim.id, cfg, sim_t));
    }

    // Discover active upstream `traffic_corridor` -> `traffic_corridor` T-junction feeds (propagate up to 3 hops)
    for _ in 0..3 {
        let mut changed = false;
        for anim in &state.anims {
            if !is_traffic_corridor_anim(anim) || state.hidden_entity_ids.contains(&anim.id) {
                continue;
            }
            if let Some(ref scope) = preview_scope
                && !scope.contains(&anim.id)
            {
                continue;
            }
            let active_t: Option<f64> = playback
                .tracks
                .get(&anim.id)
                .filter(|tr| matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused))
                .map(|tr| tr.distance_m)
                .or_else(|| corridor_fed_by_unload.get(&anim.id).copied())
                .or_else(|| corridor_fed_by_corridor.get(&anim.id).copied());
            let Some(up_t) = active_t else {
                continue;
            };
            let ccfg = parse_traffic_corridor_config(anim);
            for tid in ccfg.target_corridor_ids {
                if tid != anim.id
                    && state.anims.iter().any(|a| {
                        a.id == tid
                            && is_traffic_corridor_anim(a)
                            && !state.hidden_entity_ids.contains(&a.id)
                    })
                {
                    let prev = corridor_fed_by_corridor.get(&tid).copied();
                    let next = prev.map_or(up_t, |cur| cur.max(up_t));
                    if prev != Some(next) {
                        corridor_fed_by_corridor.insert(tid, next);
                        changed = true;
                    }
                }
            }
        }
        if !changed {
            break;
        }
    }

    // Discover active upstream animations (`traffic_staging` and `traffic_corridor`) that feed a
    // `traffic_gate` animation's approach/spawn lanes!
    for anim in &state.anims {
        if state.hidden_entity_ids.contains(&anim.id) {
            continue;
        }
        if let Some(ref scope) = preview_scope
            && !scope.contains(&anim.id)
        {
            continue;
        }
        let active_t: Option<f64> = playback
            .tracks
            .get(&anim.id)
            .filter(|tr| matches!(tr.status, AnimRunStatus::Playing | AnimRunStatus::Paused))
            .map(|tr| tr.distance_m)
            .or_else(|| {
                if is_traffic_corridor_anim(anim) {
                    corridor_fed_by_unload
                        .get(&anim.id)
                        .copied()
                        .or_else(|| corridor_fed_by_corridor.get(&anim.id).copied())
                } else {
                    None
                }
            });
        let Some(up_t) = active_t else {
            continue;
        };
        let target_gids: Vec<Uuid> = if is_traffic_staging_anim(anim) {
            parse_traffic_staging_config(anim).target_gate_ids
        } else if is_traffic_corridor_anim(anim) {
            parse_traffic_corridor_config(anim).target_gate_ids
        } else {
            Vec::new()
        };
        for gid in target_gids {
            if state
                .anims
                .iter()
                .any(|a| a.id == gid && is_traffic_gate_anim(a) && !state.hidden_entity_ids.contains(&a.id))
            {
                gate_fed_by_upstream
                    .entry(gid)
                    .and_modify(|cur| *cur = cur.max(up_t))
                    .or_insert(up_t);
            }
        }
    }

    let mut upstream_to_gate_transfers: Vec<(
        Uuid,
        twg_shared::traffic_anim::TrafficVehicleEntry,
        f64,
        f64,
    )> = Vec::new();
    let mut active_gate_ids_in_frame: Vec<Uuid> = Vec::new();
    let mut active_corridor_ids_in_frame: Vec<Uuid> = Vec::new();
    let mut pending_corridor_steps: Vec<(
        Uuid,
        TrafficCorridorConfig,
        f64,
        Vec<(f64, CorridorLiveAction)>,
    )> = Vec::new();

    let mut gate_exits_to_transfer: Vec<(Uuid, Uuid, twg_shared::traffic_gate::ExternalGateExitVehicle)> =
        Vec::new();
    let mut boarding_unloads_to_transfer: Vec<(
        Uuid,
        Uuid,
        twg_shared::traffic_boarding::ExternalBoardingUnloadVehicle,
    )> = Vec::new();
    let mut active_boarding_ids_in_frame: Vec<Uuid> = Vec::new();

    for anim in &state.anims {
        let is_flow = is_traffic_flow_or_signal(anim);
        let is_signal = is_traffic_signal_anim(anim);
        let is_queue = is_traffic_queue_anim(anim);
        let is_diversion = is_traffic_diversion_anim(anim);
        let is_staging = is_traffic_staging_anim(anim);
        let is_gate = is_traffic_gate_anim(anim);
        let is_boarding = is_traffic_boarding_anim(anim);
        let is_port = is_traffic_port_anim(anim);
        let is_corridor = is_traffic_corridor_anim(anim);
        if (!is_flow
            && !is_queue
            && !is_diversion
            && !is_staging
            && !is_gate
            && !is_boarding
            && !is_port
            && !is_corridor)
            || state.hidden_entity_ids.contains(&anim.id)
        {
            continue;
        }
        if let Some(ref scope) = preview_scope
            && !scope.contains(&anim.id)
        {
            continue;
        }

        let track_opt = playback.tracks.get(&anim.id).filter(|tr| {
            matches!(
                tr.status,
                AnimRunStatus::Playing | AnimRunStatus::Paused | AnimRunStatus::Finished
            )
        });
        let auto_t = if track_opt.is_none() {
            if is_gate {
                gate_fed_by_upstream.get(&anim.id).copied()
            } else if is_corridor {
                corridor_fed_by_unload
                    .get(&anim.id)
                    .copied()
                    .or_else(|| corridor_fed_by_corridor.get(&anim.id).copied())
            } else {
                None
            }
        } else {
            None
        };
        if track_opt.is_none() && auto_t.is_none() {
            continue;
        }
        let track_distance_m = track_opt.map(|tr| tr.distance_m).or(auto_t).unwrap_or(0.0);

        if is_flow {
            let cfg = parse_traffic_anim_config(anim);
            if !cfg.has_playable_setup() {
                continue;
            }

            active_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficSim {
                    config_sig: sig,
                    engine: TrafficSimEngine::new(&cfg, state.geo_anchor),
                });
            if sim.config_sig != sig {
                sim.config_sig = sig;
                sim.engine = TrafficSimEngine::new(&cfg, state.geo_anchor);
            }

            sim.engine.advance_to(track_distance_m);
            if is_signal {
                live_signal_statuses.insert(anim.id, sim.engine.live_signal_status());
            }
            for pose in sim.engine.active_poses() {
                active_poses.push((anim.id, pose));
            }
        } else if is_queue {
            let cfg = parse_traffic_queue_config(anim);
            if !cfg.has_playable_setup() {
                continue;
            }

            active_queue_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .queue_sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficQueueSim {
                    config_sig: sig,
                    engine: TrafficQueueSimEngine::new(&cfg, state.geo_anchor),
                });
            if sim.config_sig != sig {
                sim.config_sig = sig;
                sim.engine = TrafficQueueSimEngine::new(&cfg, state.geo_anchor);
            }

            let Some(track) = track_opt else {
                continue;
            };
            sim.engine.advance_to_with_manual(
                track.distance_m,
                track.queue_clearance_at_sec,
                &track.queue_manual_events,
            );
            let status = sim.engine.live_status();
            if status.is_completed && track.status == AnimRunStatus::Playing {
                completed_queue_anim_ids.push(anim.id);
            }
            live_queue_statuses.insert(anim.id, status);
            for pose in sim.engine.active_poses() {
                active_poses.push((anim.id, pose));
            }
        } else if is_diversion {
            let cfg = parse_traffic_diversion_config(anim);
            if !cfg.has_playable_setup() {
                continue;
            }

            active_diversion_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .diversion_sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficDiversionSim {
                    config_sig: sig,
                    engine: TrafficDiversionSimEngine::new(&cfg, state.geo_anchor),
                });
            if sim.config_sig != sig {
                sim.config_sig = sig;
                sim.engine = TrafficDiversionSimEngine::new(&cfg, state.geo_anchor);
            }

            let Some(track) = track_opt else {
                continue;
            };
            sim.engine
                .advance_to(track.distance_m, &track.diversion_events);
            live_diversion_statuses.insert(anim.id, sim.engine.live_status());
            for pose in sim.engine.active_poses() {
                active_poses.push((anim.id, pose));
            }
        } else if is_staging {
            let cfg = parse_traffic_staging_config(anim);
            if !cfg.has_playable_setup() {
                continue;
            }

            let Some(track) = track_opt else {
                continue;
            };
            let gate_targets: Vec<GateExternalTargetState> = cfg
                .target_gate_ids
                .iter()
                .filter_map(|&gid| {
                    let gate_anim = state.anims.iter().find(|a| {
                        a.id == gid
                            && is_traffic_gate_anim(a)
                            && !state.hidden_entity_ids.contains(&a.id)
                    })?;
                    if let Some(gs) = pool.gate_sims.get(&gid) {
                        Some(gs.engine.external_target_state(gid))
                    } else {
                        let gcfg = parse_traffic_gate_config(gate_anim);
                        Some(GateExternalTargetState {
                            gate_id: gid,
                            booth_filters: gcfg
                                .booth_lanes
                                .iter()
                                .filter(|b| b.enabled && b.is_valid())
                                .map(|b| b.allowed_model_paths.clone())
                                .collect(),
                            free_for_len_m: 100.0,
                            min_safe_gap_m: gcfg.min_safe_gap_m,
                        })
                    }
                })
                .collect();

            active_staging_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .staging_sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficStagingSim {
                    config_sig: sig,
                    engine: TrafficStagingSimEngine::new(&cfg, state.geo_anchor),
                });
            if sim.config_sig != sig {
                sim.config_sig = sig;
                sim.engine = TrafficStagingSimEngine::new(&cfg, state.geo_anchor);
            }

            sim.engine.set_external_gate_targets(gate_targets);
            sim.engine
                .advance_to_with_events(track.distance_m, &track.staging_events);
            for ex in sim.engine.take_exited_vehicles() {
                upstream_to_gate_transfers.push((
                    ex.target_gate_id,
                    ex.entry,
                    ex.speed,
                    ex.overflow_s,
                ));
            }
            live_staging_statuses.insert(anim.id, sim.engine.live_status());
            for pose in sim.engine.active_poses() {
                active_poses.push((anim.id, pose));
            }
        } else if is_gate {
            let cfg = parse_traffic_gate_config(anim);
            if !cfg.has_playable_setup() {
                continue;
            }

            let gate_exit_sink_state = gate_exit_link.get(&anim.id).map(|&link_id| {
                let port_cnt = if cfg.exit_lanes.iter().any(|l| l.enabled && l.is_valid()) {
                    cfg.exit_lanes
                        .iter()
                        .filter(|l| l.enabled && l.is_valid())
                        .count()
                } else {
                    cfg.booth_lanes.iter().filter(|b| b.is_valid()).count()
                };
                let (blocked_ports, gate_hold) = pool
                    .link_sims
                    .get(&link_id)
                    .map(|ls| {
                        let ports: Vec<bool> = (0..port_cnt)
                            .map(|pi| ls.engine.is_source_blocked(anim.id, pi))
                            .collect();
                        let hold = ls.engine.gate_should_hold(anim.id);
                        (ports, hold)
                    })
                    .unwrap_or_else(|| (vec![false; port_cnt], false));
                (link_id, blocked_ports, gate_hold)
            });

            active_gate_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .gate_sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficGateSim {
                    config_sig: sig,
                    engine: TrafficGateSimEngine::new(&cfg, state.geo_anchor),
                });
            if sim.config_sig != sig {
                sim.config_sig = sig;
                sim.engine = TrafficGateSimEngine::new(&cfg, state.geo_anchor);
            }

            if let Some((_, blocked_ports, gate_hold)) = gate_exit_sink_state.clone() {
                sim.engine
                    .set_external_exit_sink(true, blocked_ports, gate_hold);
            } else {
                sim.engine.set_external_exit_sink(false, Vec::new(), false);
            }
            sim.engine
                .set_external_spawn_feed(gate_fed_by_upstream.contains_key(&anim.id));

            let gate_events: &[(f64, twg_shared::traffic_gate::GateLiveAction)] =
                track_opt.map(|tr| tr.gate_events.as_slice()).unwrap_or(&[]);
            sim.engine.advance_to(track_distance_m, gate_events);
            if let Some((link_id, _, _)) = gate_exit_sink_state {
                for ex in sim.engine.take_exited_vehicles() {
                    gate_exits_to_transfer.push((link_id, anim.id, ex));
                }
            }
            active_gate_ids_in_frame.push(anim.id);
        } else if is_corridor {
            let cfg = parse_traffic_corridor_config(anim);
            if !cfg.has_playable_setup()
                && !corridor_fed_by_unload.contains_key(&anim.id)
                && !corridor_fed_by_corridor.contains_key(&anim.id)
            {
                continue;
            }
            if !cfg.lanes.iter().any(|l| l.enabled && l.geom.len() >= 2) {
                continue;
            }

            let gate_targets: Vec<GateExternalTargetState> = cfg
                .target_gate_ids
                .iter()
                .filter_map(|&gid| {
                    let gate_anim = state.anims.iter().find(|a| {
                        a.id == gid
                            && is_traffic_gate_anim(a)
                            && !state.hidden_entity_ids.contains(&a.id)
                    })?;
                    if let Some(gs) = pool.gate_sims.get(&gid) {
                        Some(gs.engine.external_target_state(gid))
                    } else {
                        let gcfg = parse_traffic_gate_config(gate_anim);
                        Some(GateExternalTargetState {
                            gate_id: gid,
                            booth_filters: gcfg
                                .booth_lanes
                                .iter()
                                .filter(|b| b.enabled && b.is_valid())
                                .map(|b| b.allowed_model_paths.clone())
                                .collect(),
                            free_for_len_m: 100.0,
                            min_safe_gap_m: gcfg.min_safe_gap_m,
                        })
                    }
                })
                .collect();

            active_corridor_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .corridor_sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficCorridorSim {
                    config_sig: sig,
                    engine: TrafficCorridorSimEngine::new(&cfg, state.geo_anchor),
                });
            if sim.config_sig != sig {
                sim.config_sig = sig;
                sim.engine = TrafficCorridorSimEngine::new(&cfg, state.geo_anchor);
            }

            sim.engine
                .set_external_spawn_feed(corridor_fed_by_unload.contains_key(&anim.id));
            sim.engine.set_external_gate_targets(gate_targets);

            let cor_events: Vec<(f64, CorridorLiveAction)> =
                track_opt.map(|tr| tr.corridor_events.clone()).unwrap_or_default();
            pending_corridor_steps.push((anim.id, cfg, track_distance_m, cor_events));
            active_corridor_ids_in_frame.push(anim.id);
        } else if is_boarding {
            let cfg = parse_traffic_boarding_config(anim);
            if !cfg.has_playable_setup() {
                continue;
            }

            let boarding_unload_sink_state = boarding_unload_link.get(&anim.id).map(|&link_id| {
                let ul_cnt = cfg
                    .unload_lanes
                    .iter()
                    .filter(|l| l.enabled && l.is_valid())
                    .count();
                let blocked = pool.link_sims.get(&link_id).is_some_and(|ls| {
                    (0..ul_cnt).any(|ui| ls.engine.is_source_blocked(anim.id, ui))
                });
                (link_id, blocked)
            });

            active_boarding_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .boarding_sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficBoardingSim {
                    config_sig: sig,
                    engine: TrafficBoardingSimEngine::new(&cfg, state.geo_anchor),
                });
            if sim.config_sig != sig {
                sim.config_sig = sig;
                sim.engine = TrafficBoardingSimEngine::new(&cfg, state.geo_anchor);
            }

            let fed = boarding_fed_by_gate.contains(&anim.id);
            sim.engine.set_external_spawn_feed(fed);
            if let Some((_, blocked)) = boarding_unload_sink_state {
                sim.engine.set_external_unload_sink(true, blocked);
            } else {
                sim.engine.set_external_unload_sink(false, false);
            }

            let Some(track) = track_opt else {
                continue;
            };
            sim.engine
                .advance_to(track.distance_m, &track.boarding_events);
            if let Some((link_id, _)) = boarding_unload_sink_state {
                for ul in sim.engine.take_unloaded_vehicles() {
                    boarding_unloads_to_transfer.push((link_id, anim.id, ul));
                }
            }
            active_boarding_ids_in_frame.push(anim.id);
        } else if is_port {
            let cfg = parse_traffic_port_config(anim);
            if !cfg.has_playable_setup() {
                continue;
            }

            active_port_anim_ids.insert(anim.id);
            let sig = cfg.config_signature(state.geo_anchor);
            let sim = pool
                .port_sims
                .entry(anim.id)
                .or_insert_with(|| ActiveTrafficPortSim {
                    config_sig: sig,
                    applied_events: 0,
                    engine: TrafficPortRuntime::new(&cfg, state.geo_anchor),
                });
            let Some(track) = track_opt else {
                continue;
            };
            let needs_reset = sim.config_sig != sig
                || track.distance_m + 0.05 < sim.engine.sim_time()
                || track.port_events.len() < sim.applied_events;
            if needs_reset {
                sim.config_sig = sig;
                sim.applied_events = 0;
                sim.engine = TrafficPortRuntime::new(&cfg, state.geo_anchor);
            }

            while sim.applied_events < track.port_events.len() {
                let (ev_t, ev_act) = track.port_events[sim.applied_events];
                if ev_t <= track.distance_m + 1e-6 {
                    if ev_t > sim.engine.sim_time() {
                        sim.engine.advance_to(ev_t);
                    }
                    sim.engine.apply_action(ev_act);
                    sim.applied_events += 1;
                } else {
                    break;
                }
            }
            sim.engine.advance_to(track_distance_m);
            live_port_statuses.insert(anim.id, sim.engine.live_status());
            live_gate_barriers.insert(anim.id, sim.engine.sample_barrier_poses());
            for pose in sim.engine.sample_poses() {
                active_poses.push((anim.id, pose));
            }
        }
    }

    // Pass A0: Synchronize Corridor-to-Corridor T-junctions, advance all active corridors, and
    // deliver corridor-to-corridor handoffs with alternating batch-of-N turn-taking!
    if !pending_corridor_steps.is_empty() {
        let mut incoming_by_target: HashMap<Uuid, Vec<CorridorIncomingFeederSpec>> = HashMap::new();
        let mut resolved_links: HashMap<Uuid, Vec<(Uuid, usize, f64, [f64; 3], f64)>> =
            HashMap::new();

        for (feeder_id, cfg, _, _) in &pending_corridor_steps {
            if cfg.target_corridor_ids.is_empty() {
                continue;
            }
            let Some(f_sim) = pool.corridor_sims.get(feeder_id) else {
                continue;
            };
            let Some(end_pt) = f_sim.engine.end_point_local(0) else {
                continue;
            };
            let feeder_waiting = f_sim.engine.has_vehicle_waiting_for_exit();
            let front_len = f_sim.engine.front_exit_vehicle_len();

            for &tid in &cfg.target_corridor_ids {
                if tid == *feeder_id {
                    continue;
                }
                let Some(t_sim) = pool.corridor_sims.get(&tid) else {
                    continue;
                };
                if let Some((target_li, join_s, _, _)) = t_sim.engine.nearest_point_on_corridor(end_pt) {
                    incoming_by_target
                        .entry(tid)
                        .or_default()
                        .push(CorridorIncomingFeederSpec {
                            feeder_anim_id: *feeder_id,
                            target_lane_idx: target_li,
                            join_s,
                            batch_size: cfg.junction_batch_size,
                            feeder_waiting,
                        });
                    resolved_links.entry(*feeder_id).or_default().push((
                        tid,
                        target_li,
                        join_s,
                        end_pt,
                        front_len,
                    ));
                }
            }
        }

        // Sync incoming T-junction feeder states onto every active corridor
        for (cid, _, _, _) in &pending_corridor_steps {
            let specs = incoming_by_target.remove(cid).unwrap_or_default();
            if let Some(cs) = pool.corridor_sims.get_mut(cid) {
                cs.engine.sync_incoming_feeders(&specs);
            }
        }

        // Query each feeder's current T-junction permission & physical clearance
        for (feeder_id, _, _, _) in &pending_corridor_steps {
            let targets: Vec<CorridorExternalTargetState> = resolved_links
                .get(feeder_id)
                .map(|links| {
                    links
                        .iter()
                        .filter_map(|&(tid, tli, join_s, end_pt, front_len)| {
                            let t_sim = pool.corridor_sims.get(&tid)?;
                            let can_enter = t_sim.engine.feeder_can_merge_now(
                                *feeder_id,
                                tli,
                                join_s,
                                front_len,
                            );
                            Some(CorridorExternalTargetState {
                                target_corridor_id: tid,
                                target_lane_idx: tli,
                                join_s,
                                can_enter_now: can_enter,
                                max_accept_len_m: if can_enter { front_len + 1.0 } else { 0.0 },
                                from_end_local: end_pt,
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            if let Some(f_sim) = pool.corridor_sims.get_mut(feeder_id) {
                f_sim.engine.set_external_corridor_targets(targets);
            }
        }

        // Advance all active corridors and collect both Gate exits and Corridor handoffs
        let mut corridor_handoffs: Vec<(Uuid, twg_shared::traffic_corridor::CorridorToCorridorHandoff)> =
            Vec::new();
        for (cid, _, sim_t, cor_events) in &pending_corridor_steps {
            if let Some(cs) = pool.corridor_sims.get_mut(cid) {
                cs.engine.advance_to(*sim_t, cor_events);
                for ex in cs.engine.take_exited_vehicles() {
                    upstream_to_gate_transfers.push((
                        ex.target_gate_id,
                        ex.entry,
                        ex.speed,
                        ex.overflow_s,
                    ));
                }
                for ch in cs.engine.take_corridor_handoffs() {
                    corridor_handoffs.push((*cid, ch));
                }
            }
        }

        // Deliver corridor-to-corridor handoffs immediately (zero 1-frame flicker!)
        for (feeder_id, ch) in corridor_handoffs {
            if let Some(t_sim) = pool.corridor_sims.get_mut(&ch.target_corridor_id) {
                t_sim.engine.accept_from_feeder_corridor(
                    feeder_id,
                    ch.target_lane_idx,
                    ch.join_s,
                    &ch.entry,
                    ch.speed,
                    ch.overflow_s,
                    ch.from_end_local,
                );
            }
        }
    }

    // Post-pass A: Transfer unloaded vehicles into `UnloadMerge` links and advance them FIRST
    for (link_id, boarding_id, ul) in boarding_unloads_to_transfer {
        if let Some(ls) = pool.link_sims.get_mut(&link_id) {
            ls.engine.accept_from_source(
                boarding_id,
                ul.unload_lane_idx,
                ul.entry,
                ul.speed,
                ul.overflow_s,
            );
        }
    }
    for (link_id, cfg, sim_t) in &active_links {
        if cfg.mode != TrafficLinkMode::UnloadMerge {
            continue;
        }
        let target_corridors: Vec<Uuid> = cfg
            .target_anim_ids
            .iter()
            .copied()
            .filter(|tid| pool.corridor_sims.contains_key(tid))
            .collect();
        let front_len = pool
            .link_sims
            .get(link_id)
            .map(|ls| ls.engine.front_unload_exit_vehicle_len())
            .unwrap_or(2.5);
        let unload_blocked = if target_corridors.is_empty() {
            false
        } else {
            !target_corridors.iter().any(|tid| {
                pool.corridor_sims
                    .get(tid)
                    .is_some_and(|cs| cs.engine.has_external_spawn_space(front_len))
            })
        };
        let handoffs = if let Some(ls) = pool.link_sims.get_mut(link_id) {
            ls.engine
                .set_external_unload_sink(!target_corridors.is_empty(), unload_blocked);
            ls.engine.advance_to(*sim_t, None, &[]);
            live_link_statuses.insert(*link_id, ls.engine.live_status());
            for pose in ls.engine.active_poses() {
                active_poses.push((*link_id, pose));
            }
            ls.engine.take_unload_handoff_vehicles()
        } else {
            Vec::new()
        };
        for uh in handoffs {
            for &tid in &target_corridors {
                if let Some(cs) = pool.corridor_sims.get_mut(&tid)
                    && cs
                        .engine
                        .accept_external_vehicle(&uh.entry, uh.speed, uh.overflow_s)
                {
                    break;
                }
            }
        }
    }

    // Post-pass A2: Inject vehicles transferred from `traffic_staging` and `traffic_corridor`
    // into connected `Gate Tiket Pelabuhan` (`traffic_gate`) approach/spawn lanes, then emit
    // corridor & gate poses with zero 1-frame flicker!
    for (gid, entry, speed, overflow_s) in upstream_to_gate_transfers {
        if let Some(gs) = pool.gate_sims.get_mut(&gid) {
            gs.engine
                .accept_external_approach_vehicle(&entry, speed, overflow_s);
        }
    }
    for cid in active_corridor_ids_in_frame {
        if let Some(cs) = pool.corridor_sims.get(&cid) {
            live_corridor_statuses.insert(cid, cs.engine.live_status());
            for pose in cs.engine.active_poses() {
                active_poses.push((cid, pose));
            }
        }
    }
    for gid in active_gate_ids_in_frame {
        if let Some(gs) = pool.gate_sims.get(&gid) {
            live_gate_statuses.insert(gid, gs.engine.live_status());
            live_gate_barriers.insert(gid, gs.engine.barrier_poses());
            for pose in gs.engine.active_poses() {
                active_poses.push((gid, pose));
            }
        }
    }

    // Post-pass B: Gather all priority lanes (boarding unload lanes + UnloadMerge links)
    let mut priority_lanes: Vec<PriorityLaneSnapshot> = Vec::new();
    for &bid in &active_boarding_ids_in_frame {
        if let Some(bs) = pool.boarding_sims.get(&bid) {
            for (_, pts, vehs) in bs.engine.unload_lane_states() {
                priority_lanes.push(PriorityLaneSnapshot { pts, vehicles: vehs });
            }
        }
    }
    for (link_id, cfg, _) in &active_links {
        if cfg.mode == TrafficLinkMode::UnloadMerge
            && let Some(ls) = pool.link_sims.get(link_id)
        {
            priority_lanes.extend(ls.engine.priority_lane_snapshots());
        }
    }

    // Post-pass C: Transfer gate exits into `GateToBoarding` links, advance with crossing yield &
    // target Blue waiting lane routing, then inject arrived vehicles into target boarding engines!
    for (link_id, gate_id, ex) in gate_exits_to_transfer {
        if let Some(ls) = pool.link_sims.get_mut(&link_id) {
            ls.engine.accept_from_source(
                gate_id,
                ex.source_port_idx,
                ex.entry,
                ex.speed,
                ex.overflow_s,
            );
        }
    }
    for (link_id, cfg, sim_t) in &active_links {
        if cfg.mode != TrafficLinkMode::GateToBoarding {
            continue;
        }
        let mut avail = LinkTargetAvailability::default();
        for &tid in &cfg.target_anim_ids {
            if let Some(bs) = pool.boarding_sims.get(&tid) {
                for (wi, is_spec, cnt, free_m) in bs.engine.waiting_lane_metrics() {
                    avail.slots.push(LinkTargetSlot {
                        anim_id: tid,
                        wait_idx: wi,
                        is_special: is_spec,
                        count: cnt,
                        free_m,
                    });
                }
                let (paths, has_split) = bs.engine.special_split_rule();
                avail.special_rules.push((tid, paths, has_split));
                avail
                    .allowed_rules
                    .push((tid, bs.engine.allowed_model_paths().to_vec()));
            }
        }
        let delivered = if let Some(ls) = pool.link_sims.get_mut(link_id) {
            ls.engine.advance_to(*sim_t, Some(&avail), &priority_lanes);
            live_link_statuses.insert(*link_id, ls.engine.live_status());
            for pose in ls.engine.active_poses() {
                active_poses.push((*link_id, pose));
            }
            ls.engine.take_delivered_vehicles()
        } else {
            Vec::new()
        };
        for d in delivered {
            if let Some(bs) = pool.boarding_sims.get_mut(&d.target_anim_id) {
                bs.engine.accept_external_waiting_vehicle(
                    d.wait_idx,
                    &d.entry,
                    d.speed,
                    d.overflow_s,
                );
            }
        }
    }

    // Emit boarding statuses & poses after external arrivals so there is zero 1-frame flicker!
    for bid in active_boarding_ids_in_frame {
        if let Some(bs) = pool.boarding_sims.get(&bid) {
            live_boarding_statuses.insert(bid, bs.engine.live_status());
            for pose in bs.engine.active_poses() {
                active_poses.push((bid, pose));
            }
        }
    }

    // Mark any `traffic_queue` animation whose Mode Lancar drained all vehicles to 0 as Finished
    if !completed_queue_anim_ids.is_empty() {
        for aid in completed_queue_anim_ids {
            if let Some(tr) = playback.tracks.get_mut(&aid) {
                tr.status = AnimRunStatus::Finished;
                tr.completed_cycles = tr.completed_cycles.saturating_add(1);
            }
        }
        playback.playing = playback
            .tracks
            .values()
            .any(|t| t.status == AnimRunStatus::Playing);
    }

    state.traffic_queue_live_status = live_queue_statuses;
    state.traffic_diversion_live_status = live_diversion_statuses;
    state.traffic_staging_live_status = live_staging_statuses;
    state.traffic_gate_live_status = live_gate_statuses;
    state.traffic_boarding_live_status = live_boarding_statuses;
    state.traffic_link_live_status = live_link_statuses;
    state.traffic_port_live_status = live_port_statuses;
    state.traffic_corridor_live_status = live_corridor_statuses;
    state.traffic_signal_live_status = live_signal_statuses.clone();

    sync_procedural_traffic_lights(
        &mut commands,
        &state,
        &live_signal_statuses,
        &mut meshes,
        &mut materials,
        &mut pool,
        &mut light_tf_q,
        &mut lamp_mat_q,
    );
    sync_procedural_gate_barriers(
        &mut commands,
        &state,
        &live_gate_barriers,
        &mut meshes,
        &mut materials,
        &mut pool,
        &mut light_tf_q,
        &mut lamp_mat_q,
    );

    // Drop simulation state for stopped/removed animations
    pool.sims.retain(|id, _| active_anim_ids.contains(id));
    pool.queue_sims
        .retain(|id, _| active_queue_anim_ids.contains(id));
    pool.diversion_sims
        .retain(|id, _| active_diversion_anim_ids.contains(id));
    pool.staging_sims
        .retain(|id, _| active_staging_anim_ids.contains(id));
    pool.gate_sims
        .retain(|id, _| active_gate_anim_ids.contains(id));
    pool.boarding_sims
        .retain(|id, _| active_boarding_anim_ids.contains(id));
    pool.link_sims
        .retain(|id, _| active_link_anim_ids.contains(id));
    pool.port_sims
        .retain(|id, _| active_port_anim_ids.contains(id));
    pool.corridor_sims
        .retain(|id, _| active_corridor_anim_ids.contains(id));

    let wanted_keys: HashMap<(Uuid, u64), &str> = active_poses
        .iter()
        .map(|(aid, p)| ((*aid, p.vehicle_id), p.model_path.as_str()))
        .collect();

    // Step 1: Release slots whose vehicles exited their lane, switched model_path, or duplicated a key
    let mut kept_keys: HashSet<(Uuid, u64)> = HashSet::with_capacity(wanted_keys.len());
    for slot in &mut pool.slots {
        if let Some(key) = slot.in_use_by {
            let valid = wanted_keys
                .get(&key)
                .is_some_and(|&expected_model| expected_model == slot.model_path.as_str())
                && kept_keys.insert(key);
            if !valid {
                slot.in_use_by = None;
                if let Ok((_, mut vis, _)) = tf_vis_q.get_mut(slot.entity) {
                    *vis = Visibility::Hidden;
                } else {
                    commands.entity(slot.entity).insert(Visibility::Hidden);
                }
            }
        }
    }

    // Step 2: Update already-bound slots and assign idle pooled slots to newly spawned vehicles
    for (anim_id, pose) in active_poses {
        let key = (anim_id, pose.vehicle_id);
        let slot_idx = if let Some(idx) = pool
            .slots
            .iter()
            .position(|s| s.in_use_by == Some(key) && s.model_path == pose.model_path)
        {
            idx
        } else if let Some(idx) = pool
            .slots
            .iter()
            .position(|s| s.in_use_by.is_none() && s.model_path == pose.model_path)
        {
            pool.slots[idx].in_use_by = Some(key);
            idx
        } else {
            let idx = pool.spawn_pooled_slot(
                &mut commands,
                &asset_server,
                &mut meshes,
                &mut materials,
                &state,
                &pose.model_path,
            );
            pool.slots[idx].in_use_by = Some(key);
            idx
        };

        let entity = pool.slots[slot_idx].entity;
        let final_scale = (pose.scale * pose.fade_scale).max(0.0005);
        let new_tf = Transform {
            translation: Vec3::new(pose.x, pose.y, pose.z),
            rotation: Quat::from_rotation_y(pose.rot_y_deg.to_radians()),
            scale: Vec3::splat(final_scale),
        };
        if let Ok((mut tf, mut vis, _)) = tf_vis_q.get_mut(entity) {
            *tf = new_tf;
            *vis = Visibility::Visible;
        } else {
            // Newly spawned entity this frame (not yet in query cache): apply via Commands immediately
            commands
                .entity(entity)
                .insert((new_tf, Visibility::Visible));
        }
    }

    // Step 3: Gently cap oversized idle pools after switching scenarios/models
    const MAX_POOLED_SLOTS: usize = 260;
    if pool.slots.len() > MAX_POOLED_SLOTS {
        let mut to_remove = pool.slots.len() - MAX_POOLED_SLOTS;
        pool.slots.retain(|slot| {
            if to_remove > 0 && slot.in_use_by.is_none() {
                commands.entity(slot.entity).despawn();
                to_remove -= 1;
                false
            } else {
                true
            }
        });
    }
}

/// Synchronizes pooled procedural 3D Traffic Light (APILL) entities & road stop lines across
/// Plot Editor, Editor Preview, Play Skenario, and Layar Besar.
#[allow(clippy::too_many_arguments)]
fn sync_procedural_traffic_lights(
    commands: &mut Commands,
    state: &AppState,
    live_signal_statuses: &HashMap<Uuid, TrafficSignalLiveStatus>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    pool: &mut TrafficVisualPool,
    light_tf_q: &mut Query<
        (&mut Transform, &mut Visibility),
        (With<TrafficLightVisualEntity>, Without<TrafficVehicleEntity>),
    >,
    lamp_mat_q: &mut Query<&mut MeshMaterial3d<StandardMaterial>, With<TrafficLightLampPart>>,
) {
    let mut wanted: Vec<((Uuid, Uuid), TrafficLightVisualPose)> = Vec::new();
    for anim in &state.anims {
        if !is_traffic_signal_anim(anim) || state.hidden_entity_ids.contains(&anim.id) {
            continue;
        }
        if let Some(live) = live_signal_statuses.get(&anim.id) {
            for lp in &live.light_states {
                wanted.push(((anim.id, lp.light_id), lp.clone()));
            }
        } else {
            let cfg = parse_traffic_anim_config(anim);
            for lp in resolve_traffic_light_visual_poses(&cfg, state.geo_anchor, 0.0) {
                wanted.push(((anim.id, lp.light_id), lp));
            }
        }
    }

    let wanted_keys: HashSet<(Uuid, Uuid)> = wanted.iter().map(|(k, _)| *k).collect();
    // Despawn removed or hidden traffic light slots
    let stale_keys: Vec<(Uuid, Uuid)> = pool
        .light_slots
        .keys()
        .copied()
        .filter(|k| !wanted_keys.contains(k))
        .collect();
    for k in stale_keys {
        if let Some(slot) = pool.light_slots.remove(&k) {
            commands.entity(slot.root).despawn();
            commands.entity(slot.stop_line).despawn();
        }
    }

    if wanted.is_empty() {
        return;
    }

    pool.ensure_light_assets(meshes, materials);

    for (key, lp) in wanted {
        if !pool.light_slots.contains_key(&key) {
            pool.spawn_traffic_light_slot(commands, meshes, materials, key);
        }
        let assets = pool.light_assets.as_ref().unwrap();
        let red_mat = if lp.color == TrafficLightColor::Red {
            assets.red_on.clone()
        } else {
            assets.red_off.clone()
        };
        let yellow_mat = if lp.color == TrafficLightColor::Yellow {
            assets.yellow_on.clone()
        } else {
            assets.yellow_off.clone()
        };
        let green_mat = if lp.color == TrafficLightColor::Green {
            assets.green_on.clone()
        } else {
            assets.green_off.clone()
        };
        let beacon_mat = match lp.color {
            TrafficLightColor::Red => assets.red_on.clone(),
            TrafficLightColor::Yellow => assets.yellow_on.clone(),
            TrafficLightColor::Green => assets.green_on.clone(),
        };

        let slot = pool.light_slots.get_mut(&key).unwrap();

        let pole_rot = Quat::from_euler(
            EulerRot::YXZ,
            lp.rot_deg[1].to_radians(),
            lp.rot_deg[0].to_radians(),
            lp.rot_deg[2].to_radians(),
        );
        let pole_tf = Transform {
            translation: Vec3::from_array(lp.pos),
            rotation: pole_rot,
            scale: Vec3::new(
                lp.scale[0].max(0.15),
                lp.scale[1].max(0.15),
                lp.scale[2].max(0.15),
            ),
        };
        let vis = Visibility::Visible;
        if let Ok((mut tf, mut v)) = light_tf_q.get_mut(slot.root) {
            *tf = pole_tf;
            *v = vis;
        } else {
            commands.entity(slot.root).insert((pole_tf, vis));
        }

        // Update 3D white painted road stop-line bar across the bound lane
        let a = Vec3::from_array(lp.stop_line_a);
        let b = Vec3::from_array(lp.stop_line_b);
        let span = b - a;
        let line_len = Vec2::new(span.x, span.z).length();
        let (sl_tf, sl_vis) = if lp.enabled && line_len >= 0.4 {
            let mid = (a + b) * 0.5 + Vec3::Y * 0.05;
            // Local +X of `stop_line_mesh` stretches across `a -> b`
            let yaw = (-span.z).atan2(span.x);
            (
                Transform {
                    translation: mid,
                    rotation: Quat::from_rotation_y(yaw),
                    scale: Vec3::new(line_len, 1.0, 1.0),
                },
                Visibility::Visible,
            )
        } else {
            (Transform::default(), Visibility::Hidden)
        };
        if let Ok((mut tf, mut v)) = light_tf_q.get_mut(slot.stop_line) {
            *tf = sl_tf;
            *v = sl_vis;
        } else {
            commands.entity(slot.stop_line).insert((sl_tf, sl_vis));
        }

        // Swap emissive lamp materials whenever color changes (or on first frame)
        if slot.last_color != Some(lp.color) {
            slot.last_color = Some(lp.color);
            for (lamp_ent, mat_handle) in [
                (slot.red_lamp, red_mat),
                (slot.yellow_lamp, yellow_mat),
                (slot.green_lamp, green_mat),
                (slot.beacon_lamp, beacon_mat),
            ] {
                if let Ok(mut mat) = lamp_mat_q.get_mut(lamp_ent) {
                    mat.0 = mat_handle;
                } else {
                    commands.entity(lamp_ent).insert(MeshMaterial3d(mat_handle));
                }
            }
        }
    }
}

/// Spawns, updates, animates (lift/lower arm + glowing lamp), and cleans up procedural 3D
/// Boom Barriers (*Palang Pintu*) for all visible `Gate Tiket` (`traffic_gate`) animations.
#[allow(clippy::too_many_arguments)]
fn sync_procedural_gate_barriers(
    commands: &mut Commands,
    state: &AppState,
    live_barriers: &HashMap<Uuid, Vec<GateBarrierVisualPose>>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    pool: &mut TrafficVisualPool,
    light_tf_q: &mut Query<
        (&mut Transform, &mut Visibility),
        (With<TrafficLightVisualEntity>, Without<TrafficVehicleEntity>),
    >,
    lamp_mat_q: &mut Query<&mut MeshMaterial3d<StandardMaterial>, With<TrafficLightLampPart>>,
) {
    let mut wanted: Vec<((Uuid, Uuid), GateBarrierVisualPose)> = Vec::new();
    for anim in &state.anims {
        if (!is_traffic_gate_anim(anim) && !is_traffic_port_anim(anim))
            || state.hidden_entity_ids.contains(&anim.id)
        {
            continue;
        }
        if let Some(live_list) = live_barriers.get(&anim.id) {
            for bp in live_list {
                wanted.push(((anim.id, bp.booth_id), bp.clone()));
            }
        } else if is_traffic_gate_anim(anim) {
            let cfg = parse_traffic_gate_config(anim);
            for bp in resolve_idle_gate_barrier_poses(&cfg, state.geo_anchor) {
                wanted.push(((anim.id, bp.booth_id), bp));
            }
        } else if is_traffic_port_anim(anim) {
            let cfg = parse_traffic_port_config(anim);
            for bp in TrafficPortRuntime::sample_static_barrier_preview(&cfg, state.geo_anchor) {
                wanted.push(((anim.id, bp.booth_id), bp));
            }
        }
    }

    let wanted_keys: HashSet<(Uuid, Uuid)> = wanted.iter().map(|(k, _)| *k).collect();
    let stale_keys: Vec<(Uuid, Uuid)> = pool
        .barrier_slots
        .keys()
        .copied()
        .filter(|k| !wanted_keys.contains(k))
        .collect();
    for k in stale_keys {
        if let Some(slot) = pool.barrier_slots.remove(&k) {
            commands.entity(slot.root).despawn();
            commands.entity(slot.stop_line).despawn();
        }
    }

    if wanted.is_empty() {
        return;
    }

    pool.ensure_barrier_assets(meshes, materials);

    for (key, bp) in wanted {
        if !pool.barrier_slots.contains_key(&key) {
            pool.spawn_gate_barrier_slot(commands, meshes, materials, key);
        }
        let la = pool.light_assets.as_ref().unwrap();
        let orb_mat = match bp.lamp_color {
            TrafficLightColor::Red => la.red_on.clone(),
            TrafficLightColor::Yellow => la.yellow_on.clone(),
            TrafficLightColor::Green => la.green_on.clone(),
        };

        let slot = pool.barrier_slots.get_mut(&key).unwrap();
        let yaw_rad = bp.yaw_deg.to_radians();
        let sc = bp.scale.clamp(0.05, 20.0);
        let root_tf = Transform {
            translation: Vec3::from_array(bp.cabinet_pos),
            rotation: Quat::from_rotation_y(yaw_rad),
            scale: Vec3::splat(sc),
        };
        if let Ok((mut tf, mut vis)) = light_tf_q.get_mut(slot.root) {
            *tf = root_tf;
            *vis = Visibility::Visible;
        } else {
            commands
                .entity(slot.root)
                .insert((root_tf, Visibility::Visible));
        }

        // Smooth boom arm rotation: 0 deg = flat closed across lane, +82 deg = raised upright open!
        let lift_rad = (bp.open_fraction.clamp(0.0, 1.0) * 82.0_f32).to_radians();
        // `bp.arm_length_m` is already the scaled world width (`barrier_width_m * sc`),
        // so dividing by `sc` gives the local X span which scales back cleanly to `bp.arm_length_m`.
        let arm_local_len = (bp.arm_length_m / sc).clamp(0.2, 60.0);
        let pivot_tf = Transform {
            translation: Vec3::new(0.0, 1.02, 0.0),
            rotation: Quat::from_rotation_z(lift_rad),
            scale: Vec3::new(arm_local_len, 1.0, 1.0),
        };
        if let Ok((mut tf, mut vis)) = light_tf_q.get_mut(slot.arm_pivot) {
            *tf = pivot_tf;
            *vis = Visibility::Visible;
        } else {
            commands
                .entity(slot.arm_pivot)
                .insert((pivot_tf, Visibility::Visible));
        }

        // Painted white stop line across the lane (scales proportionally with barrier scale)
        let fwd = Vec3::new(yaw_rad.sin(), 0.0, yaw_rad.cos());
        let sl_pos = Vec3::from_array(bp.stop_center) - fwd * (0.9 * sc) + Vec3::Y * 0.05;
        let sl_tf = Transform {
            translation: sl_pos,
            rotation: Quat::from_rotation_y(yaw_rad),
            scale: Vec3::new(bp.arm_length_m.max(0.2), 1.0, sc.clamp(0.1, 20.0)),
        };
        if let Ok((mut tf, mut vis)) = light_tf_q.get_mut(slot.stop_line) {
            *tf = sl_tf;
            *vis = Visibility::Visible;
        } else {
            commands
                .entity(slot.stop_line)
                .insert((sl_tf, Visibility::Visible));
        }

        // Toggle & size optional 3D Canopy Roof + Ticket Booth Box (`WithRoofAndBooth` vs `NoRoof`)
        let show_canopy = bp.style == GateBarrierStyle::WithRoofAndBooth;
        let canopy_vis = if show_canopy {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Ok((_, mut vis)) = light_tf_q.get_mut(slot.canopy_root) {
            *vis = canopy_vis;
        } else {
            commands.entity(slot.canopy_root).insert(canopy_vis);
        }
        if show_canopy {
            let left_x = arm_local_len + 0.34;
            let canopy_min_x = -1.78_f32;
            let canopy_max_x = left_x + 0.42;
            let canopy_w = (canopy_max_x - canopy_min_x).max(2.6);
            let canopy_cx = 0.5 * (canopy_min_x + canopy_max_x);

            let lp_tf = Transform::from_xyz(left_x, 0.0, -0.88);
            if let Ok((mut tf, _)) = light_tf_q.get_mut(slot.left_pillar) {
                *tf = lp_tf;
            } else {
                commands.entity(slot.left_pillar).insert(lp_tf);
            }

            let roof_tf = Transform::from_xyz(canopy_cx, 4.76, -0.62)
                .with_scale(Vec3::new(canopy_w, 0.36, 3.45));
            if let Ok((mut tf, _)) = light_tf_q.get_mut(slot.canopy_roof) {
                *tf = roof_tf;
            } else {
                commands.entity(slot.canopy_roof).insert(roof_tf);
            }

            let fascia_tf = Transform::from_xyz(canopy_cx, 4.74, -0.62)
                .with_scale(Vec3::new(canopy_w + 0.08, 0.22, 3.53));
            if let Ok((mut tf, _)) = light_tf_q.get_mut(slot.canopy_fascia) {
                *tf = fascia_tf;
            } else {
                commands.entity(slot.canopy_fascia).insert(fascia_tf);
            }

            let sign_tf = Transform::from_xyz(arm_local_len * 0.5, 4.34, -2.35);
            if let Ok((mut tf, _)) = light_tf_q.get_mut(slot.canopy_sign) {
                *tf = sign_tf;
            } else {
                commands.entity(slot.canopy_sign).insert(sign_tf);
            }
        }

        if slot.last_color != Some(bp.lamp_color) {
            slot.last_color = Some(bp.lamp_color);
            if let Ok(mut mat) = lamp_mat_q.get_mut(slot.lamp_orb) {
                mat.0 = orb_mat.clone();
            } else {
                commands
                    .entity(slot.lamp_orb)
                    .insert(MeshMaterial3d(orb_mat.clone()));
            }
            if let Ok(mut mat) = lamp_mat_q.get_mut(slot.canopy_sign_lamp) {
                mat.0 = orb_mat;
            } else {
                commands
                    .entity(slot.canopy_sign_lamp)
                    .insert(MeshMaterial3d(orb_mat));
            }
        }
    }
}
