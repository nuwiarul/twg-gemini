pub mod app_icon;
mod assets_page;
mod audio_anim;
mod billboard_anim;
pub(crate) mod camera_anim;
pub(crate) mod dialog_anim;
pub(crate) mod environment_anim;
pub(crate) mod hud_banner_anim;
pub(crate) mod model_action_anim;
pub(crate) mod tactical_arrow_anim;
pub(crate) mod video_recorder_ui;
mod bottom_bar;
mod formation_pad;
mod graphics_page;
mod import_panel;
mod layar_besar_page;
mod left_panel;
mod login;
mod media_assets_ui;
pub mod nav_bar;
mod operasi_page;
mod overlays;
mod pagination;
pub mod password_input;
mod play_panel;
mod profile_page;
mod right_panel;
mod satker_page;
mod skenario_page;
pub mod spinner;
mod table;
mod tactical_page;
mod terrain_inspector;
mod topbar;
pub(crate) mod traffic_port_inspector;
mod update_page;
mod user_page;
mod view_gizmo;

use bevy::{camera::Viewport, prelude::*, window::PrimaryWindow};
use bevy_egui::{EguiContext, EguiContexts, egui};

use crate::{
    map::camera::{TacticalCamera, screen_pos_to_world_ground},
    net::{
        asset_sync::AssetSyncBridge, client::ApiClientBridge, updater::AppUpdaterBridge,
        ws_client::WsClientBridge,
    },
    scene::{
        asset_preview::AssetPreviewStage,
        basic_mesh::{BasicMeshConfig, BasicMeshShape},
        benchmark::{PerformanceBenchmarkState, draw_benchmark_overlay},
        earthquake_fx::EarthquakeFxPool,
        gizmo::{TransformGizmoState, draw_transform_gizmo},
        markers::{
            MarkerWorldBounds, execute_delete_entity, spawn_basic_mesh_marker,
            spawn_marker_from_catalog, spawn_terrain_marker,
        },
        media_preview::MediaPreviewPlayer,
        play_rts::PlayRtsState,
        playback::PlaybackOverrides,
        plot_line_edit::{PlotLineEditState, draw_plot_line_overlay},
        pointer_arrow::PointerArrowVisualPool,
        polygon_edit::{PolygonEditState, PolygonHoverTarget, draw_polygon_vertex_editor},
        route_edit::{RouteEditState, RouteHoverTarget, draw_route_editor_overlay},
        tactical_arrow::TacticalArrowVisualPool,
        terrain::{TerrainConfig, TerrainHeightCache},
        terrain_sculpt::TerrainSculptState,
        landslide_fx::LandslideFxPool,
        tsunami_fx::TsunamiFxPool,
        video_recorder::VideoRecorderState,
        wind_fx::WindFxPool,
    },
    state::{AppScreen, AppState, PlaybackState, PlotExit, ToolMode, UiPointerState},
};

