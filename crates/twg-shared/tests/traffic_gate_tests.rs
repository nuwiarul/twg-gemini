use twg_shared::{
    geo::GeoAnchor,
    traffic_anim::{TrafficLightColor, TrafficVehicleEntry},
    traffic_gate::{
        GateBoothLane, GateLaneRef, GateLiveAction, GatePresetKind, GateSimpleLane,
        GateTrafficCondition, TrafficGateConfig, TrafficGateSimEngine, build_parallel_booth_lane,
        resolve_idle_gate_barrier_poses,
    },
};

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

fn sample_toll_config(anchor: GeoAnchor, condition: GateTrafficCondition) -> TrafficGateConfig {
    let booth1 = GateBoothLane::new(
        "Gardu 1",
        vec![pt(anchor, -20.0, 0.0), pt(anchor, 40.0, 0.0)],
    );
    let booth2 = build_parallel_booth_lane(&booth1, 4.5, true, "Gardu 2").unwrap();
    let booth3 = build_parallel_booth_lane(&booth2, 4.5, true, "Gardu 3").unwrap();

    TrafficGateConfig {
        preset: GatePresetKind::TollGate,
        initial_condition: condition,
        approach_lanes: vec![GateSimpleLane::new(
            "Pendekat 1",
            vec![pt(anchor, -90.0, 4.5), pt(anchor, -32.0, 4.5)],
        )],
        booth_lanes: vec![booth1, booth2, booth3],
        exit_lanes: vec![GateSimpleLane::new(
            "Keluar 1",
            vec![pt(anchor, 52.0, 4.5), pt(anchor, 110.0, 4.5)],
        )],
        vehicle_pool: sample_pool(),
        ..Default::default()
    }
}

#[test]
fn barrier_lifts_up_and_lowers_down_during_service() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let cfg = sample_toll_config(anchor, GateTrafficCondition::Smooth);
    assert!(cfg.has_playable_setup());

    let idle = resolve_idle_gate_barrier_poses(&cfg, anchor);
    assert_eq!(idle.len(), 3);
    assert!(idle.iter().all(|b| b.open_fraction == 0.0));

    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);
    let mut saw_processing_yellow = false;
    let mut saw_raised_green = false;
    let mut saw_lowered_after_pass = false;

    for step in 1..=250 {
        eng.advance_to(step as f64 * 0.1, &[]);
        for bp in eng.barrier_poses() {
            if bp.lamp_color == TrafficLightColor::Yellow {
                saw_processing_yellow = true;
            }
            if bp.open_fraction > 0.9 && bp.lamp_color == TrafficLightColor::Green {
                saw_raised_green = true;
            }
            if saw_raised_green && bp.open_fraction < 0.05 && eng.live_status().total_passed > 0 {
                saw_lowered_after_pass = true;
            }
        }
    }

    assert!(saw_processing_yellow, "Expected yellow scanning phase at booth");
    assert!(saw_raised_green, "Expected 3D boom barrier to lift up (>0.9)");
    assert!(
        saw_lowered_after_pass,
        "Expected 3D boom barrier to lower back down after vehicle passed"
    );
    assert!(eng.live_status().total_passed >= 3);
}

