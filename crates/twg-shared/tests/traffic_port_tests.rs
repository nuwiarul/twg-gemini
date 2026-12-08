use twg_shared::{
    geo::GeoAnchor,
    traffic_anim::TrafficVehicleEntry,
    traffic_boarding::{BoardingLane, BoardingVesselEntry, VesselActivityMode},
    traffic_gate::GateBoothLane,
    traffic_port::{
        PortAlertStatus, PortBerthCategory, PortBerthConfig, PortLiveAction, TrafficPortConfig,
        TrafficPortRuntime,
    },
    traffic_staging::{StagingLane, StagingPairedLane},
};

fn anchor() -> GeoAnchor {
    GeoAnchor::new(114.4350, -8.1630) // Pelabuhan Gilimanuk
}

fn geo_line(x0: f64, z0: f64, x1: f64, z1: f64) -> Vec<[f64; 3]> {
    let a = anchor();
    let (lng0, lat0, _) = a.local_to_lng_lat_alt([x0 as f32, 0.0, z0 as f32]);
    let (lng1, lat1, _) = a.local_to_lng_lat_alt([x1 as f32, 0.0, z1 as f32]);
    vec![[lng0, lat0, 0.0], [lng1, lat1, 0.0]]
}

fn make_berth(
    name: &str,
    cat: PortBerthCategory,
    z_offset: f64,
    allowed: Vec<String>,
    activity: VesselActivityMode,
    cap: u32,
) -> PortBerthConfig {
    let mut b = PortBerthConfig::new(name, cat);
    b.allowed_model_paths = allowed;
    b.waiting_lanes = vec![BoardingLane::new("Wait 1", geo_line(140.0, z_offset, 180.0, z_offset))];
    b.entry_lanes = vec![BoardingLane::new("Entry 1", geo_line(195.0, z_offset, 220.0, z_offset))];
    b.unload_lanes = vec![BoardingLane::new(
        "Unload 1",
        geo_line(220.0, z_offset + 5.0, 160.0, z_offset + 5.0),
    )];
    b.vessel_arrival_geom = geo_line(280.0, z_offset, 225.0, z_offset);
    b.vessel_departure_geom = geo_line(225.0, z_offset, 280.0, z_offset + 10.0);
    let mut ship = BoardingVesselEntry::new("models/ferry.glb", format!("KMP {name}"), cap);
    ship.activity_mode = activity;
    ship.unload_count = 3;
    b.vessel_pool = vec![ship];
    b
}

fn sample_port_config() -> TrafficPortConfig {
    let mut cfg = TrafficPortConfig::default();
    cfg.stage_12_lanes = vec![StagingLane::new("1-2", geo_line(0.0, 0.0, 30.0, 0.0))];
    cfg.stage_23_lanes = vec![StagingLane::new("2-3", geo_line(35.0, 0.0, 65.0, 0.0))];
    let mut kargo = StagingPairedLane::new("Kargo A", geo_line(70.0, -25.0, 90.0, -25.0));
    kargo.stage_56_geom = geo_line(92.0, -25.0, 110.0, -25.0);
    cfg.stage_456_lanes = vec![kargo];
    cfg.stage_67_lanes = vec![StagingLane::new("6-7", geo_line(112.0, -15.0, 118.0, -5.0))];
    cfg.booth_lanes = vec![
        GateBoothLane::new("Gardu 1", geo_line(100.0, -4.0, 125.0, -4.0)),
        GateBoothLane::new("Gardu 2", geo_line(100.0, 4.0, 125.0, 4.0)),
    ];
    cfg.berths = vec![
        make_berth(
            "MB 1",
            PortBerthCategory::MbPonton,
            -12.0,
            vec!["models/car.glb".into()],
            VesselActivityMode::LoadOnly,
            5,
        ),
        make_berth(
            "LCM 1",
            PortBerthCategory::Lcm,
            18.0,
            vec!["models/truck.glb".into()],
            VesselActivityMode::UnloadThenLoad,
            4,
        ),
    ];
    cfg.unload_exit_lanes = vec![BoardingLane::new("Exit 1", geo_line(150.0, 30.0, 90.0, 30.0))];
    cfg.vehicle_pool = vec![
        TrafficVehicleEntry {
            model_path: "models/car.glb".into(),
            name: "Mobil".into(),
            scale: 1.0,
            length_m: 4.5,
            weight: 1.0,
            rot_y_offset_deg: 0.0,
        },
        TrafficVehicleEntry {
            model_path: "models/truck.glb".into(),
            name: "Truk".into(),
            scale: 1.0,
            length_m: 7.5,
            weight: 1.0,
            rot_y_offset_deg: 0.0,
        },
    ];
    cfg.hijau_spawn_interval_sec = 0.8;
    cfg.kuning_spawn_interval_sec = 0.6;
    cfg.merah_spawn_interval_sec = 0.5;
    cfg.smooth_service_min_sec = 0.4;
    cfg.smooth_service_max_sec = 0.6;
    cfg
}

