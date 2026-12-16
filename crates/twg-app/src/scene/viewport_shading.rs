#[cfg(not(any(target_os = "android", target_os = "ios")))]
use bevy::pbr::wireframe::{Wireframe, WireframeConfig};
use bevy::prelude::*;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use twg_shared::models::BaseLayer;

use crate::state::{AppScreen, AppState, PlaybackState, ViewportShadingMode};

/// Tag placed on non-object 3D meshes (map tiles, indoor floor/floor-plan,
/// selection highlight rings, asset preview stage floor) so Plot Editor
/// Wireframe / Solid shading modes only affect 3D objects on the map.
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct IgnoreViewportShading;

/// Stores a mesh entity's original `StandardMaterial` handle while it is
/// temporarily overridden by Solid or Wireframe viewport shading.
#[derive(Component, Debug, Clone)]
pub struct ShadingSavedMaterial {
    pub original: Handle<StandardMaterial>,
}

/// Tracks which non-default viewport shading mode is currently applied to a mesh entity.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadingOverrideActive(pub ViewportShadingMode);

#[derive(Resource)]
pub struct ViewportShadingResources {
    pub solid_material: Handle<StandardMaterial>,
    pub last_applied_mode: ViewportShadingMode,
}

pub fn setup_viewport_shading_system(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let solid_material = materials.add(StandardMaterial {
        base_color: Color::srgb(0.76, 0.78, 0.82),
        perceptual_roughness: 0.62,
        metallic: 0.04,
        reflectance: 0.35,
        double_sided: true,
        cull_mode: None,
        ..default()
    });
    commands.insert_resource(ViewportShadingResources {
        solid_material,
        last_applied_mode: ViewportShadingMode::MaterialTexture,
    });
}

