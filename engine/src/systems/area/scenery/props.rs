//! How an area's props stand and look: where a placement stands its prop, and the materials of a
//! prop's model the game's shaders draw.

use bevy::prelude::*;
use bevy::shape::{Aabb3d, RayCast3d};
use bevy::world_serialization::WorldAssetRoot;

use super::SkyLit;
use crate::core::assets;
use crate::core::content::gltf::GltfInfo;
use crate::core::content::media::GltfInfos;
use crate::core::content::{Content, FileHashes, ImageRef};
use crate::core::ground::{Heightfield, LiquidSurface};
use crate::core::render::video::{PropDetail, VideoPreferences};
use crate::core::render::world::gpu::arena::Housed;
use crate::core::render::world::gpu::clearing::{ClearedAway, Clearing, ClearingAim};
use crate::core::render::world::material::{
    LookWear, MaterialLook, PictureKind, PictureRead, SceneLooks, material_picture,
};
use crate::core::render::world::opacity::Opacity;
use crate::core::render::{RenderOrigin, ShownStoreys};
use crate::core::units::Meters;
use crate::core::vfx::render::{self as vfx_render, DrawnElsewhere, SiteExtent};
use crate::core::vfx::standing::StandingVfx;
use crate::core::vfx::uniform::{ParamsUniform, ShaderValue};
use crate::systems::area::PropPlacement;
use crate::systems::area::prop::{PropDef, PropEffect, PropId};
use crate::systems::area::prop_material::PropMaterialDef;
use crate::systems::area::sky::SkyNow;
use crate::systems::area::snap::SnapSurfaces;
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
            def.model.path(),
        );
        if let Ok(mut shown) = world.get_entity_mut(entity) {
            shown.insert((WorldAssetRoot(model), SceneLooks(looks)));
        }
    }
}

/// Moves every model shown alone whose prop fades a step toward cleared while it stands in the way
/// of the clearing camera's view of its subject, and back toward whole once it doesn't, by the
/// rule the culling kernel clears the props an area stands by: round the subject, or left out
/// whole while its box holds the eye. While the camera frames a body whole, every model in the way
/// of any of it clears, unless its box holds the eye or the body. What nothing clears shows whole.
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
                cleared(aim, *eye, content, prop.0, at, was)
            });
        if now != was {
            commands.entity(entity).try_insert(now);
        }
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
    let info = content.built::<GltfInfos>().0.get(def.model.as_str());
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
    if !def.effects.is_empty() {
        world
            .entity_mut(stood)
            .insert(SkyEffects(def.effects.clone()));
    }
    if let Some(ripples) = def.ripples {
        world.entity_mut(stood).insert(RippleSpot(ripples));
    }
    // The arena draws the prop itself, so the model it shows here stands hidden, only for its
    // coats to wrap.
    if def
        .effects
        .iter()
        .any(|effect| effect.play.vfx.get(content).coats())
    {
        world.entity_mut(stood).insert((
            ShowsProp(placed.prop),
            Visibility::Hidden,
            DrawnElsewhere,
        ));
    }
    let sockets = def
        .effects
        .iter()
        .filter_map(|effect| effect.play.vfx.get(content).socket.as_deref());
    for socket in sockets {
        let rests = info.and_then(|info| {
            let node = info.tree.named(socket)?;
            info.tree.worlds().get(node).copied()
        });
        if let Some(rests) = rests {
            let within = Transform::from_matrix(rests);
            world.spawn((
                Name::new(socket.to_owned()),
                within,
                GlobalTransform::from(stands * within),
                ChildOf(stood),
            ));
        }
    }
    stood
}

