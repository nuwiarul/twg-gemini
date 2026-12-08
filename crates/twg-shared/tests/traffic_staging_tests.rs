use twg_shared::{
    geo::GeoAnchor,
    traffic_anim::TrafficVehicleEntry,
    traffic_staging::{
        BufferEntryMode, StagingLane, StagingLaneRef, StagingLayoutMode, StagingLiveAction,
        StagingPairedLane, TrafficStagingConfig, TrafficStagingSimEngine,
        build_auto_blue_feeder_lane, build_parallel_staging_lane, preview_auto_56_67_bridges,
        preview_auto_zone34_bridges,
    },
};
use uuid::Uuid;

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

fn sample_port_config(anchor: GeoAnchor) -> TrafficStagingConfig {
    TrafficStagingConfig {
        stage_12_lanes: vec![StagingLane::new(
            "Pendekat 1",
            vec![pt(anchor, -120.0, 20.0), pt(anchor, -60.0, 0.0)],
        )],
        stage_23_lanes: vec![
            StagingLane::new(
                "Jalur D",
                vec![pt(anchor, -55.0, -15.0), pt(anchor, -10.0, -15.0)],
            ),
            StagingLane::new(
                "Jalur E",
                vec![pt(anchor, -55.0, -5.0), pt(anchor, -10.0, -5.0)],
            ),
            StagingLane::new(
                "Jalur F",
                vec![pt(anchor, -55.0, 5.0), pt(anchor, -10.0, 5.0)],
            ),
            StagingLane::new(
                "Jalur G",
                vec![pt(anchor, -55.0, 15.0), pt(anchor, -10.0, 15.0)],
            ),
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
fn point7_pauses_drains_batch_and_repeats() {
    let anchor = GeoAnchor::new(114.435, -8.165);
    let cfg = sample_port_config(anchor);
    assert!(cfg.has_playable_setup());
    assert!(cfg.missing_parts_labels().is_empty());

    // Auto zone 3-4 preview bridges: 4 x 3 = 12 smooth curves
    let bridges = preview_auto_zone34_bridges(&cfg, anchor);
    assert_eq!(bridges.len(), 12);

    let mut eng = TrafficStagingSimEngine::new(&cfg, anchor);
    let st0 = eng.live_status();
    assert!(!st0.exit_is_draining);
    assert_eq!(st0.total_exited, 0);
    assert_eq!(st0.count_34_crossing, 0);

    // Still holding at t = 2.0s (pause is 4.0s)
    eng.advance_to(2.0);
    let st2 = eng.live_status();
    assert!(!st2.exit_is_draining);
    assert_eq!(st2.total_exited, 0);

    // At t = 5.0s, gate is Draining
    eng.advance_to(5.0);
    assert!(eng.live_status().exit_is_draining);

    // Verify Zone 3-4 gets used during drain and gate returns to Holding after 10 exits
    let mut saw_crossing_34 = false;
    let mut saw_return_to_holding = false;
    for step in 51..=600 {
        let t = step as f64 * 0.1;
        eng.advance_to(t);
        let st = eng.live_status();
        if st.count_34_crossing > 0 {
            saw_crossing_34 = true;
        }
        if st.total_exited >= 10 && !st.exit_is_draining {
            saw_return_to_holding = true;
            break;
        }
    }
    assert!(saw_crossing_34, "Expected vehicles to cross Zone 3-4 automatically");
    assert!(
        saw_return_to_holding,
        "Expected gate to pause again after exiting 10 vehicles (total_exited={})",
        eng.live_status().total_exited
    );

    // Second wave should also drain more vehicles
    eng.advance_to(110.0);
    assert!(
        eng.live_status().total_exited > 10,
        "Expected second wave to drain beyond 10 (got {})",
        eng.live_status().total_exited
    );
}

#[test]
fn round_robin_remembers_lane_b_across_full_pause() {
    let anchor = GeoAnchor::new(114.435, -8.165);
    let mut cfg = sample_port_config(anchor);
    // Cap Stage 6-7 to 3 vehicles, exit batch = 3, RR 5-6 batch = 2:
    // After 3 vehicles exit: A sends 2 (1/2, 2/2 -> switch to B), B sends 1 (1/2) -> 6-7 is FULL!
    // Cursor MUST stay on Jalur B (1/2) while 6-7 is full & holding!
    cfg.max_vehicles_per_67_lane = 3;
    cfg.exit_batch_count = 3;
    cfg.exit_pause_sec = 4.0;
    cfg.stage56_batch_size = 2;

    let mut eng = TrafficStagingSimEngine::new(&cfg, anchor);
    let mut saw_paused_on_b = false;
    for step in 1..=350 {
        eng.advance_to(step as f64 * 0.1);
        let st = eng.live_status();
        if st.total_exited >= 3
            && !st.exit_is_draining
            && st.rr_56_lane_name == "Jalur B"
            && st.rr_56_sent_in_turn == 1
        {
            saw_paused_on_b = true;
            break;
        }
    }
    assert!(
        saw_paused_on_b,
        "Expected RR 5-6 cursor to remain on Jalur B (1/2) when 6-7 filled up; got lane={} sent={}",
        eng.live_status().rr_56_lane_name,
        eng.live_status().rr_56_sent_in_turn
    );
}

#[test]
fn backpressure_halts_point1_spawning_when_full() {
    let anchor = GeoAnchor::new(114.435, -8.165);
    let mut cfg = sample_port_config(anchor);
    cfg.prefill_initial = true;
    cfg.exit_pause_sec = 30.0; // Hold Point 7 closed for 30s
    let mut eng = TrafficStagingSimEngine::new(&cfg, anchor);
    let initial_total = eng.live_status().total_vehicles;
    eng.advance_to(10.0);
    let after_total = eng.live_status().total_vehicles;
    assert!(eng.live_status().spawn_blocked_backpressure);
    assert_eq!(
        initial_total, after_total,
        "Point 1 must NOT spawn extra vehicles while backed up"
    );
}

#[test]
fn deterministic_operator_vs_layar_besar() {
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
fn lane_ref_roundtrip() {
    for r in [
        StagingLaneRef::Stage12(0),
        StagingLaneRef::Stage23(4),
        StagingLaneRef::Stage45(2),
        StagingLaneRef::Stage56(2),
        StagingLaneRef::Stage67(0),
        StagingLaneRef::Bypass(2),
    ] {
        assert_eq!(StagingLaneRef::decode(r.encode()), r);
    }
}

/// Models the exact Gilimanuk street-grid layout where 3 parallel horizontal 5-6 lanes (A, B, C)
/// stop at a SINGLE vertical collector street that is drawn once as Stage 6-7 (no double lines!).
#[test]
fn t_junction_shared_trunk_merges_abc_without_overlap() {
    let anchor = GeoAnchor::new(114.435, -8.165);
    let cfg = TrafficStagingConfig {
        stage_12_lanes: vec![StagingLane::new(
            "Pendekat 1",
            vec![pt(anchor, -160.0, 40.0), pt(anchor, -110.0, 40.0)],
        )],
        stage_23_lanes: vec![
            StagingLane::new("Jalur D", vec![pt(anchor, -100.0, 0.0), pt(anchor, -60.0, 0.0)]),
            StagingLane::new("Jalur E", vec![pt(anchor, -100.0, 40.0), pt(anchor, -60.0, 40.0)]),
            StagingLane::new("Jalur F", vec![pt(anchor, -100.0, 80.0), pt(anchor, -60.0, 80.0)]),
        ],
        stage_456_lanes: vec![
            // Top horizontal street A stops at x = -2 (right before vertical road x = 0, z = 0)
            StagingPairedLane {
                id: Uuid::new_v4(),
                name: "Jalur A".into(),
                stage_45_geom: vec![pt(anchor, -45.0, 0.0), pt(anchor, -25.0, 0.0)],
                stage_56_geom: vec![pt(anchor, -25.0, 0.0), pt(anchor, -2.0, 0.0)],
                enabled: true,
            },
            // Middle horizontal street B stops at x = -2, z = 40 (NO overlapping vertical leg!)
            StagingPairedLane {
                id: Uuid::new_v4(),
                name: "Jalur B".into(),
                stage_45_geom: vec![pt(anchor, -45.0, 40.0), pt(anchor, -25.0, 40.0)],
                stage_56_geom: vec![pt(anchor, -25.0, 40.0), pt(anchor, -2.0, 40.0)],
                enabled: true,
            },
            // Bottom horizontal street C stops at x = -2, z = 80
            StagingPairedLane {
                id: Uuid::new_v4(),
                name: "Jalur C".into(),
                stage_45_geom: vec![pt(anchor, -45.0, 80.0), pt(anchor, -25.0, 80.0)],
                stage_56_geom: vec![pt(anchor, -25.0, 80.0), pt(anchor, -2.0, 80.0)],
                enabled: true,
            },
        ],
        // ONE single 6-7 line starting at top (0, 0) -> down vertical street past B (0, 40) & C (0, 80) -> east to Point 7 (100, 80)!
        stage_67_lanes: vec![StagingLane::new(
            "Jalur 6-7 Tunggal",
            vec![
                pt(anchor, 0.0, 0.0),
                pt(anchor, 0.0, 40.0),
                pt(anchor, 0.0, 80.0),
                pt(anchor, 100.0, 80.0),
            ],
        )],
        vehicle_pool: sample_pool(),
        exit_pause_sec: 3.0,
        exit_batch_count: 10,
        stage23_batch_size: 2,
        stage56_batch_size: 2,
        round_robin_switch_pause_sec: 0.35,
        cruise_speed_mps: 9.0,
        crossing_speed_mps: 7.0,
        min_safe_gap_m: 2.0,
        spawn_interval_sec: 1.0,
        prefill_initial: true,
        seed: 777777,
        ..Default::default()
    };

    // Verify 3 distinct auto-projected merge points along the single 6-7 line (z = 0, 40, 80)
    let previews = preview_auto_56_67_bridges(&cfg, anchor);
    assert_eq!(previews.len(), 3);
    assert!((previews[0].1[2] - 0.0).abs() < 1.5, "A should merge near z=0");
    assert!((previews[1].1[2] - 40.0).abs() < 1.5, "B should merge near z=40");
    assert!((previews[2].1[2] - 80.0).abs() < 1.5, "C should merge near z=80");

    let mut eng = TrafficStagingSimEngine::new(&cfg, anchor);
    let mut saw_a = false;
    let mut saw_b = false;
    let mut saw_c = false;

    for step in 1..=800 {
        let t = step as f64 * 0.1;
        eng.advance_to(t);
        let st = eng.live_status();
        match st.rr_56_lane_name.as_str() {
            "Jalur A" => saw_a = true,
            "Jalur B" => saw_b = true,
            "Jalur C" => saw_c = true,
            _ => {}
        }
        // Check zero vehicle stacking/overlap on the shared vertical road (x near 0, 0 <= z <= 80)
        let poses = eng.active_poses();
        let on_vertical: Vec<_> = poses
            .iter()
            .filter(|p| p.x.abs() < 1.0 && p.z >= 1.0 && p.z <= 79.0 && p.fade_scale > 0.99)
            .collect();
        for i in 0..on_vertical.len() {
            for j in (i + 1)..on_vertical.len() {
                let d = ((on_vertical[i].x - on_vertical[j].x).powi(2)
                    + (on_vertical[i].z - on_vertical[j].z).powi(2))
                .sqrt();
                assert!(
                    d >= 3.8,
                    "Vehicles overlapped on shared vertical trunk at t={t:.1}s: d={d:.2}m (z1={:.1}, z2={:.1})",
                    on_vertical[i].z,
                    on_vertical[j].z
                );
            }
        }
    }

    assert!(saw_a && saw_b && saw_c, "Expected all 3 lanes A, B, C to take turns merging into 6-7");
    assert!(
        eng.live_status().total_exited >= 10,
        "Expected vehicles to flow cleanly through Point 7 (exited={})",
        eng.live_status().total_exited
    );

    // Regression check: when Point 7 returns to Holding after a wave and settles for a few seconds,
    // upstream sections of 6-7 (0..80m along vertical road) MUST be backfilled with queued vehicles
    // rather than sitting empty while waiting for C's turn!
    let mut verified_filled_during_hold = false;
    for step in 200..=1200 {
        let t = step as f64 * 0.1;
        eng.advance_to(t);
        let st = eng.live_status();
        if !st.exit_is_draining && st.exit_pause_remaining_sec < 0.5 && st.total_exited >= 10 {
            let poses = eng.active_poses();
            let top_half_cnt = poses
                .iter()
                .filter(|p| p.x.abs() < 2.0 && p.z >= 0.0 && p.z <= 42.0)
                .count();
            let mid_half_cnt = poses
                .iter()
                .filter(|p| p.x.abs() < 2.0 && p.z > 42.0 && p.z <= 80.0)
                .count();
            assert!(
                top_half_cnt >= 3 && mid_half_cnt >= 3,
                "Expected empty upper 6-7 vertical road to be backfilled during Holding (t={t:.1}s, top={top_half_cnt}, mid={mid_half_cnt})"
            );
            verified_filled_during_hold = true;
            break;
        }
    }
    assert!(
        verified_filled_during_hold,
        "Expected to observe a settled Holding phase after wave 1"
    );
}

#[test]
fn staging_stop_spawn_drains_and_resumes() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_port_config(anchor);
    cfg.prefill_initial = false;
    cfg.exit_pause_sec = 0.5;
    cfg.exit_batch_count = 20;
    cfg.cruise_speed_mps = 14.0;
    cfg.crossing_speed_mps = 12.0;

    let mut eng = TrafficStagingSimEngine::new(&cfg, anchor);
    let events = vec![
        (
            4.0,
            twg_shared::traffic_staging::StagingLiveAction::SetSpawnPaused { paused: true },
        ),
        (
            70.0,
            twg_shared::traffic_staging::StagingLiveAction::SetSpawnPaused { paused: false },
        ),
    ];

    eng.advance_to_with_events(65.0, &events);
    let st_empty = eng.live_status();
    assert!(st_empty.spawn_paused);
    assert_eq!(
        st_empty.total_vehicles, 0,
        "Expected all queued vehicles to drain completely to 0 when Stop Spawn is active"
    );
    assert!(st_empty.total_exited >= 2);

    eng.advance_to_with_events(78.0, &events);
    let st_resumed = eng.live_status();
    assert!(!st_resumed.spawn_paused);
    assert!(
        st_resumed.total_vehicles > 0,
        "Expected vehicles to resume spawning after Resume Spawn"
    );
}

fn sample_filter_bypass_config(anchor: GeoAnchor) -> TrafficStagingConfig {
    // Matches the user's exact 4-color diagram:
    // Orange (Spawn) -> Green (Filtered: Truck & Bus) OR Blue (3 parallel Buffer) -> Pink (L-collector)
    let orange = StagingLane::new(
        "Spawn 1",
        vec![pt(anchor, -95.0, 40.0), pt(anchor, -40.0, 40.0)],
    );
    let green = StagingLane::new(
        "Filter Hijau 1",
        vec![pt(anchor, -38.0, 40.0), pt(anchor, 65.0, 40.0)],
    );
    let blue1 = StagingLane::new(
        "Buffer 1",
        vec![pt(anchor, -38.0, 0.0), pt(anchor, 20.0, 0.0)],
    );
    let blue2 = build_parallel_staging_lane(&blue1, 12.0, true, "Buffer 2").unwrap();
    let blue3 = build_parallel_staging_lane(&blue2, 12.0, true, "Buffer 3").unwrap();
    let pink = StagingLane::new(
        "Akhir Pink 1",
        vec![
            pt(anchor, 22.0, 0.0),
            pt(anchor, 22.0, 12.0),
            pt(anchor, 22.0, 24.0),
            pt(anchor, 65.0, 24.0),
        ],
    );

    TrafficStagingConfig {
        layout_mode: StagingLayoutMode::FilterBypass,
        stage_12_lanes: vec![orange],
        bypass_lanes: vec![green],
        stage_23_lanes: vec![blue1, blue2, blue3],
        stage_67_lanes: vec![pink],
        bypass_model_paths: vec![
            "models/kendaraans/truck.glb".into(),
            "models/kendaraans/bus.glb".into(),
        ],
        vehicle_pool: vec![
            TrafficVehicleEntry {
                model_path: "models/kendaraans/avanza.glb".into(),
                name: "Avanza".into(),
                scale: 1.0,
                length_m: 4.5,
                weight: 2.0,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/truck.glb".into(),
                name: "Truk".into(),
                scale: 1.0,
                length_m: 8.0,
                weight: 1.0,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/bus.glb".into(),
                name: "Bus".into(),
                scale: 1.0,
                length_m: 9.5,
                weight: 1.0,
                rot_y_offset_deg: 0.0,
            },
        ],
        exit_pause_sec: 3.0,
        exit_batch_count: 5,
        green_exit_pause_sec: 2.5,
        green_exit_batch_count: 2,
        stage23_batch_size: 2,
        cruise_speed_mps: 9.0,
        crossing_speed_mps: 7.0,
        min_safe_gap_m: 2.0,
        spawn_interval_sec: 1.0,
        prefill_initial: true,
        seed: 909090,
        ..Default::default()
    }
}

#[test]
fn filter_bypass_routes_filtered_models_to_green_and_others_to_blue_pink_with_independent_holds() {
    let anchor = GeoAnchor::new(114.435, -8.165);
    let cfg = sample_filter_bypass_config(anchor);
    assert!(cfg.is_filter_bypass());
    assert!(cfg.has_playable_setup());

    // Auto-preview should project all 3 Blue lanes onto the L-shaped Pink collector
    let pink_merges = preview_auto_56_67_bridges(&cfg, anchor);
    assert_eq!(pink_merges.len(), 3);

    let mut eng = TrafficStagingSimEngine::new(&cfg, anchor);

    // At t = 1.0s (inside both hold durations), BOTH Green and Pink hold vehicles with 0 exited!
    eng.advance_to(1.0);
    let st1 = eng.live_status();
    assert!(st1.is_filter_bypass);
    assert_eq!(st1.total_exited_green, 0);
    assert_eq!(st1.total_exited_pink, 0);
    assert!(st1.count_bypass >= 3, "Green lane should be holding filtered vehicles");
    assert!(st1.count_23 >= 6, "Blue Buffer lanes should hold non-filtered vehicles");
    assert!(st1.count_67 >= 3, "Pink collector should hold non-filtered vehicles");

    // Advance 45 seconds and strictly verify vehicle-type filtering on BOTH branches!
    for step in 2..=450 {
        let t = step as f64 * 0.1;
        eng.advance_to(t);
        for p in eng.active_poses() {
            // Vehicles cleanly inside Green lane (x > -30, z > 36) MUST ONLY be Truck or Bus!
            if p.x > -30.0 && p.z > 36.0 {
                assert!(
                    p.model_path.contains("truck") || p.model_path.contains("bus"),
                    "At t={t:.1}s, non-filtered model '{}' entered Green bypass lane!",
                    p.model_path
                );
            }
            // Vehicles cleanly inside Blue/Pink buffer zone (x > -30, z < 28) MUST ONLY be Avanza!
            if p.x > -30.0 && p.z < 28.0 {
                assert!(
                    p.model_path.contains("avanza"),
                    "At t={t:.1}s, filtered model '{}' entered Blue/Pink buffer instead of Green!",
                    p.model_path
                );
            }
        }
    }

    let st_end = eng.live_status();
    assert!(
        st_end.total_exited_green >= 4,
        "Expected filtered vehicles to exit Green end after hold, got {}",
        st_end.total_exited_green
    );
    assert!(
        st_end.total_exited_pink >= 6,
        "Expected buffer vehicles to exit Pink end after hold, got {}",
        st_end.total_exited_pink
    );
}

#[test]
fn filter_bypass_live_green_and_pink_free_flow_syncs_deterministically() {
    let anchor = GeoAnchor::new(114.435, -8.165);
    let cfg = sample_filter_bypass_config(anchor);
    let mut op = TrafficStagingSimEngine::new(&cfg, anchor);
    let mut big = TrafficStagingSimEngine::new(&cfg, anchor);

    let events = vec![
        (2.0, StagingLiveAction::SetGreenFreeFlow { active: true }),
        (4.0, StagingLiveAction::SetPinkFreeFlow { active: true }),
    ];

    op.advance_to_with_events(18.0, &events);
    big.advance_to_with_events(18.0, &events);

    let st = op.live_status();
    assert!(st.green_free_flow);
    assert!(st.pink_free_flow);
    assert!(st.total_exited_green >= 5);
    assert!(st.total_exited_pink >= 8);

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
fn filter_bypass_shared_feeder_routes_along_editable_feeder_into_all_blue_lanes_without_overlap() {
    assert_eq!(
        StagingLaneRef::decode(StagingLaneRef::BlueFeeder(3).encode()),
        StagingLaneRef::BlueFeeder(3)
    );

    let anchor = GeoAnchor::new(114.435, -8.165);
    // Reproduce the user's exact street layout (highway on the right, 1 horizontal feeder going left,
    // 3 vertical Blue alleys going up into Pink!)
    let orange = StagingLane::new(
        "Spawn 1",
        vec![pt(anchor, 80.0, 50.0), pt(anchor, 80.0, 0.0)],
    );
    let green = StagingLane::new(
        "Filter Hijau 1",
        vec![pt(anchor, 80.0, -2.0), pt(anchor, 80.0, -70.0)],
    );
    let blue1 = StagingLane::new(
        "Buffer 1",
        vec![pt(anchor, 45.0, 0.0), pt(anchor, 45.0, -60.0)],
    );
    let blue2 = StagingLane::new(
        "Buffer 2",
        vec![pt(anchor, 10.0, 0.0), pt(anchor, 10.0, -60.0)],
    );
    let blue3 = StagingLane::new(
        "Buffer 3",
        vec![pt(anchor, -25.0, 0.0), pt(anchor, -25.0, -60.0)],
    );
    let pink = StagingLane::new(
        "Akhir Pink 1",
        vec![
            pt(anchor, -25.0, -63.0),
            pt(anchor, 10.0, -63.0),
            pt(anchor, 45.0, -63.0),
            pt(anchor, 45.0, -110.0),
        ],
    );

    let mut cfg = TrafficStagingConfig {
        layout_mode: StagingLayoutMode::FilterBypass,
        buffer_entry_mode: BufferEntryMode::SharedFeeder,
        stage_12_lanes: vec![orange],
        bypass_lanes: vec![green],
        stage_23_lanes: vec![blue1, blue2, blue3],
        stage_67_lanes: vec![pink],
        bypass_model_paths: vec!["models/kendaraans/truck.glb".into()],
        vehicle_pool: vec![
            TrafficVehicleEntry {
                model_path: "models/kendaraans/avanza.glb".into(),
                name: "Avanza".into(),
                scale: 1.0,
                length_m: 4.5,
                weight: 2.0,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/bus.glb".into(),
                name: "Bus".into(),
                scale: 1.0,
                length_m: 11.0,
                weight: 1.5,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/truck.glb".into(),
                name: "Truck".into(),
                scale: 1.0,
                length_m: 9.0,
                weight: 2.0,
                rot_y_offset_deg: 0.0,
            },
        ],
        green_exit_pause_sec: 1.0,
        green_exit_batch_count: 5,
        exit_pause_sec: 1.0,
        exit_batch_count: 8,
        cruise_speed_mps: 12.0,
        crossing_speed_mps: 10.0,
        spawn_interval_sec: 0.6,
        prefill_initial: false,
        ..TrafficStagingConfig::default()
    };

    // Auto-build the 1 editable feeder polyline from Orange end through Blue 1, 2, 3 starts!
    let auto_feeder = build_auto_blue_feeder_lane(&cfg).expect("Auto feeder must be created");
    assert_eq!(
        auto_feeder.geom.len(),
        4,
        "Feeder should have 4 points: Orange end + 3 Blue starts"
    );
    cfg.blue_feeder_lanes = vec![auto_feeder];
    assert!(cfg.has_playable_setup());
    assert!(cfg.missing_parts_labels().is_empty());

    let mut op = TrafficStagingSimEngine::new(&cfg, anchor);
    let mut big = TrafficStagingSimEngine::new(&cfg, anchor);

    let mut saw_blue1 = false;
    let mut saw_blue2 = false;
    let mut saw_blue3 = false;
    let mut saw_green = false;

    for step in 1..=130 {
        let t = step as f64 * 0.5;
        op.advance_to(t);
        let poses = op.active_poses();
        for p in &poses {
            if p.z < -12.0 && p.z > -55.0 {
                if (p.x - 80.0).abs() < 4.0 {
                    saw_green = true;
                    assert!(
                        p.model_path.contains("truck"),
                        "Only truck should enter Green bypass, saw {}",
                        p.model_path
                    );
                } else if (p.x - 45.0).abs() < 4.0 {
                    saw_blue1 = true;
                    assert!(!p.model_path.contains("truck"));
                } else if (p.x - 10.0).abs() < 4.0 {
                    saw_blue2 = true;
                    assert!(!p.model_path.contains("truck"));
                } else if (p.x + 25.0).abs() < 4.0 {
                    saw_blue3 = true;
                    assert!(!p.model_path.contains("truck"));
                }
            }
        }
    }

    assert!(saw_green, "Expected trucks on Green bypass");
    assert!(saw_blue1, "Expected vehicles turning into Blue 1 from SharedFeeder");
    assert!(saw_blue2, "Expected vehicles turning into Blue 2 from SharedFeeder");
    assert!(saw_blue3, "Expected vehicles (incl. long buses) reaching farthest Blue 3 from SharedFeeder");

    let st = op.live_status();
    assert!(
        st.total_exited_pink >= 6,
        "Expected vehicles to flow Orange -> SharedFeeder -> Blue -> Pink -> Exit, got {} | status: {:?}",
        st.total_exited_pink,
        st
    );
    assert!(
        st.total_exited_green >= 3,
        "Expected trucks to exit Green, got {} | status: {:?}",
        st.total_exited_green,
        st
    );

    // Verify deterministic Operator vs Layar Besar bit-identity
    big.advance_to(65.0);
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
fn cascading_optional_green_filter_and_live_point7_free_flow() {
    let anchor = GeoAnchor::new(114.435, -8.165);
    let mut cfg = sample_port_config(anchor);
    assert_eq!(cfg.layout_mode, StagingLayoutMode::Cascading);

    // Add an optional Green filter bypass lane branching from Stage 1-2 end (x = -60, z = 0)
    // along z = 55 so trucks bypass stages 2-3..6-7 completely while Avanzas still traverse all 6 stages!
    cfg.bypass_lanes = vec![StagingLane::new(
        "Filter Hijau 1",
        vec![pt(anchor, -58.0, 55.0), pt(anchor, 40.0, 55.0)],
    )];
    cfg.bypass_model_paths = vec!["models/kendaraans/truck.glb".into()];
    cfg.vehicle_pool = vec![
        TrafficVehicleEntry {
            model_path: "models/kendaraans/avanza.glb".into(),
            name: "Avanza".into(),
            scale: 1.0,
            length_m: 4.5,
            weight: 2.0,
            rot_y_offset_deg: 0.0,
        },
        TrafficVehicleEntry {
            model_path: "models/kendaraans/truck.glb".into(),
            name: "Truck".into(),
            scale: 1.0,
            length_m: 9.0,
            weight: 2.0,
            rot_y_offset_deg: 0.0,
        },
    ];
    cfg.exit_pause_sec = 30.0; // Long Point 7 hold until live free-flow flips it to LANCAR!
    cfg.green_exit_pause_sec = 30.0; // Long Green hold until live free-flow flips it to LANCAR!
    cfg.prefill_initial = true;

    // Must remain Cascading mode (NOT flipped to FilterBypass!) and be playable
    assert!(!cfg.is_filter_bypass());
    assert!(cfg.has_playable_setup());
    assert!(cfg.missing_parts_labels().is_empty());

    let mut op = TrafficStagingSimEngine::new(&cfg, anchor);
    let mut big = TrafficStagingSimEngine::new(&cfg, anchor);

    // Phase 1: Both Point 7 & Green are TAHAN (holding) -> 0 exited at t = 6s
    op.advance_to(6.0);
    let st_hold = op.live_status();
    assert!(!st_hold.is_filter_bypass);
    assert!(st_hold.has_bypass);
    assert_eq!(st_hold.total_exited_pink, 0);
    assert_eq!(st_hold.total_exited_green, 0);

    // Verify strict model separation: Green has ONLY trucks, main 6-stage queue (x > -52, z < 20) has ONLY Avanzas!
    for p in op.active_poses() {
        if p.z > 40.0 {
            assert!(
                p.model_path.contains("truck"),
                "Non-filtered '{}' entered Green bypass in Cascading mode!",
                p.model_path
            );
        } else if p.x > -52.0 && p.z < 20.0 {
            assert!(
                p.model_path.contains("avanza"),
                "Filtered '{}' entered 6-stage main queue instead of Green bypass!",
                p.model_path
            );
        }
    }

    // Phase 2: Live-switch Point 7 -> LANCAR at t=8s and Green -> LANCAR at t=10s!
    let events = vec![
        (8.0, StagingLiveAction::SetPinkFreeFlow { active: true }),
        (10.0, StagingLiveAction::SetGreenFreeFlow { active: true }),
    ];
    op.advance_to_with_events(26.0, &events);
    big.advance_to_with_events(26.0, &events);

    let st_open = op.live_status();
    assert!(st_open.pink_free_flow);
    assert!(st_open.green_free_flow);
    assert!(
        st_open.total_exited_pink >= 6,
        "Expected Point 7 free-flow to drain Cascading queue, got {}",
        st_open.total_exited_pink
    );
    assert!(
        st_open.total_exited_green >= 3,
        "Expected Green free-flow to drain Cascading bypass, got {}",
        st_open.total_exited_green
    );

    // Deterministic bit-identity Operator vs Layar Besar
    let p1 = op.active_poses();
    let p2 = big.active_poses();
    assert_eq!(p1.len(), p2.len());
    for (a, b) in p1.iter().zip(p2.iter()) {
        assert_eq!(a.vehicle_id, b.vehicle_id);
        assert_eq!(a.x.to_bits(), b.x.to_bits());
        assert_eq!(a.z.to_bits(), b.z.to_bits());
    }
}
