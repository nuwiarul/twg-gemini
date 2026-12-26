#[cfg(target_os = "android")]
mod android_jni;
mod branding;
mod logging;
mod map;
mod net;
pub mod platform;
mod scene;
mod settings;
mod state;
mod ui;

use std::path::PathBuf;

use bevy::{
    camera::{CameraOutputMode, ImageRenderTarget, RenderTarget, visibility::RenderLayers},
    image::ImageSampler,
    light::Skybox,
    prelude::*,
    render::{
        render_resource::{BlendState, TextureFormat},
        view::{Msaa, Tonemapping},
    },
    window::{PrimaryWindow, WindowRef},
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use bevy::pbr::wireframe::WireframePlugin;
use bevy_egui::{
    EguiGlobalSettings, EguiInputSet, EguiPlugin, EguiPreUpdateSet, EguiPrimaryContextPass,
    PrimaryEguiContext, egui, input::EguiInputEvent,
};
#[cfg(any(target_os = "android", target_os = "ios"))]
use bevy_egui::{EguiOutput, EguiPostUpdateSet};
use twg_shared::geo::GeoAnchor;

use crate::{
    map::{
        camera::{TacticalCamera, camera_control_system},
        indoor::{indoor_grid_system, setup_indoor_ground},
        tiles::{TileManager, tile_streaming_system},
    },
    net::{
        asset_sync::{AssetSyncBridge, AssetSyncCommand, AssetSyncEvent},
        client::{ApiClientBridge, ApiCommand, ApiEvent},
        updater::{
            AppUpdaterBridge, UpdateCommand, UpdateEvent, cleanup_stale_update_backups,
            should_check_updates_on_startup, spawn_restarted_app, update_check_server_url,
        },
        ws_client::{WsClientBridge, WsInEvent, WsOutCommand},
    },
    scene::{
        asset_preview::{
            AssetPreviewStage, asset_preview_camera_system, asset_preview_stage_system,
            setup_asset_preview_stage,
        },
        basic_mesh::BasicMeshTextureCache,
        buildings::{draw_building_draft_gizmos, sync_buildings_system},
        gizmo::TransformGizmoState,
        lines::draw_lines_and_routes_system,
        markers::{
            MarkerWorldBounds, animate_markers_system, current_auth, map_interaction_system,
            normalize_skinned_mesh_weights_system, selection_gizmo_system,
            setup_selection_highlight_system, sync_markers_system,
        },
        media_preview::{MediaPreviewPlayer, media_preview_audio_system},
        particle_fx::{ParticleFxPool, particle_fx_visual_system},
        play_rts::{PlayRtsState, play_rts_interaction_system, play_rts_movement_system},
        playback::{PlaybackOverrides, playback_system},
        pointer_arrow::{PointerArrowVisualPool, pointer_arrow_visual_system},
        polygon_edit::PolygonEditState,
        plot_line_edit::PlotLineEditState,
        route_edit::RouteEditState,
        billboard::{BillboardRuntimePool, billboard_visual_system},
        camera_anim::{CameraAnimRuntime, camera_anim_system},
        earthquake_fx::{EarthquakeFxPool, earthquake_fx_visual_system},
        environment_fx::{EnvironmentFxPool, environment_fx_visual_system},
        scenario_audio::{ScenarioAudio, scenario_audio_system},
        shoot_fx::{ShootFxVisualPool, shoot_fx_visual_system},
        skybox::{PrimarySunLight, SkyboxManager, sync_skybox_system},
        benchmark::{PerformanceBenchmarkState, performance_benchmark_system},
        tactical_arrow::{TacticalArrowVisualPool, tactical_arrow_visual_system},
        terrain::TerrainHeightCache,
        terrain_sculpt::{TerrainSculptState, terrain_sculpt_system},
        traffic::{TrafficVisualPool, traffic_visual_system},
        landslide_fx::{
            LandslideFxPool, landslide_fx_visual_system, landslide_object_interactions_system,
        },
        tsunami_fx::{TsunamiFxPool, tsunami_fx_visual_system},
        video_recorder::VideoRecorderState,
        viewport_shading::{setup_viewport_shading_system, sync_viewport_shading_system},
        volcano_fx::{VolcanoFxPool, volcano_fx_visual_system},
        water_cannon::{WaterCannonVisualPool, water_cannon_visual_system},
        wind_fx::{WindFxPool, wind_fx_visual_system},
    },
    state::{
        AppScreen, AppState, AssetFormMode, MediaFormMode, OperasiModalMode, PlaySessionMode,
        PlaybackState, SatkerModalMode, SelectedEntity, SkenarioModalMode, ToolMode,
        UiPointerState, UserModalMode,
    },
    ui::{
        egui_root_system,
        nav_bar::{
            trigger_load_operasi_options, trigger_load_operasis, trigger_load_satkers,
            trigger_load_skenarios, trigger_load_users,
        },
    },
};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::{
    scene::video_recorder::video_recorder_system,
    ui::app_icon::set_winit_window_icon_system,
};
use twg_shared::ws::{TacticalCommand, WsClientMode};

fn resolve_user_data_dir() -> PathBuf {
    platform::resolve_user_data_dir()
}

fn load_env_file_if_present(path: &std::path::Path) {
    let Ok(content) = std::fs::read_to_string(path) else {
        return;
    };
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        if key.is_empty() || std::env::var_os(key).is_some() {
            continue;
        }
        let mut val = v.trim().to_string();
        if val.len() >= 2
            && ((val.starts_with('"') && val.ends_with('"'))
                || (val.starts_with('\'') && val.ends_with('\'')))
        {
            val = val[1..val.len() - 1].to_string();
        }
        if !val.is_empty() {
            // SAFETY: Called once at the very beginning of `main()` before spawning any threads.
            unsafe {
                std::env::set_var(key, val);
            }
        }
    }
}

fn copy_dir_recursive_missing(src: &std::path::Path, dst: &std::path::Path) {
    let Ok(entries) = std::fs::read_dir(src) else {
        return;
    };
    let _ = std::fs::create_dir_all(dst);
    for entry in entries.flatten() {
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive_missing(&src_path, &dst_path);
        } else if !dst_path.exists() {
            let _ = std::fs::copy(&src_path, &dst_path);
        }
    }
}

/// Native startup bootstrap so the compiled binary runs directly on Windows, Linux, and macOS
/// without any `.bat` or `.sh` wrapper script:
/// 1. Reads optional `twg-app.env` / `.env` placed next to the executable, in macOS `.app/Contents/Resources/`,
///    or in the per-user app data directory (process OS env vars always win).
/// 2. For packaged runs (outside a Cargo workspace), ensures writable per-user `TWG_LOCAL_ASSETS_DIR`
///    and `TWG_TILE_CACHE_DIR` and seeds bundled `offline_assets` on first launch if present.
fn bootstrap_runtime_environment() {
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from));
    let is_dev_workspace = PathBuf::from("Cargo.toml").exists();

    // 1. Load optional env files beside binary / app resources / user data dir
    if let Some(dir) = &exe_dir {
        load_env_file_if_present(&dir.join("twg-app.env"));
        if !is_dev_workspace {
            load_env_file_if_present(&dir.join(".env"));
        }
        #[cfg(target_os = "macos")]
        {
            let res_dir = dir.join("..").join("Resources");
            load_env_file_if_present(&res_dir.join("twg-app.env"));
            load_env_file_if_present(&res_dir.join(".env"));
        }
    }

    let data_dir = resolve_user_data_dir();
    load_env_file_if_present(&data_dir.join("twg-app.env"));

    // 2. For packaged runs, configure per-user writable asset & tile cache directories automatically
    if !is_dev_workspace {
        let _ = std::fs::create_dir_all(&data_dir);

        if std::env::var_os("TWG_LOCAL_ASSETS_DIR")
            .filter(|v| !v.is_empty())
            .is_none()
        {
            let user_assets = data_dir.join("offline_assets");
            let _ = std::fs::create_dir_all(&user_assets);
            // If installer/archive shipped an offline_assets seed next to the executable, seed once
            if let Some(dir) = &exe_dir {
                let bundled_seed = dir.join("offline_assets");
                if bundled_seed.join("models").is_dir() && !user_assets.join("models").is_dir() {
                    copy_dir_recursive_missing(&bundled_seed, &user_assets);
                }
            }
            // SAFETY: Still single-threaded at start of `main()`.
            unsafe {
                std::env::set_var("TWG_LOCAL_ASSETS_DIR", &user_assets);
            }
        }

        if std::env::var_os("TWG_TILE_CACHE_DIR")
            .filter(|v| !v.is_empty())
            .is_none()
        {
            let tile_cache = data_dir.join("tile_cache");
            let _ = std::fs::create_dir_all(&tile_cache);
            // SAFETY: Still single-threaded at start of `main()`.
            unsafe {
                std::env::set_var("TWG_TILE_CACHE_DIR", &tile_cache);
            }
        }
    }
}

fn resolve_client_assets_dir() -> PathBuf {
    let dir = std::env::var("TWG_LOCAL_ASSETS_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // Keep client offline synced models in a dedicated folder so server -> client
            // offline sync works identically on the same machine and on any remote PC.
            let cwd_workspace = PathBuf::from("client_assets");
            if PathBuf::from("Cargo.toml").exists() {
                cwd_workspace
            } else {
                resolve_user_data_dir().join("offline_assets")
            }
        });

    let _ = std::fs::create_dir_all(&dir);
    clean_absolute_path(&dir)
}

fn clean_absolute_path(path: &std::path::Path) -> PathBuf {
    let abs = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    let s = abs.to_string_lossy();
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        abs
    }
}

#[cfg(target_os = "android")]
#[bevy::prelude::bevy_main]
fn main() {
    run_app();
}

/// Entry point invoked by the iPadOS Swift host (`packaging/ios/Sources/main.swift`).
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn twg_ios_main() {
    run_app();
}

