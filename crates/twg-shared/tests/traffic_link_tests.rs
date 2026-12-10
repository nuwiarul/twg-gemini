use twg_shared::{
    geo::GeoAnchor,
    traffic_anim::TrafficVehicleEntry,
    traffic_boarding::{
        BoardingLane, BoardingTargetMode, BoardingVesselEntry, TrafficBoardingConfig,
        TrafficBoardingSimEngine, VesselActivityMode,
    },
    traffic_gate::{
        GateBoothLane, GatePresetKind, GateSimpleLane, GateTrafficCondition, TrafficGateConfig,
        TrafficGateSimEngine,
    },
    traffic_link::{
        LinkSourcePort, LinkTargetAvailability, LinkTargetPort, LinkTargetSlot,
        PriorityLaneSnapshot, TrafficLinkConfig, TrafficLinkMode, TrafficLinkSimEngine,
        TrafficLinkTopology,
    },
};
use uuid::Uuid;

fn pt(anchor: GeoAnchor, x: f64, z: f64) -> [f64; 3] {
    let (lng, lat, alt) = anchor.local_to_lng_lat_alt([x as f32, 0.0, z as f32]);
    [lng, lat, alt]
}

fn car_entry() -> TrafficVehicleEntry {
    TrafficVehicleEntry {
        model_path: "models/kendaraans/avanza.glb".into(),
        name: "Avanza".into(),
        scale: 1.0,
        length_m: 4.5,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    }
}

fn make_boarding_cfg(anchor: GeoAnchor, z_offset: f64) -> TrafficBoardingConfig {
    let mut ship = BoardingVesselEntry::new("models/kapals/ferry.glb", "KMP Ferry", 12);
    ship.activity_mode = VesselActivityMode::UnloadThenLoad;
    ship.unload_count = 5;

    TrafficBoardingConfig {
        target_mode: BoardingTargetMode::Vessel,
        spawn_lanes: vec![BoardingLane::new(
            "Spawn 1",
            vec![pt(anchor, -80.0, z_offset), pt(anchor, -60.0, z_offset)],
        )],
        waiting_lanes: vec![
            BoardingLane::new(
                "Biru 1",
                vec![
                    pt(anchor, -50.0, z_offset - 4.0),
                    pt(anchor, -20.0, z_offset - 4.0),
                ],
            ),
            BoardingLane::new(
                "Biru 2",
                vec![
                    pt(anchor, -50.0, z_offset + 4.0),
                    pt(anchor, -20.0, z_offset + 4.0),
                ],
            ),
        ],
        entry_lanes: vec![BoardingLane::new(
            "Merah 1",
            vec![pt(anchor, -10.0, z_offset), pt(anchor, 5.0, z_offset)],
        )],
        unload_lanes: vec![BoardingLane::new(
            "Bongkar 1",
            vec![
                pt(anchor, 5.0, z_offset + 8.0),
                pt(anchor, 35.0, z_offset + 8.0),
            ],
        )],
        vessel_arrival_geom: vec![
            pt(anchor, 15.0, z_offset - 40.0),
            pt(anchor, 15.0, z_offset),
        ],
        vessel_departure_geom: vec![
            pt(anchor, 15.0, z_offset),
            pt(anchor, 15.0, z_offset + 40.0),
        ],
        vehicle_pool: vec![car_entry()],
        vessel_pool: vec![ship],
        vessel_start_docked: true,
        vessel_ramp_delay_sec: 0.5,
        unload_interval_sec: 0.7,
        boarding_speed_mps: 9.0,
        approach_speed_mps: 9.0,
        prefill_waiting_queue: true,
        ..Default::default()
    }
}

#[test]
fn unload_merge_unites_two_boarding_unloads_and_queues_safely_until_corridor_end() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let bid_a = Uuid::new_v4();
    let bid_b = Uuid::new_v4();

    let cfg_a = make_boarding_cfg(anchor, -20.0);
    let cfg_b = make_boarding_cfg(anchor, 20.0);
    let mut eng_a = TrafficBoardingSimEngine::new(&cfg_a, anchor);
    let mut eng_b = TrafficBoardingSimEngine::new(&cfg_b, anchor);

    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::UnloadMerge,
        source_anim_ids: vec![bid_a, bid_b],
        target_anim_ids: Vec::new(),
        corridor_lanes: vec![BoardingLane::new(
            "Keluar Gabungan",
            vec![pt(anchor, 55.0, 8.0), pt(anchor, 115.0, 8.0)],
        )],
        cruise_speed_mps: 8.5,
        min_safe_gap_m: 2.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![
            LinkSourcePort {
                anim_id: bid_a,
                port_idx: 0,
                poly_pts: vec![[5.0, 0.0, -12.0], [35.0, 0.0, -12.0]],
            },
            LinkSourcePort {
                anim_id: bid_b,
                port_idx: 0,
                poly_pts: vec![[5.0, 0.0, 28.0], [35.0, 0.0, 28.0]],
            },
        ],
        targets: Vec::new(),
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);

    let mut saw_active_in_corridor = false;
    for step in 1..=600 {
        let t = step as f64 * 0.1;
        eng_a.set_external_unload_sink(true, link_eng.is_source_blocked(bid_a, 0));
        eng_b.set_external_unload_sink(true, link_eng.is_source_blocked(bid_b, 0));

        eng_a.advance_to(t, &[]);
        eng_b.advance_to(t, &[]);

        for ul in eng_a.take_unloaded_vehicles() {
            assert!(link_eng.accept_from_source(
                bid_a,
                ul.unload_lane_idx,
                ul.entry,
                ul.speed,
                ul.overflow_s
            ));
        }
        for ul in eng_b.take_unloaded_vehicles() {
            assert!(link_eng.accept_from_source(
                bid_b,
                ul.unload_lane_idx,
                ul.entry,
                ul.speed,
                ul.overflow_s
            ));
        }

        link_eng.advance_to(t, None, &[]);
        let poses = link_eng.active_poses();
        if poses.len() >= 2 {
            saw_active_in_corridor = true;
            // Verify vehicles on the shared corridor maintain safe non-overlapping distance
            let cor_xs: Vec<f32> = poses
                .iter()
                .filter(|p| p.x > 56.0 && p.x < 114.0 && (p.z - 8.0).abs() < 0.5)
                .map(|p| p.x)
                .collect();
            for i in 0..cor_xs.len() {
                for j in (i + 1)..cor_xs.len() {
                    let dx = (cor_xs[i] - cor_xs[j]).abs();
                    assert!(
                        dx >= 4.5,
                        "Two vehicles overlapped on UnloadMerge corridor: dx={dx:.2}m at t={t:.1}s"
                    );
                }
            }
        }
        if link_eng.live_status().total_transferred >= 10 {
            break;
        }
    }

    assert!(
        saw_active_in_corridor,
        "Expected multiple unloaded vehicles from both boarding anims inside shared corridor"
    );
    assert_eq!(
        link_eng.live_status().total_transferred,
        10,
        "Expected all 5 + 5 = 10 unloaded vehicles from both ships to exit at end of UnloadMerge corridor"
    );
}

