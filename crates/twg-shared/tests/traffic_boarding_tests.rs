use twg_shared::{
    geo::GeoAnchor,
    traffic_anim::TrafficVehicleEntry,
    traffic_boarding::{
        BOARDING_VESSEL_ID_BASE, BoardingLane, BoardingLaneRef, BoardingLiveAction,
        BoardingTargetMode, BoardingVesselEntry, TrafficBoardingConfig, TrafficBoardingSimEngine,
        VesselActivityMode, VesselOrderMode, build_parallel_boarding_lane,
    },
};

fn pt(anchor: GeoAnchor, x: f64, z: f64) -> [f64; 3] {
    let (lng, lat, _) = anchor.local_to_lng_lat_alt([x as f32, 0.0, z as f32]);
    [lng, lat, 0.0]
}

fn sample_vehicle_pool() -> Vec<TrafficVehicleEntry> {
    vec![TrafficVehicleEntry {
        model_path: "models/kendaraans/avanza.glb".into(),
        name: "Avanza".into(),
        scale: 1.0,
        length_m: 4.5,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    }]
}

fn sample_vessel_pool() -> Vec<BoardingVesselEntry> {
    vec![
        BoardingVesselEntry::new("models/kapals/ferry_a.glb", "KMP Kapal A", 6),
        BoardingVesselEntry::new("models/kapals/ferry_b.glb", "KMP Kapal B", 10),
    ]
}

fn sample_vessel_config(anchor: GeoAnchor) -> TrafficBoardingConfig {
    let w1 = BoardingLane::new("Antrean 1", vec![pt(anchor, -40.0, -6.0), pt(anchor, -10.0, -6.0)]);
    let w2 = build_parallel_boarding_lane(&w1, 4.0, true, "Antrean 2").unwrap();
    let w3 = build_parallel_boarding_lane(&w2, 4.0, true, "Antrean 3").unwrap();
    let w4 = build_parallel_boarding_lane(&w3, 4.0, true, "Antrean 4").unwrap();

    TrafficBoardingConfig {
        target_mode: BoardingTargetMode::Vessel,
        spawn_lanes: vec![BoardingLane::new(
            "Spawn 1",
            vec![pt(anchor, -110.0, 0.0), pt(anchor, -58.0, 0.0)],
        )],
        waiting_lanes: vec![w1, w2, w3, w4],
        entry_lanes: vec![BoardingLane::new(
            "Masuk 1",
            vec![pt(anchor, 8.0, 0.0), pt(anchor, 30.0, 0.0)],
        )],
        vessel_arrival_geom: vec![pt(anchor, 35.0, -80.0), pt(anchor, 35.0, 0.0)],
        vessel_departure_geom: vec![pt(anchor, 35.0, 0.0), pt(anchor, 35.0, 80.0)],
        vehicle_pool: sample_vehicle_pool(),
        vessel_pool: sample_vessel_pool(),
        vessel_order: VesselOrderMode::RoundRobin,
        vessel_speed_mps: 10.0,
        vessel_ramp_delay_sec: 1.0,
        vessel_next_arrival_delay_sec: 0.5,
        vessel_start_docked: true,
        round_robin_batch: 2,
        prefill_waiting_queue: true,
        ..Default::default()
    }
}

#[test]
fn vessel_mode_alternates_two_ships_and_keeps_green_red_empty_while_waiting() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let cfg = sample_vessel_config(anchor);
    assert!(cfg.has_playable_setup());

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);

    // At t=0: Orange+Blue+Pink prefilled, Green+Red MUST be 100% empty!
    let st0 = eng.live_status();
    assert_eq!(st0.vehicles_in_boarding_zone, 0);
    assert!(st0.vehicles_waiting >= 12);
    assert_eq!(st0.current_capacity, 6);
    assert_eq!(st0.active_vessel_name.as_deref(), Some("KMP Kapal A"));

    let mut saw_two_ships_simultaneously = false;
    let mut saw_ship_b_boarding = false;
    let mut saw_waiting_empty_boarding_zone = false;

    for step in 1..=600 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        let poses = eng.active_poses();

        let ship_count = poses
            .iter()
            .filter(|p| (p.vehicle_id & BOARDING_VESSEL_ID_BASE) != 0)
            .count();
        if ship_count >= 2 {
            saw_two_ships_simultaneously = true;
        }
        if st.active_vessel_name.as_deref() == Some("KMP Kapal B") && st.current_capacity == 10 {
            saw_ship_b_boarding = true;
        }
        if !st.boarding_open && st.phase_label.contains("Mendekat") {
            assert_eq!(
                st.vehicles_in_boarding_zone, 0,
                "Green & Red MUST be completely empty while waiting for next ship to arrive! t={t:.1}s"
            );
            saw_waiting_empty_boarding_zone = true;
        }

        // Verify zero 2D overlap among all vehicles
        let vehs: Vec<_> = poses
            .iter()
            .filter(|p| (p.vehicle_id & BOARDING_VESSEL_ID_BASE) == 0)
            .collect();
        for i in 0..vehs.len() {
            for j in (i + 1)..vehs.len() {
                let dx = (vehs[i].x - vehs[j].x) as f64;
                let dz = (vehs[i].z - vehs[j].z) as f64;
                if dz.abs() < 1.8 {
                    assert!(
                        dx.abs() >= 3.6,
                        "Vehicle overlap at t={t:.1}s between {} ({:.2},{:.2}) and {} ({:.2},{:.2})",
                        vehs[i].vehicle_id,
                        vehs[i].x,
                        vehs[i].z,
                        vehs[j].vehicle_id,
                        vehs[j].x,
                        vehs[j].z
                    );
                }
            }
        }
    }

    assert!(
        saw_two_ships_simultaneously,
        "Expected departing Ship A and arriving Ship B to be active simultaneously"
    );
    assert!(
        saw_ship_b_boarding,
        "Expected KMP Kapal B (capacity 10) to dock and board after Kapal A departed"
    );
    assert!(
        saw_waiting_empty_boarding_zone,
        "Expected to observe empty Green+Red zone while waiting for Ship B arrival"
    );
    assert!(eng.live_status().vessels_departed >= 1);
    assert!(eng.live_status().total_boarded >= 10);
}

