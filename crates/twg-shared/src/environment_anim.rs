use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::models::{Anim, Marker};

pub const ANIM_TYPE_WATER_SIM: &str = "water_sim";
pub const ANIM_TYPE_RAIN_SIM: &str = "rain_sim";
pub const ANIM_TYPE_VOLCANO_SIM: &str = "volcano_sim";
pub const ANIM_TYPE_EARTHQUAKE_SIM: &str = "earthquake_sim";
pub const ANIM_TYPE_WIND_SIM: &str = "wind_sim";
pub const ANIM_TYPE_TSUNAMI_SIM: &str = "tsunami_sim";
pub const ANIM_TYPE_LANDSLIDE_SIM: &str = "landslide_sim";

pub fn is_water_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_WATER_SIM
}

pub fn is_rain_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_RAIN_SIM
}

pub fn is_volcano_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_VOLCANO_SIM
}

pub fn is_earthquake_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_EARTHQUAKE_SIM
}

pub fn is_wind_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_WIND_SIM
}

pub fn is_tsunami_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_TSUNAMI_SIM
}

pub fn is_landslide_anim(anim: &Anim) -> bool {
    anim.anim_type == ANIM_TYPE_LANDSLIDE_SIM
}

pub fn is_environment_anim(anim: &Anim) -> bool {
    is_water_anim(anim)
        || is_rain_anim(anim)
        || is_volcano_anim(anim)
        || is_earthquake_anim(anim)
        || is_wind_anim(anim)
        || is_tsunami_anim(anim)
        || is_landslide_anim(anim)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterSimKind {
    #[default]
    Ocean,
    River,
    Flood,
}

impl WaterSimKind {
    pub const ALL: &'static [Self] = &[Self::Ocean, Self::River, Self::Flood];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ocean => "Laut (Ombak)",
            Self::River => "Sungai (Arus Mengalir)",
            Self::Flood => "Banjir (Genangan Naik)",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Ocean => "LAUT",
            Self::River => "SUNGAI",
            Self::Flood => "BANJIR",
        }
    }

    pub fn default_name(self, idx: usize) -> String {
        match self {
            Self::Ocean => format!("Laut {idx}"),
            Self::River => format!("Sungai {idx}"),
            Self::Flood => format!("Banjir {idx}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterEdgeStyle {
    /// Flush with flat OSM map: zero side walls, soft shoreline opacity feathering, surf foam, and normal-shaded ripples.
    #[default]
    NaturalShore,
    /// Elevated water slab with solid vertical side walls (ideal for Flood, Swimming Pool, Dam, Reservoir).
    RaisedPool,
}

impl WaterEdgeStyle {
    pub const ALL: &'static [Self] = &[Self::NaturalShore, Self::RaisedPool];

    pub fn default_for(kind: WaterSimKind) -> Self {
        match kind {
            WaterSimKind::Ocean | WaterSimKind::River => Self::NaturalShore,
            WaterSimKind::Flood => Self::RaisedPool,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::NaturalShore => "Pantai / Sungai Alami (Menyatu Peta)",
            Self::RaisedPool => "Tinggi / Kolam / Genangan (Dengan Dinding)",
        }
    }
}

/// Buoyancy / sinking behavior for a 3D object registered on a Water (Ocean/River/Flood) animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterObjectBehavior {
    /// Floats on top of waves & follows wave pitch/roll; composes cleanly with Route & Model Action.
    #[default]
    Float,
    /// Half-submerged in water (default 50% body depth) bobbing with waves; pairs great with 3D Actions & Routes.
    HalfSubmerged,
    /// Gradually tilts & sinks beneath the water surface with ripple/bubble FX, then auto-hides at 100%.
    Sink,
}

impl WaterObjectBehavior {
    pub const ALL: &'static [Self] = &[Self::Float, Self::HalfSubmerged, Self::Sink];

    pub fn label(self) -> &'static str {
        match self {
            Self::Float => "Mengapung",
            Self::HalfSubmerged => "Setengah Terapung",
            Self::Sink => "Tenggelam",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            Self::Float => "Mengapung",
            Self::HalfSubmerged => "Setengah",
            Self::Sink => "Tenggelam",
        }
    }
}

/// Optional resting tilt pose for floating 3D objects (e.g. upright boat/swimmer vs supine/prone victim).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterFloatPose {
    #[default]
    Upright,
    Supine,
    Prone,
    SideTilt,
}

impl WaterFloatPose {
    pub const ALL: &'static [Self] = &[Self::Upright, Self::Supine, Self::Prone, Self::SideTilt];

    pub fn label(self) -> &'static str {
        match self {
            Self::Upright => "Normal / Tegak (Kapal / Berenang)",
            Self::Supine => "Terlentang (Korban Mengapung)",
            Self::Prone => "Tengkurap (Korban Mengapung)",
            Self::SideTilt => "Miring Samping (Terombang-ambing)",
        }
    }

    /// Returns `(rot_x_deg, rot_z_deg)` base tilt offsets added before wave pitch/roll.
    pub fn base_tilt_deg(self) -> (f64, f64) {
        match self {
            Self::Upright => (0.0, 0.0),
            Self::Supine => (-86.0, 0.0),
            Self::Prone => (86.0, 0.0),
            Self::SideTilt => (0.0, 78.0),
        }
    }
}

/// When a `WaterObjectBehavior::Sink` object begins sinking during Play Skenario.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WaterSinkTrigger {
    /// Waits for user to click the per-object Play button on the Water animation card in Play Panel.
    #[default]
    Manual,
    /// Starts sinking automatically as soon as the object enters (or starts inside) the water polygon.
    OnEnterWater,
    /// Starts sinking automatically after `sink_delay_sec` once the Water animation plays.
    OnWaterPlay,
}

impl WaterSinkTrigger {
    pub const ALL: &'static [Self] = &[Self::Manual, Self::OnEnterWater, Self::OnWaterPlay];