#[allow(clippy::too_many_arguments)]
pub fn egui_root_system(
    mut commands: Commands,
    mut contexts: EguiContexts,
    time: Res<Time>,
    mut state: ResMut<AppState>,
    (mut playback, mut play_rts, mut recorder, mut bench): (
        ResMut<PlaybackState>,
        ResMut<PlayRtsState>,
        ResMut<VideoRecorderState>,
        ResMut<PerformanceBenchmarkState>,
    ),
    (
        overrides,
        marker_bounds,
        pointer_pool,
        tactical_arrow_pool,
        terrain_cache,
        earthquake_pool,
        wind_pool,
        tsunami_pool,
        landslide_pool,
    ): (
        Res<PlaybackOverrides>,
        Res<MarkerWorldBounds>,
        Res<PointerArrowVisualPool>,
        Res<TacticalArrowVisualPool>,
        Res<TerrainHeightCache>,
        Res<EarthquakeFxPool>,
        Res<WindFxPool>,
        Res<TsunamiFxPool>,
        Res<LandslideFxPool>,
    ),
    gizmo_state: Res<TransformGizmoState>,
    (mut poly_edit, plot_line_edit, mut route_edit, mut terrain_sculpt): (
        ResMut<PolygonEditState>,
        Res<PlotLineEditState>,
        ResMut<RouteEditState>,
        ResMut<TerrainSculptState>,
    ),
    mut preview_stage: ResMut<AssetPreviewStage>,
    mut media_player: ResMut<MediaPreviewPlayer>,
    mut ui_state: ResMut<UiPointerState>,
    (api, ws, sync_bridge, updater): (
        Res<ApiClientBridge>,
        Res<WsClientBridge>,
        Res<AssetSyncBridge>,
        Res<AppUpdaterBridge>,
    ),
    window: Single<&Window, With<PrimaryWindow>>,
    mut cam_q: Query<(&mut Camera, &mut TacticalCamera, &GlobalTransform), Without<EguiContext>>,
) -> Result {
    let ctx = contexts.ctx_mut()?;
    ui_state.overlay_rects.clear();
    ui_state.modal_or_drag_active = false;
    ui_state.egui_claims_pointer = ctx.egui_wants_pointer_input() || ctx.is_pointer_over_egui();
    if crate::platform::IS_MOBILE {
        // Apply touch-friendly sizing & spacing once for Android Tablet / iPad ergonomics.
        let style_init_id = egui::Id::new("twg_mobile_touch_style_applied");
        let applied = ctx.data(|d| d.get_temp::<bool>(style_init_id).unwrap_or(false));
        if !applied {
            ctx.all_styles_mut(|style| {
                style.spacing.interact_size.y = style.spacing.interact_size.y.max(32.0);
                style.spacing.button_padding = egui::vec2(8.0, 6.0);
                style.spacing.item_spacing = egui::vec2(6.0, 6.0);
                // Clean iOS/Android-style floating scrollbars: zero idle vertical strip, sleek 6px while scrolling.
                style.spacing.scroll.floating = true;
                style.spacing.scroll.bar_width = 6.0;
                style.spacing.scroll.floating_width = 0.0;
                style.spacing.scroll.bar_inner_margin = 2.0;
                style.spacing.scroll.bar_outer_margin = 1.0;
                style.visuals.indent_has_left_vline = false;
            });
            ctx.data_mut(|d| d.insert_temp(style_init_id, true));
        }
    }
    let pointer_down = ctx.input(|i| i.pointer.any_down());
    let screen_rect = ctx.viewport_rect();
    let kb_inset = effective_mobile_keyboard_inset(ctx, pointer_down);
    let usable_rect = keyboard_safe_rect_for_inset(screen_rect, kb_inset);
    begin_mobile_keyboard_frame(ctx, kb_inset, pointer_down);
    if crate::platform::IS_MOBILE {
        // Wait for finger release before opening the OS keyboard (prevents touch-up
        // `clicked_elsewhere()` after layout shifts) and debounce closing across brief
        // focus transitions (e.g. tapping from one TextEdit to another).
        sync_mobile_soft_keyboard_debounced(ctx, ctx.egui_wants_keyboard_input(), pointer_down);
    }
    let mut kb_guard = KeyboardFrameGuard {
        ctx: ctx.clone(),
        screen_rect,
        usable_rect,
        kb_inset,
        dismiss_drawn: false,
    };

    let mut viewport_ui = egui::Ui::new(
        ctx.clone(),
        "viewport".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(usable_rect),
    );

    if state.screen == AppScreen::AppUpdate {
        update_page::draw_update_screen(&mut viewport_ui, &mut state, &updater);
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    if state.screen == AppScreen::Login {
        login::draw_login_screen(&mut viewport_ui, &mut state, &api, &sync_bridge);
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        return Ok(());
    }

    // Enforce role-based screen guards:
    // Dedicated Layar Besar accounts (`layar_besar`, `layar_besar_satker`) can ONLY view Layar Besar or Profile.
    if state.is_big_screen_only_role()
        && !matches!(
            state.screen,
            AppScreen::LayarBesar | AppScreen::Profile | AppScreen::Graphics
        )
    {
        nav_bar::enter_layar_besar(&mut state, &mut playback, &ws);
    }
    if state.screen == AppScreen::Assets && !state.can_view_assets_screen() {
        state.screen = AppScreen::Operasis;
    }
    if state.screen == AppScreen::Satkers && !state.can_manage_satkers() {
        state.screen = AppScreen::Operasis;
    }
    if state.screen == AppScreen::Users && !state.can_manage_users() {
        state.screen = AppScreen::Operasis;
    }

    if state.screen == AppScreen::Graphics {
        graphics_page::draw_graphics_screen(
            &mut viewport_ui,
            &mut state,
            &mut playback,
            &mut bench,
            &api,
            &ws,
            &sync_bridge,
        );
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    if state.screen == AppScreen::Profile {
        profile_page::draw_profile_screen(
            &mut viewport_ui,
            &mut state,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        );
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    if state.screen == AppScreen::Operasis {
        operasi_page::draw_operasi_screen(
            &mut viewport_ui,
            ctx,
            &mut state,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        );
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    if state.screen == AppScreen::Satkers {
        satker_page::draw_satker_screen(
            &mut viewport_ui,
            ctx,
            &mut state,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        );
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    if state.screen == AppScreen::Users && !state.is_user_assets_assign_preview_active() {
        user_page::draw_user_screen(
            &mut viewport_ui,
            ctx,
            &mut state,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        );
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    if state.screen == AppScreen::Tactical {
        tactical_page::draw_tactical_screen(
            &mut viewport_ui,
            &mut state,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        );
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    if state.screen == AppScreen::Skenarios && !state.is_skenario_map_preview_active() {
        skenario_page::draw_skenario_screen(
            &mut viewport_ui,
            ctx,
            &mut state,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        );
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        ui_state.viewport_rect_logical = None;
        return Ok(());
    }

    let Ok((mut camera, mut tcam, cam_gtf)) = cam_q.single_mut() else {
        return Ok(());
    };

    if state.is_skenario_map_preview_active() {
        let insets = skenario_page::draw_skenario_form_screen(
            &mut viewport_ui,
            ctx,
            &mut state,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        );
        let center_rect = apply_camera_viewport(
            &mut camera,
            &window,
            bench.render_scale_pct,
            screen_rect,
            insets.left,
            insets.right,
            insets.top,
            insets.bottom + kb_inset,
        );
        ui_state.viewport_rect_logical = Some(center_rect);

        let pointer_in_center = ctx
            .pointer_latest_pos()
            .is_some_and(|p| center_rect.contains(p));
        ui_state.modal_or_drag_active = state.preset_manager.open || state.show_about_modal;
        ui_state.wants_pointer = ui_state.modal_or_drag_active
            || !pointer_in_center
            || ctx.egui_wants_pointer_input()
            || ctx.is_pointer_over_egui();
        ui_state.wants_keyboard =
            state.preset_manager.open || state.show_about_modal || ctx.egui_wants_keyboard_input();
        return Ok(());
    }

    if state.is_user_assets_assign_preview_active() {
        let insets = user_page::draw_user_assign_assets_screen(
            &mut viewport_ui,
            ctx,
            &mut state,
            &mut playback,
            &mut preview_stage,
            &api,
            &ws,
            &sync_bridge,
        );
        let center_rect = apply_camera_viewport(
            &mut camera,
            &window,
            bench.render_scale_pct,
            screen_rect,
            insets.left,
            insets.right,
            insets.top,
            insets.bottom + kb_inset,
        );
        ui_state.viewport_rect_logical = Some(center_rect);

        let pointer_in_center = ctx
            .pointer_latest_pos()
            .is_some_and(|p| center_rect.contains(p));
        ui_state.modal_or_drag_active = state.show_about_modal;
        ui_state.wants_pointer = ui_state.modal_or_drag_active
            || !pointer_in_center
            || ctx.egui_wants_pointer_input()
            || ctx.is_pointer_over_egui();
        ui_state.wants_keyboard = state.show_about_modal || ctx.egui_wants_keyboard_input();
        return Ok(());
    }

    if state.screen == AppScreen::Assets {
        let insets = assets_page::draw_assets_screen(
            &mut viewport_ui,
            ctx,
            &mut state,
            &mut playback,
            &mut preview_stage,
            &mut media_player,
            &api,
            &ws,
            &sync_bridge,
        );
        let center_rect = apply_camera_viewport(
            &mut camera,
            &window,
            bench.render_scale_pct,
            screen_rect,
            insets.left,
            insets.right,
            insets.top,
            insets.bottom + kb_inset,
        );
        ui_state.viewport_rect_logical = Some(center_rect);

        let pointer_in_center = ctx
            .pointer_latest_pos()
            .is_some_and(|p| center_rect.contains(p));
        ui_state.modal_or_drag_active = state.preset_manager.open || state.show_about_modal;
        ui_state.wants_pointer = ui_state.modal_or_drag_active
            || !pointer_in_center
            || ctx.egui_wants_pointer_input()
            || ctx.is_pointer_over_egui();
        ui_state.wants_keyboard =
            state.preset_manager.open || state.show_about_modal || ctx.egui_wants_keyboard_input();
        return Ok(());
    }

    // Dedicated Fullscreen Read-Only Layar Besar Display (camera & map interaction 100% locked)
    if state.screen == AppScreen::LayarBesar {
        let center_rect = apply_camera_viewport(
            &mut camera,
            &window,
            bench.render_scale_pct,
            screen_rect,
            0.0,
            0.0,
            0.0,
            0.0,
        );
        ui_state.viewport_rect_logical = Some(center_rect);

        overlays::draw_projected_labels(
            ctx,
            center_rect,
            &state,
            &playback,
            &overrides,
            &marker_bounds,
            &pointer_pool,
            &tactical_arrow_pool,
            &camera,
            cam_gtf,
        );
        overlays::draw_hud_banners(
            ctx,
            center_rect,
            &state,
            &playback,
            time.elapsed_secs_f64(),
        );
        // Disaster warning HUDs (Earthquake, Wind/Tornado, Tsunami, Landslide) below Layar Besar topbar
        let big_disaster_rect = egui::Rect::from_min_max(
            egui::pos2(center_rect.min.x, center_rect.min.y + 46.0),
            center_rect.max,
        );
        overlays::draw_earthquake_hud(ctx, big_disaster_rect, &earthquake_pool, time.elapsed_secs());
        overlays::draw_wind_hud(
            ctx,
            big_disaster_rect,
            &wind_pool,
            !earthquake_pool.active_hud_alerts.is_empty(),
            time.elapsed_secs(),
        );
        let big_prior_hud_slots = (!earthquake_pool.active_hud_alerts.is_empty() as usize)
            + (!wind_pool.active_hud_alerts.is_empty() as usize);
        overlays::draw_tsunami_hud(
            ctx,
            big_disaster_rect,
            &tsunami_pool,
            big_prior_hud_slots,
            time.elapsed_secs(),
        );
        let big_prior_ls_slots =
            big_prior_hud_slots + (!tsunami_pool.active_hud_alerts.is_empty() as usize);
        overlays::draw_landslide_hud(
            ctx,
            big_disaster_rect,
            &landslide_pool,
            big_prior_ls_slots,
            time.elapsed_secs(),
        );
        crate::branding::draw_layar_besar_brand_hud(ctx, center_rect);
        overlays::draw_compass_and_telemetry_hud(
            ctx,
            center_rect,
            &state,
            &mut tcam,
            &camera,
            false,
        );
        layar_besar_page::draw_layar_besar_overlay(
            ctx,
            center_rect,
            &mut state,
            &mut tcam,
            &mut playback,
            &mut play_rts,
            &mut recorder,
            &api,
            &ws,
            &sync_bridge,
        );
        draw_benchmark_overlay(ctx, center_rect, &mut bench, &state, &tcam);

        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;
        return Ok(());
    }

    // Dedicated Scenario Plot Editor (hide top toolbar & editor panels during Play Skenario;
    // also collapse top/bottom editor toolbars to 0px on iPad/Android while the docked virtual
    // keyboard is open so Left/Right panels have full height above the keyboard.
    // IMPORTANT: Keep Panel::top and Panel::bottom mounted as 0px placeholders instead of skipping
    // them so `viewport_ui`'s auto-ID sequence never shifts (preserving TextEdit egui::Ids & focus!).
    let hide_editor_chrome_for_kb = crate::platform::IS_MOBILE && kb_inset > 1.0;
    let top = if playback.play_test_mode {
        0.0
    } else if hide_editor_chrome_for_kb {
        egui::Panel::top("plot_top_bar")
            .frame(egui::Frame::NONE)
            .exact_size(0.0)
            .show(&mut viewport_ui, |_ui| {});
        0.0
    } else {
        topbar::draw_top_bar(
            &mut viewport_ui,
            &mut state,
            &mut tcam,
            &mut playback,
            &api,
            &ws,
            &sync_bridge,
        )
    };
    if playback.play_test_mode && state.import_panel.preview_open {
        media_player.stop_all_playback();
        state.import_panel.close_preview();
    }

    let bottom = if hide_editor_chrome_for_kb {
        egui::Panel::bottom("editor_bottom_timeline")
            .frame(egui::Frame::NONE)
            .exact_size(0.0)
            .show(&mut viewport_ui, |_ui| {});
        0.0
    } else {
        bottom_bar::draw_bottom_bar(&mut viewport_ui, &mut state, &tcam, &mut playback, &ws)
    };
    let (left, right) = if playback.play_test_mode {
        // Play Skenario Mode: hide Editor panels (Layers, 3D Catalog, Basic Mesh, Inspector)
        // and show the dedicated Animation Player panel on the left.
        let play_left = play_panel::draw_play_animation_panel(
            &mut viewport_ui,
            &mut state,
            &mut tcam,
            &mut playback,
            &mut play_rts,
            &mut recorder,
            &api,
            &ws,
        );
        (play_left, 0.0)
    } else {
        let l = left_panel::draw_left_panel(
            &mut viewport_ui,
            &mut state,
            &mut tcam,
            &mut playback,
            &mut media_player,
            &api,
        );
        let r = if state.is_plot_import_preview_active() {
            import_panel::draw_import_preview_right_panel(
                &mut viewport_ui,
                &mut state,
                &mut preview_stage,
                &tcam,
                &playback,
                &mut media_player,
                &api,
            )
        } else {
            right_panel::draw_right_panel(
                &mut viewport_ui,
                ctx,
                &mut state,
                &mut tcam,
                &mut playback,
                &mut poly_edit,
                &mut route_edit,
                &mut terrain_sculpt,
                &terrain_cache,
                &mut media_player,
                &api,
                &ws,
            )
        };
        (l, r)
    };

    let center_rect = apply_camera_viewport(
        &mut camera,
        &window,
        bench.render_scale_pct,
        screen_rect,
        left,
        right,
        top,
        bottom + kb_inset,
    );
    ui_state.viewport_rect_logical = Some(center_rect);

    // Temporary Center Viewport Preview for Plot Editor Import tab (3D Model / Texture / Sound / Video)
    if state.is_plot_import_preview_active() {
        if let Some(media_type) = state.is_plot_import_media_preview_active() {
            media_assets_ui::draw_media_center_preview(
                ctx,
                center_rect,
                &mut state,
                &mut media_player,
                &sync_bridge,
                media_type,
            );
            let mut close_preview = false;
            egui::Area::new(egui::Id::new("import_media_back_to_map_btn"))
                .fixed_pos(egui::pos2(
                    (center_rect.right() - 164.0).max(center_rect.left() + 12.0),
                    center_rect.top() + 14.0,
                ))
                .show(ctx, |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new("< Kembali ke Peta")
                                    .size(11.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(14, 116, 144))
                            .min_size(egui::vec2(148.0, 28.0)),
                        )
                        .clicked()
                    {
                        close_preview = true;
                    }
                });
            if close_preview {
                media_player.stop_all_playback();
                state.import_panel.close_preview();
            }
            draw_plot_exit_confirm_modal(ctx, &mut commands, &mut state, &mut playback, &api, &ws);
            nav_bar::draw_about_version_modal(ctx, &mut state);
            ui_state.wants_pointer = true;
            ui_state.wants_keyboard = state.show_about_modal || ctx.egui_wants_keyboard_input();
            return Ok(());
        } else {
            import_panel::draw_import_3d_center_hud(ctx, center_rect, &mut state);
            draw_plot_exit_confirm_modal(ctx, &mut commands, &mut state, &mut playback, &api, &ws);
            nav_bar::draw_about_version_modal(ctx, &mut state);
            let has_modal = state.pending_plot_exit.is_some() || state.show_about_modal;
            let pointer_in_center = ctx
                .pointer_latest_pos()
                .is_some_and(|p| center_rect.contains(p));
            ui_state.wants_pointer = has_modal
                || !pointer_in_center
                || ctx.egui_wants_pointer_input()
                || ctx.is_pointer_over_egui();
            ui_state.wants_keyboard = has_modal || ctx.egui_wants_keyboard_input();
            return Ok(());
        }
    }

    overlays::draw_projected_labels(
        ctx,
        center_rect,
        &state,
        &playback,
        &overrides,
        &marker_bounds,
        &pointer_pool,
        &tactical_arrow_pool,
        &camera,
        cam_gtf,
    );
    overlays::draw_hud_banners(
        ctx,
        center_rect,
        &state,
        &playback,
        time.elapsed_secs_f64(),
    );
    draw_benchmark_overlay(ctx, center_rect, &mut bench, &state, &tcam);

    if !terrain_sculpt.is_active() {
        draw_transform_gizmo(
            ctx,
            center_rect,
            &state,
            &playback,
            &overrides,
            &play_rts,
            &gizmo_state,
            &poly_edit,
            &camera,
            cam_gtf,
        );
    }

    overlays::draw_play_rts_overlay(ctx, center_rect, &state, &playback, &play_rts);
    if let Some(r) = overlays::draw_play_rts_control_panel(
        ctx,
        center_rect,
        &state,
        &playback,
        &mut play_rts,
        &ws,
    ) {
        ui_state.overlay_rects.push(r);
    }
    if let Some(r) =
        overlays::draw_play_rts_touch_bar(ctx, center_rect, &state, &playback, &mut play_rts)
    {
        ui_state.overlay_rects.push(r);
    }
    if !terrain_sculpt.is_active() {
        if let Some(r) = overlays::draw_editor_touch_bar(
            ctx,
            center_rect,
            &mut state,
            &playback,
            &mut poly_edit,
            &mut route_edit,
            &api,
        ) {
            ui_state.overlay_rects.push(r);
        }
    }
    if let Some(r) = overlays::draw_terrain_sculpt_hud(
        ctx,
        center_rect,
        &mut state,
        &mut terrain_sculpt,
    ) {
        ui_state.overlay_rects.push(r);
    }
    overlays::draw_earthquake_hud(ctx, center_rect, &earthquake_pool, time.elapsed_secs());
    overlays::draw_wind_hud(
        ctx,
        center_rect,
        &wind_pool,
        !earthquake_pool.active_hud_alerts.is_empty(),
        time.elapsed_secs(),
    );
    let prior_hud_slots = (!earthquake_pool.active_hud_alerts.is_empty() as usize)
        + (!wind_pool.active_hud_alerts.is_empty() as usize);
    overlays::draw_tsunami_hud(
        ctx,
        center_rect,
        &tsunami_pool,
        prior_hud_slots,
        time.elapsed_secs(),
    );
    let prior_ls_slots =
        prior_hud_slots + (!tsunami_pool.active_hud_alerts.is_empty() as usize);
    overlays::draw_landslide_hud(
        ctx,
        center_rect,
        &landslide_pool,
        prior_ls_slots,
        time.elapsed_secs(),
    );

    if state.is_tactical_live() && playback.play_test_mode {
        overlays::draw_compass_and_telemetry_hud(
            ctx,
            center_rect,
            &state,
            &mut tcam,
            &camera,
            true,
        );
    } else if !playback.play_test_mode && !state.is_big_screen() {
        if let Some(r) = view_gizmo::draw_viewport_nav_gizmo(ctx, center_rect, &mut tcam, cam_gtf) {
            ui_state.overlay_rects.push(r);
        }
    }

    draw_polygon_vertex_editor(
        ctx,
        center_rect,
        &state,
        &playback,
        &poly_edit,
        &camera,
        cam_gtf,
    );

    draw_route_editor_overlay(
        ctx,
        center_rect,
        &state,
        &playback,
        &route_edit,
        &gizmo_state,
        &marker_bounds,
        &camera,
        cam_gtf,
    );
    draw_plot_line_overlay(
        ctx,
        center_rect,
        &state,
        &playback,
        &plot_line_edit,
        &camera,
        cam_gtf,
    );

    // 3D Catalog or Basic Mesh Drag-and-Drop onto the 3D map viewport
    // (Caches last pointer position while held so mobile TouchPhase::Ended + PointerGone still drops accurately.)
    if let Some(drag_entry) = state.dragging_catalog_entry.clone() {
        let live_pos = ctx.input(|i| i.pointer.latest_pos());
        if let Some(p) = live_pos {
            state.last_drag_pointer_pos = Some([p.x, p.y]);
        }
        let pointer_pos =
            live_pos.or_else(|| state.last_drag_pointer_pos.map(|[x, y]| egui::pos2(x, y)));
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let esc_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        if esc_pressed || playback.play_test_mode {
            state.dragging_catalog_entry = None;
            state.last_drag_pointer_pos = None;
            state.catalog_drop_world_pos = None;
        } else {
            let drop_hit = pointer_pos.and_then(|p| {
                if center_rect.contains(p) {
                    let sp = Vec2::new(p.x, p.y);
                    let terrain_hit = if state.terrain_auto_snap {
                        camera
                            .viewport_to_world(cam_gtf, sp)
                            .ok()
                            .and_then(|ray| terrain_cache.raycast_any(ray))
                            .map(|(_, pos)| pos)
                    } else {
                        None
                    };
                    terrain_hit.or_else(|| screen_pos_to_world_ground(sp, &camera, cam_gtf))
                } else {
                    None
                }
            });
            state.catalog_drop_world_pos = drop_hit;

            if let Some(ptr) = pointer_pos {
                let drop_lnglat = drop_hit.map(|h| {
                    let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([h.x, 0.0, h.z]);
                    (lng, lat)
                });
                overlays::draw_catalog_drag_ghost(ctx, ptr, &drag_entry, drop_lnglat);
            }
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);

            if !primary_down {
                state.dragging_catalog_entry = None;
                state.last_drag_pointer_pos = None;
                state.catalog_drop_world_pos = None;
                if let Some(hit) = drop_hit {
                    let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([hit.x, 0.0, hit.z]);
                    if spawn_marker_from_catalog(&mut state, &api, &drag_entry, lng, lat) {
                        state.status_banner = Some(format!(
                            "Model '{}' diletakkan di peta (Lat {:.5}, Lng {:.5})",
                            drag_entry.name, lat, lng
                        ));
                    }
                }
            }
        }
    } else if let Some(drag_shape) = state.dragging_basic_mesh {
        let live_pos = ctx.input(|i| i.pointer.latest_pos());
        if let Some(p) = live_pos {
            state.last_drag_pointer_pos = Some([p.x, p.y]);
        }
        let pointer_pos =
            live_pos.or_else(|| state.last_drag_pointer_pos.map(|[x, y]| egui::pos2(x, y)));
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let esc_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        if esc_pressed || playback.play_test_mode {
            state.dragging_basic_mesh = None;
            state.last_drag_pointer_pos = None;
            state.catalog_drop_world_pos = None;
        } else {
            let drop_hit = pointer_pos.and_then(|p| {
                if center_rect.contains(p) {
                    let sp = Vec2::new(p.x, p.y);
                    let terrain_hit = if state.terrain_auto_snap {
                        camera
                            .viewport_to_world(cam_gtf, sp)
                            .ok()
                            .and_then(|ray| terrain_cache.raycast_any(ray))
                            .map(|(_, pos)| pos)
                    } else {
                        None
                    };
                    terrain_hit.or_else(|| screen_pos_to_world_ground(sp, &camera, cam_gtf))
                } else {
                    None
                }
            });
            state.catalog_drop_world_pos = drop_hit;

            if let Some(ptr) = pointer_pos {
                let drop_lnglat = drop_hit.map(|h| {
                    let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([h.x, 0.0, h.z]);
                    (lng, lat)
                });
                overlays::draw_basic_mesh_drag_ghost(ctx, ptr, drag_shape, drop_lnglat);
            }
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);

            if !primary_down {
                state.dragging_basic_mesh = None;
                state.last_drag_pointer_pos = None;
                state.catalog_drop_world_pos = None;
                if let Some(hit) = drop_hit {
                    let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([hit.x, 0.0, hit.z]);
                    if drag_shape == BasicMeshShape::Polygon {
                        state.tool_mode = ToolMode::DrawBasicPolygon;
                        state.draft_points_lnglat = vec![[lng, lat]];
                        state.status_banner = Some(
                            "Titik #1 Polygon diletakkan! Klik titik berikutnya di peta, lalu klik titik #1 / Enter untuk selesai."
                                .into(),
                        );
                    } else if drag_shape == BasicMeshShape::GroundPolygon {
                        state.tool_mode = ToolMode::DrawGroundPolygon;
                        state.draft_points_lnglat = vec![[lng, lat]];
                        state.status_banner = Some(
                            "Titik #1 Ground Polygon diletakkan! Klik titik berikutnya di peta, lalu klik titik #1 / Enter untuk selesai."
                                .into(),
                        );
                    } else if spawn_basic_mesh_marker(
                        &mut state,
                        &api,
                        BasicMeshConfig::default_for(drag_shape),
                        None,
                        lng,
                        lat,
                    ) {
                        state.status_banner = Some(format!(
                            "Basic Mesh '{}' diletakkan di peta (Lat {:.5}, Lng {:.5})",
                            drag_shape.label(),
                            lat,
                            lng
                        ));
                    }
                }
            }
        }
    } else if let Some(drag_preset) = state.dragging_terrain_preset {
        let live_pos = ctx.input(|i| i.pointer.latest_pos());
        if let Some(p) = live_pos {
            state.last_drag_pointer_pos = Some([p.x, p.y]);
        }
        let pointer_pos =
            live_pos.or_else(|| state.last_drag_pointer_pos.map(|[x, y]| egui::pos2(x, y)));
        let primary_down = ctx.input(|i| i.pointer.primary_down());
        let esc_pressed = ctx.input(|i| i.key_pressed(egui::Key::Escape));

        if esc_pressed || playback.play_test_mode {
            state.dragging_terrain_preset = None;
            state.last_drag_pointer_pos = None;
            state.catalog_drop_world_pos = None;
        } else {
            let drop_hit = pointer_pos.and_then(|p| {
                if center_rect.contains(p) {
                    screen_pos_to_world_ground(Vec2::new(p.x, p.y), &camera, cam_gtf)
                } else {
                    None
                }
            });
            state.catalog_drop_world_pos = drop_hit;

            if let Some(ptr) = pointer_pos {
                let drop_lnglat = drop_hit.map(|h| {
                    let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([h.x, 0.0, h.z]);
                    (lng, lat)
                });
                overlays::draw_terrain_drag_ghost(ctx, ptr, drag_preset, drop_lnglat);
            }
            ctx.set_cursor_icon(egui::CursorIcon::Grabbing);

            if !primary_down {
                state.dragging_terrain_preset = None;
                state.last_drag_pointer_pos = None;
                state.catalog_drop_world_pos = None;
                if let Some(hit) = drop_hit {
                    let (lng, lat, _) = state.geo_anchor.local_to_lng_lat_alt([hit.x, 0.0, hit.z]);
                    if spawn_terrain_marker(
                        &mut state,
                        &api,
                        TerrainConfig::default_for(drag_preset),
                        None,
                        lng,
                        lat,
                    ) {
                        state.status_banner = Some(format!(
                            "Terrain '{}' diletakkan di peta (Lat {:.5}, Lng {:.5}) — atur bentuk atau Pahat 3D di Inspector.",
                            drag_preset.label(),
                            lat,
                            lng
                        ));
                    }
                }
            }
        }
    } else if terrain_sculpt.is_active() {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    } else if route_edit.is_dragging() || poly_edit.is_dragging() || gizmo_state.is_dragging() {
        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    } else if matches!(
        route_edit.hovered,
        Some(RouteHoverTarget::GizmoHandle(_) | RouteHoverTarget::Waypoint(_))
    ) || matches!(poly_edit.hovered, Some(PolygonHoverTarget::GizmoHandle(_)))
        || gizmo_state.hovered_handle.is_some()
    {
        ctx.set_cursor_icon(egui::CursorIcon::Grab);
    } else if matches!(
        route_edit.hovered,
        Some(RouteHoverTarget::Midpoint(_) | RouteHoverTarget::DeleteWaypoint(_))
    ) || matches!(
        poly_edit.hovered,
        Some(PolygonHoverTarget::Vertex(_) | PolygonHoverTarget::Midpoint(_))
    ) || gizmo_state.hovered_entity.is_some()
    {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    } else if play_rts.marquee_drag.is_some()
        || route_edit.add_point_on_map_mode
        || poly_edit.add_point_on_map_mode
        || matches!(
            state.tool_mode,
            ToolMode::DrawBasicPolygon
                | ToolMode::DrawGroundPolygon
                | ToolMode::DrawBuilding
                | ToolMode::DrawLine
                | ToolMode::DrawRoute
                | ToolMode::DrawTrafficLane
                | ToolMode::DrawTrafficQueueLane
                | ToolMode::DrawTrafficDiversionLane
                | ToolMode::DrawTrafficStagingLane
                | ToolMode::DrawTrafficGateLane
                | ToolMode::DrawTrafficBoardingLane
                | ToolMode::DrawTrafficLinkLane
                | ToolMode::PickRouteMarker
                | ToolMode::PickShootMarker
                | ToolMode::PickPointerMarker
                | ToolMode::PickSpawnHideMarker
                | ToolMode::PickCameraFollowMarker
                | ToolMode::AddCameraCinematicPoint
                | ToolMode::PickCameraCinematicPoi
                | ToolMode::PickModelActionMarker
                | ToolMode::PickDialogSpeaker
                | ToolMode::PlaceParticle
                | ToolMode::DrawWaterPolygon
                | ToolMode::PickWaterObject
                | ToolMode::DrawTacticalArrow
                | ToolMode::PlaceRainZone
                | ToolMode::PlaceEarthquake
                | ToolMode::PlaceWindZone
                | ToolMode::DrawTornadoPath
                | ToolMode::DrawTsunamiSweep
                | ToolMode::PickTsunamiObject
                | ToolMode::DrawLandslidePath
                | ToolMode::PickLandslideTerrain
                | ToolMode::PickLandslideObject
                | ToolMode::PickVolcanoTerrain
        )
    {
        ctx.set_cursor_icon(egui::CursorIcon::Crosshair);
    }

    // Modal confirmation dialog before deleting any map object
    draw_delete_entity_confirm_modal(ctx, &mut state, &mut poly_edit, &mut route_edit, &api);
    draw_plot_exit_confirm_modal(ctx, &mut commands, &mut state, &mut playback, &api, &ws);
    nav_bar::draw_about_version_modal(ctx, &mut state);

    if let Some(r) = draw_mobile_keyboard_dismiss_bar(ctx, usable_rect, kb_inset) {
        ui_state.overlay_rects.push(r);
        kb_guard.dismiss_drawn = true;
    }

    let has_modal = state.pending_delete_entity.is_some()
        || state.pending_plot_exit.is_some()
        || state.show_about_modal;
    let pointer_in_center = ctx
        .pointer_latest_pos()
        .is_some_and(|p| center_rect.contains(p));
    ui_state.modal_or_drag_active = has_modal
        || state.dragging_catalog_entry.is_some()
        || state.dragging_basic_mesh.is_some()
        || state.dragging_terrain_preset.is_some();
    ui_state.egui_claims_pointer = ctx.egui_wants_pointer_input() || ctx.is_pointer_over_egui();
    ui_state.wants_pointer =
        ui_state.modal_or_drag_active || !pointer_in_center || ui_state.egui_claims_pointer;
    ui_state.wants_keyboard = has_modal || ctx.egui_wants_keyboard_input();

    Ok(())
}

fn draw_plot_exit_confirm_modal(
    ctx: &egui::Context,
    _commands: &mut Commands,
    state: &mut AppState,
    playback: &mut PlaybackState,
    api: &ApiClientBridge,
    ws: &WsClientBridge,
) {
    let Some(action) = state.pending_plot_exit else {
        return;
    };

    let saving = state.saving_pending_count > 0;
    let mut proceed = !saving && state.unsaved_change_count() == 0;
    let mut save = false;
    let mut discard = false;
    let mut cancel = false;

    if !proceed {
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            state.pending_plot_exit = None;
            return;
        }

        let screen = ctx.viewport_rect();
        egui::Area::new(egui::Id::new("plot_exit_confirmation_backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter().rect_filled(
                    rect,
                    0.0,
                    egui::Color32::from_rgba_unmultiplied(4, 8, 16, 175),
                );
            });

        let change_count = state.unsaved_change_count();
        egui::Window::new("Simpan Perubahan Plot Editor")
            .collapsible(false)
            .resizable(false)
            .title_bar(false)
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .fixed_size(egui::vec2(430.0, 0.0))
            .frame(
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(17, 24, 39))
                    .stroke(egui::Stroke::new(1.5, egui::Color32::from_rgb(217, 119, 6)))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::same(16))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 8],
                        blur: 24,
                        spread: 2,
                        color: egui::Color32::from_black_alpha(150),
                    }),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(120, 53, 15))
                        .corner_radius(4.0)
                        .inner_margin(egui::Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new("PERUBAHAN")
                                    .size(10.0)
                                    .strong()
                                    .color(egui::Color32::from_rgb(254, 243, 199)),
                            );
                        });
                    ui.label(
                        egui::RichText::new("Simpan Perubahan?")
                            .size(14.5)
                            .strong()
                            .color(egui::Color32::WHITE),
                    );
                });

                ui.add_space(10.0);
                let message = if saving {
                    "Perubahan sedang disimpan. Mohon tunggu hingga proses selesai."
                } else {
                    "Ada perubahan Plot Editor yang belum disimpan. Simpan sebelum melanjutkan?"
                };
                ui.label(
                    egui::RichText::new(message)
                        .size(12.0)
                        .color(egui::Color32::from_rgb(203, 213, 225)),
                );
                ui.add_space(8.0);

                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(12, 18, 30))
                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(51, 65, 85)))
                    .corner_radius(5.0)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            egui::Frame::new()
                                .fill(egui::Color32::from_rgb(146, 64, 14))
                                .corner_radius(3.0)
                                .inner_margin(egui::Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new("PLOT EDITOR")
                                            .size(10.0)
                                            .strong()
                                            .color(egui::Color32::from_rgb(254, 243, 199)),
                                    );
                                });
                            ui.label(
                                egui::RichText::new(if saving {
                                    "Menyimpan perubahan...".to_string()
                                } else {
                                    format!("{change_count} perubahan belum disimpan")
                                })
                                .size(12.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                            );
                        });
                    });

                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(if saving {
                        "Jangan tutup aplikasi hingga penyimpanan selesai."
                    } else {
                        "Pilih Jangan Simpan untuk membuang perubahan ini."
                    })
                    .size(11.0)
                    .color(egui::Color32::from_rgb(251, 191, 36)),
                );

                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let save_button = egui::Button::new(
                        egui::RichText::new(if saving { "Menyimpan..." } else { "Ya, Simpan" })
                            .size(12.0)
                            .strong()
                            .color(egui::Color32::WHITE),
                    )
                    .fill(egui::Color32::from_rgb(14, 116, 144))
                    .min_size(egui::vec2(104.0, 28.0));
                    if ui.add_enabled(!saving, save_button).clicked() {
                        save = true;
                    }

                    let discard_button = egui::Button::new(
                        egui::RichText::new("Jangan Simpan")
                            .size(12.0)
                            .color(egui::Color32::from_rgb(254, 202, 202)),
                    )
                    .fill(egui::Color32::from_rgb(127, 29, 29))
                    .min_size(egui::vec2(116.0, 28.0));
                    if ui.add_enabled(!saving, discard_button).clicked() {
                        discard = true;
                    }

                    let cancel_button = egui::Button::new(
                        egui::RichText::new("Batal")
                            .size(12.0)
                            .color(egui::Color32::from_rgb(226, 232, 240)),
                    )
                    .fill(egui::Color32::from_rgb(30, 41, 59))
                    .min_size(egui::vec2(78.0, 28.0));
                    if ui.add(cancel_button).clicked() {
                        cancel = true;
                    }
                });
            });
    }

    if save {
        crate::scene::markers::save_all_scenario_changes(state, api, ws);
        if state.saving_pending_count == 0 {
            if state.unsaved_change_count() == 0 {
                proceed = true;
            } else {
                state.pending_plot_exit = None;
            }
        }
    } else if discard {
        state.discard_plot_changes();
        proceed = true;
    } else if cancel {
        state.pending_plot_exit = None;
    }

    if proceed {
        state.pending_plot_exit = None;
        match action {
            PlotExit::Page(page) => topbar::leave_plot(page, state, playback, api, ws),
            PlotExit::Close(_) | PlotExit::QuitApp => {
                state.pending_app_exit = true;
            }
        }
    }
}

