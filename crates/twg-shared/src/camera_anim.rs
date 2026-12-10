use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::Anim;

pub const ANIM_TYPE_CAMERA_STATIC: &str = "camera_static";
pub const ANIM_TYPE_CAMERA_FOLLOW: &str = "camera_follow";
pub const ANIM_TYPE_CAMERA_CINEMATIC: &str = "camera_cinematic";

pub fn is_camera_static_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_CAMERA_STATIC
}

pub fn is_camera_follow_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_CAMERA_FOLLOW
}

pub fn is_camera_cinematic_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_CAMERA_CINEMATIC
}

pub fn is_camera_anim(anim: &Anim) -> bool {
    is_camera_static_anim(anim) || is_camera_follow_anim(anim) || is_camera_cinematic_anim(anim)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraEasing {
    #[default]
    Smooth,
    EaseOut,
    Linear,
}

impl CameraEasing {
    pub const ALL: &'static [Self] = &[Self::Smooth, Self::EaseOut, Self::Linear];

    pub fn label(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth (Ease In-Out)",
            Self::EaseOut => "Cepat lalu Melambat (Ease Out)",
            Self::Linear => "Konstan (Linear)",
        }
    }

    pub fn eval(self, t: f64) -> f64 {
        let u = t.clamp(0.0, 1.0);
        match self {
            Self::Smooth => u * u * (3.0 - 2.0 * u),
            Self::EaseOut => 1.0 - (1.0 - u).powi(3),
            Self::Linear => u,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraStaticHoldMode {
    /// Fly to target, hold/orbit for `hold_duration_sec`, then finish cleanly.
    #[default]
    HoldDuration,
    /// Stay/orbit at target continuously until stopped or interrupted by user.
    Continuous,
}

impl CameraStaticHoldMode {
    pub const ALL: &'static [Self] = &[Self::HoldDuration, Self::Continuous];

    pub fn label(self) -> &'static str {
        match self {
            Self::HoldDuration => "Tahan N Detik lalu Selesai",
            Self::Continuous => "Terus Aktif (Sampai Stop / Orbit Terus)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraFollowPreset {
    #[default]
    Rear,
    Front,
    Right,
    Left,
    TopDown,
    Custom,
}

impl CameraFollowPreset {
    pub const ALL: &'static [Self] = &[
        Self::Rear,
        Self::Front,
        Self::Right,
        Self::Left,
        Self::TopDown,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Rear => "Belakang (Chase)",
            Self::Front => "Depan (Front)",
            Self::Right => "Samping Kanan",
            Self::Left => "Samping Kiri",
            Self::TopDown => "Atas / Drone",
            Self::Custom => "Kustom",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Rear => "Belakang",
            Self::Front => "Depan",
            Self::Right => "Kanan",
            Self::Left => "Kiri",
            Self::TopDown => "Drone",
            Self::Custom => "Kustom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraFollowStopMode {
    /// Keep following until stopped manually, replaced by another camera anim, or interrupted.
    #[default]
    UntilStopped,
    /// Finish automatically once the bound target marker's active route animation finishes.
    UntilTargetRouteFinishes,
    /// Follow for a fixed duration (seconds) then finish cleanly (useful for multi-angle Groups).
    FixedDuration,
}

impl CameraFollowStopMode {
    pub const ALL: &'static [Self] = &[
        Self::UntilStopped,
        Self::UntilTargetRouteFinishes,
        Self::FixedDuration,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::UntilStopped => "Ikuti Terus (Sampai Stop)",
            Self::UntilTargetRouteFinishes => "Berhenti Saat Rute Target Selesai",
            Self::FixedDuration => "Durasi Tertentu (Detik)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraStaticConfig {
    #[serde(default)]
    pub lng: f64,
    #[serde(default)]
    pub lat: f64,
    #[serde(default)]
    pub target_altitude_m: f64,
    #[serde(default = "default_static_distance")]
    pub distance_m: f64,
    #[serde(default = "default_static_pitch")]
    pub pitch_deg: f64,
    #[serde(default)]
    pub bearing_deg: f64,
    #[serde(default = "default_fly_duration")]
    pub fly_duration_sec: f64,
    #[serde(default)]
    pub easing: CameraEasing,
    #[serde(default)]
    pub fly_arc_m: f64,
    #[serde(default)]
    pub orbit_enabled: bool,
    #[serde(default = "default_orbit_speed")]
    pub orbit_speed_deg_per_sec: f64,
    #[serde(default)]
    pub hold_mode: CameraStaticHoldMode,
    #[serde(default)]
    pub hold_duration_sec: f64,
    #[serde(default)]
    pub delay_sec: f64,
}

fn default_static_distance() -> f64 {
    250.0
}
fn default_static_pitch() -> f64 {
    48.0
}
fn default_fly_duration() -> f64 {
    2.5
}
fn default_orbit_speed() -> f64 {
    12.0
}

impl Default for CameraStaticConfig {
    fn default() -> Self {
        Self {
            lng: 0.0,
            lat: 0.0,
            target_altitude_m: 0.0,
            distance_m: default_static_distance(),
            pitch_deg: default_static_pitch(),
            bearing_deg: 0.0,
            fly_duration_sec: default_fly_duration(),
            easing: CameraEasing::Smooth,
            fly_arc_m: 0.0,
            orbit_enabled: false,
            orbit_speed_deg_per_sec: default_orbit_speed(),
            hold_mode: CameraStaticHoldMode::HoldDuration,
            hold_duration_sec: 0.0,
            delay_sec: 0.0,
        }
    }
}

impl CameraStaticConfig {
    pub fn sanitized(mut self) -> Self {
        if !self.lng.is_finite() {
            self.lng = 0.0;
        }
        if !self.lat.is_finite() {
            self.lat = 0.0;
        }
        self.lng = self.lng.clamp(-180.0, 180.0);
        self.lat = self.lat.clamp(-85.0, 85.0);
        self.target_altitude_m = if self.target_altitude_m.is_finite() {
            self.target_altitude_m.clamp(-100.0, 5000.0)
        } else {
            0.0
        };
        self.distance_m = if self.distance_m.is_finite() {
            self.distance_m.clamp(3.0, 80_000.0)
        } else {
            default_static_distance()
        };
        self.pitch_deg = if self.pitch_deg.is_finite() {
            self.pitch_deg.clamp(5.0, 82.0)
        } else {
            default_static_pitch()
        };
        self.bearing_deg = if self.bearing_deg.is_finite() {
            self.bearing_deg.rem_euclid(360.0)
        } else {
            0.0
        };
        self.fly_duration_sec = if self.fly_duration_sec.is_finite() {
            self.fly_duration_sec.clamp(0.0, 60.0)
        } else {
            default_fly_duration()
        };
        self.fly_arc_m = if self.fly_arc_m.is_finite() {
            self.fly_arc_m.clamp(0.0, 5000.0)
        } else {
            0.0
        };
        self.orbit_speed_deg_per_sec = if self.orbit_speed_deg_per_sec.is_finite() {
            self.orbit_speed_deg_per_sec.clamp(-120.0, 120.0)
        } else {
            default_orbit_speed()
        };
        self.hold_duration_sec = if self.hold_duration_sec.is_finite() {
            self.hold_duration_sec.clamp(0.0, 3600.0)
        } else {
            0.0
        };
        self.delay_sec = if self.delay_sec.is_finite() {
            self.delay_sec.clamp(0.0, 3600.0)
        } else {
            0.0
        };
        self
    }

    pub fn is_continuous(&self) -> bool {
        self.hold_mode == CameraStaticHoldMode::Continuous
    }

    pub fn total_finite_duration_sec(&self) -> Option<f64> {
        if self.is_continuous() {
            None
        } else {
            Some(self.delay_sec + self.fly_duration_sec + self.hold_duration_sec)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraFollowConfig {
    #[serde(default)]
    pub target_marker_id: Option<Uuid>,
    #[serde(default = "default_follow_height_offset")]
    pub height_offset_m: f64,
    #[serde(default)]
    pub preset: CameraFollowPreset,
    #[serde(default = "default_true")]
    pub follow_heading: bool,
    /// Relative offset from target heading when `follow_heading == true`
    /// (`0°` = Rear/Chase, `180°` = Front, `-90°` = Right side, `+90°` = Left side),
    /// or absolute compass bearing (`0..360°`) when `follow_heading == false`.
    #[serde(default)]
    pub bearing_offset_deg: f64,
    #[serde(default = "default_follow_distance")]
    pub distance_m: f64,
    #[serde(default = "default_follow_pitch")]
    pub pitch_deg: f64,
    #[serde(default = "default_fly_in")]
    pub fly_in_sec: f64,
    #[serde(default = "default_pos_smooth")]
    pub position_smoothness: f64,
    #[serde(default = "default_rot_smooth")]
    pub rotation_smoothness: f64,
    #[serde(default)]
    pub stop_mode: CameraFollowStopMode,
    #[serde(default = "default_follow_duration")]
    pub duration_sec: f64,
    #[serde(default)]
    pub delay_sec: f64,
}

fn default_true() -> bool {
    true
}
fn default_follow_height_offset() -> f64 {
    2.0
}
fn default_follow_distance() -> f64 {
    65.0
}
fn default_follow_pitch() -> f64 {
    52.0
}
fn default_fly_in() -> f64 {
    1.2
}
fn default_pos_smooth() -> f64 {
    8.0
}
fn default_rot_smooth() -> f64 {
    4.5
}
fn default_follow_duration() -> f64 {
    10.0
}

impl Default for CameraFollowConfig {
    fn default() -> Self {
        Self {
            target_marker_id: None,
            height_offset_m: default_follow_height_offset(),
            preset: CameraFollowPreset::Rear,
            follow_heading: true,
            bearing_offset_deg: 0.0,
            distance_m: default_follow_distance(),
            pitch_deg: default_follow_pitch(),
            fly_in_sec: default_fly_in(),
            position_smoothness: default_pos_smooth(),
            rotation_smoothness: default_rot_smooth(),
            stop_mode: CameraFollowStopMode::UntilStopped,
            duration_sec: default_follow_duration(),
            delay_sec: 0.0,
        }
    }
}

impl CameraFollowConfig {
    pub fn apply_preset(&mut self, preset: CameraFollowPreset) {
        self.preset = preset;
        match preset {
            CameraFollowPreset::Rear => {
                self.follow_heading = true;
                self.bearing_offset_deg = 0.0;
                self.pitch_deg = 52.0;
                self.distance_m = 65.0;
            }
            CameraFollowPreset::Front => {
                self.follow_heading = true;
                self.bearing_offset_deg = 180.0;
                self.pitch_deg = 56.0;
                self.distance_m = 55.0;
            }
            CameraFollowPreset::Right => {
                self.follow_heading = true;
                self.bearing_offset_deg = -90.0;
                self.pitch_deg = 54.0;
                self.distance_m = 70.0;
            }
            CameraFollowPreset::Left => {
                self.follow_heading = true;
                self.bearing_offset_deg = 90.0;
                self.pitch_deg = 54.0;
                self.distance_m = 70.0;
            }
            CameraFollowPreset::TopDown => {
                self.follow_heading = true;
                self.bearing_offset_deg = 0.0;
                self.pitch_deg = 14.0;
                self.distance_m = 180.0;
            }
            CameraFollowPreset::Custom => {}
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.height_offset_m = if self.height_offset_m.is_finite() {
            self.height_offset_m.clamp(-20.0, 200.0)
        } else {
            default_follow_height_offset()
        };
        self.bearing_offset_deg = if self.bearing_offset_deg.is_finite() {
            if self.follow_heading {
                let mut v = (self.bearing_offset_deg + 180.0).rem_euclid(360.0) - 180.0;
                if v <= -180.0 {
                    v = 180.0;
                }
                v
            } else {
                self.bearing_offset_deg.rem_euclid(360.0)
            }
        } else {
            0.0
        };
        self.distance_m = if self.distance_m.is_finite() {
            self.distance_m.clamp(3.0, 80_000.0)
        } else {
            default_follow_distance()
        };
        self.pitch_deg = if self.pitch_deg.is_finite() {
            self.pitch_deg.clamp(5.0, 82.0)
        } else {
            default_follow_pitch()
        };
        self.fly_in_sec = if self.fly_in_sec.is_finite() {
            self.fly_in_sec.clamp(0.0, 30.0)
        } else {
            default_fly_in()
        };
        self.position_smoothness = if self.position_smoothness.is_finite() {
            self.position_smoothness.clamp(1.0, 25.0)
        } else {
            default_pos_smooth()
        };
        self.rotation_smoothness = if self.rotation_smoothness.is_finite() {
            self.rotation_smoothness.clamp(0.5, 20.0)
        } else {
            default_rot_smooth()
        };
        self.duration_sec = if self.duration_sec.is_finite() {
            self.duration_sec.clamp(0.5, 3600.0)
        } else {
            default_follow_duration()
        };
        self.delay_sec = if self.delay_sec.is_finite() {
            self.delay_sec.clamp(0.0, 3600.0)
        } else {
            0.0
        };
        self
    }

    pub fn is_continuous(&self) -> bool {
        self.stop_mode == CameraFollowStopMode::UntilStopped
    }

    /// Computes desired TacticalCamera compass bearing (`0..360°`, where `0°` looks North / `-Z`
    /// and `90°` looks East / `+X`) given a marker's `rot_y` in degrees (where `0°` faces South
    /// / `+Z` and `180°` faces North / `-Z`).
    pub fn desired_bearing_deg(&self, marker_rot_y_deg: f64) -> f64 {
        if self.follow_heading {
            let chase_bearing = (180.0 - marker_rot_y_deg).rem_euclid(360.0);
            (chase_bearing + self.bearing_offset_deg).rem_euclid(360.0)
        } else {
            self.bearing_offset_deg.rem_euclid(360.0)
        }
    }
}

/// Signed shortest angular difference in degrees (`-180..=180`) from `from_deg` to `to_deg`.
pub fn shortest_angle_delta_deg(from_deg: f64, to_deg: f64) -> f64 {
    let mut d = (to_deg - from_deg) % 360.0;
    if d > 180.0 {
        d -= 360.0;
    } else if d < -180.0 {
        d += 360.0;
    }
    d
}

/// Interpolates compass angles along the shortest arc.
pub fn lerp_angle_deg(from_deg: f64, to_deg: f64, t: f64) -> f64 {
    (from_deg + shortest_angle_delta_deg(from_deg, to_deg) * t.clamp(0.0, 1.0)).rem_euclid(360.0)
}

pub fn parse_camera_static_config(anim: &Anim) -> CameraStaticConfig {
    let mut cfg: CameraStaticConfig = anim
        .data
        .get("camera_static")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.lng.abs() < 1e-9
        && cfg.lat.abs() < 1e-9
        && let Some(p) = anim.geom.first()
    {
        cfg.lng = p[0];
        cfg.lat = p[1];
        if cfg.target_altitude_m.abs() < 1e-9 {
            cfg.target_altitude_m = p[2];
        }
    }
    cfg.sanitized()
}

pub fn write_camera_static_config(anim: &mut Anim, cfg: &CameraStaticConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "camera_static".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    anim.geom = vec![[clean.lng, clean.lat, clean.target_altitude_m]];
    anim.duration_sec = clean.total_finite_duration_sec().unwrap_or(0.0);
}

pub fn parse_camera_follow_config(anim: &Anim) -> CameraFollowConfig {
    let mut cfg: CameraFollowConfig = anim
        .data
        .get("camera_follow")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.target_marker_id.is_none() {
        cfg.target_marker_id = anim.marker_id;
    }
    cfg.sanitized()
}

pub fn write_camera_follow_config(anim: &mut Anim, cfg: &CameraFollowConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "camera_follow".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    anim.marker_id = clean.target_marker_id;
    anim.duration_sec = match clean.stop_mode {
        CameraFollowStopMode::FixedDuration => clean.delay_sec + clean.duration_sec,
        CameraFollowStopMode::UntilStopped | CameraFollowStopMode::UntilTargetRouteFinishes => 0.0,
    };
}

// ---------------------------------------------------------------------------
// Camera Cinematic (Multi-Keyframe Spline Tour, Drone Auto-Heading, Look-At POI)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraCinematicPathCurve {
    #[default]
    SmoothSpline,
    Linear,
}

impl CameraCinematicPathCurve {
    pub const ALL: &'static [Self] = &[Self::SmoothSpline, Self::Linear];

    pub fn label(self) -> &'static str {
        match self {
            Self::SmoothSpline => "Kurva Halus (Spline)",
            Self::Linear => "Garis Lurus (Linear)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraCinematicOrientationMode {
    /// Interpolate each keyframe's saved bearing, pitch, and distance smoothly.
    #[default]
    PerKeyframe,
    /// Align camera bearing automatically along the route travel direction (Drone / Flythrough).
    FollowPathHeading,
    /// Fly along the route while keeping the camera focused on a single POI / 3D Marker (Parallax).
    LookAtPoint,
}

impl CameraCinematicOrientationMode {
    pub const ALL: &'static [Self] = &[
        Self::PerKeyframe,
        Self::FollowPathHeading,
        Self::LookAtPoint,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::PerKeyframe => "Per-Titik (Bebas / Director)",
            Self::FollowPathHeading => "Ikuti Arah Rute (Drone)",
            Self::LookAtPoint => "Fokus 1 Titik / Objek (POI)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::PerKeyframe => "Per-Titik",
            Self::FollowPathHeading => "Drone",
            Self::LookAtPoint => "Fokus POI",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraCinematicLoopMode {
    #[default]
    Once,
    Loop,
    PingPong,
}

impl CameraCinematicLoopMode {
    pub const ALL: &'static [Self] = &[Self::Once, Self::Loop, Self::PingPong];

    pub fn label(self) -> &'static str {
        match self {
            Self::Once => "Sekali Jalan (Berhenti di Akhir)",
            Self::Loop => "Putar Terus (Loop Melingkar)",
            Self::PingPong => "Bolak-Balik (Ping-Pong)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Once => "Sekali",
            Self::Loop => "Loop",
            Self::PingPong => "Ping-Pong",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraBearingTurnMode {
    #[default]
    Shortest,
    Clockwise,
    CounterClockwise,
}

impl CameraBearingTurnMode {
    pub const ALL: &'static [Self] = &[Self::Shortest, Self::Clockwise, Self::CounterClockwise];

    pub fn label(self) -> &'static str {
        match self {
            Self::Shortest => "Terpendek",
            Self::Clockwise => "Searah Jarum Jam (+)",
            Self::CounterClockwise => "Berlawanan (-)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraCinematicKeyframe {
    #[serde(default)]
    pub lng: f64,
    #[serde(default)]
    pub lat: f64,
    #[serde(default)]
    pub target_altitude_m: f64,
    #[serde(default = "default_cinematic_distance")]
    pub distance_m: f64,
    #[serde(default = "default_cinematic_pitch")]
    pub pitch_deg: f64,
    #[serde(default)]
    pub bearing_deg: f64,
    /// Transition duration (seconds) from the previous keyframe to this keyframe.
    /// For keyframe 0, used as the wrap-around duration in `Loop` mode or solo duration when `keyframes.len() == 1`.
    #[serde(default = "default_cinematic_seg_duration")]
    pub duration_sec: f64,
    /// Optional hold/dwell duration (seconds) at this keyframe.
    #[serde(default)]
    pub hold_sec: f64,
    #[serde(default)]
    pub easing: CameraEasing,
    #[serde(default)]
    pub bearing_turn: CameraBearingTurnMode,
    /// Extra bearing spin (degrees, e.g. +360 or -180) added across the segment arriving at this keyframe.
    #[serde(default)]
    pub extra_spin_deg: f64,
}

fn default_cinematic_distance() -> f64 {
    200.0
}
fn default_cinematic_pitch() -> f64 {
    48.0
}
fn default_cinematic_seg_duration() -> f64 {
    4.0
}
fn default_cinematic_fly_in() -> f64 {
    1.5
}
fn default_pitch_sweep_start() -> f64 {
    28.0
}
fn default_pitch_sweep_end() -> f64 {
    64.0
}
fn default_heading_smooth() -> f64 {
    4.5
}
fn default_poi_height_offset() -> f64 {
    2.0
}

impl Default for CameraCinematicKeyframe {
    fn default() -> Self {
        Self {
            lng: 0.0,
            lat: 0.0,
            target_altitude_m: 0.0,
            distance_m: default_cinematic_distance(),
            pitch_deg: default_cinematic_pitch(),
            bearing_deg: 0.0,
            duration_sec: default_cinematic_seg_duration(),
            hold_sec: 0.0,
            easing: CameraEasing::Smooth,
            bearing_turn: CameraBearingTurnMode::Shortest,
            extra_spin_deg: 0.0,
        }
    }
}

impl CameraCinematicKeyframe {
    pub fn sanitized(mut self) -> Self {
        if !self.lng.is_finite() {
            self.lng = 0.0;
        }
        if !self.lat.is_finite() {
            self.lat = 0.0;
        }
        self.lng = self.lng.clamp(-180.0, 180.0);
        self.lat = self.lat.clamp(-85.0, 85.0);
        self.target_altitude_m = if self.target_altitude_m.is_finite() {
            self.target_altitude_m.clamp(-100.0, 5000.0)
        } else {
            0.0
        };
        self.distance_m = if self.distance_m.is_finite() {
            self.distance_m.clamp(3.0, 80_000.0)
        } else {
            default_cinematic_distance()
        };
        self.pitch_deg = if self.pitch_deg.is_finite() {
            self.pitch_deg.clamp(5.0, 82.0)
        } else {
            default_cinematic_pitch()
        };
        self.bearing_deg = if self.bearing_deg.is_finite() {
            self.bearing_deg.rem_euclid(360.0)
        } else {
            0.0
        };
        self.duration_sec = if self.duration_sec.is_finite() {
            self.duration_sec.clamp(0.2, 300.0)
        } else {
            default_cinematic_seg_duration()
        };
        self.hold_sec = if self.hold_sec.is_finite() {
            self.hold_sec.clamp(0.0, 600.0)
        } else {
            0.0
        };
        self.extra_spin_deg = if self.extra_spin_deg.is_finite() {
            self.extra_spin_deg.clamp(-1080.0, 1080.0)
        } else {
            0.0
        };
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraCinematicConfig {
    #[serde(default)]
    pub keyframes: Vec<CameraCinematicKeyframe>,
    #[serde(default)]
    pub path_curve: CameraCinematicPathCurve,
    #[serde(default)]
    pub orientation_mode: CameraCinematicOrientationMode,
    #[serde(default)]
    pub loop_mode: CameraCinematicLoopMode,
    #[serde(default = "default_cinematic_fly_in")]
    pub fly_in_sec: f64,
    #[serde(default)]
    pub delay_sec: f64,
    /// Continuous bearing rotation (°/sec) layered over the camera bearing while playing.
    #[serde(default)]
    pub auto_bearing_spin_deg_per_sec: f64,
    /// Optional smooth pitch sweep across the cycle (`pitch_sweep_start_deg` -> `pitch_sweep_end_deg`).
    #[serde(default)]
    pub pitch_sweep_enabled: bool,
    #[serde(default = "default_pitch_sweep_start")]
    pub pitch_sweep_start_deg: f64,
    #[serde(default = "default_pitch_sweep_end")]
    pub pitch_sweep_end_deg: f64,
    /// Relative bearing offset (deg) used in `FollowPathHeading` mode.
    #[serde(default)]
    pub heading_bearing_offset_deg: f64,
    /// Rotational smoothing factor for `FollowPathHeading` mode.
    #[serde(default = "default_heading_smooth")]
    pub heading_smoothness: f64,
    /// Target 3D marker for `LookAtPoint` mode (if None, uses `poi_lng/poi_lat/poi_alt_m`).
    #[serde(default)]
    pub poi_marker_id: Option<Uuid>,
    #[serde(default)]
    pub poi_lng: f64,
    #[serde(default)]
    pub poi_lat: f64,
    #[serde(default)]
    pub poi_alt_m: f64,
    #[serde(default = "default_poi_height_offset")]
    pub poi_height_offset_m: f64,
}

impl Default for CameraCinematicConfig {
    fn default() -> Self {
        Self {
            keyframes: Vec::new(),
            path_curve: CameraCinematicPathCurve::SmoothSpline,
            orientation_mode: CameraCinematicOrientationMode::PerKeyframe,
            loop_mode: CameraCinematicLoopMode::Once,
            fly_in_sec: default_cinematic_fly_in(),
            delay_sec: 0.0,
            auto_bearing_spin_deg_per_sec: 0.0,
            pitch_sweep_enabled: false,
            pitch_sweep_start_deg: default_pitch_sweep_start(),
            pitch_sweep_end_deg: default_pitch_sweep_end(),
            heading_bearing_offset_deg: 0.0,
            heading_smoothness: default_heading_smooth(),
            poi_marker_id: None,
            poi_lng: 0.0,
            poi_lat: 0.0,
            poi_alt_m: 0.0,
            poi_height_offset_m: default_poi_height_offset(),
        }
    }
}

impl CameraCinematicConfig {
    pub fn sanitized(mut self) -> Self {
        self.keyframes = self
            .keyframes
            .into_iter()
            .map(CameraCinematicKeyframe::sanitized)
            .collect();
        self.fly_in_sec = if self.fly_in_sec.is_finite() {
            self.fly_in_sec.clamp(0.0, 30.0)
        } else {
            default_cinematic_fly_in()
        };
        self.delay_sec = if self.delay_sec.is_finite() {
            self.delay_sec.clamp(0.0, 3600.0)
        } else {
            0.0
        };
        self.auto_bearing_spin_deg_per_sec = if self.auto_bearing_spin_deg_per_sec.is_finite() {
            self.auto_bearing_spin_deg_per_sec.clamp(-120.0, 120.0)
        } else {
            0.0
        };
        self.pitch_sweep_start_deg = if self.pitch_sweep_start_deg.is_finite() {
            self.pitch_sweep_start_deg.clamp(5.0, 82.0)
        } else {
            default_pitch_sweep_start()
        };
        self.pitch_sweep_end_deg = if self.pitch_sweep_end_deg.is_finite() {
            self.pitch_sweep_end_deg.clamp(5.0, 82.0)
        } else {
            default_pitch_sweep_end()
        };
        self.heading_bearing_offset_deg = if self.heading_bearing_offset_deg.is_finite() {
            let mut v = (self.heading_bearing_offset_deg + 180.0).rem_euclid(360.0) - 180.0;
            if v <= -180.0 {
                v = 180.0;
            }
            v
        } else {
            0.0
        };
        self.heading_smoothness = if self.heading_smoothness.is_finite() {
            self.heading_smoothness.clamp(0.5, 20.0)
        } else {
            default_heading_smooth()
        };
        if !self.poi_lng.is_finite() {
            self.poi_lng = 0.0;
        }
        if !self.poi_lat.is_finite() {
            self.poi_lat = 0.0;
        }
        self.poi_lng = self.poi_lng.clamp(-180.0, 180.0);
        self.poi_lat = self.poi_lat.clamp(-85.0, 85.0);
        self.poi_alt_m = if self.poi_alt_m.is_finite() {
            self.poi_alt_m.clamp(-100.0, 5000.0)
        } else {
            0.0
        };
        self.poi_height_offset_m = if self.poi_height_offset_m.is_finite() {
            self.poi_height_offset_m.clamp(-20.0, 500.0)
        } else {
            default_poi_height_offset()
        };
        self
    }

    pub fn is_continuous(&self) -> bool {
        matches!(
            self.loop_mode,
            CameraCinematicLoopMode::Loop | CameraCinematicLoopMode::PingPong
        )
    }

    pub fn has_playable_setup(&self) -> bool {
        !self.keyframes.is_empty()
    }

    /// Duration of one forward pass (or one closed loop cycle when `loop_mode == Loop`).
    pub fn cycle_duration_sec(&self) -> f64 {
        let n = self.keyframes.len();
        if n == 0 {
            return 0.0;
        }
        if n == 1 {
            let kf = &self.keyframes[0];
            return kf.hold_sec.max(kf.duration_sec).max(1.0);
        }
        let mut total = self.keyframes[0].hold_sec;
        for kf in &self.keyframes[1..] {
            total += kf.duration_sec + kf.hold_sec;
        }
        if self.loop_mode == CameraCinematicLoopMode::Loop {
            total += self.keyframes[0].duration_sec;
        }
        total.max(0.2)
    }

    pub fn total_finite_duration_sec(&self) -> Option<f64> {
        if self.is_continuous() || self.keyframes.is_empty() {
            None
        } else {
            Some(self.delay_sec + self.fly_in_sec + self.cycle_duration_sec())
        }
    }

    /// Returns true if a fixed POI coordinate (`poi_lng`/`poi_lat`) has been set.
    pub fn has_fixed_poi(&self) -> bool {
        self.poi_lng.abs() > 1e-7 || self.poi_lat.abs() > 1e-7
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraCinematicSample {
    pub lng: f64,
    pub lat: f64,
    pub target_altitude_m: f64,
    pub distance_m: f64,
    pub pitch_deg: f64,
    pub bearing_deg: f64,
    /// Compass heading (`0..360°`) along the path travel tangent, if moving horizontally.
    pub path_heading_deg: Option<f64>,
    /// Active keyframe index (`0..keyframes.len()`).
    pub keyframe_index: usize,
    /// Normalized cycle progress (`0.0..=1.0`).
    pub cycle_progress: f64,
    /// True while dwelling/holding at a keyframe.
    pub is_holding: bool,
}

/// Computes signed bearing delta (deg) from `from_deg` to `to_deg` according to `turn` plus `extra_spin_deg`.
pub fn turn_angle_delta_deg(
    from_deg: f64,
    to_deg: f64,
    turn: CameraBearingTurnMode,
    extra_spin_deg: f64,
) -> f64 {
    let base = match turn {
        CameraBearingTurnMode::Shortest => shortest_angle_delta_deg(from_deg, to_deg),
        CameraBearingTurnMode::Clockwise => (to_deg - from_deg).rem_euclid(360.0),
        CameraBearingTurnMode::CounterClockwise => {
            let cw = (to_deg - from_deg).rem_euclid(360.0);
            if cw < 1e-6 {
                0.0
            } else {
                cw - 360.0
            }
        }
    };
    base + extra_spin_deg
}

fn catmull_rom(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

fn catmull_rom_deriv(p0: f64, p1: f64, p2: f64, p3: f64, t: f64) -> f64 {
    let t2 = t * t;
    0.5 * ((-p0 + p2)
        + 2.0 * (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t
        + 3.0 * (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t2)
}

fn heading_from_dlng_dlat(dlng: f64, dlat: f64, ref_lat: f64) -> Option<f64> {
    let dx = dlng * ref_lat.to_radians().cos().max(0.05);
    let dy = dlat;
    if dx * dx + dy * dy < 1e-16 {
        None
    } else {
        Some(dx.atan2(dy).to_degrees().rem_euclid(360.0))
    }
}

/// Evaluates a `CameraCinematicConfig` at `elapsed_sec` (measured after `delay_sec` and `fly_in_sec`).
pub fn sample_camera_cinematic(
    cfg: &CameraCinematicConfig,
    elapsed_sec: f64,
) -> Option<CameraCinematicSample> {
    let n = cfg.keyframes.len();
    if n == 0 {
        return None;
    }

    let elapsed = elapsed_sec.max(0.0);
    let cycle_dur = cfg.cycle_duration_sec().max(0.2);

    // Map elapsed time into `(local_t, reverse_travel, cycle_progress)`
    let (local_t, reverse_travel) = match cfg.loop_mode {
        CameraCinematicLoopMode::Once => (elapsed.min(cycle_dur), false),
        CameraCinematicLoopMode::Loop => (elapsed.rem_euclid(cycle_dur), false),
        CameraCinematicLoopMode::PingPong => {
            let two = cycle_dur * 2.0;
            let p = elapsed.rem_euclid(two);
            if p <= cycle_dur {
                (p, false)
            } else {
                (two - p, true)
            }
        }
    };
    let cycle_progress = (local_t / cycle_dur).clamp(0.0, 1.0);

    // Solo keyframe cinematic (orbit/pitch sweep in place)
    if n == 1 {
        let kf = &cfg.keyframes[0];
        let mut pitch = kf.pitch_deg;
        if cfg.pitch_sweep_enabled {
            let e = kf.easing.eval(cycle_progress);
            pitch = cfg.pitch_sweep_start_deg
                + (cfg.pitch_sweep_end_deg - cfg.pitch_sweep_start_deg) * e;
        }
        let extra = kf.extra_spin_deg * cycle_progress;
        let spin = cfg.auto_bearing_spin_deg_per_sec * elapsed;
        let bearing = (kf.bearing_deg + extra + spin).rem_euclid(360.0);
        return Some(CameraCinematicSample {
            lng: kf.lng,
            lat: kf.lat,
            target_altitude_m: kf.target_altitude_m,
            distance_m: kf.distance_m,
            pitch_deg: pitch.clamp(5.0, 82.0),
            bearing_deg: bearing,
            path_heading_deg: None,
            keyframe_index: 0,
            cycle_progress,
            is_holding: false,
        });
    }

    // Build segment schedule:
    // Hold(0) -> Seg(0->1) -> Hold(1) -> ... -> Seg(n-2 -> n-1) -> Hold(n-1) [-> Seg(n-1 -> 0) if Loop]
    let closed_loop = cfg.loop_mode == CameraCinematicLoopMode::Loop;
    let mut cursor = 0.0_f64;

    // Helper to evaluate a segment from index `i0` to `i1` at raw fraction `u in [0, 1]`
    let eval_segment = |i0: usize, i1: usize, u_raw: f64| -> CameraCinematicSample {
        let k1 = &cfg.keyframes[i0];
        let k2 = &cfg.keyframes[i1];
        let u = k2.easing.eval(u_raw.clamp(0.0, 1.0));

        let (lng, lat, alt, dlng, dlat) = match cfg.path_curve {
            CameraCinematicPathCurve::Linear => {
                let dl = k2.lng - k1.lng;
                let da = k2.lat - k1.lat;
                (
                    k1.lng + dl * u,
                    k1.lat + da * u,
                    k1.target_altitude_m + (k2.target_altitude_m - k1.target_altitude_m) * u,
                    dl,
                    da,
                )
            }
            CameraCinematicPathCurve::SmoothSpline => {
                let i_prev = if closed_loop {
                    (i0 + n - 1) % n
                } else {
                    i0.saturating_sub(1)
                };
                let i_next = if closed_loop {
                    (i1 + 1) % n
                } else {
                    (i1 + 1).min(n - 1)
                };
                let k0 = &cfg.keyframes[i_prev];
                let k3 = &cfg.keyframes[i_next];
                let lng = catmull_rom(k0.lng, k1.lng, k2.lng, k3.lng, u);
                let lat = catmull_rom(k0.lat, k1.lat, k2.lat, k3.lat, u);
                let alt = catmull_rom(
                    k0.target_altitude_m,
                    k1.target_altitude_m,
                    k2.target_altitude_m,
                    k3.target_altitude_m,
                    u,
                );
                let dl = catmull_rom_deriv(k0.lng, k1.lng, k2.lng, k3.lng, u);
                let da = catmull_rom_deriv(k0.lat, k1.lat, k2.lat, k3.lat, u);
                (lng, lat, alt, dl, da)
            }
        };

        let dist = k1.distance_m + (k2.distance_m - k1.distance_m) * u;
        let mut pitch = k1.pitch_deg + (k2.pitch_deg - k1.pitch_deg) * u;
        if cfg.pitch_sweep_enabled {
            let sweep_u = CameraEasing::Smooth.eval(cycle_progress);
            pitch = cfg.pitch_sweep_start_deg
                + (cfg.pitch_sweep_end_deg - cfg.pitch_sweep_start_deg) * sweep_u;
        }
        let d_bearing =
            turn_angle_delta_deg(k1.bearing_deg, k2.bearing_deg, k2.bearing_turn, k2.extra_spin_deg);
        let base_bearing = (k1.bearing_deg + d_bearing * u).rem_euclid(360.0);
        let bearing =
            (base_bearing + cfg.auto_bearing_spin_deg_per_sec * elapsed).rem_euclid(360.0);

        let (tdl, tda) = if reverse_travel {
            (-dlng, -dlat)
        } else {
            (dlng, dlat)
        };
        let path_heading_deg = heading_from_dlng_dlat(tdl, tda, lat)
            .or_else(|| heading_from_dlng_dlat(if reverse_travel { k1.lng - k2.lng } else { k2.lng - k1.lng }, if reverse_travel { k1.lat - k2.lat } else { k2.lat - k1.lat }, lat));

        CameraCinematicSample {
            lng,
            lat,
            target_altitude_m: alt,
            distance_m: dist.clamp(3.0, 80_000.0),
            pitch_deg: pitch.clamp(5.0, 82.0),
            bearing_deg: bearing,
            path_heading_deg,
            keyframe_index: i0,
            cycle_progress,
            is_holding: false,
        }
    };

    let eval_hold = |idx: usize| -> CameraCinematicSample {
        let kf = &cfg.keyframes[idx];
        let mut pitch = kf.pitch_deg;
        if cfg.pitch_sweep_enabled {
            let sweep_u = CameraEasing::Smooth.eval(cycle_progress);
            pitch = cfg.pitch_sweep_start_deg
                + (cfg.pitch_sweep_end_deg - cfg.pitch_sweep_start_deg) * sweep_u;
        }
        let bearing =
            (kf.bearing_deg + cfg.auto_bearing_spin_deg_per_sec * elapsed).rem_euclid(360.0);
        let next_idx = if idx + 1 < n {
            idx + 1
        } else if closed_loop {
            0
        } else {
            idx.saturating_sub(1)
        };
        let path_heading_deg = if next_idx != idx {
            let other = &cfg.keyframes[next_idx];
            let (dl, da) = if idx + 1 < n || closed_loop {
                (other.lng - kf.lng, other.lat - kf.lat)
            } else {
                (kf.lng - other.lng, kf.lat - other.lat)
            };
            let (tdl, tda) = if reverse_travel { (-dl, -da) } else { (dl, da) };
            heading_from_dlng_dlat(tdl, tda, kf.lat)
        } else {
            None
        };
        CameraCinematicSample {
            lng: kf.lng,
            lat: kf.lat,
            target_altitude_m: kf.target_altitude_m,
            distance_m: kf.distance_m,
            pitch_deg: pitch.clamp(5.0, 82.0),
            bearing_deg: bearing,
            path_heading_deg,
            keyframe_index: idx,
            cycle_progress,
            is_holding: true,
        }
    };

    // Hold at keyframe 0
    if cfg.keyframes[0].hold_sec > 0.0 {
        let next = cursor + cfg.keyframes[0].hold_sec;
        if local_t <= next {
            return Some(eval_hold(0));
        }
        cursor = next;
    }

    for i in 1..n {
        let seg_dur = cfg.keyframes[i].duration_sec.max(0.05);
        let seg_end = cursor + seg_dur;
        if local_t <= seg_end {
            let u = ((local_t - cursor) / seg_dur).clamp(0.0, 1.0);
            return Some(eval_segment(i - 1, i, u));
        }
        cursor = seg_end;

        if cfg.keyframes[i].hold_sec > 0.0 {
            let hold_end = cursor + cfg.keyframes[i].hold_sec;
            if local_t <= hold_end {
                return Some(eval_hold(i));
            }
            cursor = hold_end;
        }
    }

    if closed_loop {
        let seg_dur = cfg.keyframes[0].duration_sec.max(0.05);
        let u = ((local_t - cursor) / seg_dur).clamp(0.0, 1.0);
        return Some(eval_segment(n - 1, 0, u));
    }

    Some(eval_hold(n - 1))
}

/// Samples dense `[lng, lat, alt]` points along the cinematic path for 3D gizmo visualization.
pub fn sample_camera_cinematic_path_points(
    cfg: &CameraCinematicConfig,
    steps_per_segment: usize,
) -> Vec<[f64; 3]> {
    let n = cfg.keyframes.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        let k = &cfg.keyframes[0];
        return vec![[k.lng, k.lat, k.target_altitude_m]];
    }
    let steps = steps_per_segment.max(2);
    let closed_loop = cfg.loop_mode == CameraCinematicLoopMode::Loop;
    let seg_count = if closed_loop { n } else { n - 1 };
    let mut out = Vec::with_capacity(seg_count * steps + 1);
    for s in 0..seg_count {
        let i0 = s;
        let i1 = (s + 1) % n;
        let k1 = &cfg.keyframes[i0];
        let k2 = &cfg.keyframes[i1];
        let i_prev = if closed_loop {
            (i0 + n - 1) % n
        } else {
            i0.saturating_sub(1)
        };
        let i_next = if closed_loop {
            (i1 + 1) % n
        } else {
            (i1 + 1).min(n - 1)
        };
        let k0 = &cfg.keyframes[i_prev];
        let k3 = &cfg.keyframes[i_next];

        let step_end = if s + 1 == seg_count { steps } else { steps - 1 };
        for j in 0..=step_end {
            let u = j as f64 / steps as f64;
            let pt = match cfg.path_curve {
                CameraCinematicPathCurve::Linear => [
                    k1.lng + (k2.lng - k1.lng) * u,
                    k1.lat + (k2.lat - k1.lat) * u,
                    k1.target_altitude_m + (k2.target_altitude_m - k1.target_altitude_m) * u,
                ],
                CameraCinematicPathCurve::SmoothSpline => [
                    catmull_rom(k0.lng, k1.lng, k2.lng, k3.lng, u),
                    catmull_rom(k0.lat, k1.lat, k2.lat, k3.lat, u),
                    catmull_rom(
                        k0.target_altitude_m,
                        k1.target_altitude_m,
                        k2.target_altitude_m,
                        k3.target_altitude_m,
                        u,
                    ),
                ],
            };
            out.push(pt);
        }
    }
    out
}

pub fn parse_camera_cinematic_config(anim: &Anim) -> CameraCinematicConfig {
    let mut cfg: CameraCinematicConfig = anim
        .data
        .get("camera_cinematic")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.keyframes.is_empty() && !anim.geom.is_empty() {
        cfg.keyframes = anim
            .geom
            .iter()
            .map(|p| CameraCinematicKeyframe {
                lng: p[0],
                lat: p[1],
                target_altitude_m: p[2],
                ..Default::default()
            })
            .collect();
    }
    cfg.sanitized()
}

pub fn write_camera_cinematic_config(anim: &mut Anim, cfg: &CameraCinematicConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "camera_cinematic".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    anim.geom = clean
        .keyframes
        .iter()
        .map(|k| [k.lng, k.lat, k.target_altitude_m])
        .collect();
    anim.duration_sec = clean.total_finite_duration_sec().unwrap_or(0.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn dummy_anim(anim_type: &str) -> Anim {
        let now = Utc::now();
        Anim {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            marker_id: None,
            name: "Cam Test".into(),
            anim_type: anim_type.into(),
            sort_order: 0,
            speed: 1.0,
            duration_sec: 0.0,
            replay: false,
            autoplay: false,
            geom: vec![],
            data: serde_json::json!({}),
            created_by: None,
            allowed_user_ids: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn camera_static_roundtrips_and_computes_duration() {
        let mut anim = dummy_anim(ANIM_TYPE_CAMERA_STATIC);
        let cfg = CameraStaticConfig {
            lng: 106.827,
            lat: -6.175,
            target_altitude_m: 12.0,
            distance_m: 180.0,
            pitch_deg: 55.0,
            bearing_deg: 395.0,
            fly_duration_sec: 3.0,
            easing: CameraEasing::EaseOut,
            fly_arc_m: 60.0,
            orbit_enabled: true,
            orbit_speed_deg_per_sec: -15.0,
            hold_mode: CameraStaticHoldMode::HoldDuration,
            hold_duration_sec: 4.0,
            delay_sec: 1.0,
        };
        write_camera_static_config(&mut anim, &cfg);
        let parsed = parse_camera_static_config(&anim);
        assert!((parsed.bearing_deg - 35.0).abs() < 1e-6);
        assert_eq!(parsed.total_finite_duration_sec(), Some(8.0));
        assert_eq!(anim.geom, vec![[106.827, -6.175, 12.0]]);
    }

    #[test]
    fn camera_follow_presets_align_with_marker_heading_for_all_sides() {
        let mut cfg = CameraFollowConfig::default();
        // Marker facing North (rot_y = 180 deg)
        cfg.apply_preset(CameraFollowPreset::Rear);
        assert!((cfg.desired_bearing_deg(180.0) - 0.0).abs() < 1e-6);

        cfg.apply_preset(CameraFollowPreset::Front);
        assert!((cfg.desired_bearing_deg(180.0) - 180.0).abs() < 1e-6);

        // Right side of North-facing marker is East -> camera sits East and looks West (270 deg)
        cfg.apply_preset(CameraFollowPreset::Right);
        assert!((cfg.desired_bearing_deg(180.0) - 270.0).abs() < 1e-6);

        // Left side of North-facing marker is West -> camera sits West and looks East (90 deg)
        cfg.apply_preset(CameraFollowPreset::Left);
        assert!((cfg.desired_bearing_deg(180.0) - 90.0).abs() < 1e-6);

        // Marker facing East (rot_y = 90 deg) -> Rear camera looks East (90 deg)
        cfg.apply_preset(CameraFollowPreset::Rear);
        assert!((cfg.desired_bearing_deg(90.0) - 90.0).abs() < 1e-6);
    }

    #[test]
    fn shortest_angle_wraps_across_zero_seam() {
        assert!((shortest_angle_delta_deg(350.0, 10.0) - 20.0).abs() < 1e-6);
        assert!((shortest_angle_delta_deg(10.0, 350.0) + 20.0).abs() < 1e-6);
        assert!((lerp_angle_deg(350.0, 10.0, 0.5) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn camera_cinematic_spline_bearing_pitch_and_loop_modes() {
        let mut anim = dummy_anim(ANIM_TYPE_CAMERA_CINEMATIC);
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
        let parsed = parse_camera_cinematic_config(&anim);
        assert_eq!(parsed.keyframes.len(), 2);
        assert_eq!(anim.geom.len(), 2);
        assert_eq!(parsed.cycle_duration_sec(), 4.0);
        assert_eq!(parsed.total_finite_duration_sec(), Some(5.5));

        // Midpoint check (t = 2.0s out of 4.0s):
        // Pitch = 45 deg, distance = 210m, bearing = 0 + (90 + 360)*0.5 = 225 deg, heading = 0 deg (North)
        let mid = sample_camera_cinematic(&parsed, 2.0).unwrap();
        assert!((mid.pitch_deg - 45.0).abs() < 1e-4);
        assert!((mid.distance_m - 210.0).abs() < 1e-4);
        assert!((mid.bearing_deg - 225.0).abs() < 1e-4);
        assert!(shortest_angle_delta_deg(mid.path_heading_deg.unwrap(), 0.0).abs() < 1e-3);

        // Ping-Pong reverse check (t = 6.0s -> halfway back, heading should be 180 deg South)
        let mut pp = parsed.clone();
        pp.loop_mode = CameraCinematicLoopMode::PingPong;
        assert!(pp.is_continuous());
        assert_eq!(pp.total_finite_duration_sec(), None);
        let rev = sample_camera_cinematic(&pp, 6.0).unwrap();
        assert!(shortest_angle_delta_deg(rev.path_heading_deg.unwrap(), 180.0).abs() < 1e-3);

        // Loop closed spline check: cycle duration includes return segment (4 + 4 = 8s)
        let mut lp = parsed;
        lp.loop_mode = CameraCinematicLoopMode::Loop;
        assert_eq!(lp.cycle_duration_sec(), 8.0);
        let pts = sample_camera_cinematic_path_points(&lp, 8);
        assert!(pts.len() >= 16);
    }
}