    pub fn label(self) -> &'static str {
        match self {
            Self::Manual => "Manual (Tombol Play di Card)",
            Self::OnEnterWater => "Otomatis Saat Masuk Air",
            Self::OnWaterPlay => "Otomatis Saat Air Play (+ Jeda)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaterTrackedObject {
    pub marker_id: Uuid,
    #[serde(default)]
    pub behavior: WaterObjectBehavior,
    #[serde(default)]
    pub float_pose: WaterFloatPose,
    /// Optional gentle current drift when floating without an active Route animation.
    #[serde(default)]
    pub drift_enabled: bool,
    /// Multiplier on water `flow_speed_mps` when `drift_enabled` is true (`0.0..=2.0`).
    #[serde(default = "default_water_drift_factor")]
    pub drift_factor: f64,
    /// Fraction of estimated object height submerged below water surface in `HalfSubmerged` mode (`0.15..=0.85`).
    #[serde(default = "default_water_submerge_ratio")]
    pub submerge_ratio: f64,
    /// Optional custom animation clip slug played continuously while `HalfSubmerged` in water
    /// (e.g. uploaded `extra_animations` slug like `"berenang"` / `"swim"`, or `"embedded:<clip>"`).
    /// Empty string = default behavior (`Idle` when stationary, or Route move clip when moving).
    #[serde(default)]
    pub half_submerged_anim_slug: String,
    /// Playback speed multiplier for `half_submerged_anim_slug` (`0.25..=3.0`, default `1.0`).
    #[serde(default = "default_water_anim_speed")]
    pub half_submerged_anim_speed: f64,
    /// Duration in seconds to sink completely under water before auto-hiding (`1.0..=60.0`).
    #[serde(default = "default_water_sink_duration")]
    pub sink_duration_sec: f64,
    /// Progressive roll/pitch tilt angle (degrees) while sinking (`0.0..=85.0`).
    #[serde(default = "default_water_sink_tilt")]
    pub sink_tilt_deg: f64,
    /// How sinking is triggered during Play Skenario.
    #[serde(default)]
    pub sink_trigger: WaterSinkTrigger,
    /// Delay in seconds after Water animation starts when `sink_trigger == OnWaterPlay`.
    #[serde(default)]
    pub sink_delay_sec: f64,
}

fn default_water_drift_factor() -> f64 {
    0.35
}
fn default_water_submerge_ratio() -> f64 {
    0.50
}
fn default_water_anim_speed() -> f64 {
    1.0
}
fn default_water_sink_duration() -> f64 {
    6.0
}
fn default_water_sink_tilt() -> f64 {
    24.0
}

impl WaterTrackedObject {
    pub fn new(marker_id: Uuid, behavior: WaterObjectBehavior) -> Self {
        Self {
            marker_id,
            behavior,
            float_pose: WaterFloatPose::Upright,
            drift_enabled: false,
            drift_factor: default_water_drift_factor(),
            submerge_ratio: default_water_submerge_ratio(),
            half_submerged_anim_slug: String::new(),
            half_submerged_anim_speed: default_water_anim_speed(),
            sink_duration_sec: default_water_sink_duration(),
            sink_tilt_deg: default_water_sink_tilt(),
            sink_trigger: WaterSinkTrigger::Manual,
            sink_delay_sec: 0.0,
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.drift_factor = clamp_f(self.drift_factor, 0.0, 2.0, 0.35);
        self.submerge_ratio = clamp_f(self.submerge_ratio, 0.15, 0.85, 0.50);
        self.half_submerged_anim_slug = self.half_submerged_anim_slug.trim().to_string();
        self.half_submerged_anim_speed = clamp_f(self.half_submerged_anim_speed, 0.25, 3.0, 1.0);
        self.sink_duration_sec = clamp_f(self.sink_duration_sec, 1.0, 60.0, 6.0);
        self.sink_tilt_deg = clamp_f(self.sink_tilt_deg, 0.0, 85.0, 24.0);
        self.sink_delay_sec = clamp_f(self.sink_delay_sec, 0.0, 300.0, 0.0);
        self
    }
}

/// Ray-casting point-in-polygon check in `(lng, lat)` coordinates for water polygon rings.
pub fn point_in_water_polygon_lnglat(lng: f64, lat: f64, ring: &[[f64; 3]]) -> bool {
    let n = ring.len();
    if n < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = n - 1;
    for i in 0..n {
        let xi = ring[i][0];
        let yi = ring[i][1];
        let xj = ring[j][0];
        let yj = ring[j][1];
        let crosses = (yi > lat) != (yj > lat);
        if crosses {
            let denom = yj - yi;
            if denom.abs() > 1e-15 {
                let x_hit = (xj - xi) * (lat - yi) / denom + xi;
                if lng < x_hit {
                    inside = !inside;
                }
            }
        }
        j = i;
    }
    inside
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WaterAnimConfig {
    #[serde(default)]
    pub kind: WaterSimKind,
    /// Optional explicit shoreline rendering style (defaults to `NaturalShore` for Ocean/River and `RaisedPool` for Flood).
    #[serde(default)]
    pub edge_style: Option<WaterEdgeStyle>,
    /// Base ground altitude (meters) where the water polygon sits (`0.0` on flat OSM, or higher on Terrain 3D hills/craters).
    #[serde(default)]
    pub base_altitude_m: f64,
    /// Shoreline feathering transition width in meters for `NaturalShore` (`0.5..=80.0`).
    #[serde(default = "default_shore_feather")]
    pub shore_feather_m: f64,
    /// Starting water surface elevation (meters above `base_altitude_m`) at t=0.
    #[serde(default = "default_water_start_level")]
    pub start_level_m: f64,
    /// Target / peak water surface elevation (meters above ground) during playback.
    /// For Ocean/River this equals `start_level_m`; for Flood water rises from start -> target.
    #[serde(default = "default_water_target_level")]
    pub target_level_m: f64,
    /// Seconds to rise from `start_level_m` to `target_level_m` (used for Flood).
    #[serde(default = "default_rise_duration")]
    pub rise_duration_sec: f64,
    /// If true on Flood mode, water stays at peak briefly then recedes back to `start_level_m`.
    #[serde(default)]
    pub recede_after_peak: bool,
    /// Hold seconds at peak before receding when `recede_after_peak` is true.
    #[serde(default = "default_peak_hold")]
    pub peak_hold_sec: f64,
    /// Wave crest amplitude in meters (`0.0..=4.0`).
    #[serde(default = "default_wave_height")]
    pub wave_height_m: f64,
    /// Wave spatial density multiplier (`0.2..=4.0`).
    #[serde(default = "default_wave_freq")]
    pub wave_frequency: f64,
    /// Current / wave travel speed in m/s (`0.0..=15.0`).
    #[serde(default = "default_flow_speed")]
    pub flow_speed_mps: f64,
    /// Compass direction (0° = North, 90° = East, 180° = South, 270° = West) of current / swell.
    #[serde(default = "default_flow_dir")]
    pub flow_dir_deg: f64,
    /// Surface tint hex (`#0e6ba8` Ocean, `#1d84b5` River, `#6b5b3e` Flood).
    #[serde(default = "default_ocean_color")]
    pub color_hex: String,
    /// Surface alpha opacity (`0.25..=0.98`).
    #[serde(default = "default_water_opacity")]
    pub opacity: f64,
    /// Crest foam & specular highlight intensity (`0.0..=1.5`).
    #[serde(default = "default_foam")]
    pub foam_intensity: f64,
    /// Keep animating continuously until stopped.
    #[serde(default = "default_true")]
    pub continuous: bool,
    /// Finite duration when `continuous == false`.
    #[serde(default = "default_water_duration")]
    pub duration_sec: f64,
    /// Optional start delay in seconds.
    #[serde(default)]
    pub delay_sec: f64,
    /// Show animated water preview directly in Plot Editor even when not in Play mode.
    #[serde(default = "default_true")]
    pub always_preview_in_editor: bool,
    /// When true (default for Ocean/River), surface Routes whose 3D object is NOT in `water_objects`
    /// stop cleanly at the shoreline instead of entering the water polygon.
    #[serde(default)]
    pub block_unlisted_routes: Option<bool>,
    /// Curated 3D objects allowed inside this water body with Float / HalfSubmerged / Sink behaviors.
    #[serde(default)]
    pub water_objects: Vec<WaterTrackedObject>,
}

fn default_true() -> bool {
    true
}
fn default_water_start_level() -> f64 {
    0.25
}
fn default_water_target_level() -> f64 {
    0.25
}
fn default_rise_duration() -> f64 {
    15.0
}
fn default_peak_hold() -> f64 {
    8.0
}
fn default_wave_height() -> f64 {
    0.45
}
fn default_wave_freq() -> f64 {
    1.0
}
fn default_flow_speed() -> f64 {
    2.2
}
fn default_flow_dir() -> f64 {
    90.0
}
fn default_ocean_color() -> String {
    "#0c5d8a".to_string()
}
fn default_water_opacity() -> f64 {
    0.84
}
fn default_foam() -> f64 {
    0.7
}
fn default_water_duration() -> f64 {
    30.0
}
fn default_shore_feather() -> f64 {
    4.5
}

impl Default for WaterAnimConfig {
    fn default() -> Self {
        Self::default_for(WaterSimKind::Ocean)
    }
}

impl WaterAnimConfig {
    pub fn effective_edge_style(&self) -> WaterEdgeStyle {
        self.edge_style
            .unwrap_or_else(|| WaterEdgeStyle::default_for(self.kind))
    }

    pub fn effective_block_unlisted_routes(&self) -> bool {
        self.block_unlisted_routes
            .unwrap_or(matches!(self.kind, WaterSimKind::Ocean | WaterSimKind::River))
    }

    pub fn find_object(&self, marker_id: Uuid) -> Option<&WaterTrackedObject> {
        self.water_objects.iter().find(|o| o.marker_id == marker_id)
    }

    pub fn default_for(kind: WaterSimKind) -> Self {
        match kind {
            WaterSimKind::Ocean => Self {
                kind,
                edge_style: Some(WaterEdgeStyle::NaturalShore),
                base_altitude_m: 0.0,
                shore_feather_m: 6.0,
                start_level_m: 0.08,
                target_level_m: 0.08,
                rise_duration_sec: 10.0,
                recede_after_peak: false,
                peak_hold_sec: 8.0,
                wave_height_m: 0.55,
                wave_frequency: 1.0,
                flow_speed_mps: 2.5,
                flow_dir_deg: 65.0,
                color_hex: "#0c5d8a".to_string(),
                opacity: 0.86,
                foam_intensity: 0.85,
                continuous: true,
                duration_sec: 30.0,
                delay_sec: 0.0,
                always_preview_in_editor: true,
                block_unlisted_routes: Some(true),
                water_objects: Vec::new(),
            },
            WaterSimKind::River => Self {
                kind,
                edge_style: Some(WaterEdgeStyle::NaturalShore),
                base_altitude_m: 0.0,
                shore_feather_m: 3.0,
                start_level_m: 0.05,
                target_level_m: 0.05,
                rise_duration_sec: 10.0,
                recede_after_peak: false,
                peak_hold_sec: 8.0,
                wave_height_m: 0.22,
                wave_frequency: 1.6,
                flow_speed_mps: 4.5,
                flow_dir_deg: 90.0,
                color_hex: "#197278".to_string(),
                opacity: 0.82,
                foam_intensity: 0.65,
                continuous: true,
                duration_sec: 30.0,
                delay_sec: 0.0,
                always_preview_in_editor: true,
                block_unlisted_routes: Some(true),
                water_objects: Vec::new(),
            },
            WaterSimKind::Flood => Self {
                kind,
                edge_style: Some(WaterEdgeStyle::RaisedPool),
                base_altitude_m: 0.0,
                shore_feather_m: 3.5,
                start_level_m: 0.02,
                target_level_m: 2.2,
                rise_duration_sec: 15.0,
                recede_after_peak: false,
                peak_hold_sec: 8.0,
                wave_height_m: 0.12,
                wave_frequency: 1.3,
                flow_speed_mps: 1.4,
                flow_dir_deg: 45.0,
                color_hex: "#6e5c3f".to_string(),
                opacity: 0.80,
                foam_intensity: 0.35,
                continuous: true,
                duration_sec: 35.0,
                delay_sec: 0.0,
                always_preview_in_editor: true,
                block_unlisted_routes: Some(false),
                water_objects: Vec::new(),
            },
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.base_altitude_m = clamp_f(self.base_altitude_m, -50.0, 2000.0, 0.0);
        self.shore_feather_m = clamp_f(self.shore_feather_m, 0.5, 80.0, 4.5);
        self.start_level_m = clamp_f(self.start_level_m, -5.0, 50.0, 0.08);
        self.target_level_m = clamp_f(self.target_level_m, -5.0, 50.0, self.start_level_m);
        self.rise_duration_sec = clamp_f(self.rise_duration_sec, 0.5, 600.0, 15.0);
        self.peak_hold_sec = clamp_f(self.peak_hold_sec, 0.0, 600.0, 8.0);
        self.wave_height_m = clamp_f(self.wave_height_m, 0.0, 5.0, 0.35);
        self.wave_frequency = clamp_f(self.wave_frequency, 0.15, 5.0, 1.0);
        self.flow_speed_mps = clamp_f(self.flow_speed_mps, 0.0, 20.0, 2.0);
        self.flow_dir_deg = if self.flow_dir_deg.is_finite() {
            self.flow_dir_deg.rem_euclid(360.0)
        } else {
            90.0
        };
        self.opacity = clamp_f(self.opacity, 0.20, 0.98, 0.84);
        self.foam_intensity = clamp_f(self.foam_intensity, 0.0, 1.5, 0.6);
        self.duration_sec = clamp_f(self.duration_sec, 1.0, 3600.0, 30.0);
        self.delay_sec = clamp_f(self.delay_sec, 0.0, 3600.0, 0.0);
        if self.color_hex.trim().is_empty() {
            self.color_hex = default_ocean_color();
        }
        let mut seen = std::collections::HashSet::new();
        self.water_objects.retain(|o| seen.insert(o.marker_id));
        for obj in &mut self.water_objects {
            *obj = obj.clone().sanitized();
        }
        self
    }

    /// Computes instantaneous water elevation (meters) at elapsed playback time `elapsed_sec`
    /// (excluding `delay_sec`).
    pub fn water_level_at(&self, elapsed_sec: f64) -> f64 {
        let t = elapsed_sec.max(0.0);
        if self.kind != WaterSimKind::Flood {
            return self.start_level_m;
        }
        let rise_d = self.rise_duration_sec.max(0.1);
        if t < rise_d {
            let u = (t / rise_d).clamp(0.0, 1.0);
            let smooth = u * u * (3.0 - 2.0 * u);
            self.start_level_m + (self.target_level_m - self.start_level_m) * smooth
        } else if !self.recede_after_peak {
            self.target_level_m
        } else {
            let after_rise = t - rise_d;
            if after_rise < self.peak_hold_sec {
                self.target_level_m
            } else {
                let rec = ((after_rise - self.peak_hold_sec) / rise_d).clamp(0.0, 1.0);
                let smooth = rec * rec * (3.0 - 2.0 * rec);
                self.target_level_m + (self.start_level_m - self.target_level_m) * smooth
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RainPreset {
    Drizzle,
    #[default]
    Moderate,
    Heavy,
    Storm,
}

impl RainPreset {
    pub const ALL: &'static [Self] = &[Self::Drizzle, Self::Moderate, Self::Heavy, Self::Storm];

    pub fn label(self) -> &'static str {
        match self {
            Self::Drizzle => "Gerimis",
            Self::Moderate => "Hujan Sedang",
            Self::Heavy => "Hujan Lebat",
            Self::Storm => "Badai & Petir",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Drizzle => "GERIMIS",
            Self::Moderate => "HUJAN",
            Self::Heavy => "HUJAN LEBAT",
            Self::Storm => "BADAI",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RainCoverage {
    /// Rain follows the active camera across the entire map.
    #[default]
    Global,
    /// Rain falls strictly inside a circular local zone around `[lng, lat]` with `radius_m`.
    LocalArea,
}

impl RainCoverage {
    pub const ALL: &'static [Self] = &[Self::Global, Self::LocalArea];

    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Seluruh Area (Ikut Kamera)",
            Self::LocalArea => "Area Lokal di Peta",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RainAnimConfig {
    #[serde(default)]
    pub preset: RainPreset,
    #[serde(default)]
    pub coverage: RainCoverage,
    /// Center coordinate for `RainCoverage::LocalArea`.
    #[serde(default)]
    pub lng: f64,
    #[serde(default)]
    pub lat: f64,
    /// Local rain cloud radius in meters (`20..=3000`).
    #[serde(default = "default_rain_radius")]
    pub radius_m: f64,
    /// Density / heaviness multiplier (`0.15..=2.0`).
    #[serde(default = "default_rain_intensity")]
    pub intensity: f64,
    /// Downward raindrop velocity in m/s (`12..=55`).
    #[serde(default = "default_rain_fall_speed")]
    pub fall_speed_mps: f64,
    /// Streak length of each falling raindrop in meters (`0.5..=6.0`).
    #[serde(default = "default_rain_drop_len")]
    pub drop_length_m: f64,
    /// Wind compass direction (0° = North, 90° = East).
    #[serde(default = "default_rain_wind_dir")]
    pub wind_dir_deg: f64,
    /// Lateral wind speed tilting rain streaks (m/s, `0..=25`).
    #[serde(default = "default_rain_wind_speed")]
    pub wind_speed_mps: f64,
    /// Show water splash rings on the ground surface.
    #[serde(default = "default_true")]
    pub splash_enabled: bool,
    /// Enable periodic deterministic 3D lightning bolts & sky flashes.
    #[serde(default)]
    pub lightning_enabled: bool,
    /// Average seconds between lightning bolts (`2.0..=25.0`, lower = more frequent).
    #[serde(default = "default_lightning_interval")]
    pub lightning_interval_sec: f64,
    /// Overcast sky / sun dimming factor (`0.0..=1.0`).
    #[serde(default = "default_overcast")]
    pub overcast_strength: f64,
    /// Rain streak color hex.
    #[serde(default = "default_rain_color")]
    pub color_hex: String,
    /// Smooth ramp-up duration when rain starts (`0.0..=15.0`).
    #[serde(default = "default_rain_ramp")]
    pub ramp_up_sec: f64,
    /// Keep raining until stopped manually.
    #[serde(default = "default_true")]
    pub continuous: bool,
    /// Finite duration when `continuous == false`.
    #[serde(default = "default_rain_duration")]
    pub duration_sec: f64,
    /// Optional start delay in seconds.
    #[serde(default)]
    pub delay_sec: f64,
    /// Preview rain live in Plot Editor when selected or always.
    #[serde(default)]
    pub always_preview_in_editor: bool,
}

fn default_rain_radius() -> f64 {
    160.0
}
fn default_rain_intensity() -> f64 {
    1.0
}
fn default_rain_fall_speed() -> f64 {
    28.0
}
fn default_rain_drop_len() -> f64 {
    2.4
}
fn default_rain_wind_dir() -> f64 {
    60.0
}
fn default_rain_wind_speed() -> f64 {
    4.0
}
fn default_lightning_interval() -> f64 {
    7.0
}
fn default_overcast() -> f64 {
    0.35
}
fn default_rain_color() -> String {
    "#cfe8ff".to_string()
}
fn default_rain_ramp() -> f64 {
    1.5
}
fn default_rain_duration() -> f64 {
    45.0
}

impl Default for RainAnimConfig {
    fn default() -> Self {
        Self::default_for(RainPreset::Moderate)
    }
}

impl RainAnimConfig {
    pub fn default_for(preset: RainPreset) -> Self {
        let mut cfg = Self {
            preset,
            coverage: RainCoverage::Global,
            lng: 0.0,
            lat: 0.0,
            radius_m: default_rain_radius(),
            intensity: default_rain_intensity(),
            fall_speed_mps: default_rain_fall_speed(),
            drop_length_m: default_rain_drop_len(),
            wind_dir_deg: default_rain_wind_dir(),
            wind_speed_mps: default_rain_wind_speed(),
            splash_enabled: true,
            lightning_enabled: false,
            lightning_interval_sec: default_lightning_interval(),
            overcast_strength: default_overcast(),
            color_hex: default_rain_color(),
            ramp_up_sec: default_rain_ramp(),
            continuous: true,
            duration_sec: default_rain_duration(),
            delay_sec: 0.0,
            always_preview_in_editor: false,
        };
        cfg.apply_preset(preset);
        cfg
    }

    pub fn apply_preset(&mut self, preset: RainPreset) {
        self.preset = preset;
        match preset {
            RainPreset::Drizzle => {
                self.intensity = 0.45;
                self.fall_speed_mps = 19.0;
                self.drop_length_m = 1.4;
                self.wind_speed_mps = 1.8;
                self.splash_enabled = true;
                self.lightning_enabled = false;
                self.overcast_strength = 0.20;
            }
            RainPreset::Moderate => {
                self.intensity = 1.0;
                self.fall_speed_mps = 28.0;
                self.drop_length_m = 2.4;
                self.wind_speed_mps = 4.2;
                self.splash_enabled = true;
                self.lightning_enabled = false;
                self.overcast_strength = 0.40;
            }
            RainPreset::Heavy => {
                self.intensity = 1.55;
                self.fall_speed_mps = 38.0;
                self.drop_length_m = 3.6;
                self.wind_speed_mps = 9.0;
                self.splash_enabled = true;
                self.lightning_enabled = false;
                self.overcast_strength = 0.62;
            }
            RainPreset::Storm => {
                self.intensity = 1.95;
                self.fall_speed_mps = 46.0;
                self.drop_length_m = 4.5;
                self.wind_speed_mps = 15.0;
                self.splash_enabled = true;
                self.lightning_enabled = true;
                self.lightning_interval_sec = 5.5;
                self.overcast_strength = 0.78;
            }
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.lng = clamp_f(self.lng, -180.0, 180.0, 0.0);
        self.lat = clamp_f(self.lat, -85.0, 85.0, 0.0);
        self.radius_m = clamp_f(self.radius_m, 15.0, 4000.0, 160.0);
        self.intensity = clamp_f(self.intensity, 0.15, 2.0, 1.0);
        self.fall_speed_mps = clamp_f(self.fall_speed_mps, 10.0, 60.0, 28.0);
        self.drop_length_m = clamp_f(self.drop_length_m, 0.4, 7.0, 2.4);
        self.wind_dir_deg = if self.wind_dir_deg.is_finite() {
            self.wind_dir_deg.rem_euclid(360.0)
        } else {
            60.0
        };
        self.wind_speed_mps = clamp_f(self.wind_speed_mps, 0.0, 28.0, 4.0);
        self.lightning_interval_sec = clamp_f(self.lightning_interval_sec, 1.5, 30.0, 7.0);
        self.overcast_strength = clamp_f(self.overcast_strength, 0.0, 1.0, 0.35);
        self.ramp_up_sec = clamp_f(self.ramp_up_sec, 0.0, 20.0, 1.5);
        self.duration_sec = clamp_f(self.duration_sec, 1.0, 3600.0, 45.0);
        self.delay_sec = clamp_f(self.delay_sec, 0.0, 3600.0, 0.0);
        if self.color_hex.trim().is_empty() {
            self.color_hex = default_rain_color();
        }
        self
    }

    pub fn has_playable_setup(&self, anim: &Anim) -> bool {
        match self.coverage {
            RainCoverage::Global => true,
            RainCoverage::LocalArea => {
                !anim.geom.is_empty() || self.lng.abs() > 1e-6 || self.lat.abs() > 1e-6
            }
        }
    }
}

pub fn parse_water_anim_config(anim: &Anim) -> WaterAnimConfig {
    anim.data
        .get("water_sim")
        .and_then(|v| serde_json::from_value::<WaterAnimConfig>(v.clone()).ok())
        .unwrap_or_default()
        .sanitized()
}

pub fn write_water_anim_config(anim: &mut Anim, cfg: &WaterAnimConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "water_sim".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    anim.duration_sec = if clean.continuous {
        0.0
    } else {
        clean.delay_sec + clean.duration_sec
    };
}

pub fn parse_rain_anim_config(anim: &Anim) -> RainAnimConfig {
    let mut cfg: RainAnimConfig = anim
        .data
        .get("rain_sim")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.lng.abs() < 1e-9
        && cfg.lat.abs() < 1e-9
        && let Some(p) = anim.geom.first()
    {
        cfg.lng = p[0];
        cfg.lat = p[1];
    }
    cfg.sanitized()
}

pub fn write_rain_anim_config(anim: &mut Anim, cfg: &RainAnimConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "rain_sim".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    if clean.coverage == RainCoverage::LocalArea {
        anim.geom = vec![[clean.lng, clean.lat, 0.0]];
    }
    anim.duration_sec = if clean.continuous {
        0.0
    } else {
        clean.delay_sec + clean.duration_sec
    };
}

// ============================================================================
// Volcano Eruption Simulation (Gunung Meletus linked to Terrain 3D)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VolcanoPreset {
    /// Level II–III: light sulfatara steam & glowing crater vent.
    Waspada,
    /// Merapi / Agung style: towering ash plume, ballistic volcanic bombs, pyroclastic surge, volcanic lightning.
    #[default]
    Explosive,
    /// Effusive eruption: lava fountain & multiple glowing lava rivers descending terrain valleys.
    Effusive,
    /// Catastrophic full-scale eruption combining towering plume, fast pyroclastic surge, massive lava flows & heavy ash fall.
    Catastrophic,
}

impl VolcanoPreset {
    pub const ALL: &'static [Self] = &[
        Self::Waspada,
        Self::Explosive,
        Self::Effusive,
        Self::Catastrophic,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Waspada => "Waspada (Asap Kawah)",
            Self::Explosive => "Eksplosif / Awan Panas",
            Self::Effusive => "Efusif / Aliran Lava",
            Self::Catastrophic => "Katastrofik (Skala Besar)",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Waspada => "WASPADA",
            Self::Explosive => "ERUPSI",
            Self::Effusive => "LAVA",
            Self::Catastrophic => "KATASTROFIK",
        }
    }

    pub fn default_name(self, idx: usize) -> String {
        match self {
            Self::Waspada => format!("Aktivitas Kawah {idx}"),
            Self::Explosive => format!("Gunung Meletus {idx}"),
            Self::Effusive => format!("Aliran Lava {idx}"),
            Self::Catastrophic => format!("Erupsi Besar {idx}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VolcanoPhaseEval {
    pub phase_label: &'static str,
    /// Overall eruption power multiplier (`0.0..=1.0`).
    pub eruption_power: f32,
    /// Plume vertical growth factor (`0.0..=1.0`).
    pub plume_growth: f32,
    /// Lava descent progress along terrain slopes (`0.0..=1.0`).
    pub lava_progress: f32,
    /// Pyroclastic surge descent progress (`0.0..=1.0`).
    pub pyroclastic_progress: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VolcanoAnimConfig {
    #[serde(default)]
    pub preset: VolcanoPreset,
    /// Linked Terrain 3D marker ID.
    #[serde(default)]
    pub terrain_marker_id: Option<Uuid>,
    /// Automatically detect the highest summit vertex on the linked Terrain 3D as crater center.
    #[serde(default = "default_true")]
    pub auto_detect_peak: bool,
    /// Optional crater horizontal offset X (meters in terrain local space) from peak/center.
    #[serde(default)]
    pub crater_offset_x_m: f64,
    /// Optional crater horizontal offset Z (meters in terrain local space) from peak/center.
    #[serde(default)]
    pub crater_offset_z_m: f64,
    /// Fine vertical offset (meters) for the crater core.
    #[serde(default)]
    pub crater_elevation_offset_m: f64,
    /// Crater vent radius in meters (`2.0..=150.0`).
    #[serde(default = "default_crater_radius")]
    pub crater_radius_m: f64,

    // Timeline & Phases
    /// Optional start delay in seconds.
    #[serde(default)]
    pub delay_sec: f64,
    /// Phase 1: pre-eruption steam/glow buildup duration in seconds.
    #[serde(default = "default_volcano_pre")]
    pub pre_eruption_sec: f64,
    /// Phase 2: full peak eruption duration in seconds (used for finite mode & lava timing).
    #[serde(default = "default_volcano_peak")]
    pub peak_eruption_sec: f64,
    /// Phase 3: fade-out / subsidence duration when `continuous == false`.
    #[serde(default = "default_volcano_fade")]
    pub fade_out_sec: f64,
    /// Keep erupting continuously after reaching peak until stopped.
    #[serde(default = "default_true")]
    pub continuous: bool,
    /// Show live animated eruption preview in Plot Editor.
    #[serde(default = "default_true")]
    pub always_preview_in_editor: bool,

    // Visual & Physics
    /// Global eruption intensity multiplier (`0.15..=2.0`).
    #[serde(default = "default_volcano_intensity")]
    pub intensity: f64,
    /// Maximum ash column height above crater in meters (`15.0..=600.0`).
    #[serde(default = "default_plume_height")]
    pub plume_height_m: f64,
    /// Ash umbrella radius at top of column in meters (`6.0..=220.0`).
    #[serde(default = "default_plume_radius")]
    pub plume_radius_m: f64,
    /// Wind compass direction (0° = North, 90° = East, 180° = South, 270° = West).
    #[serde(default = "default_volcano_wind_dir")]
    pub wind_dir_deg: f64,
    /// Wind speed bending & drifting ash plume (m/s, `0.0..=35.0`).
    #[serde(default = "default_volcano_wind_speed")]
    pub wind_speed_mps: f64,

    /// Enable glowing molten lava rivers following terrain steepest-descent slopes.
    #[serde(default = "default_true")]
    pub lava_flow_enabled: bool,
    /// Number of distinct lava streams radiating down terrain valleys (`1..=6`).
    #[serde(default = "default_lava_streams")]
    pub lava_stream_count: u32,
    /// Lava flow advance speed along slope in m/s (`0.5..=25.0`).
    #[serde(default = "default_lava_speed")]
    pub lava_speed_mps: f64,
    /// Maximum lava flow descent distance in meters (`10.0..=800.0`).
    #[serde(default = "default_lava_reach")]
    pub lava_reach_m: f64,

    /// Enable pyroclastic density current (Awan Panas / Wedhus Gembel) hugging terrain slopes.
    #[serde(default = "default_true")]
    pub pyroclastic_enabled: bool,
    /// Maximum pyroclastic surge reach down slope in meters (`15.0..=900.0`).
    #[serde(default = "default_pyroclastic_reach")]
    pub pyroclastic_reach_m: f64,

    /// Enable incandescent ballistic volcanic bombs / lava fountain arcs landing on terrain.
    #[serde(default = "default_true")]
    pub lava_bombs_enabled: bool,
    /// Horizontal throw distance for volcanic bombs in meters (`10.0..=500.0`).
    #[serde(default = "default_bomb_range")]
    pub bomb_range_m: f64,

    /// Enable falling volcanic ash particles drifting downwind.
    #[serde(default = "default_true")]
    pub ash_fall_enabled: bool,
    /// Enable dirty-thunderstorm volcanic lightning inside the ash column.
    #[serde(default = "default_true")]
    pub volcanic_lightning_enabled: bool,
    /// Atmospheric sunlight dimming / reddish volcanic haze strength (`0.0..=1.0`).
    #[serde(default = "default_volcano_dim")]
    pub atmosphere_dim_strength: f64,

    // Tactical Hazard Rings (Zona Bahaya KRB draped on terrain)
    #[serde(default)]
    pub krb_zones_enabled: bool,
    /// KRB III (Red — High Hazard) radius in meters.
    #[serde(default = "default_krb3")]
    pub krb3_radius_m: f64,
    /// KRB II (Orange — Medium Hazard) radius in meters.
    #[serde(default = "default_krb2")]
    pub krb2_radius_m: f64,
    /// KRB I (Yellow — Caution / Lahar) radius in meters.
    #[serde(default = "default_krb1")]
    pub krb1_radius_m: f64,
    /// Opacity of terrain-draped KRB rings (`0.15..=0.95`).
    #[serde(default = "default_krb_opacity")]
    pub krb_opacity: f64,
}

fn default_crater_radius() -> f64 {
    10.0
}
fn default_volcano_pre() -> f64 {
    5.0
}
fn default_volcano_peak() -> f64 {
    28.0
}
fn default_volcano_fade() -> f64 {
    10.0
}
fn default_volcano_intensity() -> f64 {
    1.1
}
fn default_plume_height() -> f64 {
    130.0
}
fn default_plume_radius() -> f64 {
    34.0
}
fn default_volcano_wind_dir() -> f64 {
    65.0
}
fn default_volcano_wind_speed() -> f64 {
    7.5
}
fn default_lava_streams() -> u32 {
    3
}
fn default_lava_speed() -> f64 {
    4.5
}
fn default_lava_reach() -> f64 {
    90.0
}
fn default_pyroclastic_reach() -> f64 {
    105.0
}
fn default_bomb_range() -> f64 {
    65.0
}
fn default_volcano_dim() -> f64 {
    0.48
}
fn default_krb3() -> f64 {
    35.0
}
fn default_krb2() -> f64 {
    65.0
}
fn default_krb1() -> f64 {
    95.0
}
fn default_krb_opacity() -> f64 {
    0.58
}

impl Default for VolcanoAnimConfig {
    fn default() -> Self {
        Self::default_for(VolcanoPreset::Explosive)
    }
}

impl VolcanoAnimConfig {
    pub fn default_for(preset: VolcanoPreset) -> Self {
        let mut cfg = Self {
            preset,
            terrain_marker_id: None,
            auto_detect_peak: true,
            crater_offset_x_m: 0.0,
            crater_offset_z_m: 0.0,
            crater_elevation_offset_m: 0.0,
            crater_radius_m: default_crater_radius(),
            delay_sec: 0.0,
            pre_eruption_sec: default_volcano_pre(),
            peak_eruption_sec: default_volcano_peak(),
            fade_out_sec: default_volcano_fade(),
            continuous: true,
            always_preview_in_editor: true,
            intensity: default_volcano_intensity(),
            plume_height_m: default_plume_height(),
            plume_radius_m: default_plume_radius(),
            wind_dir_deg: default_volcano_wind_dir(),
            wind_speed_mps: default_volcano_wind_speed(),
            lava_flow_enabled: true,
            lava_stream_count: default_lava_streams(),
            lava_speed_mps: default_lava_speed(),
            lava_reach_m: default_lava_reach(),
            pyroclastic_enabled: true,
            pyroclastic_reach_m: default_pyroclastic_reach(),
            lava_bombs_enabled: true,
            bomb_range_m: default_bomb_range(),
            ash_fall_enabled: true,
            volcanic_lightning_enabled: true,
            atmosphere_dim_strength: default_volcano_dim(),
            krb_zones_enabled: false,
            krb3_radius_m: default_krb3(),
            krb2_radius_m: default_krb2(),
            krb1_radius_m: default_krb1(),
            krb_opacity: default_krb_opacity(),
        };
        cfg.apply_preset(preset);
        cfg
    }

    pub fn apply_preset(&mut self, preset: VolcanoPreset) {
        self.preset = preset;
        match preset {
            VolcanoPreset::Waspada => {
                self.intensity = 0.45;
                self.plume_height_m = 55.0;
                self.plume_radius_m = 16.0;
                self.wind_speed_mps = 4.5;
                self.lava_flow_enabled = false;
                self.lava_stream_count = 1;
                self.lava_speed_mps = 2.0;
                self.lava_reach_m = 35.0;
                self.pyroclastic_enabled = false;
                self.pyroclastic_reach_m = 45.0;
                self.lava_bombs_enabled = false;
                self.bomb_range_m = 25.0;
                self.ash_fall_enabled = false;
                self.volcanic_lightning_enabled = false;
                self.atmosphere_dim_strength = 0.12;
                self.pre_eruption_sec = 4.0;
                self.peak_eruption_sec = 25.0;
                self.fade_out_sec = 8.0;
            }
            VolcanoPreset::Explosive => {
                self.intensity = 1.15;
                self.plume_height_m = 140.0;
                self.plume_radius_m = 36.0;
                self.wind_speed_mps = 8.0;
                self.lava_flow_enabled = true;
                self.lava_stream_count = 3;
                self.lava_speed_mps = 4.5;
                self.lava_reach_m = 85.0;
                self.pyroclastic_enabled = true;
                self.pyroclastic_reach_m = 110.0;
                self.lava_bombs_enabled = true;
                self.bomb_range_m = 70.0;
                self.ash_fall_enabled = true;
                self.volcanic_lightning_enabled = true;
                self.atmosphere_dim_strength = 0.50;
                self.pre_eruption_sec = 5.0;
                self.peak_eruption_sec = 30.0;
                self.fade_out_sec = 10.0;
            }
            VolcanoPreset::Effusive => {
                self.intensity = 0.95;
                self.plume_height_m = 72.0;
                self.plume_radius_m = 20.0;
                self.wind_speed_mps = 5.5;
                self.lava_flow_enabled = true;
                self.lava_stream_count = 5;
                self.lava_speed_mps = 6.0;
                self.lava_reach_m = 135.0;
                self.pyroclastic_enabled = false;
                self.pyroclastic_reach_m = 60.0;
                self.lava_bombs_enabled = true;
                self.bomb_range_m = 45.0;
                self.ash_fall_enabled = false;
                self.volcanic_lightning_enabled = false;
                self.atmosphere_dim_strength = 0.25;
                self.pre_eruption_sec = 4.0;
                self.peak_eruption_sec = 35.0;
                self.fade_out_sec = 10.0;
            }
            VolcanoPreset::Catastrophic => {
                self.intensity = 1.75;
                self.plume_height_m = 230.0;
                self.plume_radius_m = 65.0;
                self.wind_speed_mps = 12.0;
                self.lava_flow_enabled = true;
                self.lava_stream_count = 6;
                self.lava_speed_mps = 8.5;
                self.lava_reach_m = 180.0;
                self.pyroclastic_enabled = true;
                self.pyroclastic_reach_m = 200.0;
                self.lava_bombs_enabled = true;
                self.bomb_range_m = 120.0;
                self.ash_fall_enabled = true;
                self.volcanic_lightning_enabled = true;
                self.atmosphere_dim_strength = 0.78;
                self.pre_eruption_sec = 6.0;
                self.peak_eruption_sec = 40.0;
                self.fade_out_sec = 14.0;
            }
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.crater_offset_x_m = clamp_f(self.crater_offset_x_m, -1000.0, 1000.0, 0.0);
        self.crater_offset_z_m = clamp_f(self.crater_offset_z_m, -1000.0, 1000.0, 0.0);
        self.crater_elevation_offset_m = clamp_f(self.crater_elevation_offset_m, -50.0, 100.0, 0.0);
        self.crater_radius_m = clamp_f(self.crater_radius_m, 2.0, 150.0, 10.0);
        self.delay_sec = clamp_f(self.delay_sec, 0.0, 3600.0, 0.0);
        self.pre_eruption_sec = clamp_f(self.pre_eruption_sec, 0.0, 300.0, 5.0);
        self.peak_eruption_sec = clamp_f(self.peak_eruption_sec, 2.0, 1800.0, 28.0);
        self.fade_out_sec = clamp_f(self.fade_out_sec, 0.0, 300.0, 10.0);
        self.intensity = clamp_f(self.intensity, 0.15, 2.0, 1.1);
        self.plume_height_m = clamp_f(self.plume_height_m, 15.0, 600.0, 130.0);
        self.plume_radius_m = clamp_f(self.plume_radius_m, 6.0, 220.0, 34.0);
        self.wind_dir_deg = if self.wind_dir_deg.is_finite() {
            self.wind_dir_deg.rem_euclid(360.0)
        } else {
            65.0
        };
        self.wind_speed_mps = clamp_f(self.wind_speed_mps, 0.0, 35.0, 7.5);
        self.lava_stream_count = self.lava_stream_count.clamp(1, 6);
        self.lava_speed_mps = clamp_f(self.lava_speed_mps, 0.5, 25.0, 4.5);
        self.lava_reach_m = clamp_f(self.lava_reach_m, 10.0, 800.0, 90.0);
        self.pyroclastic_reach_m = clamp_f(self.pyroclastic_reach_m, 15.0, 900.0, 105.0);
        self.bomb_range_m = clamp_f(self.bomb_range_m, 10.0, 500.0, 65.0);
        self.atmosphere_dim_strength = clamp_f(self.atmosphere_dim_strength, 0.0, 1.0, 0.48);
        self.krb3_radius_m = clamp_f(self.krb3_radius_m, 5.0, 2500.0, 35.0);
        self.krb2_radius_m = clamp_f(
            self.krb2_radius_m,
            self.krb3_radius_m + 5.0,
            4000.0,
            65.0,
        );
        self.krb1_radius_m = clamp_f(
            self.krb1_radius_m,
            self.krb2_radius_m + 5.0,
            6000.0,
            95.0,
        );
        self.krb_opacity = clamp_f(self.krb_opacity, 0.15, 0.95, 0.58);
        self
    }

    pub fn finite_active_duration_sec(&self) -> f64 {
        (self.pre_eruption_sec + self.peak_eruption_sec + self.fade_out_sec).max(2.0)
    }

    pub fn has_playable_setup(&self, markers: &[Marker]) -> bool {
        self.terrain_marker_id
            .is_some_and(|tid| markers.iter().any(|m| m.id == tid))
    }

    /// Evaluates eruption phase & progression at elapsed playback seconds `elapsed_sec`
    /// (after `delay_sec`).
    pub fn evaluate_at(&self, elapsed_sec: f64) -> VolcanoPhaseEval {
        let t = elapsed_sec.max(0.0);
        let pre = self.pre_eruption_sec.max(0.0);
        let peak = self.peak_eruption_sec.max(1.0);
        let fade = self.fade_out_sec.max(0.0);

        let smoothstep = |u: f64| -> f32 {
            let x = u.clamp(0.0, 1.0);
            (x * x * (3.0 - 2.0 * x)) as f32
        };

        let lava_travel_sec = (self.lava_reach_m / self.lava_speed_mps.max(0.5)).clamp(3.0, 120.0);
        let pyro_travel_sec = (self.pyroclastic_reach_m / (self.lava_speed_mps * 2.4).max(4.0))
            .clamp(2.5, 45.0);

        if pre > 0.05 && t < pre {
            let u = (t / pre).clamp(0.0, 1.0);
            let s = smoothstep(u);
            VolcanoPhaseEval {
                phase_label: "Siaga / Aktivitas Awal",
                eruption_power: 0.18 + 0.32 * s,
                plume_growth: 0.18 + 0.30 * s,
                lava_progress: 0.0,
                pyroclastic_progress: 0.0,
            }
        } else {
            let post_pre = (t - pre).max(0.0);
            let burst_ramp = smoothstep(post_pre / 2.2);
            let lava_p = if self.lava_flow_enabled {
                (post_pre / lava_travel_sec).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let pyro_p = if self.pyroclastic_enabled {
                (post_pre / pyro_travel_sec).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };

            if self.continuous || post_pre <= peak {
                let phase_label = if self.preset == VolcanoPreset::Waspada {
                    "Aktivitas Kawah Aktif"
                } else if post_pre < 4.5 {
                    "Letusan Utama (Erupsi)"
                } else if self.lava_flow_enabled || self.pyroclastic_enabled {
                    "Erupsi & Aliran Lereng"
                } else {
                    "Erupsi Puncak"
                };
                VolcanoPhaseEval {
                    phase_label,
                    eruption_power: 0.50 + 0.50 * burst_ramp,
                    plume_growth: 0.48 + 0.52 * burst_ramp,
                    lava_progress: lava_p,
                    pyroclastic_progress: pyro_p,
                }
            } else {
                let fade_t = post_pre - peak;
                let fade_u = if fade > 0.05 {
                    1.0 - smoothstep(fade_t / fade)
                } else {
                    0.0
                };
                VolcanoPhaseEval {
                    phase_label: "Mereda / Pasca-Erupsi",
                    eruption_power: fade_u,
                    plume_growth: (0.35 + 0.65 * fade_u).min(1.0),
                    lava_progress: lava_p,
                    pyroclastic_progress: pyro_p * fade_u,
                }
            }
        }
    }
}

pub fn parse_volcano_anim_config(anim: &Anim) -> VolcanoAnimConfig {
    let mut cfg: VolcanoAnimConfig = anim
        .data
        .get("volcano_sim")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.terrain_marker_id.is_none() && anim.marker_id.is_some() {
        cfg.terrain_marker_id = anim.marker_id;
    }
    cfg.sanitized()
}

pub fn write_volcano_anim_config(anim: &mut Anim, cfg: &VolcanoAnimConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "volcano_sim".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    anim.marker_id = clean.terrain_marker_id;
    anim.duration_sec = if clean.continuous {
        0.0
    } else {
        clean.delay_sec + clean.finite_active_duration_sec()
    };
}

// ============================================================================
// Earthquake Simulation (Gempa Bumi — Seismic Waves & Camera Shake)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EarthquakePreset {
    /// M 3.8: light tremor, local radius.
    Light,
    /// M 5.4: moderate felt earthquake.
    Moderate,
    /// M 6.8: strong damaging earthquake with wide seismic waves.
    #[default]
    Strong,
    /// M 8.2: megathrust / catastrophic regional earthquake.
    Megathrust,
}

impl EarthquakePreset {
    pub const ALL: &'static [Self] = &[
        Self::Light,
        Self::Moderate,
        Self::Strong,
        Self::Megathrust,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Ringan (M 3.8)",
            Self::Moderate => "Sedang (M 5.4)",
            Self::Strong => "Kuat (M 6.8)",
            Self::Megathrust => "Megathrust (M 8.2)",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            Self::Light => "Ringan",
            Self::Moderate => "Sedang",
            Self::Strong => "Kuat",
            Self::Megathrust => "Megathrust",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Light => "GEMPA RINGAN",
            Self::Moderate => "GEMPA",
            Self::Strong => "GEMPA KUAT",
            Self::Megathrust => "MEGATHRUST",
        }
    }

    pub fn default_name(self, idx: usize) -> String {
        match self {
            Self::Light => format!("Gempa Ringan {idx}"),
            Self::Moderate => format!("Gempa Sedang {idx}"),
            Self::Strong => format!("Gempa Kuat {idx}"),
            Self::Megathrust => format!("Gempa Megathrust {idx}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EarthquakeRadiusUnit {
    #[default]
    Meters,
    Kilometers,
}

impl EarthquakeRadiusUnit {
    pub fn label(self) -> &'static str {
        match self {
            Self::Meters => "Meter (m)",
            Self::Kilometers => "Kilometer (km)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EarthquakeEval {
    pub phase_label: &'static str,
    pub is_aftershock: bool,
    pub wave_active: bool,
    /// Normalized shake envelope (`0.0..=1.0`, before magnitude/camera scaling).
    pub shake_envelope: f32,
    /// Effective magnitude (main quake magnitude, or reduced for aftershock).
    pub effective_magnitude: f64,
    /// Elapsed seconds inside the active shaking pulse phase.
    pub wave_time_sec: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EarthquakeAnimConfig {
    #[serde(default)]
    pub preset: EarthquakePreset,
    /// Epicenter longitude.
    #[serde(default)]
    pub lng: f64,
    /// Epicenter latitude.
    #[serde(default)]
    pub lat: f64,
    /// Moment magnitude (`1.0..=10.0 Mw`) controlling shake intensity & visual energy.
    #[serde(default = "default_quake_mag")]
    pub magnitude: f64,
    /// Hypocenter depth in kilometers (informational & subtle wave cadence).
    #[serde(default = "default_quake_depth")]
    pub depth_km: f64,
    /// Maximum seismic impact radius in meters (**unbounded upper limit** — user may enter meters or kilometers freely!).
    #[serde(default = "default_quake_radius")]
    pub impact_radius_m: f64,
    /// Preferred UI input unit for `impact_radius_m`.
    #[serde(default)]
    pub radius_unit: EarthquakeRadiusUnit,

    // Timeline
    /// Optional start delay in seconds.
    #[serde(default)]
    pub delay_sec: f64,
    /// Main earthquake duration in seconds (`1.0..=3600.0`).
    #[serde(default = "default_quake_duration")]
    pub duration_sec: f64,
    /// Keep pulsing & shaking continuously until stopped manually.
    #[serde(default)]
    pub continuous: bool,
    /// Optional aftershock tremor after main quake finishes (when `!continuous`).
    #[serde(default)]
    pub aftershock_enabled: bool,
    /// Quiet pause seconds between main quake end and aftershock onset.
    #[serde(default = "default_aftershock_delay")]
    pub aftershock_delay_sec: f64,
    /// Aftershock duration in seconds.
    #[serde(default = "default_aftershock_dur")]
    pub aftershock_duration_sec: f64,
    /// Show expanding seismic wave preview in Plot Editor (without shaking camera while editing).
    #[serde(default = "default_true")]
    pub always_preview_in_editor: bool,

    // Seismic Wave Visuals
    /// Seconds for a single seismic pulse ring to expand from epicenter to `impact_radius_m`.
    #[serde(default = "default_wave_travel")]
    pub wave_travel_sec: f64,
    /// Number of simultaneous expanding rings (`1..=6`).
    #[serde(default = "default_ring_count")]
    pub ring_count: u32,
    /// Radial thickness of each ring as a fraction of `impact_radius_m` (`0.01..=0.25`).
    #[serde(default = "default_ring_thickness")]
    pub ring_thickness_ratio: f64,
    /// Show dual P-Wave (fast thin amber precursor) + S-Wave (stronger main pulse).
    #[serde(default = "default_true")]
    pub dual_wave_enabled: bool,
    /// Primary S-Wave ring color hex.
    #[serde(default = "default_quake_color")]
    pub color_hex: String,

    // Camera Shake
    /// Shake the camera/viewport during Play / Preview based on `magnitude`.
    #[serde(default = "default_true")]
    pub camera_shake_enabled: bool,
    /// Fine multiplier for camera shake strength (`0.0..=2.5`).
    #[serde(default = "default_shake_mult")]
    pub camera_shake_multiplier: f64,
    /// If true, camera shake fades smoothly when camera target lies outside `impact_radius_m`.
    #[serde(default)]
    pub attenuate_shake_by_distance: bool,

    // Extra Visuals & Tactical MMI
    /// Show pulsing 3D epicenter crosshair & beacon.
    #[serde(default = "default_true")]
    pub epicenter_beacon_enabled: bool,
    /// Show radial ground cracks & seismic dust puffs near epicenter.
    #[serde(default = "default_true")]
    pub ground_cracks_enabled: bool,
    /// Show translucent MMI / ShakeMap zones (Red / Orange / Yellow) inside `impact_radius_m`.
    #[serde(default = "default_true")]
    pub mmi_zones_enabled: bool,
    /// Opacity of MMI ShakeMap zones (`0.10..=0.90`).
    #[serde(default = "default_mmi_opacity")]
    pub mmi_opacity: f64,
    /// Show compact seismic alert HUD badge while playing.
    #[serde(default = "default_true")]
    pub hud_alert_enabled: bool,
}

fn default_quake_mag() -> f64 {
    6.8
}
fn default_quake_depth() -> f64 {
    10.0
}
fn default_quake_radius() -> f64 {
    600.0
}
fn default_quake_duration() -> f64 {
    18.0
}
fn default_aftershock_delay() -> f64 {
    5.0
}
fn default_aftershock_dur() -> f64 {
    8.0
}
fn default_wave_travel() -> f64 {
    4.5
}
fn default_ring_count() -> u32 {
    3
}
fn default_ring_thickness() -> f64 {
    0.045
}
fn default_quake_color() -> String {
    "#ef4444".to_string()
}
fn default_shake_mult() -> f64 {
    1.0
}
fn default_mmi_opacity() -> f64 {
    0.34
}

impl Default for EarthquakeAnimConfig {
    fn default() -> Self {
        Self::default_for(EarthquakePreset::Strong)
    }
}

impl EarthquakeAnimConfig {
    pub fn default_for(preset: EarthquakePreset) -> Self {
        let mut cfg = Self {
            preset,
            lng: 0.0,
            lat: 0.0,
            magnitude: default_quake_mag(),
            depth_km: default_quake_depth(),
            impact_radius_m: default_quake_radius(),
            radius_unit: EarthquakeRadiusUnit::Meters,
            delay_sec: 0.0,
            duration_sec: default_quake_duration(),
            continuous: false,
            aftershock_enabled: false,
            aftershock_delay_sec: default_aftershock_delay(),
            aftershock_duration_sec: default_aftershock_dur(),
            always_preview_in_editor: true,
            wave_travel_sec: default_wave_travel(),
            ring_count: default_ring_count(),
            ring_thickness_ratio: default_ring_thickness(),
            dual_wave_enabled: true,
            color_hex: default_quake_color(),
            camera_shake_enabled: true,
            camera_shake_multiplier: default_shake_mult(),
            attenuate_shake_by_distance: false,
            epicenter_beacon_enabled: true,
            ground_cracks_enabled: true,
            mmi_zones_enabled: true,
            mmi_opacity: default_mmi_opacity(),
            hud_alert_enabled: true,
        };
        cfg.apply_preset(preset);
        cfg
    }

    pub fn apply_preset(&mut self, preset: EarthquakePreset) {
        self.preset = preset;
        match preset {
            EarthquakePreset::Light => {
                self.magnitude = 3.8;
                self.depth_km = 18.0;
                self.impact_radius_m = 250.0;
                self.radius_unit = EarthquakeRadiusUnit::Meters;
                self.duration_sec = 10.0;
                self.wave_travel_sec = 3.5;
                self.ring_count = 2;
                self.ring_thickness_ratio = 0.04;
                self.color_hex = "#f59e0b".to_string();
                self.ground_cracks_enabled = false;
                self.aftershock_enabled = false;
            }
            EarthquakePreset::Moderate => {
                self.magnitude = 5.4;
                self.depth_km = 14.0;
                self.impact_radius_m = 500.0;
                self.radius_unit = EarthquakeRadiusUnit::Meters;
                self.duration_sec = 15.0;
                self.wave_travel_sec = 4.0;
                self.ring_count = 3;
                self.ring_thickness_ratio = 0.045;
                self.color_hex = "#f97316".to_string();
                self.ground_cracks_enabled = true;
                self.aftershock_enabled = false;
            }
            EarthquakePreset::Strong => {
                self.magnitude = 6.8;
                self.depth_km = 10.0;
                self.impact_radius_m = 1500.0;
                self.radius_unit = EarthquakeRadiusUnit::Kilometers;
                self.duration_sec = 22.0;
                self.wave_travel_sec = 4.8;
                self.ring_count = 3;
                self.ring_thickness_ratio = 0.05;
                self.color_hex = "#ef4444".to_string();
                self.ground_cracks_enabled = true;
                self.aftershock_enabled = true;
                self.aftershock_delay_sec = 5.0;
                self.aftershock_duration_sec = 8.0;
            }
            EarthquakePreset::Megathrust => {
                self.magnitude = 8.2;
                self.depth_km = 24.0;
                self.impact_radius_m = 5000.0;
                self.radius_unit = EarthquakeRadiusUnit::Kilometers;
                self.duration_sec = 35.0;
                self.wave_travel_sec = 5.5;
                self.ring_count = 4;
                self.ring_thickness_ratio = 0.055;
                self.color_hex = "#dc2626".to_string();
                self.ground_cracks_enabled = true;
                self.aftershock_enabled = true;
                self.aftershock_delay_sec = 6.0;
                self.aftershock_duration_sec = 12.0;
            }
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.lng = clamp_f(self.lng, -180.0, 180.0, 0.0);
        self.lat = clamp_f(self.lat, -85.0, 85.0, 0.0);
        self.magnitude = clamp_f(self.magnitude, 1.0, 10.0, 6.8);
        self.depth_km = clamp_f(self.depth_km, 0.5, 700.0, 10.0);
        // Intentionally NO upper cap on impact_radius_m so user can set meters or arbitrary kilometers!
        self.impact_radius_m = if self.impact_radius_m.is_finite() && self.impact_radius_m >= 5.0 {
            self.impact_radius_m
        } else {
            default_quake_radius()
        };
        self.delay_sec = clamp_f(self.delay_sec, 0.0, 3600.0, 0.0);
        self.duration_sec = clamp_f(self.duration_sec, 1.0, 3600.0, 18.0);
        self.aftershock_delay_sec = clamp_f(self.aftershock_delay_sec, 1.0, 300.0, 5.0);
        self.aftershock_duration_sec = clamp_f(self.aftershock_duration_sec, 1.0, 300.0, 8.0);
        self.wave_travel_sec = clamp_f(self.wave_travel_sec, 0.8, 60.0, 4.5);
        self.ring_count = self.ring_count.clamp(1, 6);
        self.ring_thickness_ratio = clamp_f(self.ring_thickness_ratio, 0.01, 0.25, 0.045);
        self.camera_shake_multiplier = clamp_f(self.camera_shake_multiplier, 0.0, 2.5, 1.0);
        self.mmi_opacity = clamp_f(self.mmi_opacity, 0.10, 0.90, 0.34);
        if self.color_hex.trim().is_empty() {
            self.color_hex = default_quake_color();
        }
        self
    }

    pub fn finite_active_duration_sec(&self) -> f64 {
        let base = self.duration_sec.max(1.0);
        if self.aftershock_enabled {
            base + self.aftershock_delay_sec + self.aftershock_duration_sec
        } else {
            base
        }
    }

    pub fn has_playable_setup(&self, anim: &Anim) -> bool {
        !anim.geom.is_empty() || self.lng.abs() > 1e-6 || self.lat.abs() > 1e-6
    }

    pub fn formatted_radius(&self) -> String {
        if self.impact_radius_m >= 1000.0 {
            let km = self.impact_radius_m / 1000.0;
            if (km - km.round()).abs() < 0.05 {
                format!("{:.0} km", km)
            } else {
                format!("{:.2} km", km)
            }
        } else {
            format!("{:.0} m", self.impact_radius_m)
        }
    }

    /// Evaluates seismic wave & camera shake envelope at elapsed seconds `elapsed_sec` (after `delay_sec`).
    pub fn evaluate_at(&self, elapsed_sec: f64) -> EarthquakeEval {
        let t = elapsed_sec.max(0.0);
        let dur = self.duration_sec.max(1.0);
        let smooth = |u: f64| -> f32 {
            let x = u.clamp(0.0, 1.0);
            (x * x * (3.0 - 2.0 * x)) as f32
        };

        if self.continuous {
            let ramp = smooth(t / 1.2);
            return EarthquakeEval {
                phase_label: "Guncangan Aktif",
                is_aftershock: false,
                wave_active: true,
                shake_envelope: ramp,
                effective_magnitude: self.magnitude,
                wave_time_sec: t as f32,
            };
        }

        if t <= dur {
            let ramp_in = smooth(t / (dur * 0.12).clamp(0.4, 2.0));
            let fade_start = dur * 0.72;
            let ramp_out = if t > fade_start {
                1.0 - smooth((t - fade_start) / (dur - fade_start).max(0.25))
            } else {
                1.0
            };
            let env = (ramp_in * ramp_out).clamp(0.0, 1.0);
            let phase_label = if t < dur * 0.15 {
                "Gelombang Awal (P-Wave)"
            } else if t < fade_start {
                "Guncangan Utama (S-Wave)"
            } else {
                "Guncangan Mereda"
            };
            EarthquakeEval {
                phase_label,
                is_aftershock: false,
                wave_active: true,
                shake_envelope: env,
                effective_magnitude: self.magnitude,
                wave_time_sec: t as f32,
            }
        } else if self.aftershock_enabled {
            let after_start = dur + self.aftershock_delay_sec;
            let after_end = after_start + self.aftershock_duration_sec;
            if t < after_start {
                EarthquakeEval {
                    phase_label: "Jeda Pra-Susulan",
                    is_aftershock: false,
                    wave_active: false,
                    shake_envelope: 0.0,
                    effective_magnitude: self.magnitude,
                    wave_time_sec: 0.0,
                }
            } else if t <= after_end {
                let at = t - after_start;
                let adur = self.aftershock_duration_sec.max(1.0);
                let ramp_in = smooth(at / (adur * 0.15).clamp(0.3, 1.2));
                let ramp_out = 1.0 - smooth(((at - adur * 0.65) / (adur * 0.35).max(0.25)).max(0.0));
                EarthquakeEval {
                    phase_label: "Gempa Susulan",
                    is_aftershock: true,
                    wave_active: true,
                    shake_envelope: (ramp_in * ramp_out * 0.55).clamp(0.0, 1.0),
                    effective_magnitude: (self.magnitude - 1.3).max(2.0),
                    wave_time_sec: at as f32,
                }
            } else {
                EarthquakeEval {
                    phase_label: "Selesai",
                    is_aftershock: false,
                    wave_active: false,
                    shake_envelope: 0.0,
                    effective_magnitude: self.magnitude,
                    wave_time_sec: 0.0,
                }
            }
        } else {
            EarthquakeEval {
                phase_label: "Selesai",
                is_aftershock: false,
                wave_active: false,
                shake_envelope: 0.0,
                effective_magnitude: self.magnitude,
                wave_time_sec: 0.0,
            }
        }
    }
}

pub fn parse_earthquake_anim_config(anim: &Anim) -> EarthquakeAnimConfig {
    let mut cfg: EarthquakeAnimConfig = anim
        .data
        .get("earthquake_sim")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.lng.abs() < 1e-9
        && cfg.lat.abs() < 1e-9
        && let Some(p) = anim.geom.first()
    {
        cfg.lng = p[0];
        cfg.lat = p[1];
    }
    cfg.sanitized()
}

pub fn write_earthquake_anim_config(anim: &mut Anim, cfg: &EarthquakeAnimConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "earthquake_sim".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    anim.geom = vec![[clean.lng, clean.lat, 0.0]];
    anim.duration_sec = if clean.continuous {
        0.0
    } else {
        clean.delay_sec + clean.finite_active_duration_sec()
    };
}

// ============================================================================
// Wind & Tornado Simulation (Angin Kencang & Puting Beliung)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindSimMode {
    /// Linear high-velocity gusts, wind ribbons & flying debris (Global or LocalArea).
    StrongWind,
    /// Rotating 3D tornado / whirlwind funnel cloud (Stationary or Moving along Path).
    #[default]
    Tornado,
}

impl WindSimMode {
    pub const ALL: &'static [Self] = &[Self::StrongWind, Self::Tornado];

    pub fn label(self) -> &'static str {
        match self {
            Self::StrongWind => "Angin Kencang / Badai",
            Self::Tornado => "Puting Beliung / Tornado",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindPreset {
    Gale,
    Cyclone,
    #[default]
    Whirlwind,
    MajorTornado,
}

impl WindPreset {
    pub const ALL: &'static [Self] = &[
        Self::Gale,
        Self::Cyclone,
        Self::Whirlwind,
        Self::MajorTornado,
    ];

    pub fn mode(self) -> WindSimMode {
        match self {
            Self::Gale | Self::Cyclone => WindSimMode::StrongWind,
            Self::Whirlwind | Self::MajorTornado => WindSimMode::Tornado,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Gale => "Angin Kencang (75 km/jam)",
            Self::Cyclone => "Badai Siklon (125 km/jam)",
            Self::Whirlwind => "Puting Beliung (150 km/jam)",
            Self::MajorTornado => "Tornado Besar (240 km/jam)",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            Self::Gale => "Kencang",
            Self::Cyclone => "Siklon",
            Self::Whirlwind => "Puting Beliung",
            Self::MajorTornado => "Tornado",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Gale => "ANGIN KENCANG",
            Self::Cyclone => "SIKLON",
            Self::Whirlwind => "PUTING BELIUNG",
            Self::MajorTornado => "TORNADO",
        }
    }

    pub fn default_name(self, idx: usize) -> String {
        match self {
            Self::Gale => format!("Angin Kencang {idx}"),
            Self::Cyclone => format!("Badai Siklon {idx}"),
            Self::Whirlwind => format!("Puting Beliung {idx}"),
            Self::MajorTornado => format!("Tornado Besar {idx}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindCoverage {
    #[default]
    Global,
    LocalArea,
}

impl WindCoverage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Seluruh Area (Ikut Kamera)",
            Self::LocalArea => "Area Lokal di Peta",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TornadoMotion {
    /// Funnel rotates in place at `[lng, lat]`.
    #[default]
    Stationary,
    /// Funnel travels along a drawn polyline (`anim.geom` with >= 2 points).
    FollowPath,
}

impl TornadoMotion {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stationary => "Titik Tetap (Stasioner)",
            Self::FollowPath => "Bergerak Ikut Jalur",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindAnimConfig {
    #[serde(default)]
    pub preset: WindPreset,
    #[serde(default)]
    pub mode: WindSimMode,
    /// Coverage for `WindSimMode::StrongWind`.
    #[serde(default)]
    pub coverage: WindCoverage,
    /// Motion style for `WindSimMode::Tornado`.
    #[serde(default)]
    pub tornado_motion: TornadoMotion,
    /// Center coordinate for `LocalArea` or `Stationary` tornado.
    #[serde(default)]
    pub lng: f64,
    #[serde(default)]
    pub lat: f64,

    // Speed & Dimensions
    /// Wind speed in km/h (`20..=450`), driving ribbon velocity, swirl RPM & HUD readout.
    #[serde(default = "default_wind_kmh")]
    pub wind_speed_kmh: f64,
    /// Compass direction (0° = North, 90° = East) for `StrongWind`.
    #[serde(default = "default_wind_dir")]
    pub wind_dir_deg: f64,
    /// Local impact area radius in meters (`15..=5000`) for `LocalArea` wind or tornado danger swath.
    #[serde(default = "default_wind_area_r")]
    pub area_radius_m: f64,
    /// Tornado funnel touchdown radius at ground (meters, `3..=120`).
    #[serde(default = "default_funnel_base_r")]
    pub funnel_base_radius_m: f64,
    /// Tornado funnel upper radius merging into wall cloud (meters, `10..=320`).
    #[serde(default = "default_funnel_top_r")]
    pub funnel_top_radius_m: f64,
    /// Tornado funnel height from ground to wall cloud (meters, `25..=450`).
    #[serde(default = "default_funnel_height")]
    pub funnel_height_m: f64,
    /// Forward travel speed along path in m/s (`1..=60`) for `TornadoMotion::FollowPath`.
    #[serde(default = "default_tornado_move_spd")]
    pub move_speed_mps: f64,
    /// Loop back to path start when continuous / repeating.
    #[serde(default = "default_true")]
    pub loop_path: bool,

    // Visuals & Atmosphere
    /// Overall density & visual power multiplier (`0.2..=2.0`).
    #[serde(default = "default_wind_intensity")]
    pub intensity: f64,
    /// Gust / wobble turbulence strength (`0.0..=1.0`).
    #[serde(default = "default_wind_gust")]
    pub gust_turbulence: f64,
    /// Show flying debris & swirling dust particles.
    #[serde(default = "default_true")]
    pub debris_enabled: bool,
    /// Debris particle density multiplier (`0.1..=2.0`).
    #[serde(default = "default_wind_debris")]
    pub debris_density: f64,
    /// Show rotating dark storm wall cloud above tornado funnel.
    #[serde(default = "default_true")]
    pub wall_cloud_enabled: bool,
    /// Enable periodic storm lightning bolts.
    #[serde(default)]
    pub lightning_enabled: bool,
    /// Sky overcast / dimming factor (`0.0..=1.0`).
    #[serde(default = "default_wind_overcast")]
    pub overcast_strength: f64,
    /// Funnel / dust tint hex.
    #[serde(default = "default_wind_color")]
    pub color_hex: String,

    // Camera Shake & Tactical Corridor
    /// Subtle wind buffeting / rumble on camera during Play / Preview.
    #[serde(default = "default_true")]
    pub camera_shake_enabled: bool,
    /// Camera shake intensity multiplier (`0.0..=2.5`).
    #[serde(default = "default_wind_shake_mult")]
    pub camera_shake_multiplier: f64,
    /// Attenuate camera shake when camera is far from funnel / local wind zone.
    #[serde(default = "default_true")]
    pub attenuate_shake_by_distance: bool,
    /// Show translucent hazard zone / tornado swath corridor draped onto ground/terrain.
    #[serde(default = "default_true")]
    pub danger_zone_enabled: bool,
    /// Opacity of ground hazard zone / swath (`0.10..=0.90`).
    #[serde(default = "default_wind_danger_op")]
    pub danger_zone_opacity: f64,
    /// Show compact severe weather alert HUD banner during Play.
    #[serde(default = "default_true")]
    pub hud_alert_enabled: bool,

    // Timeline
    /// Start delay in seconds.
    #[serde(default)]
    pub delay_sec: f64,
    /// Smooth ramp-up seconds.
    #[serde(default = "default_wind_ramp")]
    pub ramp_up_sec: f64,
    /// Finite duration in seconds when `continuous == false`.
    #[serde(default = "default_wind_duration")]
    pub duration_sec: f64,
    /// Keep running continuously until stopped manually.
    #[serde(default = "default_true")]
    pub continuous: bool,
    /// Preview live in Plot Editor (without shaking camera while editing).
    #[serde(default = "default_true")]
    pub always_preview_in_editor: bool,
}

fn default_wind_kmh() -> f64 {
    150.0
}
fn default_wind_dir() -> f64 {
    75.0
}
fn default_wind_area_r() -> f64 {
    140.0
}
fn default_funnel_base_r() -> f64 {
    10.0
}
fn default_funnel_top_r() -> f64 {
    46.0
}
fn default_funnel_height() -> f64 {
    130.0
}
fn default_tornado_move_spd() -> f64 {
    9.0
}
fn default_wind_intensity() -> f64 {
    1.1
}
fn default_wind_gust() -> f64 {
    0.55
}
fn default_wind_debris() -> f64 {
    1.0
}
fn default_wind_overcast() -> f64 {
    0.45
}
fn default_wind_color() -> String {
    "#94a3b8".to_string()
}
fn default_wind_shake_mult() -> f64 {
    0.85
}
fn default_wind_danger_op() -> f64 {
    0.34
}
fn default_wind_ramp() -> f64 {
    2.5
}
fn default_wind_duration() -> f64 {
    35.0
}

impl Default for WindAnimConfig {
    fn default() -> Self {
        Self::default_for(WindPreset::Whirlwind)
    }
}

impl WindAnimConfig {
    pub fn default_for(preset: WindPreset) -> Self {
        let mut cfg = Self {
            preset,
            mode: preset.mode(),
            coverage: WindCoverage::Global,
            tornado_motion: TornadoMotion::Stationary,
            lng: 0.0,
            lat: 0.0,
            wind_speed_kmh: default_wind_kmh(),
            wind_dir_deg: default_wind_dir(),
            area_radius_m: default_wind_area_r(),
            funnel_base_radius_m: default_funnel_base_r(),
            funnel_top_radius_m: default_funnel_top_r(),
            funnel_height_m: default_funnel_height(),
            move_speed_mps: default_tornado_move_spd(),
            loop_path: true,
            intensity: default_wind_intensity(),
            gust_turbulence: default_wind_gust(),
            debris_enabled: true,
            debris_density: default_wind_debris(),
            wall_cloud_enabled: true,
            lightning_enabled: false,
            overcast_strength: default_wind_overcast(),
            color_hex: default_wind_color(),
            camera_shake_enabled: true,
            camera_shake_multiplier: default_wind_shake_mult(),
            attenuate_shake_by_distance: true,
            danger_zone_enabled: true,
            danger_zone_opacity: default_wind_danger_op(),
            hud_alert_enabled: true,
            delay_sec: 0.0,
            ramp_up_sec: default_wind_ramp(),
            duration_sec: default_wind_duration(),
            continuous: true,
            always_preview_in_editor: true,
        };
        cfg.apply_preset(preset);
        cfg
    }

    pub fn apply_preset(&mut self, preset: WindPreset) {
        self.preset = preset;
        self.mode = preset.mode();
        match preset {
            WindPreset::Gale => {
                self.wind_speed_kmh = 75.0;
                self.area_radius_m = 160.0;
                self.intensity = 0.85;
                self.gust_turbulence = 0.45;
                self.debris_enabled = true;
                self.debris_density = 0.75;
                self.wall_cloud_enabled = false;
                self.lightning_enabled = false;
                self.overcast_strength = 0.25;
                self.color_hex = "#cbd5e1".to_string();
                self.camera_shake_multiplier = 0.45;
                self.attenuate_shake_by_distance = false;
            }
            WindPreset::Cyclone => {
                self.wind_speed_kmh = 125.0;
                self.area_radius_m = 260.0;
                self.intensity = 1.55;
                self.gust_turbulence = 0.80;
                self.debris_enabled = true;
                self.debris_density = 1.45;
                self.wall_cloud_enabled = false;
                self.lightning_enabled = true;
                self.overcast_strength = 0.68;
                self.color_hex = "#94a3b8".to_string();
                self.camera_shake_multiplier = 0.95;
                self.attenuate_shake_by_distance = false;
            }
            WindPreset::Whirlwind => {
                self.wind_speed_kmh = 150.0;
                self.area_radius_m = 45.0;
                self.funnel_base_radius_m = 9.0;
                self.funnel_top_radius_m = 42.0;
                self.funnel_height_m = 120.0;
                self.move_speed_mps = 8.5;
                self.intensity = 1.1;
                self.gust_turbulence = 0.55;
                self.debris_enabled = true;
                self.debris_density = 1.05;
                self.wall_cloud_enabled = true;
                self.lightning_enabled = false;
                self.overcast_strength = 0.44;
                self.color_hex = "#9ca3af".to_string();
                self.camera_shake_multiplier = 0.85;
                self.attenuate_shake_by_distance = true;
            }
            WindPreset::MajorTornado => {
                self.wind_speed_kmh = 245.0;
                self.area_radius_m = 85.0;
                self.funnel_base_radius_m = 22.0;
                self.funnel_top_radius_m = 95.0;
                self.funnel_height_m = 210.0;
                self.move_speed_mps = 12.0;
                self.intensity = 1.75;
                self.gust_turbulence = 0.82;
                self.debris_enabled = true;
                self.debris_density = 1.75;
                self.wall_cloud_enabled = true;
                self.lightning_enabled = true;
                self.overcast_strength = 0.74;
                self.color_hex = "#64748b".to_string();
                self.camera_shake_multiplier = 1.45;
                self.attenuate_shake_by_distance = true;
            }
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.lng = clamp_f(self.lng, -180.0, 180.0, 0.0);
        self.lat = clamp_f(self.lat, -85.0, 85.0, 0.0);
        self.wind_speed_kmh = clamp_f(self.wind_speed_kmh, 20.0, 450.0, 150.0);
        self.wind_dir_deg = if self.wind_dir_deg.is_finite() {
            self.wind_dir_deg.rem_euclid(360.0)
        } else {
            75.0
        };
        self.area_radius_m = clamp_f(self.area_radius_m, 15.0, 5000.0, 140.0);
        self.funnel_base_radius_m = clamp_f(self.funnel_base_radius_m, 3.0, 120.0, 10.0);
        self.funnel_top_radius_m = clamp_f(
            self.funnel_top_radius_m,
            self.funnel_base_radius_m + 5.0,
            320.0,
            46.0,
        );
        self.funnel_height_m = clamp_f(self.funnel_height_m, 25.0, 450.0, 130.0);
        self.move_speed_mps = clamp_f(self.move_speed_mps, 1.0, 60.0, 9.0);
        self.intensity = clamp_f(self.intensity, 0.2, 2.0, 1.1);
        self.gust_turbulence = clamp_f(self.gust_turbulence, 0.0, 1.0, 0.55);
        self.debris_density = clamp_f(self.debris_density, 0.1, 2.0, 1.0);
        self.overcast_strength = clamp_f(self.overcast_strength, 0.0, 1.0, 0.45);
        self.camera_shake_multiplier = clamp_f(self.camera_shake_multiplier, 0.0, 2.5, 0.85);
        self.danger_zone_opacity = clamp_f(self.danger_zone_opacity, 0.10, 0.90, 0.34);
        self.delay_sec = clamp_f(self.delay_sec, 0.0, 3600.0, 0.0);
        self.ramp_up_sec = clamp_f(self.ramp_up_sec, 0.0, 20.0, 2.5);
        self.duration_sec = clamp_f(self.duration_sec, 1.0, 3600.0, 35.0);
        if self.color_hex.trim().is_empty() {
            self.color_hex = default_wind_color();
        }
        self
    }

    pub fn has_playable_setup(&self, anim: &Anim) -> bool {
        match self.mode {
            WindSimMode::StrongWind => match self.coverage {
                WindCoverage::Global => true,
                WindCoverage::LocalArea => {
                    !anim.geom.is_empty() || self.lng.abs() > 1e-6 || self.lat.abs() > 1e-6
                }
            },
            WindSimMode::Tornado => match self.tornado_motion {
                TornadoMotion::Stationary => {
                    !anim.geom.is_empty() || self.lng.abs() > 1e-6 || self.lat.abs() > 1e-6
                }
                TornadoMotion::FollowPath => anim.geom.len() >= 2,
            },
        }
    }
}

pub fn parse_wind_anim_config(anim: &Anim) -> WindAnimConfig {
    let mut cfg: WindAnimConfig = anim
        .data
        .get("wind_sim")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if cfg.lng.abs() < 1e-9
        && cfg.lat.abs() < 1e-9
        && let Some(p) = anim.geom.first()
    {
        cfg.lng = p[0];
        cfg.lat = p[1];
    }
    cfg.sanitized()
}

pub fn write_wind_anim_config(anim: &mut Anim, cfg: &WindAnimConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "wind_sim".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    if (clean.mode == WindSimMode::StrongWind && clean.coverage == WindCoverage::LocalArea)
        || (clean.mode == WindSimMode::Tornado && clean.tornado_motion == TornadoMotion::Stationary)
    {
        anim.geom = vec![[clean.lng, clean.lat, 0.0]];
    }
    anim.duration_sec = if clean.continuous {
        0.0
    } else {
        clean.delay_sec + clean.duration_sec
    };
}

// ============================================================================
// Tsunami Simulation (Gelombang Pasang — 2-Point Sweep, 4 Phases & Object Sweep)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiPreset {
    /// 3 m coastal alert wave.
    Advisory,
    /// 8 m moderate damaging tsunami.
    Moderate,
    /// 15 m major destructive tsunami.
    #[default]
    Major,
    /// 30 m catastrophic megatsunami.
    Megatsunami,
}

impl TsunamiPreset {
    pub const ALL: &'static [Self] = &[
        Self::Advisory,
        Self::Moderate,
        Self::Major,
        Self::Megatsunami,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Advisory => "Waspada (Tinggi 3 m)",
            Self::Moderate => "Sedang (Tinggi 8 m)",
            Self::Major => "Besar (Tinggi 15 m)",
            Self::Megatsunami => "Megatsunami (Tinggi 30 m)",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            Self::Advisory => "Waspada 3m",
            Self::Moderate => "Sedang 8m",
            Self::Major => "Besar 15m",
            Self::Megatsunami => "Mega 30m",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::Advisory => "TSUNAMI 3M",
            Self::Moderate => "TSUNAMI",
            Self::Major => "TSUNAMI BESAR",
            Self::Megatsunami => "MEGATSUNAMI",
        }
    }

    pub fn default_name(self, idx: usize) -> String {
        match self {
            Self::Advisory => format!("Tsunami Waspada {idx}"),
            Self::Moderate => format!("Tsunami Sedang {idx}"),
            Self::Major => format!("Tsunami Besar {idx}"),
            Self::Megatsunami => format!("Megatsunami {idx}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiWidthUnit {
    #[default]
    Meters,
    Kilometers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiEndBehavior {
    /// Floodwater remains inundating inland after wavefront reaches max run-up.
    #[default]
    HoldFlood,
    /// Floodwater holds briefly then drains back toward the sea (Backwash).
    BackwashRecede,
}

impl TsunamiEndBehavior {
    pub fn label(self) -> &'static str {
        match self {
            Self::HoldFlood => "Genangan Bertahan di Darat",
            Self::BackwashRecede => "Surut Kembali ke Laut (Backwash)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TsunamiSweepPose {
    /// Rebah telentang (`pitch ≈ -82°`) — cocok untuk orang hanyut mengapung.
    #[default]
    ReclineBack,
    /// Tengkurap / tersungkur (`pitch ≈ +84°`) — terseret maju ke depan.
    FaceDown,
    /// Miring ke samping (`roll ≈ 42°`) — cocok untuk kendaraan / bangunan ringan.
    TiltSideways,
    /// Terguling / berputar liar pada sumbu X/Y/Z.
    TumbleWild,
    /// Mengapung tegak dengan goyangan ombak halus (perahu / pelampung).
    FloatUpright,
    /// Sudut rotasi kustom X / Y / Z yang ditentukan pengguna.
    Custom,
}

impl TsunamiSweepPose {
    pub const ALL: &'static [Self] = &[
        Self::ReclineBack,
        Self::FaceDown,
        Self::TiltSideways,
        Self::TumbleWild,
        Self::FloatUpright,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::ReclineBack => "Rebah / Telentang",
            Self::FaceDown => "Tengkurap / Tersungkur",
            Self::TiltSideways => "Miring ke Samping",
            Self::TumbleWild => "Terguling / Berputar",
            Self::FloatUpright => "Mengapung Tegak",
            Self::Custom => "Kustom (X / Y / Z)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TsunamiSweptObject {
    pub marker_id: Uuid,
    #[serde(default)]
    pub pose: TsunamiSweepPose,
    #[serde(default)]
    pub custom_rot_x: f64,
    #[serde(default)]
    pub custom_rot_y: f64,
    #[serde(default)]
    pub custom_rot_z: f64,
}

impl TsunamiSweptObject {
    pub fn new(marker_id: Uuid, pose: TsunamiSweepPose) -> Self {
        Self {
            marker_id,
            pose,
            custom_rot_x: 0.0,
            custom_rot_y: 0.0,
            custom_rot_z: 0.0,
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_deg = |v: f64| if v.is_finite() { v.clamp(-180.0, 180.0) } else { 0.0 };
        self.custom_rot_x = clamp_deg(self.custom_rot_x);
        self.custom_rot_y = clamp_deg(self.custom_rot_y);
        self.custom_rot_z = clamp_deg(self.custom_rot_z);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TsunamiWaveInstance {
    /// Progress `0.0..=1.0` from Point #1 (sea) to Point #2 (inland run-up).
    pub front_u: f32,
    /// Relative height multiplier (`0.0..=1.0`, fades gracefully as it climbs inland).
    pub height_mult: f32,
    /// 1-based wave index.
    pub wave_index: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TsunamiEval {
    pub phase_label: &'static str,
    /// Drawback factor (`0.0..=1.0`) during pre-wave sea recession.
    pub drawback_factor: f32,
    /// Overall flooded inland reach `0.0..=1.0` (max reached so far, or receding during backwash).
    pub flood_reach_u: f32,
    /// Current trailing floodwater level multiplier (`0.0..=1.0`).
    pub flood_depth_mult: f32,
    /// Active curling wavefronts (up to 4).
    pub active_wave_count: usize,
    pub active_waves: [TsunamiWaveInstance; 4],
    /// Current wave number being announced (1..=wave_count).
    pub current_wave_num: u32,
    /// Net current direction sign (`+1.0` rushing inland, `-0.55` backwash seaward, `0.0` calm).
    pub current_flow_sign: f32,
    /// Impact camera shake strength (`0.0..=1.0`) peaking when wavefront surges ashore.
    pub impact_shake: f32,
    /// Elapsed seconds inside the tsunami surge phase (after drawback).
    pub surge_time_sec: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TsunamiAnimConfig {
    #[serde(default)]
    pub preset: TsunamiPreset,
    /// Peak curling wavefront wall height in meters (`1.0..=80.0`).
    #[serde(default = "default_tsunami_height")]
    pub wave_height_m: f64,
    /// Wavefront lateral width in meters (**unbounded upper cap** so user can span narrow bays or long coastlines!).
    #[serde(default = "default_tsunami_width")]
    pub wavefront_width_m: f64,
    #[serde(default)]
    pub width_unit: TsunamiWidthUnit,
    /// Trailing inundation flood depth behind the breaking wave in meters (`0.5..=40.0`).
    #[serde(default = "default_tsunami_flood_depth")]
    pub flood_depth_m: f64,
    /// Wavefront advance speed in km/h (`10.0..=250.0`).
    #[serde(default = "default_tsunami_speed")]
    pub wave_speed_kmh: f64,
    /// Number of successive tsunami waves (`1..=4`).
    #[serde(default = "default_tsunami_waves")]
    pub wave_count: u32,
    /// Seconds between successive wave crests (`4.0..=120.0`).
    #[serde(default = "default_tsunami_wave_interval")]
    pub wave_interval_sec: f64,

    // Phases & Timing
    /// Start delay in seconds (great for chaining after an Earthquake in a Group!).
    #[serde(default)]
    pub delay_sec: f64,
    /// Show realistic coastal water recession (Drawback) before Wave #1 hits.
    #[serde(default = "default_true")]
    pub drawback_enabled: bool,
    /// Drawback phase duration in seconds (`1.0..=60.0`).
    #[serde(default = "default_tsunami_drawback")]
    pub drawback_sec: f64,
    #[serde(default)]
    pub end_behavior: TsunamiEndBehavior,
    /// Seconds floodwater holds at peak inland reach before backwash (or before finishing).
    #[serde(default = "default_tsunami_hold")]
    pub hold_sec: f64,
    /// Seconds for backwash to drain back toward Point #1 when `end_behavior == BackwashRecede`.
    #[serde(default = "default_tsunami_recede")]
    pub recede_sec: f64,
    /// Loop / keep active continuously until Stop.
    #[serde(default)]
    pub continuous: bool,
    /// Preview live animated tsunami in Plot Editor (without shaking camera or sweeping objects while editing).
    #[serde(default = "default_true")]
    pub always_preview_in_editor: bool,

    // Visuals, Debris & Object Sweep
    /// Deep ocean wavefront color hex.
    #[serde(default = "default_tsunami_sea_color")]
    pub sea_color_hex: String,
    /// Turbid muddy inland inundation water color hex.
    #[serde(default = "default_tsunami_inland_color")]
    pub inland_color_hex: String,
    /// Water opacity (`0.35..=0.98`).
    #[serde(default = "default_tsunami_opacity")]
    pub opacity: f64,
    /// Breaking crest foam & spray intensity (`0.0..=1.8`).
    #[serde(default = "default_tsunami_foam")]
    pub foam_intensity: f64,
    /// Show floating procedural debris carried behind the breaking wave.
    #[serde(default = "default_true")]
    pub debris_enabled: bool,
    /// Explicitly chosen 3D objects to be swept by the tsunami current (with per-object impact rotation pose).
    #[serde(default)]
    pub swept_objects: Vec<TsunamiSweptObject>,
    /// Drag/current strength multiplier for swept 3D objects (`0.2..=2.0`).
    #[serde(default = "default_tsunami_sweep_strength")]
    pub sweep_strength: f64,

    // Tactical Zone, Camera Shake & HUD
    /// Show translucent inundation corridor zone on ground/terrain.
    #[serde(default = "default_true")]
    pub hazard_zone_enabled: bool,
    #[serde(default = "default_tsunami_hazard_op")]
    pub hazard_zone_opacity: f64,
    /// Subtle camera rumble when wave crashes ashore during Play/Preview.
    #[serde(default = "default_true")]
    pub camera_shake_enabled: bool,
    #[serde(default = "default_tsunami_shake")]
    pub camera_shake_multiplier: f64,
    /// Show compact Tsunami Early Warning HUD badge during Play.
    #[serde(default = "default_true")]
    pub hud_alert_enabled: bool,
}

fn default_tsunami_height() -> f64 {
    15.0
}
fn default_tsunami_width() -> f64 {
    320.0
}
fn default_tsunami_flood_depth() -> f64 {
    4.5
}
fn default_tsunami_speed() -> f64 {
    55.0
}
fn default_tsunami_waves() -> u32 {
    2
}
fn default_tsunami_wave_interval() -> f64 {
    10.0
}
fn default_tsunami_drawback() -> f64 {
    4.0
}
fn default_tsunami_hold() -> f64 {
    12.0
}
fn default_tsunami_recede() -> f64 {
    12.0
}
fn default_tsunami_sea_color() -> String {
    "#0b4f6c".to_string()
}
fn default_tsunami_inland_color() -> String {
    "#3d5a58".to_string()
}
fn default_tsunami_opacity() -> f64 {
    0.88
}
fn default_tsunami_foam() -> f64 {
    1.15
}
fn default_tsunami_sweep_strength() -> f64 {
    1.0
}
fn default_tsunami_hazard_op() -> f64 {
    0.30
}
fn default_tsunami_shake() -> f64 {
    0.85
}

impl Default for TsunamiAnimConfig {
    fn default() -> Self {
        Self::default_for(TsunamiPreset::Major)
    }
}

impl TsunamiAnimConfig {
    pub fn default_for(preset: TsunamiPreset) -> Self {
        let mut cfg = Self {
            preset,
            wave_height_m: default_tsunami_height(),
            wavefront_width_m: default_tsunami_width(),
            width_unit: TsunamiWidthUnit::Meters,
            flood_depth_m: default_tsunami_flood_depth(),
            wave_speed_kmh: default_tsunami_speed(),
            wave_count: default_tsunami_waves(),
            wave_interval_sec: default_tsunami_wave_interval(),
            delay_sec: 0.0,
            drawback_enabled: true,
            drawback_sec: default_tsunami_drawback(),
            end_behavior: TsunamiEndBehavior::HoldFlood,
            hold_sec: default_tsunami_hold(),
            recede_sec: default_tsunami_recede(),
            continuous: false,
            always_preview_in_editor: true,
            sea_color_hex: default_tsunami_sea_color(),
            inland_color_hex: default_tsunami_inland_color(),
            opacity: default_tsunami_opacity(),
            foam_intensity: default_tsunami_foam(),
            debris_enabled: true,
            swept_objects: Vec::new(),
            sweep_strength: default_tsunami_sweep_strength(),
            hazard_zone_enabled: true,
            hazard_zone_opacity: default_tsunami_hazard_op(),
            camera_shake_enabled: true,
            camera_shake_multiplier: default_tsunami_shake(),
            hud_alert_enabled: true,
        };
        cfg.apply_preset(preset);
        cfg
    }

    pub fn apply_preset(&mut self, preset: TsunamiPreset) {
        self.preset = preset;
        match preset {
            TsunamiPreset::Advisory => {
                self.wave_height_m = 3.5;
                self.wavefront_width_m = 200.0;
                self.width_unit = TsunamiWidthUnit::Meters;
                self.flood_depth_m = 1.4;
                self.wave_speed_kmh = 32.0;
                self.wave_count = 1;
                self.wave_interval_sec = 8.0;
                self.foam_intensity = 0.85;
                self.camera_shake_multiplier = 0.35;
            }
            TsunamiPreset::Moderate => {
                self.wave_height_m = 8.0;
                self.wavefront_width_m = 300.0;
                self.width_unit = TsunamiWidthUnit::Meters;
                self.flood_depth_m = 2.8;
                self.wave_speed_kmh = 46.0;
                self.wave_count = 2;
                self.wave_interval_sec = 9.0;
                self.foam_intensity = 1.05;
                self.camera_shake_multiplier = 0.65;
            }
            TsunamiPreset::Major => {
                self.wave_height_m = 15.0;
                self.wavefront_width_m = 450.0;
                self.width_unit = TsunamiWidthUnit::Meters;
                self.flood_depth_m = 5.0;
                self.wave_speed_kmh = 62.0;
                self.wave_count = 2;
                self.wave_interval_sec = 10.0;
                self.foam_intensity = 1.25;
                self.camera_shake_multiplier = 0.95;
            }
            TsunamiPreset::Megatsunami => {
                self.wave_height_m = 30.0;
                self.wavefront_width_m = 1200.0;
                self.width_unit = TsunamiWidthUnit::Kilometers;
                self.flood_depth_m = 10.0;
                self.wave_speed_kmh = 90.0;
                self.wave_count = 3;
                self.wave_interval_sec = 12.0;
                self.foam_intensity = 1.55;
                self.camera_shake_multiplier = 1.45;
            }
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.wave_height_m = clamp_f(self.wave_height_m, 1.0, 80.0, 15.0);
        // Unbounded upper limit for wavefront width so users can match any coastline length!
        self.wavefront_width_m =
            if self.wavefront_width_m.is_finite() && self.wavefront_width_m >= 15.0 {
                self.wavefront_width_m
            } else {
                default_tsunami_width()
            };
        self.flood_depth_m = clamp_f(self.flood_depth_m, 0.3, 45.0, 4.5);
        self.wave_speed_kmh = clamp_f(self.wave_speed_kmh, 8.0, 250.0, 55.0);
        self.wave_count = self.wave_count.clamp(1, 4);
        self.wave_interval_sec = clamp_f(self.wave_interval_sec, 3.0, 120.0, 10.0);
        self.delay_sec = clamp_f(self.delay_sec, 0.0, 3600.0, 0.0);
        self.drawback_sec = clamp_f(self.drawback_sec, 1.0, 60.0, 4.0);
        self.hold_sec = clamp_f(self.hold_sec, 0.0, 600.0, 12.0);
        self.recede_sec = clamp_f(self.recede_sec, 2.0, 300.0, 12.0);
        self.opacity = clamp_f(self.opacity, 0.35, 0.98, 0.88);
        self.foam_intensity = clamp_f(self.foam_intensity, 0.0, 1.8, 1.15);
        self.sweep_strength = clamp_f(self.sweep_strength, 0.2, 2.0, 1.0);
        // Deduplicate & sanitize user-selected swept objects
        let mut seen = std::collections::HashSet::new();
        self.swept_objects = self
            .swept_objects
            .into_iter()
            .filter(|o| seen.insert(o.marker_id))
            .map(TsunamiSweptObject::sanitized)
            .collect();
        self.hazard_zone_opacity = clamp_f(self.hazard_zone_opacity, 0.10, 0.90, 0.30);
        self.camera_shake_multiplier = clamp_f(self.camera_shake_multiplier, 0.0, 2.5, 0.85);
        if self.sea_color_hex.trim().is_empty() {
            self.sea_color_hex = default_tsunami_sea_color();
        }
        if self.inland_color_hex.trim().is_empty() {
            self.inland_color_hex = default_tsunami_inland_color();
        }
        self
    }

    pub fn has_playable_setup(&self, anim: &Anim) -> bool {
        anim.geom.len() >= 2
    }

    pub fn formatted_width(&self) -> String {
        if self.wavefront_width_m >= 1000.0 {
            let km = self.wavefront_width_m / 1000.0;
            if (km - km.round()).abs() < 0.05 {
                format!("{:.0} km", km)
            } else {
                format!("{:.2} km", km)
            }
        } else {
            format!("{:.0} m", self.wavefront_width_m)
        }
    }

    /// Computes exact sweep distance (meters) between Point #1 (sea) and Point #2 (inland).
    pub fn sweep_length_m(anim: &Anim) -> f64 {
        if anim.geom.len() < 2 {
            return 250.0;
        }
        let a = anim.geom[0];
        let b = anim.geom[1];
        crate::geo::haversine_distance_m(a[0], a[1], b[0], b[1]).max(15.0)
    }

    /// Seconds for a single tsunami wave to travel from Point #1 to Point #2.
    pub fn wave_travel_sec(&self, sweep_len_m: f64) -> f64 {
        let speed_mps = (self.wave_speed_kmh / 3.6).max(2.0);
        (sweep_len_m.max(15.0) / speed_mps).clamp(3.0, 600.0)
    }

    /// Total finite cycle duration (excluding `delay_sec`).
    pub fn finite_cycle_duration_sec(&self, sweep_len_m: f64) -> f64 {
        let draw = if self.drawback_enabled {
            self.drawback_sec
        } else {
            0.0
        };
        let travel = self.wave_travel_sec(sweep_len_m);
        let waves_span = travel + (self.wave_count.saturating_sub(1) as f64) * self.wave_interval_sec;
        let tail = match self.end_behavior {
            TsunamiEndBehavior::HoldFlood => self.hold_sec,
            TsunamiEndBehavior::BackwashRecede => self.hold_sec + self.recede_sec,
        };
        (draw + waves_span + tail).max(3.0)
    }

    /// Evaluates the 4-phase tsunami state at elapsed seconds `elapsed_sec` (after `delay_sec`).
    pub fn evaluate_at(&self, elapsed_sec: f64, sweep_len_m: f64) -> TsunamiEval {
        let cycle_dur = self.finite_cycle_duration_sec(sweep_len_m);
        let t = if self.continuous {
            elapsed_sec.max(0.0) % cycle_dur
        } else {
            elapsed_sec.max(0.0)
        };
        let draw = if self.drawback_enabled {
            self.drawback_sec
        } else {
            0.0
        };
        let travel = self.wave_travel_sec(sweep_len_m);
        let waves_total_span =
            travel + (self.wave_count.saturating_sub(1) as f64) * self.wave_interval_sec;

        let empty_wave = TsunamiWaveInstance {
            front_u: 0.0,
            height_mult: 0.0,
            wave_index: 1,
        };
        let mut active_waves = [empty_wave; 4];

        if draw > 0.05 && t < draw {
            let u = (t / draw).clamp(0.0, 1.0) as f32;
            let smooth = u * u * (3.0 - 2.0 * u);
            return TsunamiEval {
                phase_label: "Air Laut Surut (Drawback)",
                drawback_factor: smooth,
                flood_reach_u: 0.0,
                flood_depth_mult: 0.0,
                active_wave_count: 0,
                active_waves,
                current_wave_num: 1,
                current_flow_sign: -0.35 * smooth,
                impact_shake: 0.08 * smooth,
                surge_time_sec: 0.0,
            };
        }

        let surge_t = (t - draw).max(0.0);
        let mut active_count = 0usize;
        let mut max_reach_u = 0.0_f32;
        let mut current_wave_num = 1u32;
        let mut impact_shake = 0.0_f32;

        for wi in 0..self.wave_count.clamp(1, 4) {
            let w_start = (wi as f64) * self.wave_interval_sec;
            if surge_t >= w_start {
                current_wave_num = wi + 1;
                let w_el = surge_t - w_start;
                let u = (w_el / travel).clamp(0.0, 1.0) as f32;
                max_reach_u = max_reach_u.max(u);
                if w_el <= travel * 1.08 && active_count < 4 {
                    // Wave grows slightly as it shoals then dissipates cleanly at max run-up
                    let shoal_fade = if u < 0.08 {
                        (u / 0.08).clamp(0.25, 1.0)
                    } else if u > 0.85 {
                        ((1.0 - u) / 0.15).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let wave_scale = if wi == 0 { 1.0 } else { (0.86_f32).powi(wi as i32) };
                    active_waves[active_count] = TsunamiWaveInstance {
                        front_u: u,
                        height_mult: (shoal_fade * wave_scale).clamp(0.0, 1.0),
                        wave_index: wi + 1,
                    };
                    active_count += 1;
                    let wave_shake = (u * std::f32::consts::PI).sin().max(0.0) * wave_scale;
                    impact_shake = impact_shake.max(wave_shake);
                }
            }
        }

        if surge_t <= waves_total_span {
            let phase_label = if active_count > 0 {
                "Gelombang Menerjang Daratan"
            } else {
                "Genangan Pasca-Gelombang"
            };
            TsunamiEval {
                phase_label,
                drawback_factor: 0.0,
                flood_reach_u: max_reach_u,
                flood_depth_mult: (max_reach_u / 0.12).clamp(0.0, 1.0),
                active_wave_count: active_count,
                active_waves,
                current_wave_num,
                current_flow_sign: if active_count > 0 { 1.0 } else { 0.35 },
                impact_shake,
                surge_time_sec: surge_t as f32,
            }
        } else {
            let after_waves = surge_t - waves_total_span;
            match self.end_behavior {
                TsunamiEndBehavior::HoldFlood => TsunamiEval {
                    phase_label: "Genangan Tsunami di Daratan",
                    drawback_factor: 0.0,
                    flood_reach_u: 1.0,
                    flood_depth_mult: 1.0,
                    active_wave_count: 0,
                    active_waves,
                    current_wave_num: self.wave_count,
                    current_flow_sign: 0.15,
                    impact_shake: 0.0,
                    surge_time_sec: surge_t as f32,
                },
                TsunamiEndBehavior::BackwashRecede => {
                    if after_waves < self.hold_sec {
                        TsunamiEval {
                            phase_label: "Genangan Puncak",
                            drawback_factor: 0.0,
                            flood_reach_u: 1.0,
                            flood_depth_mult: 1.0,
                            active_wave_count: 0,
                            active_waves,
                            current_wave_num: self.wave_count,
                            current_flow_sign: 0.10,
                            impact_shake: 0.0,
                            surge_time_sec: surge_t as f32,
                        }
                    } else {
                        let rec_u =
                            ((after_waves - self.hold_sec) / self.recede_sec.max(0.5)).clamp(0.0, 1.0)
                                as f32;
                        let smooth = rec_u * rec_u * (3.0 - 2.0 * rec_u);
                        let rem = (1.0 - smooth).clamp(0.0, 1.0);
                        TsunamiEval {
                            phase_label: if rem > 0.02 {
                                "Arus Balik Surut (Backwash)"
                            } else {
                                "Air Surut Kembali"
                            },
                            drawback_factor: 0.0,
                            flood_reach_u: rem,
                            flood_depth_mult: rem,
                            active_wave_count: 0,
                            active_waves,
                            current_wave_num: self.wave_count,
                            current_flow_sign: if rem > 0.02 { -0.65 } else { 0.0 },
                            impact_shake: 0.0,
                            surge_time_sec: surge_t as f32,
                        }
                    }
                }
            }
        }
    }
}

pub fn parse_tsunami_anim_config(anim: &Anim) -> TsunamiAnimConfig {
    anim.data
        .get("tsunami_sim")
        .and_then(|v| serde_json::from_value::<TsunamiAnimConfig>(v.clone()).ok())
        .unwrap_or_default()
        .sanitized()
}

pub fn write_tsunami_anim_config(anim: &mut Anim, cfg: &TsunamiAnimConfig) {
    let clean = cfg.clone().sanitized();
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "tsunami_sim".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    let sweep_len = TsunamiAnimConfig::sweep_length_m(anim);
    anim.duration_sec = if clean.continuous {
        0.0
    } else {
        clean.delay_sec + clean.finite_cycle_duration_sec(sweep_len)
    };
}

// ============================================================================
// Landslide (Tanah Longsor di Atas Terrain 3D)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandslidePreset {
    #[default]
    SoilSlide,
    Rockfall,
    Mudflow,
    MajorLandslide,
}

impl LandslidePreset {
    pub const ALL: &'static [Self] = &[
        Self::SoilSlide,
        Self::Rockfall,
        Self::Mudflow,
        Self::MajorLandslide,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::SoilSlide => "Longsor Tanah (Lereng)",
            Self::Rockfall => "Longsor Batu (Tebing Terjal)",
            Self::Mudflow => "Banjir Lumpur / Debris",
            Self::MajorLandslide => "Longsor Besar / Masif",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            Self::SoilSlide => "Longsor Tanah",
            Self::Rockfall => "Longsor Batu",
            Self::Mudflow => "Banjir Lumpur",
            Self::MajorLandslide => "Longsor Besar",
        }
    }

    pub fn short_tag(self) -> &'static str {
        match self {
            Self::SoilSlide => "LONGSOR",
            Self::Rockfall => "LONGSOR BATU",
            Self::Mudflow => "LUMPUR",
            Self::MajorLandslide => "LONGSOR BESAR",
        }
    }

    pub fn default_name(self, idx: usize) -> String {
        match self {
            Self::SoilSlide => format!("Tanah Longsor {idx}"),
            Self::Rockfall => format!("Longsor Batu {idx}"),
            Self::Mudflow => format!("Banjir Lumpur {idx}"),
            Self::MajorLandslide => format!("Longsor Besar {idx}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandslideEndBehavior {
    /// Mound & fallen/buried objects remain settled at the slope toe until Stop (great for SAR follow-up).
    #[default]
    SettledMound,
    /// Loops the full landslide cycle repeatedly for continuous demo/briefing.
    LoopCycle,
}

impl LandslideEndBehavior {
    pub const ALL: &'static [Self] = &[Self::SettledMound, Self::LoopCycle];

    pub fn label(self) -> &'static str {
        match self {
            Self::SettledMound => "Timbunan Menetap (Cocok Lanjut SAR)",
            Self::LoopCycle => "Ulang Siklus Terus (Demo)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandslideObjectBehavior {
    /// Detached from slope height and tumbles/bounces down the Terrain 3D slope into the deposit zone.
    #[default]
    TumbleDown,
    /// Stays near its original location at the slope toe and gets buried by the advancing slide mound.
    BuriedInPlace,
}

impl LandslideObjectBehavior {
    pub const ALL: &'static [Self] = &[Self::TumbleDown, Self::BuriedInPlace];

    pub fn label(self) -> &'static str {
        match self {
            Self::TumbleDown => "Jatuh & Terguling dari Ketinggian",
            Self::BuriedInPlace => "Tertimbun di Tempat",
        }
    }

    pub fn compact_label(self) -> &'static str {
        match self {
            Self::TumbleDown => "Jatuh dari Atas",
            Self::BuriedInPlace => "Tertimbun",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandslideFallPose {
    /// Dynamic tumbling rotation while sliding down, settling at an organic crooked angle.
    #[default]
    FreeTumble,
    /// Rolls upside-down / heavily tilted sideways (great for vehicles or roofs).
    Overturned,
    /// Falls flat on back/side while carried by earth/mud (great for people/trees/poles).
    ReclineSlide,
    /// Slides down roughly upright with moderate tilt (great for houses carried intact on soil).
    UprightSlide,
    /// User-defined final X/Y/Z rotation angles (degrees).
    Custom,
}

impl LandslideFallPose {
    pub const ALL: &'static [Self] = &[
        Self::FreeTumble,
        Self::Overturned,
        Self::ReclineSlide,
        Self::UprightSlide,
        Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::FreeTumble => "Terguling Bebas (Dinamis)",
            Self::Overturned => "Terbalik / Miring Berat",
            Self::ReclineSlide => "Rebah Terbawa Tanah / Lumpur",
            Self::UprightSlide => "Tegak Meluncur (Bangunan)",
            Self::Custom => "Custom Rotasi X / Y / Z",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandslideBurialMode {
    /// Partially covered (~45%) so roof/body remains visible for SAR evacuation scenarios.
    #[default]
    HalfBuried,
    /// Completely buried under the mound and automatically hidden (`visible = false`).
    FullBuriedHide,
}

impl LandslideBurialMode {
    pub const ALL: &'static [Self] = &[Self::HalfBuried, Self::FullBuriedHide];

    pub fn label(self) -> &'static str {
        match self {
            Self::HalfBuried => "Setengah Tertimbun (Terlihat untuk SAR)",
            Self::FullBuriedHide => "Tertimbun Penuh (Otomatis Hilang)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LandslideAffectedObject {
    pub marker_id: Uuid,
    #[serde(default)]
    pub behavior: LandslideObjectBehavior,
    #[serde(default)]
    pub fall_pose: LandslideFallPose,
    #[serde(default)]
    pub custom_rot_x: f64,
    #[serde(default)]
    pub custom_rot_y: f64,
    #[serde(default)]
    pub custom_rot_z: f64,
    /// Fraction of remaining landslide corridor the falling object slides down (`0.25..=1.0`).
    #[serde(default = "default_ls_slide_ratio")]
    pub slide_distance_ratio: f64,
    /// Bounce height multiplier while tumbling down steep terrain (`0.0..=1.5`).
    #[serde(default = "default_ls_bounce")]
    pub bounce_intensity: f64,
    #[serde(default)]
    pub burial_mode: LandslideBurialMode,
}

fn default_ls_slide_ratio() -> f64 {
    0.88
}
fn default_ls_bounce() -> f64 {
    0.65
}

impl LandslideAffectedObject {
    pub fn new(marker_id: Uuid, behavior: LandslideObjectBehavior) -> Self {
        Self {
            marker_id,
            behavior,
            fall_pose: LandslideFallPose::FreeTumble,
            custom_rot_x: 0.0,
            custom_rot_y: 0.0,
            custom_rot_z: 0.0,
            slide_distance_ratio: default_ls_slide_ratio(),
            bounce_intensity: default_ls_bounce(),
            burial_mode: LandslideBurialMode::HalfBuried,
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.custom_rot_x = clamp_f(self.custom_rot_x, -180.0, 180.0, 0.0);
        self.custom_rot_y = clamp_f(self.custom_rot_y, -180.0, 180.0, 0.0);
        self.custom_rot_z = clamp_f(self.custom_rot_z, -180.0, 180.0, 0.0);
        self.slide_distance_ratio = clamp_f(self.slide_distance_ratio, 0.25, 1.0, 0.88);
        self.bounce_intensity = clamp_f(self.bounce_intensity, 0.0, 1.5, 0.65);
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandslidePhase {
    Standby,
    Precursor,
    MainSlide,
    Deposition,
    Settled,
}

impl LandslidePhase {
    pub fn label(self) -> &'static str {
        match self {
            Self::Standby => "Siap",
            Self::Precursor => "Retakan & Guguran Awal",
            Self::MainSlide => "Longsor Utama Meluncur",
            Self::Deposition => "Penimbunan Kaki Lereng",
            Self::Settled => "Timbunan Menetap",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LandslideEval {
    pub phase: LandslidePhase,
    /// Leading edge of the sliding mass along corridor `[0.0 .. 1.0]`.
    pub slide_front_u: f32,
    /// Deposit mound thickness progress at the toe `[0.0 .. 1.0]`.
    pub mound_build: f32,
    /// Upper cliff scarp opening progress `[0.0 .. 1.0]`.
    pub scarp_open: f32,
    /// Rolling brown/gray dust plume intensity `[0.0 .. 1.0]`.
    pub dust_intensity: f32,
    /// Local ground rumble / camera shake factor `[0.0 .. 1.0]`.
    pub rumble_intensity: f32,
    /// Continuous animation clock for boulder rolling & dust billowing.
    pub cycle_t: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LandslideAnimConfig {
    #[serde(default)]
    pub preset: LandslidePreset,
    /// Required linked Terrain 3D marker ID (landslides only apply on Terrain 3D).
    #[serde(default)]
    pub terrain_marker_id: Option<Uuid>,
    /// Corridor width across the slope in meters (`5.0..=220.0`).
    #[serde(default = "default_ls_width")]
    pub width_m: f64,
    /// Peak deposit mound thickness at the toe in meters (`0.8..=20.0`).
    #[serde(default = "default_ls_mound")]
    pub mound_thickness_m: f64,
    /// Downslope slide speed in m/s (`3.0..=40.0`).
    #[serde(default = "default_ls_speed")]
    pub slide_speed_mps: f64,
    /// Density multiplier for falling boulders & earth clods (`0.2..=2.0`).
    #[serde(default = "default_ls_boulders")]
    pub boulder_density: f64,
    /// Rolling dust cloud intensity (`0.0..=1.5`).
    #[serde(default = "default_ls_dust")]
    pub dust_intensity: f64,
    /// Local camera rumble intensity (`0.0..=1.5`).
    #[serde(default = "default_ls_shake")]
    pub camera_shake: f64,
    /// Precursor crack & pebble-drop warning phase duration in seconds (`0.5..=20.0`).
    #[serde(default = "default_ls_precursor")]
    pub precursor_sec: f64,
    /// Dust settling duration after deposition (`1.0..=30.0`).
    #[serde(default = "default_ls_settle")]
    pub settle_fade_sec: f64,
    #[serde(default)]
    pub end_behavior: LandslideEndBehavior,
    /// When true, once the deposit mound settles, surface Routes & RTS units stop before the mound.
    #[serde(default = "default_true")]
    pub block_roads_when_settled: bool,
    /// Curated 3D objects that tumble down from height or get buried in place.
    #[serde(default)]
    pub affected_objects: Vec<LandslideAffectedObject>,
    /// If true (especially with `LoopCycle`), runs continuously until stopped.
    #[serde(default)]
    pub continuous: bool,
    /// Optional start delay in seconds.
    #[serde(default)]
    pub delay_sec: f64,
    /// Draw slope corridor guide in Plot Editor when selected.
    #[serde(default = "default_true")]
    pub show_corridor_in_editor: bool,
    #[serde(default = "default_ls_soil_hex")]
    pub soil_color_hex: String,
    #[serde(default = "default_ls_rock_hex")]
    pub rock_color_hex: String,
}

fn default_ls_width() -> f64 {
    28.0
}
fn default_ls_mound() -> f64 {
    4.5
}
fn default_ls_speed() -> f64 {
    12.0
}
fn default_ls_boulders() -> f64 {
    1.0
}
fn default_ls_dust() -> f64 {
    1.0
}
fn default_ls_shake() -> f64 {
    0.75
}
fn default_ls_precursor() -> f64 {
    2.5
}
fn default_ls_settle() -> f64 {
    6.0
}
fn default_ls_soil_hex() -> String {
    "#6b4b2a".to_string()
}
fn default_ls_rock_hex() -> String {
    "#57534e".to_string()
}

impl Default for LandslideAnimConfig {
    fn default() -> Self {
        Self::default_for(LandslidePreset::SoilSlide)
    }
}

impl LandslideAnimConfig {
    pub fn default_for(preset: LandslidePreset) -> Self {
        match preset {
            LandslidePreset::SoilSlide => Self {
                preset,
                terrain_marker_id: None,
                width_m: 28.0,
                mound_thickness_m: 4.5,
                slide_speed_mps: 11.5,
                boulder_density: 0.9,
                dust_intensity: 0.95,
                camera_shake: 0.65,
                precursor_sec: 2.5,
                settle_fade_sec: 6.0,
                end_behavior: LandslideEndBehavior::SettledMound,
                block_roads_when_settled: true,
                affected_objects: Vec::new(),
                continuous: false,
                delay_sec: 0.0,
                show_corridor_in_editor: true,
                soil_color_hex: "#6b4b2a".to_string(),
                rock_color_hex: "#57534e".to_string(),
            },
            LandslidePreset::Rockfall => Self {
                preset,
                terrain_marker_id: None,
                width_m: 22.0,
                mound_thickness_m: 3.8,
                slide_speed_mps: 18.0,
                boulder_density: 1.65,
                dust_intensity: 0.85,
                camera_shake: 0.95,
                precursor_sec: 2.0,
                settle_fade_sec: 5.5,
                end_behavior: LandslideEndBehavior::SettledMound,
                block_roads_when_settled: true,
                affected_objects: Vec::new(),
                continuous: false,
                delay_sec: 0.0,
                show_corridor_in_editor: true,
                soil_color_hex: "#5c5346".to_string(),
                rock_color_hex: "#44403c".to_string(),
            },
            LandslidePreset::Mudflow => Self {
                preset,
                terrain_marker_id: None,
                width_m: 36.0,
                mound_thickness_m: 3.2,
                slide_speed_mps: 15.0,
                boulder_density: 0.65,
                dust_intensity: 0.65,
                camera_shake: 0.60,
                precursor_sec: 2.0,
                settle_fade_sec: 5.0,
                end_behavior: LandslideEndBehavior::SettledMound,
                block_roads_when_settled: true,
                affected_objects: Vec::new(),
                continuous: false,
                delay_sec: 0.0,
                show_corridor_in_editor: true,
                soil_color_hex: "#4a3723".to_string(),
                rock_color_hex: "#3f3224".to_string(),
            },
            LandslidePreset::MajorLandslide => Self {
                preset,
                terrain_marker_id: None,
                width_m: 58.0,
                mound_thickness_m: 8.5,
                slide_speed_mps: 16.5,
                boulder_density: 1.55,
                dust_intensity: 1.35,
                camera_shake: 1.25,
                precursor_sec: 3.0,
                settle_fade_sec: 8.0,
                end_behavior: LandslideEndBehavior::SettledMound,
                block_roads_when_settled: true,
                affected_objects: Vec::new(),
                continuous: false,
                delay_sec: 0.0,
                show_corridor_in_editor: true,
                soil_color_hex: "#5e4124".to_string(),
                rock_color_hex: "#4b4640".to_string(),
            },
        }
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_f = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() { v.clamp(lo, hi) } else { def }
        };
        self.width_m = clamp_f(self.width_m, 5.0, 220.0, 28.0);
        self.mound_thickness_m = clamp_f(self.mound_thickness_m, 0.8, 20.0, 4.5);
        self.slide_speed_mps = clamp_f(self.slide_speed_mps, 3.0, 40.0, 12.0);
        self.boulder_density = clamp_f(self.boulder_density, 0.2, 2.0, 1.0);
        self.dust_intensity = clamp_f(self.dust_intensity, 0.0, 1.5, 1.0);
        self.camera_shake = clamp_f(self.camera_shake, 0.0, 1.5, 0.75);
        self.precursor_sec = clamp_f(self.precursor_sec, 0.5, 20.0, 2.5);
        self.settle_fade_sec = clamp_f(self.settle_fade_sec, 1.0, 30.0, 6.0);
        self.delay_sec = clamp_f(self.delay_sec, 0.0, 3600.0, 0.0);
        if self.soil_color_hex.trim().is_empty() {
            self.soil_color_hex = default_ls_soil_hex();
        }
        if self.rock_color_hex.trim().is_empty() {
            self.rock_color_hex = default_ls_rock_hex();
        }
        let mut seen = std::collections::HashSet::new();
        self.affected_objects.retain(|o| seen.insert(o.marker_id));
        for obj in &mut self.affected_objects {
            *obj = obj.clone().sanitized();
        }
        self
    }

    pub fn path_length_m(anim: &Anim) -> f64 {
        if anim.geom.len() < 2 {
            return 45.0;
        }
        let a = anim.geom[0];
        let b = anim.geom[1];
        crate::geo::haversine_distance_m(a[0], a[1], b[0], b[1]).max(8.0)
    }

    pub fn has_playable_setup(&self, anim: &Anim, markers: &[Marker]) -> bool {
        anim.geom.len() >= 2
            && self
                .terrain_marker_id
                .is_some_and(|tid| markers.iter().any(|m| m.id == tid))
    }

    pub fn find_object(&self, marker_id: Uuid) -> Option<&LandslideAffectedObject> {
        self.affected_objects
            .iter()
            .find(|o| o.marker_id == marker_id)
    }

    pub fn main_slide_duration_sec(&self, path_len_m: f64) -> f64 {
        (path_len_m.max(8.0) / self.slide_speed_mps.max(3.0)).clamp(2.5, 40.0)
    }

    pub fn deposition_duration_sec(&self, path_len_m: f64) -> f64 {
        (self.main_slide_duration_sec(path_len_m) * 0.45).clamp(2.0, 12.0)
    }

    pub fn finite_cycle_duration_sec(&self, path_len_m: f64) -> f64 {
        self.precursor_sec
            + self.main_slide_duration_sec(path_len_m)
            + self.deposition_duration_sec(path_len_m)
            + self.settle_fade_sec
    }

    pub fn evaluate_at(&self, elapsed_after_delay_sec: f64, path_len_m: f64) -> LandslideEval {
        if elapsed_after_delay_sec <= 0.0 {
            return LandslideEval {
                phase: LandslidePhase::Standby,
                slide_front_u: 0.0,
                mound_build: 0.0,
                scarp_open: 0.0,
                dust_intensity: 0.0,
                rumble_intensity: 0.0,
                cycle_t: 0.0,
            };
        }

        let total = self.finite_cycle_duration_sec(path_len_m).max(1.0);
        let t = if self.end_behavior == LandslideEndBehavior::LoopCycle || self.continuous {
            elapsed_after_delay_sec % total
        } else {
            elapsed_after_delay_sec.min(total)
        };

        let t_pre = self.precursor_sec;
        let d_main = self.main_slide_duration_sec(path_len_m);
        let d_dep = self.deposition_duration_sec(path_len_m);
        let t_main_end = t_pre + d_main;
        let t_dep_end = t_main_end + d_dep;
        let smooth = |x: f64| -> f32 {
            let u = x.clamp(0.0, 1.0);
            (u * u * (3.0 - 2.0 * u)) as f32
        };

        if t < t_pre {
            let u = smooth(t / t_pre.max(0.1));
            LandslideEval {
                phase: LandslidePhase::Precursor,
                slide_front_u: u * 0.08,
                mound_build: 0.0,
                scarp_open: u * 0.55,
                dust_intensity: u * 0.32,
                rumble_intensity: u * 0.38,
                cycle_t: t as f32,
            }
        } else if t < t_main_end {
            let u_lin = ((t - t_pre) / d_main.max(0.1)).clamp(0.0, 1.0);
            // Gravity-biased S-curve: accelerates rapidly down steep slope then decelerates at toe
            let u_grav = (u_lin.powf(1.35) * (1.0 - 0.35 * u_lin) + u_lin * 0.35).clamp(0.0, 1.0);
            let front = (0.08 + 0.92 * u_grav) as f32;
            let mound = if front > 0.55 {
                smooth(((front as f64) - 0.55) / 0.45) * 0.72
            } else {
                0.0
            };
            LandslideEval {
                phase: LandslidePhase::MainSlide,
                slide_front_u: front,
                mound_build: mound,
                scarp_open: (0.55 + 0.45 * smooth(u_lin * 1.4)).min(1.0),
                dust_intensity: 0.32 + 0.68 * smooth(u_lin * 1.25),
                rumble_intensity: 0.38 + 0.62 * (1.0 - (u_lin as f32 - 0.6).abs().min(0.6) * 0.4),
                cycle_t: t as f32,
            }
        } else if t < t_dep_end {
            let u = ((t - t_main_end) / d_dep.max(0.1)).clamp(0.0, 1.0);
            let su = smooth(u);
            LandslideEval {
                phase: LandslidePhase::Deposition,
                slide_front_u: 1.0,
                mound_build: 0.72 + 0.28 * su,
                scarp_open: 1.0,
                dust_intensity: 1.0 - 0.28 * su,
                rumble_intensity: (1.0 - su) * 0.85 + 0.15,
                cycle_t: t as f32,
            }
        } else {
            let u = ((t - t_dep_end) / self.settle_fade_sec.max(0.1)).clamp(0.0, 1.0);
            let su = smooth(u);
            LandslideEval {
                phase: LandslidePhase::Settled,
                slide_front_u: 1.0,
                mound_build: 1.0,
                scarp_open: 1.0,
                dust_intensity: (0.72 * (1.0 - su)).max(0.0),
                rumble_intensity: (0.15 * (1.0 - su * 2.0)).max(0.0),
                cycle_t: t as f32,
            }
        }
    }
}

pub fn parse_landslide_anim_config(anim: &Anim) -> LandslideAnimConfig {
    let mut cfg = anim
        .data
        .get("landslide_sim")
        .and_then(|v| serde_json::from_value::<LandslideAnimConfig>(v.clone()).ok())
        .unwrap_or_default()
        .sanitized();
    if cfg.terrain_marker_id.is_none() && anim.marker_id.is_some() {
        cfg.terrain_marker_id = anim.marker_id;
    }
    cfg
}

pub fn write_landslide_anim_config(anim: &mut Anim, cfg: &LandslideAnimConfig) {
    let clean = cfg.clone().sanitized();
    anim.marker_id = clean.terrain_marker_id;
    if !anim.data.is_object() {
        anim.data = serde_json::json!({});
    }
    if let Some(obj) = anim.data.as_object_mut() {
        obj.insert(
            "landslide_sim".to_string(),
            serde_json::to_value(&clean).unwrap_or_else(|_| serde_json::json!({})),
        );
    }
    let path_len = LandslideAnimConfig::path_length_m(anim);
    anim.duration_sec = if clean.continuous {
        0.0
    } else {
        clean.delay_sec + clean.finite_cycle_duration_sec(path_len)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use uuid::Uuid;

    fn dummy_anim(anim_type: &str) -> Anim {
        let now = Utc::now();
        Anim {
            id: Uuid::new_v4(),
            operasi_id: Uuid::new_v4(),
            skenario_id: Uuid::new_v4(),
            marker_id: None,
            name: "Env Test".into(),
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
    fn water_flood_rises_and_recedes_smoothly() {
        let mut anim = dummy_anim(ANIM_TYPE_WATER_SIM);
        let mut cfg = WaterAnimConfig::default_for(WaterSimKind::Flood);
        cfg.start_level_m = 0.0;
        cfg.target_level_m = 3.0;
        cfg.rise_duration_sec = 10.0;
        cfg.recede_after_peak = true;
        cfg.peak_hold_sec = 5.0;
        write_water_anim_config(&mut anim, &cfg);

        let parsed = parse_water_anim_config(&anim);
        assert!((parsed.water_level_at(0.0) - 0.0).abs() < 1e-6);
        assert!((parsed.water_level_at(5.0) - 1.5).abs() < 1e-6);
        assert!((parsed.water_level_at(10.0) - 3.0).abs() < 1e-6);
        assert!((parsed.water_level_at(15.0) - 3.0).abs() < 1e-6);
        assert!((parsed.water_level_at(20.0) - 1.5).abs() < 1e-6);
        assert!((parsed.water_level_at(25.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn rain_presets_and_global_vs_local_playability() {
        let mut anim = dummy_anim(ANIM_TYPE_RAIN_SIM);
        let mut cfg = RainAnimConfig::default_for(RainPreset::Storm);
        assert!(cfg.lightning_enabled);
        assert!(cfg.has_playable_setup(&anim));

        cfg.coverage = RainCoverage::LocalArea;
        assert!(!cfg.has_playable_setup(&anim));
        cfg.lng = 106.82;
        cfg.lat = -6.17;
        write_rain_anim_config(&mut anim, &cfg);
        let parsed = parse_rain_anim_config(&anim);
        assert!(parsed.has_playable_setup(&anim));
        assert_eq!(anim.geom.len(), 1);
    }

    #[test]
    fn volcano_config_roundtrip_and_phases() {
        let mut anim = dummy_anim(ANIM_TYPE_VOLCANO_SIM);
        let terrain_id = Uuid::new_v4();
        let mut cfg = VolcanoAnimConfig::default_for(VolcanoPreset::Explosive);
        cfg.terrain_marker_id = Some(terrain_id);
        cfg.continuous = false;
        cfg.pre_eruption_sec = 4.0;
        cfg.peak_eruption_sec = 20.0;
        cfg.fade_out_sec = 6.0;
        write_volcano_anim_config(&mut anim, &cfg);

        assert!(is_volcano_anim(&anim));
        assert!(is_environment_anim(&anim));
        assert_eq!(anim.marker_id, Some(terrain_id));
        assert!((anim.duration_sec - 30.0).abs() < 1e-6);

        let parsed = parse_volcano_anim_config(&anim);
        assert_eq!(parsed.terrain_marker_id, Some(terrain_id));
        let p_pre = parsed.evaluate_at(1.0);
        assert!(p_pre.eruption_power < 0.55);
        assert_eq!(p_pre.lava_progress, 0.0);
        let p_peak = parsed.evaluate_at(10.0);
        assert!(p_peak.eruption_power > 0.9);
        assert!(p_peak.lava_progress > 0.0);
        let p_fade = parsed.evaluate_at(29.5);
        assert!(p_fade.eruption_power < 0.15);
    }
}