#[test]
fn gilimanuk_preset_creates_4_mb_and_3_lcm_berths() {
    let mut cfg = TrafficPortConfig::default();
    cfg.apply_gilimanuk_preset();
    assert_eq!(cfg.berths.len(), 7);
    let mb_count = cfg
        .berths
        .iter()
        .filter(|b| b.category == PortBerthCategory::MbPonton)
        .count();
    let lcm_count = cfg
        .berths
        .iter()
        .filter(|b| b.category == PortBerthCategory::Lcm)
        .count();
    assert_eq!(mb_count, 4);
    assert_eq!(lcm_count, 3);
}

#[test]
fn end_to_end_hijau_flows_from_highway_through_gate_into_mb_and_lcm_ships() {
    let cfg = sample_port_config();
    assert!(cfg.has_playable_setup());
    let mut rt = TrafficPortRuntime::new(&cfg, anchor());

    // Advance 90 seconds in Hijau mode
    for step in 1..=90 {
        rt.advance_to(step as f64);
    }

    let st = rt.live_status();
    assert_eq!(st.alert_status, PortAlertStatus::Hijau);
    assert!(
        st.total_boarded > 0,
        "Expected vehicles to flow all the way from Zona 1 -> Gate -> Berth -> Ship, got boarded={}",
        st.total_boarded
    );
    assert!(
        st.total_unloaded >= 3,
        "Expected LCM UnloadThenLoad ship to unload vehicles first, got unloaded={}",
        st.total_unloaded
    );
    assert!(
        !rt.sample_barrier_poses().is_empty(),
        "Expected 3D boom barrier poses for Gate Plaza"
    );
}

#[test]
fn alert_status_kuning_bypasses_kargo_while_merah_uses_kargo() {
    let mut cfg = sample_port_config();
    cfg.initial_alert_status = PortAlertStatus::Kuning;
    let mut rt = TrafficPortRuntime::new(&cfg, anchor());
    for s in 1..=25 {
        rt.advance_to(s as f64);
    }
    assert_eq!(rt.live_status().alert_status, PortAlertStatus::Kuning);

    // Switch live to Merah (Buka-Tutup Kargo)
    rt.apply_action(PortLiveAction::SetAlertStatus {
        status: PortAlertStatus::Merah,
    });
    assert_eq!(rt.live_status().alert_status, PortAlertStatus::Merah);
    for s in 26..=65 {
        rt.advance_to(s as f64);
    }
    assert!(
        rt.live_status().total_boarded > 0,
        "Vehicles should still flow through Kargo -> Gate -> Berth in Merah mode"
    );
}

#[test]
fn stop_spawn_drains_land_queue_and_weather_hold_pauses_new_ships() {
    let cfg = sample_port_config();
    let mut rt = TrafficPortRuntime::new(&cfg, anchor());

    for s in 1..=20 {
        rt.advance_to(s as f64);
    }
    assert!(rt.live_status().total_vehicles > 0);

    // Pause spawning and drain
    rt.apply_action(PortLiveAction::SetSpawnPaused { paused: true });
    assert!(rt.live_status().spawn_paused);

    // Enable weather hold and close MB 1 berth
    rt.apply_action(PortLiveAction::SetWeatherHold { active: true });
    rt.apply_action(PortLiveAction::SetBerthOpen {
        berth_idx: 0,
        is_open: false,
    });
    let st = rt.live_status();
    assert!(st.weather_hold);
    assert!(!st.berths[0].is_open);

    // Resume spawning & clear weather hold
    rt.apply_action(PortLiveAction::SetSpawnPaused { paused: false });
    rt.apply_action(PortLiveAction::SetWeatherHold { active: false });
    assert!(!rt.live_status().spawn_paused);
    assert!(!rt.live_status().weather_hold);
}

