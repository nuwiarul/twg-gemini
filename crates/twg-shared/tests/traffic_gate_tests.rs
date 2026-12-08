use twg_shared::{
    geo::GeoAnchor,
    traffic_anim::{TrafficLightColor, TrafficVehicleEntry},
    traffic_gate::{
        GateBoothLane, GateLaneRef, GateLiveAction, GatePresetKind, GateSimpleLane,
        GateTrafficCondition, PortConnectorMode, TrafficGateConfig, TrafficGateSimEngine,
        build_parallel_booth_lane, build_parallel_simple_lane, resolve_idle_gate_barrier_poses,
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
        GateLaneRef::Buffer(2),
        GateLaneRef::Connector(1),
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

fn sample_port_ticket_config(
    anchor: GeoAnchor,
    condition: GateTrafficCondition,
    pink_mode: PortConnectorMode,
) -> TrafficGateConfig {
    // Matches the user's 4-color Port Ticket Gate layout:
    // Orange (2 spawn) -> Blue (4 buffer) -> Pink (2 connectors) -> Red (3 booths)
    let app1 = GateSimpleLane::new("Spawn 1", vec![pt(anchor, -150.0, 2.0), pt(anchor, -125.0, 2.0)]);
    let app2 = build_parallel_simple_lane(&app1, 4.0, true, "Spawn 2").unwrap();

    let buf1 = GateSimpleLane::new("Buffer 1", vec![pt(anchor, -110.0, 0.0), pt(anchor, -65.0, 0.0)]);
    let buf2 = build_parallel_simple_lane(&buf1, 4.0, true, "Buffer 2").unwrap();
    let buf3 = build_parallel_simple_lane(&buf2, 4.0, true, "Buffer 3").unwrap();
    let buf4 = build_parallel_simple_lane(&buf3, 4.0, true, "Buffer 4").unwrap();

    let conn1 = GateSimpleLane::new("Penghubung 1", vec![pt(anchor, -50.0, 2.0), pt(anchor, -18.0, 2.0)]);
    let conn2 = GateSimpleLane::new("Penghubung 2", vec![pt(anchor, -50.0, 10.0), pt(anchor, -18.0, 10.0)]);

    let booth1 = GateBoothLane::new("Gardu 1", vec![pt(anchor, 0.0, 0.0), pt(anchor, 44.0, 0.0)]);
    let booth2 = build_parallel_booth_lane(&booth1, 5.0, true, "Gardu 2").unwrap();
    let booth3 = build_parallel_booth_lane(&booth2, 5.0, true, "Gardu 3").unwrap();

    let mut cfg = TrafficGateConfig {
        preset: GatePresetKind::PortTicketGate,
        initial_condition: condition,
        initial_port_connector_mode: pink_mode,
        buffer_rr_batch_size: 2,
        pink_empty_trigger_max_per_booth: 1,
        pink_empty_refill_target_per_booth: 3,
        approach_lanes: vec![app1, app2],
        buffer_lanes: vec![buf1, buf2, buf3, buf4],
        connector_lanes: vec![conn1, conn2],
        booth_lanes: vec![booth1, booth2, booth3],
        exit_lanes: vec![],
        vehicle_pool: sample_pool(),
        prefill_on_congested: true,
        ..Default::default()
    };
    // Faster deterministic service time for concise multi-wave test verification
    cfg.congested_service_min_sec = 1.4;
    cfg.congested_service_max_sec = 1.8;
    cfg.congested_spawn_interval_sec = 0.8;
    cfg
}

#[test]
fn port_gate_pink_keep_empty_holds_in_buffer_and_releases_when_booth_reaches_one() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_port_ticket_config(
        anchor,
        GateTrafficCondition::Congested,
        PortConnectorMode::KeepEmpty,
    );
    // Realistic congested port service time (~5.2s; default is 8..14s) so booths stay >=2 long enough for Pink to drain back to 0 between waves
    cfg.congested_service_min_sec = 5.0;
    cfg.congested_service_max_sec = 5.5;
    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);

    // At t=0 in Congested + KeepEmpty: Red booths & Blue buffer prefilled, Pink MUST be 0!
    let st0 = eng.live_status();
    assert!(st0.is_port_buffer_mode);
    assert_eq!(st0.port_connector_mode, PortConnectorMode::KeepEmpty);
    assert_eq!(st0.pink_vehicles, 0, "Pink must start completely empty in KeepEmpty mode");
    assert!(st0.buffer_queued_vehicles >= 12, "Blue buffer must start holding queued vehicles");
    assert!(
        st0.booths.iter().all(|b| b.queued_count >= 2),
        "Red booths should start prefilled"
    );

    let mut held_while_booths_busy = false;
    let mut saw_wave_release = false;
    let mut saw_pink_drain_back_to_zero = false;

    for step in 1..=350 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        let all_booths_above_one = st.booths.iter().all(|b| b.queued_count > 1);

        if !saw_wave_release && all_booths_above_one {
            assert_eq!(
                st.pink_vehicles, 0,
                "At t={t:.1}s, Pink should stay 0 while all Red booths still have >1 queued car"
            );
            held_while_booths_busy = true;
        }
        if st.pink_vehicles > 0 {
            saw_wave_release = true;
        }
        if saw_wave_release && !st.buffer_release_wave_active && st.pink_vehicles == 0 {
            saw_pink_drain_back_to_zero = true;
        }
    }

    assert!(
        held_while_booths_busy,
        "Expected Blue buffer to hold while Red booths still had >1 car"
    );
    assert!(
        saw_wave_release,
        "Expected Blue buffer to open a release wave across Pink once booths dropped to <=1"
    );
    assert!(
        saw_pink_drain_back_to_zero,
        "Expected Pink connector to drain back to 0 after release wave refilled Red booths"
    );
    assert!(
        eng.live_status().total_passed >= 6,
        "Expected vehicles to continue passing through Red booths"
    );
}