#[test]
fn gate_to_boarding_disables_internal_spawn_and_routes_to_empty_blue_waiting_lane() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board_id = Uuid::new_v4();

    let gate_cfg = TrafficGateConfig {
        preset: GatePresetKind::PortTicketGate,
        initial_condition: GateTrafficCondition::Smooth,
        booth_lanes: vec![GateBoothLane::new(
            "Gardu 1",
            vec![pt(anchor, -120.0, 0.0), pt(anchor, -95.0, 0.0)],
        )],
        exit_lanes: vec![GateSimpleLane::new(
            "Keluar Gate 1",
            vec![pt(anchor, -90.0, 0.0), pt(anchor, -70.0, 0.0)],
        )],
        vehicle_pool: vec![car_entry()],
        exit_speed_mps: 10.0,
        ..Default::default()
    };

    let mut board_cfg = make_boarding_cfg(anchor, 0.0);
    board_cfg.vessel_start_docked = false; // Keep ship away so Blue lanes fill up and we can inspect both lanes!
    board_cfg.vessel_arrival_geom = vec![pt(anchor, 200.0, -300.0), pt(anchor, 15.0, 0.0)];
    board_cfg.vessel_speed_mps = 2.0;

    let mut gate_eng = TrafficGateSimEngine::new(&gate_cfg, anchor);
    let mut board_eng = TrafficBoardingSimEngine::new(&board_cfg, anchor);
    board_eng.set_external_spawn_feed(true);

    // Internal spawn & prefill MUST be disabled immediately when connected to Gate!
    assert_eq!(
        board_eng
            .waiting_lane_metrics()
            .iter()
            .map(|(_, _, c, _)| *c)
            .sum::<usize>(),
        0,
        "Boarding connected to Gate must start with 0 prefilled vehicles"
    );

    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board_id],
        corridor_lanes: vec![BoardingLane::new(
            "Hubung Gate -> Boarding",
            vec![pt(anchor, -68.0, 0.0), pt(anchor, -56.0, 0.0)],
        )],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-90.0, 0.0, 0.0], [-70.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[-50.0, 0.0, -4.0], [-20.0, 0.0, -4.0]],
            },
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 1,
                is_special: false,
                poly_pts: vec![[-50.0, 0.0, 4.0], [-20.0, 0.0, 4.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);

    for step in 1..=350 {
        let t = step as f64 * 0.1;
        gate_eng.set_external_exit_sink(
            true,
            vec![link_eng.is_source_blocked(gate_id, 0)],
            link_eng.gate_should_hold(gate_id),
        );
        gate_eng.advance_to(t, &[]);
        board_eng.advance_to(t, &[]);

        for ex in gate_eng.take_exited_vehicles() {
            link_eng.accept_from_source(
                gate_id,
                ex.source_port_idx,
                ex.entry,
                ex.speed,
                ex.overflow_s,
            );
        }

        let mut avail = LinkTargetAvailability::default();
        for (wi, is_spec, cnt, free_m) in board_eng.waiting_lane_metrics() {
            avail.slots.push(LinkTargetSlot {
                anim_id: board_id,
                wait_idx: wi,
                is_special: is_spec,
                count: cnt,
                free_m,
            });
        }
        let (paths, has_split) = board_eng.special_split_rule();
        avail.special_rules.push((board_id, paths, has_split));

        link_eng.advance_to(t, Some(&avail), &[]);
        for d in link_eng.take_delivered_vehicles() {
            board_eng.accept_external_waiting_vehicle(d.wait_idx, &d.entry, d.speed, d.overflow_s);
        }
    }

    let metrics = board_eng.waiting_lane_metrics();
    assert_eq!(metrics.len(), 2);
    assert!(
        metrics[0].2 >= 1 && metrics[1].2 >= 1,
        "Expected Gate->Boarding link to distribute arriving vehicles across BOTH Blue waiting lanes (finding empty/shorter Blue lanes), got counts: lane0={}, lane1={}",
        metrics[0].2,
        metrics[1].2
    );
}

