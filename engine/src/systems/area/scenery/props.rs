//! How an area's props stand and look: where a placement stands its prop, and the materials of a
//! prop's model the game's shaders draw.

use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use bevy::world_serialization::WorldAssetRoot;

use super::SkyLit;
use crate::core::assets;
use crate::core::content::gltf::GltfInfo;
use crate::core::content::{Content, FileHashes, ImageRef};
use crate::core::ground::{Heightfield, LiquidSurface};
use crate::core::math::Pos;
use crate::core::render::video::{PropDetail, VideoPreferences};
use crate::core::render::world::gpu::arena::{Housed, ModelVertex};
use crate::core::render::world::gpu::clearing::{self, ClearedAway, Clearing, ClearingAim};
use crate::core::render::world::material::{
    LookWear, MaterialLook, PictureKind, PictureRead, SceneLooks, material_picture, plain_material,
};
use crate::core::render::world::opacity::Opacity;
use crate::core::render::{Look, RenderOrigin, ShownStoreys};
use crate::core::units::Meters;
use crate::core::vfx::render::{self as vfx_render, DrawnElsewhere, SiteExtent};
use crate::core::vfx::standing::StandingVfx;
use crate::core::work::Work;
use crate::systems::area::PropPlacement;
use crate::systems::area::material::{MaterialDef, MaterialId};
use crate::systems::area::prop::{PropDef, PropEffect, PropId};
use crate::systems::area::sky::SkyNow;
use crate::systems::area::snap::SnapSurfaces;
use crate::systems::build::{BuiltPart, BuiltShape};
use crate::systems::liquid::ripples::RippleSpot;

/// How big a thing drawn as a model of `info` at `scale` times its size is, for what plays on it.
pub fn extent_of(info: &GltfInfo, scale: f32) -> SiteExtent {
    let size = info.bounds.max - info.bounds.min;
    SiteExtent {
        footprint: Vec2::new(size.x, size.z) * scale,
        height: info.bounds.max.y * scale,
    }
}

/// The prop whose model an entity shows: an object's look, a prop held in a hand, a resource or a
/// dropped item. Its model stands once the pictures of the prop's own materials are ready,
/// dressed in them.
#[derive(Component, Clone, Copy, Debug)]
#[require(Transform, Visibility)]
pub struct ShowsProp(pub PropId);

/// Stands the model of every prop shown whose materials have become ready since.
pub(super) fn show_props(world: &mut World) {
    let waiting: Vec<(Entity, PropId)> = world
        .query_filtered::<(Entity, &ShowsProp), Without<WorldAssetRoot>>()
        .iter(world)
        .map(|(entity, shown)| (entity, shown.0))
        .collect();
    if waiting.is_empty() {
        return;
    }
    let content = world.resource::<Content>().clone();
    for (entity, prop) in waiting {
        let def = prop.get(&content);
        let Some(file) = def.model_file() else {
            continue;
        };
        let Some(looks) = compiled_looks(world, &content, def) else {
            continue;
        };
        // A look's shader draws in the stage the arenas stand props in, reading where each
        // instance stands from them; a model shown alone stands in no arena, so it wears the
        // look's pictures without it.
        let looks = looks
            .into_iter()
            .map(|look| MaterialLook {
                shader: None,
                ..look
            })
            .collect();
        let model = assets::model_scene(
            world.resource::<crate::core::work::Work>(),
            world.resource::<AssetServer>(),
            file.to_owned(),
        );
        if let Ok(mut shown) = world.get_entity_mut(entity) {
            shown.insert((WorldAssetRoot(model), SceneLooks(looks)));
        }
    }
}

/// The shape the engine builds an entity shows by itself, standing in no arena, in the materials
/// it is built in. It is built off the frame, and is [`BuiltShown`] once it shows.
#[derive(Component, Clone, Debug)]
#[require(Transform, Visibility)]
pub struct ShowsBuilt(pub Arc<BuiltShape>);

