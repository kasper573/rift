//! Which of the meshes bevy draws stand still, for what is drawn of them once to be kept.

use std::collections::{HashMap, HashSet};

use bevy::asset::prelude::AssetChanged;
use bevy::camera::visibility::VisibilityRange;
use bevy::ecs::query::QueryFilter;
use bevy::mesh::MeshTag;
use bevy::mesh::morph::MeshMorphWeights;
use bevy::mesh::skinning::SkinnedMesh;
use bevy::prelude::*;
use bevy::render::{ExtractSchedule, MainWorld, RenderApp};

use super::material::WorldMaterial;
use super::shadow_views::Stamp;

pub struct StillMeshesPlugin;

impl Plugin for StillMeshesPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<StillMeshChanges>()
            .add_systems(Last, tell_still_meshes);
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .init_resource::<StillMeshes>()
                .add_systems(ExtractSchedule, take_still_meshes);
        }
    }
}

/// How each mesh that looks otherwise only as its transform, its mesh, its tag or its material is
/// written looks now. A mesh that isn't here may look otherwise every frame.
#[derive(Resource, Default)]
pub struct StillMeshes(HashMap<Entity, Stamp>);

impl StillMeshes {
    pub fn looks(&self, mesh: Entity) -> Option<Stamp> {
        self.0.get(&mesh).copied()
    }
}

/// Which meshes stand still, and those that came to look otherwise since the render world last
/// took them: how each looks now, or that it stands still no more.
#[derive(Resource, Default)]
struct StillMeshChanges {
    still: HashSet<Entity>,
    changed: Vec<(Entity, Option<Stamp>)>,
}

/// The meshes nothing but their own components moves: a skin's joints and a morph's weights move a
/// mesh's points, and a range of distances fades it as the camera moves.
#[derive(QueryFilter)]
struct Unmoved {
    _filter: (
        With<Mesh3d>,
        Without<SkinnedMesh>,
        Without<MeshMorphWeights>,
        Without<VisibilityRange>,
    ),
}

type RewrittenMesh = Or<(
    Changed<GlobalTransform>,
    Changed<Mesh3d>,
    AssetChanged<Mesh3d>,
    Changed<MeshTag>,
)>;

type RewrittenMaterial<M> = Or<(Changed<MeshMaterial3d<M>>, AssetChanged<MeshMaterial3d<M>>)>;

type Rewritten = Or<(
    RewrittenMesh,
    RewrittenMaterial<StandardMaterial>,
    RewrittenMaterial<WorldMaterial>,
)>;

/// Given what moves it but by its own components.
type SetMoving = Or<(
    Added<SkinnedMesh>,
    Added<MeshMorphWeights>,
    Added<VisibilityRange>,
)>;

type Retold = (With<Mesh3d>, Or<(Rewritten, SetMoving)>);

type Materials = AnyOf<(
    &'static MeshMaterial3d<StandardMaterial>,
    &'static MeshMaterial3d<WorldMaterial>,
)>;

fn tell_still_meshes(
    mut told: ResMut<StillMeshChanges>,
    meshes: Query<Materials, Unmoved>,
    rewritten: Query<Entity, Retold>,
    mut gone: RemovedComponents<Mesh3d>,
    mut untagged: RemovedComponents<MeshTag>,
    worlds: Res<Assets<WorldMaterial>>,
) {
    // A game's own shader may move what it draws; bevy's standard one never does.
    let stands = |mesh: Entity| match meshes.get(mesh) {
        Ok((_, Some(world))) => {
            (worlds.get(&world.0)).is_some_and(|material| material.extension.shader.is_none())
        }
        Ok((Some(_), None)) => true,
        Ok((None, None)) | Err(_) => false,
    };
    let StillMeshChanges { still, changed } = told.bypass_change_detection();
    for mesh in (rewritten.iter()).chain(gone.read()).chain(untagged.read()) {
        if stands(mesh) {
            still.insert(mesh);
            changed.push((mesh, Some(Stamp::next())));
        } else if still.remove(&mesh) {
            changed.push((mesh, None));
        }
    }
}

fn take_still_meshes(mut main: ResMut<MainWorld>, mut still: ResMut<StillMeshes>) {
    let mut told = main.resource_mut::<StillMeshChanges>();
    for (mesh, looks) in told.bypass_change_detection().changed.drain(..) {
        match looks {
            Some(looks) => still.0.insert(mesh, looks),
            None => still.0.remove(&mesh),
        };
    }
}