#[test]
fn building_mode_pauses_when_full_releases_random_slots_and_syncs_deterministically() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_vessel_config(anchor);
    cfg.target_mode = BoardingTargetMode::Building;
    cfg.building_capacity = 8;
    cfg.building_initial_occupancy = 0;
    cfg.building_full_pause_min_sec = 2.0;
    cfg.building_full_pause_max_sec = 3.0;
    cfg.building_release_min = 3;
    cfg.building_release_max = 6;
    // Add a 2nd Red entry lane sharing the same building capacity!
    let e2 = build_parallel_boarding_lane(&cfg.entry_lanes[0], 4.0, true, "Masuk 2").unwrap();
    cfg.entry_lanes.push(e2);
    assert!(cfg.has_playable_setup());

    let mut op = TrafficBoardingSimEngine::new(&cfg, anchor);
    let mut big = TrafficBoardingSimEngine::new(&cfg, anchor);

    let mut saw_full_pause = false;
    let mut saw_post_release_refill = false;

    for step in 1..=450 {
        let t = step as f64 * 0.1;
        op.advance_to(t, &[]);
        big.advance_to(t, &[]);
        let st = op.live_status();
        if st.pause_remaining_sec > 0.0 {
            saw_full_pause = true;
            assert_eq!(
                st.vehicles_in_boarding_zone, 0,
                "Green & Red MUST be empty during Building full pause! t={t:.1}s"
            );
            assert_eq!(st.current_occupancy, 8);
        }
        if saw_full_pause && st.total_boarded > 8 {
            saw_post_release_refill = true;
        }
    }

    assert!(saw_full_pause, "Expected Building to pause when full (8/8)");
    assert!(
        saw_post_release_refill,
        "Expected Building to randomly release slots and board more vehicles"
    );

    // Deterministic live event check (Operator vs Layar Besar bit-identical)
    let ev = vec![(50.0, BoardingLiveAction::ReleaseBuildingRandom)];
    op.advance_to(52.0, &ev);
    big.advance_to(52.0, &ev);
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
fn boarding_lane_ref_roundtrip() {
    for r in [
        BoardingLaneRef::Spawn(0),
        BoardingLaneRef::Waiting(3),
        BoardingLaneRef::Entry(1),
        BoardingLaneRef::VesselArrival,
        BoardingLaneRef::VesselDeparture,
        BoardingLaneRef::Unload(2),
    ] {
        assert_eq!(BoardingLaneRef::decode(r.encode()), r);
    }
}

#[test]
fn vessel_unload_then_load_finishes_unloading_before_boarding_starts() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_vessel_config(anchor);
    // Kapal A: Unload 5 cars first, then load 6 cars!
    cfg.vessel_pool[0].activity_mode = VesselActivityMode::UnloadThenLoad;
    cfg.vessel_pool[0].unload_count = 5;
    cfg.vessel_pool[0].capacity = 6;
    // Kapal B: LoadOnly (immediately loads 8 cars without unloading!)
    cfg.vessel_pool[1].activity_mode = VesselActivityMode::LoadOnly;
    cfg.vessel_pool[1].capacity = 8;
    // Validation must require unload_lanes when any ship is UnloadThenLoad
    assert!(!cfg.has_playable_setup());

    // Add short Purple unload lane (18m <= 22m Red entry lane) -> must wait until all 5 cars exit end
    cfg.unload_lanes.push(BoardingLane::new(
        "Bongkar 1",
        vec![pt(anchor, 30.0, 12.0), pt(anchor, 12.0, 12.0)],
    ));
    cfg.unload_interval_sec = 0.8;
    assert!(cfg.has_playable_setup());

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    let st0 = eng.live_status();
    assert!(st0.is_unloading, "Docked UnloadThenLoad ship must start in Unloading phase");
    assert!(!st0.boarding_open, "Boarding must stay closed while ship is unloading");

    let mut saw_unloading = false;
    let mut saw_ship_a_loading_after_unload = false;
    let mut saw_ship_b_direct_load = false;

    for step in 1..=800 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();

        if st.is_unloading {
            saw_unloading = true;
            assert!(
                !st.boarding_open,
                "Waiting cars MUST NOT board while ship is unloading! t={t:.1}s"
            );
            assert_eq!(
                st.vehicles_in_boarding_zone, 0,
                "Green+Red must stay empty during unloading! t={t:.1}s"
            );
            if st.vessels_departed == 0 {
                assert_eq!(
                    st.total_boarded, 0,
                    "No vehicle may board before Ship A #1 finishes unloading! t={t:.1}s"
                );
            }
        }
        if st.vessels_departed == 0
            && st.active_vessel_name.as_deref() == Some("KMP Kapal A")
            && st.boarding_open
        {
            assert_eq!(
                st.total_unloaded, 5,
                "All 5 unloaded vehicles must have finished exiting before Ship A starts loading!"
            );
            saw_ship_a_loading_after_unload = true;
        }
        if st.vessels_departed == 1
            && st.active_vessel_name.as_deref() == Some("KMP Kapal B")
            && st.boarding_open
        {
            // Kapal B is LoadOnly -> total_unloaded must still be 5 (no unloading for Ship B!)
            assert_eq!(st.total_unloaded, 5);
            saw_ship_b_direct_load = true;
        }
    }

    assert!(saw_unloading, "Expected Ship A to perform unloading activity");
    assert!(
        saw_ship_a_loading_after_unload,
        "Expected Ship A to switch to loading immediately after unloading completed"
    );
    assert!(
        saw_ship_b_direct_load,
        "Expected Ship B (LoadOnly) to dock and load directly without unloading"
    );
    assert!(eng.live_status().total_boarded >= 10);
}

