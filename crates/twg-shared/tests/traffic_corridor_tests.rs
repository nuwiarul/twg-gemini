use twg_shared::geo::GeoAnchor;
use twg_shared::traffic_anim::{TrafficLane, TrafficVehicleEntry};
use twg_shared::traffic_corridor::{
    CorridorFlowMode, CorridorLiveAction, TrafficCorridorConfig, TrafficCorridorSimEngine,
};
use twg_shared::traffic_gate::{
    GateBoothLane, GatePresetKind, GateSimpleLane, TrafficGateConfig, TrafficGateSimEngine,
};
use twg_shared::traffic_link::{
    LinkSourcePort, TrafficLinkConfig, TrafficLinkMode, TrafficLinkSimEngine, TrafficLinkTopology,
};
use twg_shared::traffic_boarding::BoardingLane;
use twg_shared::traffic_staging::{
    StagingLane, StagingLayoutMode, StagingPairedLane, TrafficStagingConfig,
    TrafficStagingSimEngine,
};
use uuid::Uuid;

fn anchor() -> GeoAnchor {
    GeoAnchor::new(114.435, -8.165)
}

fn straight_line(x0_m: f64, x1_m: f64, y_m: f64) -> Vec<[f64; 3]> {
    let deg_per_m = 1.0 / 111_000.0;
    vec![
        [114.435 + x0_m * deg_per_m, -8.165 + y_m * deg_per_m, 0.0],
        [114.435 + x1_m * deg_per_m, -8.165 + y_m * deg_per_m, 0.0],
    ]
}

fn car_entry(name: &str) -> TrafficVehicleEntry {
    TrafficVehicleEntry {
        model_path: format!("models/kendaraan_umums/{name}.glb"),
        name: name.to_string(),
        scale: 1.0,
        length_m: 4.5,
        weight: 1.0,
        rot_y_offset_deg: 0.0,
    }
}

fn make_port_gate_engine() -> TrafficGateSimEngine {
    let mut cfg = TrafficGateConfig::default();
    cfg.apply_preset(GatePresetKind::PortTicketGate);
    cfg.approach_lanes = vec![GateSimpleLane::new(
        "Spawn Gate 1",
        straight_line(100.0, 160.0, 0.0),
    )];
    cfg.booth_lanes = vec![GateBoothLane::new(
        "Gardu 1",
        straight_line(165.0, 210.0, 0.0),
    )];
    cfg.vehicle_pool = vec![car_entry("avanza")];
    TrafficGateSimEngine::new(&cfg, anchor())
}

#[test]
fn corridor_hold_and_release_cycle_without_gate_despawns_vehicles() {
    let cfg = TrafficCorridorConfig {
        lanes: vec![TrafficLane::new("Jalur 1", straight_line(0.0, 60.0, 0.0))],
        vehicle_pool: vec![car_entry("avanza")],
        min_speed_mps: 10.0,
        max_speed_mps: 14.0,
        spawn_interval_sec: 1.0,
        initial_flow_mode: CorridorFlowMode::Hold,
        hold_duration_sec: 3.0,
        release_duration_sec: 4.0,
        ..Default::default()
    };
    let mut eng = TrafficCorridorSimEngine::new(&cfg, anchor());

    // Advance until first vehicle reaches the end and is held (t = 7s)
    eng.advance_to(7.0, &[]);
    let st_hold = eng.live_status();
    assert_eq!(st_hold.flow_mode, CorridorFlowMode::Hold);
    assert!(st_hold.active_vehicles > 0);
    assert_eq!(st_hold.total_exited, 0, "Vehicles must wait during hold_duration_sec");

    // Advance past hold_duration_sec (3s) + into release_duration_sec (4s)
    eng.advance_to(14.0, &[]);
    let st_rel = eng.live_status();
    assert!(
        st_rel.total_exited > 0,
        "Vehicles should exit/despawn during release window"
    );
}

