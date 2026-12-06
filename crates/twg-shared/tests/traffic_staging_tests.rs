use twg_shared::{
    geo::GeoAnchor,
    traffic_anim::TrafficVehicleEntry,
    traffic_staging::{
        StagingLane, StagingLaneRef, StagingPairedLane, TrafficStagingConfig,
        TrafficStagingSimEngine, preview_auto_56_67_bridges, preview_auto_zone34_bridges,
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