#[test]
fn stop_spawn_drains_land_queue_keeps_ship_unloading_and_cycling_then_resumes() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_vessel_config(anchor);
    cfg.prefill_waiting_queue = false;
    // Ship A: UnloadThenLoad (unload 3, load 10); Ship B: LoadOnly (load 10)
    cfg.vessel_pool[0].activity_mode = VesselActivityMode::UnloadThenLoad;
    cfg.vessel_pool[0].unload_count = 3;
    cfg.vessel_pool[0].capacity = 10;
    cfg.vessel_pool[1].activity_mode = VesselActivityMode::LoadOnly;
    cfg.vessel_pool[1].capacity = 10;
    cfg.unload_lanes.push(BoardingLane::new(
        "Bongkar 1",
        vec![pt(anchor, 30.0, 12.0), pt(anchor, 5.0, 12.0)],
    ));
    cfg.unload_interval_sec = 0.6;
    cfg.vessel_speed_mps = 12.0;

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    // Stop spawn right at t=0.5s (almost empty land queue) -> ships MUST still unload & cycle come-and-go!
    // Then resume spawn at t=45.0s -> land vehicles spawn and board again!
    let events = vec![
        (0.5, BoardingLiveAction::SetSpawnPaused { paused: true }),
        (45.0, BoardingLiveAction::SetSpawnPaused { paused: false }),
    ];

    eng.advance_to(40.0, &events);
    let st_paused = eng.live_status();
    assert!(st_paused.spawn_paused);
    assert_eq!(
        st_paused.vehicles_waiting, 0,
        "Land queue should drain completely to 0 while Stop Spawn is active"
    );
    assert!(
        st_paused.total_unloaded >= 3,
        "UnloadThenLoad vessel must still unload even when Stop Spawn is active!"
    );
    assert!(
        st_paused.vessels_departed >= 1,
        "Vessels must keep departing & arriving when land queue is empty during Stop Spawn!"
    );

    // Resume spawn at t=45s and advance to t=60s -> vehicles appear again!
    eng.advance_to(60.0, &events);
    let st_resumed = eng.live_status();
    assert!(!st_resumed.spawn_paused);
    assert!(
        st_resumed.vehicles_waiting + st_resumed.vehicles_in_boarding_zone > 0,
        "Vehicles should resume spawning after Resume Spawn is clicked"
    );
}

#[test]
fn vessel_docking_and_departure_maneuver_keeps_bow_forward_when_cruising() {
    use twg_shared::traffic_boarding::{
        VesselManeuverStage, compute_vessel_maneuver_yaw_deg, resolve_idle_boarding_vessel_pose,
        shortest_angle_delta_deg,
    };

    // Arrival path heading North (0 deg), total length 100m, maneuver zone 25m.
    // Ship base 3D bow = 0 deg, parks stern-first (dock_rot_y_deg = 180 deg).
    // Departure path heading South (180 deg) with departure maneuver swing (+90 deg).
    let yaw_cruise_in = compute_vessel_maneuver_yaw_deg(
        VesselManeuverStage::Arriving,
        20.0, // 80m away from berth -> open sea!
        100.0,
        0.0,
        0.0,
        180.0,
        0.0,
        180.0,
        90.0,
        25.0,
    );
    assert!(
        shortest_angle_delta_deg(yaw_cruise_in, 0.0).abs() < 1e-4,
        "Open-sea arrival cruise MUST keep bow forward (0 deg), got {yaw_cruise_in}"
    );

    // Halfway through docking maneuver (rem = 12.5m of 25m) -> smoothly mid-pivot!
    let yaw_mid_dock = compute_vessel_maneuver_yaw_deg(
        VesselManeuverStage::Arriving,
        87.5,
        100.0,
        0.0,
        0.0,
        180.0,
        0.0,
        180.0,
        90.0,
        25.0,
    );
    assert!(
        shortest_angle_delta_deg(yaw_mid_dock, 0.0).abs() > 45.0
            && shortest_angle_delta_deg(yaw_mid_dock, 180.0).abs() > 45.0,
        "Mid-maneuver arrival should smoothly pivot toward dock angle, got {yaw_mid_dock}"
    );

    // At dock (rem = 0m) and Docked phase -> exact dock angle (180 deg)
    let yaw_at_dock = compute_vessel_maneuver_yaw_deg(
        VesselManeuverStage::Arriving,
        100.0,
        100.0,
        0.0,
        0.0,
        180.0,
        0.0,
        180.0,
        90.0,
        25.0,
    );
    let yaw_docked = compute_vessel_maneuver_yaw_deg(
        VesselManeuverStage::Docked,
        100.0,
        100.0,
        0.0,
        0.0,
        180.0,
        0.0,
        180.0,
        90.0,
        25.0,
    );
    assert!(shortest_angle_delta_deg(yaw_at_dock, 180.0).abs() < 1e-4);
    assert!(shortest_angle_delta_deg(yaw_docked, 180.0).abs() < 1e-4);

    // Departure at s = 0 MUST start at exact docked yaw (ZERO visual snap!)
    let yaw_dep_start = compute_vessel_maneuver_yaw_deg(
        VesselManeuverStage::Departing,
        0.0,
        100.0,
        180.0,
        0.0,
        180.0,
        0.0,
        180.0,
        90.0,
        25.0,
    );
    assert!(
        shortest_angle_delta_deg(yaw_dep_start, yaw_docked).abs() < 1e-4,
        "Departure start must match docked yaw with zero snap!"
    );

    // Mid-departure maneuver (u = 0.45 -> s = 11.25m) hits departure_rot_y_deg (+90 -> 270 deg)
    let yaw_dep_mid = compute_vessel_maneuver_yaw_deg(
        VesselManeuverStage::Departing,
        11.25,
        100.0,
        180.0,
        0.0,
        180.0,
        0.0,
        180.0,
        90.0,
        25.0,
    );
    assert!(
        shortest_angle_delta_deg(yaw_dep_mid, 270.0).abs() < 1e-4,
        "Departure maneuver peak should reach dep_start + departure_rot_y_deg (270 deg), got {yaw_dep_mid}"
    );

    // Open-sea departure cruise (s = 50m >= 25m) MUST return to pure bow-forward (180 deg)
    let yaw_dep_cruise = compute_vessel_maneuver_yaw_deg(
        VesselManeuverStage::Departing,
        50.0,
        100.0,
        180.0,
        0.0,
        180.0,
        0.0,
        180.0,
        90.0,
        25.0,
    );
    assert!(
        shortest_angle_delta_deg(yaw_dep_cruise, 180.0).abs() < 1e-4,
        "Open-sea departure cruise MUST keep bow forward (180 deg), got {yaw_dep_cruise}"
    );

    // Idle berth preview should reflect dock_rot_y_deg for easy visual calibration
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_vessel_config(anchor);
    cfg.vessel_pool[0].rot_y_offset_deg = 0.0;
    cfg.vessel_pool[0].dock_rot_y_deg = 0.0;
    let p0 = resolve_idle_boarding_vessel_pose(&cfg, anchor, 0).unwrap();
    cfg.vessel_pool[0].dock_rot_y_deg = 90.0;
    let p90 = resolve_idle_boarding_vessel_pose(&cfg, anchor, 0).unwrap();
    assert!(
        (shortest_angle_delta_deg(p0.rot_y_deg as f64, p90.rot_y_deg as f64) - 90.0).abs() < 1e-2,
        "Idle berth preview should rotate by dock_rot_y_deg"
    );
}