/// How far the shaders of `def`'s materials draw past its model at most, in the model's metres.
pub(super) fn overhang(content: &Content, def: &PropDef) -> Meters {
    def.materials
        .values()
        .map(|material| material.get(content).overhang)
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
    material: &PropMaterialDef,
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
    let color = picture(&material.color, PictureKind::Color);
    let normal = picture(&material.normal, PictureKind::Relief);
    let wear = match &material.wear {
        Some(wear) => {
            let mask = picture(&Some(wear.mask.clone()), PictureKind::Mask)?;
            let mottle = picture(&Some(wear.mottle.clone()), PictureKind::Mask)?;
            mask.zip(mottle).map(|(mask, mottle)| LookWear {
                mask,
                mottle,
                colors: [wear.colors.from, wear.colors.to].map(|color| color.color().to_linear()),
            })
        }
        None => None,
    };
    let shader = match material.shader {
        Some(shader) => Some((
            vfx_render::compiled_shader(world, shader)?,
            ParamsUniform::pack(shader.get(content), |param| {
                material.params.get(param).copied().map(ShaderValue::from)
            }),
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

/// The vfx a shown prop plays, each under the sky it follows.
#[derive(Component)]
pub struct SkyEffects(pub Vec<PropEffect>);

/// Has every shown prop play the vfx the sky holds now, starting and ending them as it turns.
pub(super) fn play_by_sky(now: Res<SkyNow>, mut shown: Query<(&SkyEffects, &mut StandingVfx)>) {
    for (effects, mut standing) in &mut shown {
        let plays = PropEffect::playing(&effects.0, &now);
        if standing.plays != plays {
            standing.plays = plays;
        }
    }
}

/// Shows nothing of what stands in a building over the storey the viewer inside it is on, as
/// the picture leaves out the storey it stands on. A light that follows the sky is dimmed by
/// what lets it shine.
pub(super) fn lift_housed(
    shown: Res<ShownStoreys>,
    housed: Query<(Entity, &Housed, Option<&Opacity>), Without<SkyLit>>,
    mut commands: Commands,
) {
    let inside = shown.housed();
    for (entity, housed, opacity) in &housed {
        let wanted = if housed.lifted_from(inside) { 0.0 } else { 1.0 };
        if opacity.map_or(1.0, |opacity| opacity.0) != wanted {
            commands.entity(entity).try_insert(Opacity(wanted));
        }
    }
}

/// How far a model of `prop` standing `at` has cleared this frame, having cleared `was` far: a
/// step toward cleared while the way from the eye to the subject's foot, middle or top passes
/// through its box or as near it as the subject reaches round.
fn cleared(
    aim: &ClearingAim,
    eye: Vec3,
    content: &Content,
    prop: PropId,
    at: &GlobalTransform,
    was: ClearedAway,
) -> ClearedAway {
    let def = prop.get(content);
    let info = content.built::<GltfInfos>().0.get(def.model.as_str());
    let Some(info) = info.filter(|_| def.fade || aim.everything) else {
        return ClearedAway::default();
    };
    let bounds = Aabb3d {
        min: info.bounds.min.into(),
        max: info.bounds.max.into(),
    };
    let local = at.affine().inverse();
    let eye = local.transform_point3(eye);
    let subject = [aim.target - aim.span, aim.target, aim.target + aim.span]
        .map(|point| local.transform_point3(point));
    let within = |point: Vec3| Vec3::from(bounds.closest_point(point)) == point;
    if def.fade && within(eye) {
        return ClearedAway {
            holds_the_eye: true,
            ..was
        };
    }
    let reach = Vec3A::splat(aim.radius.0 as f32 / at.scale().max_element());
    let near = Aabb3d {
        min: bounds.min - reach,
        max: bounds.max + reach,
    };
    let in_the_way = subject.iter().any(|&to| crosses(eye, to, near));
    let holds = within(eye) || subject.iter().any(|&point| within(point));
    let wanted = if in_the_way && (def.fade || !holds) {
        0.0
    } else {
        1.0
    };
    ClearedAway {
        shown: was.shown + (wanted - was.shown).clamp(-aim.step, aim.step),
        holds_the_eye: false,
    }
}

/// Whether the way from `from` to `to` passes through `bounds`.
fn crosses(from: Vec3, to: Vec3, bounds: Aabb3d) -> bool {
    let way = to - from;
    Dir3::new(way).is_ok_and(|toward| {
        RayCast3d::new(from, toward, way.length())
            .aabb_intersection_at(&bounds)
            .is_some()
    })
}