#[test]
fn gate_to_boarding_yields_at_crossing_giving_priority_to_unload_lane() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board_id = Uuid::new_v4();

    // GateToBoarding corridor runs North-South at x = 20, z = -30..+30 (crosses z = 0 at s = 30.0)
    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board_id],
        corridor_lanes: vec![BoardingLane::new(
            "Gate->Boarding Cross",
            vec![pt(anchor, 20.0, -30.0), pt(anchor, 20.0, 30.0)],
        )],
        cruise_speed_mps: 9.0,
        min_safe_gap_m: 2.0,
        crossing_yield_margin_m: 16.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[20.0, 0.0, -45.0], [20.0, 0.0, -30.0]],
        }],
        targets: vec![LinkTargetPort {
            anim_id: board_id,
            wait_idx: 0,
            is_special: false,
            poly_pts: vec![[20.0, 0.0, 30.0], [20.0, 0.0, 60.0]],
        }],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    assert!(link_eng.accept_from_source(gate_id, 0, car_entry(), 9.0, 18.0));

    let avail = LinkTargetAvailability {
        slots: vec![LinkTargetSlot {
            anim_id: board_id,
            wait_idx: 0,
            is_special: false,
            count: 0,
            free_m: 30.0,
        }],
        special_rules: vec![(board_id, Vec::new(), false)],
        ..Default::default()
    };

    // Priority Unload / UnloadMerge lane runs West-East at x = 0..40, z = 0 (crosses x = 20 at prio_s = 20.0)
    // Priority vehicle is approaching the crossing at prio_s = 14.0!
    let prio_busy = vec![PriorityLaneSnapshot {
        pts: vec![[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]],
        vehicles: vec![(14.0, 4.5, 8.0)],
    }];

    for step in 1..=40 {
        link_eng.advance_to(step as f64 * 0.1, Some(&avail), &prio_busy);
    }

    let st_busy = link_eng.live_status();
    let poses_busy = link_eng.active_poses();
    assert_eq!(poses_busy.len(), 1);
    assert!(
        st_busy.yielding_at_crossing >= 1,
        "Expected GateToBoarding vehicle to yield when Unload lane is occupied at crossing"
    );
    assert!(
        poses_busy[0].z < -1.0,
        "Expected GateToBoarding vehicle to stop BEFORE the z=0 crossing, got z={:.2}",
        poses_busy[0].z
    );

    // Now the priority unloading vehicle has cleared the crossing (prio_s = 32.0)!
    let prio_clear = vec![PriorityLaneSnapshot {
        pts: vec![[0.0, 0.0, 0.0], [40.0, 0.0, 0.0]],
        vehicles: vec![(32.0, 4.5, 8.0)],
    }];

    for step in 41..=100 {
        link_eng.advance_to(step as f64 * 0.1, Some(&avail), &prio_clear);
    }

    let delivered = link_eng.take_delivered_vehicles();
    assert_eq!(
        delivered.len(),
        1,
        "Expected GateToBoarding vehicle to resume after Unload vehicle cleared and reach target boarding lane"
    );
}

#[test]
fn mid_corridor_gate_exit_snaps_without_looping_back_to_start() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board_id = Uuid::new_v4();

    // Corridor runs West -> East from x=0 to x=60 at z=0.
    // Exit 1 snaps to start (0, 0); Exit 2 snaps to MIDDLE (35, 0)!
    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board_id],
        corridor_lanes: vec![BoardingLane::new(
            "Corridor",
            vec![pt(anchor, 0.0, 0.0), pt(anchor, 60.0, 0.0)],
        )],
        cruise_speed_mps: 9.0,
        min_safe_gap_m: 2.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![
            LinkSourcePort {
                anim_id: gate_id,
                port_idx: 0,
                poly_pts: vec![[0.0, 0.0, 30.0], [0.0, 0.0, 0.0]],
            },
            LinkSourcePort {
                anim_id: gate_id,
                port_idx: 1,
                poly_pts: vec![[35.0, 0.0, 30.0], [35.0, 0.0, 0.2]],
            },
        ],
        targets: vec![LinkTargetPort {
            anim_id: board_id,
            wait_idx: 0,
            is_special: false,
            poly_pts: vec![[60.0, 0.0, 0.0], [90.0, 0.0, 0.0]],
        }],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    // Inject a car from Exit 2 (port_idx = 1): it MUST enter directly at x ~ 35.0 (mid-corridor),
    // NOT loop back to x = 0!
    assert!(link_eng.accept_from_source(gate_id, 1, car_entry(), 8.0, 0.0));
    let poses = link_eng.active_poses();
    assert_eq!(poses.len(), 1);
    assert!(
        (poses[0].x - 35.0).abs() < 1.0 && poses[0].z.abs() < 0.5,
        "Expected Exit 2 vehicle to snap directly onto mid-corridor at (35, 0), got ({:.2}, {:.2})",
        poses[0].x,
        poses[0].z
    );
}