#[test]
fn long_unload_lane_starts_boarding_once_last_vehicle_clears_entry_length() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_vessel_config(anchor);
    // Red entry lane is 22m (`8..30`). Add a very long 220m Purple unload lane (`30..-190`).
    cfg.vessel_pool[0].activity_mode = VesselActivityMode::UnloadThenLoad;
    cfg.vessel_pool[0].unload_count = 4;
    cfg.vessel_pool[0].capacity = 6;
    cfg.unload_lanes.push(BoardingLane::new(
        "Bongkar Panjang",
        vec![pt(anchor, 30.0, 12.0), pt(anchor, -190.0, 12.0)],
    ));
    cfg.unload_interval_sec = 0.7;

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    let mut boarding_started_while_unloaded_still_driving = false;

    for step in 1..=600 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        // Once boarding opens on Ship A #1, the 4 unloaded cars should NOT have reached the 220m
        // far endpoint yet (`total_unloaded < 4`), proving we used `L_entry = 22m` as clearance!
        if st.vessels_departed == 0
            && st.boarding_open
            && st.total_unloaded < 4
        {
            boarding_started_while_unloaded_still_driving = true;
            break;
        }
    }

    assert!(
        boarding_started_while_unloaded_still_driving,
        "With a 220m unload lane vs 22m entry lane, boarding MUST start as soon as the last unloaded car passes 22m instead of waiting for 220m!"
    );

    // Advance further so all 4 unloaded cars finish driving smoothly to the 220m endpoint
    eng.advance_to(90.0, &[]);
    assert!(
        eng.live_status().total_unloaded >= 4,
        "Unloaded vehicles must still continue all the way to the end of the 220m unload lane"
    );
}

