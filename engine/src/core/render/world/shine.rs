//! Light a vfx lays over a thing's own lit surface: a tint, a rim round its silhouette and a glow,
//! over its body and over what it holds apart. Every world material reads them from one buffer by
//! the slot its mesh's tag names, so a thing lit apart from the rest keeps sharing its materials
//! with them. The tag also tells how much of a fading thing has gone.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::MeshTag;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::render_resource::ShaderType;
use bevy::render::storage::ShaderBuffer;

use super::afloat::LiquidLid;
use super::gpu::clearing::ClearedAway;
use super::opacity::Opacity;

/// What a vfx lays over a thing this frame: over its body, and over what it holds.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct SurfaceShine {
    pub body: SurfaceLook,
    pub held: SurfaceLook,
}

/// One look laid over a surface, each colour in linear light with its strength in alpha.
#[derive(ShaderType, Clone, Copy, Debug, Default, PartialEq)]
pub struct SurfaceLook {
    /// The colour the surface takes, by its own lightness.
    pub tint: Vec4,
    /// Light round the silhouette, brightest where the surface turns away from the eye.
    pub rim: Vec4,
    /// Light added evenly over the surface.
    pub glow: Vec4,
    /// A sphere the look is seen within, fading out past it: xyz its centre, w its radius, 0 for
    /// everywhere.
    pub mask: Vec4,
}

/// A piece of what the thing it names holds, wherever it hangs: in that thing's own hand, or laid
/// on another body that carries it, as a mount carries its rider's gear. It is part of its holder
/// alone, and a look laid over what its holder holds covers it rather than one laid over a body.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
#[relationship(relationship_target = Holds)]
pub struct HeldPiece(pub Entity);

/// The pieces a thing holds, wherever each hangs.
#[derive(Component, Debug, Default)]
#[relationship_target(relationship = HeldPiece)]
pub struct Holds(Vec<Entity>);

/// Every entity `thing` is drawn with, each with whether it is part of what the thing holds: its
/// own tree, less the pieces another thing holds, and the pieces it holds, wherever they hang.
/// `children` gives what hangs from an entity, `holder` whose piece an entity is, if it is one,
/// and `held` the pieces an entity holds.
pub fn drawn_with<C, H, P>(thing: Entity, children: C, holder: H, held: P) -> Vec<(Entity, bool)>
where
    C: Fn(Entity) -> Vec<Entity>,
    H: Fn(Entity) -> Option<Entity>,
    P: Fn(Entity) -> Vec<Entity>,
{
    let mut found = Vec::new();
    let mut pending = vec![(thing, false)];
    pending.extend(held(thing).into_iter().map(|piece| (piece, true)));
    while let Some((at, in_held)) = pending.pop() {
        found.push((at, in_held));
        pending.extend(
            children(at)
                .into_iter()
                .filter(|child| holder(*child).is_none())
                .map(|child| (child, in_held)),
        );
    }
    found
}

/// Every entity `thing` is drawn with, as [`drawn_with`] walks them, read from `world`.
pub fn drawn_with_in(world: &World, thing: Entity) -> Vec<(Entity, bool)> {
    drawn_with(
        thing,
        |at| {
            world
                .get::<Children>(at)
                .map(|under| under.iter().collect())
                .unwrap_or_default()
        },
        |at| world.get::<HeldPiece>(at).map(|piece| piece.0),
        |at| {
            world
                .get::<Holds>(at)
                .map(|holds| holds.iter().collect())
                .unwrap_or_default()
        },
    )
}

/// The systems that tag every mesh with its fade and its look: what lays a look this frame does so
/// before them.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct MeshesTagged;

/// The buffer every world material reads the looks from, by slot; slot 0 is no look at all.
pub const SHINE_BUFFER: Handle<ShaderBuffer> = Handle::Uuid(
    bevy::asset::uuid::Uuid::from_u128(0x5e1f_ace0_0000_4000_8000_0000_0000_0109),
    std::marker::PhantomData,
);

/// How a mesh's tag is laid out: its low bits how many of 255 pixels it drops for fading, the next
/// how far of 255 it stands in the camera's subject's way, the share of it that clears where it
/// hides them, a bit for being left out of the camera's picture whole, and the bits over all
/// those its look's slot.
const CLEARS_SHIFT: u32 = 8;
pub(super) const CLEARS: u32 = 255 << CLEARS_SHIFT;
const LEFT_OUT: u32 = 1 << 16;
const LOOK_SHIFT: u32 = 17;

pub(super) fn install(app: &mut App) {
    let mut buffers = app.world_mut().resource_mut::<Assets<ShaderBuffer>>();
    let none = ShaderBuffer::new(looks_words(&[]), RenderAssetUsages::default());
    buffers
        .insert(SHINE_BUFFER.id(), none)
        .expect("a uuid asset id never goes stale");
}

