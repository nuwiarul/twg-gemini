use bevy_egui::egui;
use twg_shared::models::{Marker, MediaAssetType};

use crate::{
    scene::{
        media_preview::MediaPreviewPlayer,
        terrain::{
            TerrainBiomeTheme, TerrainMaterialMode, TerrainPreset, TerrainSlopeProfile,
            parse_terrain_config, write_terrain_config,
        },
        terrain_sculpt::{TerrainBrushKind, TerrainSculptState},
    },
    state::AppState,
    ui::spinner::{SpinnerConfig, numeric_spinner, numeric_spinner_w},
};

fn terrain_card(
    ui: &mut egui::Ui,
    title: &str,
    default_open: bool,
    body: impl FnOnce(&mut egui::Ui),
) {
    egui::Frame::new()
        .fill(egui::Color32::from_rgb(20, 29, 44))
        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(38, 56, 78)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.visuals_mut().indent_has_left_vline = false;
            ui.spacing_mut().indent = 6.0;
            egui::CollapsingHeader::new(
                egui::RichText::new(title)
                    .size(12.0)
                    .strong()
                    .color(egui::Color32::from_rgb(167, 243, 208)),
            )
            .default_open(default_open)
            .show(ui, body);
        });
    ui.add_space(6.0);
}

#[allow(clippy::too_many_arguments)]
pub fn draw_terrain_inspector_cards(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut AppState,
    m: &mut Marker,
    editable: bool,
    terrain_sculpt: &mut TerrainSculptState,
    media_player: &mut MediaPreviewPlayer,
) {
    let Some(mut cfg) = parse_terrain_config(m) else {
        return;
    };
    let mut changed = false;

    // 1. Preset, Dimensi & Resolusi
    terrain_card(ui, "Terrain 3D — Preset & Dimensi", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Preset:")
                        .size(11.0)
                        .color(egui::Color32::LIGHT_GRAY),
                );
                egui::ComboBox::from_id_salt(("terrain_preset_combo", m.id))
                    .selected_text(cfg.preset.label())
                    .width((ui.available_width() - 4.0).max(120.0))
                    .show_ui(ui, |ui| {
                        for &preset in TerrainPreset::ALL {
                            if ui
                                .selectable_value(&mut cfg.preset, preset, preset.label())
                                .changed()
                            {
                                let defaults = crate::scene::terrain::TerrainConfig::default_for(preset);
                                cfg.roughness_noise = defaults.roughness_noise;
                                cfg.sharpness = defaults.sharpness;
                                cfg.edge_falloff = defaults.edge_falloff;
                                cfg.slope_profile = defaults.slope_profile;
                                changed = true;
                            }
                        }
                    });
            });

            ui.label(
                egui::RichText::new(cfg.preset.subtitle())
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(6.0);

            // Width X & Depth Z
            ui.columns(2, |cols| {
                let mut w = cfg.width_m as f64;
                cols[0].label(
                    egui::RichText::new("Lebar X (m)")
                        .size(10.5)
                        .color(egui::Color32::LIGHT_GRAY),
                );
                if numeric_spinner(
                    &mut cols[0],
                    ("terrain_w", m.id),
                    &mut w,
                    SpinnerConfig {
                        min: 10.0,
                        max: 2000.0,
                        step: 10.0,
                        drag_speed: 1.0,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                ) {
                    cfg.width_m = w as f32;
                    changed = true;
                }

                let mut d = cfg.depth_m as f64;
                cols[1].label(
                    egui::RichText::new("Panjang Z (m)")
                        .size(10.5)
                        .color(egui::Color32::LIGHT_GRAY),
                );
                if numeric_spinner(
                    &mut cols[1],
                    ("terrain_d", m.id),
                    &mut d,
                    SpinnerConfig {
                        min: 10.0,
                        max: 2000.0,
                        step: 10.0,
                        drag_speed: 1.0,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                ) {
                    cfg.depth_m = d as f32;
                    changed = true;
                }
            });

            ui.add_space(4.0);
            let mut h_max = cfg.max_height_m as f64;
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Tinggi Maks:")
                        .size(10.5)
                        .color(egui::Color32::LIGHT_GRAY),
                );
                if numeric_spinner(
                    ui,
                    ("terrain_max_h", m.id),
                    &mut h_max,
                    SpinnerConfig {
                        min: 1.0,
                        max: 600.0,
                        step: 2.0,
                        drag_speed: 0.5,
                        decimals: 1,
                        suffix: " m",
                        wrap_around: false,
                    },
                ) {
                    cfg.max_height_m = h_max as f32;
                    changed = true;
                }
            });

            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Resolusi Grid (Detail Kontur):")
                    .size(10.5)
                    .color(egui::Color32::LIGHT_GRAY),
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (res_val, lbl) in [(32, "32"), (48, "48"), (64, "64"), (96, "96")] {
                    let active = cfg.clamped_res() == res_val;
                    if ui
                        .selectable_label(active, lbl)
                        .on_hover_text(format!("Grid {res_val}×{res_val} segmen"))
                        .clicked()
                        && !active
                    {
                        cfg.set_resolution_preserving_sculpt(res_val);
                        changed = true;
                    }
                }
            });

            ui.add_space(4.0);
            if ui
                .checkbox(&mut cfg.skirt_enabled, "Skirt Tepi (Tutup sisi bawah)")
                .on_hover_text("Menutup dinding sisi bawah tepi terrain hingga ke dasar peta")
                .changed()
            {
                changed = true;
            }
        });
    });

    // 2. Parameter Bentuk (untuk semua preset non-Bebas)
    if cfg.preset != TerrainPreset::Free {
        terrain_card(ui, "Bentuk & Kontur (Parametrik)", true, |ui| {
            ui.add_enabled_ui(editable, |ui| {
                // Seed + Acak button (reserve explicit width for Acak so row never overflows panel!)
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Seed:")
                            .size(10.5)
                            .color(egui::Color32::LIGHT_GRAY),
                    );
                    let mut seed_f = cfg.seed as f64;
                    let spin_w = (ui.available_width() - 56.0).max(76.0);
                    if numeric_spinner_w(
                        ui,
                        ("terrain_seed", m.id),
                        &mut seed_f,
                        spin_w,
                        SpinnerConfig {
                            min: 0.0,
                            max: 999_999.0,
                            step: 1.0,
                            drag_speed: 1.0,
                            decimals: 0,
                            suffix: "",
                            wrap_around: false,
                        },
                    ) {
                        cfg.seed = seed_f.max(0.0) as u32;
                        changed = true;
                    }
                    if ui
                        .add(egui::Button::new("Acak").min_size(egui::vec2(46.0, 22.0)))
                        .on_hover_text("Hasilkan variasi kontur baru secara acak")
                        .clicked()
                    {
                        let t_bits = (ctx.input(|i| i.time) * 10_000.0) as u32;
                        cfg.seed = cfg
                            .seed
                            .wrapping_mul(1_664_525)
                            .wrapping_add(1_013_904_223 ^ t_bits)
                            % 99_999;
                        changed = true;
                    }
                });

                if cfg.preset == TerrainPreset::Slope {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Profil Lereng:")
                                .size(10.5)
                                .color(egui::Color32::LIGHT_GRAY),
                        );
                        egui::ComboBox::from_id_salt(("terrain_slope_prof", m.id))
                            .selected_text(cfg.slope_profile.label())
                            .width((ui.available_width() - 4.0).max(96.0))
                            .show_ui(ui, |ui| {
                                for &prof in TerrainSlopeProfile::ALL {
                                    if ui
                                        .selectable_value(
                                            &mut cfg.slope_profile,
                                            prof,
                                            prof.label(),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                    });
                }

                ui.add_space(4.0);
                ui.spacing_mut().slider_width = (ui.available_width() - 140.0).clamp(64.0, 140.0);
                if ui
                    .add(
                        egui::Slider::new(&mut cfg.roughness_noise, 0.0..=1.0)
                            .text("Detail / Noise")
                            .fixed_decimals(2),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .add(
                        egui::Slider::new(&mut cfg.sharpness, 0.3..=3.0)
                            .text("Ketajaman")
                            .fixed_decimals(2),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .add(
                        egui::Slider::new(&mut cfg.edge_falloff, 0.0..=0.45)
                            .text("Haluskan Tepi")
                            .fixed_decimals(2),
                    )
                    .on_hover_text("Melandaikan pinggiran terrain ke 0m agar menyatu mulus ke peta")
                    .changed()
                {
                    changed = true;
                }
            });
        });
    }

    // 3. Alat Pahat 3D (Sculpt Brush langsung di Viewport!)
    let is_sculpting = terrain_sculpt.is_active_for(m.id);
    terrain_card(ui, "Pahat Terrain 3D (Sculpt Brush)", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            let is_mobile = crate::platform::IS_MOBILE;
            let toggle_btn = egui::Button::new(
                egui::RichText::new(if is_sculpting {
                    if is_mobile {
                        "Selesai Pahat Terrain"
                    } else {
                        "Selesai Pahat Terrain (Esc)"
                    }
                } else {
                    "Mulai Pahat Terrain 3D"
                })
                .size(11.5)
                .strong()
                .color(egui::Color32::WHITE),
            )
            .fill(if is_sculpting {
                egui::Color32::from_rgb(185, 28, 28)
            } else {
                egui::Color32::from_rgb(5, 150, 105)
            })
            .min_size(egui::vec2(ui.available_width(), 28.0));

            if ui
                .add(toggle_btn)
                .on_hover_text(
                    "Aktifkan kuas pahat 3D langsung di permukaan terrain:\n• 1 Jari / Drag Kiri: Pahat kontur\n• Shift / Tombol Balik: Balik Naik/Turun\n• [ / ] atau - / +: Ubah radius kuas\n• Ctrl+Z / Tombol Undo: Undo",
                )
                .clicked()
            {
                if is_sculpting {
                    terrain_sculpt.stop();
                    state.status_banner = Some("Keluar dari Mode Pahat Terrain.".into());
                } else {
                    terrain_sculpt.active_terrain_id = Some(m.id);
                    terrain_sculpt.touch_pan_mode = false;
                    state.status_banner = Some(if is_mobile {
                        "Mode Pahat Terrain aktif! Gosok terrain 1 jari untuk memahat, gunakan toolbar atas untuk Balik / Geser / Undo / Selesai."
                            .into()
                    } else {
                        "Mode Pahat Terrain aktif! Drag Kiri di permukaan terrain untuk memahat, Esc selesai."
                            .into()
                    });
                }
            }

            if is_sculpting {
                ui.add_space(5.0);
                ui.columns(2, |cols| {
                    let can_invert = matches!(
                        terrain_sculpt.brush,
                        TerrainBrushKind::Raise | TerrainBrushKind::Lower
                    );
                    let inv_btn = egui::Button::new(
                        egui::RichText::new(if terrain_sculpt.invert_brush && can_invert {
                            "Balik Arah: ON"
                        } else {
                            "Balik Arah"
                        })
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::WHITE),
                    )
                    .fill(if terrain_sculpt.invert_brush && can_invert {
                        egui::Color32::from_rgb(190, 24, 93)
                    } else {
                        egui::Color32::from_rgb(38, 49, 71)
                    })
                    .min_size(egui::vec2(cols[0].available_width(), 24.0));
                    if cols[0]
                        .add_enabled(can_invert, inv_btn)
                        .on_hover_text("Balik arah Naik <-> Turun tanpa menekan Shift")
                        .clicked()
                    {
                        terrain_sculpt.invert_brush = !terrain_sculpt.invert_brush;
                    }

                    let pan_btn = egui::Button::new(
                        egui::RichText::new(if terrain_sculpt.touch_pan_mode {
                            "1-Jari: Geser"
                        } else {
                            "1-Jari: Pahat"
                        })
                        .size(10.5)
                        .strong()
                        .color(egui::Color32::WHITE),
                    )
                    .fill(if terrain_sculpt.touch_pan_mode {
                        egui::Color32::from_rgb(2, 132, 199)
                    } else {
                        egui::Color32::from_rgb(5, 150, 105)
                    })
                    .min_size(egui::vec2(cols[1].available_width(), 24.0));
                    if cols[1]
                        .add(pan_btn)
                        .on_hover_text("Ganti fungsi drag 1 jari antara Pahat Terrain dan Geser Peta")
                        .clicked()
                    {
                        terrain_sculpt.touch_pan_mode = !terrain_sculpt.touch_pan_mode;
                        terrain_sculpt.touch_active_id = None;
                    }
                });
            }

            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Mode Kuas (Brush):")
                    .size(10.5)
                    .color(egui::Color32::LIGHT_GRAY),
            );
            ui.columns(2, |cols| {
                for (idx, &brush) in TerrainBrushKind::ALL.iter().enumerate() {
                    let col_ui = &mut cols[idx % 2];
                    let active = terrain_sculpt.brush == brush;
                    let btn = egui::Button::new(
                        egui::RichText::new(brush.label())
                            .size(10.5)
                            .strong()
                            .color(if active {
                                egui::Color32::WHITE
                            } else {
                                egui::Color32::from_rgb(203, 213, 225)
                            }),
                    )
                    .fill(if active {
                        egui::Color32::from_rgb(14, 116, 144)
                    } else {
                        egui::Color32::from_rgb(28, 39, 58)
                    })
                    .min_size(egui::vec2(col_ui.available_width(), 24.0));
                    if col_ui
                        .add(btn)
                        .on_hover_text(brush.hint())
                        .clicked()
                    {
                        terrain_sculpt.brush = brush;
                    }
                    col_ui.add_space(3.0);
                }
            });

            ui.label(
                egui::RichText::new(terrain_sculpt.brush.hint())
                    .size(9.5)
                    .color(egui::Color32::from_rgb(148, 163, 184)),
            );
            ui.add_space(4.0);

            ui.spacing_mut().slider_width = (ui.available_width() - 132.0).clamp(64.0, 140.0);
            ui.add(
                egui::Slider::new(&mut terrain_sculpt.radius_m, 1.0..=150.0)
                    .text("Radius (m)")
                    .fixed_decimals(1),
            );
            ui.add(
                egui::Slider::new(&mut terrain_sculpt.strength, 0.05..=1.0)
                    .text("Kekuatan")
                    .fixed_decimals(2),
            );
            ui.add(
                egui::Slider::new(&mut terrain_sculpt.falloff, 0.0..=1.0)
                    .text("Kelembutan")
                    .fixed_decimals(2),
            );

            if terrain_sculpt.brush == TerrainBrushKind::Flatten {
                ui.add_space(4.0);
                ui.checkbox(
                    &mut terrain_sculpt.flatten_use_custom,
                    "Tinggi target manual (m)",
                );
                if terrain_sculpt.flatten_use_custom {
                    let mut target_h = terrain_sculpt.flatten_custom_height_m as f64;
                    if numeric_spinner(
                        ui,
                        ("terrain_flat_h", m.id),
                        &mut target_h,
                        SpinnerConfig {
                            min: -50.0,
                            max: 500.0,
                            step: 1.0,
                            drag_speed: 0.25,
                            decimals: 1,
                            suffix: " m",
                            wrap_around: false,
                        },
                    ) {
                        terrain_sculpt.flatten_custom_height_m = target_h as f32;
                    }
                }
            }

            ui.add_space(6.0);
            ui.columns(2, |cols| {
                let can_undo = terrain_sculpt.can_undo_for(m.id);
                if cols[0]
                    .add_enabled(
                        can_undo,
                        egui::Button::new(if is_mobile { "Undo" } else { "Undo (Ctrl+Z)" })
                            .min_size(egui::vec2(cols[0].available_width(), 24.0)),
                    )
                    .clicked()
                {
                    if let Some(pos) = terrain_sculpt
                        .undo_stack
                        .iter()
                        .rposition(|(tid, _)| *tid == m.id)
                    {
                        let (_, prev_offsets) = terrain_sculpt.undo_stack.remove(pos);
                        cfg.sculpt_offsets = prev_offsets;
                        changed = true;
                        state.status_banner = Some("Undo 1 langkah pahat terrain.".into());
                    }
                }

                let has_sculpt = cfg.sculpt_offsets.iter().any(|v| v.abs() > 1e-4);
                if cols[1]
                    .add_enabled(
                        has_sculpt,
                        egui::Button::new("Reset Pahat")
                            .min_size(egui::vec2(cols[1].available_width(), 24.0)),
                    )
                    .on_hover_text("Hapus semua pahatan brush dan kembalikan ke bentuk preset dasar")
                    .clicked()
                {
                    terrain_sculpt.push_undo(m.id, cfg.sculpt_offsets.clone());
                    cfg.sculpt_offsets.clear();
                    changed = true;
                    state.status_banner = Some("Pahatan terrain direset ke bentuk preset.".into());
                }
            });
        });
    });

    // 4. Material & Tampilan Permukaan
    terrain_card(ui, "Material & Permukaan Terrain", true, |ui| {
        ui.add_enabled_ui(editable, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (mode, lbl) in [
                    (TerrainMaterialMode::AutoBiome, "Bioma"),
                    (TerrainMaterialMode::SolidColor, "Warna"),
                    (TerrainMaterialMode::ImageTexture, "Tekstur"),
                ] {
                    let active = cfg.material_mode == mode;
                    if ui
                        .selectable_label(active, lbl)
                        .on_hover_text(mode.label())
                        .clicked()
                        && !active
                    {
                        cfg.material_mode = mode;
                        changed = true;
                    }
                }
            });

            ui.add_space(6.0);

            match cfg.material_mode {
                TerrainMaterialMode::AutoBiome => {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Tema Bioma:")
                                .size(11.0)
                                .color(egui::Color32::LIGHT_GRAY),
                        );
                        egui::ComboBox::from_id_salt(("terrain_biome_combo", m.id))
                            .selected_text(cfg.biome_theme.label())
                            .width((ui.available_width() - 4.0).max(120.0))
                            .show_ui(ui, |ui| {
                                for &theme in TerrainBiomeTheme::ALL {
                                    if ui
                                        .selectable_value(&mut cfg.biome_theme, theme, theme.label())
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                    });
                    ui.label(
                        egui::RichText::new(
                            "Warna otomatis menyesuaikan ketinggian & kemiringan tebing.",
                        )
                        .size(9.5)
                        .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                }
                TerrainMaterialMode::SolidColor => {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Warna Permukaan:")
                                .size(11.0)
                                .color(egui::Color32::LIGHT_GRAY),
                        );
                        let [r, g, b, a] = cfg.color_rgba;
                        let mut c = egui::Color32::from_rgba_unmultiplied(r, g, b, a.max(20));
                        if egui::color_picker::color_edit_button_srgba(
                            ui,
                            &mut c,
                            egui::color_picker::Alpha::OnlyBlend,
                        )
                        .changed()
                        {
                            let [nr, ng, nb, na] = c.to_srgba_unmultiplied();
                            cfg.color_rgba = [nr, ng, nb, na.max(20)];
                            changed = true;
                        }
                    });
                }
                TerrainMaterialMode::ImageTexture => {
                    let textures: Vec<(uuid::Uuid, String, String)> = state
                        .media_assets
                        .iter()
                        .filter(|a| a.media_type == MediaAssetType::Texture)
                        .map(|a| {
                            let label = if a.operasi_id.is_some() {
                                format!("[Import] {}", a.name)
                            } else {
                                a.name.clone()
                            };
                            (a.id, label, a.active_file.rel_path.clone())
                        })
                        .collect();

                    if textures.is_empty() {
                        ui.colored_label(
                            egui::Color32::from_rgb(250, 204, 21),
                            "Belum ada Image Texture. Upload di Assets -> Texture atau tab Import.",
                        );
                    } else {
                        let selected_name = cfg
                            .texture_asset_id
                            .and_then(|tid| textures.iter().find(|(id, _, _)| *id == tid))
                            .or_else(|| {
                                cfg.texture_rel_path.as_deref().and_then(|rp| {
                                    textures.iter().find(|(_, _, rel)| rel == rp)
                                })
                            })
                            .map(|(_, name, _)| name.clone())
                            .unwrap_or_else(|| "(Pilih Image Texture)".to_string());

                        egui::ComboBox::from_id_salt(("terrain_tex_combo", m.id))
                            .selected_text(selected_name)
                            .width(ui.available_width())
                            .show_ui(ui, |ui| {
                                for (tid, tname, trel) in &textures {
                                    let sel = cfg.texture_asset_id == Some(*tid)
                                        || cfg.texture_rel_path.as_deref() == Some(trel.as_str());
                                    if ui.selectable_label(sel, tname).clicked() {
                                        cfg.texture_asset_id = Some(*tid);
                                        cfg.texture_rel_path = Some(trel.clone());
                                        changed = true;
                                    }
                                }
                            });

                        if let Some(rel) = cfg.texture_rel_path.clone()
                            && let Some(tex_id) = media_player
                                .ensure_image_texture(
                                    ctx,
                                    &state.assets_root,
                                    &rel,
                                    state.media_reload_nonce,
                                )
                                .map(|h| h.id())
                        {
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.image(egui::load::SizedTexture::new(
                                    tex_id,
                                    egui::vec2(48.0, 48.0),
                                ));
                                ui.vertical(|ui| {
                                    if ui
                                        .checkbox(
                                            &mut cfg.texture_blend_biome,
                                            "Padukan Shading Bioma",
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("Tint:")
                                                .size(10.5)
                                                .color(egui::Color32::LIGHT_GRAY),
                                        );
                                        let [tr, tg, tb, ta] = cfg.texture_tint;
                                        let mut tc = egui::Color32::from_rgba_unmultiplied(
                                            tr,
                                            tg,
                                            tb,
                                            ta.max(20),
                                        );
                                        if egui::color_picker::color_edit_button_srgba(
                                            ui,
                                            &mut tc,
                                            egui::color_picker::Alpha::OnlyBlend,
                                        )
                                        .changed()
                                        {
                                            let [nr, ng, nb, na] = tc.to_srgba_unmultiplied();
                                            cfg.texture_tint = [nr, ng, nb, na.max(20)];
                                            changed = true;
                                        }
                                    });
                                });
                            });
                        }

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("UV Tiling:")
                                    .size(10.5)
                                    .color(egui::Color32::LIGHT_GRAY),
                            );
                            let mut uv = cfg.uv_scale_x as f64;
                            if numeric_spinner(
                                ui,
                                ("terrain_uv", m.id),
                                &mut uv,
                                SpinnerConfig {
                                    min: 0.2,
                                    max: 64.0,
                                    step: 1.0,
                                    drag_speed: 0.2,
                                    decimals: 1,
                                    suffix: "x",
                                    wrap_around: false,
                                },
                            ) {
                                cfg.uv_scale_x = uv as f32;
                                cfg.uv_scale_y = uv as f32;
                                changed = true;
                            }
                        });
                    }
                }
            }

            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);
            ui.spacing_mut().slider_width = (ui.available_width() - 132.0).clamp(64.0, 140.0);
            if ui
                .add(
                    egui::Slider::new(&mut cfg.surface_roughness, 0.05..=1.0)
                        .text("Roughness")
                        .fixed_decimals(2),
                )
                .changed()
            {
                changed = true;
            }
            if ui
                .add(
                    egui::Slider::new(&mut cfg.metallic, 0.0..=1.0)
                        .text("Metallic")
                        .fixed_decimals(2),
                )
                .changed()
            {
                changed = true;
            }
        });
    });

    if changed && editable {
        write_terrain_config(m, &cfg);
    }
}