#[test]
fn vessel_special_waiting_lane_filters_motorbikes_and_boards_them_last() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_vessel_config(anchor);
    // 3 waiting lanes strictly after Spawn (-110..-58): lane 0 (z=-6, regular), lane 1 (z=0, SPECIAL motor!), lane 2 (z=6, regular)
    let mut w0 = BoardingLane::new(
        "Antrean Biasa 1",
        vec![pt(anchor, -42.0, -6.0), pt(anchor, -8.0, -6.0)],
    );
    w0.is_special = false;
    let mut w1 = BoardingLane::new(
        "Antrean Khusus Motor",
        vec![pt(anchor, -42.0, 0.0), pt(anchor, -8.0, 0.0)],
    );
    w1.is_special = true;
    let mut w2 = BoardingLane::new(
        "Antrean Biasa 2",
        vec![pt(anchor, -42.0, 6.0), pt(anchor, -8.0, 6.0)],
    );
    w2.is_special = false;
    cfg.waiting_lanes = vec![w0, w1, w2];
    cfg.special_model_paths = vec!["models/kendaraans/motor.glb".into()];
    cfg.vehicle_pool = vec![
        TrafficVehicleEntry {
            model_path: "models/kendaraans/avanza.glb".into(),
            name: "Avanza".into(),
            scale: 1.0,
            length_m: 4.5,
            weight: 3.0,
            rot_y_offset_deg: 0.0,
        },
        TrafficVehicleEntry {
            model_path: "models/kendaraans/motor.glb".into(),
            name: "Motor".into(),
            scale: 1.0,
            length_m: 2.0,
            weight: 2.0,
            rot_y_offset_deg: 0.0,
        },
    ];
    // Exact user example: Ship capacity = 30, special_capacity = 7 -> 23 regular FIRST, 7 motor LAST!
    cfg.vessel_pool[0].capacity = 30;
    cfg.vessel_pool[0].special_capacity = 7;
    cfg.vessel_pool[0].activity_mode = VesselActivityMode::LoadOnly;
    cfg.boarding_speed_mps = 10.0;
    cfg.approach_speed_mps = 11.0;
    cfg.spawn_interval_sec = 0.45;
    cfg.prefill_waiting_queue = true;

    let mut op = TrafficBoardingSimEngine::new(&cfg, anchor);
    let mut big = TrafficBoardingSimEngine::new(&cfg, anchor);

    let mut saw_regular_phase = false;
    let mut saw_special_tail_phase = false;
    let mut saw_ship1_full_split = false;

    for step in 1..=900 {
        let t = step as f64 * 0.1;
        op.advance_to(t, &[]);
        let st = op.live_status();

        // Check strict waiting-lane model filtering along the straight Blue waiting zone (x in -40..-10)
        for p in op.active_poses() {
            if p.vehicle_id >= twg_shared::traffic_boarding::BOARDING_VESSEL_ID_BASE {
                continue;
            }
            if p.x > -40.0 && p.x < -10.0 {
                if p.z.abs() < 1.8 {
                    assert!(
                        p.model_path.contains("motor"),
                        "At t={t:.1}s, non-special '{}' entered special Motor lane (z=0)!",
                        p.model_path
                    );
                } else if (p.z + 6.0).abs() < 1.8 || (p.z - 6.0).abs() < 1.8 {
                    assert!(
                        p.model_path.contains("avanza"),
                        "At t={t:.1}s, special '{}' entered regular lane!",
                        p.model_path
                    );
                }
            }
        }

        if st.vessels_departed == 0 {
            assert!(st.has_special_quota);
            assert_eq!(st.current_regular_quota, 23);
            assert_eq!(st.current_special_quota, 7);

            // While STILL in active regular boarding phase (before all 23 regular are reserved),
            // ZERO motorbikes may board!
            if st.boarding_open && !st.boarding_special_phase && st.current_regular_boarded > 0 {
                saw_regular_phase = true;
                assert_eq!(
                    st.current_special_boarded, 0,
                    "At t={t:.1}s, motorbikes MUST NOT board before all 23 regular vehicles are queued/boarded!"
                );
            }
            if st.boarding_special_phase {
                saw_special_tail_phase = true;
            }
            if st.current_regular_boarded == 23 && st.current_special_boarded == 7 {
                saw_ship1_full_split = true;
            }
        }
        if st.vessels_departed >= 1 {
            break;
        }
    }

    assert!(saw_regular_phase, "Expected regular boarding phase (23 units) first");
    assert!(
        saw_special_tail_phase,
        "Expected special tail-end phase (7 motorbikes) after regular quota filled | final status: {:?}",
        op.live_status()
    );
    assert!(
        saw_ship1_full_split,
        "Expected Ship 1 to board exact split 23 regular + 7 special = 30 total!"
    );

    // Deterministic Operator vs Layar Besar bit-identity
    let sync_t = 35.0;
    op.advance_to(sync_t, &[]);
    big.advance_to(sync_t, &[]);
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
fn building_special_waiting_lane_loads_regular_first_then_special_quota_last() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_vessel_config(anchor);
    cfg.target_mode = BoardingTargetMode::Building;
    cfg.building_capacity = 10;
    cfg.building_special_quota = 3; // 7 regular FIRST, 3 motor LAST
    cfg.building_initial_occupancy = 0;
    cfg.building_full_pause_min_sec = 2.0;
    cfg.building_full_pause_max_sec = 2.0;
    cfg.building_release_min = 4;
    cfg.building_release_max = 4;

    let mut w0 = BoardingLane::new(
        "Biasa 1",
        vec![pt(anchor, -60.0, -4.0), pt(anchor, -8.0, -4.0)],
    );
    w0.is_special = false;
    let mut w1 = BoardingLane::new(
        "Khusus Motor",
        vec![pt(anchor, -60.0, 4.0), pt(anchor, -8.0, 4.0)],
    );
    w1.is_special = true;
    cfg.waiting_lanes = vec![w0, w1];
    cfg.special_model_paths = vec!["models/kendaraans/motor.glb".into()];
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
            model_path: "models/kendaraans/motor.glb".into(),
            name: "Motor".into(),
            scale: 1.0,
            length_m: 2.0,
            weight: 2.0,
            rot_y_offset_deg: 0.0,
        },
    ];
    cfg.boarding_speed_mps = 10.0;
    cfg.approach_speed_mps = 11.0;

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    let mut reached_full = false;
    for step in 1..=500 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        if !st.boarding_special_phase && st.current_regular_boarded < 7 && st.current_occupancy < 10 {
            assert_eq!(
                st.current_special_boarded, 0,
                "Building special vehicles must wait until all 7 regular slots are filled!"
            );
        }
        if st.current_regular_boarded == 7 && st.current_special_boarded == 3 {
            reached_full = true;
            break;
        }
    }
    assert!(
        reached_full,
        "Expected Building mode to fill exact 7 regular + 3 special = 10 total"
    );
}