/// On an entity whose [`ShowsBuilt`] shows.
#[derive(Component)]
pub struct BuiltShown;

/// A mesh of a shape for each material it is drawn in, being made or made.
#[derive(Component)]
pub(super) enum BuiltMeshes {
    Making(Task<Vec<(MaterialId, Mesh)>>),
    Made(Vec<(MaterialId, Handle<Mesh>)>),
}

/// Has every shape shown by itself built, and shows each once it is and the materials it is
/// drawn in are ready.
pub(super) fn show_built(world: &mut World) {
    let waiting: Vec<Entity> = world
        .query_filtered::<Entity, (With<ShowsBuilt>, Without<BuiltShown>)>()
        .iter(world)
        .collect();
    if waiting.is_empty() {
        return;
    }
    let content = world.resource::<Content>().clone();
    for entity in waiting {
        let Some(parts) = built_meshes(world, &content, entity) else {
            continue;
        };
        let dressed: Option<Vec<_>> = parts
            .into_iter()
            .map(|(material, mesh)| {
                let look = MaterialLook {
                    shader: None,
                    ..compiled_look(world, &content, "", material.get(&content))?
                };
                Some((mesh, plain_material(world, &look)?, look.shadow))
            })
            .collect();
        let Some(dressed) = dressed else {
            continue;
        };
        for (mesh, material, shadow) in dressed {
            let mut part = world.spawn((Mesh3d(mesh), MeshMaterial3d(material), ChildOf(entity)));
            if !shadow {
                part.insert(NotShadowCaster);
            }
        }
        world
            .entity_mut(entity)
            .insert(BuiltShown)
            .remove::<BuiltMeshes>();
    }
}

/// The meshes of the shape `entity` shows, asked for the first time and none until they are made.
fn built_meshes(
    world: &mut World,
    content: &Content,
    entity: Entity,
) -> Option<Vec<(MaterialId, Handle<Mesh>)>> {
    let Some(mut held) = world.get_mut::<BuiltMeshes>(entity) else {
        let shape = world.get::<ShowsBuilt>(entity)?.0.clone();
        let content = content.clone();
        let making = world
            .resource::<Work>()
            .spawn(&super::BUILDING, async move {
                let model = shape.model(&content);
                let parts = model.parts.into_iter();
                parts.map(|part| (part.material, mesh_of(part))).collect()
            });
        world.entity_mut(entity).insert(BuiltMeshes::Making(making));
        return None;
    };
    let made = match &mut *held {
        BuiltMeshes::Made(made) => return Some(made.clone()),
        BuiltMeshes::Making(making) => check_ready(making)?,
    };
    let mut meshes = world.resource_mut::<Assets<Mesh>>();
    let made: Vec<_> = made
        .into_iter()
        .map(|(material, mesh)| (material, meshes.add(mesh)))
        .collect();
    world
        .entity_mut(entity)
        .insert(BuiltMeshes::Made(made.clone()));
    Some(made)
}

fn mesh_of(part: BuiltPart) -> Mesh {
    let each = |of: fn(&ModelVertex) -> [f32; 2]| part.vertices.iter().map(of).collect::<Vec<_>>();
    let positions: Vec<[f32; 3]> = part.vertices.iter().map(|at| at.position).collect();
    let normals: Vec<[f32; 3]> = part.vertices.iter().map(|at| at.normal).collect();
    let (uvs, uvs_b) = (each(|at| at.uv), each(|at| at.uv_b));
    let mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
    .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, uvs_b)
    .with_inserted_indices(Indices::U32(part.indices));
    // A mesh the tangents can't be worked out for is drawn without its relief.
    let plain = mesh.clone();
    mesh.with_generated_tangents().unwrap_or(plain)
}