#[test]
fn crossing_queue_across_multiple_blue_exit_bridges_never_overlaps() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board_id = Uuid::new_v4();

    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board_id],
        corridor_lanes: vec![BoardingLane::new(
            "Corridor",
            vec![pt(anchor, 0.0, 0.0), pt(anchor, 40.0, 0.0)],
        )],
        cruise_speed_mps: 9.0,
        min_safe_gap_m: 2.0,
        crossing_yield_margin_m: 16.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-20.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[62.0, 0.0, -6.0], [92.0, 0.0, -6.0]],
            },
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 1,
                is_special: false,
                poly_pts: vec![[62.0, 0.0, 6.0], [92.0, 0.0, 6.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    let avail = LinkTargetAvailability {
        slots: vec![
            LinkTargetSlot {
                anim_id: board_id,
                wait_idx: 0,
                is_special: false,
                count: 0,
                free_m: 30.0,
            },
            LinkTargetSlot {
                anim_id: board_id,
                wait_idx: 1,
                is_special: false,
                count: 0,
                free_m: 30.0,
            },
        ],
        special_rules: vec![(board_id, Vec::new(), false)],
        ..Default::default()
    };

    // Unload lane crosses right through the ExitBridge fan-out at x = 50!
    let prio_busy = vec![PriorityLaneSnapshot {
        pts: vec![[50.0, 0.0, -20.0], [50.0, 0.0, 20.0]],
        vehicles: vec![(14.0, 4.5, 8.0)],
    }];

    // Feed 4 vehicles spaced along the corridor heading into the 2 Blue ExitBridges
    let mut injected = 0usize;
    for step in 1..=90 {
        let t = step as f64 * 0.1;
        if injected < 4 && !link_eng.is_source_blocked(gate_id, 0) {
            if link_eng.accept_from_source(gate_id, 0, car_entry(), 8.0, 0.0) {
                injected += 1;
            }
        }
        link_eng.advance_to(t, Some(&avail), &prio_busy);

        let poses = link_eng.active_poses();
        for i in 0..poses.len() {
            for j in (i + 1)..poses.len() {
                let d = ((poses[i].x - poses[j].x).powi(2) + (poses[i].z - poses[j].z).powi(2)).sqrt();
                assert!(
                    d >= 4.5,
                    "Vehicles stacked/overlapped while queuing for crossing at t={t:.1}s: d={d:.2}m (p1=({:.1},{:.1}), p2=({:.1},{:.1}))",
                    poses[i].x,
                    poses[i].z,
                    poses[j].x,
                    poses[j].z
                );
            }
        }
    }
    assert!(
        injected >= 3,
        "Expected at least 3 vehicles queued safely behind the busy crossing, got {injected}"
    );
}

#[test]
fn gate_barrier_stays_closed_when_downstream_queue_is_full_until_cleared() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board_id = Uuid::new_v4();

    let gate_cfg = TrafficGateConfig {
        preset: GatePresetKind::PortTicketGate,
        initial_condition: GateTrafficCondition::Smooth,
        booth_lanes: vec![GateBoothLane::new(
            "Gardu 1",
            vec![pt(anchor, -70.0, 0.0), pt(anchor, -45.0, 0.0)],
        )],
        exit_lanes: vec![GateSimpleLane::new(
            "Keluar Gate 1",
            vec![pt(anchor, -42.0, 0.0), pt(anchor, -25.0, 0.0)],
        )],
        vehicle_pool: vec![car_entry()],
        exit_speed_mps: 10.0,
        ..Default::default()
    };

    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board_id],
        corridor_lanes: vec![BoardingLane::new(
            "Hubung Pendek",
            vec![pt(anchor, -24.5, 0.0), pt(anchor, -10.0, 0.0)],
        )],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-42.0, 0.0, 0.0], [-25.0, 0.0, 0.0]],
        }],
        targets: vec![LinkTargetPort {
            anim_id: board_id,
            wait_idx: 0,
            is_special: false,
            poly_pts: vec![[-10.0, 0.0, 0.0], [20.0, 0.0, 0.0]],
        }],
    };

    let mut gate_eng = TrafficGateSimEngine::new(&gate_cfg, anchor);
    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);

    // Phase 1: Blue waiting lane is FULL (free_m = 0.0) -> corridor fills up -> Gate barrier MUST close & hold!
    let full_avail = LinkTargetAvailability {
        slots: vec![LinkTargetSlot {
            anim_id: board_id,
            wait_idx: 0,
            is_special: false,
            count: 10,
            free_m: 0.0,
        }],
        special_rules: vec![(board_id, Vec::new(), false)],
        ..Default::default()
    };

    let mut saw_hold_and_closed = false;
    for step in 1..=300 {
        let t = step as f64 * 0.1;
        gate_eng.set_external_exit_sink(
            true,
            vec![link_eng.is_source_blocked(gate_id, 0)],
            link_eng.gate_should_hold(gate_id),
        );
        gate_eng.advance_to(t, &[]);
        for ex in gate_eng.take_exited_vehicles() {
            link_eng.accept_from_source(
                gate_id,
                ex.source_port_idx,
                ex.entry,
                ex.speed,
                ex.overflow_s,
            );
        }
        link_eng.advance_to(t, Some(&full_avail), &[]);
        if link_eng.gate_should_hold(gate_id) {
            let barriers = gate_eng.barrier_poses();
            if barriers[0].open_fraction <= 0.05 {
                saw_hold_and_closed = true;
            }
        }
    }
    assert!(
        saw_hold_and_closed,
        "Expected Gate boom barrier to stay CLOSED when downstream Gate->Boarding corridor is full!"
    );

    // Phase 2: Blue waiting lane opens up (free_m = 200.0) -> corridor drains -> Gate barrier MUST reopen!
    let open_avail = LinkTargetAvailability {
        slots: vec![LinkTargetSlot {
            anim_id: board_id,
            wait_idx: 0,
            is_special: false,
            count: 0,
            free_m: 200.0,
        }],
        special_rules: vec![(board_id, Vec::new(), false)],
        ..Default::default()
    };

    let mut saw_reopened = false;
    for step in 301..=550 {
        let t = step as f64 * 0.1;
        gate_eng.set_external_exit_sink(
            true,
            vec![link_eng.is_source_blocked(gate_id, 0)],
            link_eng.gate_should_hold(gate_id),
        );
        gate_eng.advance_to(t, &[]);
        for ex in gate_eng.take_exited_vehicles() {
            link_eng.accept_from_source(
                gate_id,
                ex.source_port_idx,
                ex.entry,
                ex.speed,
                ex.overflow_s,
            );
        }
        link_eng.advance_to(t, Some(&open_avail), &[]);
        let _ = link_eng.take_delivered_vehicles();
        if !link_eng.gate_should_hold(gate_id) && gate_eng.barrier_poses()[0].open_fraction >= 0.6 {
            saw_reopened = true;
            break;
        }
    }
    assert!(
        saw_reopened,
        "Expected Gate boom barrier to reopen once downstream corridor & exit queue cleared!"
    );
}