#[test]
fn ninety_degree_orange_turn_with_long_buses_never_deadlocks_and_unloads_regular_before_special() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    // Exact geometry from the user's screenshot:
    // Pink Spawn runs straight North (`(10, 40) -> (10, 2)`), then sharp 90° LEFT turn into
    // 3 Blue regular lanes + 1 bottom Yellow Special Motor lane!
    let mut w0 = BoardingLane::new(
        "Antrean 1",
        vec![pt(anchor, -4.0, -18.0), pt(anchor, -58.0, -18.0)],
    );
    w0.is_special = false;
    let mut w1 = BoardingLane::new(
        "Antrean 2",
        vec![pt(anchor, -4.0, -12.0), pt(anchor, -58.0, -12.0)],
    );
    w1.is_special = false;
    let mut w2 = BoardingLane::new(
        "Antrean 3",
        vec![pt(anchor, -4.0, -6.0), pt(anchor, -58.0, -6.0)],
    );
    w2.is_special = false;
    let mut w3 = BoardingLane::new(
        "Antrean Motor",
        vec![pt(anchor, -4.0, 0.0), pt(anchor, -58.0, 0.0)],
    );
    w3.is_special = true;

    let mut ship_a = BoardingVesselEntry::new("models/kapals/ferry_a.glb", "KMP Kapal A", 30);
    ship_a.special_capacity = 6; // 24 regular FIRST -> 6 motor LAST
    ship_a.activity_mode = VesselActivityMode::UnloadThenLoad;
    ship_a.unload_count = 10; // auto special_unload = 6 -> 4 regular FIRST -> 6 motor LAST!
    ship_a.special_unload_count = None;

    let cfg = TrafficBoardingConfig {
        target_mode: BoardingTargetMode::Vessel,
        spawn_lanes: vec![BoardingLane::new(
            "Spawn 1",
            vec![pt(anchor, 10.0, 45.0), pt(anchor, 10.0, 2.0)],
        )],
        waiting_lanes: vec![w0, w1, w2, w3],
        entry_lanes: vec![BoardingLane::new(
            "Masuk 1",
            vec![pt(anchor, -70.0, -9.0), pt(anchor, -92.0, -9.0)],
        )],
        unload_lanes: vec![BoardingLane::new(
            "Bongkar 1",
            vec![pt(anchor, -92.0, 12.0), pt(anchor, 20.0, 12.0)],
        )],
        vessel_arrival_geom: vec![pt(anchor, -100.0, -80.0), pt(anchor, -100.0, -9.0)],
        vessel_departure_geom: vec![pt(anchor, -100.0, -9.0), pt(anchor, -100.0, 80.0)],
        vehicle_pool: vec![
            TrafficVehicleEntry {
                model_path: "models/kendaraans/bus.glb".into(),
                name: "Bus Hijau".into(),
                scale: 1.0,
                length_m: 10.0,
                weight: 2.0,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/avanza.glb".into(),
                name: "Avanza".into(),
                scale: 1.0,
                length_m: 4.5,
                weight: 2.0,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/motor.glb".into(),
                name: "Motor".into(),
                scale: 1.0,
                length_m: 2.0,
                weight: 2.0,
                rot_y_offset_deg: 0.0,
            },
        ],
        special_model_paths: vec!["models/kendaraans/motor.glb".into()],
        vessel_pool: vec![ship_a],
        vessel_order: VesselOrderMode::RoundRobin,
        vessel_speed_mps: 10.0,
        vessel_ramp_delay_sec: 1.0,
        vessel_next_arrival_delay_sec: 0.5,
        unload_interval_sec: 0.6,
        vessel_start_docked: true,
        round_robin_batch: 2,
        spawn_interval_sec: 0.45,
        approach_speed_mps: 11.0,
        boarding_speed_mps: 10.0,
        prefill_waiting_queue: true,
        ..Default::default()
    };

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    let mut unload_order: Vec<(u64, bool)> = Vec::new();
    let mut saw_ship1_board_24_and_6 = false;
    let mut ship1_departed = false;

    for step in 1..=1400 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();

        // Track exact order vehicles appear on the Purple Unload lane (z ~ 12.0)!
        for p in eng.active_poses() {
            if p.vehicle_id >= BOARDING_VESSEL_ID_BASE {
                continue;
            }
            if (p.z - 12.0).abs() < 2.0 && !unload_order.iter().any(|(id, _)| *id == p.vehicle_id) {
                unload_order.push((p.vehicle_id, p.model_path.contains("motor")));
            }
        }

        if st.vessels_departed == 0
            && st.current_regular_boarded == 24
            && st.current_special_boarded == 6
        {
            saw_ship1_board_24_and_6 = true;
        }
        if st.vessels_departed >= 1 {
            ship1_departed = true;
            break;
        }
    }

    // 1. Verify Unload order: first 4 MUST be regular (false), last 6 MUST be special motor (true)!
    assert!(
        unload_order.len() >= 10,
        "Expected all 10 unloaded vehicles to spawn on Purple lane, got {}",
        unload_order.len()
    );
    let first_10: Vec<bool> = unload_order.iter().take(10).map(|(_, sp)| *sp).collect();
    assert_eq!(
        first_10,
        vec![false, false, false, false, true, true, true, true, true, true],
        "Unload MUST release 4 regular vehicles first, then 6 special motorbikes at the end!"
    );

    // 2. Verify NO 90-degree Orange deadlock: Ship 1 MUST board all 24 regular + 6 motor = 30 and depart!
    assert!(
        saw_ship1_board_24_and_6,
        "Expected Ship 1 to finish full 24 regular + 6 special = 30 without stalling on 90-degree Orange curves! Final status: {:?}",
        eng.live_status()
    );
    assert!(ship1_departed, "Expected Ship 1 to depart after 30/30 loaded");
}