fn draw_delete_entity_confirm_modal(
    ctx: &egui::Context,
    state: &mut AppState,
    poly_edit: &mut PolygonEditState,
    route_edit: &mut RouteEditState,
    api: &ApiClientBridge,
) {
    let Some(pending) = state.pending_delete_entity.clone() else {
        return;
    };

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        state.pending_delete_entity = None;
        return;
    }

    let screen = ctx.viewport_rect();
    let backdrop_painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::new("delete_entity_modal_backdrop"),
    ));
    backdrop_painter.rect_filled(
        screen,
        0.0,
        egui::Color32::from_rgba_unmultiplied(4, 8, 16, 175),
    );

    let mut confirm = false;
    let mut cancel = false;

    egui::Window::new("Konfirmasi Hapus Objek")
        .collapsible(false)
        .resizable(false)
        .title_bar(false)
        .order(egui::Order::Tooltip)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(380.0, 0.0))
        .frame(
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(17, 24, 39))
                .stroke(egui::Stroke::new(1.5, egui::Color32::from_rgb(185, 28, 28)))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(16))
                .shadow(egui::epaint::Shadow {
                    offset: [0, 8],
                    blur: 24,
                    spread: 2,
                    color: egui::Color32::from_black_alpha(150),
                }),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(127, 29, 29))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(7, 2))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("HAPUS")
                                .size(10.0)
                                .strong()
                                .color(egui::Color32::from_rgb(254, 202, 202)),
                        );
                    });
                ui.label(
                    egui::RichText::new("Konfirmasi Hapus Objek")
                        .size(14.5)
                        .strong()
                        .color(egui::Color32::WHITE),
                );
            });

            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("Apakah Anda yakin ingin menghapus objek berikut dari peta?")
                    .size(12.0)
                    .color(egui::Color32::from_rgb(203, 213, 225)),
            );
            ui.add_space(8.0);

            egui::Frame::new()
                .fill(egui::Color32::from_rgb(12, 18, 30))
                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(51, 65, 85)))
                .corner_radius(5.0)
                .inner_margin(egui::Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(30, 58, 138))
                            .corner_radius(3.0)
                            .inner_margin(egui::Margin::symmetric(6, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&pending.kind_label)
                                        .size(10.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(191, 219, 254)),
                                );
                            });
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&pending.name)
                                    .size(12.5)
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .wrap(),
                        );
                    });
                });

            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("Tindakan ini tidak dapat dibatalkan.")
                    .size(11.0)
                    .color(egui::Color32::from_rgb(248, 113, 113)),
            );

            ui.add_space(14.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let del_btn = egui::Button::new(
                    egui::RichText::new("Ya, Hapus")
                        .size(12.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(egui::Color32::from_rgb(185, 28, 28))
                .min_size(egui::vec2(96.0, 28.0));
                if ui.add(del_btn).clicked() {
                    confirm = true;
                }

                let cancel_btn = egui::Button::new(
                    egui::RichText::new("Batal")
                        .size(12.0)
                        .color(egui::Color32::from_rgb(226, 232, 240)),
                )
                .fill(egui::Color32::from_rgb(30, 41, 59))
                .min_size(egui::vec2(78.0, 28.0));
                if ui.add(cancel_btn).clicked() {
                    cancel = true;
                }
            });
        });

    if confirm {
        state.pending_delete_entity = None;
        if let crate::state::SelectedEntity::Marker(mid) = pending.entity
            && poly_edit.is_editing(mid)
        {
            poly_edit.clear();
        }
        if let crate::state::SelectedEntity::Anim(aid) = pending.entity
            && route_edit.is_editing(aid)
        {
            route_edit.clear();
        }
        execute_delete_entity(state, api, pending.entity);
    } else if cancel {
        state.pending_delete_entity = None;
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_camera_viewport(
    camera: &mut Camera,
    window: &Window,
    render_scale_pct: u8,
    screen_rect: egui::Rect,
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
) -> egui::Rect {
    let center_rect = egui::Rect::from_min_max(
        egui::pos2(left, top),
        egui::pos2(
            (screen_rect.max.x - right).max(left + 64.0),
            (screen_rect.max.y - bottom).max(top + 64.0),
        ),
    );

    let (max_w, max_h, sf) = crate::compute_scaled_3d_target(window, render_scale_pct);
    if max_w >= 4 && max_h >= 4 {
        let pos_x = ((left * sf).round() as u32).min(max_w.saturating_sub(4));
        let pos_y = ((top * sf).round() as u32).min(max_h.saturating_sub(4));
        let right_px = (right * sf).round() as u32;
        let bottom_px = (bottom * sf).round() as u32;
        let avail_w = max_w.saturating_sub(pos_x);
        let avail_h = max_h.saturating_sub(pos_y);
        let size_w = avail_w.saturating_sub(right_px).clamp(4, avail_w);
        let size_h = avail_h.saturating_sub(bottom_px).clamp(4, avail_h);
        camera.viewport = Some(Viewport {
            physical_position: UVec2::new(pos_x, pos_y),
            physical_size: UVec2::new(size_w, size_h),
            ..default()
        });
    }

    center_rect
}

/// Renders a single-line search box paired with a `Reset` button that clears `value`
/// (and returns `true` when clicked so callers can also clear extra filter pills).
pub fn draw_search_input_with_reset(
    ui: &mut egui::Ui,
    value: &mut String,
    hint: &str,
    extra_active: bool,
    reset_tooltip: &str,
) -> bool {
    let mut reset_clicked = false;
    let has_any_filter = !value.is_empty() || extra_active;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let btn_w = 48.0_f32;
        let input_w = (ui.available_width() - btn_w - 4.0).max(90.0);
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(input_w),
        );
        let btn = egui::Button::new(egui::RichText::new("Reset").size(10.5).strong().color(
            if has_any_filter {
                egui::Color32::from_rgb(254, 202, 202)
            } else {
                egui::Color32::from_rgb(100, 116, 139)
            },
        ))
        .fill(if has_any_filter {
            egui::Color32::from_rgb(127, 29, 29)
        } else {
            egui::Color32::from_rgb(30, 41, 59)
        });
        if ui
            .add_enabled(has_any_filter, ui_btn_sized(btn, btn_w, 21.0))
            .on_hover_text(reset_tooltip)
            .on_disabled_hover_text("Pencarian sudah kosong")
            .clicked()
        {
            value.clear();
            reset_clicked = true;
        }
    });
    reset_clicked
}