#[test]
fn corridor_random_speed_allows_overtaking() {
    let cfg = TrafficCorridorConfig {
        lanes: vec![TrafficLane::new("Jalur 1", straight_line(0.0, 250.0, 0.0))],
        vehicle_pool: vec![car_entry("avanza")],
        min_speed_mps: 5.0,
        max_speed_mps: 18.0,
        allow_overtaking: true,
        overtake_offset_m: 3.2,
        spawn_interval_sec: 0.8,
        max_vehicles_per_lane: 12,
        initial_flow_mode: CorridorFlowMode::Smooth,
        ..Default::default()
    };
    let mut eng = TrafficCorridorSimEngine::new(&cfg, anchor());

    let mut saw_overtake = false;
    for step in 1..=300 {
        eng.advance_to(step as f64 * 0.1, &[]);
        if eng
            .active_poses()
            .iter()
            .any(|p| matches!(p.behavior, twg_shared::traffic_anim::TrafficBehaviorState::Overtaking))
        {
            saw_overtake = true;
            break;
        }
    }
    assert!(
        saw_overtake,
        "Faster vehicles with randomized speed must overtake slower leaders"
    );
}

#[test]
fn corridor_connected_to_port_gate_transfers_in_both_hold_and_smooth_modes() {
    let cfg = TrafficCorridorConfig {
        lanes: vec![TrafficLane::new("Jalur 1", straight_line(0.0, 60.0, 0.0))],
        vehicle_pool: vec![car_entry("avanza")],
        min_speed_mps: 10.0,
        max_speed_mps: 12.0,
        spawn_interval_sec: 1.0,
        initial_flow_mode: CorridorFlowMode::Hold,
        hold_duration_sec: 2.0,
        release_duration_sec: 3.0,
        ..Default::default()
    };
    let gate_id = Uuid::new_v4();
    let mut cor = TrafficCorridorSimEngine::new(&cfg, anchor());
    let mut gate = make_port_gate_engine();
    gate.set_external_spawn_feed(true);

    // Step in Hold mode: vehicles should transfer during release window!
    let mut transferred_in_hold = 0usize;
    for step in 1..=140 {
        let t = step as f64 * 0.1;
        cor.set_external_gate_targets(vec![gate.external_target_state(gate_id)]);
        cor.advance_to(t, &[]);
        for ex in cor.take_exited_vehicles() {
            assert_eq!(ex.target_gate_id, gate_id);
            if gate.accept_external_approach_vehicle(&ex.entry, ex.speed, ex.overflow_s) {
                transferred_in_hold += 1;
            }
        }
        gate.advance_to(t, &[]);
    }
    assert!(
        transferred_in_hold > 0,
        "In Hold (Tahan) mode connected to Gate, released vehicles must transfer into Gate approach lane"
    );

    // Switch live to Smooth (Lancar) at t = 14.0s and continue transferring
    let events = vec![(
        14.0,
        CorridorLiveAction::SetFlowMode {
            mode: CorridorFlowMode::Smooth,
        },
    )];
    let mut transferred_in_smooth = 0usize;
    for step in 141..=220 {
        let t = step as f64 * 0.1;
        cor.set_external_gate_targets(vec![gate.external_target_state(gate_id)]);
        cor.advance_to(t, &events);
        for ex in cor.take_exited_vehicles() {
            assert_eq!(ex.target_gate_id, gate_id);
            if gate.accept_external_approach_vehicle(&ex.entry, ex.speed, ex.overflow_s) {
                transferred_in_smooth += 1;
            }
        }
        gate.advance_to(t, &[]);
    }
    assert!(
        transferred_in_smooth > 0,
        "In Smooth (Lancar) mode connected to Gate, vehicles must transfer into Gate approach lane"
    );
    assert!(
        !gate.active_poses().is_empty(),
        "Gate Tiket Pelabuhan should contain transferred vehicles"
    );
}