#[test]
fn dedicated_special_spawn_lane_prevents_regular_cars_from_blocking_motorbikes_on_respawn() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut w0 = BoardingLane::new(
        "Antrean 1",
        vec![pt(anchor, -4.0, -18.0), pt(anchor, -34.0, -18.0)],
    );
    w0.is_special = false;
    let mut w1 = BoardingLane::new(
        "Antrean Motor",
        vec![pt(anchor, -4.0, 0.0), pt(anchor, -34.0, 0.0)],
    );
    w1.is_special = true;

    let mut ship_a = BoardingVesselEntry::new("models/kapals/ferry_a.glb", "KMP Kapal A", 12);
    ship_a.special_capacity = 4;

    let mut cfg = TrafficBoardingConfig {
        target_mode: BoardingTargetMode::Vessel,
        spawn_lanes: vec![BoardingLane::new(
            "Spawn 1",
            vec![pt(anchor, 10.0, 45.0), pt(anchor, 10.0, -18.0)],
        )],
        waiting_lanes: vec![w0, w1],
        entry_lanes: vec![BoardingLane::new(
            "Masuk 1",
            vec![pt(anchor, -46.0, -9.0), pt(anchor, -68.0, -9.0)],
        )],
        vessel_arrival_geom: vec![pt(anchor, -80.0, -60.0), pt(anchor, -80.0, -9.0)],
        vessel_departure_geom: vec![pt(anchor, -80.0, -9.0), pt(anchor, -80.0, 60.0)],
        vehicle_pool: vec![
            TrafficVehicleEntry {
                model_path: "models/kendaraans/avanza.glb".into(),
                name: "Avanza".into(),
                scale: 1.0,
                length_m: 4.5,
                weight: 3.0,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/motor.glb".into(),
                name: "Motor".into(),
                scale: 1.0,
                length_m: 2.0,
                weight: 1.0,
                rot_y_offset_deg: 0.0,
            },
        ],
        special_model_paths: vec!["models/kendaraans/motor.glb".into()],
        vessel_pool: vec![ship_a],
        vessel_start_docked: false, // Wait for ship while spawn fills up!
        spawn_interval_sec: 0.35,
        approach_speed_mps: 11.0,
        boarding_speed_mps: 10.0,
        prefill_waiting_queue: false, // Simulate respawn from empty!
        ..Default::default()
    };

    let sp_idx = twg_shared::traffic_boarding::ensure_special_spawn_lane(&mut cfg)
        .expect("should create dedicated special spawn lane");
    assert_eq!(sp_idx, 1);
    assert!(cfg.spawn_lanes[sp_idx].is_special);
    assert_eq!(cfg.spawn_lanes[sp_idx].geom.len(), 3);
    assert_eq!(cfg.spawn_lanes[sp_idx].geom[0], cfg.spawn_lanes[0].geom[0]);
    assert_eq!(cfg.spawn_lanes[sp_idx].geom[2], cfg.waiting_lanes[1].geom[0]);

    let (orange_br, _green_br) =
        twg_shared::traffic_boarding::preview_auto_boarding_bridges(&cfg, anchor);
    // Only 1 orange bridge: regular spawn -> regular waiting (special spawn ends right at special waiting start)
    assert_eq!(orange_br.len(), 1);

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    // Advance while ship is still sailing in (or docked & loading): motorbikes must reach the Gold lane (z ~ 0.0)
    for step in 1..=250 {
        eng.advance_to(step as f64 * 0.1, &[]);
    }
    let motors_in_gold_lane = eng
        .active_poses()
        .iter()
        .filter(|p| {
            p.vehicle_id < BOARDING_VESSEL_ID_BASE
                && p.model_path.contains("motor")
                && p.z.abs() < 1.5
                && p.x < -4.0
        })
        .count();
    assert!(
        motors_in_gold_lane >= 3,
        "Expected motorbikes to spawn on dedicated special spawn lane and fill Gold lane without being blocked by cars, got {motors_in_gold_lane}"
    );
}

#[test]
fn empty_special_waiting_lane_falls_back_to_regular_vehicles_after_timeout() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut w_reg = BoardingLane::new(
        "Biru Biasa",
        vec![pt(anchor, -60.0, -4.0), pt(anchor, -10.0, -4.0)],
    );
    w_reg.is_special = false;
    let mut w_spec = BoardingLane::new(
        "Emas Motor",
        vec![pt(anchor, -60.0, 4.0), pt(anchor, -10.0, 4.0)],
    );
    w_spec.is_special = true;

    let mut ship = BoardingVesselEntry::new("models/kapals/ferry.glb", "KMP Ferry", 8);
    ship.special_capacity = 3; // 5 regular + 3 special

    let car = TrafficVehicleEntry {
        model_path: "models/kendaraans/avanza.glb".into(),
        name: "Avanza".into(),
        scale: 1.0,
        length_m: 4.5,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    };
    let motor = TrafficVehicleEntry {
        model_path: "models/kendaraans/motor.glb".into(),
        name: "Motor".into(),
        scale: 1.0,
        length_m: 2.0,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    };

    let cfg = TrafficBoardingConfig {
        target_mode: BoardingTargetMode::Vessel,
        spawn_lanes: vec![BoardingLane::new(
            "Spawn 1",
            vec![pt(anchor, -90.0, 0.0), pt(anchor, -70.0, 0.0)],
        )],
        waiting_lanes: vec![w_reg, w_spec],
        entry_lanes: vec![BoardingLane::new(
            "Merah 1",
            vec![pt(anchor, -2.0, 0.0), pt(anchor, 12.0, 0.0)],
        )],
        vessel_arrival_geom: vec![pt(anchor, 20.0, -50.0), pt(anchor, 20.0, 0.0)],
        vessel_departure_geom: vec![pt(anchor, 20.0, 0.0), pt(anchor, 20.0, 50.0)],
        vehicle_pool: vec![car.clone(), motor],
        special_model_paths: vec!["models/kendaraans/motor.glb".into()],
        vessel_pool: vec![ship],
        vessel_start_docked: true,
        vessel_ramp_delay_sec: 0.5,
        approach_speed_mps: 11.0,
        boarding_speed_mps: 10.0,
        special_wait_timeout_sec: 2.0,
        empty_queue_depart_timeout_sec: 0.0,
        prefill_waiting_queue: false,
        ..Default::default()
    };

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    eng.set_external_spawn_feed(true);

    // Feed 8 regular cars (and ZERO motorbikes!) into the regular Blue waiting lane
    let mut injected = 0usize;
    let mut departed_full = false;
    for step in 1..=450 {
        let t = step as f64 * 0.1;
        if injected < 8 && eng.accept_external_waiting_vehicle(0, &car, 8.0, 0.0) {
            injected += 1;
        }
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        if st.vessels_departed >= 1 && st.total_boarded == 8 {
            departed_full = true;
            break;
        }
    }
    assert!(
        departed_full,
        "Expected regular vehicles to fill remaining special quota after 2.0s timeout and ship to depart 8/8! Status: {:?}",
        eng.live_status()
    );
}