fn ui_btn_sized(btn: egui::Button<'_>, w: f32, h: f32) -> egui::Button<'_> {
    btn.min_size(egui::vec2(w, h))
}

/// Renders a slim collapsed edge rail (`34px` wide) for a minimized left or right dock panel.
/// Returns `(rail_width, expand_clicked)`.
pub fn draw_collapsed_side_rail(
    viewport_ui: &mut egui::Ui,
    id: &str,
    is_left: bool,
    short_title: &str,
    tooltip: &str,
    accent: egui::Color32,
) -> (f32, bool) {
    let mut expand = false;
    let panel_id = egui::Id::new(id);
    let panel = if is_left {
        egui::Panel::left(panel_id)
    } else {
        egui::Panel::right(panel_id)
    };
    let width = panel
        .resizable(false)
        .exact_size(34.0)
        .frame(
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(14, 20, 32))
                .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(36, 49, 71)))
                .inner_margin(egui::Margin::symmetric(3, 8)),
        )
        .show(viewport_ui, |ui| {
            ui.vertical_centered(|ui| {
                let arrow = if is_left { ">>" } else { "<<" };
                let btn = egui::Button::new(
                    egui::RichText::new(arrow)
                        .size(11.0)
                        .strong()
                        .color(egui::Color32::WHITE),
                )
                .fill(accent)
                .min_size(egui::vec2(26.0, 30.0));
                if ui.add(btn).on_hover_text(tooltip).clicked() {
                    expand = true;
                }
                ui.add_space(10.0);
                for ch in short_title.chars() {
                    ui.label(
                        egui::RichText::new(ch.to_string())
                            .size(9.5)
                            .strong()
                            .color(egui::Color32::from_rgb(148, 163, 184)),
                    );
                }
            });
        })
        .response
        .rect
        .width();
    (width, expand)
}