#[test]
fn staging_filter_buffer_and_cascading_transfer_to_port_gate() {
    let cfg = TrafficStagingConfig {
        layout_mode: StagingLayoutMode::FilterBypass,
        stage_12_lanes: vec![StagingLane::new("Spawn 1", straight_line(0.0, 40.0, 0.0))],
        stage_23_lanes: vec![StagingLane::new("Buffer 1", straight_line(45.0, 70.0, 0.0))],
        stage_67_lanes: vec![StagingLane::new("Exit Pink 1", straight_line(75.0, 98.0, 0.0))],
        stage_456_lanes: vec![StagingPairedLane::new("A", straight_line(45.0, 70.0, 0.0))],
        vehicle_pool: vec![car_entry("avanza")],
        exit_pause_sec: 1.0,
        exit_batch_count: 5,
        prefill_initial: true,
        ..Default::default()
    };
    let gate_id = Uuid::new_v4();
    let mut staging = TrafficStagingSimEngine::new(&cfg, anchor());
    let mut gate = make_port_gate_engine();
    gate.set_external_spawn_feed(true);

    let mut transferred = 0usize;
    for step in 1..=120 {
        let t = step as f64 * 0.1;
        staging.set_external_gate_targets(vec![gate.external_target_state(gate_id)]);
        staging.advance_to_with_events(t, &[]);
        for ex in staging.take_exited_vehicles() {
            assert_eq!(ex.target_gate_id, gate_id);
            if gate.accept_external_approach_vehicle(&ex.entry, ex.speed, ex.overflow_s) {
                transferred += 1;
            }
        }
        gate.advance_to(t, &[]);
    }
    assert!(
        transferred > 0,
        "Vehicles exiting Antrean Filter Buffer / Berantai must transfer into Gate Tiket Pelabuhan"
    );
}

#[test]
fn unload_merge_link_hands_off_to_corridor_start() {
    let src_id = Uuid::new_v4();
    let cor_id = Uuid::new_v4();
    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::UnloadMerge,
        source_anim_ids: vec![src_id],
        target_anim_ids: vec![cor_id],
        corridor_lanes: vec![BoardingLane::new("Keluar Bongkar", straight_line(0.0, 35.0, 0.0))],
        ..Default::default()
    };
    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: src_id,
            port_idx: 0,
            poly_pts: vec![[-20.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: Vec::new(),
    };
    let mut link = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor());

    let cor_cfg = TrafficCorridorConfig {
        lanes: vec![TrafficLane::new("Rute Baru", straight_line(35.0, 120.0, 0.0))],
        vehicle_pool: vec![car_entry("avanza")],
        ..Default::default()
    };
    let mut cor = TrafficCorridorSimEngine::new(&cor_cfg, anchor());
    cor.set_external_spawn_feed(true);

    link.accept_from_source(src_id, 0, car_entry("avanza"), 8.0, 0.0);

    let mut received = 0usize;
    for step in 1..=100 {
        let t = step as f64 * 0.1;
        let blocked = !cor.has_external_spawn_space(4.5);
        link.set_external_unload_sink(true, blocked);
        link.advance_to(t, None, &[]);
        for uh in link.take_unload_handoff_vehicles() {
            if cor.accept_external_vehicle(&uh.entry, uh.speed, uh.overflow_s) {
                received += 1;
            }
        }
        cor.advance_to(t, &[]);
    }
    assert_eq!(
        received, 1,
        "Vehicle exiting UnloadMerge link must transfer to the start of the new corridor animation"
    );
    assert!(
        cor.live_status().active_vehicles >= 1 || cor.live_status().total_exited >= 1,
        "Corridor must contain or have processed the transferred vehicle"
    );
}