#[test]
fn live_switch_congested_to_smooth_and_free_flow_syncs_deterministically() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let cfg = sample_toll_config(anchor, GateTrafficCondition::Congested);

    let mut op = TrafficGateSimEngine::new(&cfg, anchor);
    let mut big = TrafficGateSimEngine::new(&cfg, anchor);

    // Initially congested with prefill queues!
    assert_eq!(op.live_status().condition, GateTrafficCondition::Congested);
    assert!(op.live_status().queued_vehicles >= 8);

    let events = vec![
        (
            5.0,
            GateLiveAction::SetBoothOpen {
                booth_idx: 1,
                is_open: false,
            },
        ),
        (
            12.0,
            GateLiveAction::SetCondition {
                condition: GateTrafficCondition::Smooth,
            },
        ),
        (16.0, GateLiveAction::SetFreeFlow { active: true }),
    ];

    op.advance_to(18.0, &events);
    big.advance_to(18.0, &events);

    let st = op.live_status();
    assert_eq!(st.condition, GateTrafficCondition::Smooth);
    assert!(st.free_flow_active);
    assert!(!st.booths[1].is_open, "Booth 2 should be closed by live command");
    assert!(st.booths[0].open_fraction > 0.9, "Open booth should stay raised in Free Flow");
    assert!(st.booths[1].open_fraction < 0.05, "Closed booth should remain lowered");

    // Bit-identical Operator vs Layar Besar
    let p1 = op.active_poses();
    let p2 = big.active_poses();
    assert_eq!(p1.len(), p2.len());
    for (a, b) in p1.iter().zip(p2.iter()) {
        assert_eq!(a.vehicle_id, b.vehicle_id);
        assert_eq!(a.x.to_bits(), b.x.to_bits());
        assert_eq!(a.z.to_bits(), b.z.to_bits());
    }
}

#[test]
fn gate_lane_ref_roundtrip() {
    for r in [
        GateLaneRef::Approach(0),
        GateLaneRef::Booth(3),
        GateLaneRef::Exit(1),
    ] {
        assert_eq!(GateLaneRef::decode(r.encode()), r);
    }
}

#[test]
fn congested_mode_fills_transition_bridges_without_gap_or_overlap() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    // Geometry matching user's 2-booth toll plaza with ~22m fan-out transition zone:
    // Approach: x = -90 .. -22 (z = 2.0)
    // Transition bridges (light blue): x = -22 .. 0 (~22m long)
    // Booths: x = 0 .. 30 (z = 0.0 and z = 4.0), gate at 50% (x = 15)
    let booth1 = GateBoothLane::new("Gardu 1", vec![pt(anchor, 0.0, 0.0), pt(anchor, 30.0, 0.0)]);
    let booth2 = GateBoothLane::new("Gardu 2", vec![pt(anchor, 0.0, 4.0), pt(anchor, 30.0, 4.0)]);
    let cfg = TrafficGateConfig {
        preset: GatePresetKind::TollGate,
        initial_condition: GateTrafficCondition::Congested,
        approach_lanes: vec![GateSimpleLane::new(
            "Pendekat 1",
            vec![pt(anchor, -90.0, 2.0), pt(anchor, -22.0, 2.0)],
        )],
        booth_lanes: vec![booth1, booth2],
        exit_lanes: vec![],
        vehicle_pool: sample_pool(),
        prefill_on_congested: true,
        ..Default::default()
    };

    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);

    // 1. Right at t=0, light-blue transition zone (x in -21.0 .. -1.0) MUST be populated!
    let poses_t0 = eng.active_poses();
    let in_bridge_t0 = poses_t0
        .iter()
        .filter(|p| p.x > -21.0 && p.x < -1.0)
        .count();
    assert!(
        in_bridge_t0 >= 3,
        "Expected light-blue transition bridges to be filled at t=0 in Congested mode, got {in_bridge_t0}"
    );

    // 2. Run 30s of Congested playback: transition bridges must remain filled, cars must pass,
    //    and NO two vehicles may ever overlap in 2D XZ.
    for step in 1..=300 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let poses = eng.active_poses();

        let in_bridge = poses.iter().filter(|p| p.x > -21.0 && p.x < -1.0).count();
        assert!(
            in_bridge >= 2,
            "At t={t:.1}s, expected transition bridges to stay filled during congestion, got {in_bridge}"
        );

        for i in 0..poses.len() {
            for j in (i + 1)..poses.len() {
                let dx = (poses[i].x - poses[j].x) as f64;
                let dz = (poses[i].z - poses[j].z) as f64;
                // Lateral separation > 1.9m means side-by-side in parallel booths; otherwise longitudinal must be >= 4.2m
                if dz.abs() < 1.9 {
                    assert!(
                        dx.abs() >= 3.8,
                        "Overlap detected at t={t:.1}s between veh {} ({:.2},{:.2}) and veh {} ({:.2},{:.2})",
                        poses[i].vehicle_id,
                        poses[i].x,
                        poses[i].z,
                        poses[j].vehicle_id,
                        poses[j].x,
                        poses[j].z
                    );
                }
            }
        }
    }

    assert!(
        eng.live_status().total_passed >= 4,
        "Expected congested booths to keep processing vehicles through barriers, got {}",
        eng.live_status().total_passed
    );
}