/// Compact header button to collapse a side panel into a slim edge rail.
pub fn draw_panel_collapse_button(ui: &mut egui::Ui, is_left: bool, tooltip: &str) -> bool {
    let arrow = if is_left { "<<" } else { ">>" };
    ui.add(
        egui::Button::new(
            egui::RichText::new(arrow)
                .size(10.5)
                .strong()
                .color(egui::Color32::from_rgb(186, 230, 253)),
        )
        .fill(egui::Color32::from_rgb(30, 41, 59))
        .min_size(egui::vec2(26.0, 22.0)),
    )
    .on_hover_text(tooltip)
    .clicked()
}

// ---------------------------------------------------------------------------
// Mobile Virtual Keyboard Avoidance Helpers (iPadOS & Android Tablet)
// ---------------------------------------------------------------------------

#[derive(Clone, Default)]
struct KeyboardAvoidanceState {
    last_focused_id: Option<egui::Id>,
    /// Last focused `TextEdit` ID preserved across taps on the mobile keyboard accessory
    /// toolbar so tapping `Pilih Semua`, `Potong`, `Salin`, `Tempel`, `←`, `→` never blurs
    /// the active field or closes the soft keyboard.
    last_text_focus_id: Option<egui::Id>,
    /// Last rendered bounding rectangle of the mobile keyboard accessory toolbar.
    last_toolbar_rect: Option<egui::Rect>,
    last_kb_inset: f32,
    effective_kb_inset: f32,
    last_ime_output: Option<egui::output::IMEOutput>,
    last_ime_rect: Option<egui::Rect>,
    auto_scroll_frames_left: u8,
    no_kb_streak: u8,
}

fn keyboard_avoidance_id() -> egui::Id {
    egui::Id::new("twg_keyboard_avoidance_state")
}

/// Computes the frame's effective keyboard inset, holding steady while a finger is pressed
/// so layout never shifts out from under an in-progress tap (which would trigger `clicked_elsewhere()`
/// and immediately unfocus the `TextEdit`).
fn effective_mobile_keyboard_inset(ctx: &egui::Context, pointer_down: bool) -> f32 {
    let raw = crate::platform::mobile_keyboard_inset_logical();
    let screen_h = ctx.viewport_rect().height();
    let max_inset = (screen_h - 220.0).max(0.0);
    let target = if raw <= 1.0 {
        0.0
    } else {
        raw.clamp(0.0, max_inset)
    };
    let id = keyboard_avoidance_id();
    let mut effective = target;
    ctx.data_mut(|d| {
        let mut st = d.get_temp::<KeyboardAvoidanceState>(id).unwrap_or_default();
        if pointer_down {
            effective = st.effective_kb_inset.clamp(0.0, max_inset);
        } else {
            st.effective_kb_inset = target;
            effective = target;
        }
        d.insert_temp(id, st);
    });
    effective
}

fn sync_mobile_soft_keyboard_debounced(
    ctx: &egui::Context,
    wants_kb: bool,
    pointer_down: bool,
) {
    let id = keyboard_avoidance_id();
    let mut should_show = false;
    let mut should_hide = false;
    ctx.data_mut(|d| {
        let mut st = d.get_temp::<KeyboardAvoidanceState>(id).unwrap_or_default();
        if wants_kb {
            st.no_kb_streak = 0;
            // Open soft keyboard only once finger has lifted so the tap completes on the TextEdit.
            if !pointer_down {
                should_show = true;
            }
        } else if !pointer_down {
            st.no_kb_streak = st.no_kb_streak.saturating_add(1);
            // Debounce hiding for 8 frames (~130ms) so transient focus transfers between fields
            // never cause the virtual keyboard to flicker shut.
            if st.no_kb_streak >= 8 {
                should_hide = true;
            }
        }
        d.insert_temp(id, st);
    });
    if should_show {
        crate::platform::sync_soft_keyboard(true);
    } else if should_hide {
        crate::platform::sync_soft_keyboard(false);
    }
}

/// Safe bottom inset (logical points / dp) currently occupied by the mobile virtual keyboard,
/// clamped so at least `220pt` of usable UI always remains visible above the keyboard.
pub fn keyboard_safe_inset(ctx: &egui::Context) -> f32 {
    let screen_h = ctx.viewport_rect().height();
    let max_inset = (screen_h - 220.0).max(0.0);
    let st_inset = ctx
        .data(|d| d.get_temp::<KeyboardAvoidanceState>(keyboard_avoidance_id()))
        .map(|s| s.effective_kb_inset);
    if let Some(eff) = st_inset {
        return if eff <= 1.0 { 0.0 } else { eff.clamp(0.0, max_inset) };
    }
    let raw = crate::platform::mobile_keyboard_inset_logical();
    if raw <= 1.0 {
        0.0
    } else {
        raw.clamp(0.0, max_inset)
    }
}

fn keyboard_safe_rect_for_inset(screen: egui::Rect, inset: f32) -> egui::Rect {
    if inset <= 1.0 {
        screen
    } else {
        egui::Rect::from_min_max(
            screen.min,
            egui::pos2(screen.max.x, (screen.max.y - inset).max(screen.min.y + 220.0)),
        )
    }
}

/// Visible logical screen rectangle above the docked mobile virtual keyboard.
/// Equals `ctx.viewport_rect()` when no docked keyboard is covering the bottom of the screen.
pub fn keyboard_safe_rect(ctx: &egui::Context) -> egui::Rect {
    keyboard_safe_rect_for_inset(ctx.viewport_rect(), keyboard_safe_inset(ctx))
}

/// Vertical anchor offset for centered modals (`Align2::CENTER_CENTER`) so they center cleanly
/// inside [`keyboard_safe_rect`] when the mobile virtual keyboard is open.
pub fn modal_center_offset(ctx: &egui::Context) -> egui::Vec2 {
    let inset = keyboard_safe_inset(ctx);
    if inset > 1.0 {
        egui::vec2(0.0, -inset * 0.5)
    } else {
        egui::Vec2::ZERO
    }
}

fn is_text_edit_id(ctx: &egui::Context, id: egui::Id) -> bool {
    egui::text_edit::TextEditState::load(ctx, id).is_some()
}

fn text_edit_has_selection(ctx: &egui::Context, id: egui::Id) -> bool {
    egui::text_edit::TextEditState::load(ctx, id)
        .and_then(|s| s.cursor.char_range())
        .is_some_and(|r| !r.is_empty())
}

fn begin_mobile_keyboard_frame(ctx: &egui::Context, kb_inset: f32, pointer_down: bool) {
    let focused_id = ctx.memory(|m| m.focused());
    let focused_is_text = focused_id.is_some_and(|id| is_text_edit_id(ctx, id));
    let pointer_pos = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
    let id = keyboard_avoidance_id();
    ctx.data_mut(|d| {
        let mut st = d.get_temp::<KeyboardAvoidanceState>(id).unwrap_or_default();
        let pointer_on_toolbar = pointer_pos
            .zip(st.last_toolbar_rect)
            .is_some_and(|(p, r)| r.expand(4.0).contains(p));
        if focused_is_text {
            st.last_text_focus_id = focused_id;
        } else if !pointer_on_toolbar && !pointer_down {
            st.last_text_focus_id = None;
        }
        let focus_changed = focused_id.is_some() && focused_id != st.last_focused_id;
        let kb_grew = kb_inset > st.last_kb_inset + 4.0;
        if kb_inset > 1.0 && !pointer_down && (focus_changed || kb_grew) {
            // Allow 5 frames so panel resize, ScrollArea layout & egui IME rect settle cleanly.
            st.auto_scroll_frames_left = 5;
        } else if kb_inset <= 1.0 {
            st.auto_scroll_frames_left = 0;
        } else if !pointer_down && st.auto_scroll_frames_left > 0 {
            st.auto_scroll_frames_left -= 1;
        }
        st.last_focused_id = focused_id;
        st.last_kb_inset = kb_inset;
        d.insert_temp(id, st);
    });
}

/// Call inside any vertical `ScrollArea` body so that whenever a `TextEdit` inside that scroll
/// area receives focus or the mobile virtual keyboard slides up, the scroll area automatically
/// scrolls the active text field into clear view above the keyboard.
pub fn scroll_focused_ime_into_view(ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let kb_inset = keyboard_safe_inset(&ctx);
    if kb_inset <= 1.0 {
        return;
    }
    // Keep extra scroll room at the bottom so the lowest TextEdit clears the floating "Selesai" pill.
    ui.add_space(44.0);

    let st = ctx
        .data(|d| d.get_temp::<KeyboardAvoidanceState>(keyboard_avoidance_id()))
        .unwrap_or_default();
    if st.auto_scroll_frames_left == 0 {
        return;
    }
    let Some(ime_rect) = st.last_ime_rect else {
        return;
    };
    let usable = keyboard_safe_rect(&ctx);
    // Only scroll the ScrollArea whose horizontal span actually owns the focused TextEdit.
    let area_x = ui.max_rect().x_range();
    if !area_x.contains(ime_rect.center().x) {
        return;
    }
    let clip_top = ui.clip_rect().min.y;
    if ime_rect.max.y > usable.max.y - 18.0 || ime_rect.min.y < clip_top + 8.0 {
        ui.scroll_to_rect(
            ime_rect.expand2(egui::vec2(0.0, 28.0)),
            Some(egui::Align::Center),
        );
    }
}

/// Wraps modal form contents in a permanent vertical `ScrollArea` with `auto_shrink([false, true])`.
///
/// Keeping the `ScrollArea` permanently in the widget tree is **essential** so `TextEdit` widgets
/// inside modals keep identical `egui::Id`s when the mobile virtual keyboard opens or closes
/// (avoiding focus loss / keyboard flicker), while `auto_shrink([false, true])` ensures the modal
/// auto-sizes to its full natural form height on Desktop and idle tablets.
pub fn draw_keyboard_safe_modal_body(
    ui: &mut egui::Ui,
    scroll_id: &str,
    max_body_h: f32,
    body: impl FnOnce(&mut egui::Ui),
) {
    let kb_open = keyboard_safe_inset(ui.ctx()) > 1.0;
    let short_screen = ui.ctx().viewport_rect().height() < 620.0;
    egui::ScrollArea::new([false, kb_open || short_screen])
        .id_salt(scroll_id)
        .auto_shrink([false, true])
        .max_height(max_body_h)
        .show(ui, |ui| {
            body(ui);
            scroll_focused_ime_into_view(ui);
        });
}

/// Floating mobile keyboard accessory bar docked right above the virtual keyboard with
/// cursor navigation (`←` `→`), text editing actions (`Pilih Semua`, `Potong`, `Salin`, `Tempel`),
/// and a `Selesai` dismiss button.
///
/// Focus preservation: because tapping any button in this overlay lands outside the focused
/// `TextEdit`, `egui` surrenders focus earlier in the frame. This bar restores focus to the active
/// `TextEdit` immediately on press/click (except on `Selesai`) so the selection highlight stays
/// intact and the OS keyboard never flickers shut.
fn draw_mobile_keyboard_dismiss_bar(
    ctx: &egui::Context,
    usable_rect: egui::Rect,
    kb_inset: f32,
) -> Option<egui::Rect> {
    if !crate::platform::IS_MOBILE {
        return None;
    }
    draw_mobile_text_toolbar(ctx, usable_rect, kb_inset)
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct MobileToolbarButtonRects {
    left: egui::Rect,
    right: egui::Rect,
    select_all: egui::Rect,
    cut: egui::Rect,
    copy: egui::Rect,
    paste: egui::Rect,
    selesai: egui::Rect,
}

#[cfg(test)]
impl Default for MobileToolbarButtonRects {
    fn default() -> Self {
        Self {
            left: egui::Rect::NOTHING,
            right: egui::Rect::NOTHING,
            select_all: egui::Rect::NOTHING,
            cut: egui::Rect::NOTHING,
            copy: egui::Rect::NOTHING,
            paste: egui::Rect::NOTHING,
            selesai: egui::Rect::NOTHING,
        }
    }
}

/// Draws a font-independent vector left/right arrow button (`←` / `→`) for the mobile
/// keyboard accessory toolbar so arrow icons never render as missing-glyph tofu boxes.
fn draw_mobile_cursor_arrow_button(ui: &mut egui::Ui, point_left: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 28.0), egui::Sense::click());
    let hovered = resp.hovered();
    let active = resp.is_pointer_button_down_on();
    let bg = if active {
        egui::Color32::from_rgb(51, 65, 85)
    } else if hovered {
        egui::Color32::from_rgb(39, 52, 73)
    } else {
        egui::Color32::from_rgb(30, 41, 59)
    };
    let border = if hovered || active {
        egui::Color32::from_rgb(56, 189, 248)
    } else {
        egui::Color32::from_rgb(51, 65, 85)
    };
    let fg = egui::Color32::from_rgb(226, 232, 240);

    let painter = ui.painter();
    painter.rect(
        rect,
        egui::CornerRadius::same(4),
        bg,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );

    let c = rect.center();
    let stroke = egui::Stroke::new(1.65, fg);
    // Horizontal shaft
    painter.line_segment([egui::pos2(c.x - 4.5, c.y), egui::pos2(c.x + 4.5, c.y)], stroke);
    // Arrowhead chevron
    let head = if point_left {
        vec![
            egui::pos2(c.x - 0.8, c.y - 3.8),
            egui::pos2(c.x - 4.8, c.y),
            egui::pos2(c.x - 0.8, c.y + 3.8),
        ]
    } else {
        vec![
            egui::pos2(c.x + 0.8, c.y - 3.8),
            egui::pos2(c.x + 4.8, c.y),
            egui::pos2(c.x + 0.8, c.y + 3.8),
        ]
    };
    painter.add(egui::Shape::line(head, stroke));

    resp
}