#[test]
fn empty_queue_depart_timeout_closes_ramp_and_departs_partially_loaded_ship() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let ship = BoardingVesselEntry::new("models/kapals/ferry.glb", "KMP Ferry", 10);
    let car = TrafficVehicleEntry {
        model_path: "models/kendaraans/avanza.glb".into(),
        name: "Avanza".into(),
        scale: 1.0,
        length_m: 4.5,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    };

    let cfg = TrafficBoardingConfig {
        target_mode: BoardingTargetMode::Vessel,
        spawn_lanes: vec![BoardingLane::new(
            "Spawn 1",
            vec![pt(anchor, -90.0, 0.0), pt(anchor, -70.0, 0.0)],
        )],
        waiting_lanes: vec![BoardingLane::new(
            "Biru 1",
            vec![pt(anchor, -50.0, 0.0), pt(anchor, -10.0, 0.0)],
        )],
        entry_lanes: vec![BoardingLane::new(
            "Merah 1",
            vec![pt(anchor, -2.0, 0.0), pt(anchor, 12.0, 0.0)],
        )],
        vessel_arrival_geom: vec![pt(anchor, 20.0, -50.0), pt(anchor, 20.0, 0.0)],
        vessel_departure_geom: vec![pt(anchor, 20.0, 0.0), pt(anchor, 20.0, 50.0)],
        vehicle_pool: vec![car.clone()],
        vessel_pool: vec![ship],
        vessel_start_docked: true,
        vessel_ramp_delay_sec: 0.5,
        approach_speed_mps: 11.0,
        boarding_speed_mps: 10.0,
        empty_queue_depart_timeout_sec: 3.0,
        prefill_waiting_queue: false,
        ..Default::default()
    };

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    eng.set_external_spawn_feed(true);

    // Feed ONLY 3 cars into a 10-capacity ship, then leave waiting queue completely empty!
    let mut injected = 0usize;
    let mut departed_partial = false;
    for step in 1..=350 {
        let t = step as f64 * 0.1;
        if injected < 3 && eng.accept_external_waiting_vehicle(0, &car, 8.0, 0.0) {
            injected += 1;
        }
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        if st.vessels_departed >= 1 && st.total_boarded == 3 {
            departed_partial = true;
            break;
        }
    }
    assert!(
        departed_partial,
        "Expected partially loaded ship (3/10) to wait 3.0s on empty queue then close ramp and depart! Status: {:?}",
        eng.live_status()
    );
}

#[test]
fn boarding_allowed_model_filter_restricts_standalone_spawn_and_external_entry() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut ship = BoardingVesselEntry::new("models/kapals/lcm.glb", "KMP LCM", 10);
    ship.activity_mode = VesselActivityMode::LoadOnly;

    let car = TrafficVehicleEntry {
        model_path: "models/kendaraans/avanza.glb".into(),
        name: "Avanza".into(),
        scale: 1.0,
        length_m: 4.5,
        weight: 3.0,
        rot_y_offset_deg: 0.0,
    };
    let motor = TrafficVehicleEntry {
        model_path: "models/kendaraans/motor.glb".into(),
        name: "Motor".into(),
        scale: 1.0,
        length_m: 2.2,
        weight: 3.0,
        rot_y_offset_deg: 0.0,
    };
    let big_truck = TrafficVehicleEntry {
        model_path: "models/kendaraans/truk_tronton.glb".into(),
        name: "Truk Tronton".into(),
        scale: 1.0,
        length_m: 10.5,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    };

    // Standalone LCM pier: only `truk_tronton.glb` is allowed into queue & boarding
    let cfg = TrafficBoardingConfig {
        target_mode: BoardingTargetMode::Vessel,
        spawn_lanes: vec![BoardingLane::new(
            "Spawn 1",
            vec![pt(anchor, -120.0, 0.0), pt(anchor, -70.0, 0.0)],
        )],
        waiting_lanes: vec![BoardingLane::new(
            "Biru 1",
            vec![pt(anchor, -55.0, 0.0), pt(anchor, -10.0, 0.0)],
        )],
        entry_lanes: vec![BoardingLane::new(
            "Merah 1",
            vec![pt(anchor, -2.0, 0.0), pt(anchor, 12.0, 0.0)],
        )],
        vessel_arrival_geom: vec![pt(anchor, 20.0, -50.0), pt(anchor, 20.0, 0.0)],
        vessel_departure_geom: vec![pt(anchor, 20.0, 0.0), pt(anchor, 20.0, 50.0)],
        vehicle_pool: vec![car.clone(), motor.clone(), big_truck.clone()],
        allowed_model_paths: vec!["models/kendaraans/truk_tronton.glb".into()],
        vessel_pool: vec![ship],
        vessel_start_docked: true,
        vessel_ramp_delay_sec: 0.5,
        prefill_waiting_queue: true,
        ..Default::default()
    };

    let mut eng = TrafficBoardingSimEngine::new(&cfg, anchor);
    let mut saw_trucks = false;
    for step in 1..=80 {
        eng.advance_to(step as f64 * 0.1, &[]);
        for p in eng.active_poses() {
            if p.model_path == "models/kapals/lcm.glb" {
                continue;
            }
            saw_trucks = true;
            assert_eq!(
                p.model_path, "models/kendaraans/truk_tronton.glb",
                "Disallowed vehicle '{}' entered standalone LCM boarding!",
                p.model_path
            );
        }
    }
    assert!(saw_trucks, "Expected allowed trucks to populate LCM pier");

    // External feed mode (e.g. from GateToBoarding): reject car & motor, accept big truck
    let mut ext_cfg = cfg.clone();
    ext_cfg.prefill_waiting_queue = false;
    let mut ext_eng = TrafficBoardingSimEngine::new(&ext_cfg, anchor);
    ext_eng.set_external_spawn_feed(true);

    assert!(
        !ext_eng.accept_external_waiting_vehicle(0, &car, 8.0, 0.0),
        "LCM pier must reject sedan cars"
    );
    assert!(
        !ext_eng.accept_external_waiting_vehicle(0, &motor, 8.0, 0.0),
        "LCM pier must reject motorbikes"
    );
    assert!(
        ext_eng.accept_external_waiting_vehicle(0, &big_truck, 8.0, 0.0),
        "LCM pier must accept allowed heavy trucks"
    );
}