/// Tells every model shown alone how far it clears where it hides the clearing camera's subject,
/// by the rule the culling kernel clears the props an area stands by: one whose prop fades clears
/// round the subject as far as it stands in their way, or is left out whole while its box holds
/// the eye. While the camera frames a body whole, every model clears so, unless its box holds the
/// eye or the body. What nothing clears shows whole.
pub(super) fn clear_in_the_way(
    clearing: Res<Clearing>,
    content: Option<Res<Content>>,
    cameras: Query<&GlobalTransform>,
    shown: Query<(Entity, &ShowsProp, &GlobalTransform, Option<&ClearedAway>)>,
    mut commands: Commands,
) {
    let aimed = clearing.0.and_then(|aim| {
        let eye = cameras.get(aim.camera).ok()?.translation();
        Some((aim, eye, content?))
    });
    for (entity, prop, at, was) in &shown {
        let was = was.copied().unwrap_or_default();
        let now = aimed
            .as_ref()
            .map_or_else(ClearedAway::default, |(aim, eye, content)| {
                cleared(aim, *eye, content, prop.0, at)
            });
        if now != was {
            commands.entity(entity).try_insert(now);
        }
    }
}

/// What a prop acts through where it stands, as the content the world holds now tells it: a
/// scenery may stand an area of the content before it until it has worked out what the new one
/// changed.
#[derive(Component, Clone, Debug, PartialEq)]
pub(super) struct Acts {
    file: String,
    prop: Option<PropId>,
    effects: Vec<PropEffect>,
    /// The points of its model its vfx are made for.
    sockets: Vec<String>,
    /// Whether any of its vfx wraps its model.
    coats: bool,
}

impl Acts {
    fn of(content: &Content, file: &str) -> Acts {
        let prop = content.by_path::<PropDef>(file);
        let effects = prop.map_or_else(Vec::new, |prop| prop.get(content).effects.clone());
        let vfx = || effects.iter().map(|effect| effect.play.effect.get(content));
        Acts {
            file: file.to_owned(),
            prop,
            sockets: vfx().filter_map(|vfx| vfx.socket.clone()).collect(),
            coats: vfx().any(|vfx| vfx.coats()),
            effects,
        }
    }

    /// Whether `content` tells of it as it stands.
    pub(super) fn stands_in(&self, content: &Content) -> bool {
        *self == Acts::of(content, &self.file)
    }
}

/// Stands, under `root`, what a placed prop acts through of its own accord: the prop's place
/// and size and each point of its model its vfx name, where the model has it, for its vfx to
/// play on, and where it sends ripples over the liquid, the spot they spread from. It stands in
/// the part of a building `housed` tells.
pub(super) fn stand_acting(
    world: &mut World,
    content: &Content,
    ground: (&Heightfield, &LiquidSurface),
    surfaces: &SnapSurfaces,
    (placed, housed): (&PropPlacement, Housed),
    root: Entity,
) -> Entity {
    let def = placed.prop.get(content);
    let info = def.info(content);
    let stands = surfaces
        .stand(ground, placed)
        .transform(world.resource::<RenderOrigin>());
    let extent = info.map_or(
        SiteExtent {
            footprint: Vec2::ONE,
            height: 1.0,
        },
        |info| extent_of(info, placed.scale),
    );
    let stood = world
        .spawn((
            stands,
            GlobalTransform::from(stands),
            Visibility::default(),
            extent,
            StandingVfx::default(),
            housed,
            ChildOf(root),
        ))
        .id();
    let acts = Acts::of(
        &world.resource::<Content>().clone(),
        placed.prop.path(content),
    );
    play_effects(world, &acts.effects, stood);
    if let Some(ripples) = def.ripples {
        world.entity_mut(stood).insert(RippleSpot(ripples));
    }
    // The arena draws the prop itself, so the model it shows here stands hidden, only for its
    // coats to wrap.
    if let Some(prop) = acts.prop.filter(|_| acts.coats) {
        world
            .entity_mut(stood)
            .insert((ShowsProp(prop), Visibility::Hidden, DrawnElsewhere));
    }
    for socket in &acts.sockets {
        let rests = info.and_then(|info| {
            let node = info.tree.named(socket)?;
            info.tree.worlds().get(node).copied()
        });
        if let Some(rests) = rests {
            let within = Transform::from_matrix(rests);
            world.spawn((
                Name::new(socket.clone()),
                within,
                GlobalTransform::from(stands * within),
                ChildOf(stood),
            ));
        }
    }
    world.entity_mut(stood).insert(acts);
    stood
}