fn draw_mobile_text_toolbar(
    ctx: &egui::Context,
    usable_rect: egui::Rect,
    kb_inset: f32,
) -> Option<egui::Rect> {
    draw_mobile_text_toolbar_with_rects(ctx, usable_rect, kb_inset).map(|(r, _)| r)
}

fn draw_mobile_text_toolbar_with_rects(
    ctx: &egui::Context,
    usable_rect: egui::Rect,
    kb_inset: f32,
) -> Option<(egui::Rect, Option<egui::Rect>)> {
    let kb_id = keyboard_avoidance_id();
    let current_focused = ctx.memory(|m| m.focused());
    let current_text_focus = current_focused.filter(|&id| is_text_edit_id(ctx, id));
    let (prev_text_focus, prev_toolbar_rect) = ctx
        .data(|d| d.get_temp::<KeyboardAvoidanceState>(kb_id))
        .map(|s| (s.last_text_focus_id, s.last_toolbar_rect))
        .unwrap_or((None, None));

    let pointer_pos = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.latest_pos()));
    let pointer_interacting_with_toolbar = pointer_pos
        .zip(prev_toolbar_rect)
        .is_some_and(|(p, r)| r.expand(4.0).contains(p))
        && ctx.input(|i| i.pointer.any_down() || i.pointer.any_released());

    let active_text_id = current_text_focus.or_else(|| {
        if pointer_interacting_with_toolbar {
            prev_text_focus.filter(|&id| is_text_edit_id(ctx, id))
        } else {
            None
        }
    });

    if kb_inset <= 1.0 && active_text_id.is_none() {
        ctx.data_mut(|d| {
            let mut st = d.get_temp::<KeyboardAvoidanceState>(kb_id).unwrap_or_default();
            st.last_toolbar_rect = None;
            st.last_text_focus_id = None;
            d.insert_temp(kb_id, st);
        });
        return None;
    }

    let has_text_target = active_text_id.is_some();
    let has_selection = active_text_id.is_some_and(|id| text_edit_has_selection(ctx, id));
    let mut keep_focus = false;
    let mut dismissed = false;
    let mut selesai_pressed = false;
    #[cfg(test)]
    let mut test_rects = MobileToolbarButtonRects::default();

    let toolbar_btn = |label: &str, enabled: bool, min_w: f32| {
        let fg = if enabled {
            egui::Color32::from_rgb(226, 232, 240)
        } else {
            egui::Color32::from_rgb(100, 116, 139)
        };
        let bg = if enabled {
            egui::Color32::from_rgb(30, 41, 59)
        } else {
            egui::Color32::from_rgba_unmultiplied(30, 41, 59, 130)
        };
        egui::Button::new(egui::RichText::new(label).size(11.5).strong().color(fg))
            .fill(bg)
            .stroke(egui::Stroke::new(
                1.0,
                if enabled {
                    egui::Color32::from_rgb(51, 65, 85)
                } else {
                    egui::Color32::from_rgba_unmultiplied(51, 65, 85, 110)
                },
            ))
            .min_size(egui::vec2(min_w, 28.0))
    };

    let area_resp = egui::Area::new(egui::Id::new("twg_mobile_keyboard_dismiss_bar"))
        .order(egui::Order::Tooltip)
        .interactable(true)
        .pivot(egui::Align2::RIGHT_BOTTOM)
        .fixed_pos(egui::pos2(usable_rect.right() - 10.0, usable_rect.bottom() - 8.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(egui::Color32::from_rgba_unmultiplied(15, 23, 42, 244))
                .stroke(egui::Stroke::new(1.2, egui::Color32::from_rgb(56, 189, 248)))
                .corner_radius(7.0)
                .inner_margin(egui::Margin::symmetric(6, 4))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;

                        if has_text_target {
                            let left_r = draw_mobile_cursor_arrow_button(ui, true);
                            #[cfg(test)]
                            {
                                test_rects.left = left_r.rect;
                            }
                            if left_r.clicked() {
                                crate::platform::push_mobile_cursor_left();
                                keep_focus = true;
                            }

                            let right_r = draw_mobile_cursor_arrow_button(ui, false);
                            #[cfg(test)]
                            {
                                test_rects.right = right_r.rect;
                            }
                            if right_r.clicked() {
                                crate::platform::push_mobile_cursor_right();
                                keep_focus = true;
                            }

                            ui.separator();

                            let all_r = ui.add(toolbar_btn("Pilih Semua", true, 76.0));
                            #[cfg(test)]
                            {
                                test_rects.select_all = all_r.rect;
                            }
                            if all_r.clicked() {
                                crate::platform::push_mobile_select_all();
                                keep_focus = true;
                            }

                            let cut_r = ui.add_enabled(
                                has_selection,
                                toolbar_btn("Potong", has_selection, 52.0),
                            );
                            #[cfg(test)]
                            {
                                test_rects.cut = cut_r.rect;
                            }
                            if cut_r.clicked() {
                                crate::platform::push_mobile_cut();
                                keep_focus = true;
                            }

                            let copy_r = ui.add_enabled(
                                has_selection,
                                toolbar_btn("Salin", has_selection, 46.0),
                            );
                            #[cfg(test)]
                            {
                                test_rects.copy = copy_r.rect;
                            }
                            if copy_r.clicked() {
                                crate::platform::push_mobile_copy();
                                keep_focus = true;
                            }

                            let paste_r = ui.add(toolbar_btn("Tempel", true, 54.0));
                            #[cfg(test)]
                            {
                                test_rects.paste = paste_r.rect;
                            }
                            if paste_r.clicked() {
                                crate::platform::request_mobile_clipboard_paste();
                                keep_focus = true;
                            }

                            ui.separator();
                        }

                        let btn = egui::Button::new(
                            egui::RichText::new("Selesai")
                                .size(11.5)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(14, 116, 144))
                        .min_size(egui::vec2(68.0, 28.0));
                        let selesai_r = ui.add(btn);
                        #[cfg(test)]
                        {
                            test_rects.selesai = selesai_r.rect;
                        }
                        selesai_pressed = selesai_r.is_pointer_button_down_on();
                        if selesai_r.clicked() {
                            dismissed = true;
                        }
                    });
                });
        });

    #[cfg(test)]
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("twg_test_mobile_toolbar_rects"), test_rects);
    });

    let toolbar_rect = area_resp.response.rect;
    let pointer_on_bar_now = pointer_pos.is_some_and(|p| toolbar_rect.expand(4.0).contains(p))
        && ctx.input(|i| i.pointer.any_down() || i.pointer.any_released());

    if dismissed {
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
            if let Some(id) = active_text_id {
                m.surrender_focus(id);
            }
        });
        ctx.data_mut(|d| {
            let mut st = d.get_temp::<KeyboardAvoidanceState>(kb_id).unwrap_or_default();
            st.last_text_focus_id = None;
            st.last_toolbar_rect = None;
            d.insert_temp(kb_id, st);
        });
        crate::platform::dismiss_soft_keyboard();
    } else {
        if let Some(target_id) = active_text_id {
            if keep_focus || (pointer_on_bar_now && !selesai_pressed) {
                ctx.memory_mut(|m| {
                    if m.focused() != Some(target_id) {
                        m.request_focus(target_id);
                    }
                    // Preserve arrow-key focus lock so tapping `←` / `→` moves the text
                    // cursor instead of triggering egui's cardinal widget focus navigation.
                    m.set_focus_lock_filter(
                        target_id,
                        egui::EventFilter {
                            horizontal_arrows: true,
                            vertical_arrows: true,
                            tab: false,
                            escape: false,
                        },
                    );
                });
                ctx.request_repaint();
            }
        }
        ctx.data_mut(|d| {
            let mut st = d.get_temp::<KeyboardAvoidanceState>(kb_id).unwrap_or_default();
            st.last_toolbar_rect = Some(toolbar_rect);
            if let Some(id) = active_text_id {
                st.last_text_focus_id = Some(id);
            }
            d.insert_temp(kb_id, st);
        });
    }

    Some((toolbar_rect, prev_toolbar_rect))
}

struct KeyboardFrameGuard {
    ctx: egui::Context,
    screen_rect: egui::Rect,
    usable_rect: egui::Rect,
    kb_inset: f32,
    dismiss_drawn: bool,
}

fn finalize_mobile_keyboard_ime(ctx: &egui::Context, usable_rect: egui::Rect) {
    let wants_kb = ctx.egui_wants_keyboard_input();
    let current_ime = ctx.output(|o| o.ime);
    let id = keyboard_avoidance_id();

    let preserved_ime = ctx.data_mut(|d| {
        let mut st = d.get_temp::<KeyboardAvoidanceState>(id).unwrap_or_default();
        let fallback_to_restore = if let Some(ime) = current_ime {
            st.last_ime_output = Some(ime);
            st.last_ime_rect = Some(ime.rect);
            None
        } else if wants_kb {
            // CRITICAL: egui omits `output.ime` whenever a focused TextEdit is temporarily
            // clipped outside its ScrollArea clip_rect (e.g. on frame 1 when usable_rect shrinks
            // as the virtual keyboard slides up, before auto-scroll runs). If `output.ime` drops
            // to None for even 1 frame, `bevy_egui::process_ime_system` calls
            // `winit_window.set_ime_allowed(false)`, closing the OS keyboard and causing an
            // infinite open/close oscillation loop! Preserve the last IMEOutput (or a safe
            // fallback inside `usable_rect`) while focused.
            Some(st.last_ime_output.unwrap_or_else(|| {
                let fallback_rect =
                    egui::Rect::from_center_size(usable_rect.center(), egui::vec2(180.0, 28.0));
                egui::output::IMEOutput {
                    purpose: egui::IMEPurpose::Normal,
                    rect: fallback_rect,
                    cursor_rect: egui::Rect::from_min_size(
                        fallback_rect.min,
                        egui::vec2(2.0, 24.0),
                    ),
                    should_interrupt_composition: false,
                }
            }))
        } else {
            st.last_ime_output = None;
            st.last_ime_rect = None;
            None
        };
        d.insert_temp(id, st);
        fallback_to_restore
    });

    if let Some(ime) = preserved_ime {
        ctx.output_mut(|o| {
            if o.ime.is_none() {
                o.ime = Some(ime);
            }
        });
    }
}

impl Drop for KeyboardFrameGuard {
    fn drop(&mut self) {
        // Draw the mobile accessory toolbar BEFORE finalizing IME output so tapping toolbar
        // actions restores `TextEdit` focus first (keeping `output.ime` active without flicker),
        // while tapping `Selesai` surrenders focus before IME finalization.
        if !self.dismiss_drawn {
            let _ = draw_mobile_keyboard_dismiss_bar(&self.ctx, self.usable_rect, self.kb_inset);
        }

        finalize_mobile_keyboard_ime(&self.ctx, self.usable_rect);

        // Fill dark backdrop under the docked keyboard region so translucent keyboard corners stay clean.
        if self.kb_inset > 1.0 && self.usable_rect.max.y < self.screen_rect.max.y {
            let kb_rect = egui::Rect::from_min_max(
                egui::pos2(self.screen_rect.min.x, self.usable_rect.max.y),
                self.screen_rect.max,
            );
            let painter = self.ctx.layer_painter(egui::LayerId::new(
                egui::Order::Background,
                egui::Id::new("twg_mobile_keyboard_backdrop"),
            ));
            painter.rect_filled(kb_rect, 0.0, egui::Color32::from_rgb(10, 15, 24));
        }
    }
}

