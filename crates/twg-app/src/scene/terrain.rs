use std::collections::HashMap;
use std::f32::consts::PI;
use std::hash::{Hash, Hasher};

use bevy::{
    asset::RenderAssetUsages,
    math::Affine2,
    mesh::{Indices, PrimitiveTopology},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use twg_shared::{geo::GeoAnchor, models::Marker};
use uuid::Uuid;

use crate::scene::basic_mesh::BasicMeshTextureCache;

pub const TERRAIN_CATEGORY: &str = "terrain";
pub const TERRAIN_PATH_PREFIX: &str = "procedural://terrain/";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerrainPreset {
    #[default]
    Mountain,
    Slope,
    Free,
    Hills,
    Valley,
    Plateau,
}

impl TerrainPreset {
    pub const ALL: &'static [Self] = &[
        Self::Mountain,
        Self::Slope,
        Self::Free,
        Self::Hills,
        Self::Valley,
        Self::Plateau,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Mountain => "mountain",
            Self::Slope => "slope",
            Self::Free => "free",
            Self::Hills => "hills",
            Self::Valley => "valley",
            Self::Plateau => "plateau",
        }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Mountain => "GN",
            Self::Slope => "LR",
            Self::Free => "BB",
            Self::Hills => "BK",
            Self::Valley => "LM",
            Self::Plateau => "DT",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Mountain => "Gunung",
            Self::Slope => "Lereng / Tebing",
            Self::Free => "Bebas (Sculpt)",
            Self::Hills => "Perbukitan",
            Self::Valley => "Lembah / Ngarai",
            Self::Plateau => "Dataran Tinggi",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::Mountain => "Puncak gunung alami dengan punggungan & kaki melandai",
            Self::Slope => "Bidang miring/tebing untuk tanjakan, tanggul & lereng",
            Self::Free => "Dataran kosong siap dipahat bebas dengan Brush 3D",
            Self::Hills => "Hamparan bukit & lembah bergelombang alami",
            Self::Valley => "Cekungan jalur tengah dengan tebing kiri-kanan",
            Self::Plateau => "Bukit berpuncak rata untuk pos pantau / helipad",
        }
    }

    pub fn model_path(self) -> String {
        format!("{TERRAIN_PATH_PREFIX}{}", self.slug())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerrainSlopeProfile {
    Linear,
    #[default]
    SmoothS,
    Terraced,
}

impl TerrainSlopeProfile {
    pub const ALL: &'static [Self] = &[Self::Linear, Self::SmoothS, Self::Terraced];

    pub fn label(self) -> &'static str {
        match self {
            Self::Linear => "Lurus (Linear)",
            Self::SmoothS => "Mulus (S-Curve)",
            Self::Terraced => "Berundak (Terasering)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerrainMaterialMode {
    #[default]
    AutoBiome,
    SolidColor,
    ImageTexture,
}

impl TerrainMaterialMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::AutoBiome => "Auto-Elevasi (Bioma)",
            Self::SolidColor => "Warna Polos",
            Self::ImageTexture => "Tekstur Gambar",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TerrainBiomeTheme {
    #[default]
    Tropical,
    Volcanic,
    Coastal,
    UrbanEarth,
}

impl TerrainBiomeTheme {
    pub const ALL: &'static [Self] = &[
        Self::Tropical,
        Self::Volcanic,
        Self::Coastal,
        Self::UrbanEarth,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tropical => "Hijau Tropis / Bukit",
            Self::Volcanic => "Gunung Berapi / Batu",
            Self::Coastal => "Pantai / Pasir & Karang",
            Self::UrbanEarth => "Tanah / Konstruksi",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TerrainConfig {
    #[serde(default)]
    pub preset: TerrainPreset,
    #[serde(default = "default_terrain_size")]
    pub width_m: f32,
    #[serde(default = "default_terrain_size")]
    pub depth_m: f32,
    #[serde(default = "default_terrain_height")]
    pub max_height_m: f32,
    #[serde(default = "default_terrain_res")]
    pub resolution: u32,
    #[serde(default = "default_seed")]
    pub seed: u32,
    #[serde(default = "default_noise")]
    pub roughness_noise: f32,
    #[serde(default = "default_sharpness")]
    pub sharpness: f32,
    #[serde(default)]
    pub slope_profile: TerrainSlopeProfile,
    #[serde(default = "default_falloff")]
    pub edge_falloff: f32,
    #[serde(default = "default_true")]
    pub skirt_enabled: bool,
    /// Optional per-vertex sculpt offsets (length 0 when pure preset, or `(resolution+1)^2` when sculpted).
    #[serde(default)]
    pub sculpt_offsets: Vec<f32>,

    #[serde(default)]
    pub material_mode: TerrainMaterialMode,
    #[serde(default)]
    pub biome_theme: TerrainBiomeTheme,
    #[serde(default = "default_solid_rgba")]
    pub color_rgba: [u8; 4],
    #[serde(default)]
    pub texture_asset_id: Option<Uuid>,
    #[serde(default)]
    pub texture_rel_path: Option<String>,
    #[serde(default = "default_white_rgba")]
    pub texture_tint: [u8; 4],
    #[serde(default = "default_true")]
    pub texture_blend_biome: bool,
    #[serde(default = "default_uv_scale")]
    pub uv_scale_x: f32,
    #[serde(default = "default_uv_scale")]
    pub uv_scale_y: f32,
    #[serde(default = "default_true")]
    pub uv_lock: bool,
    #[serde(default = "default_surface_roughness")]
    pub surface_roughness: f32,
    #[serde(default = "default_metallic")]
    pub metallic: f32,
}

fn default_terrain_size() -> f32 {
    120.0
}
fn default_terrain_height() -> f32 {
    28.0
}
fn default_terrain_res() -> u32 {
    64
}
fn default_seed() -> u32 {
    42
}
fn default_noise() -> f32 {
    0.42
}
fn default_sharpness() -> f32 {
    1.25
}
fn default_falloff() -> f32 {
    0.22
}
fn default_true() -> bool {
    true
}
fn default_solid_rgba() -> [u8; 4] {
    [94, 138, 86, 255]
}
fn default_white_rgba() -> [u8; 4] {
    [255, 255, 255, 255]
}
fn default_uv_scale() -> f32 {
    6.0
}
fn default_surface_roughness() -> f32 {
    0.88
}
fn default_metallic() -> f32 {
    0.02
}

impl TerrainConfig {
    pub fn default_for(preset: TerrainPreset) -> Self {
        let (width_m, depth_m, max_height_m, noise, sharpness, edge_falloff, slope_profile) =
            match preset {
                TerrainPreset::Mountain => (140.0, 140.0, 36.0, 0.48, 1.35, 0.24, TerrainSlopeProfile::SmoothS),
                TerrainPreset::Slope => (100.0, 120.0, 20.0, 0.16, 1.0, 0.08, TerrainSlopeProfile::SmoothS),
                TerrainPreset::Free => (120.0, 120.0, 24.0, 0.0, 1.0, 0.0, TerrainSlopeProfile::Linear),
                TerrainPreset::Hills => (160.0, 160.0, 18.0, 0.62, 1.1, 0.22, TerrainSlopeProfile::SmoothS),
                TerrainPreset::Valley => (150.0, 160.0, 26.0, 0.35, 1.25, 0.18, TerrainSlopeProfile::SmoothS),
                TerrainPreset::Plateau => (140.0, 140.0, 22.0, 0.28, 1.6, 0.20, TerrainSlopeProfile::SmoothS),
            };
        Self {
            preset,
            width_m,
            depth_m,
            max_height_m,
            resolution: 64,
            seed: 42,
            roughness_noise: noise,
            sharpness,
            slope_profile,
            edge_falloff,
            skirt_enabled: true,
            sculpt_offsets: Vec::new(),
            material_mode: TerrainMaterialMode::AutoBiome,
            biome_theme: TerrainBiomeTheme::Tropical,
            color_rgba: [94, 138, 86, 255],
            texture_asset_id: None,
            texture_rel_path: None,
            texture_tint: [255, 255, 255, 255],
            texture_blend_biome: true,
            uv_scale_x: 6.0,
            uv_scale_y: 6.0,
            uv_lock: true,
            surface_roughness: 0.88,
            metallic: 0.02,
        }
    }

    pub fn clamped_res(&self) -> u32 {
        self.resolution.clamp(16, 128)
    }

    pub fn vertex_count_1d(&self) -> usize {
        self.clamped_res() as usize + 1
    }

    pub fn ensure_sculpt_buffer(&mut self) {
        let side = self.vertex_count_1d();
        let expected = side * side;
        if self.sculpt_offsets.len() != expected {
            if self.sculpt_offsets.is_empty() {
                self.sculpt_offsets = vec![0.0; expected];
            } else {
                let old_side = (self.sculpt_offsets.len() as f32).sqrt().round() as usize;
                if old_side >= 2 && old_side * old_side == self.sculpt_offsets.len() {
                    self.sculpt_offsets =
                        resample_grid(&self.sculpt_offsets, old_side, side);
                } else {
                    self.sculpt_offsets = vec![0.0; expected];
                }
            }
        }
    }

    pub fn set_resolution_preserving_sculpt(&mut self, new_res: u32) {
        let clamped = new_res.clamp(16, 128);
        if clamped == self.resolution {
            return;
        }
        if !self.sculpt_offsets.is_empty() {
            let old_side = (self.sculpt_offsets.len() as f32).sqrt().round() as usize;
            let new_side = clamped as usize + 1;
            if old_side >= 2 && old_side * old_side == self.sculpt_offsets.len() {
                self.sculpt_offsets = resample_grid(&self.sculpt_offsets, old_side, new_side);
            } else {
                self.sculpt_offsets.clear();
            }
        }
        self.resolution = clamped;
    }

    pub fn geometry_signature(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.preset.hash(&mut h);
        self.width_m.to_bits().hash(&mut h);
        self.depth_m.to_bits().hash(&mut h);
        self.max_height_m.to_bits().hash(&mut h);
        self.clamped_res().hash(&mut h);
        self.seed.hash(&mut h);
        self.roughness_noise.to_bits().hash(&mut h);
        self.sharpness.to_bits().hash(&mut h);
        self.slope_profile.hash(&mut h);
        self.edge_falloff.to_bits().hash(&mut h);
        self.skirt_enabled.hash(&mut h);
        self.material_mode.hash(&mut h);
        self.biome_theme.hash(&mut h);
        self.texture_blend_biome.hash(&mut h);
        self.sculpt_offsets.len().hash(&mut h);
        for &v in &self.sculpt_offsets {
            v.to_bits().hash(&mut h);
        }
        h.finish()
    }

    pub fn material_signature(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.material_mode.hash(&mut h);
        self.color_rgba.hash(&mut h);
        self.texture_asset_id.hash(&mut h);
        self.texture_rel_path.hash(&mut h);
        self.texture_tint.hash(&mut h);
        self.uv_scale_x.to_bits().hash(&mut h);
        self.uv_scale_y.to_bits().hash(&mut h);
        self.surface_roughness.to_bits().hash(&mut h);
        self.metallic.to_bits().hash(&mut h);
        h.finish()
    }
}

pub fn is_terrain_marker(marker: &Marker) -> bool {
    marker.category == TERRAIN_CATEGORY
        || marker.model_path.starts_with(TERRAIN_PATH_PREFIX)
        || marker.metadata.get("terrain").is_some()
}

pub fn parse_terrain_config(marker: &Marker) -> Option<TerrainConfig> {
    if !is_terrain_marker(marker) {
        return None;
    }
    if let Some(val) = marker.metadata.get("terrain")
        && let Ok(cfg) = serde_json::from_value::<TerrainConfig>(val.clone())
    {
        return Some(cfg);
    }
    let slug = marker
        .model_path
        .strip_prefix(TERRAIN_PATH_PREFIX)
        .unwrap_or("mountain");
    let preset = TerrainPreset::ALL
        .iter()
        .copied()
        .find(|p| p.slug() == slug)
        .unwrap_or(TerrainPreset::Mountain);
    Some(TerrainConfig::default_for(preset))
}

pub fn write_terrain_config(marker: &mut Marker, cfg: &TerrainConfig) {
    marker.category = TERRAIN_CATEGORY.to_string();
    marker.model_path = cfg.preset.model_path();
    if !marker.metadata.is_object() {
        marker.metadata = serde_json::json!({});
    }
    if let Some(obj) = marker.metadata.as_object_mut()
        && let Ok(val) = serde_json::to_value(cfg)
    {
        obj.insert("terrain".to_string(), val);
    }
}

/// Bilinearly resamples a square grid `old_side x old_side` into `new_side x new_side`.
pub fn resample_grid(src: &[f32], old_side: usize, new_side: usize) -> Vec<f32> {
    if old_side < 2 || new_side < 2 || src.len() != old_side * old_side {
        return vec![0.0; new_side * new_side];
    }
    let mut dst = vec![0.0; new_side * new_side];
    let old_max = (old_side - 1) as f32;
    let new_max = (new_side - 1) as f32;
    for iz in 0..new_side {
        let fz = (iz as f32 / new_max) * old_max;
        let z0 = (fz.floor() as usize).min(old_side - 1);
        let z1 = (z0 + 1).min(old_side - 1);
        let tz = fz - z0 as f32;
        for ix in 0..new_side {
            let fx = (ix as f32 / new_max) * old_max;
            let x0 = (fx.floor() as usize).min(old_side - 1);
            let x1 = (x0 + 1).min(old_side - 1);
            let tx = fx - x0 as f32;

            let h00 = src[z0 * old_side + x0];
            let h10 = src[z0 * old_side + x1];
            let h01 = src[z1 * old_side + x0];
            let h11 = src[z1 * old_side + x1];
            let hx0 = h00 + (h10 - h00) * tx;
            let hx1 = h01 + (h11 - h01) * tx;
            dst[iz * new_side + ix] = ((hx0 + (hx1 - hx0) * tz) * 1000.0).round() / 1000.0;
        }
    }
    dst
}

// ============================================================================
// Deterministic 2D Value Noise, fBm & Ridged Multifractal
// ============================================================================

#[inline]
fn hash2d(ix: i32, iz: i32, seed: u32) -> f32 {
    let mut n = (ix as u32)
        .wrapping_mul(374_761_393)
        .wrapping_add((iz as u32).wrapping_mul(668_265_263))
        .wrapping_add(seed.wrapping_mul(1_442_695_041));
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    n ^= n >> 16;
    (n & 0x00ff_ffff) as f32 / 16_777_215.0
}

#[inline]
fn smoothstep(t: f32) -> f32 {
    let c = t.clamp(0.0, 1.0);
    c * c * (3.0 - 2.0 * c)
}

#[inline]
fn value_noise_2d(x: f32, z: f32, seed: u32) -> f32 {
    let ix = x.floor() as i32;
    let iz = z.floor() as i32;
    let fx = smoothstep(x - ix as f32);
    let fz = smoothstep(z - iz as f32);

    let a = hash2d(ix, iz, seed);
    let b = hash2d(ix + 1, iz, seed);
    let c = hash2d(ix, iz + 1, seed);
    let d = hash2d(ix + 1, iz + 1, seed);

    let ab = a + (b - a) * fx;
    let cd = c + (d - c) * fx;
    ab + (cd - ab) * fz
}

fn fbm_2d(x: f32, z: f32, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut freq = 1.0_f32;
    let mut norm = 0.0_f32;
    for oct in 0..octaves {
        sum += amp * value_noise_2d(x * freq, z * freq, seed.wrapping_add(oct * 1013));
        norm += amp;
        freq *= 2.03;
        amp *= 0.5;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

fn ridged_fbm_2d(x: f32, z: f32, seed: u32, octaves: u32) -> f32 {
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut freq = 1.0_f32;
    let mut norm = 0.0_f32;
    for oct in 0..octaves {
        let n = value_noise_2d(x * freq, z * freq, seed.wrapping_add(oct * 1997));
        let ridge = 1.0 - (n * 2.0 - 1.0).abs();
        sum += amp * (ridge * ridge);
        norm += amp;
        freq *= 2.07;
        amp *= 0.48;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

/// Evaluates the base preset height in meters at normalized coordinates `(u, v) in [0, 1] x [0, 1]`.
pub fn evaluate_preset_height(cfg: &TerrainConfig, u: f32, v: f32) -> f32 {
    let max_h = cfg.max_height_m.clamp(0.5, 600.0);
    let noise_amt = cfg.roughness_noise.clamp(0.0, 1.0);
    let sharp = cfg.sharpness.clamp(0.3, 3.0);
    let edge_f = cfg.edge_falloff.clamp(0.0, 0.49);

    let dx = (u - 0.5) * 2.0; // -1..1
    let dz = (v - 0.5) * 2.0; // -1..1
    let radial = (dx * dx + dz * dz).sqrt();

    let edge_mask_all = if edge_f <= 1e-4 {
        1.0
    } else {
        let mx = smoothstep(u / edge_f) * smoothstep((1.0 - u) / edge_f);
        let mz = smoothstep(v / edge_f) * smoothstep((1.0 - v) / edge_f);
        mx * mz
    };

    let h_norm = match cfg.preset {
        TerrainPreset::Free => 0.0,
        TerrainPreset::Mountain => {
            // Radial peak + organic ridged mountain flanks
            let warp_x = (fbm_2d(u * 2.6 + 3.1, v * 2.6 + 1.7, cfg.seed, 3) - 0.5) * 0.24 * noise_amt;
            let warp_z = (fbm_2d(u * 2.6 + 8.4, v * 2.6 + 5.2, cfg.seed.wrapping_add(77), 3) - 0.5) * 0.24 * noise_amt;
            let r_warped = ((dx + warp_x).powi(2) + (dz + warp_z).powi(2)).sqrt();
            let cone = (1.0 - r_warped).clamp(0.0, 1.0).powf(1.25 * sharp);
            let ridge = ridged_fbm_2d(u * 4.2, v * 4.2, cfg.seed, 4);
            let detail = fbm_2d(u * 7.5, v * 7.5, cfg.seed.wrapping_add(311), 3);
            let base = cone * (1.0 - 0.42 * noise_amt + 0.55 * noise_amt * ridge);
            let foothills = (1.0 - (r_warped * 0.95).clamp(0.0, 1.0)).powf(2.0) * 0.22 * noise_amt * detail;
            ((base + foothills) * edge_mask_all).clamp(0.0, 1.2)
        }
        TerrainPreset::Slope => {
            // Monotonic slope rising from v=0 (-Z) to v=1 (+Z)
            let t = v.clamp(0.0, 1.0);
            let raw = match cfg.slope_profile {
                TerrainSlopeProfile::Linear => t.powf(1.0 / sharp.max(0.5)),
                TerrainSlopeProfile::SmoothS => smoothstep(t).powf(1.0 / sharp.max(0.5)),
                TerrainSlopeProfile::Terraced => {
                    let steps = 5.0_f32;
                    let s = t * steps;
                    let idx = s.floor();
                    let frac = smoothstep((s - idx - 0.25) / 0.5);
                    ((idx + frac) / steps).clamp(0.0, 1.0)
                }
            };
            let ripple = (fbm_2d(u * 4.5, v * 4.5, cfg.seed, 3) - 0.5) * 0.22 * noise_amt * raw;
            let side_mask = if edge_f <= 1e-4 {
                1.0
            } else {
                smoothstep(u / edge_f) * smoothstep((1.0 - u) / edge_f)
            };
            ((raw + ripple) * side_mask).clamp(0.0, 1.15)
        }
        TerrainPreset::Hills => {
            let n1 = fbm_2d(u * (3.0 + sharp), v * (3.0 + sharp), cfg.seed, 4);
            let n2 = fbm_2d(u * 6.5, v * 6.5, cfg.seed.wrapping_add(509), 3);
            let blend = n1 * (1.0 - 0.35 * noise_amt) + n2 * (0.35 * noise_amt);
            let shaped = blend.powf(1.15);
            (shaped * edge_mask_all).clamp(0.0, 1.1)
        }
        TerrainPreset::Valley => {
            // Central navigable corridor along Z with meandering high ridges on left & right
            let meander = (v * PI * 1.5 + (cfg.seed as f32) * 0.17).sin() * 0.14 * (0.3 + noise_amt);
            let dist_center = (dx - meander).abs();
            let valley_wall = smoothstep((dist_center - 0.12) / (0.65 / sharp.max(0.5)));
            let ridge_noise = ridged_fbm_2d(u * 4.0, v * 4.0, cfg.seed, 4);
            let base = valley_wall * (0.72 + 0.38 * noise_amt * ridge_noise);
            // Smoothly taper front & back ends along Z if edge_falloff > 0
            let z_mask = if edge_f <= 1e-4 {
                1.0
            } else {
                smoothstep(v / edge_f) * smoothstep((1.0 - v) / edge_f)
            };
            let outer_x = if edge_f <= 1e-4 {
                1.0
            } else {
                smoothstep(u / (edge_f * 0.7)) * smoothstep((1.0 - u) / (edge_f * 0.7))
            };
            (base * z_mask * outer_x).clamp(0.0, 1.15)
        }
        TerrainPreset::Plateau => {
            // Flat-topped mesa with steep cliffs and organic outline
            let rim_warp = (fbm_2d(u * 3.5, v * 3.5, cfg.seed, 3) - 0.5) * 0.28 * (0.25 + noise_amt);
            let r_eff = radial + rim_warp;
            let flat_r = (0.46 / sharp.sqrt()).clamp(0.22, 0.58);
            let cliff_w = (0.28 / sharp).clamp(0.08, 0.35);
            let plateau_h = 1.0 - smoothstep((r_eff - flat_r) / cliff_w);
            let top_micro = (fbm_2d(u * 8.0, v * 8.0, cfg.seed.wrapping_add(811), 3) - 0.5) * 0.05 * noise_amt;
            let flank_rock = ridged_fbm_2d(u * 5.0, v * 5.0, cfg.seed.wrapping_add(199), 3)
                * 0.18
                * noise_amt
                * (plateau_h * (1.0 - plateau_h) * 4.0);
            ((plateau_h + top_micro * plateau_h + flank_rock) * edge_mask_all).clamp(0.0, 1.1)
        }
    };

    h_norm * max_h
}

/// Evaluates the complete local height array (`(res + 1)^2`) combining preset + sculpt offsets.
pub fn compute_terrain_heights(cfg: &TerrainConfig) -> Vec<f32> {
    let res = cfg.clamped_res() as usize;
    let side = res + 1;
    let total = side * side;
    let has_sculpt = cfg.sculpt_offsets.len() == total;
    let mut heights = Vec::with_capacity(total);

    for iz in 0..side {
        let v = iz as f32 / res as f32;
        for ix in 0..side {
            let u = ix as f32 / res as f32;
            let idx = iz * side + ix;
            let base = evaluate_preset_height(cfg, u, v);
            let off = if has_sculpt { cfg.sculpt_offsets[idx] } else { 0.0 };
            heights.push(base + off);
        }
    }
    heights
}

fn biome_vertex_color(theme: TerrainBiomeTheme, h_norm: f32, slope: f32) -> [f32; 4] {
    // Palette in sRGB -> convert to linear RGBA for Bevy Mesh::ATTRIBUTE_COLOR
    let (low, mid, high, cliff) = match theme {
        TerrainBiomeTheme::Tropical => (
            Vec3::new(0.24, 0.44, 0.21), // lush lowland grass
            Vec3::new(0.32, 0.47, 0.23), // upland meadow
            Vec3::new(0.49, 0.52, 0.46), // rocky highland crest
            Vec3::new(0.41, 0.35, 0.29), // exposed earth/rock cliff
        ),
        TerrainBiomeTheme::Volcanic => (
            Vec3::new(0.24, 0.32, 0.22), // dark volcanic grass
            Vec3::new(0.34, 0.33, 0.31), // ash & basalt
            Vec3::new(0.55, 0.54, 0.53), // pale rocky summit
            Vec3::new(0.25, 0.23, 0.22), // dark basalt cliff
        ),
        TerrainBiomeTheme::Coastal => (
            Vec3::new(0.74, 0.67, 0.49), // coastal sand
            Vec3::new(0.46, 0.54, 0.31), // coastal scrub
            Vec3::new(0.66, 0.64, 0.58), // limestone ridge
            Vec3::new(0.57, 0.52, 0.44), // sandy cliff
        ),
        TerrainBiomeTheme::UrbanEarth => (
            Vec3::new(0.45, 0.40, 0.33), // compacted soil
            Vec3::new(0.52, 0.48, 0.43), // gravel earth
            Vec3::new(0.62, 0.63, 0.65), // stone/concrete crest
            Vec3::new(0.38, 0.35, 0.31), // excavated embankment
        ),
    };

    let elev_col = if h_norm < 0.55 {
        low.lerp(mid, (h_norm / 0.55).clamp(0.0, 1.0))
    } else {
        mid.lerp(high, ((h_norm - 0.55) / 0.45).clamp(0.0, 1.0))
    };
    let cliff_blend = smoothstep((slope - 0.16) / 0.34);
    let srgb = elev_col.lerp(cliff, cliff_blend);
    let lin = Color::srgb(srgb.x, srgb.y, srgb.z).to_linear();
    [lin.red, lin.green, lin.blue, 1.0]
}

/// Builds the full Bevy 3D Terrain `Mesh` (surface grid + smooth central-difference normals +
/// optional vertex colors + optional closed edge skirts down to `y = 0`).
pub fn build_terrain_mesh(cfg: &TerrainConfig) -> (Mesh, Vec<f32>) {
    let res = cfg.clamped_res() as usize;
    let side = res + 1;
    let w = cfg.width_m.clamp(5.0, 2000.0);
    let d = cfg.depth_m.clamp(5.0, 2000.0);
    let dx_step = w / res as f32;
    let dz_step = d / res as f32;
    let half_w = w * 0.5;
    let half_d = d * 0.5;

    let heights = compute_terrain_heights(cfg);
    let mut min_h = f32::INFINITY;
    let mut max_h = f32::NEG_INFINITY;
    for &h in &heights {
        min_h = min_h.min(h);
        max_h = max_h.max(h);
    }
    let h_span = (max_h - min_h).max(cfg.max_height_m.max(1.0));

    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(side * side + side * 8);
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(side * side + side * 8);
    let mut uvs: Vec<[f32; 2]> = Vec::with_capacity(side * side + side * 8);
    let mut colors: Vec<[f32; 4]> = Vec::with_capacity(side * side + side * 8);
    let mut indices: Vec<u32> = Vec::with_capacity(res * res * 6 + res * 24);

    for iz in 0..side {
        let v = iz as f32 / res as f32;
        let z = -half_d + v * d;
        for ix in 0..side {
            let u = ix as f32 / res as f32;
            let x = -half_w + u * w;
            let y = heights[iz * side + ix];

            // Central-difference normal on the heightfield
            let xl = ix.saturating_sub(1);
            let xr = (ix + 1).min(res);
            let zd = iz.saturating_sub(1);
            let zu = (iz + 1).min(res);
            let dh_dx = (heights[iz * side + xr] - heights[iz * side + xl])
                / ((xr - xl).max(1) as f32 * dx_step);
            let dh_dz = (heights[zu * side + ix] - heights[zd * side + ix])
                / ((zu - zd).max(1) as f32 * dz_step);
            let n = Vec3::new(-dh_dx, 1.0, -dh_dz).normalize_or(Vec3::Y);

            positions.push([x, y, z]);
            normals.push([n.x, n.y, n.z]);
            uvs.push([u, v]);

            let h_norm = ((y - min_h.min(0.0)) / h_span).clamp(0.0, 1.0);
            let slope = (1.0 - n.y).clamp(0.0, 1.0);
            let vcol = match cfg.material_mode {
                TerrainMaterialMode::AutoBiome => biome_vertex_color(cfg.biome_theme, h_norm, slope),
                TerrainMaterialMode::SolidColor => [1.0, 1.0, 1.0, 1.0],
                TerrainMaterialMode::ImageTexture => {
                    if cfg.texture_blend_biome {
                        // Gentle biome shading tint multiplied with texture
                        let b = biome_vertex_color(cfg.biome_theme, h_norm, slope);
                        [
                            0.55 + b[0] * 0.65,
                            0.55 + b[1] * 0.65,
                            0.55 + b[2] * 0.65,
                            1.0,
                        ]
                    } else {
                        [1.0, 1.0, 1.0, 1.0]
                    }
                }
            };
            colors.push(vcol);
        }
    }

    // Surface triangles (CCW winding facing +Y)
    for iz in 0..res {
        for ix in 0..res {
            let a = (iz * side + ix) as u32;
            let b = a + 1;
            let c = ((iz + 1) * side + ix) as u32;
            let d_idx = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d_idx]);
        }
    }

    // Optional edge skirts down to y = 0.0 so elevated edges (like Slope / sculpted borders) look solid
    if cfg.skirt_enabled {
        let skirt_base_y = min_h.min(0.0);
        let skirt_col = match cfg.material_mode {
            TerrainMaterialMode::AutoBiome => biome_vertex_color(cfg.biome_theme, 0.15, 0.85),
            _ => [0.75, 0.75, 0.75, 1.0],
        };

        let mut add_skirt_edge = |edge_indices: Vec<usize>, out_normal: [f32; 3]| {
            let needs_skirt = edge_indices
                .iter()
                .any(|&idx| (heights[idx] - skirt_base_y).abs() > 0.03);
            if !needs_skirt {
                return;
            }
            let base_v = positions.len() as u32;
            for (k, &idx) in edge_indices.iter().enumerate() {
                let top_p = positions[idx];
                let u_t = k as f32 / (edge_indices.len() - 1).max(1) as f32;
                positions.push(top_p);
                normals.push(out_normal);
                uvs.push([u_t, 0.0]);
                colors.push(colors[idx]);

                positions.push([top_p[0], skirt_base_y, top_p[2]]);
                normals.push(out_normal);
                uvs.push([u_t, 1.0]);
                colors.push(skirt_col);
            }
            for k in 0..(edge_indices.len() - 1) {
                let i0 = base_v + (k as u32) * 2;
                let i1 = i0 + 1;
                let i2 = i0 + 2;
                let i3 = i0 + 3;
                indices.extend_from_slice(&[i0, i1, i2, i2, i1, i3]);
            }
        };

        // North edge (iz = 0, facing -Z): traverse right-to-left so outward normal is -Z
        add_skirt_edge((0..side).rev().collect(), [0.0, 0.0, -1.0]);
        // South edge (iz = res, facing +Z): traverse left-to-right
        add_skirt_edge((0..side).map(|ix| res * side + ix).collect(), [0.0, 0.0, 1.0]);
        // West edge (ix = 0, facing -X): traverse north-to-south
        add_skirt_edge((0..side).map(|iz| iz * side).collect(), [-1.0, 0.0, 0.0]);
        // East edge (ix = res, facing +X): traverse south-to-north
        add_skirt_edge(
            (0..side).rev().map(|iz| iz * side + res).collect(),
            [1.0, 0.0, 0.0],
        );
    }

    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uvs);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colors);
    mesh.insert_indices(Indices::U32(indices));
    (mesh, heights)
}

pub fn build_terrain_material(
    cfg: &TerrainConfig,
    tex_cache: &mut BasicMeshTextureCache,
    asset_server: &AssetServer,
    assets_root: &std::path::Path,
    available_paths: &std::collections::HashSet<String>,
) -> StandardMaterial {
    let roughness = cfg.surface_roughness.clamp(0.05, 1.0);
    let metallic = cfg.metallic.clamp(0.0, 1.0);
    match cfg.material_mode {
        TerrainMaterialMode::AutoBiome => StandardMaterial {
            base_color: Color::WHITE,
            perceptual_roughness: roughness,
            metallic,
            reflectance: 0.22,
            ..default()
        },
        TerrainMaterialMode::SolidColor => {
            let [r, g, b, a] = cfg.color_rgba;
            let alpha = a as f32 / 255.0;
            StandardMaterial {
                base_color: Color::srgba(
                    r as f32 / 255.0,
                    g as f32 / 255.0,
                    b as f32 / 255.0,
                    alpha,
                ),
                perceptual_roughness: roughness,
                metallic,
                alpha_mode: if a < 252 {
                    AlphaMode::Blend
                } else {
                    AlphaMode::Opaque
                },
                ..default()
            }
        }
        TerrainMaterialMode::ImageTexture => {
            let [r, g, b, a] = cfg.texture_tint;
            let tint = Color::srgba(
                r as f32 / 255.0,
                g as f32 / 255.0,
                b as f32 / 255.0,
                a as f32 / 255.0,
            );
            let tex = cfg.texture_rel_path.as_deref().and_then(|rel| {
                tex_cache.get_or_load(rel, asset_server, assets_root, available_paths)
            });
            StandardMaterial {
                base_color: tint,
                base_color_texture: tex,
                uv_transform: Affine2::from_scale(Vec2::new(
                    cfg.uv_scale_x.clamp(0.1, 64.0),
                    cfg.uv_scale_y.clamp(0.1, 64.0),
                )),
                perceptual_roughness: roughness,
                metallic,
                alpha_mode: if a < 252 {
                    AlphaMode::Blend
                } else {
                    AlphaMode::Opaque
                },
                ..default()
            }
        }
    }
}

// ============================================================================
// Fast Cached Heightfield Queries & Raycast (O(1) Bilinear Sampling)
// ============================================================================

#[derive(Clone)]
pub struct CachedTerrainEntry {
    pub id: Uuid,
    pub visible: bool,
    pub width_m: f32,
    pub depth_m: f32,
    pub res: usize,
    pub heights: Vec<f32>,
    pub world_origin: Vec3,
    pub rot_y_rad: f32,
    pub scale: Vec3,
    pub min_y: f32,
    pub max_y: f32,
}

impl CachedTerrainEntry {
    /// Converts a world `(x, z)` coordinate into terrain-local `(lx, lz)`.
    #[inline]
    pub fn world_xz_to_local(&self, wx: f32, wz: f32) -> (f32, f32) {
        let dx = wx - self.world_origin.x;
        let dz = wz - self.world_origin.z;
        // Inverse Y rotation: Marker rotates by +rot_y around +Y
        let (s, c) = self.rot_y_rad.sin_cos();
        let rx = dx * c - dz * s;
        let rz = dx * s + dz * c;
        let sx = self.scale.x.abs().max(1e-4);
        let sz = self.scale.z.abs().max(1e-4);
        (rx / sx, rz / sz)
    }

    #[inline]
    pub fn local_xz_to_world(&self, lx: f32, ly: f32, lz: f32) -> Vec3 {
        let sx = lx * self.scale.x;
        let sy = ly * self.scale.y;
        let sz = lz * self.scale.z;
        let (s, c) = self.rot_y_rad.sin_cos();
        let wx = self.world_origin.x + sx * c + sz * s;
        let wy = self.world_origin.y + sy;
        let wz = self.world_origin.z - sx * s + sz * c;
        Vec3::new(wx, wy, wz)
    }

    /// Bilinearly samples the terrain surface world Y height at `(wx, wz)`.
    /// Returns `None` if `(wx, wz)` lies outside this terrain's horizontal bounds.
    pub fn sample_world_y(&self, wx: f32, wz: f32) -> Option<f32> {
        let (lx, lz) = self.world_xz_to_local(wx, wz);
        let local_y = self.sample_local_y(lx, lz)?;
        Some(self.world_origin.y + local_y * self.scale.y)
    }

    /// Bilinearly samples local height `y` at terrain-local `(lx, lz)`.
    pub fn sample_local_y(&self, lx: f32, lz: f32) -> Option<f32> {
        let half_w = self.width_m * 0.5;
        let half_d = self.depth_m * 0.5;
        if lx < -half_w || lx > half_w || lz < -half_d || lz > half_d {
            return None;
        }
        let u = ((lx + half_w) / self.width_m).clamp(0.0, 1.0);
        let v = ((lz + half_d) / self.depth_m).clamp(0.0, 1.0);
        let side = self.res + 1;
        if self.heights.len() != side * side {
            return None;
        }

        let fx = u * self.res as f32;
        let fz = v * self.res as f32;
        let x0 = (fx.floor() as usize).min(self.res);
        let x1 = (x0 + 1).min(self.res);
        let z0 = (fz.floor() as usize).min(self.res);
        let z1 = (z0 + 1).min(self.res);
        let tx = fx - x0 as f32;
        let tz = fz - z0 as f32;

        let h00 = self.heights[z0 * side + x0];
        let h10 = self.heights[z0 * side + x1];
        let h01 = self.heights[z1 * side + x0];
        let h11 = self.heights[z1 * side + x1];

        let hx0 = h00 + (h10 - h00) * tx;
        let hx1 = h01 + (h11 - h01) * tx;
        Some(hx0 + (hx1 - hx0) * tz)
    }

    /// Finds the highest summit vertex `(lx, ly, lz)` in terrain-local space.
    /// Useful for auto-detecting a volcano crater position on any Terrain 3D preset or sculpted peak.
    pub fn find_peak_local(&self) -> (f32, f32, f32) {
        let side = self.res + 1;
        if self.heights.len() != side * side || self.res == 0 {
            return (0.0, 0.0, 0.0);
        }
        let half_w = self.width_m * 0.5;
        let half_d = self.depth_m * 0.5;
        let mut best_y = f32::NEG_INFINITY;
        let mut best_x = 0.0_f32;
        let mut best_z = 0.0_f32;
        for iz in 0..side {
            let v = iz as f32 / self.res as f32;
            let lz = -half_d + v * self.depth_m;
            for ix in 0..side {
                let h = self.heights[iz * side + ix];
                if h > best_y {
                    best_y = h;
                    let u = ix as f32 / self.res as f32;
                    best_x = -half_w + u * self.width_m;
                    best_z = lz;
                }
            }
        }
        if !best_y.is_finite() {
            (0.0, 0.0, 0.0)
        } else {
            (best_x, best_y, best_z)
        }
    }

    /// Intersects a world-space ray with this terrain's exact bilinear heightfield.
    /// Returns `(t, hit_world_pos)` of the closest surface hit.
    pub fn raycast(&self, ray: Ray3d) -> Option<(f32, Vec3)> {
        let half_w = self.width_m * 0.5;
        let half_d = self.depth_m * 0.5;

        // Transform ray into terrain local space
        let o_dx = ray.origin.x - self.world_origin.x;
        let o_dz = ray.origin.z - self.world_origin.z;
        let (s, c) = self.rot_y_rad.sin_cos();
        let sx = self.scale.x.abs().max(1e-4);
        let sy = self.scale.y.abs().max(1e-4);
        let sz = self.scale.z.abs().max(1e-4);

        let local_o = Vec3::new(
            (o_dx * c - o_dz * s) / sx,
            (ray.origin.y - self.world_origin.y) / sy,
            (o_dx * s + o_dz * c) / sz,
        );
        let rd = ray.direction.as_vec3();
        let local_d = Vec3::new(
            (rd.x * c - rd.z * s) / sx,
            rd.y / sy,
            (rd.x * s + rd.z * c) / sz,
        );

        // Slab test against terrain local AABB
        let bmin = Vec3::new(-half_w, self.min_y - 1.0, -half_d);
        let bmax = Vec3::new(half_w, self.max_y + 1.0, half_d);
        let mut t_min = 0.0_f32;
        let mut t_max = 1e6_f32;
        for axis in 0..3 {
            let o = local_o[axis];
            let d = local_d[axis];
            if d.abs() < 1e-7 {
                if o < bmin[axis] || o > bmax[axis] {
                    return None;
                }
            } else {
                let inv = 1.0 / d;
                let mut t1 = (bmin[axis] - o) * inv;
                let mut t2 = (bmax[axis] - o) * inv;
                if t1 > t2 {
                    std::mem::swap(&mut t1, &mut t2);
                }
                t_min = t_min.max(t1);
                t_max = t_max.min(t2);
                if t_min > t_max {
                    return None;
                }
            }
        }

        // March along [t_min, t_max] with fine step size + binary refinement on crossing
        let span = (t_max - t_min).max(1e-4);
        let cell_size = (self.width_m / self.res as f32)
            .min(self.depth_m / self.res as f32)
            .max(0.25);
        let steps = ((span / (cell_size * 0.45)).ceil() as usize).clamp(48, 320);
        let dt = span / steps as f32;

        let mut prev_t = t_min;
        let mut prev_diff: Option<f32> = None;

        for i in 0..=steps {
            let t = t_min + dt * i as f32;
            let p = local_o + local_d * t;
            let Some(h) = self.sample_local_y(p.x, p.z) else {
                prev_t = t;
                prev_diff = None;
                continue;
            };
            let diff = p.y - h;
            if diff <= 0.0 {
                if prev_diff.is_some_and(|pd| pd >= 0.0) {
                    // Binary search refinement between [prev_t, t]
                    let mut lo = prev_t;
                    let mut hi = t;
                    for _ in 0..10 {
                        let mid = 0.5 * (lo + hi);
                        let mp = local_o + local_d * mid;
                        if let Some(mh) = self.sample_local_y(mp.x, mp.z) {
                            if mp.y - mh > 0.0 {
                                lo = mid;
                            } else {
                                hi = mid;
                            }
                        } else {
                            lo = mid;
                        }
                    }
                    let hit_t = 0.5 * (lo + hi);
                    let hp = local_o + local_d * hit_t;
                    let wy = self
                        .sample_local_y(hp.x, hp.z)
                        .unwrap_or(hp.y);
                    let world_hit = self.local_xz_to_world(hp.x, wy, hp.z);
                    return Some((hit_t, world_hit));
                } else if i == 0 {
                    let world_hit = self.local_xz_to_world(p.x, h, p.z);
                    return Some((t, world_hit));
                }
            }
            prev_t = t;
            prev_diff = Some(diff);
        }
        None
    }
}

#[derive(Resource, Default)]
pub struct TerrainHeightCache {
    pub entries: HashMap<Uuid, CachedTerrainEntry>,
}

impl TerrainHeightCache {
    pub fn upsert_from_marker(
        &mut self,
        marker: &Marker,
        anchor: &GeoAnchor,
        cfg: &TerrainConfig,
        heights: Vec<f32>,
        visible: bool,
    ) {
        let origin = Vec3::from_array(anchor.lng_lat_alt_to_local(
            marker.lng,
            marker.lat,
            marker.altitude,
        ));
        let mut min_y = 0.0_f32;
        let mut max_y = 0.0_f32;
        for &h in &heights {
            min_y = min_y.min(h);
            max_y = max_y.max(h);
        }
        self.entries.insert(
            marker.id,
            CachedTerrainEntry {
                id: marker.id,
                visible,
                width_m: cfg.width_m.clamp(5.0, 2000.0),
                depth_m: cfg.depth_m.clamp(5.0, 2000.0),
                res: cfg.clamped_res() as usize,
                heights,
                world_origin: origin,
                rot_y_rad: (marker.rot_y as f32).to_radians(),
                scale: Vec3::new(
                    marker.scale_x as f32,
                    marker.scale_y as f32,
                    marker.scale_z as f32,
                ),
                min_y,
                max_y,
            },
        );
    }

    pub fn update_transform(&mut self, marker: &Marker, anchor: &GeoAnchor, visible: bool) {
        if let Some(entry) = self.entries.get_mut(&marker.id) {
            entry.visible = visible;
            entry.world_origin = Vec3::from_array(anchor.lng_lat_alt_to_local(
                marker.lng,
                marker.lat,
                marker.altitude,
            ));
            entry.rot_y_rad = (marker.rot_y as f32).to_radians();
            entry.scale = Vec3::new(
                marker.scale_x as f32,
                marker.scale_y as f32,
                marker.scale_z as f32,
            );
        }
    }

    pub fn retain_ids(&mut self, alive: &std::collections::HashSet<Uuid>) {
        self.entries.retain(|id, _| alive.contains(id));
    }

    /// Samples the highest visible terrain surface Y (in meters) at world `(wx, wz)`.
    pub fn sample_height_at_world_xz(&self, wx: f32, wz: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        for entry in self.entries.values() {
            if !entry.visible {
                continue;
            }
            if let Some(y) = entry.sample_world_y(wx, wz) {
                best = Some(best.map_or(y, |prev| prev.max(y)));
            }
        }
        best
    }

    /// Samples the highest visible terrain surface height (altitude in meters) at `(lng, lat)`.
    pub fn sample_height_at_lnglat(&self, anchor: &GeoAnchor, lng: f64, lat: f64) -> Option<f64> {
        if self.entries.is_empty() {
            return None;
        }
        let loc = anchor.lng_lat_alt_to_local(lng, lat, 0.0);
        self.sample_height_at_world_xz(loc[0], loc[2])
            .map(|y| y as f64)
    }

    /// Raycasts against a specific terrain marker (used by the 3D Sculpt Brush).
    pub fn raycast_terrain(&self, id: Uuid, ray: Ray3d) -> Option<Vec3> {
        let entry = self.entries.get(&id)?;
        if !entry.visible {
            return None;
        }
        entry.raycast(ray).map(|(_, p)| p)
    }

    /// Raycasts against all visible terrains and returns the closest hit point.
    pub fn raycast_any(&self, ray: Ray3d) -> Option<(Uuid, Vec3)> {
        let mut best: Option<(f32, Uuid, Vec3)> = None;
        for entry in self.entries.values() {
            if !entry.visible {
                continue;
            }
            if let Some((t, pos)) = entry.raycast(ray)
                && best.is_none_or(|(bt, _, _)| t < bt)
            {
                best = Some((t, entry.id, pos));
            }
        }
        best.map(|(_, id, pos)| (id, pos))
    }
}

/// Applies terrain elevation to a ground-or-aerial altitude:
/// - Ground objects/routes (`base_alt ≈ 0`) hug peaks AND valleys cleanly.
/// - Elevated objects/aircraft (`base_alt > 0.1`) keep their altitude and never clip beneath peaks.
#[inline]
pub fn apply_terrain_elevation(base_alt: f64, terrain_h: Option<f64>) -> f64 {
    match terrain_h {
        Some(th) if base_alt.abs() <= 0.1 => th,
        Some(th) => base_alt.max(th),
        None => base_alt,
    }
}

/// One-shot terrain height lookup directly from `state.markers` (used on marker spawn / Inspector snap).
/// For per-frame hot paths (playback, RTS, gizmo drag), use `TerrainHeightCache` instead.
pub fn sample_terrain_height_from_markers(
    markers: &[Marker],
    hidden_ids: &std::collections::HashSet<Uuid>,
    anchor: &GeoAnchor,
    lng: f64,
    lat: f64,
) -> Option<f64> {
    let loc = anchor.lng_lat_alt_to_local(lng, lat, 0.0);
    let wx = loc[0];
    let wz = loc[2];
    let mut best: Option<f32> = None;

    for m in markers {
        if !m.is_spawn || hidden_ids.contains(&m.id) || !is_terrain_marker(m) {
            continue;
        }
        let Some(cfg) = parse_terrain_config(m) else {
            continue;
        };
        let origin = Vec3::from_array(anchor.lng_lat_alt_to_local(m.lng, m.lat, m.altitude));
        let rot_y_rad = (m.rot_y as f32).to_radians();
        let (s, c) = rot_y_rad.sin_cos();
        let dx = wx - origin.x;
        let dz = wz - origin.z;
        let rx = dx * c - dz * s;
        let rz = dx * s + dz * c;
        let sx = (m.scale_x as f32).abs().max(1e-4);
        let sz = (m.scale_z as f32).abs().max(1e-4);
        let lx = rx / sx;
        let lz = rz / sz;
        let w = cfg.width_m.clamp(5.0, 2000.0);
        let d = cfg.depth_m.clamp(5.0, 2000.0);
        let half_w = w * 0.5;
        let half_d = d * 0.5;
        if lx < -half_w || lx > half_w || lz < -half_d || lz > half_d {
            continue;
        }
        let u = ((lx + half_w) / w).clamp(0.0, 1.0);
        let v = ((lz + half_d) / d).clamp(0.0, 1.0);
        let res = cfg.clamped_res() as usize;
        let side = res + 1;
        let local_y = if cfg.sculpt_offsets.len() == side * side {
            let fx = u * res as f32;
            let fz = v * res as f32;
            let x0 = (fx.floor() as usize).min(res);
            let x1 = (x0 + 1).min(res);
            let z0 = (fz.floor() as usize).min(res);
            let z1 = (z0 + 1).min(res);
            let tx = fx - x0 as f32;
            let tz = fz - z0 as f32;
            let sample = |ix: usize, iz: usize| {
                let bu = ix as f32 / res as f32;
                let bv = iz as f32 / res as f32;
                evaluate_preset_height(&cfg, bu, bv) + cfg.sculpt_offsets[iz * side + ix]
            };
            let h00 = sample(x0, z0);
            let h10 = sample(x1, z0);
            let h01 = sample(x0, z1);
            let h11 = sample(x1, z1);
            let hx0 = h00 + (h10 - h00) * tx;
            let hx1 = h01 + (h11 - h01) * tx;
            hx0 + (hx1 - hx0) * tz
        } else {
            evaluate_preset_height(&cfg, u, v)
        };
        let wy = origin.y + local_y * (m.scale_y as f32);
        best = Some(best.map_or(wy, |prev| prev.max(wy)));
    }
    best.map(|y| (y as f64 * 100.0).round() / 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_terrain_presets_generate_valid_watertight_meshes() {
        for &preset in TerrainPreset::ALL {
            let cfg = TerrainConfig::default_for(preset);
            let (mesh, heights) = build_terrain_mesh(&cfg);
            let side = cfg.vertex_count_1d();
            assert_eq!(heights.len(), side * side);
            assert!(mesh.attribute(Mesh::ATTRIBUTE_POSITION).is_some());
            assert!(mesh.attribute(Mesh::ATTRIBUTE_NORMAL).is_some());
            assert!(mesh.attribute(Mesh::ATTRIBUTE_UV_0).is_some());
            assert!(mesh.attribute(Mesh::ATTRIBUTE_COLOR).is_some());
            assert!(mesh.indices().is_some());
        }
    }

    #[test]
    fn mountain_preset_is_highest_near_center_and_blends_to_zero_at_edges() {
        let cfg = TerrainConfig::default_for(TerrainPreset::Mountain);
        let center_h = evaluate_preset_height(&cfg, 0.5, 0.5);
        let corner_h = evaluate_preset_height(&cfg, 0.0, 0.0);
        assert!(center_h > cfg.max_height_m * 0.45, "center={center_h}");
        assert!(corner_h.abs() < 1e-3, "corner={corner_h}");
    }

    #[test]
    fn slope_preset_rises_monotonically_from_low_to_high_side() {
        let mut cfg = TerrainConfig::default_for(TerrainPreset::Slope);
        cfg.roughness_noise = 0.0;
        let h_start = evaluate_preset_height(&cfg, 0.5, 0.05);
        let h_mid = evaluate_preset_height(&cfg, 0.5, 0.5);
        let h_end = evaluate_preset_height(&cfg, 0.5, 0.95);
        assert!(h_start < h_mid && h_mid < h_end);
    }

    #[test]
    fn bilinear_sampling_and_raycast_hit_mountain_surface() {
        let cfg = TerrainConfig::default_for(TerrainPreset::Mountain);
        let (_, heights) = build_terrain_mesh(&cfg);
        let entry = CachedTerrainEntry {
            id: Uuid::new_v4(),
            visible: true,
            width_m: cfg.width_m,
            depth_m: cfg.depth_m,
            res: cfg.clamped_res() as usize,
            heights,
            world_origin: Vec3::ZERO,
            rot_y_rad: 0.0,
            scale: Vec3::ONE,
            min_y: 0.0,
            max_y: cfg.max_height_m * 1.2,
        };
        let center_y = entry.sample_world_y(0.0, 0.0).expect("center sample");
        assert!(center_y > 10.0);
        let ray = Ray3d::new(Vec3::new(0.0, 200.0, 0.0), Dir3::NEG_Y);
        let (_, hit) = entry.raycast(ray).expect("downward ray hit");
        assert!((hit.y - center_y).abs() < 0.05, "hit.y={} center_y={}", hit.y, center_y);
    }

    #[test]
    fn resample_grid_preserves_center_peak_height() {
        let mut cfg = TerrainConfig::default_for(TerrainPreset::Free);
        cfg.resolution = 32;
        cfg.ensure_sculpt_buffer();
        let mid = 16 * 33 + 16;
        cfg.sculpt_offsets[mid] = 15.0;
        cfg.set_resolution_preserving_sculpt(64);
        assert_eq!(cfg.sculpt_offsets.len(), 65 * 65);
        let new_mid = 32 * 65 + 32;
        assert!((cfg.sculpt_offsets[new_mid] - 15.0).abs() < 0.01);
    }
}