fn effective_shading_mode(state: &AppState, playback: &PlaybackState) -> ViewportShadingMode {
    if state.screen == AppScreen::PlotSkenario
        && !playback.play_test_mode
        && !state.is_plot_import_preview_active()
    {
        state.viewport_shading
    } else {
        ViewportShadingMode::MaterialTexture
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn wireframe_color_for_layer(layer: BaseLayer) -> Color {
    match layer {
        BaseLayer::GridLight | BaseLayer::BlankLight => Color::srgb(0.10, 0.14, 0.22),
        BaseLayer::Osm => Color::srgb(0.08, 0.14, 0.24),
        BaseLayer::Satellite
        | BaseLayer::GridDark
        | BaseLayer::BlankDark
        | BaseLayer::FloorPlan => Color::srgb(0.84, 0.94, 1.0),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
#[allow(clippy::type_complexity)]
pub fn sync_viewport_shading_system(
    mut commands: Commands,
    state: Res<AppState>,
    playback: Res<PlaybackState>,
    mut shading_res: ResMut<ViewportShadingResources>,
    mut wireframe_config: ResMut<WireframeConfig>,
    all_meshes_q: Query<
        (
            Entity,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&ShadingSavedMaterial>,
            Option<&ShadingOverrideActive>,
            Has<Wireframe>,
        ),
        (With<Mesh3d>, Without<IgnoreViewportShading>),
    >,
    dirty_meshes_q: Query<
        (
            Entity,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&ShadingSavedMaterial>,
            Option<&ShadingOverrideActive>,
            Has<Wireframe>,
        ),
        (
            With<Mesh3d>,
            Without<IgnoreViewportShading>,
            Or<(
                Without<ShadingOverrideActive>,
                Changed<MeshMaterial3d<StandardMaterial>>,
                Added<Mesh3d>,
            )>,
        ),
    >,
    overridden_q: Query<
        (Entity, Option<&ShadingSavedMaterial>, Has<Wireframe>),
        With<ShadingOverrideActive>,
    >,
) {
    let target_mode = effective_shading_mode(&state, &playback);
    let mode_changed = shading_res.last_applied_mode != target_mode;
    shading_res.last_applied_mode = target_mode;

    // Never turn on global wireframe (map tiles & ground must stay clean)
    if wireframe_config.global {
        wireframe_config.global = false;
    }

    match target_mode {
        ViewportShadingMode::MaterialTexture => {
            if overridden_q.is_empty() {
                return;
            }
            for (entity, saved, has_wire) in &overridden_q {
                let mut ec = commands.entity(entity);
                if let Some(saved) = saved {
                    ec.insert(MeshMaterial3d(saved.original.clone()));
                }
                ec.remove::<ShadingSavedMaterial>()
                    .remove::<ShadingOverrideActive>();
                if has_wire {
                    ec.remove::<Wireframe>();
                }
            }
        }
        ViewportShadingMode::Solid => {
            let solid_handle = shading_res.solid_material.clone();
            let apply_solid = |commands: &mut Commands,
                               entity: Entity,
                               cur_mat: Option<&MeshMaterial3d<StandardMaterial>>,
                               active: Option<&ShadingOverrideActive>,
                               has_wire: bool| {
                let new_original = cur_mat
                    .filter(|m| m.0 != solid_handle)
                    .map(|m| m.0.clone());
                let needs_solid_mat = cur_mat.is_none_or(|m| m.0 != solid_handle);
                let needs_active = active.is_none_or(|a| a.0 != ViewportShadingMode::Solid);

                if new_original.is_none() && !needs_solid_mat && !has_wire && !needs_active {
                    return;
                }

                let mut ec = commands.entity(entity);
                if let Some(orig) = new_original {
                    ec.insert(ShadingSavedMaterial { original: orig });
                }
                if needs_solid_mat {
                    ec.insert(MeshMaterial3d(solid_handle.clone()));
                }
                if has_wire {
                    ec.remove::<Wireframe>();
                }
                if needs_active {
                    ec.insert(ShadingOverrideActive(ViewportShadingMode::Solid));
                }
            };

            if mode_changed {
                for (entity, cur_mat, _saved, active, has_wire) in &all_meshes_q {
                    apply_solid(&mut commands, entity, cur_mat, active, has_wire);
                }
            } else {
                for (entity, cur_mat, _saved, active, has_wire) in &dirty_meshes_q {
                    apply_solid(&mut commands, entity, cur_mat, active, has_wire);
                }
            }
        }
        ViewportShadingMode::Wireframe => {
            let desired_color = wireframe_color_for_layer(state.active_base_layer);
            if wireframe_config.default_color != desired_color {
                wireframe_config.default_color = desired_color;
            }
            if wireframe_config.xray_mode {
                wireframe_config.xray_mode = false;
            }

            let solid_handle = shading_res.solid_material.clone();
            let apply_wireframe = |commands: &mut Commands,
                                   entity: Entity,
                                   cur_mat: Option<&MeshMaterial3d<StandardMaterial>>,
                                   active: Option<&ShadingOverrideActive>,
                                   has_wire: bool| {
                let new_original = cur_mat
                    .filter(|m| m.0 != solid_handle)
                    .map(|m| m.0.clone());
                let needs_strip_mat = cur_mat.is_some();
                let needs_wire = !has_wire;
                let needs_active = active.is_none_or(|a| a.0 != ViewportShadingMode::Wireframe);

                if new_original.is_none() && !needs_strip_mat && !needs_wire && !needs_active {
                    return;
                }

                let mut ec = commands.entity(entity);
                if let Some(orig) = new_original {
                    ec.insert(ShadingSavedMaterial { original: orig });
                }
                if needs_strip_mat {
                    ec.remove::<MeshMaterial3d<StandardMaterial>>();
                }
                if needs_wire {
                    ec.insert(Wireframe);
                }
                if needs_active {
                    ec.insert(ShadingOverrideActive(ViewportShadingMode::Wireframe));
                }
            };

            if mode_changed {
                for (entity, cur_mat, _saved, active, has_wire) in &all_meshes_q {
                    apply_wireframe(&mut commands, entity, cur_mat, active, has_wire);
                }
            } else {
                for (entity, cur_mat, _saved, active, has_wire) in &dirty_meshes_q {
                    apply_wireframe(&mut commands, entity, cur_mat, active, has_wire);
                }
            }
        }
    }
}

/// Mobile-safe viewport shading system (Android / iPadOS): avoids GPU `POLYGON_MODE_LINE`
/// wireframe pipeline requirements by mapping Wireframe cleanly onto Solid shading.
#[cfg(any(target_os = "android", target_os = "ios"))]
#[allow(clippy::type_complexity)]
pub fn sync_viewport_shading_system(
    mut commands: Commands,
    state: Res<AppState>,
    playback: Res<PlaybackState>,
    mut shading_res: ResMut<ViewportShadingResources>,
    all_meshes_q: Query<
        (
            Entity,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&ShadingSavedMaterial>,
            Option<&ShadingOverrideActive>,
        ),
        (With<Mesh3d>, Without<IgnoreViewportShading>),
    >,
    dirty_meshes_q: Query<
        (
            Entity,
            Option<&MeshMaterial3d<StandardMaterial>>,
            Option<&ShadingSavedMaterial>,
            Option<&ShadingOverrideActive>,
        ),
        (
            With<Mesh3d>,
            Without<IgnoreViewportShading>,
            Or<(
                Without<ShadingOverrideActive>,
                Changed<MeshMaterial3d<StandardMaterial>>,
                Added<Mesh3d>,
            )>,
        ),
    >,
    overridden_q: Query<(Entity, Option<&ShadingSavedMaterial>), With<ShadingOverrideActive>>,
) {
    let raw_mode = effective_shading_mode(&state, &playback);
    let target_mode = match raw_mode {
        ViewportShadingMode::Wireframe => ViewportShadingMode::Solid,
        other => other,
    };
    let mode_changed = shading_res.last_applied_mode != target_mode;
    shading_res.last_applied_mode = target_mode;

    match target_mode {
        ViewportShadingMode::MaterialTexture => {
            if overridden_q.is_empty() {
                return;
            }
            for (entity, saved) in &overridden_q {
                let mut ec = commands.entity(entity);
                if let Some(saved) = saved {
                    ec.insert(MeshMaterial3d(saved.original.clone()));
                }
                ec.remove::<ShadingSavedMaterial>()
                    .remove::<ShadingOverrideActive>();
            }
        }
        ViewportShadingMode::Solid | ViewportShadingMode::Wireframe => {
            let solid_handle = shading_res.solid_material.clone();
            let apply_solid = |commands: &mut Commands,
                               entity: Entity,
                               cur_mat: Option<&MeshMaterial3d<StandardMaterial>>,
                               active: Option<&ShadingOverrideActive>| {
                let new_original = cur_mat
                    .filter(|m| m.0 != solid_handle)
                    .map(|m| m.0.clone());
                let needs_solid_mat = cur_mat.is_none_or(|m| m.0 != solid_handle);
                let needs_active = active.is_none_or(|a| a.0 != ViewportShadingMode::Solid);
                if new_original.is_none() && !needs_solid_mat && !needs_active {
                    return;
                }
                let mut ec = commands.entity(entity);
                if let Some(orig) = new_original {
                    ec.insert(ShadingSavedMaterial { original: orig });
                }
                if needs_solid_mat {
                    ec.insert(MeshMaterial3d(solid_handle.clone()));
                }
                if needs_active {
                    ec.insert(ShadingOverrideActive(ViewportShadingMode::Solid));
                }
            };
            if mode_changed {
                for (entity, cur_mat, _saved, active) in &all_meshes_q {
                    apply_solid(&mut commands, entity, cur_mat, active);
                }
            } else {
                for (entity, cur_mat, _saved, active) in &dirty_meshes_q {
                    apply_solid(&mut commands, entity, cur_mat, active);
                }
            }
        }
    }
}