#[test]
fn idle_port_vessel_preview_resolves_per_berth_and_default_pool() {
    use twg_shared::traffic_port::resolve_idle_port_vessel_pose;

    let mut cfg = sample_port_config();
    cfg.berths[0].vessel_pool[0].dock_rot_y_deg = 90.0;
    cfg.berths[0].vessel_pool[0].y_offset_m = 1.5;

    let p_berth = resolve_idle_port_vessel_pose(&cfg, anchor(), 0, 0, false)
        .expect("Per-berth vessel preview should resolve at berth 0 dock");
    assert_eq!(p_berth.model_path, "models/ferry.glb");
    assert!((p_berth.y - 1.5).abs() < 1e-3);

    // Default vessel pool fallback preview
    let mut def_ship = BoardingVesselEntry::new("models/lcm_default.glb", "KMP Default", 25);
    def_ship.scale = 1.25;
    cfg.default_vessel_pool.push(def_ship);
    let p_def = resolve_idle_port_vessel_pose(&cfg, anchor(), 1, 0, true)
        .expect("Default pool vessel preview should resolve at berth 1 dock");
    assert_eq!(p_def.model_path, "models/lcm_default.glb");
    assert!((p_def.scale - 1.25).abs() < 1e-4);
}

#[test]
fn two_berths_unloading_through_shared_collector_merge_without_collision() {
    use twg_shared::traffic_port::{PORT_VESSEL_ID_BASE, snap_port_unload_geom};

    let mut cfg = sample_port_config();
    // Both berths unload 6 vehicles simultaneously (just like the 2-berth Gilimanuk scenario!)
    cfg.berths[0].vessel_pool[0].activity_mode = VesselActivityMode::UnloadThenLoad;
    cfg.berths[0].vessel_pool[0].unload_count = 6;
    cfg.berths[0].unload_lanes = vec![BoardingLane::new(
        "Unload MB 1",
        geo_line(220.0, -12.0, 160.0, -12.0),
    )];
    cfg.berths[1].vessel_pool[0].activity_mode = VesselActivityMode::UnloadThenLoad;
    cfg.berths[1].vessel_pool[0].unload_count = 6;
    cfg.berths[1].unload_lanes = vec![BoardingLane::new(
        "Unload LCM 1",
        geo_line(220.0, 18.0, 160.0, 18.0),
    )];

    // Draw 1 shared collector trunk running past both berth unload endpoints (x=160, z=-12..+30)
    // and snapped at the end to the shared exit start (160, 30) -> (90, 30)
    cfg.unload_exit_lanes = vec![BoardingLane::new("Exit 1", geo_line(160.0, 30.0, 90.0, 30.0))];
    let mut conn_geom = geo_line(160.5, -12.5, 160.5, 29.5); // slightly off -> test auto-snap!
    let (sn_s, sn_e) = snap_port_unload_geom(&cfg, anchor(), &mut conn_geom, true, true, 18.0);
    assert!(sn_s, "Connector start should auto-snap to Berth 1 unload end");
    assert!(sn_e, "Connector end should auto-snap to Shared Exit start");
    cfg.unload_connector_lanes = vec![BoardingLane::new("Kolektor Utama", conn_geom)];

    // Also verify a second connector can T-junction snap onto the body of Kolektor Utama
    let mut branch_geom = geo_line(180.0, 5.0, 162.0, 5.0);
    let (_, sn_branch) = snap_port_unload_geom(&cfg, anchor(), &mut branch_geom, false, true, 18.0);
    assert!(sn_branch, "Branch connector end should auto-snap onto Kolektor Utama body");

    let mut rt = TrafficPortRuntime::new(&cfg, anchor());
    // Pause land spawn so we isolate purely the 2-berth simultaneous unloading + collector merge!
    rt.apply_action(PortLiveAction::SetSpawnPaused { paused: true });

    for step in 1..=900 {
        let t = step as f64 * 0.1;
        rt.advance_to(t);
        // Check that NO two vehicles along the shared collector/exit corridor (x <= 160.5, z >= -11.0)
        // overlap or drive side-by-side!
        let poses: Vec<_> = rt
            .sample_poses()
            .into_iter()
            .filter(|p| {
                p.vehicle_id < PORT_VESSEL_ID_BASE && p.x <= 160.6 && p.z >= -11.0
            })
            .collect();
        for i in 0..poses.len() {
            for j in (i + 1)..poses.len() {
                let dx = poses[i].x - poses[j].x;
                let dz = poses[i].z - poses[j].z;
                let dist = (dx * dx + dz * dz).sqrt();
                assert!(
                    dist >= 3.5,
                    "Overlap detected on shared unload collector/exit at t={t:.1}s: dist={dist:.2}m between ({:.1},{:.1}) and ({:.1},{:.1})",
                    poses[i].x, poses[i].z, poses[j].x, poses[j].z
                );
            }
        }
    }

    assert!(
        rt.live_status().total_unloaded >= 12,
        "Expected all 12 unloaded vehicles (6 from Berth 1 + 6 from Berth 2) to merge and exit cleanly, got {}",
        rt.live_status().total_unloaded
    );
}