pub fn run_app() {
    #[cfg(target_os = "android")]
    android_jni::init_android_bridges();

    bootstrap_runtime_environment();
    logging::init_logging_and_crash_handler(resolve_user_data_dir().join("logs"));
    cleanup_stale_update_backups();
    let assets_dir = resolve_client_assets_dir();
    let asset_path_str = assets_dir.to_string_lossy().into_owned();
    let mut initial_state = AppState::new(assets_dir.clone());
    let sync_bridge = AssetSyncBridge::start();
    let updater_bridge = AppUpdaterBridge::start();

    let update_staging_dir = resolve_user_data_dir().join("updates");
    initial_state.app_update.staging_dir = update_staging_dir.clone();
    if should_check_updates_on_startup()
        && let Some((update_server_url, hide_url)) =
            update_check_server_url(&initial_state.server_url)
    {
        initial_state.screen = AppScreen::AppUpdate;
        initial_state.app_update.phase = crate::state::AppUpdatePhase::Checking;
        updater_bridge.send(UpdateCommand::CheckAndInstall {
            server_url: update_server_url,
            current_version: branding::app_version().to_string(),
            brand_slug: branding::brand_slug().to_string(),
            staging_dir: update_staging_dir,
            hide_url,
        });
    }

    // Automatically check server & sync 3D models offline on every launch
    sync_bridge.send(AssetSyncCommand::SyncWithServer {
        server_url: initial_state.server_url.clone(),
        local_root: assets_dir.clone(),
    });

    let mut app = App::new();

    #[cfg(target_os = "android")]
    {
        let disk_root = assets_dir.clone();
        app.register_asset_source(
            bevy::asset::io::AssetSourceId::Default,
            bevy::asset::io::AssetSourceBuilder::new(move || {
                Box::new(android_jni::AndroidDiskAssetReader::new(disk_root.clone()))
            }),
        );
    }
    let _ = assets_dir;
    app.insert_resource(ClearColor(Color::srgb(0.04, 0.06, 0.10)))
        .insert_resource(GlobalAmbientLight {
            color: Color::WHITE,
            brightness: 550.0,
            ..default()
        })
        .insert_resource(initial_state)
        .init_resource::<UiPointerState>()
        .init_resource::<PlaybackState>()
        .init_resource::<PlaybackOverrides>()
        .init_resource::<PlayRtsState>()
        .init_resource::<TransformGizmoState>()
        .init_resource::<PolygonEditState>()
        .init_resource::<PlotLineEditState>()
        .init_resource::<RouteEditState>()
        .init_resource::<WaterCannonVisualPool>()
        .init_resource::<ShootFxVisualPool>()
        .init_resource::<ParticleFxPool>()
        .init_resource::<PointerArrowVisualPool>()
        .init_resource::<TacticalArrowVisualPool>()
        .init_resource::<TrafficVisualPool>()
        .init_resource::<VideoRecorderState>()
        .init_resource::<PerformanceBenchmarkState>()
        .init_resource::<Scaled3dViewportState>()
        .init_resource::<SkyboxManager>()
        .init_resource::<MarkerWorldBounds>()
        .init_resource::<BasicMeshTextureCache>()
        .init_resource::<TerrainHeightCache>()
        .init_resource::<TerrainSculptState>()
        .init_resource::<AssetPreviewStage>()
        .init_resource::<MediaPreviewPlayer>()
        .init_resource::<ScenarioAudio>()
        .init_resource::<BillboardRuntimePool>()
        .init_resource::<CameraAnimRuntime>()
        .init_resource::<EnvironmentFxPool>()
        .init_resource::<VolcanoFxPool>()
        .init_resource::<EarthquakeFxPool>()
        .init_resource::<WindFxPool>()
        .init_resource::<TsunamiFxPool>()
        .init_resource::<LandslideFxPool>()
        .insert_resource(ApiClientBridge::start())
        .insert_resource(WsClientBridge::start())
        .insert_resource(sync_bridge)
        .insert_resource(updater_bridge)
        .add_plugins(
            DefaultPlugins
                .set(bevy::log::LogPlugin {
                    custom_layer: logging::bevy_file_log_layer,
                    ..default()
                })
                .set(WindowPlugin {
                    close_when_requested: false,
                    primary_window: Some({
                        #[cfg(any(target_os = "android", target_os = "ios"))]
                        {
                            // On iPadOS & Android tablets, use BorderlessFullscreen so winit omits
                            // desktop inner_size (1440x900) and matches the native screen bounds
                            // 1:1 without clipping the right/bottom edges of the UI.
                            Window {
                                title: branding::window_title(),
                                name: Some("twg-app".into()),
                                mode: bevy::window::WindowMode::BorderlessFullscreen(
                                    bevy::window::MonitorSelection::Primary,
                                ),
                                resizable: false,
                                prefers_status_bar_hidden: true,
                                prefers_home_indicator_hidden: true,
                                ..default()
                            }
                        }
                        #[cfg(not(any(target_os = "android", target_os = "ios")))]
                        {
                            Window {
                                title: branding::window_title(),
                                name: Some("twg-app".into()),
                                resolution: (1440, 900).into(),
                                resizable: true,
                                ..default()
                            }
                        }
                    }),
                    ..default()
                })
                .set(AssetPlugin {
                    file_path: asset_path_str,
                    ..default()
                }),
        )
        .add_plugins(EguiPlugin::default());

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    app.add_plugins(WireframePlugin::default());

    app.add_systems(
        Startup,
        (
            setup_scene_system,
            setup_indoor_ground,
            setup_asset_preview_stage,
            setup_selection_highlight_system,
            setup_viewport_shading_system,
        ),
    )
    .add_systems(
        Update,
        (
            (
                process_app_update_events_system,
                process_asset_sync_events_system,
                process_net_events_system,
                map_interaction_system,
                play_rts_interaction_system,
                camera_control_system,
                asset_preview_camera_system,
                asset_preview_stage_system,
                media_preview_audio_system,
                tile_streaming_system,
                indoor_grid_system,
                sync_skybox_system,
                terrain_sculpt_system,
            )
                .chain(),
            (
                playback_system,
                scenario_audio_system,
                play_rts_movement_system,
                crate::scene::environment_fx::water_object_interactions_system,
                landslide_object_interactions_system,
                camera_anim_system,
                sync_markers_system,
                animate_markers_system,
                selection_gizmo_system,
                sync_buildings_system,
                draw_building_draft_gizmos,
                draw_lines_and_routes_system,
            )
                .chain(),
            // Independent visual FX systems run in parallel across Bevy's multi-threaded task pool.
            (
                water_cannon_visual_system,
                shoot_fx_visual_system,
                particle_fx_visual_system,
                pointer_arrow_visual_system,
                tactical_arrow_visual_system,
                traffic_visual_system,
                billboard_visual_system,
                volcano_fx_visual_system,
                wind_fx_visual_system,
                tsunami_fx_visual_system,
                landslide_fx_visual_system,
                earthquake_fx_visual_system,
                environment_fx_visual_system,
            ),
            (
                performance_benchmark_system,
                sync_viewport_shading_system,
                sync_graphics_quality_system,
            )
                .chain(),
        )
            .chain(),
    )
    .add_systems(
        PostUpdate,
        normalize_skinned_mesh_weights_system.before(bevy::asset::AssetEventSystems),
    )
    .add_systems(
        PreUpdate,
        inject_mobile_text_input_system
            .in_set(EguiPreUpdateSet::ProcessInput)
            .in_set(EguiInputSet::ReadBevyMessages),
    )
    .add_systems(Update, (ui::handle_close_requests, logging::sync_crash_context_system))
    .add_systems(
        EguiPrimaryContextPass,
        (
            egui_root_system,
            ui::exit_app_modal_and_shutdown_system.after(egui_root_system),
        ),
    );

    #[cfg(any(target_os = "android", target_os = "ios"))]
    app.add_systems(
        PreUpdate,
        mobile_hardware_clipboard_shortcuts_system
            .in_set(EguiPreUpdateSet::ProcessInput)
            .in_set(EguiInputSet::ReadBevyMessages),
    )
    .add_systems(
        PostUpdate,
        forward_mobile_clipboard_output_system.after(EguiPostUpdateSet::ProcessOutput),
    );

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    app.add_systems(Update, (set_winit_window_icon_system, video_recorder_system));

    #[cfg(target_os = "ios")]
    app.add_systems(Update, configure_ios_window_system);

    app.run();

    logging::mark_clean_shutdown();
}

/// Injects text & Backspace/Enter events bridged directly from Android `GameActivity`
/// (`GameTextInput`) into `bevy_egui`, working around `winit` 0.30 dropping Android `TextEvent`.
fn inject_mobile_text_input_system(
    mut egui_input_writer: MessageWriter<EguiInputEvent>,
    primary_egui: Query<Entity, With<PrimaryEguiContext>>,
) {
    let events = platform::take_mobile_text_events();
    if events.is_empty() {
        return;
    }
    let Ok(context) = primary_egui.single() else {
        return;
    };
    for ev in events {
        match ev {
            platform::MobileTextEvent::Backspace(count) => {
                for _ in 0..count {
                    egui_input_writer.write(EguiInputEvent {
                        context,
                        event: egui::Event::Key {
                            key: egui::Key::Backspace,
                            physical_key: None,
                            pressed: true,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    });
                    egui_input_writer.write(EguiInputEvent {
                        context,
                        event: egui::Event::Key {
                            key: egui::Key::Backspace,
                            physical_key: None,
                            pressed: false,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    });
                }
            }
            platform::MobileTextEvent::Text(text) => {
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Text(text),
                });
            }
            platform::MobileTextEvent::Enter => {
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                });
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                });
            }
            platform::MobileTextEvent::CursorLeft => {
                for pressed in [true, false] {
                    egui_input_writer.write(EguiInputEvent {
                        context,
                        event: egui::Event::Key {
                            key: egui::Key::ArrowLeft,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    });
                }
            }
            platform::MobileTextEvent::CursorRight => {
                for pressed in [true, false] {
                    egui_input_writer.write(EguiInputEvent {
                        context,
                        event: egui::Event::Key {
                            key: egui::Key::ArrowRight,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::NONE,
                        },
                    });
                }
            }
            platform::MobileTextEvent::SelectAll => {
                for pressed in [true, false] {
                    egui_input_writer.write(EguiInputEvent {
                        context,
                        event: egui::Event::Key {
                            key: egui::Key::A,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        },
                    });
                }
            }
            platform::MobileTextEvent::Copy => {
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Copy,
                });
            }
            platform::MobileTextEvent::Cut => {
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Cut,
                });
            }
            platform::MobileTextEvent::Paste(text) => {
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Paste(text),
                });
            }
        }
    }
}

/// Bridges hardware keyboard `Ctrl/Cmd + A/C/X/V` shortcuts on Android tablets and iPads
/// (where `bevy_egui`'s desktop `manage_clipboard` feature is unavailable).
#[cfg(any(target_os = "android", target_os = "ios"))]
fn mobile_hardware_clipboard_shortcuts_system(
    mut keyboard_input_reader: MessageReader<bevy::input::keyboard::KeyboardInput>,
    modifier_keys_state: Res<bevy_egui::input::ModifierKeysState>,
    mut egui_input_writer: MessageWriter<EguiInputEvent>,
    primary_egui: Query<Entity, With<PrimaryEguiContext>>,
) {
    let command_held =
        modifier_keys_state.ctrl || (cfg!(target_os = "ios") && modifier_keys_state.win);
    if !command_held {
        // Drain reader so stale events never accumulate when modifier isn't held.
        for _ in keyboard_input_reader.read() {}
        return;
    }
    let Ok(context) = primary_egui.single() else {
        for _ in keyboard_input_reader.read() {}
        return;
    };
    for msg in keyboard_input_reader.read() {
        if !msg.state.is_pressed() {
            continue;
        }
        match msg.key_code {
            KeyCode::KeyA if cfg!(target_os = "ios") && modifier_keys_state.win => {
                for pressed in [true, false] {
                    egui_input_writer.write(EguiInputEvent {
                        context,
                        event: egui::Event::Key {
                            key: egui::Key::A,
                            physical_key: None,
                            pressed,
                            repeat: false,
                            modifiers: egui::Modifiers::COMMAND,
                        },
                    });
                }
            }
            KeyCode::KeyC => {
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Copy,
                });
            }
            KeyCode::KeyX => {
                egui_input_writer.write(EguiInputEvent {
                    context,
                    event: egui::Event::Cut,
                });
            }
            KeyCode::KeyV => {
                platform::request_mobile_clipboard_paste();
            }
            _ => {}
        }
    }
}

/// Forwards `egui::OutputCommand::CopyText` produced by any `TextEdit` (via the mobile toolbar
/// or a hardware keyboard) to the native OS clipboard (`ClipboardManager` / `UIPasteboard`).
#[cfg(any(target_os = "android", target_os = "ios"))]
fn forward_mobile_clipboard_output_system(
    outputs: Query<&EguiOutput, With<PrimaryEguiContext>>,
) {
    for output in &outputs {
        for command in &output.platform_output.commands {
            if let egui::OutputCommand::CopyText(text) = command
                && !text.is_empty()
            {
                platform::set_mobile_clipboard_text(text);
            }
        }
    }
}

#[cfg(target_os = "ios")]
fn configure_ios_window_system(
    _main_thread: bevy::ecs::system::NonSendMarker,
    mut applied: Local<bool>,
) {
    if *applied {
        return;
    }

    let did_apply = bevy::winit::WINIT_WINDOWS.with_borrow(|winit_windows| {
        if winit_windows.windows.is_empty() {
            return false;
        }
        use winit::platform::ios::{ValidOrientations, WindowExtIOS};
        for window in winit_windows.windows.values() {
            window.set_valid_orientations(ValidOrientations::Landscape);
            window.set_prefers_status_bar_hidden(true);
            window.set_prefers_home_indicator_hidden(true);
        }
        true
    });

    if did_apply {
        platform::enforce_landscape_orientation();
        *applied = true;
    }
}

const SCALED_3D_BLIT_LAYER: usize = 31;

#[derive(Component)]
struct Scaled3dBlitSprite;

#[derive(Resource, Default)]
struct Scaled3dViewportState {
    image_handle: Option<Handle<Image>>,
    sprite_entity: Option<Entity>,
    allocated_size: UVec2,
}

/// Computes the physical `(width, height)` and `scale_factor` of the 3D camera render target
/// for a given `render_scale_pct` (`50..=100`).
///
/// Keeping `target_scale_factor = window_scale_factor * (target_w / win_w)` ensures the 3D
/// camera's logical viewport matches the window's logical coordinate space 1:1, so all raycasts,
/// gizmos, overlays, and hit-tests align with `egui` without extra coordinate transforms.
pub fn compute_scaled_3d_target(window: &Window, render_scale_pct: u8) -> (u32, u32, f32) {
    let win_w = window.physical_width().max(1);
    let win_h = window.physical_height().max(1);
    let win_sf = window.scale_factor().max(0.5);
    let pct = render_scale_pct.clamp(50, 100);
    if pct >= 100 {
        return (win_w, win_h, win_sf);
    }
    let scale = pct as f32 / 100.0;
    let target_w = ((win_w as f32 * scale).round() as u32).clamp(64, win_w);
    let target_h = ((win_h as f32 * scale).round() as u32).clamp(64, win_h);
    let effective_scale = target_w as f32 / win_w as f32;
    (target_w, target_h, win_sf * effective_scale)
}