#[test]
fn departing_ship_still_allows_gate_link_to_completely_fill_waiting_lanes_and_safe_exit_bridge() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board_id = Uuid::new_v4();

    // Compact 11m Blue waiting lanes (each holds 2x 4.5m cars!) + 35m Orange ExitBridge
    // crossing a Purple unload lane at x = 20!
    let mut board_cfg = make_boarding_cfg(anchor, 0.0);
    board_cfg.waiting_lanes = vec![
        BoardingLane::new("Biru 1", vec![pt(anchor, 40.0, -4.0), pt(anchor, 51.0, -4.0)]),
        BoardingLane::new("Biru 2", vec![pt(anchor, 40.0, 4.0), pt(anchor, 51.0, 4.0)]),
    ];
    board_cfg.entry_lanes = vec![BoardingLane::new(
        "Merah 1",
        vec![pt(anchor, 58.0, 0.0), pt(anchor, 70.0, 0.0)],
    )];
    board_cfg.unload_lanes = vec![BoardingLane::new(
        "Bongkar 1",
        vec![pt(anchor, 20.0, -25.0), pt(anchor, 20.0, 25.0)],
    )];
    board_cfg.vessel_arrival_geom = vec![pt(anchor, 80.0, -200.0), pt(anchor, 80.0, 0.0)];
    board_cfg.vessel_departure_geom = vec![pt(anchor, 80.0, 0.0), pt(anchor, 80.0, 200.0)];
    board_cfg.vessel_start_docked = false; // Ship is away (like right after departing!)
    board_cfg.vessel_speed_mps = 1.5;

    let mut board_eng = TrafficBoardingSimEngine::new(&board_cfg, anchor);
    board_eng.set_external_spawn_feed(true);

    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board_id],
        corridor_lanes: vec![BoardingLane::new(
            "Hubung Gate -> Boarding",
            vec![pt(anchor, -30.0, 0.0), pt(anchor, 5.0, 0.0)],
        )],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        crossing_yield_margin_m: 14.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-50.0, 0.0, 0.0], [-30.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[40.0, 0.0, -4.0], [51.0, 0.0, -4.0]],
            },
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 1,
                is_special: false,
                poly_pts: vec![[40.0, 0.0, 4.0], [51.0, 0.0, 4.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);

    // Feed 8 cars continuously while ship is away
    let mut injected = 0usize;
    for step in 1..=260 {
        let t = step as f64 * 0.1;
        if injected < 8 && !link_eng.is_source_blocked(gate_id, 0) {
            if link_eng.accept_from_source(gate_id, 0, car_entry(), 9.0, 0.0) {
                injected += 1;
            }
        }
        board_eng.advance_to(t, &[]);

        let prio: Vec<PriorityLaneSnapshot> = board_eng
            .unload_lane_states()
            .into_iter()
            .map(|(_, pts, vehs)| PriorityLaneSnapshot { pts, vehicles: vehs })
            .collect();

        let mut avail = LinkTargetAvailability::default();
        for (wi, is_spec, cnt, free_m) in board_eng.waiting_lane_metrics() {
            avail.slots.push(LinkTargetSlot {
                anim_id: board_id,
                wait_idx: wi,
                is_special: is_spec,
                count: cnt,
                free_m,
            });
        }
        let (paths, has_split) = board_eng.special_split_rule();
        avail.special_rules.push((board_id, paths, has_split));

        link_eng.advance_to(t, Some(&avail), &prio);
        for d in link_eng.take_delivered_vehicles() {
            assert!(
                board_eng.accept_external_waiting_vehicle(d.wait_idx, &d.entry, d.speed, d.overflow_s),
                "Delivered vehicle must NEVER be rejected/dropped by waiting lane!"
            );
        }
    }

    let metrics = board_eng.waiting_lane_metrics();
    assert!(
        metrics[0].2 >= 2 && metrics[1].2 >= 2,
        "Expected BOTH 11m Blue waiting lanes to fill with >= 2 cars each even while ship is away (not stopping after 1 car!), got lane0={}, lane1={}",
        metrics[0].2,
        metrics[1].2
    );
    // Total vehicles conserved (none vanished!)
    let total_in_waiting: usize = metrics.iter().map(|m| m.2).sum();
    let total_in_link = link_eng.active_poses().len();
    assert_eq!(
        total_in_waiting + total_in_link,
        injected,
        "Zero vehicles should be lost during transition into full waiting lanes"
    );
}