#[test]
fn shared_exit_random_speed_allows_faster_vehicle_to_overtake_slower_vehicle() {
    use twg_shared::traffic_anim::TrafficBehaviorState;
    use twg_shared::traffic_port::PORT_VESSEL_ID_BASE;

    let mut cfg = sample_port_config();
    // Long 240m shared exit road so faster cars have plenty of distance to overtake slower trucks!
    cfg.berths[0].vessel_pool[0].activity_mode = VesselActivityMode::UnloadThenLoad;
    cfg.berths[0].vessel_pool[0].unload_count = 10;
    cfg.berths[0].unload_lanes = vec![BoardingLane::new(
        "Unload 1",
        geo_line(220.0, 0.0, 180.0, 0.0),
    )];
    cfg.berths[1].vessel_pool[0].activity_mode = VesselActivityMode::LoadOnly;
    cfg.unload_connector_lanes.clear();
    cfg.unload_exit_lanes = vec![BoardingLane::new(
        "Exit Panjang",
        geo_line(180.0, 0.0, -60.0, 0.0),
    )];
    cfg.exit_random_speed_overtake = true;
    cfg.exit_speed_min_mps = 6.0;
    cfg.exit_speed_max_mps = 16.0;
    cfg.exit_overtake_offset_m = 3.2;

    let mut rt = TrafficPortRuntime::new(&cfg, anchor());
    rt.apply_action(PortLiveAction::SetSpawnPaused { paused: true });

    let mut saw_overtaking = false;
    let mut max_speed_seen = 0.0_f32;
    let mut min_cruise_speed_seen = f32::INFINITY;

    for step in 1..=600 {
        rt.advance_to(step as f64 * 0.1);
        for p in rt.sample_poses() {
            if p.vehicle_id >= PORT_VESSEL_ID_BASE {
                continue;
            }
            if p.x < 175.0 && p.x > -55.0 {
                if p.behavior == TrafficBehaviorState::Overtaking {
                    saw_overtaking = true;
                }
                if p.speed_mps > max_speed_seen {
                    max_speed_seen = p.speed_mps;
                }
                if p.speed_mps > 3.0 && p.speed_mps < min_cruise_speed_seen {
                    min_cruise_speed_seen = p.speed_mps;
                }
            }
        }
    }

    assert!(
        saw_overtaking,
        "Expected at least one faster vehicle to laterally pull out and overtake a slower vehicle on SharedUnloadExit!"
    );
    assert!(
        max_speed_seen - min_cruise_speed_seen >= 2.0,
        "Expected randomized speed spread on SharedUnloadExit (min={min_cruise_speed_seen:.2}, max={max_speed_seen:.2})"
    );
    assert!(rt.live_status().total_unloaded >= 10);
}