/// Tags every mesh under a fading, clearing or shining thing with how much of it to drop, whether
/// it clears where it hides the camera's subject, whether it is left out of the camera's picture
/// and the slot of the look it wears, those its scene spawns among them meanwhile, and lays the looks in
/// the buffer. A mesh takes each from the nearest thing it is drawn with that says it: its own
/// tree's, or for a piece another thing holds, its holder's. A mesh under a thing that stopped
/// shining loses its look. A lid over the liquid keeps its tag for the liquid's level.
#[allow(clippy::too_many_arguments)]
pub(super) fn tag(
    fading: Query<(Entity, Ref<Opacity>)>,
    clearing: Query<(Entity, Ref<ClearedAway>)>,
    shining: Query<(Entity, &SurfaceShine)>,
    mut stopped: RemovedComponents<SurfaceShine>,
    said: Query<(Option<&Opacity>, Option<&ClearedAway>)>,
    holders: Query<&ChildOf>,
    children: Query<&Children>,
    meshes: Query<Option<&MeshTag>, (With<Mesh3d>, Without<LiquidLid>)>,
    pieces: Query<&HeldPiece>,
    holding: Query<&Holds>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
    mut laid: Local<Vec<SurfaceLook>>,
    mut commands: Commands,
) {
    let mut roots: Vec<Entity> = fading
        .iter()
        .filter(|(_, opacity)| opacity.is_changed() || opacity.0 < 1.0)
        .map(|(entity, _)| entity)
        .chain(
            clearing
                .iter()
                .filter(|(_, away)| away.is_changed() || **away != ClearedAway::default())
                .map(|(entity, _)| entity),
        )
        .chain(stopped.read())
        .collect();
    let mut looks = Vec::new();
    let mut slots: HashMap<Entity, u32> = HashMap::default();
    for (entity, shine) in &shining {
        slots.insert(entity, looks.len() as u32 + 1);
        looks.extend([shine.body, shine.held]);
        roots.push(entity);
    }
    if *laid != looks {
        if let Some(mut buffer) = buffers.get_mut(&SHINE_BUFFER) {
            *buffer = ShaderBuffer::new(looks_words(&looks), RenderAssetUsages::default());
        }
        *laid = looks;
    }
    let drawn_under = |part: Entity| {
        std::iter::successors(Some((part, false)), |&(at, held)| match pieces.get(at) {
            Ok(piece) => Some((piece.0, true)),
            Err(_) => holders.get(at).ok().map(|parent| (parent.parent(), held)),
        })
    };
    let mut tagged_now = HashSet::new();
    for root in roots {
        let parts = drawn_with(
            root,
            |at| {
                children
                    .get(at)
                    .map(|under| under.iter().collect())
                    .unwrap_or_default()
            },
            |at| pieces.get(at).ok().map(|piece| piece.0),
            |at| {
                holding
                    .get(at)
                    .map(|holds| holds.iter().collect())
                    .unwrap_or_default()
            },
        );
        for (part, _) in parts {
            let Ok(tagged) = meshes.get(part) else {
                continue;
            };
            if !tagged_now.insert(part) {
                continue;
            }
            let shown = drawn_under(part)
                .find_map(|(at, _)| said.get(at).ok().and_then(|(opacity, _)| opacity.copied()))
                .map_or(1.0, |opacity| opacity.0);
            let cleared = drawn_under(part)
                .find_map(|(at, _)| said.get(at).ok().and_then(|(_, away)| away.copied()))
                .unwrap_or_default();
            let slot = drawn_under(part)
                .find_map(|(at, held)| slots.get(&at).map(|&slot| slot + u32::from(held)))
                .unwrap_or(0);
            let wanted = dropped(shown)
                | in_the_way(cleared.in_the_way) << CLEARS_SHIFT
                | if cleared.holds_the_eye { LEFT_OUT } else { 0 }
                | slot << LOOK_SHIFT;
            if tagged.map_or(0, |tag| tag.value) != wanted {
                commands.entity(part).try_insert(MeshTag::new(wanted));
            }
        }
    }
}

/// How far of 255 a mesh stands in the way of the camera's subject that stands `share` in it.
fn in_the_way(share: f32) -> u32 {
    (share.clamp(0.0, 1.0) * 255.0).round() as u32
}

/// How many of 255 pixels a mesh drops that shows `opacity` of itself.
fn dropped(opacity: f32) -> u32 {
    ((1.0 - opacity.clamp(0.0, 1.0)) * 255.0).round() as u32
}

/// The looks as the buffer holds them, after the empty one at slot 0.
fn looks_words(looks: &[SurfaceLook]) -> Vec<f32> {
    std::iter::once(SurfaceLook::default())
        .chain(looks.iter().copied())
        .flat_map(|look| {
            [look.tint, look.rim, look.glow, look.mask]
                .into_iter()
                .flat_map(|word| word.to_array())
        })
        .collect()
}