/// How far the shaders of `def`'s materials draw past its model at most, in the model's metres.
pub(super) fn overhang(content: &Content, def: &PropDef) -> Meters {
    def.materials
        .values()
        .map(|material| material.get(content).reach(content))
        .fold(
            Meters(0.0),
            |most, overhang| {
                if overhang > most { overhang } else { most }
            },
        )
}

/// The materials of `def`'s model the game draws its own way, each with its pictures and its
/// shader's parameters, once every one of their pictures is read and their shaders compiled.
pub fn compiled_looks(
    world: &mut World,
    content: &Content,
    def: &PropDef,
) -> Option<Vec<MaterialLook>> {
    let looks: Vec<Option<MaterialLook>> = def
        .materials
        .iter()
        .map(|(name, material)| compiled_look(world, content, name, material.get(content)))
        .collect();
    looks.into_iter().collect()
}

/// `material` as the game draws the material a model names `name`, once every one of its
/// pictures is read and its shader compiled.
pub fn compiled_look(
    world: &mut World,
    content: &Content,
    name: &str,
    material: &MaterialDef,
) -> Option<MaterialLook> {
    let hashes = content.built::<FileHashes>();
    let largest = world
        .get_resource::<VideoPreferences>()
        .map_or_else(PropDetail::default, |video| video.detail)
        .largest_picture();
    let mut picture = |image: &Option<ImageRef>, kind| {
        let Some(image) = image else {
            return Some(None);
        };
        let held = hashes.0.get(image.as_str()).map(|hash| hash.hash.as_str());
        match material_picture(
            world,
            image.as_str(),
            held.unwrap_or_default(),
            kind,
            largest,
        ) {
            PictureRead::Waiting => None,
            PictureRead::Ready(picture) => Some(Some(picture)),
            PictureRead::Unreadable => Some(None),
        }
    };
    let color = picture(&material.picture, PictureKind::Color);
    let normal = picture(&material.relief, PictureKind::Relief);
    let wear = match &material.wear {
        Some(wear) => {
            let mask = picture(&Some(wear.mask.clone()), PictureKind::Mask)?;
            let mottle = picture(&Some(wear.mottle.clone()), PictureKind::Mask)?;
            mask.zip(mottle).map(|(mask, mottle)| LookWear {
                mask,
                mottle,
                colors: [wear.from, wear.to].map(|color| color.color().to_linear()),
            })
        }
        None => None,
    };
    let shader = match &material.drawn_by {
        Some(drawn_by) => Some((
            vfx_render::compiled_shader(world, drawn_by.shader)?,
            drawn_by.uniform(content),
        )),
        None => None,
    };
    Some(MaterialLook {
        material: name.to_owned(),
        color: color?,
        normal: normal?,
        wear,
        params: shader
            .as_ref()
            .map(|(_, params)| *params)
            .unwrap_or_default(),
        shader: shader.map(|(shader, _)| shader),
        translucency: material.translucency,
        shadow: material.shadow,
    })
}