pub fn handle_close_requests(
    mut requests: MessageReader<bevy::window::WindowCloseRequested>,
    primary: Query<(), With<PrimaryWindow>>,
    mut state: ResMut<AppState>,
    mut commands: Commands,
) {
    for request in requests.read() {
        if primary.contains(request.window) {
            if state.pending_app_exit {
                continue;
            }
            if !crate::platform::IS_MOBILE {
                // On desktop, clicking the window close (X) button goes through the same
                // guarded exit flow as "Keluar Aplikasi": unsaved Plot Editor prompt when dirty,
                // otherwise the confirmation dialog + clean WebSocket/playback/log shutdown.
                nav_bar::request_quit_app(&mut state);
            } else if state.screen == AppScreen::PlotSkenario
                && (state.unsaved_change_count() > 0 || state.saving_pending_count > 0)
            {
                state
                    .pending_plot_exit
                    .get_or_insert(PlotExit::Close(request.window));
            } else {
                state.pending_app_exit = true;
            }
        } else {
            commands.entity(request.window).try_despawn();
        }
    }
}

/// Draws the global "Keluar Aplikasi" confirmation modal across all screens and executes
/// clean shutdown (playback stop, WebSocket disconnect, clean shutdown marker, Android
/// `finishAndRemoveTask`, and Bevy `AppExit::Success`) once confirmed.
#[allow(clippy::too_many_arguments)]
pub fn exit_app_modal_and_shutdown_system(
    mut contexts: EguiContexts,
    mut state: ResMut<AppState>,
    mut playback: ResMut<PlaybackState>,
    mut play_rts: ResMut<PlayRtsState>,
    ws: Res<WsClientBridge>,
    mut ui_state: ResMut<UiPointerState>,
    primary_windows: Query<Entity, With<PrimaryWindow>>,
    mut commands: Commands,
    mut app_exit: MessageWriter<bevy::app::AppExit>,
) -> Result {
    if state.show_exit_app_modal && !state.pending_app_exit {
        let ctx = contexts.ctx_mut()?;
        ui_state.modal_or_drag_active = true;
        ui_state.wants_pointer = true;
        ui_state.wants_keyboard = true;

        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            state.show_exit_app_modal = false;
        } else {
            nav_bar::draw_modal_backdrop(ctx, "exit_app_confirm_backdrop");

            let mut confirm = false;
            let mut cancel = false;

            egui::Window::new("Keluar Aplikasi")
                .id(egui::Id::new("twg_exit_app_confirm_modal"))
                .collapsible(false)
                .resizable(false)
                .title_bar(false)
                .order(egui::Order::Tooltip)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .fixed_size(egui::vec2(380.0, 0.0))
                .frame(
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(17, 24, 39))
                        .stroke(egui::Stroke::new(1.5, egui::Color32::from_rgb(185, 28, 28)))
                        .corner_radius(10.0)
                        .inner_margin(egui::Margin::same(18))
                        .shadow(egui::Shadow {
                            offset: [0, 8],
                            blur: 24,
                            spread: 0,
                            color: egui::Color32::from_black_alpha(150),
                        }),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        egui::Frame::new()
                            .fill(egui::Color32::from_rgb(127, 29, 29))
                            .corner_radius(4.0)
                            .inner_margin(egui::Margin::symmetric(7, 2))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("KELUAR")
                                        .size(10.0)
                                        .strong()
                                        .color(egui::Color32::from_rgb(254, 202, 202)),
                                );
                            });
                        ui.label(
                            egui::RichText::new("Keluar Aplikasi")
                                .size(15.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        );
                    });

                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "Apakah Anda yakin ingin menutup {}?",
                            crate::branding::app_title()
                        ))
                        .size(12.5)
                        .color(egui::Color32::from_rgb(203, 213, 225)),
                    );

                    ui.add_space(16.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let quit_btn = egui::Button::new(
                            egui::RichText::new("Ya, Keluar")
                                .size(12.0)
                                .strong()
                                .color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(185, 28, 28))
                        .min_size(egui::vec2(104.0, 30.0));
                        if ui
                            .add(quit_btn)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            confirm = true;
                        }

                        let cancel_btn = egui::Button::new(
                            egui::RichText::new("Batal")
                                .size(12.0)
                                .color(egui::Color32::from_rgb(226, 232, 240)),
                        )
                        .fill(egui::Color32::from_rgb(30, 41, 59))
                        .min_size(egui::vec2(84.0, 30.0));
                        if ui
                            .add(cancel_btn)
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });

            if confirm {
                state.show_exit_app_modal = false;
                state.pending_app_exit = true;
            } else if cancel {
                state.show_exit_app_modal = false;
            }
        }
    }

    if state.pending_app_exit {
        state.pending_app_exit = false;
        state.show_exit_app_modal = false;
        playback.stop_play_test();
        play_rts.reset_all();
        ws.send(crate::net::ws_client::WsOutCommand::Disconnect);
        crate::logging::mark_clean_shutdown();
        crate::platform::request_native_exit();
        app_exit.write(bevy::app::AppExit::Success);
        for window in &primary_windows {
            commands.entity(window).try_despawn();
        }
    }

    Ok(())
}

#[cfg(test)]
mod plot_exit_tests {
    use super::*;
    use bevy::window::WindowCloseRequested;

    #[test]
    fn close_waits_for_confirmation_on_desktop_and_guards_unsaved_plot() {
        let mut app = App::new();
        let mut state = AppState::new(".".into());
        state.screen = AppScreen::PlotSkenario;
        state.skenario_dirty = true;
        app.insert_resource(state)
            .add_message::<WindowCloseRequested>()
            .add_systems(Update, handle_close_requests);
        let window = app.world_mut().spawn(PrimaryWindow).id();
        app.world_mut()
            .write_message(WindowCloseRequested { window });
        app.update();
        assert!(app.world().get_entity(window).is_ok());
        assert_eq!(
            app.world().resource::<AppState>().pending_plot_exit,
            Some(PlotExit::QuitApp)
        );
        assert!(!app.world().resource::<AppState>().show_exit_app_modal);

        let mut state = app.world_mut().resource_mut::<AppState>();
        state.pending_plot_exit = None;
        state.clear_all_dirty();
        app.world_mut()
            .write_message(WindowCloseRequested { window });
        app.update();
        // On desktop, clicking the window close (X) button opens the confirmation dialog
        // instead of despawning immediately.
        assert!(app.world().get_entity(window).is_ok());
        assert!(app.world().resource::<AppState>().show_exit_app_modal);
    }

    #[test]
    fn request_quit_app_guards_unsaved_plot_and_opens_confirm_modal_otherwise() {
        let mut state = AppState::new(".".into());
        state.screen = AppScreen::Login;
        nav_bar::request_quit_app(&mut state);
        if crate::platform::SUPPORTS_APP_EXIT_BUTTON {
            assert!(state.show_exit_app_modal);
            assert!(state.pending_plot_exit.is_none());
        } else {
            assert!(!state.show_exit_app_modal);
        }

        state.show_exit_app_modal = false;
        state.screen = AppScreen::PlotSkenario;
        state.skenario_dirty = true;
        nav_bar::request_quit_app(&mut state);
        if crate::platform::SUPPORTS_APP_EXIT_BUTTON {
            assert!(!state.show_exit_app_modal);
            assert_eq!(state.pending_plot_exit, Some(PlotExit::QuitApp));
        }
    }

    #[test]
    fn keyboard_safe_modal_keeps_full_height_and_preserves_text_focus_across_keyboard_toggle() {
        let _guard = crate::platform::MOBILE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_inset = crate::platform::mobile_keyboard_inset_logical();
        crate::platform::twg_mobile_set_keyboard_inset(0.0);

        let ctx = egui::Context::default();
        let mut s1 = String::from("Admin");
        let mut s2 = String::from("user");
        let mut s3 = String::from("pass");
        let mut first_edit_id = None;
        let mut win_h_idle = 0.0_f32;

        let make_input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };

        // Pass 1 & 2: keyboard closed -> modal must auto-size to full form height (never collapse)
        for pass in 0..2 {
            let mut out = ctx.run_ui(make_input(), |ui| {
                let ctx = ui.ctx().clone();
                let kb = effective_mobile_keyboard_inset(&ctx, false);
                begin_mobile_keyboard_frame(&ctx, kb, false);
                let safe = keyboard_safe_rect(&ctx);
                let max_h = (safe.height() - 80.0).max(150.0);
                let modal_w = (safe.width() - 40.0).clamp(320.0, 470.0);
                let resp = egui::Window::new("Tambah User Baru")
                    .collapsible(false)
                    .resizable(false)
                    .constrain_to(safe)
                    .anchor(egui::Align2::CENTER_CENTER, modal_center_offset(&ctx))
                    .default_width(modal_w)
                    .max_width(modal_w)
                    .show(&ctx, |ui| {
                        ui.set_width(modal_w - 36.0);
                        draw_keyboard_safe_modal_body(ui, "test_modal_scroll", max_h, |ui| {
                            ui.label("Nama Lengkap");
                            let r = ui.add(
                                egui::TextEdit::singleline(&mut s1).desired_width(f32::INFINITY),
                            );
                            if pass == 1 {
                                r.request_focus();
                                first_edit_id = Some(r.id);
                            }
                            ui.add_space(10.0);
                            ui.label("Username");
                            ui.add(
                                egui::TextEdit::singleline(&mut s2).desired_width(f32::INFINITY),
                            );
                            ui.add_space(10.0);
                            ui.label("Password");
                            ui.add(
                                egui::TextEdit::singleline(&mut s3).desired_width(f32::INFINITY),
                            );
                            ui.add_space(14.0);
                            let _ = ui.button("Simpan");
                        });
                    })
                    .unwrap();
                win_h_idle = resp.response.rect.height();
            });
            out.textures_delta.clear();
        }

        assert!(
            win_h_idle >= 160.0,
            "modal should expand to full form height when keyboard is closed, got {win_h_idle}"
        );
        let focused_before = first_edit_id.expect("edit id");
        assert_eq!(ctx.memory(|m| m.focused()), Some(focused_before));

