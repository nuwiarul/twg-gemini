use chrono::Utc;
use twg_shared::{
    camera_anim::{
        ANIM_TYPE_CAMERA_CINEMATIC, CameraBearingTurnMode, CameraCinematicConfig,
        CameraCinematicKeyframe, CameraCinematicLoopMode, CameraCinematicOrientationMode,
        CameraCinematicPathCurve, CameraEasing, is_camera_anim, is_camera_cinematic_anim,
        parse_camera_cinematic_config, sample_camera_cinematic,
        sample_camera_cinematic_path_points, shortest_angle_delta_deg,
        write_camera_cinematic_config,
    },
    group_anim::anim_is_continuous_unbounded,
    models::Anim,
    route_formation::anim_is_playable,
};
use uuid::Uuid;

fn dummy_cinematic_anim() -> Anim {
    let now = Utc::now();
    Anim {
        id: Uuid::new_v4(),
        operasi_id: Uuid::new_v4(),
        skenario_id: Uuid::new_v4(),
        marker_id: None,
        name: "Cinematic Test".into(),
        anim_type: ANIM_TYPE_CAMERA_CINEMATIC.into(),
        sort_order: 1,
        speed: 1.0,
        duration_sec: 0.0,
        replay: false,
        autoplay: true,
        geom: vec![],
        data: serde_json::json!({}),
        created_by: None,
        allowed_user_ids: Vec::new(),
        created_at: now,
        updated_at: now,
    }
}

#[test]
fn cinematic_roundtrip_spline_bearing_pitch_and_modes() {
    let mut anim = dummy_cinematic_anim();
    assert!(is_camera_anim(&anim));
    assert!(is_camera_cinematic_anim(&anim));
    assert!(!anim_is_playable(&anim, &[]));

    let cfg = CameraCinematicConfig {
        keyframes: vec![
            CameraCinematicKeyframe {
                lng: 115.200,
                lat: -8.650,
                target_altitude_m: 0.0,
                distance_m: 300.0,
                pitch_deg: 30.0,
                bearing_deg: 0.0,
                duration_sec: 4.0,
                hold_sec: 0.0,
                easing: CameraEasing::Linear,
                bearing_turn: CameraBearingTurnMode::Shortest,
                extra_spin_deg: 0.0,
            },
            CameraCinematicKeyframe {
                lng: 115.200,
                lat: -8.640, // North of kf 0
                target_altitude_m: 10.0,
                distance_m: 120.0,
                pitch_deg: 60.0,
                bearing_deg: 90.0,
                duration_sec: 4.0,
                hold_sec: 0.0,
                easing: CameraEasing::Linear,
                bearing_turn: CameraBearingTurnMode::Clockwise,
                extra_spin_deg: 360.0,
            },
        ],
        path_curve: CameraCinematicPathCurve::SmoothSpline,
        orientation_mode: CameraCinematicOrientationMode::PerKeyframe,
        loop_mode: CameraCinematicLoopMode::Once,
        fly_in_sec: 1.0,
        delay_sec: 0.5,
        ..Default::default()
    };

    write_camera_cinematic_config(&mut anim, &cfg);
    assert!(anim_is_playable(&anim, &[]));
    assert!(!anim_is_continuous_unbounded(&anim));

    let parsed = parse_camera_cinematic_config(&anim);
    assert_eq!(parsed.keyframes.len(), 2);
    assert_eq!(anim.geom.len(), 2);
    assert_eq!(parsed.cycle_duration_sec(), 4.0);
    assert_eq!(parsed.total_finite_duration_sec(), Some(5.5));

    // Midpoint check (t = 2.0s out of 4.0s):
    // pitch = 45°, distance = 210m, bearing = 0 + (90 + 360)*0.5 = 225°, heading = 0° (North)
    let mid = sample_camera_cinematic(&parsed, 2.0).unwrap();
    assert!((mid.pitch_deg - 45.0).abs() < 1e-4);
    assert!((mid.distance_m - 210.0).abs() < 1e-4);
    assert!((mid.bearing_deg - 225.0).abs() < 1e-4);
    assert!(shortest_angle_delta_deg(mid.path_heading_deg.unwrap(), 0.0).abs() < 1e-3);

    // Ping-Pong reverse check (t = 6.0s -> halfway back, heading should be 180° South)
    let mut pp = parsed.clone();
    pp.loop_mode = CameraCinematicLoopMode::PingPong;
    write_camera_cinematic_config(&mut anim, &pp);
    assert!(anim_is_continuous_unbounded(&anim));
    let rev = sample_camera_cinematic(&pp, 6.0).unwrap();
    assert!(shortest_angle_delta_deg(rev.path_heading_deg.unwrap(), 180.0).abs() < 1e-3);

    // Loop closed spline check + auto bearing spin + pitch sweep
    let mut lp = parsed;
    lp.loop_mode = CameraCinematicLoopMode::Loop;
    lp.auto_bearing_spin_deg_per_sec = 15.0;
    lp.pitch_sweep_enabled = true;
    lp.pitch_sweep_start_deg = 20.0;
    lp.pitch_sweep_end_deg = 70.0;
    assert_eq!(lp.cycle_duration_sec(), 8.0);
    let mid_lp = sample_camera_cinematic(&lp, 4.0).unwrap();
    assert!((mid_lp.pitch_deg - 45.0).abs() < 1e-3);
    let pts = sample_camera_cinematic_path_points(&lp, 8);
    assert!(pts.len() >= 16);
}