#[test]
fn two_boarding_targets_branch_from_nearest_corridor_point_without_detour() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board1_id = Uuid::new_v4();
    let board2_id = Uuid::new_v4();

    // Long corridor x = 0..100 at z = 0:
    // - Boarding 2 is near the START (x = 12, z = -12)
    // - Boarding 1 is near the END (x = 112, z = -12)
    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board1_id, board2_id],
        corridor_lanes: vec![BoardingLane::new(
            "Koridor Panjang",
            vec![pt(anchor, 0.0, 0.0), pt(anchor, 100.0, 0.0)],
        )],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-20.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: board1_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[112.0, 0.0, -12.0], [112.0, 0.0, -42.0]],
            },
            LinkTargetPort {
                anim_id: board2_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[12.0, 0.0, -12.0], [12.0, 0.0, -42.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    let mut b1_cnt = 0usize;
    let mut b2_cnt = 0usize;
    let mut injected = 0usize;
    let mut saw_b2_peel_near_start = false;

    for step in 1..=250 {
        let t = step as f64 * 0.1;
        if injected < 4 && !link_eng.is_source_blocked(gate_id, 0) {
            if link_eng.accept_from_source(gate_id, 0, car_entry(), 9.0, 0.0) {
                injected += 1;
            }
        }
        let avail = LinkTargetAvailability {
            slots: vec![
                LinkTargetSlot {
                    anim_id: board1_id,
                    wait_idx: 0,
                    is_special: false,
                    count: b1_cnt,
                    free_m: 30.0 - (b1_cnt as f64 * 6.5),
                },
                LinkTargetSlot {
                    anim_id: board2_id,
                    wait_idx: 0,
                    is_special: false,
                    count: b2_cnt,
                    free_m: 30.0 - (b2_cnt as f64 * 6.5),
                },
            ],
            special_rules: vec![
                (board1_id, Vec::new(), false),
                (board2_id, Vec::new(), false),
            ],
            ..Default::default()
        };
        link_eng.advance_to(t, Some(&avail), &[]);
        for p in link_eng.active_poses() {
            // Vehicle peeling off directly toward Boarding 2 near x ~ 12..18 with z < -2 (NEVER detouring to x = 100!)
            if p.x < 30.0 && p.z < -2.0 {
                saw_b2_peel_near_start = true;
            }
        }
        for d in link_eng.take_delivered_vehicles() {
            if d.target_anim_id == board1_id {
                b1_cnt += 1;
            } else if d.target_anim_id == board2_id {
                b2_cnt += 1;
            }
        }
    }

    assert!(
        saw_b2_peel_near_start,
        "Expected vehicles for Boarding 2 to branch directly from nearest corridor point (x ~ 12) without detouring to x = 100!"
    );
    assert!(
        b1_cnt >= 1 && b2_cnt >= 1,
        "Expected Gate->Boarding link to feed BOTH Boarding 1 (far end) and Boarding 2 (near start), got b1={b1_cnt}, b2={b2_cnt}"
    );
}

fn moto_entry() -> TrafficVehicleEntry {
    TrafficVehicleEntry {
        model_path: "models/kendaraans/motor.glb".into(),
        name: "Motor".into(),
        scale: 1.0,
        length_m: 2.2,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    }
}

#[test]
fn gate_to_boarding_regular_vehicles_bypass_stopped_special_motorbike() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board_id = Uuid::new_v4();

    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board_id],
        corridor_lanes: vec![BoardingLane::new(
            "Corridor",
            vec![pt(anchor, 0.0, 0.0), pt(anchor, 60.0, 0.0)],
        )],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        allow_bidirectional_reroute: true,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-16.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 0,
                is_special: true,
                poly_pts: vec![[60.0, 0.0, -6.0], [60.0, 0.0, -36.0]],
            },
            LinkTargetPort {
                anim_id: board_id,
                wait_idx: 1,
                is_special: false,
                poly_pts: vec![[54.0, 0.0, -6.0], [54.0, 0.0, -36.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    let mut regular_delivered = 0usize;
    let mut special_delivered = 0usize;
    let mut moto_injected = false;
    let mut car_injected = 0usize;

    let make_avail = |reg_cnt: usize| LinkTargetAvailability {
        slots: vec![
            // Special motorbike lane is completely FULL
            LinkTargetSlot {
                anim_id: board_id,
                wait_idx: 0,
                is_special: true,
                count: 6,
                free_m: 0.0,
            },
            // Regular lane still has plenty of room
            LinkTargetSlot {
                anim_id: board_id,
                wait_idx: 1,
                is_special: false,
                count: reg_cnt,
                free_m: 50.0 - (reg_cnt as f64 * 6.5),
            },
        ],
        special_rules: vec![(board_id, vec!["motor.glb".into()], false)],
        ..Default::default()
    };

    // Inject 1 motorbike first so it reaches and stops near the end of the corridor
    for step in 1..=300 {
        let t = step as f64 * 0.1;
        if !moto_injected && !link_eng.is_source_blocked(gate_id, 0) {
            if link_eng.accept_from_source(gate_id, 0, moto_entry(), 9.0, 0.0) {
                moto_injected = true;
            }
        } else if step >= 80 && car_injected < 2 && !link_eng.is_source_blocked(gate_id, 0) {
            if link_eng.accept_from_source(gate_id, 0, car_entry(), 9.0, 0.0) {
                car_injected += 1;
            }
        }
        let avail = make_avail(regular_delivered);
        link_eng.advance_to(t, Some(&avail), &[]);
        for d in link_eng.take_delivered_vehicles() {
            if d.wait_idx == 0 {
                special_delivered += 1;
            } else if d.wait_idx == 1 {
                regular_delivered += 1;
            }
        }
    }

    assert_eq!(
        special_delivered, 0,
        "Full special lane must not accept the waiting motorbike"
    );
    assert!(
        regular_delivered >= 2,
        "Regular vehicles behind a stopped special-lane motorbike must bypass it into empty regular lanes, got regular_delivered={regular_delivered}"
    );
}

#[test]
fn gate_to_boarding_two_way_uturn_back_to_front_reroutes_to_empty_boarding() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board1_id = Uuid::new_v4();
    let board2_id = Uuid::new_v4();

    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board1_id, board2_id],
        // Downstream Boarding 1 near x = 90; upstream Boarding 2 near x = 14 on same corridor
        corridor_lanes: vec![BoardingLane::new(
            "Corridor",
            vec![pt(anchor, 0.0, 0.0), pt(anchor, 95.0, 0.0)],
        )],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        allow_bidirectional_reroute: true,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-16.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: board1_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[92.0, 0.0, -10.0], [92.0, 0.0, -40.0]],
            },
            LinkTargetPort {
                anim_id: board2_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[14.0, 0.0, -10.0], [14.0, 0.0, -40.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    let mut injected = 0usize;
    let mut b2_free = 0.0_f64;
    let mut b2_delivered = 0usize;
    let mut reverse_id_order: Vec<u64> = Vec::new();
    let mut snap_at_180: Vec<(u64, f32)> = Vec::new();
    let mut prev_pos: Vec<(u64, f32)> = Vec::new();

    // Phase 1: Both boardings are full until 3 vehicles form a stationary queue near x = 95
    // Phase 2: Boarding 2 opens up (`b2_free = 45.0`) -> rear vehicle turns back first, then middle, then front
    for step in 1..=550 {
        let t = step as f64 * 0.1;
        if injected < 3 && !link_eng.is_source_blocked(gate_id, 0) {
            if link_eng.accept_from_source(gate_id, 0, car_entry(), 9.0, 0.0) {
                injected += 1;
            }
        }
        if step == 180 {
            b2_free = 45.0;
        }
        let avail = LinkTargetAvailability {
            slots: vec![
                LinkTargetSlot {
                    anim_id: board1_id,
                    wait_idx: 0,
                    is_special: false,
                    count: 4,
                    free_m: 0.0,
                },
                LinkTargetSlot {
                    anim_id: board2_id,
                    wait_idx: 0,
                    is_special: false,
                    count: b2_delivered,
                    free_m: b2_free - (b2_delivered as f64 * 6.5),
                },
            ],
            special_rules: vec![
                (board1_id, Vec::new(), false),
                (board2_id, Vec::new(), false),
            ],
            ..Default::default()
        };
        link_eng.advance_to(t, Some(&avail), &[]);

        let cur_poses = link_eng.active_poses();
        if step == 180 {
            snap_at_180 = cur_poses.iter().map(|p| (p.vehicle_id, p.x)).collect();
            snap_at_180.sort_by(|a, b| a.1.total_cmp(&b.1)); // rear (min x) .. front (max x)
        } else if step > 180 {
            for p in &cur_poses {
                if !reverse_id_order.contains(&p.vehicle_id)
                    && let Some((_, old_x)) = prev_pos.iter().find(|(id, _)| *id == p.vehicle_id)
                    && p.x < *old_x - 0.15
                {
                    reverse_id_order.push(p.vehicle_id);
                }
            }
        }
        prev_pos = cur_poses.into_iter().map(|p| (p.vehicle_id, p.x)).collect();

        for d in link_eng.take_delivered_vehicles() {
            if d.target_anim_id == board2_id {
                b2_delivered += 1;
            }
        }
    }

    assert_eq!(injected, 3, "All 3 queued vehicles should enter the corridor");
    assert_eq!(
        snap_at_180.len(),
        3,
        "Expected 3 stationary queued vehicles on corridor at step 180"
    );
    let expected_order: Vec<u64> = snap_at_180.iter().map(|(id, _)| *id).collect();
    assert_eq!(
        reverse_id_order, expected_order,
        "Expected U-turn order from rear of queue to front ({expected_order:?}), got {reverse_id_order:?}"
    );
    assert_eq!(
        b2_delivered, 3,
        "All 3 queued vehicles from full Boarding 1 must U-turn back and deliver to open Boarding 2, got b2_delivered={b2_delivered}"
    );
}

#[test]
fn gate_to_boarding_source_reroutes_to_empty_corridor_when_primary_congested() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let board1_id = Uuid::new_v4();
    let board2_id = Uuid::new_v4();

    // Corridor 0 is directly in front of gate exit (z = 0), Corridor 1 leads to Boarding 2 (z = 22)
    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![board1_id, board2_id],
        corridor_lanes: vec![
            BoardingLane::new("Corridor 0", vec![pt(anchor, 0.0, 0.0), pt(anchor, 55.0, 0.0)]),
            BoardingLane::new(
                "Corridor 1",
                vec![pt(anchor, 0.0, 22.0), pt(anchor, 55.0, 22.0)],
            ),
        ],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        allow_bidirectional_reroute: true,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-16.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: board1_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[55.0, 0.0, -8.0], [55.0, 0.0, -35.0]],
            },
            LinkTargetPort {
                anim_id: board2_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[55.0, 0.0, 30.0], [55.0, 0.0, 58.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    let mut injected = 0usize;
    let mut b2_delivered = 0usize;

    // Boarding 1 on nearby Corridor 0 is completely FULL; Boarding 2 on Corridor 1 is EMPTY
    for step in 1..=350 {
        let t = step as f64 * 0.1;
        if injected < 4 && !link_eng.is_source_blocked(gate_id, 0) {
            if link_eng.accept_from_source(gate_id, 0, car_entry(), 9.0, 0.0) {
                injected += 1;
            }
        }
        let avail = LinkTargetAvailability {
            slots: vec![
                LinkTargetSlot {
                    anim_id: board1_id,
                    wait_idx: 0,
                    is_special: false,
                    count: 6,
                    free_m: 0.0,
                },
                LinkTargetSlot {
                    anim_id: board2_id,
                    wait_idx: 0,
                    is_special: false,
                    count: b2_delivered,
                    free_m: 60.0 - (b2_delivered as f64 * 6.5),
                },
            ],
            special_rules: vec![
                (board1_id, Vec::new(), false),
                (board2_id, Vec::new(), false),
            ],
            ..Default::default()
        };
        link_eng.advance_to(t, Some(&avail), &[]);
        for d in link_eng.take_delivered_vehicles() {
            if d.target_anim_id == board2_id {
                b2_delivered += 1;
            }
        }
    }

    assert_eq!(injected, 4, "Gate exit should stay flowing via empty corridor");
    assert_eq!(
        b2_delivered, 4,
        "Exiting gate vehicles should reroute to uncongested Corridor 1 (Boarding 2) instead of piling up into full Boarding 1, got b2_delivered={b2_delivered}"
    );
}

#[test]
fn gate_to_boarding_lcm_pier_filter_accepts_only_trucks_and_blocks_cars() {
    let anchor = GeoAnchor::new(115.20, -8.74);
    let gate_id = Uuid::new_v4();
    let reg_board_id = Uuid::new_v4();
    let lcm_board_id = Uuid::new_v4();

    let big_truck = TrafficVehicleEntry {
        model_path: "models/kendaraans/truk_tronton.glb".into(),
        name: "Truk Tronton".into(),
        scale: 1.0,
        length_m: 10.0,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    };

    // Corridor 0 -> Dermaga Reguler (all vehicles, currently FULL)
    // Corridor 1 -> Dermaga LCM (ONLY `truk_tronton.glb`, currently EMPTY)
    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::GateToBoarding,
        source_anim_ids: vec![gate_id],
        target_anim_ids: vec![reg_board_id, lcm_board_id],
        corridor_lanes: vec![
            BoardingLane::new("Corridor Reg", vec![pt(anchor, 0.0, 0.0), pt(anchor, 55.0, 0.0)]),
            BoardingLane::new(
                "Corridor LCM",
                vec![pt(anchor, 0.0, 22.0), pt(anchor, 55.0, 22.0)],
            ),
        ],
        cruise_speed_mps: 10.0,
        min_safe_gap_m: 2.0,
        allow_bidirectional_reroute: true,
        ..Default::default()
    };

    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: gate_id,
            port_idx: 0,
            poly_pts: vec![[-16.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: vec![
            LinkTargetPort {
                anim_id: reg_board_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[55.0, 0.0, -8.0], [55.0, 0.0, -35.0]],
            },
            LinkTargetPort {
                anim_id: lcm_board_id,
                wait_idx: 0,
                is_special: false,
                poly_pts: vec![[55.0, 0.0, 30.0], [55.0, 0.0, 58.0]],
            },
        ],
    };

    let mut link_eng = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor);
    let queue_to_inject = vec![car_entry(), big_truck.clone(), car_entry(), big_truck.clone()];
    let mut next_idx = 0usize;
    let mut lcm_trucks = 0usize;
    let mut lcm_non_trucks = 0usize;

    for step in 1..=450 {
        let t = step as f64 * 0.1;
        let avail = LinkTargetAvailability {
            slots: vec![
                // Dermaga Reguler is FULL
                LinkTargetSlot {
                    anim_id: reg_board_id,
                    wait_idx: 0,
                    is_special: false,
                    count: 6,
                    free_m: 0.0,
                },
                // Dermaga LCM has plenty of room
                LinkTargetSlot {
                    anim_id: lcm_board_id,
                    wait_idx: 0,
                    is_special: false,
                    count: lcm_trucks,
                    free_m: 80.0 - (lcm_trucks as f64 * 12.0),
                },
            ],
            special_rules: vec![
                (reg_board_id, Vec::new(), false),
                (lcm_board_id, Vec::new(), false),
            ],
            allowed_rules: vec![
                (reg_board_id, Vec::new()),
                (lcm_board_id, vec!["models/kendaraans/truk_tronton.glb".into()]),
            ],
        };
        if step >= 2 && next_idx < queue_to_inject.len() && !link_eng.is_source_blocked(gate_id, 0)
        {
            if link_eng.accept_from_source(
                gate_id,
                0,
                queue_to_inject[next_idx].clone(),
                9.0,
                0.0,
            ) {
                next_idx += 1;
            }
        }
        link_eng.advance_to(t, Some(&avail), &[]);
        for d in link_eng.take_delivered_vehicles() {
            if d.target_anim_id == lcm_board_id {
                if d.entry.model_path == big_truck.model_path {
                    lcm_trucks += 1;
                } else {
                    lcm_non_trucks += 1;
                }
            }
        }
    }

    assert_eq!(next_idx, 4, "All 4 test vehicles should enter from gate");
    assert_eq!(
        lcm_non_trucks, 0,
        "Non-truck vehicles must NEVER enter LCM pier even when Regular pier is full!"
    );
    assert_eq!(
        lcm_trucks, 2,
        "Both heavy trucks should route directly into the open LCM pier, got lcm_trucks={lcm_trucks}"
    );
}