        // Pass 3: simulate iPad/Android virtual keyboard opening (360pt)
        crate::platform::twg_mobile_set_keyboard_inset(360.0);
        let mut second_edit_id = None;
        let mut win_h_kb = 0.0_f32;
        let mut out = ctx.run_ui(make_input(), |ui| {
            let ctx = ui.ctx().clone();
            let kb = effective_mobile_keyboard_inset(&ctx, false);
            begin_mobile_keyboard_frame(&ctx, kb, false);
            let safe = keyboard_safe_rect(&ctx);
            let max_h = (safe.height() - 80.0).max(150.0);
            let modal_w = (safe.width() - 40.0).clamp(320.0, 470.0);
            let resp = egui::Window::new("Tambah User Baru")
                .collapsible(false)
                .resizable(false)
                .constrain_to(safe)
                .anchor(egui::Align2::CENTER_CENTER, modal_center_offset(&ctx))
                .default_width(modal_w)
                .max_width(modal_w)
                .show(&ctx, |ui| {
                    ui.set_width(modal_w - 36.0);
                    draw_keyboard_safe_modal_body(ui, "test_modal_scroll", max_h, |ui| {
                        ui.label("Nama Lengkap");
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut s1).desired_width(f32::INFINITY),
                        );
                        second_edit_id = Some(r.id);
                        ui.add_space(10.0);
                        ui.label("Username");
                        ui.add(egui::TextEdit::singleline(&mut s2).desired_width(f32::INFINITY));
                        ui.add_space(10.0);
                        ui.label("Password");
                        ui.add(egui::TextEdit::singleline(&mut s3).desired_width(f32::INFINITY));
                        ui.add_space(14.0);
                        let _ = ui.button("Simpan");
                    });
                })
                .unwrap();
            win_h_kb = resp.response.rect.height();
        });
        out.textures_delta.clear();

        assert!(
            win_h_kb >= 140.0,
            "modal should remain tall enough above keyboard, got {win_h_kb}"
        );

        assert_eq!(
            second_edit_id,
            Some(focused_before),
            "TextEdit egui::Id must stay identical when virtual keyboard opens"
        );
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(focused_before),
            "TextEdit must keep keyboard focus when virtual keyboard opens"
        );

        crate::platform::twg_mobile_set_keyboard_inset(prev_inset);
    }

    #[test]
    fn plot_editor_panels_keep_ime_output_and_focus_even_when_textedit_is_clipped_by_keyboard() {
        let _guard = crate::platform::MOBILE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_inset = crate::platform::mobile_keyboard_inset_logical();
        crate::platform::twg_mobile_set_keyboard_inset(0.0);

        let ctx = egui::Context::default();
        let mut marker_name = String::from("Unit 1");
        let mut target_edit_id = None;

        let make_input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1024.0, 768.0),
            )),
            ..Default::default()
        };

        // Pass 0..3: keyboard closed, focus a TextEdit placed low down (y ~ 540pt) in Right Panel
        // and let it emit IMEOutput on Pass 2 before the virtual keyboard slides up.
        for pass in 0..3 {
            let mut out = ctx.run_ui(make_input(), |ui| {
                let ctx = ui.ctx().clone();
                let kb = effective_mobile_keyboard_inset(&ctx, false);
                let usable = keyboard_safe_rect_for_inset(ctx.viewport_rect(), kb);
                begin_mobile_keyboard_frame(&ctx, kb, false);
                let mut vp = egui::Ui::new(
                    ctx.clone(),
                    "viewport".into(),
                    egui::UiBuilder::new()
                        .layer_id(egui::LayerId::background())
                        .max_rect(usable),
                );
                egui::Panel::top("plot_top_bar").show(&mut vp, |ui| {
                    ui.add_space(120.0);
                });
                egui::Panel::bottom("editor_bottom_timeline").show(&mut vp, |ui| {
                    ui.label("Bottom");
                });
                egui::Panel::right("editor_right_inspector")
                    .default_size(285.0)
                    .show(&mut vp, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("godot_inspector_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add_space(400.0);
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut marker_name)
                                        .desired_width(f32::INFINITY),
                                );
                                if pass == 1 {
                                    r.request_focus();
                                    target_edit_id = Some(r.id);
                                }
                                ui.add_space(100.0);
                                scroll_focused_ime_into_view(ui);
                            });
                    });
                finalize_mobile_keyboard_ime(&ctx, usable);
            });
            out.textures_delta.clear();
        }

        let edit_id = target_edit_id.expect("edit id");
        assert_eq!(ctx.memory(|m| m.focused()), Some(edit_id));

        // Pass 3..6: virtual keyboard opens (380pt), collapsing top/bottom chrome to 0px placeholders
        // and clipping y ~ 540pt before ScrollArea finishes scrolling. BOTH focus AND platform_output.ime MUST stay active!
        crate::platform::twg_mobile_set_keyboard_inset(380.0);
        for frame_idx in 0..4 {
            let mut out = ctx.run_ui(make_input(), |ui| {
                let ctx = ui.ctx().clone();
                let kb = effective_mobile_keyboard_inset(&ctx, false);
                let usable = keyboard_safe_rect_for_inset(ctx.viewport_rect(), kb);
                begin_mobile_keyboard_frame(&ctx, kb, false);
                let mut vp = egui::Ui::new(
                    ctx.clone(),
                    "viewport".into(),
                    egui::UiBuilder::new()
                        .layer_id(egui::LayerId::background())
                        .max_rect(usable),
                );
                // Top and bottom bars collapsed to 0px placeholders while mobile keyboard is open
                // (preserving `viewport_ui` auto-ID sequence so Left/Right panel TextEdits keep focus).
                egui::Panel::top("plot_top_bar")
                    .frame(egui::Frame::NONE)
                    .exact_size(0.0)
                    .show(&mut vp, |_ui| {});
                egui::Panel::bottom("editor_bottom_timeline")
                    .frame(egui::Frame::NONE)
                    .exact_size(0.0)
                    .show(&mut vp, |_ui| {});
                egui::Panel::right("editor_right_inspector")
                    .default_size(285.0)
                    .show(&mut vp, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("godot_inspector_scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.add_space(400.0);
                                let r = ui.add(
                                    egui::TextEdit::singleline(&mut marker_name)
                                        .desired_width(f32::INFINITY),
                                );
                                assert_eq!(r.id, edit_id, "TextEdit ID must stay stable");
                                ui.add_space(100.0);
                                scroll_focused_ime_into_view(ui);
                            });
                    });
                finalize_mobile_keyboard_ime(&ctx, usable);
            });
            assert!(
                out.platform_output.ime.is_some(),
                "frame {frame_idx}: platform_output.ime must stay Some so bevy_egui never closes the OS keyboard"
            );
            assert_eq!(
                ctx.memory(|m| m.focused()),
                Some(edit_id),
                "frame {frame_idx}: TextEdit focus must stay intact"
            );
            out.textures_delta.clear();
        }

        crate::platform::twg_mobile_set_keyboard_inset(prev_inset);
    }

    #[test]
    fn mobile_text_toolbar_preserves_focus_and_supports_select_copy_cut_paste_and_cursor() {
        let _guard = crate::platform::MOBILE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let prev_inset = crate::platform::mobile_keyboard_inset_logical();
        crate::platform::twg_mobile_set_keyboard_inset(320.0);
        let _ = crate::platform::take_mobile_text_events();

        let ctx = egui::Context::default();
        let mut field = String::from("Hello TWG");
        let mut edit_id = None;

        let mobile_events_to_egui = |evs: Vec<crate::platform::MobileTextEvent>| -> Vec<egui::Event> {
            let mut out = Vec::new();
            for ev in evs {
                match ev {
                    crate::platform::MobileTextEvent::CursorLeft => {
                        for pressed in [true, false] {
                            out.push(egui::Event::Key {
                                key: egui::Key::ArrowLeft,
                                physical_key: None,
                                pressed,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            });
                        }
                    }
                    crate::platform::MobileTextEvent::CursorRight => {
                        for pressed in [true, false] {
                            out.push(egui::Event::Key {
                                key: egui::Key::ArrowRight,
                                physical_key: None,
                                pressed,
                                repeat: false,
                                modifiers: egui::Modifiers::NONE,
                            });
                        }
                    }
                    crate::platform::MobileTextEvent::SelectAll => {
                        for pressed in [true, false] {
                            out.push(egui::Event::Key {
                                key: egui::Key::A,
                                physical_key: None,
                                pressed,
                                repeat: false,
                                modifiers: egui::Modifiers::COMMAND,
                            });
                        }
                    }
                    crate::platform::MobileTextEvent::Copy => out.push(egui::Event::Copy),
                    crate::platform::MobileTextEvent::Cut => out.push(egui::Event::Cut),
                    crate::platform::MobileTextEvent::Paste(s) => out.push(egui::Event::Paste(s)),
                    crate::platform::MobileTextEvent::Text(s) => out.push(egui::Event::Text(s)),
                    _ => {}
                }
            }
            out
        };

        let run_frame = |field: &mut String,
                         edit_id: &mut Option<egui::Id>,
                         events: Vec<egui::Event>,
                         focus_now: bool|
         -> egui::PlatformOutput {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1024.0, 768.0),
                )),
                events,
                ..Default::default()
            };
            let mut full = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                let pointer_down = ctx.input(|i| i.pointer.any_down());
                let kb = effective_mobile_keyboard_inset(&ctx, pointer_down);
                let usable = keyboard_safe_rect_for_inset(ctx.viewport_rect(), kb);
                begin_mobile_keyboard_frame(&ctx, kb, pointer_down);
                egui::Panel::top("test_toolbar_panel").show(ui, |ui| {
                    let r = ui.add(egui::TextEdit::singleline(field));
                    if focus_now {
                        r.request_focus();
                    }
                    *edit_id = Some(r.id);
                });
                let _ = draw_mobile_text_toolbar(&ctx, usable, kb);
                finalize_mobile_keyboard_ime(&ctx, usable);
            });
            full.textures_delta.clear();
            full.platform_output
        };

        // Pass 1-3: focus TextEdit and let pivoted Area toolbar settle its final rect.
        let _ = run_frame(&mut field, &mut edit_id, vec![], true);
        let _ = run_frame(&mut field, &mut edit_id, vec![], false);
        let _ = run_frame(&mut field, &mut edit_id, vec![], false);
        let target_edit_id = edit_id.expect("edit id");
        assert_eq!(ctx.memory(|m| m.focused()), Some(target_edit_id));
        assert!(!text_edit_has_selection(&ctx, target_edit_id));

        let get_rects = || {
            ctx.data(|d| {
                d.get_temp::<MobileToolbarButtonRects>(egui::Id::new(
                    "twg_test_mobile_toolbar_rects",
                ))
            })
            .expect("toolbar rects")
        };

        let tap_pos = |pos: egui::Pos2, field: &mut String, edit_id: &mut Option<egui::Id>| {
            let _ = run_frame(
                field,
                edit_id,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                false,
            );
            let _ = run_frame(
                field,
                edit_id,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                false,
            );
        };

        // 1. Tapping disabled "Salin" with no selection must NOT emit Copy and must keep focus.
        let rects = get_rects();
        tap_pos(rects.copy.center(), &mut field, &mut edit_id);
        assert!(crate::platform::take_mobile_text_events().is_empty());
        assert_eq!(ctx.memory(|m| m.focused()), Some(target_edit_id));

        // 2. Tap "Pilih Semua" -> keeps focus and selects entire text.
        tap_pos(rects.select_all.center(), &mut field, &mut edit_id);
        assert_eq!(ctx.memory(|m| m.focused()), Some(target_edit_id));
        let evs = mobile_events_to_egui(crate::platform::take_mobile_text_events());
        assert!(!evs.is_empty());
        let _ = run_frame(&mut field, &mut edit_id, evs, false);
        assert!(
            text_edit_has_selection(&ctx, target_edit_id),
            "Pilih Semua should select the entire text"
        );

        // 3. Tap "Salin" with selection -> emits OutputCommand::CopyText("Hello TWG") & keeps text.
        let rects = get_rects();
        tap_pos(rects.copy.center(), &mut field, &mut edit_id);
        assert_eq!(ctx.memory(|m| m.focused()), Some(target_edit_id));
        let evs = mobile_events_to_egui(crate::platform::take_mobile_text_events());
        let out = run_frame(&mut field, &mut edit_id, evs, false);
        assert!(
            out.commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "Hello TWG")),
            "Salin should emit CopyText for the selected text"
        );
        assert_eq!(field, "Hello TWG");

        // 4. Tap "Potong" with selection -> emits CopyText and clears the selected text.
        let rects = get_rects();
        tap_pos(rects.cut.center(), &mut field, &mut edit_id);
        assert_eq!(ctx.memory(|m| m.focused()), Some(target_edit_id));
        let evs = mobile_events_to_egui(crate::platform::take_mobile_text_events());
        let out = run_frame(&mut field, &mut edit_id, evs, false);
        assert!(
            out.commands
                .iter()
                .any(|c| matches!(c, egui::OutputCommand::CopyText(t) if t == "Hello TWG")),
            "Potong should emit CopyText before removing selection"
        );
        assert_eq!(field, "");

        // 5. Deliver clipboard paste -> inserts text into the focused TextEdit.
        crate::platform::push_mobile_paste("https://twg.id");
        let evs = mobile_events_to_egui(crate::platform::take_mobile_text_events());
        let _ = run_frame(&mut field, &mut edit_id, evs, false);
        assert_eq!(field, "https://twg.id");

        // 6. Tap "←" twice, then insert "!" -> cursor moved left by 2 chars.
        let rects = get_rects();
        for _ in 0..2 {
            tap_pos(rects.left.center(), &mut field, &mut edit_id);
            let evs = mobile_events_to_egui(crate::platform::take_mobile_text_events());
            let _ = run_frame(&mut field, &mut edit_id, evs, false);
        }
        let _ = run_frame(
            &mut field,
            &mut edit_id,
            vec![egui::Event::Text("!".to_string())],
            false,
        );
        assert_eq!(field, "https://twg.!id");

        // 7. Tap "→" once, then insert "?" -> cursor moved right by 1 char.
        let rects = get_rects();
        tap_pos(rects.right.center(), &mut field, &mut edit_id);
        let evs = mobile_events_to_egui(crate::platform::take_mobile_text_events());
        let _ = run_frame(&mut field, &mut edit_id, evs, false);
        let _ = run_frame(
            &mut field,
            &mut edit_id,
            vec![egui::Event::Text("?".to_string())],
            false,
        );
        assert_eq!(field, "https://twg.!i?d");

        // 8. Tap "Selesai" -> cleanly surrenders focus.
        let rects = get_rects();
        tap_pos(rects.selesai.center(), &mut field, &mut edit_id);
        assert_eq!(ctx.memory(|m| m.focused()), None);

        crate::platform::twg_mobile_set_keyboard_inset(prev_inset);
    }
}