#[test]
fn unload_merge_feeds_more_than_12_vehicles_smoothly_into_long_corridor() {
    let src_id = Uuid::new_v4();
    let cor_id = Uuid::new_v4();
    let link_cfg = TrafficLinkConfig {
        mode: TrafficLinkMode::UnloadMerge,
        source_anim_ids: vec![src_id],
        target_anim_ids: vec![cor_id],
        corridor_lanes: vec![BoardingLane::new("Keluar Bongkar", straight_line(0.0, 40.0, 0.0))],
        ..Default::default()
    };
    let topo = TrafficLinkTopology {
        sources: vec![LinkSourcePort {
            anim_id: src_id,
            port_idx: 0,
            poly_pts: vec![[-20.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
        }],
        targets: Vec::new(),
    };
    let mut link = TrafficLinkSimEngine::new(&link_cfg, &topo, anchor());

    // Simulate legacy saved config with `max_vehicles_per_lane: 12` on a long 400m corridor
    let cor_cfg = TrafficCorridorConfig {
        lanes: vec![TrafficLane::new("Rute Panjang", straight_line(40.0, 440.0, 0.0))],
        vehicle_pool: vec![car_entry("avanza")],
        max_vehicles_per_lane: 12,
        min_speed_mps: 8.0,
        max_speed_mps: 12.0,
        ..Default::default()
    };
    let mut cor = TrafficCorridorSimEngine::new(&cor_cfg, anchor());
    cor.set_external_spawn_feed(true);

    let mut fed = 0usize;
    let mut received = 0usize;
    for step in 1..=450 {
        let t = step as f64 * 0.1;
        if fed < 25 && step % 10 == 1 {
            if link.accept_from_source(src_id, 0, car_entry("avanza"), 8.5, 0.0) {
                fed += 1;
            }
        }
        let front_len = link.front_unload_exit_vehicle_len();
        let blocked = !cor.has_external_spawn_space(front_len);
        link.set_external_unload_sink(true, blocked);
        link.advance_to(t, None, &[]);
        for uh in link.take_unload_handoff_vehicles() {
            if cor.accept_external_vehicle(&uh.entry, uh.speed, uh.overflow_s) {
                received += 1;
            }
        }
        cor.advance_to(t, &[]);
    }
    assert_eq!(fed, 25);
    assert!(
        received >= 20,
        "Expected continuous flow past 12 vehicles into long corridor, got only {received}/25"
    );
}

fn make_filtered_port_gate(allowed_models: Vec<String>) -> TrafficGateSimEngine {
    let mut cfg = TrafficGateConfig::default();
    cfg.apply_preset(GatePresetKind::PortTicketGate);
    cfg.approach_lanes = vec![GateSimpleLane::new(
        "Spawn Gate 1",
        straight_line(100.0, 160.0, 0.0),
    )];
    let mut booth = GateBoothLane::new("Gardu 1", straight_line(165.0, 210.0, 0.0));
    booth.allowed_model_paths = allowed_models;
    cfg.booth_lanes = vec![booth];
    cfg.vehicle_pool = vec![car_entry("motor"), car_entry("avanza")];
    TrafficGateSimEngine::new(&cfg, anchor())
}

#[test]
fn multi_gate_routes_vehicles_strictly_by_each_gate_filter() {
    let motor = car_entry("motor");
    let avanza = car_entry("avanza");
    let motor_gate_id = Uuid::new_v4();
    let car_gate_id = Uuid::new_v4();

    let mut gate_motor = make_filtered_port_gate(vec![motor.model_path.clone()]);
    let mut gate_car = make_filtered_port_gate(vec![avanza.model_path.clone()]);
    gate_motor.set_external_spawn_feed(true);
    gate_car.set_external_spawn_feed(true);

    let cor_cfg = TrafficCorridorConfig {
        lanes: vec![TrafficLane::new("Jalur 1", straight_line(0.0, 60.0, 0.0))],
        vehicle_pool: vec![motor.clone(), avanza.clone()],
        min_speed_mps: 10.0,
        max_speed_mps: 12.0,
        spawn_interval_sec: 0.8,
        initial_flow_mode: CorridorFlowMode::Smooth,
        target_gate_ids: vec![motor_gate_id, car_gate_id],
        ..Default::default()
    };
    let mut cor = TrafficCorridorSimEngine::new(&cor_cfg, anchor());

    let mut motor_to_motor_gate = 0usize;
    let mut car_to_car_gate = 0usize;
    for step in 1..=200 {
        let t = step as f64 * 0.1;
        cor.set_external_gate_targets(vec![
            gate_motor.external_target_state(motor_gate_id),
            gate_car.external_target_state(car_gate_id),
        ]);
        cor.advance_to(t, &[]);
        for ex in cor.take_exited_vehicles() {
            if ex.target_gate_id == motor_gate_id {
                assert_eq!(
                    ex.entry.model_path, motor.model_path,
                    "Gate Motor must ONLY receive motor!"
                );
                gate_motor.accept_external_approach_vehicle(&ex.entry, ex.speed, ex.overflow_s);
                motor_to_motor_gate += 1;
            } else if ex.target_gate_id == car_gate_id {
                assert_eq!(
                    ex.entry.model_path, avanza.model_path,
                    "Gate Mobil must ONLY receive avanza!"
                );
                gate_car.accept_external_approach_vehicle(&ex.entry, ex.speed, ex.overflow_s);
                car_to_car_gate += 1;
            } else {
                panic!("Unexpected target gate id");
            }
        }
        gate_motor.advance_to(t, &[]);
        gate_car.advance_to(t, &[]);
    }
    assert!(motor_to_motor_gate > 0, "Expected motors routed to motor gate");
    assert!(car_to_car_gate > 0, "Expected cars routed to car gate");
}

#[test]
fn single_motor_only_gate_never_accepts_non_motor_vehicles_from_staging() {
    let motor = car_entry("motor");
    let avanza = car_entry("avanza");
    let motor_gate_id = Uuid::new_v4();

    let mut gate_motor = make_filtered_port_gate(vec![motor.model_path.clone()]);
    gate_motor.set_external_spawn_feed(true);

    let cfg = TrafficStagingConfig {
        layout_mode: StagingLayoutMode::FilterBypass,
        stage_12_lanes: vec![StagingLane::new("Spawn 1", straight_line(0.0, 40.0, 0.0))],
        stage_23_lanes: vec![StagingLane::new("Buffer 1", straight_line(45.0, 70.0, 0.0))],
        stage_67_lanes: vec![StagingLane::new("Exit Pink 1", straight_line(75.0, 98.0, 0.0))],
        stage_456_lanes: vec![StagingPairedLane::new("A", straight_line(45.0, 70.0, 0.0))],
        vehicle_pool: vec![motor.clone(), avanza.clone()],
        exit_pause_sec: 0.5,
        exit_batch_count: 10,
        prefill_initial: true,
        target_gate_ids: vec![motor_gate_id],
        ..Default::default()
    };
    let mut staging = TrafficStagingSimEngine::new(&cfg, anchor());

    let mut entered_motor_gate = 0usize;
    for step in 1..=200 {
        let t = step as f64 * 0.1;
        staging.set_external_gate_targets(vec![gate_motor.external_target_state(motor_gate_id)]);
        staging.advance_to_with_events(t, &[]);
        for ex in staging.take_exited_vehicles() {
            assert_eq!(
                ex.entry.model_path, motor.model_path,
                "Motor-only Gate must NEVER receive non-motor vehicles"
            );
            gate_motor.accept_external_approach_vehicle(&ex.entry, ex.speed, ex.overflow_s);
            entered_motor_gate += 1;
        }
        gate_motor.advance_to(t, &[]);
    }
    assert!(
        entered_motor_gate > 0,
        "Expected motorbikes to still enter motor-only Gate without being blocked by cars"
    );
}