#[test]
fn port_gate_live_switch_pink_empty_to_allow_queue_fills_pink_and_syncs_deterministically() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let cfg = sample_port_ticket_config(
        anchor,
        GateTrafficCondition::Congested,
        PortConnectorMode::KeepEmpty,
    );
    let mut op = TrafficGateSimEngine::new(&cfg, anchor);
    let mut big = TrafficGateSimEngine::new(&cfg, anchor);

    assert_eq!(op.live_status().pink_vehicles, 0);

    let events = vec![(
        1.5,
        GateLiveAction::SetPortConnectorMode {
            mode: PortConnectorMode::AllowQueue,
        },
    )];

    op.advance_to(16.0, &events);
    big.advance_to(16.0, &events);

    let st = op.live_status();
    assert_eq!(st.port_connector_mode, PortConnectorMode::AllowQueue);
    assert!(
        st.pink_vehicles >= 4,
        "Expected Pink connector to fill with queuing vehicles in AllowQueue mode, got {}",
        st.pink_vehicles
    );

    // Deterministic bit-identical Operator vs Layar Besar sync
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
fn port_gate_short_booths_without_pink_never_starve_empty_gate_from_buffer() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    // Exact layout from user screenshot: 4 Blue buffer lanes (100m), 0 Pink lanes (60m auto-bridge),
    // 3 compact Red booths (24m total, barrier at 55% -> ~13m pre-barrier), 1 Green exit lane.
    let buf1 = GateSimpleLane::new("Buffer 1", vec![pt(anchor, -160.0, 0.0), pt(anchor, -60.0, 0.0)]);
    let buf2 = build_parallel_simple_lane(&buf1, 4.5, true, "Buffer 2").unwrap();
    let buf3 = build_parallel_simple_lane(&buf2, 4.5, true, "Buffer 3").unwrap();
    let buf4 = build_parallel_simple_lane(&buf3, 4.5, true, "Buffer 4").unwrap();

    let booth1 = GateBoothLane::new("Gardu 1", vec![pt(anchor, 0.0, 2.0), pt(anchor, 24.0, 2.0)]);
    let booth2 = build_parallel_booth_lane(&booth1, 4.2, true, "Gardu 2").unwrap();
    let booth3 = build_parallel_booth_lane(&booth2, 4.2, true, "Gardu 3").unwrap();

    let exit1 = GateSimpleLane::new("Keluar 1", vec![pt(anchor, 32.0, 6.2), pt(anchor, 95.0, 6.2)]);

    let mut cfg = TrafficGateConfig {
        preset: GatePresetKind::PortTicketGate,
        initial_condition: GateTrafficCondition::Smooth,
        initial_port_connector_mode: PortConnectorMode::KeepEmpty,
        buffer_rr_batch_size: 2,
        pink_empty_trigger_max_per_booth: 1,
        pink_empty_refill_target_per_booth: 4,
        approach_lanes: vec![],
        buffer_lanes: vec![buf1, buf2, buf3, buf4],
        connector_lanes: vec![],
        booth_lanes: vec![booth1, booth2, booth3],
        exit_lanes: vec![exit1],
        vehicle_pool: vec![TrafficVehicleEntry {
            model_path: "models/kendaraans/minibus.glb".into(),
            name: "Minibus".into(),
            scale: 1.0,
            length_m: 6.0,
            weight: 1.0,
            rot_y_offset_deg: 0.0,
        }],
        ..Default::default()
    };
    cfg.apply_preset(GatePresetKind::PortTicketGate);

    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);
    let mut saw_multi_cars_feeding = false;
    let mut booths_seen_nonempty = [false; 3];

    for step in 1..=350 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        let active_in_gate_plus_bridge =
            st.pink_vehicles + st.booths.iter().map(|b| b.queued_count).sum::<usize>();
        if active_in_gate_plus_bridge >= 4 {
            saw_multi_cars_feeding = true;
        }
        for (i, b) in st.booths.iter().enumerate() {
            if b.queued_count > 0 {
                booths_seen_nonempty[i] = true;
            }
        }
    }

    let st_end = eng.live_status();
    assert!(
        saw_multi_cars_feeding,
        "Buffer Zone should keep feeding multiple cars into empty short booths instead of stalling at 1-2 cars"
    );
    assert!(
        booths_seen_nonempty.iter().all(|&v| v),
        "All 3 open Red booths should receive vehicles from Buffer Zone, got {booths_seen_nonempty:?}"
    );
    assert!(
        st_end.total_passed >= 6,
        "Expected healthy throughput through all 3 booths, got {}",
        st_end.total_passed
    );
}