fn should_render_3d_scene(state: &AppState) -> bool {
    state.is_3d_map_screen()
        || state.is_skenario_map_preview_active()
        || state.is_user_assets_assign_preview_active()
        || state.screen == AppScreen::Assets
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_graphics_quality_system(
    mut commands: Commands,
    state: Res<AppState>,
    bench: Res<PerformanceBenchmarkState>,
    mut scaled: ResMut<Scaled3dViewportState>,
    mut images: ResMut<Assets<Image>>,
    window_q: Query<&Window, With<PrimaryWindow>>,
    mut cam3d_q: Query<
        (&mut Camera, &mut RenderTarget, &mut Msaa),
        (With<TacticalCamera>, Without<PrimaryEguiContext>),
    >,
    mut cam2d_q: Query<&mut Camera, (With<PrimaryEguiContext>, Without<TacticalCamera>)>,
    mut sprite_q: Query<(&mut Sprite, &mut Visibility), With<Scaled3dBlitSprite>>,
) {
    let Ok(window) = window_q.single() else {
        return;
    };
    let Ok((mut cam3d, mut cam3d_target, mut cam3d_msaa)) = cam3d_q.single_mut() else {
        return;
    };
    let Ok(mut cam2d) = cam2d_q.single_mut() else {
        return;
    };

    let show_3d = should_render_3d_scene(&state);
    if cam3d.is_active != show_3d {
        cam3d.is_active = show_3d;
    }

    let desired_msaa = if bench.msaa_enabled {
        Msaa::Sample4
    } else {
        Msaa::Off
    };
    if *cam3d_msaa != desired_msaa {
        *cam3d_msaa = desired_msaa;
    }

    let pct = bench.render_scale_pct.clamp(50, 100);
    let win_w = window.physical_width();
    let win_h = window.physical_height();
    let use_scaled_target = pct < 100 && win_w >= 64 && win_h >= 64;

    if use_scaled_target {
        let (target_w, target_h, target_sf) = compute_scaled_3d_target(window, pct);
        let desired_size = UVec2::new(target_w, target_h);

        let img_handle = if let Some(existing) = scaled.image_handle.as_ref()
            && scaled.allocated_size == desired_size
        {
            existing.clone()
        } else {
            let mut img =
                Image::new_target_texture(target_w, target_h, TextureFormat::Rgba8UnormSrgb, None);
            img.sampler = ImageSampler::linear();
            let handle = images.add(img);
            scaled.image_handle = Some(handle.clone());
            scaled.allocated_size = desired_size;
            handle
        };

        let needs_target_update = !matches!(
            &*cam3d_target,
            RenderTarget::Image(cur)
                if cur.handle == img_handle && (cur.scale_factor - target_sf).abs() < 1e-4
        );
        if needs_target_update {
            *cam3d_target = RenderTarget::Image(ImageRenderTarget {
                handle: img_handle.clone(),
                scale_factor: target_sf,
            });
        }

        let logical_size = Vec2::new(window.width().max(1.0), window.height().max(1.0));
        let desired_vis = if show_3d {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if let Some(ent) = scaled.sprite_entity
            && let Ok((mut sp, mut vis)) = sprite_q.get_mut(ent)
        {
            if sp.image != img_handle {
                sp.image = img_handle;
            }
            if sp.custom_size != Some(logical_size) {
                sp.custom_size = Some(logical_size);
            }
            if *vis != desired_vis {
                *vis = desired_vis;
            }
        } else {
            let ent = commands
                .spawn((
                    Scaled3dBlitSprite,
                    Sprite {
                        image: img_handle,
                        custom_size: Some(logical_size),
                        ..default()
                    },
                    Transform::from_xyz(0.0, 0.0, 0.0),
                    desired_vis,
                    RenderLayers::layer(SCALED_3D_BLIT_LAYER),
                ))
                .id();
            scaled.sprite_entity = Some(ent);
        }

        // Camera2d now composites the opaque upscaled 3D sprite + egui directly onto the window.
        cam2d.output_mode = CameraOutputMode::Write {
            blend_state: None,
            clear_color: ClearColorConfig::Default,
        };
        cam2d.clear_color = ClearColorConfig::Default;
    } else {
        if !matches!(&*cam3d_target, RenderTarget::Window(WindowRef::Primary)) {
            *cam3d_target = RenderTarget::Window(WindowRef::Primary);
        }
        if let Some(ent) = scaled.sprite_entity
            && let Ok((_, mut vis)) = sprite_q.get_mut(ent)
            && *vis != Visibility::Hidden
        {
            *vis = Visibility::Hidden;
        }

        if show_3d {
            cam2d.output_mode = CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            };
            cam2d.clear_color = ClearColorConfig::Custom(Color::NONE);
        } else {
            cam2d.output_mode = CameraOutputMode::Write {
                blend_state: None,
                clear_color: ClearColorConfig::Default,
            };
            cam2d.clear_color = ClearColorConfig::Default;
        }
    }
}

fn setup_scene_system(
    mut commands: Commands,
    mut egui_global_settings: ResMut<EguiGlobalSettings>,
    mut meshes: ResMut<Assets<Mesh>>,
    bench: Res<PerformanceBenchmarkState>,
) {
    egui_global_settings.auto_create_primary_context = false;

    let tile_mgr = TileManager::start(&mut meshes);
    commands.insert_resource(tile_mgr);

    // Sun directional light (single directional light on Android cuts per-pixel PBR ALU in half)
    commands.spawn((
        PrimarySunLight,
        DirectionalLight {
            illuminance: 14_000.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(120.0, 260.0, 140.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    #[cfg(not(target_os = "android"))]
    commands.spawn((
        crate::scene::skybox::FillSkyLight,
        DirectionalLight {
            illuminance: 5_000.0,
            shadow_maps_enabled: false,
            ..default()
        },
        Transform::from_xyz(-140.0, 180.0, -120.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));

    let initial_3d_msaa = if bench.msaa_enabled {
        Msaa::Sample4
    } else {
        Msaa::Off
    };
    let initial_tonemapping = if cfg!(target_os = "android") {
        // Reinhard avoids 3D LUT texture sampling per pixel on budget mobile GPUs (Mali-G57).
        Tonemapping::Reinhard
    } else {
        Tonemapping::default()
    };

    // World 3D Camera
    let tcam = TacticalCamera::default();
    commands.spawn((
        Camera3d::default(),
        Camera {
            order: 0,
            ..default()
        },
        initial_3d_msaa,
        initial_tonemapping,
        Skybox {
            image: None,
            brightness: 1000.0,
            rotation: Quat::IDENTITY,
        },
        Transform::from_xyz(0.0, 460.0, 460.0).looking_at(Vec3::ZERO, Vec3::Y),
        tcam,
    ));

    // Egui Overlay Camera (also renders the upscaled 3D viewport sprite on layer 31 when render_scale < 100%).
    // On Android, egui does its own analytic AA in fragment shaders so Msaa::Off saves huge VRAM & bandwidth.
    let initial_2d_msaa = if cfg!(target_os = "android") {
        Msaa::Off
    } else {
        Msaa::Sample4
    };
    commands.spawn((
        PrimaryEguiContext,
        Camera2d,
        initial_2d_msaa,
        Tonemapping::None,
        RenderLayers::layer(SCALED_3D_BLIT_LAYER),
        Camera {
            order: 1,
            output_mode: CameraOutputMode::Write {
                blend_state: Some(BlendState::ALPHA_BLENDING),
                clear_color: ClearColorConfig::None,
            },
            clear_color: ClearColorConfig::Custom(Color::NONE),
            ..default()
        },
    ));
}

fn process_app_update_events_system(
    mut state: ResMut<AppState>,
    updater: Res<AppUpdaterBridge>,
) {
    use crate::state::AppUpdatePhase;

    for evt in updater.drain_events() {
        match evt {
            UpdateEvent::Checking => {
                state.app_update.phase = AppUpdatePhase::Checking;
            }
            UpdateEvent::UpToDate => {
                state.app_update.phase = AppUpdatePhase::Idle;
                if state.screen == AppScreen::AppUpdate {
                    state.screen = AppScreen::Login;
                }
            }
            UpdateEvent::UpdateAvailable(info) => {
                state.app_update.total_bytes = info.size_bytes;
                state.app_update.downloaded_bytes = 0;
                state.app_update.latest_info = Some(info);
                state.app_update.phase = AppUpdatePhase::Downloading;
                state.screen = AppScreen::AppUpdate;
            }
            UpdateEvent::DownloadProgress {
                downloaded_bytes,
                total_bytes,
            } => {
                state.app_update.downloaded_bytes = downloaded_bytes;
                state.app_update.total_bytes = total_bytes;
                state.app_update.phase = AppUpdatePhase::Downloading;
            }
            UpdateEvent::Verifying => {
                state.app_update.phase = AppUpdatePhase::Verifying;
            }
            UpdateEvent::Installing => {
                state.app_update.phase = AppUpdatePhase::Installing;
            }
            UpdateEvent::ReadyToRestart {
                launch_path,
                is_macos_bundle,
            } => {
                state.app_update.phase = AppUpdatePhase::Restarting;
                match spawn_restarted_app(&launch_path, is_macos_bundle) {
                    Ok(()) => {
                        std::process::exit(0);
                    }
                    Err(err) => {
                        state.app_update.phase = AppUpdatePhase::Failed { message: err };
                    }
                }
            }
            UpdateEvent::Failed { message } => {
                state.app_update.phase = AppUpdatePhase::Failed { message };
                state.screen = AppScreen::AppUpdate;
            }
        }
    }
}

fn process_asset_sync_events_system(
    mut state: ResMut<AppState>,
    sync_bridge: Res<AssetSyncBridge>,
    asset_server: Res<AssetServer>,
) {
    for evt in sync_bridge.drain_events() {
        match evt {
            AssetSyncEvent::Checking { server_url } => {
                state.sync_status.is_syncing = true;
                state.sync_status.checking = true;
                state.sync_status.offline_mode = false;
                state.sync_status.last_error = None;
                state.sync_status.summary_text = if state.server_settings.is_public_mode() {
                    "Mengecek model terbaru di Server Publik...".to_string()
                } else {
                    format!("Mengecek model terbaru di {server_url}...")
                };
            }
            AssetSyncEvent::ManifestLoaded {
                manifest,
                to_download,
                to_delete,
                download_bytes,
                already_synced,
            } => {
                let total_models = manifest.total_models;
                state.apply_manifest(manifest);
                state.sync_status.checking = false;
                state.sync_status.completed_files = 0;
                state.sync_status.total_files = to_download;
                state.sync_status.downloaded_bytes = 0;
                state.sync_status.total_bytes = download_bytes;
                if to_download == 0 {
                    state.sync_status.summary_text = format!(
                        "{total_models} model ({already_synced} file) up-to-date (-{to_delete} dihapus)"
                    );
                } else {
                    state.sync_status.summary_text = format!(
                        "Menyinkronkan {to_download} file ({:.1} MB)...",
                        download_bytes as f64 / (1024.0 * 1024.0)
                    );
                }
            }
            AssetSyncEvent::Progress {
                completed_files,
                total_files,
                downloaded_bytes,
                total_bytes,
                current_file,
            } => {
                state.sync_status.completed_files = completed_files;
                state.sync_status.total_files = total_files;
                state.sync_status.downloaded_bytes = downloaded_bytes;
                state.sync_status.total_bytes = total_bytes;
                state.sync_status.current_file = current_file;
            }
            AssetSyncEvent::FileSynced {
                rel_path,
                was_updated,
            } => {
                state.available_model_paths.insert(rel_path.clone());
                if rel_path.starts_with("media/") {
                    state.media_reload_nonce = state.media_reload_nonce.wrapping_add(1);
                }
                if was_updated {
                    asset_server.reload(rel_path);
                    state.preview_reload_nonce = state.preview_reload_nonce.wrapping_add(1);
                    state.media_reload_nonce = state.media_reload_nonce.wrapping_add(1);
                }
            }
            AssetSyncEvent::FileRemoved { rel_path } => {
                state.available_model_paths.remove(&rel_path);
            }
            AssetSyncEvent::Completed {
                manifest,
                downloaded,
                updated,
                deleted,
                skipped,
            } => {
                let total_models = manifest.total_models;
                let total_media = manifest.total_media;
                state.apply_manifest(manifest);
                state.sync_status.is_syncing = false;
                state.sync_status.checking = false;
                state.sync_status.offline_mode = false;
                state.sync_status.summary_text = if downloaded == 0 && updated == 0 && deleted == 0
                {
                    format!(
                        "Tersinkron offline: {total_models} 3D, {total_media} media ({skipped} file)"
                    )
                } else {
                    format!(
                        "Sinkron selesai: {total_models} 3D, {total_media} media (+{downloaded}, ~{updated}, -{deleted})"
                    )
                };
                if updated > 0 {
                    state.preview_reload_nonce = state.preview_reload_nonce.wrapping_add(1);
                    state.media_reload_nonce = state.media_reload_nonce.wrapping_add(1);
                }
            }
            AssetSyncEvent::OfflineFallback {
                reason,
                cached_manifest,
            } => {
                state.sync_status.is_syncing = false;
                state.sync_status.checking = false;
                state.sync_status.offline_mode = true;
                state.sync_status.last_error = Some(reason.clone());
                if state.model_assets.is_empty()
                    && let Some(manifest) = cached_manifest
                {
                    state.apply_manifest(manifest);
                }
                state.sync_status.summary_text = format!(
                    "Offline ({} model di cache lokal) — {reason}",
                    state.model_assets.len()
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn process_net_events_system(
    mut state: ResMut<AppState>,
    mut playback: ResMut<PlaybackState>,
    mut play_rts: ResMut<PlayRtsState>,
    overrides: Res<PlaybackOverrides>,
    api: Res<ApiClientBridge>,
    ws: Res<WsClientBridge>,
    sync_bridge: Res<AssetSyncBridge>,
    mut cam_q: Query<&mut TacticalCamera>,
) {
    for (plot_save, evt) in api.drain_events() {
        match evt {
            ApiEvent::ServerTestResult { ok, message } => {
                state.testing_server_connection = false;
                state.server_settings_feedback = Some((ok, message));
            }
            ApiEvent::LoginOk(login) => {
                let role = login.user.role;
                let username = login.user.username.clone();
                state.loading = false;
                state.login_error = None;
                state.offline_preview = false;
                state.auth_token = Some(login.access_token.clone());
                state.refresh_token = Some(login.refresh_token);
                state.profile_form.load_from_user(&login.user);
                state.current_user = Some(login.user);
                state.operasi_table.page = 1;
                state.operasi_table.search.clear();
                state.operasi_table.applied_search.clear();

                // Re-sync 3D models with the authenticated server URL
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });

                if role.is_big_screen_only_role() {
                    // Dedicated Layar Besar accounts jump straight into fullscreen read-only Layar Besar!
                    state.play_session_mode = PlaySessionMode::BigScreen;
                    state.active_skenario = None;
                    state.screen = AppScreen::LayarBesar;
                    state.status_banner = Some(format!(
                        "Login berhasil sebagai {username} [{}] — Mode Layar Besar",
                        role.label()
                    ));
                    ws.send(WsOutCommand::Connect {
                        server_url: state.server_url.clone(),
                        token: login.access_token,
                        device_id: state.device_id.clone(),
                        skenario_id: None,
                        client_mode: WsClientMode::BigScreen,
                    });
                } else {
                    state.play_session_mode = PlaySessionMode::LocalPreview;
                    state.screen = AppScreen::Operasis;
                    state.status_banner = Some(format!(
                        "Login berhasil sebagai {username} [{}] — Daftar Operasi",
                        role.label()
                    ));

                    trigger_load_operasis(&mut state, &api);
                    trigger_load_operasi_options(&state, &api);
                    if let Some(auth) = current_auth(&state) {
                        api.send(ApiCommand::LoadLocationPresets { auth: auth.clone() });
                        if role.as_str() != "user" {
                            api.send(ApiCommand::LoadSatkers { auth });
                        }
                    }
                    ws.send(WsOutCommand::Connect {
                        server_url: state.server_url.clone(),
                        token: login.access_token,
                        device_id: state.device_id.clone(),
                        skenario_id: None,
                        client_mode: WsClientMode::Idle,
                    });
                }
            }
            ApiEvent::LoginErr(err) => {
                state.loading = false;
                state.login_error = Some(err);
            }
            ApiEvent::ProfileUpdated(updated_user) => {
                state.profile_form.profile_submitting = false;
                state.profile_form.profile_error = None;
                state.profile_form.name = updated_user.name.clone();
                state.profile_form.profile_success = Some("Profil berhasil diperbarui!".into());
                state.current_user = Some(updated_user);
                state.status_banner = Some("Profil akun berhasil diperbarui".into());
            }
            ApiEvent::CurrentUserRefreshed(refreshed_user) => {
                state.current_user = Some(refreshed_user);
                if let Some(sel) = state.selected_asset()
                    && !state.is_model_asset_allowed(sel)
                {
                    state.selected_asset_id = None;
                }
            }
            ApiEvent::CurrentUserRefreshFailed => {}
            ApiEvent::ProfileError(err) => {
                state.profile_form.profile_submitting = false;
                state.profile_form.profile_success = None;
                state.profile_form.profile_error = Some(err.clone());
                state.status_banner = Some(err);
            }
            ApiEvent::PasswordChanged => {
                state.profile_form.password_submitting = false;
                state.profile_form.password_error = None;
                state.profile_form.old_password.clear();
                state.profile_form.new_password.clear();
                state.profile_form.confirm_password.clear();
                state.profile_form.show_old_password = false;
                state.profile_form.show_new_password = false;
                state.profile_form.show_confirm_password = false;
                state.profile_form.password_success =
                    Some("Password berhasil diubah! Gunakan password baru pada login berikutnya.".into());
                state.status_banner = Some("Password akun berhasil diubah".into());
            }
            ApiEvent::PasswordError(err) => {
                state.profile_form.password_submitting = false;
                state.profile_form.password_success = None;
                state.profile_form.password_error = Some(err.clone());
                state.status_banner = Some(err);
            }
            ApiEvent::OperasisLoaded(paged) => {
                state.operasis = paged.items;
                state.operasi_table.total = paged.total;
                state.operasi_table.page = paged.page;
                state.operasi_table.per_page = paged.per_page;
                state.operasi_table.loading = false;
                state.operasi_table.error = None;

                if let Some(cur_op_id) = state.skenario_table.operasi.as_ref().map(|o| o.id)
                    && let Some(updated) = state.operasis.iter().find(|o| o.id == cur_op_id).cloned()
                {
                    state.skenario_table.operasi = Some(updated);
                }
            }
            ApiEvent::OperasiOptionsLoaded(items) => {
                state.skenario_table.operasi_options = items;
                if let Some(fid) = state.skenario_table.filter_operasi_id {
                    state.skenario_table.operasi = state
                        .skenario_table
                        .operasi_options
                        .iter()
                        .find(|o| o.id == fid)
                        .cloned();
                }
            }
            ApiEvent::OperasiCreated(op) => {
                let name = op.name.clone();
                state.operasi_table.close_modal();
                state.operasi_table.page = 1;
                state.status_banner = Some(format!("Operasi '{name}' berhasil ditambahkan"));
                trigger_load_operasis(&mut state, &api);
                trigger_load_operasi_options(&state, &api);
            }
            ApiEvent::OperasiUpdated(op) => {
                let name = op.name.clone();
                if state
                    .skenario_table
                    .operasi
                    .as_ref()
                    .is_some_and(|o| o.id == op.id)
                {
                    state.skenario_table.operasi = Some(op);
                }
                state.operasi_table.close_modal();
                state.status_banner = Some(format!("Operasi '{name}' berhasil diperbarui"));
                trigger_load_operasis(&mut state, &api);
                trigger_load_operasi_options(&state, &api);
            }
            ApiEvent::OperasiDeleted(id) => {
                state.operasi_table.close_modal();
                if state.selected_operasi_id == Some(id) {
                    state.selected_operasi_id = None;
                }
                if state.skenario_table.filter_operasi_id == Some(id) {
                    state.skenario_table.filter_operasi_id = None;
                    state.skenario_table.operasi = None;
                    state.skenarios.clear();
                    state.skenario_table.total = 0;
                }
                if state
                    .active_skenario
                    .as_ref()
                    .is_some_and(|s| s.operasi_id == id)
                {
                    state.active_skenario = None;
                }
                if state.operasis.len() <= 1 && state.operasi_table.page > 1 {
                    state.operasi_table.page -= 1;
                }
                state.status_banner = Some("Operasi berhasil dihapus".into());
                trigger_load_operasis(&mut state, &api);
                trigger_load_operasi_options(&state, &api);
            }
            ApiEvent::OperasiError(err) => {
                state.operasi_table.loading = false;
                state.operasi_table.submitting = false;
                if matches!(state.operasi_table.modal_mode, OperasiModalMode::None) {
                    state.operasi_table.error = Some(err.clone());
                } else {
                    state.operasi_table.form_error = Some(err.clone());
                }
                state.status_banner = Some(err);
            }
            ApiEvent::SatkersLoaded(satkers) => {
                state.operasi_table.satkers = satkers.clone();
                state.satker_table.satkers = satkers;
                state.satker_table.loading = false;
                state.satker_table.error = None;
            }
            ApiEvent::SatkerCreated(s) => {
                let name = s.name.clone();
                state.satker_table.close_modal();
                state.status_banner = Some(format!("Satker '{name}' berhasil ditambahkan"));
                trigger_load_satkers(&mut state, &api);
            }
            ApiEvent::SatkerUpdated(s) => {
                let name = s.name.clone();
                state.satker_table.close_modal();
                state.status_banner = Some(format!("Satker '{name}' berhasil diperbarui"));
                trigger_load_satkers(&mut state, &api);
            }
            ApiEvent::SatkerDeleted(id) => {
                state.satker_table.satkers.retain(|s| s.id != id);
                state.operasi_table.satkers.retain(|s| s.id != id);
                state.satker_table.close_modal();
                state.status_banner = Some("Satker berhasil dihapus".into());
                trigger_load_satkers(&mut state, &api);
            }
            ApiEvent::SatkerError(err) => {
                state.satker_table.loading = false;
                state.satker_table.submitting = false;
                if matches!(state.satker_table.modal_mode, SatkerModalMode::None) {
                    state.satker_table.error = Some(err.clone());
                } else {
                    state.satker_table.form_error = Some(err.clone());
                }
                state.status_banner = Some(err);
            }
            ApiEvent::UsersLoaded(users) => {
                state.user_table.users = users;
                state.user_table.loading = false;
                state.user_table.error = None;
            }
            ApiEvent::UserCreated(u) => {
                let uname = u.username.clone();
                state.user_table.close_modal();
                state.status_banner = Some(format!("User '@{uname}' berhasil ditambahkan"));
                trigger_load_users(&mut state, &api);
            }
            ApiEvent::UserUpdated(u) => {
                let uname = u.username.clone();
                if state
                    .current_user
                    .as_ref()
                    .is_some_and(|cu| cu.id == u.id)
                {
                    state.current_user = Some(u.clone());
                }
                state.user_table.close_modal();
                state.status_banner = Some(format!("User '@{uname}' berhasil diperbarui"));
                trigger_load_users(&mut state, &api);
            }
            ApiEvent::UserDeleted(id) => {
                state.user_table.users.retain(|u| u.id != id);
                state.user_table.close_modal();
                state.status_banner = Some("User berhasil dihapus".into());
                trigger_load_users(&mut state, &api);
            }
            ApiEvent::UserError(err) => {
                state.user_table.loading = false;
                state.user_table.submitting = false;
                if matches!(state.user_table.modal_mode, UserModalMode::None) {
                    state.user_table.error = Some(err.clone());
                } else {
                    state.user_table.form_error = Some(err.clone());
                }
                state.status_banner = Some(err);
            }
            ApiEvent::TacticalOperasisLoaded(page) => {
                state.tactical_page.cards = page.items;
                state.tactical_page.total = page.total;
                state.tactical_page.page = page.page;
                state.tactical_page.per_page = page.per_page;
                state.tactical_page.loading = false;
                state.tactical_page.error = None;
            }
            ApiEvent::TacticalOperasiSkenariosLoaded { operasi_id, items } => {
                if state
                    .active_skenario
                    .as_ref()
                    .is_some_and(|s| s.operasi_id == operasi_id)
                {
                    state.tactical_page.active_operasi_skenarios = items;
                }
            }
            ApiEvent::TacticalError(err) => {
                state.tactical_page.loading = false;
                state.tactical_page.error = Some(err.clone());
                state.status_banner = Some(err);
            }
            ApiEvent::LocationPresetsLoaded(presets) => {
                state.location_presets = presets;
            }
            ApiEvent::LocationPresetCreated(preset) => {
                let name = preset.name.clone();
                let pid = preset.id;
                state.location_presets.retain(|p| p.id != pid);
                state.location_presets.push(preset);
                state.location_presets.sort_by(|a, b| {
                    a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name))
                });
                let next_sort = state
                    .location_presets
                    .iter()
                    .map(|p| p.sort_order)
                    .max()
                    .unwrap_or(50)
                    + 10;
                state.preset_manager.submitting = false;
                state.preset_manager.quick_save_open = false;
                state.preset_manager.quick_save_name.clear();
                state.preset_manager.reset_form(next_sort);
                state.preset_manager.success =
                    Some(format!("Preset lokasi '{name}' berhasil disimpan ke master data!"));
                state.skenario_table.form_preset_id = Some(pid);
                state.status_banner = Some(format!("Master Preset Lokasi '{name}' ditambahkan"));
            }
            ApiEvent::LocationPresetUpdated(preset) => {
                let name = preset.name.clone();
                let pid = preset.id;
                if let Some(existing) = state.location_presets.iter_mut().find(|p| p.id == pid) {
                    *existing = preset.clone();
                } else {
                    state.location_presets.push(preset.clone());
                }
                state.location_presets.sort_by(|a, b| {
                    a.sort_order.cmp(&b.sort_order).then_with(|| a.name.cmp(&b.name))
                });
                state.preset_manager.submitting = false;
                state.preset_manager.load_preset(&preset);
                state.preset_manager.success =
                    Some(format!("Preset lokasi '{name}' berhasil diperbarui!"));
                state.status_banner = Some(format!("Master Preset Lokasi '{name}' diperbarui"));
            }
            ApiEvent::LocationPresetDeleted(id) => {
                state.location_presets.retain(|p| p.id != id);
                if state.skenario_table.form_preset_id == Some(id) {
                    state.skenario_table.form_preset_id = None;
                }
                let next_sort = state
                    .location_presets
                    .iter()
                    .map(|p| p.sort_order)
                    .max()
                    .unwrap_or(50)
                    + 10;
                state.preset_manager.submitting = false;
                state.preset_manager.confirm_delete_id = None;
                if state.preset_manager.editing_id == Some(id) {
                    state.preset_manager.reset_form(next_sort);
                }
                state.preset_manager.success = Some("Preset lokasi berhasil dihapus.".into());
                state.status_banner = Some("Master Preset Lokasi dihapus".into());
            }
            ApiEvent::LocationPresetError(err) => {
                state.preset_manager.submitting = false;
                state.preset_manager.error = Some(err.clone());
                state.status_banner = Some(err);
            }
            ApiEvent::SkenariosLoaded { operasi_id, page } => {
                if state.skenario_table.filter_operasi_id == operasi_id {
                    state.skenarios = page.items;
                    state.skenario_table.total = page.total;
                    state.skenario_table.page = page.page;
                    state.skenario_table.per_page = page.per_page;
                    state.skenario_table.loading = false;
                    state.skenario_table.error = None;
                }
            }
            ApiEvent::SkenarioCreated(sk) => {
                let name = sk.name.clone();
                state.skenario_table.close_modal();
                state.restore_active_skenario_map_state();
                state.skenario_table.page = 1;
                state.status_banner = Some(format!("Skenario '{name}' berhasil ditambahkan"));
                trigger_load_skenarios(&mut state, &api);
                trigger_load_operasi_options(&state, &api);
            }
            ApiEvent::SkenarioUpdated(sk) => {
                let name = sk.name.clone();
                if let Some(existing) = state.skenarios.iter_mut().find(|s| s.id == sk.id) {
                    *existing = sk.clone();
                }
                if state.active_skenario.as_ref().is_some_and(|a| a.id == sk.id) {
                    state.active_skenario = Some(sk);
                }
                state.skenario_dirty = false;
                state.skenario_table.close_modal();
                state.restore_active_skenario_map_state();
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    if state.saving_pending_count == 0 && state.unsaved_change_count() == 0 {
                        state.status_banner =
                            Some("Semua perubahan skenario berhasil disimpan!".into());
                    }
                } else {
                    state.status_banner = Some(format!("Skenario '{name}' disimpan"));
                }
                if state.screen == AppScreen::Skenarios {
                    trigger_load_skenarios(&mut state, &api);
                }
            }
            ApiEvent::SkenarioCopied(sk) => {
                let name = sk.name.clone();
                let op_name = sk
                    .operasi_name
                    .clone()
                    .unwrap_or_else(|| "operasi tujuan".to_string());
                state.skenario_table.close_modal();
                state.skenario_table.page = 1;
                state.status_banner = Some(format!(
                    "Skenario '{name}' berhasil disalin ke '{op_name}' beserta seluruh isinya"
                ));
                trigger_load_skenarios(&mut state, &api);
                trigger_load_operasis(&mut state, &api);
                trigger_load_operasi_options(&state, &api);
            }
            ApiEvent::SkenarioMoved(sk) => {
                let name = sk.name.clone();
                let op_name = sk
                    .operasi_name
                    .clone()
                    .unwrap_or_else(|| "operasi tujuan".to_string());
                if state.active_skenario.as_ref().is_some_and(|a| a.id == sk.id) {
                    state.active_skenario = Some(sk.clone());
                }
                state.skenario_table.close_modal();
                if state.skenarios.len() <= 1 && state.skenario_table.page > 1 {
                    state.skenario_table.page -= 1;
                }
                state.status_banner = Some(format!(
                    "Skenario '{name}' berhasil dipindahkan ke '{op_name}'"
                ));
                trigger_load_skenarios(&mut state, &api);
                trigger_load_operasis(&mut state, &api);
                trigger_load_operasi_options(&state, &api);
            }
            ApiEvent::SkenarioDeleted(id) => {
                state.skenario_table.close_modal();
                if state.active_skenario.as_ref().is_some_and(|a| a.id == id) {
                    state.active_skenario = None;
                }
                if state.skenarios.len() <= 1 && state.skenario_table.page > 1 {
                    state.skenario_table.page -= 1;
                }
                state.status_banner = Some("Skenario berhasil dihapus".into());
                trigger_load_skenarios(&mut state, &api);
                trigger_load_operasi_options(&state, &api);
            }
            ApiEvent::SkenarioError(err) => {
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    state.pending_plot_exit = None;
                }
                state.skenario_table.loading = false;
                state.skenario_table.submitting = false;
                state.skenario_table.pending_open_plot_id = None;
                if matches!(state.skenario_table.modal_mode, SkenarioModalMode::None) {
                    state.skenario_table.error = Some(err.clone());
                } else {
                    state.skenario_table.form_error = Some(err.clone());
                }
                state.status_banner = Some(err);
            }
            ApiEvent::BundleLoaded(bundle) => {
                state.reload_plot_on_return = false;
                let sk = bundle.skenario;
                let sk_id = sk.id;
                let sk_op_id = sk.operasi_id;
                let sk_name = sk.name.clone();
                state.geo_anchor = GeoAnchor::new(sk.center_lng, sk.center_lat);
                state.active_base_layer = sk.base_layer;
                state.active_map_mode = sk.map_mode;
                state.active_skybox = sk.skybox;
                if let Ok(mut tcam) = cam_q.single_mut() {
                    tcam.apply_skenario_view(sk.zoom, sk.pitch, sk.bearing, state.geo_anchor.cos_lat);
                }
                state.active_skenario = Some(sk);
                state.markers = bundle.markers;
                state.buildings = bundle.buildings;
                state.lines = bundle.lines;
                state.text_markers = bundle.text_markers;
                state.particles = bundle.particles;
                state.alurs = bundle.alurs;
                state.anims = bundle.anims;
                state.assignable_users = bundle.assignable_users;
                state.perm_user_search.clear();
                if let Some(cu) = &mut state.current_user {
                    cu.allowed_model_asset_ids = bundle.current_user_allowed_model_asset_ids;
                    cu.allowed_model_paths = bundle.current_user_allowed_model_paths;
                }
                state.sort_anims_by_order();
                state.selected = SelectedEntity::None;
                state.marker_edit = None;
                state.building_edit = None;
                state.line_edit = None;
                state.text_edit = None;
                state.anim_edit = None;
                state.draft_points_lnglat.clear();
                state.measure_points_lnglat.clear();
                state.hidden_entity_ids.clear();
                state.locked_entity_ids.clear();
                state.pending_delete_entity = None;
                state.picking_marker_for_anim_id = None;
                state.picking_shoot_for_anim_id = None;
                state.picking_pointer_for_anim_id = None;
                state.picking_spawn_hide_for_anim_id = None;
                state.spawn_hide_preview = None;
                state.clear_all_dirty();
                play_rts.reset_all();
                playback.stop_play_test();
                playback.play_all_anims = true;
                playback.active_anim_id = state.anims.first().map(|a| a.id);
                playback.loop_anim = state.anims.first().is_none_or(|a| a.replay);

                state.import_panel.close_preview();

                // Hybrid Sync: non-blocking delta check when opening Plot / Tactical / Layar Besar,
                // plus immediate PriorityDownload for any model or media used by this scenario that
                // is not yet present on local disk.
                if !state.offline_preview {
                    let mut needed_files = Vec::new();
                    let mut queued_paths = std::collections::HashSet::new();
                    for marker in &state.markers {
                        if marker.model_path.is_empty()
                            || marker.model_path.starts_with("basic_mesh:")
                        {
                            continue;
                        }
                        if !state.available_model_paths.contains(&marker.model_path)
                            && !state.assets_root.join(&marker.model_path).exists()
                            && let Some(asset) = state
                                .model_assets
                                .iter()
                                .find(|m| m.model_file.rel_path == marker.model_path)
                        {
                            for f in asset.all_files() {
                                if queued_paths.insert(f.rel_path.clone()) {
                                    needed_files.push(f.clone());
                                }
                            }
                        }
                    }
                    for ma in &state.media_assets {
                        if ma.operasi_id == Some(sk_op_id)
                            && !state.available_model_paths.contains(&ma.active_file.rel_path)
                            && !state.assets_root.join(&ma.active_file.rel_path).exists()
                        {
                            for f in ma.all_files() {
                                if queued_paths.insert(f.rel_path.clone()) {
                                    needed_files.push(f.clone());
                                }
                            }
                        }
                    }
                    if !needed_files.is_empty() {
                        sync_bridge.send(AssetSyncCommand::PriorityDownload {
                            server_url: state.server_url.clone(),
                            local_root: state.assets_root.clone(),
                            files: needed_files,
                        });
                    }
                    sync_bridge.send(AssetSyncCommand::SyncWithServer {
                        server_url: state.server_url.clone(),
                        local_root: state.assets_root.clone(),
                    });
                }

                if state.screen == AppScreen::LayarBesar {
                    // Layar Besar remote scenario load/reload
                    state.play_session_mode = PlaySessionMode::BigScreen;
                    state.big_screen.pending_skenario_id = None;
                    playback.enter_play_mode();
                    if let Some(cam_payload) = state.big_screen.pending_camera_payload.take()
                        && let Ok(mut tcam) = cam_q.single_mut()
                    {
                        apply_remote_camera_payload(&state.geo_anchor, &mut tcam, &cam_payload);
                    }
                    ws.send(WsOutCommand::Subscribe {
                        skenario_id: Some(sk_id),
                        client_mode: WsClientMode::BigScreen,
                    });
                    state.status_banner = Some(format!("Layar Besar aktif: {sk_name}"));
                } else if state.tactical_page.pending_open_tactical_id == Some(sk_id) {
                    // Play Skenario launched from Tactical / Simulasi (Realtime Live Mode!)
                    state.tactical_page.pending_open_tactical_id = None;
                    state.screen = AppScreen::PlotSkenario;
                    state.play_session_mode = PlaySessionMode::TacticalLive;
                    playback.enter_play_mode();
                    ws.send(WsOutCommand::Subscribe {
                        skenario_id: Some(sk_id),
                        client_mode: WsClientMode::TacticalLive,
                    });
                    if let Some(bcast_cmd) = state.tactical_page.pending_broadcast_big_screen.take()
                        && state.can_control_active_big_screen()
                    {
                        ws.send(WsOutCommand::SendCommand(TacticalCommand {
                            operasi_id: sk_op_id,
                            skenario_id: sk_id,
                            marker_id: None,
                            command: bcast_cmd.to_string(),
                            payload: serde_json::json!({ "skenario_name": sk_name }),
                            save_history: false,
                        }));
                    }
                    state.status_banner = Some(format!("Tactical Live siap: {sk_name}"));
                } else {
                    // Opened into Plot Editor (isolated local mode — no live WS subscribe)
                    state.play_session_mode = PlaySessionMode::LocalPreview;
                    ws.send(WsOutCommand::Subscribe {
                        skenario_id: None,
                        client_mode: WsClientMode::Idle,
                    });
                    state.status_banner = Some(format!("Editor siap: {sk_name}"));
                    if state.skenario_table.pending_open_plot_id == Some(sk_id) {
                        state.skenario_table.pending_open_plot_id = None;
                        state.screen = AppScreen::PlotSkenario;
                    }
                }
            }
            ApiEvent::MarkerCreated(m) => {
                state.selected = SelectedEntity::Marker(m.id);
                state.marker_edit = Some(m.clone());
                state.building_edit = None;
                state.line_edit = None;
                state.text_edit = None;
                state.anim_edit = None;
                state.markers.push(m);
            }
            ApiEvent::MarkerUpdated(m) => {
                state.dirty_marker_ids.remove(&m.id);
                if let Some(existing) = state.markers.iter_mut().find(|x| x.id == m.id) {
                    *existing = m.clone();
                }
                if state.marker_edit.as_ref().is_some_and(|e| e.id == m.id) {
                    state.marker_edit = Some(m);
                }
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    if state.saving_pending_count == 0 && state.unsaved_change_count() == 0 {
                        state.status_banner =
                            Some("Semua perubahan skenario berhasil disimpan!".into());
                    }
                } else {
                    state.status_banner = Some("Objek 3D disimpan".into());
                }
            }
            ApiEvent::MarkerDeleted(id) => {
                state.dirty_marker_ids.remove(&id);
                state.markers.retain(|m| m.id != id);
                if matches!(state.selected, SelectedEntity::Marker(s) if s == id) {
                    state.selected = SelectedEntity::None;
                    state.marker_edit = None;
                }
            }
            ApiEvent::BuildingCreated(b) => {
                state.selected = SelectedEntity::Building(b.id);
                state.building_edit = Some(b.clone());
                state.marker_edit = None;
                state.line_edit = None;
                state.text_edit = None;
                state.anim_edit = None;
                state.buildings.push(b);
            }
            ApiEvent::BuildingUpdated(b) => {
                state.dirty_building_ids.remove(&b.id);
                if let Some(existing) = state.buildings.iter_mut().find(|x| x.id == b.id) {
                    *existing = b.clone();
                }
                if state.building_edit.as_ref().is_some_and(|e| e.id == b.id) {
                    state.building_edit = Some(b);
                }
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    if state.saving_pending_count == 0 && state.unsaved_change_count() == 0 {
                        state.status_banner =
                            Some("Semua perubahan skenario berhasil disimpan!".into());
                    }
                } else {
                    state.status_banner = Some("Building disimpan".into());
                }
            }
            ApiEvent::BuildingDeleted(id) => {
                state.dirty_building_ids.remove(&id);
                state.buildings.retain(|b| b.id != id);
                if matches!(state.selected, SelectedEntity::Building(s) if s == id) {
                    state.selected = SelectedEntity::None;
                    state.building_edit = None;
                }
            }
            ApiEvent::LineCreated(l) => {
                state.selected = SelectedEntity::Line(l.id);
                state.line_edit = Some(l.clone());
                state.marker_edit = None;
                state.building_edit = None;
                state.text_edit = None;
                state.anim_edit = None;
                state.lines.push(l);
            }
            ApiEvent::LineUpdated(l) => {
                state.dirty_line_ids.remove(&l.id);
                if let Some(existing) = state.lines.iter_mut().find(|x| x.id == l.id) {
                    *existing = l.clone();
                }
                if state.line_edit.as_ref().is_some_and(|e| e.id == l.id) {
                    state.line_edit = Some(l);
                }
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    if state.saving_pending_count == 0 && state.unsaved_change_count() == 0 {
                        state.status_banner =
                            Some("Semua perubahan skenario berhasil disimpan!".into());
                    }
                } else {
                    state.status_banner = Some("Plot line disimpan".into());
                }
            }
            ApiEvent::LineDeleted(id) => {
                state.dirty_line_ids.remove(&id);
                state.lines.retain(|l| l.id != id);
                if matches!(state.selected, SelectedEntity::Line(s) if s == id) {
                    state.selected = SelectedEntity::None;
                    state.line_edit = None;
                }
            }
            ApiEvent::TextMarkerCreated(t) => {
                state.selected = SelectedEntity::TextMarker(t.id);
                state.text_edit = Some(t.clone());
                state.marker_edit = None;
                state.building_edit = None;
                state.line_edit = None;
                state.anim_edit = None;
                state.text_markers.push(t);
            }
            ApiEvent::TextMarkerUpdated(t) => {
                state.dirty_text_ids.remove(&t.id);
                if let Some(existing) = state.text_markers.iter_mut().find(|x| x.id == t.id) {
                    *existing = t.clone();
                }
                if state.text_edit.as_ref().is_some_and(|e| e.id == t.id) {
                    state.text_edit = Some(t);
                }
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    if state.saving_pending_count == 0 && state.unsaved_change_count() == 0 {
                        state.status_banner =
                            Some("Semua perubahan skenario berhasil disimpan!".into());
                    }
                } else {
                    state.status_banner = Some("Label teks disimpan".into());
                }
            }
            ApiEvent::TextMarkerDeleted(id) => {
                state.dirty_text_ids.remove(&id);
                state.text_markers.retain(|t| t.id != id);
                if matches!(state.selected, SelectedEntity::TextMarker(s) if s == id) {
                    state.selected = SelectedEntity::None;
                    state.text_edit = None;
                }
            }
            ApiEvent::AnimCreated(a) => {
                let anim_id = a.id;
                let anim_name = a.name.clone();
                let is_audio = twg_shared::audio_anim::is_audio_anim(&a);
                let is_billboard = twg_shared::billboard_anim::is_billboard_anim(&a);
                let is_camera = twg_shared::camera_anim::is_camera_anim(&a);
                let is_camera_cinematic = twg_shared::camera_anim::is_camera_cinematic_anim(&a);
                let is_environment = twg_shared::environment_anim::is_environment_anim(&a);
                let is_particle = twg_shared::particle_anim::is_particle_anim(&a);
                let is_traffic = twg_shared::traffic_anim::is_traffic_anim(&a);
                let is_traffic_signal = twg_shared::traffic_anim::is_traffic_signal_anim(&a);
                let is_traffic_queue = twg_shared::traffic_queue::is_traffic_queue_anim(&a);
                let is_traffic_gridlock = twg_shared::traffic_queue::is_traffic_gridlock_anim(&a);
                let is_traffic_manual = twg_shared::traffic_queue::is_traffic_manual_anim(&a);
                let is_traffic_diversion =
                    twg_shared::traffic_diversion::is_traffic_diversion_anim(&a);
                let is_traffic_staging =
                    twg_shared::traffic_staging::is_traffic_staging_anim(&a);
                let is_traffic_gate = twg_shared::traffic_gate::is_traffic_gate_anim(&a);
                let is_traffic_boarding =
                    twg_shared::traffic_boarding::is_traffic_boarding_anim(&a);
                let is_traffic_link = twg_shared::traffic_link::is_traffic_link_anim(&a);
                let is_traffic_port = twg_shared::traffic_port::is_traffic_port_anim(&a);
                let is_traffic_corridor =
                    twg_shared::traffic_corridor::is_traffic_corridor_anim(&a);
                let is_shoot = twg_shared::shoot_anim::is_shoot_anim(&a);
                let is_pointer = twg_shared::pointer_anim::is_pointer_arrow_anim(&a);
                let is_model_action = twg_shared::model_action_anim::is_model_action_anim(&a);
                let is_dialog = twg_shared::dialog_anim::is_dialog_anim(&a);
                let is_tactical_arrow =
                    twg_shared::tactical_arrow_anim::is_tactical_arrow_anim(&a);
                let is_hud_banner = twg_shared::hud_banner_anim::is_hud_banner_anim(&a);
                let spawn_hide_act = twg_shared::spawn_hide_anim::spawn_hide_action(&a);
                let is_spawn_hide = spawn_hide_act.is_some();
                let group_mode_opt = twg_shared::group_anim::group_anim_mode(&a);
                let is_group = group_mode_opt.is_some();
                let is_multi = twg_shared::route_formation::is_multi_route_anim(&a);
                let bound_empty = twg_shared::route_formation::anim_bound_marker_ids(&a).is_empty();
                let needs_marker_pick = !is_particle
                    && !twg_shared::audio_anim::is_audio_anim(&a)
                    && !is_billboard
                    && !is_camera
                    && !is_environment
                    && !is_traffic
                    && !is_traffic_signal
                    && !is_traffic_queue
                    && !is_traffic_diversion
                    && !is_traffic_staging
                    && !is_traffic_gate
                    && !is_traffic_boarding
                    && !is_traffic_link
                    && !is_traffic_port
                    && !is_traffic_corridor
                    && !is_shoot
                    && !is_pointer
                    && !is_model_action
                    && !is_dialog
                    && !is_tactical_arrow
                    && !is_hud_banner
                    && !is_spawn_hide
                    && !is_group
                    && bound_empty;
                playback.active_anim_id = Some(anim_id);
                state.selected = SelectedEntity::Anim(anim_id);
                state.anim_edit = Some(a.clone());
                state.marker_edit = None;
                state.building_edit = None;
                state.line_edit = None;
                state.text_edit = None;
                state.anims.push(a);
                state.sort_anims_by_order();
                if is_audio {
                    state.status_banner = Some(format!("Play Suara '{anim_name}' dibuat — pilih Sound dari Assets di Inspector."));
                } else if is_tactical_arrow {
                    state.status_banner = Some(format!(
                        "Panah Taktis '{anim_name}' dibuat — atur warna, lebar, kurva & kecepatan aliran di Inspector!"
                    ));
                } else if is_hud_banner {
                    state.status_banner = Some(format!(
                        "HUD Banner / Running Text '{anim_name}' dibuat — atur teks, tema warna & durasi di Inspector!"
                    ));
                } else if is_dialog {
                    state.dialog_preview_line_idx = Some((anim_id, 0));
                    state.status_banner = Some(format!(
                        "Animasi Dialog '{anim_name}' dibuat — atur baris percakapan, durasi, jeda & gaya balon di Inspector!"
                    ));
                } else if is_model_action {
                    state.status_banner = Some(format!(
                        "Aksi Model 3D '{anim_name}' dibuat — pilih klip aksi & mode putar (Loop / Tahan Pose / Kembali Idle) di Inspector!"
                    ));
                } else if is_billboard {
                    state.status_banner = Some(format!(
                        "Billboard / Videotron '{anim_name}' dipasang — pilih Gambar/Video di Inspector, atau geser/putar/skala via Gizmo (2: Move, 3: Rotate, 4: Scale)!"
                    ));
                } else if is_camera {
                    if is_camera_cinematic && state.cinematic_add_point_on_next_create {
                        state.cinematic_add_point_on_next_create = false;
                        state.cinematic_add_point_for_anim_id = Some(anim_id);
                        state.tool_mode = ToolMode::AddCameraCinematicPoint;
                        state.status_banner = Some(format!(
                            "Camera Cinematic '{anim_name}' dibuat — Klik titik-titik jalur di peta 3D (Esc selesai)."
                        ));
                    } else {
                        state.cinematic_add_point_on_next_create = false;
                        state.status_banner = Some(format!(
                            "Animasi Kamera '{anim_name}' dibuat — atur posisi, zoom, pitch, bearing atau titik jalur di Inspector!"
                        ));
                    }
                } else if is_environment {
                    state.status_banner = Some(format!(
                        "Simulasi Lingkungan '{anim_name}' dibuat — atur ombak, ketinggian air, intensitas hujan, angin & petir di Inspector!"
                    ));
                } else if is_particle {
                    state.particle_preview_reset_nonce =
                        state.particle_preview_reset_nonce.wrapping_add(1);
                    state.status_banner = Some(format!(
                        "Partikel '{anim_name}' diletakkan — geser posisi via Move Gizmo (X / Alt / Z) atau ubah setting di Inspector!"
                    ));
                } else if is_traffic_signal {
                    state.status_banner = Some(format!(
                        "Lalu Lintas Lampu Merah '{anim_name}' dibuat — tambah jalur lain lalu klik '+ Pasang Lampu Merah' atau 'Auto-Pasang di Simpang' di Inspector!"
                    ));
                } else if is_traffic {
                    state.status_banner = Some(format!(
                        "Simulasi Traffic '{anim_name}' dibuat — tambah jalur balik / atur pool kendaraan di Inspector lalu klik Preview!"
                    ));
                } else if is_traffic_queue {
                    state.status_banner = Some(if is_traffic_gridlock {
                        format!(
                            "Macet Total & Urai '{anim_name}' dibuat — sekarang gambar Jalur Lancar untuk Jalur A di Inspector!"
                        )
                    } else if is_traffic_manual {
                        format!(
                            "Kontrol Simpang Manual '{anim_name}' dibuat — sekarang gambar Jalur Lancar untuk Jalur A di Inspector!"
                        )
                    } else {
                        format!(
                            "Antrean & Urai Simpang '{anim_name}' dibuat — sekarang gambar Jalur Lancar untuk Jalur A di Inspector!"
                        )
                    });
                } else if is_traffic_diversion {
                    state.status_banner = Some(format!(
                        "Pengalihan Arus '{anim_name}' dibuat — sekarang gambar Jalur Utama & Jalur Alternatif di Inspector!"
                    ));
                } else if is_traffic_staging {
                    state.status_banner = Some(format!(
                        "Antrean Berantai '{anim_name}' dibuat — lanjutkan menggambar Jalur 2-3, Pasangan 4-5 & 5-6, dan Jalur 6-7 di Inspector!"
                    ));
                } else if is_traffic_gate {
                    state.status_banner = Some(format!(
                        "Gate Tiket '{anim_name}' dibuat — klik '+ Duplikat Gardu Sejajar' atau atur mode Lancar/Macet & posisi palang di Inspector!"
                    ));
                } else if is_traffic_boarding {
                    state.status_banner = Some(format!(
                        "Masuk Kapal / Gedung '{anim_name}' dibuat — lengkapi jalur Pink/Biru/Merah dan Pool Kapal atau Kapasitas Gedung di Inspector!"
                    ));
                } else if is_traffic_port {
                    state.status_banner = Some(format!(
                        "Pelabuhan Terpadu '{anim_name}' dibuat — klik 'Preset Gilimanuk (4 MB + 3 LCM)' lalu gambar jalur Zona 1..4 di Inspector!"
                    ));
                } else if is_traffic_corridor {
                    state.status_banner = Some(format!(
                        "Rute Salip & Tahan '{anim_name}' dibuat — atur kecepatan acak, durasi Tahan/Lepas, dan sambungan Gate Pelabuhan di Inspector!"
                    ));
                } else if is_shoot {
                    let kind_label = twg_shared::shoot_anim::shoot_anim_kind(
                        state.anims.iter().find(|x| x.id == anim_id).unwrap(),
                    )
                    .map(|k| k.label())
                    .unwrap_or("Shoot");
                    state.shoot_preview_reset_nonce =
                        state.shoot_preview_reset_nonce.wrapping_add(1);
                    state.status_banner = Some(format!(
                        "Animasi {kind_label} '{anim_name}' dibuat — live preview aktif di peta! Atur parameter di Inspector."
                    ));
                } else if is_pointer {
                    state.status_banner = Some(format!(
                        "Panah Penunjuk 3D '{anim_name}' dibuat — live preview aktif di peta! Atur ukuran, warna & teks di Inspector."
                    ));
                } else if let Some(act) = spawn_hide_act {
                    if bound_empty {
                        state.picking_spawn_hide_for_anim_id = Some(anim_id);
                        state.tool_mode = ToolMode::PickSpawnHideMarker;
                        state.status_banner = Some(format!(
                            "Animasi {} '{anim_name}' dibuat! Klik 1 atau beberapa Marker / Objek 3D di peta untuk memilih target (Enter / Esc selesai).",
                            act.short_tag()
                        ));
                    } else {
                        state.status_banner = Some(format!(
                            "Animasi {} '{anim_name}' disimpan — atur transisi di Inspector atau tekan Play Skenario!",
                            act.short_tag()
                        ));
                    }
                } else if let Some(gm) = group_mode_opt {
                    state.status_banner = Some(format!(
                        "Grup {} '{anim_name}' dibuat — tambahkan animasi anggota di Inspector!",
                        gm.short_tag()
                    ));
                } else if needs_marker_pick {
                    state.picking_marker_for_anim_id = Some(anim_id);
                    state.tool_mode = ToolMode::PickRouteMarker;
                    state.status_banner = Some(if is_multi {
                        format!(
                            "Garis '{anim_name}' dibuat! Klik beberapa Model 3D / Unit di peta untuk dimasukkan ke formasi (Enter / Esc selesai)."
                        )
                    } else {
                        format!(
                            "Garis '{anim_name}' dibuat! Sekarang klik Model 3D / Unit di peta untuk mengikat rute ini."
                        )
                    });
                } else {
                    state.status_banner =
                        Some("Rute animasi disimpan — tekan Play Skenario untuk test!".into());
                }
            }
            ApiEvent::AnimUpdated(a) => {
                state.dirty_anim_ids.remove(&a.id);
                if let Some(existing) = state.anims.iter_mut().find(|x| x.id == a.id) {
                    *existing = a.clone();
                }
                state.sort_anims_by_order();
                if state.anim_edit.as_ref().is_some_and(|e| e.id == a.id) {
                    state.anim_edit = Some(a);
                }
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    if state.saving_pending_count == 0 && state.unsaved_change_count() == 0 {
                        state.status_banner =
                            Some("Semua perubahan skenario berhasil disimpan!".into());
                    }
                } else {
                    state.status_banner = Some("Animasi rute diperbarui".into());
                }
            }
            ApiEvent::AnimDeleted(id) => {
                state.dirty_anim_ids.remove(&id);
                state.anims.retain(|a| a.id != id);
                if matches!(state.selected, SelectedEntity::Anim(s) if s == id) {
                    state.selected = SelectedEntity::None;
                    state.anim_edit = None;
                }
            }
            ApiEvent::ModelAssetCreated(dto) => {
                let id = dto.id;
                let is_op_import = dto.operasi_id.is_some();
                let files: Vec<_> = dto.all_files().into_iter().cloned().collect();
                state.model_assets.retain(|m| m.id != id);
                state.model_assets.push(dto.clone());
                state.model_assets.sort_by(|a, b| {
                    a.category.cmp(&b.category).then_with(|| a.name.cmp(&b.name))
                });
                state.refresh_category_counts();
                state.rebuild_catalog_from_assets();
                if is_op_import {
                    state.import_panel.reset_upload_fields();
                    state.import_panel.show_upload_form = false;
                    state.import_panel.success = Some(format!(
                        "Model 3D '{}' berhasil di-import untuk Operasi ini!",
                        dto.name
                    ));
                    state.set_plot_import_preview_model(id);
                } else {
                    state.select_asset(id);
                    state.asset_form.success = Some(format!(
                        "Model '{}' berhasil ditambahkan & dikonversi (LOD0 + LOD2)!",
                        dto.name
                    ));
                }
                state.status_banner = Some(format!("Model '{}' ditambahkan ke server", dto.name));
                state.preview_reload_nonce = state.preview_reload_nonce.wrapping_add(1);
                sync_bridge.send(AssetSyncCommand::PriorityDownload {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                    files,
                });
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::ModelAssetUpdated(dto) => {
                let id = dto.id;
                let files: Vec<_> = dto.all_files().into_iter().cloned().collect();
                if let Some(existing) = state.model_assets.iter_mut().find(|m| m.id == id) {
                    *existing = dto.clone();
                } else {
                    state.model_assets.push(dto.clone());
                }
                state.model_assets.sort_by(|a, b| {
                    a.category.cmp(&b.category).then_with(|| a.name.cmp(&b.name))
                });
                state.refresh_category_counts();
                state.rebuild_catalog_from_assets();
                state.asset_form.load_from_asset(&dto);
                state.asset_form.success = Some(format!(
                    "Model '{}' diperbarui (v{}) — sinkronisasi offline...",
                    dto.name, dto.version
                ));
                state.status_banner = Some(format!("Model '{}' diperbarui", dto.name));
                state.preview_reload_nonce = state.preview_reload_nonce.wrapping_add(1);
                sync_bridge.send(AssetSyncCommand::PriorityDownload {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                    files,
                });
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::ModelAssetDeleted(id) => {
                state.model_assets.retain(|m| m.id != id);
                state.refresh_category_counts();
                state.rebuild_catalog_from_assets();
                state.asset_form.submitting = false;
                state.asset_form.confirm_delete_id = None;
                state.asset_form_mode = AssetFormMode::Inspect;
                state.import_panel.submitting = false;
                state.import_panel.confirm_delete_id = None;
                if state.import_panel.preview_model_id == Some(id) {
                    state.import_panel.preview_model_id = None;
                    state.import_panel.close_preview();
                }
                if state.selected_asset_id == Some(id) {
                    state.selected_asset_id = state.model_assets.first().map(|m| m.id);
                    if let Some(next) = state.selected_asset().cloned() {
                        state.asset_form.load_from_asset(&next);
                    }
                }
                state.asset_form.success = Some("Model berhasil dihapus dari server.".into());
                state.import_panel.success = Some("Model 3D berhasil dihapus.".into());
                state.status_banner = Some("Model dihapus — menyinkronkan cache lokal".into());
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::ModelAssetError(err) => {
                state.asset_form.submitting = false;
                state.asset_form.error = Some(err.clone());
                state.import_panel.submitting = false;
                state.import_panel.error = Some(err.clone());
                state.status_banner = Some(err);
            }
            ApiEvent::ModelCategoryCreated(dto) => {
                let entry = twg_shared::models::ModelCategoryCount::from_dto(&dto);
                state.model_categories.retain(|c| c.category != dto.slug);
                state.model_categories.push(entry);
                state.model_categories.sort_by(|a, b| {
                    a.sort_order
                        .cmp(&b.sort_order)
                        .then_with(|| a.category.cmp(&b.category))
                });
                state.refresh_category_counts();
                let next_sort = state
                    .model_categories
                    .iter()
                    .map(|c| c.sort_order)
                    .max()
                    .unwrap_or(70)
                    + 10;
                state.category_form.submitting = false;
                state.category_form.error = None;
                state.category_form.success = Some(format!(
                    "Kategori '{}' ({}) berhasil ditambahkan!",
                    dto.name, dto.slug
                ));
                state.category_form.new_name.clear();
                state.category_form.new_slug.clear();
                state.category_form.slug_manually_edited = false;
                state.category_form.new_supports_idle_walk = false;
                state.category_form.new_default_scale = 3.5;
                state.category_form.new_sort_order = next_sort;
                state.status_banner = Some(format!("Kategori '{}' ditambahkan", dto.slug));
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::ModelCategoryUpdated(dto) => {
                let entry = twg_shared::models::ModelCategoryCount::from_dto(&dto);
                if let Some(existing) = state
                    .model_categories
                    .iter_mut()
                    .find(|c| c.category == dto.slug)
                {
                    *existing = entry;
                } else {
                    state.model_categories.push(entry);
                }
                state.model_categories.sort_by(|a, b| {
                    a.sort_order
                        .cmp(&b.sort_order)
                        .then_with(|| a.category.cmp(&b.category))
                });
                state.refresh_category_counts();
                state.category_form.submitting = false;
                state.category_form.editing_slug = None;
                state.category_form.error = None;
                state.category_form.success = Some(format!(
                    "Kategori '{}' berhasil diperbarui!",
                    dto.slug
                ));
                state.status_banner = Some(format!("Kategori '{}' diperbarui", dto.slug));
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::ModelCategoryDeleted(slug) => {
                state.model_categories.retain(|c| c.category != slug);
                if state.asset_category_filter == slug {
                    state.asset_category_filter = "all".to_string();
                }
                if state.catalog_category == slug {
                    state.catalog_category = "all".to_string();
                }
                state.category_form.submitting = false;
                state.category_form.confirm_delete_slug = None;
                if state.category_form.editing_slug.as_deref() == Some(slug.as_str()) {
                    state.category_form.editing_slug = None;
                }
                state.category_form.error = None;
                state.category_form.success = Some(format!("Kategori '{slug}' berhasil dihapus."));
                state.status_banner = Some(format!("Kategori '{slug}' dihapus"));
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::ModelCategoryError(err) => {
                state.category_form.submitting = false;
                state.category_form.error = Some(err.clone());
                state.status_banner = Some(err);
            }
            ApiEvent::NominatimResults(items) => {
                state.skenario_table.geocode_loading = false;
                state.skenario_table.geocode_error = if items.is_empty() {
                    Some("Lokasi tidak ditemukan di Nominatim OSM.".into())
                } else {
                    None
                };
                state.skenario_table.geocode_results = items;
            }
            ApiEvent::NominatimError(err) => {
                state.skenario_table.geocode_loading = false;
                state.skenario_table.geocode_error = Some(err);
            }
            ApiEvent::FloorPlanUploaded {
                target,
                url,
                filename,
                width_px,
                height_px,
            } => {
                use crate::net::client::FloorPlanUploadTarget;
                let aspect_ratio = match (width_px, height_px) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => Some((h as f64) / (w as f64)),
                    _ => None,
                };
                match target {
                    FloorPlanUploadTarget::SkenarioForm => {
                        state.skenario_table.form_floor_plan_url = Some(url);
                        if let Some(ratio) = aspect_ratio {
                            let w_m = state.skenario_table.form_floor_plan_width_m.clamp(5.0, 4000.0);
                            state.skenario_table.form_floor_plan_height_m =
                                (w_m * ratio).clamp(5.0, 4000.0);
                        }
                        state.skenario_table.form_floor_plan_uploading = false;
                        state.skenario_table.form_floor_plan_error = None;
                        state.skenario_table.map_preview_dirty = true;
                    }
                    FloorPlanUploadTarget::ActiveSkenario => {
                        state.floor_plan_uploading = false;
                        state.floor_plan_error = None;
                        if let Some(sk) = &mut state.active_skenario {
                            sk.indoor_config.floor_plan_url = Some(url);
                            let w_m = sk
                                .indoor_config
                                .floor_plan_width_m
                                .unwrap_or(100.0)
                                .clamp(5.0, 4000.0);
                            sk.indoor_config.floor_plan_width_m = Some(w_m);
                            if let Some(ratio) = aspect_ratio {
                                sk.indoor_config.floor_plan_height_m =
                                    Some((w_m * ratio).clamp(5.0, 4000.0));
                            } else if sk.indoor_config.floor_plan_height_m.is_none() {
                                sk.indoor_config.floor_plan_height_m = Some(100.0);
                            }
                            if sk.indoor_config.floor_plan_rotation_deg.is_none() {
                                sk.indoor_config.floor_plan_rotation_deg = Some(0.0);
                            }
                            if sk.indoor_config.floor_plan_opacity.is_none() {
                                sk.indoor_config.floor_plan_opacity = Some(1.0);
                            }
                            state.skenario_dirty = true;
                        }
                    }
                }
                state.status_banner = Some(format!("Floor Plan '{filename}' berhasil diunggah."));
            }
            ApiEvent::FloorPlanUploadError { target, message } => {
                use crate::net::client::FloorPlanUploadTarget;
                match target {
                    FloorPlanUploadTarget::SkenarioForm => {
                        state.skenario_table.form_floor_plan_uploading = false;
                        state.skenario_table.form_floor_plan_error = Some(message.clone());
                    }
                    FloorPlanUploadTarget::ActiveSkenario => {
                        state.floor_plan_uploading = false;
                        state.floor_plan_error = Some(message.clone());
                    }
                }
                state.status_banner = Some(message);
            }
            ApiEvent::MediaAssetCreated(dto) => {
                let id = dto.id;
                let is_op_import = dto.operasi_id.is_some();
                let media_type = dto.media_type;
                let files: Vec<_> = dto.all_files().into_iter().cloned().collect();
                state.media_assets.retain(|m| m.id != id);
                state.media_assets.push(dto.clone());
                state.media_assets.sort_by(|a, b| {
                    a.media_type
                        .as_str()
                        .cmp(b.media_type.as_str())
                        .then_with(|| a.name.cmp(&b.name))
                });
                if is_op_import {
                    state.import_panel.reset_upload_fields();
                    state.import_panel.show_upload_form = false;
                    state.import_panel.success = Some(format!(
                        "{} '{}' berhasil di-import untuk Operasi ini!",
                        dto.media_type.label(),
                        dto.name
                    ));
                    state.set_plot_import_preview_media(id, media_type);
                } else {
                    state.select_media(id);
                    state.media_form.success = Some(format!(
                        "{} '{}' berhasil diunggah ke server!",
                        dto.media_type.label(),
                        dto.name
                    ));
                }
                state.status_banner = Some(format!("Media '{}' ditambahkan", dto.name));
                state.media_reload_nonce = state.media_reload_nonce.wrapping_add(1);
                sync_bridge.send(AssetSyncCommand::PriorityDownload {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                    files,
                });
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::MediaAssetUpdated(dto) => {
                let id = dto.id;
                let files: Vec<_> = dto.all_files().into_iter().cloned().collect();
                if let Some(existing) = state.media_assets.iter_mut().find(|m| m.id == id) {
                    *existing = dto.clone();
                } else {
                    state.media_assets.push(dto.clone());
                }
                state.media_assets.sort_by(|a, b| {
                    a.media_type
                        .as_str()
                        .cmp(b.media_type.as_str())
                        .then_with(|| a.name.cmp(&b.name))
                });
                state.media_form.load_from_media(&dto);
                let extra = if let (Some(aw), Some(ah)) = (dto.active_width, dto.active_height) {
                    format!(" ({aw}x{ah})")
                } else {
                    String::new()
                };
                state.media_form.success = Some(format!(
                    "'{}' diperbarui{extra} — v{} (sinkronisasi offline...)",
                    dto.name, dto.version
                ));
                state.status_banner = Some(format!("Media '{}' diperbarui", dto.name));
                state.media_reload_nonce = state.media_reload_nonce.wrapping_add(1);
                sync_bridge.send(AssetSyncCommand::PriorityDownload {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                    files,
                });
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::MediaAssetDeleted(id) => {
                state.media_assets.retain(|m| m.id != id);
                state.media_form.submitting = false;
                state.media_form.confirm_delete_id = None;
                state.media_form_mode = MediaFormMode::Inspect;
                state.import_panel.submitting = false;
                state.import_panel.confirm_delete_id = None;
                if state.import_panel.preview_media_id == Some(id) {
                    state.import_panel.preview_media_id = None;
                    state.import_panel.close_preview();
                }
                state.ensure_media_selection_for_section();
                state.media_form.success = Some("Media asset berhasil dihapus dari server.".into());
                state.import_panel.success = Some("Media berhasil dihapus.".into());
                state.status_banner = Some("Media dihapus — menyinkronkan cache lokal".into());
                state.media_reload_nonce = state.media_reload_nonce.wrapping_add(1);
                sync_bridge.send(AssetSyncCommand::SyncWithServer {
                    server_url: state.server_url.clone(),
                    local_root: state.assets_root.clone(),
                });
            }
            ApiEvent::MediaAssetError(err) => {
                state.media_form.submitting = false;
                state.media_form.error = Some(err.clone());
                state.import_panel.submitting = false;
                state.import_panel.error = Some(err.clone());
                state.status_banner = Some(err);
            }
            ApiEvent::Error(err) => {
                if plot_save && state.saving_pending_count > 0 {
                    state.saving_pending_count -= 1;
                    state.pending_plot_exit = None;
                }
                state.skenario_table.pending_open_plot_id = None;
                state.status_banner = Some(err);
            }
        }
    }

    for evt in ws.drain_events() {
        match evt {
            WsInEvent::Connected => {
                state.ws_connected = true;
                state.push_log("system", "ws_connected", "WebSocket stream active");
            }
            WsInEvent::Disconnected(reason) => {
                state.ws_connected = false;
                state.online_operators.clear();
                state.push_log("system", "ws_disconnected", reason);
            }
            WsInEvent::OnlineUsers(ops) => {
                state.online_operators = ops;
            }
            WsInEvent::AssetsChanged {
                operasi_id,
                kind,
                actor_username,
                ..
            } => {
                if !state.offline_preview {
                    sync_bridge.send(AssetSyncCommand::SyncWithServer {
                        server_url: state.server_url.clone(),
                        local_root: state.assets_root.clone(),
                    });
                    let is_other_actor = state
                        .current_user
                        .as_ref()
                        .is_none_or(|u| u.username != actor_username);
                    if is_other_actor
                        && (operasi_id.is_none() || operasi_id == state.active_operasi_id())
                    {
                        state.status_banner = Some(format!(
                            "Aset ({kind}) diperbarui oleh @{actor_username} — sinkronisasi otomatis..."
                        ));
                    }
                }
            }
            WsInEvent::Error(msg) => {
                state.push_log("ws", "error", msg);
            }
            WsInEvent::BigScreenState(live) => {
                if !state.is_big_screen() {
                    continue;
                }
                if state.big_screen.skip_next_cached_state {
                    state.big_screen.skip_next_cached_state = false;
                    continue;
                }
                state.big_screen.loaded_by_actor = Some(live.actor_username.clone());
                let cur_id = state.active_skenario.as_ref().map(|s| s.id);
                if cur_id != Some(live.skenario_id) {
                    state.big_screen.pending_skenario_id = Some(live.skenario_id);
                    state.big_screen.pending_camera_payload = live.camera;
                    if let Some(auth) = current_auth(&state) {
                        api.send(ApiCommand::LoadBundle {
                            auth,
                            skenario_id: live.skenario_id,
                        });
                    }
                } else if let Some(cam_payload) = live.camera
                    && let Ok(mut tcam) = cam_q.single_mut()
                {
                    apply_remote_camera_payload(&state.geo_anchor, &mut tcam, &cam_payload);
                }
            }
            WsInEvent::Broadcast(msg) => {
                state.push_ws_broadcast(&msg);

                // Anti-echo: ignore commands sent by this exact device
                if !msg.actor_device_id.is_empty() && msg.actor_device_id == state.device_id {
                    continue;
                }

                // Strict session isolation: Plot Editor (`LocalPreview`) and CRUD screens NEVER
                // react to live Tactical / Layar Besar broadcasts!
                let is_big = state.is_big_screen();
                let is_live = state.is_tactical_live();
                if !is_big && !is_live {
                    continue;
                }

                let active_sk_id = state.active_skenario.as_ref().map(|s| s.id);

                // 1. Remote Scenario Load / Reload commands (can arrive even before scenario matches on Layar Besar)
                match msg.command.as_str() {
                    "load_skenario" => {
                        if is_big
                            && let Some(auth) = current_auth(&state)
                        {
                            state.big_screen.skip_next_cached_state = false;
                            state.big_screen.loaded_by_actor = Some(msg.actor_username.clone());
                            state.big_screen.pending_skenario_id = Some(msg.skenario_id);
                            state.big_screen.pending_camera_payload = None;
                            api.send(ApiCommand::LoadBundle {
                                auth,
                                skenario_id: msg.skenario_id,
                            });
                        }
                        continue;
                    }
                    "reload_skenario" | "reload" => {
                        if (is_big || (is_live && active_sk_id == Some(msg.skenario_id)))
                            && let Some(auth) = current_auth(&state)
                        {
                            play_rts.reset_all();
                            if is_big {
                                state.big_screen.skip_next_cached_state = false;
                                state.big_screen.loaded_by_actor =
                                    Some(msg.actor_username.clone());
                                state.big_screen.pending_skenario_id = Some(msg.skenario_id);
                                state.big_screen.pending_camera_payload = None;
                            } else if is_live {
                                state.tactical_page.pending_open_tactical_id =
                                    Some(msg.skenario_id);
                                state.tactical_page.pending_broadcast_big_screen = None;
                            }
                            api.send(ApiCommand::LoadBundle {
                                auth,
                                skenario_id: msg.skenario_id,
                            });
                        }
                        continue;
                    }
                    _ => {}
                }

                // 2. All other live commands apply ONLY to the active scenario
                if active_sk_id != Some(msg.skenario_id) {
                    continue;
                }

                match msg.command.as_str() {
                    "camera_sync" => {
                        // Camera movement from Admin / Admin Satker ONLY affects Layar Besar
                        // (other Tactical operators keep independent camera control).
                        if is_big
                            && let Ok(mut tcam) = cam_q.single_mut()
                        {
                            apply_remote_camera_payload(&state.geo_anchor, &mut tcam, &msg.payload);
                        }
                    }
                    "play_anim" => {
                        if let Some(spd) = msg
                            .payload
                            .get("speed_multiplier")
                            .and_then(|v| v.as_f64())
                        {
                            playback.speed_multiplier = (spd as f32).clamp(0.25, 4.0);
                        }
                        let target_aid = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok());
                        let play_all = msg
                            .payload
                            .get("play_all")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        if let Some(aid) = target_aid {
                            if playback.track_status(aid) == state::AnimRunStatus::Paused {
                                playback.resume_anim_tree(aid, &state.anims);
                            } else {
                                playback.play_anim(aid);
                            }
                        } else if play_all {
                            playback.play_all_routes(&state.anims);
                        }
                    }
                    "play_all_anim" => {
                        if let Some(spd) = msg
                            .payload
                            .get("speed_multiplier")
                            .and_then(|v| v.as_f64())
                        {
                            playback.speed_multiplier = (spd as f32).clamp(0.25, 4.0);
                        }
                        playback.play_all_routes(&state.anims);
                    }
                    "pause_anim" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        {
                            playback.pause_anim_tree(aid, &state.anims);
                        } else {
                            let ids: Vec<uuid::Uuid> = playback.tracks.keys().copied().collect();
                            for aid in ids {
                                playback.pause_anim(aid);
                            }
                        }
                    }
                    "stop_anim" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        {
                            playback.stop_anim_tree(aid, &state.anims);
                        } else {
                            playback.stop_all_routes(&state.anims);
                        }
                    }
                    "stop_all_anim" => {
                        playback.stop_all_routes(&state.anims);
                    }
                    "traffic_queue_clear" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.trigger_queue_clearance(aid, trig);
                        }
                    }
                    "traffic_queue_manual" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            && let Some(act_val) = msg.payload.get("manual_action")
                            && let Ok(act) = serde_json::from_value::<
                                twg_shared::traffic_queue::QueueManualAction,
                            >(act_val.clone())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.push_queue_manual_action(aid, act, trig);
                        }
                    }
                    "traffic_diversion_toggle" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            && let Some(is_div) =
                                msg.payload.get("is_diverted").and_then(|v| v.as_bool())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.push_diversion_toggle(aid, is_div, trig);
                        }
                    }
                    "traffic_staging_action" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            && let Some(act_val) = msg.payload.get("staging_action")
                            && let Ok(act) = serde_json::from_value::<
                                twg_shared::traffic_staging::StagingLiveAction,
                            >(act_val.clone())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.push_staging_action(aid, act, trig);
                        }
                    }
                    "traffic_gate_action" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            && let Some(act_val) = msg.payload.get("gate_action")
                            && let Ok(act) = serde_json::from_value::<
                                twg_shared::traffic_gate::GateLiveAction,
                            >(act_val.clone())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.push_gate_action(aid, act, trig);
                        }
                    }
                    "traffic_boarding_action" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            && let Some(act_val) = msg.payload.get("boarding_action")
                            && let Ok(act) = serde_json::from_value::<
                                twg_shared::traffic_boarding::BoardingLiveAction,
                            >(act_val.clone())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.push_boarding_action(aid, act, trig);
                        }
                    }
                    "traffic_corridor_action" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            && let Some(act_val) = msg.payload.get("corridor_action")
                            && let Ok(act) = serde_json::from_value::<
                                twg_shared::traffic_corridor::CorridorLiveAction,
                            >(act_val.clone())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.push_corridor_action(aid, act, trig);
                        }
                    }
                    "traffic_port_action" => {
                        if let Some(aid) = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            && let Some(act_val) = msg.payload.get("port_action")
                            && let Ok(act) = serde_json::from_value::<
                                twg_shared::traffic_port::PortLiveAction,
                            >(act_val.clone())
                        {
                            let trig = msg
                                .payload
                                .get("trigger_elapsed_sec")
                                .and_then(|v| v.as_f64());
                            playback.push_port_action(aid, act, trig);
                        }
                    }
                    "water_sink_play" => {
                        let aid = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok());
                        let mid = msg
                            .payload
                            .get("marker_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            .or(msg.marker_id);
                        if let (Some(aid), Some(mid)) = (aid, mid) {
                            playback.trigger_water_sink(aid, mid);
                        }
                    }
                    "water_sink_reset" => {
                        let aid = msg
                            .payload
                            .get("anim_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok());
                        let mid = msg
                            .payload
                            .get("marker_id")
                            .and_then(|v| v.as_str())
                            .and_then(|s| uuid::Uuid::parse_str(s).ok())
                            .or(msg.marker_id);
                        if let (Some(aid), Some(mid)) = (aid, mid) {
                            playback.reset_water_sink(aid, mid);
                        }
                    }
                    "set_speed" => {
                        if let Some(spd) = msg
                            .payload
                            .get("speed_multiplier")
                            .and_then(|v| v.as_f64())
                        {
                            playback.speed_multiplier = (spd as f32).clamp(0.25, 4.0);
                        }
                    }
                    "rts_move" => {
                        play_rts.apply_remote_rts_move(&state, &overrides, &msg.payload);
                    }
                    "gizmo_move" => {
                        if let Some(mid) = msg.marker_id {
                            play_rts.apply_remote_gizmo_move(mid, &msg.payload);
                        }
                    }
                    "reset_positions" => {
                        play_rts.reset_positions();
                    }
                    "move_marker" => {
                        if let Some(mid) = msg.marker_id
                            && let Some(m) = state.markers.iter_mut().find(|x| x.id == mid)
                        {
                            if let Some(lng) = msg.payload.get("lng").and_then(|v| v.as_f64()) {
                                m.lng = lng;
                            }
                            if let Some(lat) = msg.payload.get("lat").and_then(|v| v.as_f64()) {
                                m.lat = lat;
                            }
                            if let Some(alt) = msg.payload.get("altitude").and_then(|v| v.as_f64()) {
                                m.altitude = alt;
                            }
                            if let Some(ry) = msg.payload.get("rot_y").and_then(|v| v.as_f64()) {
                                m.rot_y = ry;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn apply_remote_camera_payload(
    geo_anchor: &GeoAnchor,
    tcam: &mut TacticalCamera,
    payload: &serde_json::Value,
) {
    if let (Some(lng), Some(lat)) = (
        payload.get("lng").and_then(|v| v.as_f64()),
        payload.get("lat").and_then(|v| v.as_f64()),
    ) {
        let alt = payload.get("alt").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let local = geo_anchor.lng_lat_alt_to_local(lng, lat, alt);
        tcam.target_local = Vec2::new(local[0], local[2]);
        tcam.target_alt_m = local[1];
    }
    if let Some(pitch) = payload.get("pitch").and_then(|v| v.as_f64()) {
        tcam.pitch_deg = (pitch as f32).clamp(5.0, 82.0);
    }
    if let Some(bearing) = payload.get("bearing").and_then(|v| v.as_f64()) {
        tcam.bearing_deg = (bearing as f32).rem_euclid(360.0);
    }
    if let Some(zoom) = payload.get("zoom").and_then(|v| v.as_f64()) {
        tcam.distance_m = twg_shared::geo::camera_distance_for_zoom(
            zoom,
            820.0,
            45.0_f32.to_radians(),
            geo_anchor.cos_lat,
        );
    }
}