/// Has what `prop` shows play `effects`: each at the point of the prop it names, which stands for
/// the point of a model it is made for, and those that name none on the prop itself, which finds
/// the points of its model they are made for.
pub fn play_effects(world: &mut World, effects: &[PropEffect], prop: Entity) {
    let (at_points, on_prop): (Vec<_>, Vec<_>) = effects
        .iter()
        .cloned()
        .partition(|effect| effect.at.is_some());
    let extent = world.get::<SiteExtent>(prop).copied();
    let housed = world.get::<Housed>(prop).copied();
    for effect in at_points {
        let Some(at) = effect.at else {
            continue;
        };
        let point = super::model_point(Pos::new(at.x.0, at.y.0), at.height);
        let vfx = effect.play.effect.get(world.resource::<Content>());
        let socket = vfx.socket.clone();
        let mut plays = world.spawn((
            Transform::from_translation(point),
            Visibility::default(),
            StandingVfx::default(),
            SkyEffects(vec![effect]),
            ChildOf(prop),
        ));
        if let Some(extent) = extent {
            plays.insert(extent);
        }
        if let Some(housed) = housed {
            plays.insert(housed);
        }
        if let Some(socket) = socket {
            plays.with_child((Name::new(socket), Transform::default()));
        }
    }
    if !on_prop.is_empty() {
        world
            .entity_mut(prop)
            .insert((StandingVfx::default(), SkyEffects(on_prop)));
    }
}

/// The vfx a shown prop plays, each under the sky it follows.
#[derive(Component)]
pub(super) struct SkyEffects(Vec<PropEffect>);

/// Has every shown prop play the vfx the sky holds now, starting and ending them as it turns.
pub(super) fn play_by_sky(now: Res<SkyNow>, mut shown: Query<(&SkyEffects, &mut StandingVfx)>) {
    for (effects, mut standing) in &mut shown {
        let plays = PropEffect::playing(&effects.0, &now);
        if standing.plays != plays {
            standing.plays = plays;
        }
    }
}

/// Fades out what stands in a building over the storey the viewer inside it is on, as the
/// picture lifts off the storeys over it, and back in once the viewer is no longer under it, as
/// fast as the clearing's look says. A light that follows the sky is dimmed by what lets it shine.
pub(super) fn lift_housed(
    shown: Res<ShownStoreys>,
    time: Res<Time>,
    look: Option<Res<Look>>,
    housed: Query<(Entity, &Housed, Option<&Opacity>), Without<SkyLit>>,
    mut commands: Commands,
) {
    let inside = shown.housed();
    let step = look.map_or(1.0, |look| {
        time.delta_secs() / look.clearing.fades.0.max(f32::EPSILON)
    });
    for (entity, housed, opacity) in &housed {
        let wanted = if housed.lifted_from(inside) { 0.0 } else { 1.0 };
        let was = opacity.map_or(1.0, |opacity| opacity.0);
        if was != wanted {
            let now = was + (wanted - was).clamp(-step, step);
            commands.entity(entity).try_insert(Opacity(now));
        }
    }
}

/// How a model of `prop` standing `at` clears: where its prop fades, round the subject as far as
/// it stands in their way, or left out whole while its box holds the eye; while the camera frames
/// a body whole, round the subject as far as it stands in their way whether its prop fades or not,
/// unless its box holds the eye or the body.
fn cleared(
    aim: &ClearingAim,
    eye: Vec3,
    content: &Content,
    prop: PropId,
    at: &GlobalTransform,
) -> ClearedAway {
    let def = prop.get(content);
    let info = def.info(content);
    let Some(info) = info.filter(|_| def.fade || aim.everything) else {
        return ClearedAway::default();
    };
    let (low, high) = (info.bounds.min, info.bounds.max);
    let local = at.affine().inverse();
    let eye = local.transform_point3(eye);
    let body = aim.body().in_frame(&local);
    let within = |point: Vec3| point.cmpge(low).all() && point.cmple(high).all();
    let in_the_way = clearing::in_the_way(low, high, eye, body);
    if def.fade {
        return ClearedAway {
            in_the_way,
            holds_the_eye: within(eye),
        };
    }
    let holds = [body.foot, (body.foot + body.top) / 2.0, body.top]
        .into_iter()
        .chain([eye])
        .any(within);
    ClearedAway {
        in_the_way: if holds { 0.0 } else { in_the_way },
        holds_the_eye: false,
    }
}