#[test]
fn port_gate_releases_immediately_when_single_booth_hits_one_without_waiting_for_slower_booths() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let mut cfg = sample_port_ticket_config(
        anchor,
        GateTrafficCondition::Congested,
        PortConnectorMode::KeepEmpty,
    );
    // Make Booth 0 super slow (25s/car) while Booths 1 & 2 are fast (1.2s/car).
    // When Booth 1 or 2 drops to <=1 car, Blue MUST release immediately even while Booth 0 still has >=2 cars!
    cfg.booth_lanes[0].service_time_override_sec = Some(25.0);
    cfg.booth_lanes[1].service_time_override_sec = Some(0.9);
    cfg.booth_lanes[2].service_time_override_sec = Some(0.9);

    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);
    let mut released_while_booth0_still_busy = false;

    for step in 1..=200 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let st = eng.live_status();
        if st.booths[0].queued_count >= 2 && st.pink_vehicles > 0 {
            released_while_booth0_still_busy = true;
            break;
        }
    }

    assert!(
        released_while_booth0_still_busy,
        "Expected Buffer Zone to release immediately when a fast booth drops to <=1 without waiting for slow Booth 0!"
    );
}

#[test]
fn port_gate_orange_to_blue_fanout_has_no_overlap_at_junction() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    // Exact junction layout from screenshot: 1 Orange spawn lane fanning out into 4 tight parallel Blue Buffer lanes!
    let app1 = GateSimpleLane::new("Spawn 1", vec![pt(anchor, -160.0, 6.0), pt(anchor, -110.0, 6.0)]);
    let buf1 = GateSimpleLane::new("Buffer 1", vec![pt(anchor, -95.0, 0.0), pt(anchor, -45.0, 0.0)]);
    let buf2 = build_parallel_simple_lane(&buf1, 4.0, true, "Buffer 2").unwrap();
    let buf3 = build_parallel_simple_lane(&buf2, 4.0, true, "Buffer 3").unwrap();
    let buf4 = build_parallel_simple_lane(&buf3, 4.0, true, "Buffer 4").unwrap();

    let booth1 = GateBoothLane::new("Gardu 1", vec![pt(anchor, -15.0, 2.0), pt(anchor, 25.0, 2.0)]);
    let booth2 = build_parallel_booth_lane(&booth1, 4.0, true, "Gardu 2").unwrap();
    let booth3 = build_parallel_booth_lane(&booth2, 4.0, true, "Gardu 3").unwrap();

    let cfg = TrafficGateConfig {
        preset: GatePresetKind::PortTicketGate,
        initial_condition: GateTrafficCondition::Congested,
        initial_port_connector_mode: PortConnectorMode::KeepEmpty,
        approach_lanes: vec![app1],
        buffer_lanes: vec![buf1, buf2, buf3, buf4],
        connector_lanes: vec![],
        booth_lanes: vec![booth1, booth2, booth3],
        exit_lanes: vec![],
        vehicle_pool: vec![TrafficVehicleEntry {
            model_path: "models/kendaraans/minibus.glb".into(),
            name: "Minibus".into(),
            scale: 1.0,
            length_m: 4.8,
            weight: 1.0,
            rot_y_offset_deg: 0.0,
        }],
        prefill_on_congested: false,
        congested_spawn_interval_sec: 0.45,
        ..Default::default()
    };

    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);
    let mut vehicles_entered_buffer = false;

    for step in 1..=350 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        let poses = eng.active_poses();
        if eng.live_status().buffer_queued_vehicles >= 8 {
            vehicles_entered_buffer = true;
        }

        // Strict 2D bounding-box non-overlap check around the Orange -> Blue Y-split junction (x in -120..-80)
        for i in 0..poses.len() {
            if poses[i].x < -125.0 || poses[i].x > -80.0 {
                continue;
            }
            for j in (i + 1)..poses.len() {
                if poses[j].x < -125.0 || poses[j].x > -80.0 {
                    continue;
                }
                let dx = (poses[i].x - poses[j].x) as f64;
                let dz = (poses[i].z - poses[j].z) as f64;
                let yaw = (poses[i].rot_y_deg as f64).to_radians();
                let fx = yaw.sin();
                let fz = yaw.cos();
                let along = (dx * fx + dz * fz).abs();
                let across = (dx * (-fz) + dz * fx).abs();
                assert!(
                    !(across < 1.85 && along < 3.6),
                    "Orange->Blue Y-split overlap at t={t:.1}s between veh {} ({:.2},{:.2}) and veh {} ({:.2},{:.2}) [along={along:.2}, across={across:.2}]",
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

    assert!(
        vehicles_entered_buffer,
        "Expected vehicles from Orange spawn to fill Blue Buffer Zone smoothly without jamming"
    );
}

#[test]
fn port_gate_pink_penuh_short_booths_long_buses_never_deadlocks() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    // Stress test matching user's report: PINK: PENUH (AllowQueue) with 2 crossing Pink lanes,
    // very short Red booths (14m total, gate_s ~7.7m), and long 10.5m buses in the vehicle pool!
    let app1 = GateSimpleLane::new("Spawn 1", vec![pt(anchor, -150.0, 4.0), pt(anchor, -120.0, 4.0)]);
    let buf1 = GateSimpleLane::new("Buffer 1", vec![pt(anchor, -105.0, 0.0), pt(anchor, -65.0, 0.0)]);
    let buf2 = build_parallel_simple_lane(&buf1, 4.0, true, "Buffer 2").unwrap();
    let buf3 = build_parallel_simple_lane(&buf2, 4.0, true, "Buffer 3").unwrap();

    // 2 Pink connector lanes converging/crossing toward 3 compact Red booths
    let conn1 = GateSimpleLane::new("Pink 1", vec![pt(anchor, -50.0, 2.0), pt(anchor, -12.0, 3.0)]);
    let conn2 = GateSimpleLane::new("Pink 2", vec![pt(anchor, -50.0, 8.0), pt(anchor, -12.0, 7.0)]);

    let booth1 = GateBoothLane::new("Gardu 1", vec![pt(anchor, 0.0, 0.0), pt(anchor, 10.0, 0.0)]);
    let booth2 = build_parallel_booth_lane(&booth1, 4.5, true, "Gardu 2").unwrap();
    let booth3 = build_parallel_booth_lane(&booth2, 4.5, true, "Gardu 3").unwrap();

    let mut cfg = TrafficGateConfig {
        preset: GatePresetKind::PortTicketGate,
        initial_condition: GateTrafficCondition::Congested,
        initial_port_connector_mode: PortConnectorMode::AllowQueue,
        approach_lanes: vec![app1],
        buffer_lanes: vec![buf1, buf2, buf3],
        connector_lanes: vec![conn1, conn2],
        booth_lanes: vec![booth1, booth2, booth3],
        exit_lanes: vec![],
        vehicle_pool: vec![
            TrafficVehicleEntry {
                model_path: "models/kendaraans/bus.glb".into(),
                name: "Bus Besar".into(),
                scale: 1.0,
                length_m: 12.0,
                weight: 1.0,
                rot_y_offset_deg: 0.0,
            },
            TrafficVehicleEntry {
                model_path: "models/kendaraans/avanza.glb".into(),
                name: "Avanza".into(),
                scale: 1.0,
                length_m: 4.5,
                weight: 1.0,
                rot_y_offset_deg: 0.0,
            },
        ],
        prefill_on_congested: false,
        ..Default::default()
    };
    cfg.congested_service_min_sec = 1.6;
    cfg.congested_service_max_sec = 2.2;
    cfg.congested_spawn_interval_sec = 0.7;

    let mut eng = TrafficGateSimEngine::new(&cfg, anchor);
    let mut passed_at_30 = 0u64;

    for step in 1..=550 {
        let t = step as f64 * 0.1;
        eng.advance_to(t, &[]);
        if step == 300 {
            passed_at_30 = eng.live_status().total_passed;
        }
    }

    let st_end = eng.live_status();
    let booth_qs: Vec<usize> = st_end.booths.iter().map(|b| b.queued_count).collect();
    assert!(
        passed_at_30 >= 3 && st_end.total_passed >= passed_at_30 + 6,
        "Stall/deadlock detected! passed_at_30={passed_at_30}, passed_at_55={}, pink={}, buf={}, total={}, booths={booth_qs:?}",
        st_end.total_passed,
        st_end.pink_vehicles,
        st_end.buffer_queued_vehicles,
        st_end.total_vehicles,
    );
}