#[test]
fn free_flow_from_congested_merges_cleanly_at_exit_without_pileup() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    // 2 parallel booths merging into 1 exit lane with a tight 10m exit merge bridge,
    // starting in Congested mode and activating Free Flow at t=2.0s!
    let booth1 = GateBoothLane::new("Gardu 1", vec![pt(anchor, 0.0, 0.0), pt(anchor, 28.0, 0.0)]);
    let booth2 = GateBoothLane::new("Gardu 2", vec![pt(anchor, 0.0, 4.0), pt(anchor, 28.0, 4.0)]);
    let cfg = TrafficGateConfig {
        preset: GatePresetKind::TollGate,
        initial_condition: GateTrafficCondition::Congested,
        approach_lanes: vec![GateSimpleLane::new(
            "Pendekat 1",
            vec![pt(anchor, -80.0, 2.0), pt(anchor, -18.0, 2.0)],
        )],
        booth_lanes: vec![booth1, booth2],
        exit_lanes: vec![GateSimpleLane::new(
            "Keluar 1",
            vec![pt(anchor, 38.0, 2.0), pt(anchor, 110.0, 2.0)],
        )],
        vehicle_pool: sample_pool(),
        prefill_on_congested: true,
        ..Default::default()
    };

    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);
    let events = vec![(2.0, GateLiveAction::SetFreeFlow { active: true })];

    // Simulate 25 seconds of continuous Free Flow draining from both booths into 1 exit lane
    for step in 1..=250 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &events);
        let poses = eng.active_poses();

        for i in 0..poses.len() {
            for j in (i + 1)..poses.len() {
                let dx = (poses[i].x - poses[j].x) as f64;
                let dz = (poses[i].z - poses[j].z) as f64;
                if dz.abs() < 1.9 {
                    assert!(
                        dx.abs() >= 3.8,
                        "Exit pileup/overlap at t={t:.1}s between veh {} ({:.2},{:.2}) and veh {} ({:.2},{:.2})",
                        poses[i].vehicle_id,
                        poses[i].x,
                        poses[i].z,
                        poses[j].vehicle_id,
                        poses[j].x,
                        poses[j].z
                    );
                }
            }
        }
    }

    assert!(
        eng.live_status().total_passed >= 15,
        "Expected high Free Flow throughput without exit deadlock, got {}",
        eng.live_status().total_passed
    );
}

#[test]
fn gate_stop_spawn_drains_to_zero_and_resume_spawns_again() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let cfg = sample_toll_config(anchor, GateTrafficCondition::Smooth);
    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);

    let events = vec![
        (2.0, GateLiveAction::SetSpawnPaused { paused: true }),
        (2.0, GateLiveAction::SetFreeFlow { active: true }),
        (35.0, GateLiveAction::SetSpawnPaused { paused: false }),
    ];

    eng.advance_to(30.0, &events);
    let st_empty = eng.live_status();
    assert!(st_empty.spawn_paused);
    assert_eq!(
        st_empty.total_vehicles, 0,
        "All vehicles should drain to 0 when Stop Spawn + Free Flow is active"
    );

    eng.advance_to(45.0, &events);
    let st_resumed = eng.live_status();
    assert!(!st_resumed.spawn_paused);
    assert!(
        st_resumed.total_vehicles > 0,
        "Vehicles should spawn again after Resume Spawn"
    );
}
