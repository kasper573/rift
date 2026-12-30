//! Portraits: a still of an actor's head as its appearance alone makes it, with nothing worn,
//! for the interface to show beside what the actor says; and stills of a whole body the same way,
//! for the interface to show a look by.

use std::collections::BTreeMap;

use bevy::asset::{LoadState, RecursiveDependencyLoadState};
use bevy::prelude::*;
use ui::egui;

use super::appearance::look;
use super::look::LookFraming;
use super::model::ActorModel;
use super::render::rig_clip;
use super::{Action, Appearance, Motion, Pose};
use crate::core::content::Content;
use crate::core::content::gltf::MeshBounds;
use crate::core::content::media::GltfInfos;
use crate::core::render::world::body::{self, Body, Figure};
use crate::core::render::world::mannequin::mannequin;
use crate::core::render::world::rig_clip::PendingClips;
use crate::core::stage::still::{self, StillFrame, TakenStill};
use crate::core::units::Seconds;

pub struct PortraitPlugin;

impl Plugin for PortraitPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ActorPortraits>()
            .add_systems(Update, sit);
    }
}

/// The stills taken so far, by the appearance each is of and how it is framed, and those being
/// taken, all at once, each on a layer of its own: a sheet of choices is asked for in one frame,
/// and shows whole as soon as its bodies stand. An appearance whose body shows nothing in a
/// portrait is kept without one.
#[derive(Resource, Default)]
pub struct ActorPortraits {
    taken: Vec<(Sitter, Option<TakenStill>)>,
    asked: Vec<Sitter>,
    sitting: Vec<PortraitSitting>,
}

/// What a still is of: an appearance, whether it shows the head or the whole body, and whether the
/// body stands idle or as it was made.
#[derive(Clone, Debug, PartialEq)]
struct Sitter {
    appearance: Appearance,
    framing: LookFraming,
    idles: bool,
}

impl Sitter {
    fn made(appearance: &Appearance, framing: LookFraming) -> Sitter {
        Sitter {
            appearance: appearance.clone(),
            framing,
            idles: false,
        }
    }

    fn idling(appearance: &Appearance) -> Sitter {
        Sitter {
            appearance: appearance.clone(),
            framing: LookFraming::Body,
            idles: true,
        }
    }
}

impl ActorPortraits {
    /// The portrait of an actor looking as `appearance`, once it is taken.
    pub fn of(&self, appearance: &Appearance) -> Option<egui::TextureId> {
        self.framed(appearance, LookFraming::Face)
    }

    /// Whether an actor looking as `appearance` has a portrait, taken or still to take.
    pub fn has(&self, appearance: &Appearance) -> bool {
        self.has_framed(appearance, LookFraming::Face)
    }

    /// Whether `appearance` has a still framed as `framing` asks, taken or still to take.
    pub fn has_framed(&self, appearance: &Appearance, framing: LookFraming) -> bool {
        self.can_have(&Sitter::made(appearance, framing))
    }

    /// Whether `appearance` has a still of its whole body standing idle, taken or still to take.
    pub fn has_idling(&self, appearance: &Appearance) -> bool {
        self.can_have(&Sitter::idling(appearance))
    }

    /// Has the portrait of an actor looking as `appearance` taken, unless it is taken or on its
    /// way.
    pub fn ask(&mut self, appearance: &Appearance) {
        self.ask_framed(appearance, LookFraming::Face);
    }

    /// The still of `appearance` framed as `framing` asks, once it is taken.
    pub fn framed(&self, appearance: &Appearance, framing: LookFraming) -> Option<egui::TextureId> {
        self.taken_of(&Sitter::made(appearance, framing))
    }

    /// The still of the whole body of `appearance` standing idle, once it is taken.
    pub fn idling(&self, appearance: &Appearance) -> Option<egui::TextureId> {
        self.taken_of(&Sitter::idling(appearance))
    }

    /// How many stills are on their way.
    pub fn waiting(&self) -> usize {
        self.asked.len() + self.sitting.len()
    }

    /// Gives up every still taken and every one asked for: what they were of names files of a
    /// game that loaded again.
    pub fn forget(world: &mut World) {
        let Some(mut portraits) = world.get_resource_mut::<ActorPortraits>() else {
            return;
        };
        let taken = std::mem::take(&mut portraits.taken);
        portraits.asked.clear();
        let sitting = std::mem::take(&mut portraits.sitting);
        for picture in taken.iter().filter_map(|(_, picture)| picture.as_ref()) {
            still::discard(world, picture);
        }
        for sitting in sitting {
            still::strike(world, sitting.still);
        }
    }

    /// Has the still of `appearance` framed as `framing` asks taken, unless it is taken or on its
    /// way.
    pub fn ask_framed(&mut self, appearance: &Appearance, framing: LookFraming) {
        self.sit(Sitter::made(appearance, framing));
    }

    /// Has the still of the whole body of `appearance` standing idle taken, unless it is taken or
    /// on its way.
    pub fn ask_idling(&mut self, appearance: &Appearance) {
        self.sit(Sitter::idling(appearance));
    }

    fn can_have(&self, sitter: &Sitter) -> bool {
        let mut taken = self.taken.iter();
        !taken.any(|(of, picture)| of == sitter && picture.is_none())
    }

    fn taken_of(&self, sitter: &Sitter) -> Option<egui::TextureId> {
        let (_, picture) = self.taken.iter().find(|(of, _)| of == sitter)?;
        Some(picture.as_ref()?.texture)
    }

    fn sit(&mut self, sitter: Sitter) {
        let known = self.taken.iter().any(|(of, _)| *of == sitter)
            || self.asked.contains(&sitter)
            || self.sitting.iter().any(|sitting| sitting.of == sitter);
        if !known {
            self.asked.push(sitter);
        }
    }
}

/// A still being taken: the still, the body standing under it, and what it is still to come to.
struct PortraitSitting {
    of: Sitter,
    still: Entity,
    head: Entity,
    posing: Option<Posing>,
}

/// A body on its way into the clip it idles in, and what it drew where as last seen.
struct Posing {
    clip: Handle<AnimationClip>,
    drew: Vec<[Vec3; 8]>,
}

/// Takes each portrait being sat for once its head stands whole, and sits every one asked for.
fn sit(world: &mut World) {
    let portraits = world.resource::<ActorPortraits>();
    if portraits.sitting.is_empty() && portraits.asked.is_empty()
        || !world.contains_resource::<Content>()
    {
        return;
    }
    world.resource_scope(|world, mut portraits: Mut<ActorPortraits>| {
        for mut sitting in std::mem::take(&mut portraits.sitting) {
            let mut standing = head_standing(world, sitting.head);
            if standing == HeadStanding::Whole && !has_posed(world, &mut sitting) {
                standing = HeadStanding::Rising;
            }
            if standing == HeadStanding::Failed {
                still::strike(world, sitting.still);
                portraits.taken.push((sitting.of, None));
            } else if let Some(picture) =
                still::take(world, sitting.still, standing == HeadStanding::Whole)
            {
                portraits.taken.push((sitting.of, Some(picture)));
            } else {
                portraits.sitting.push(sitting);
            }
        }
        for of in std::mem::take(&mut portraits.asked) {
            let Some((figure, frame)) = framed(world.resource::<Content>(), &of) else {
                portraits.taken.push((of, None));
                continue;
            };
            let still = still::stand(world, frame);
            let head = world
                .spawn((Transform::default(), Visibility::default(), ChildOf(still)))
                .id();
            let posing = of
                .idles
                .then(|| idle(world, &of.appearance, head))
                .flatten();
            body::dress(world, head, &figure);
            portraits.sitting.push(PortraitSitting {
                of,
                still,
                head,
                posing,
            });
        }
    });
}

/// Has the body to stand under `head`, of `appearance`, stand as it idles.
fn idle(world: &mut World, appearance: &Appearance, head: Entity) -> Option<Posing> {
    let content = world.resource::<Content>().clone();
    let model = ActorModel::loaded(&content, appearance.body)?;
    let idle = model.standing_clip(None, &Motion::Action(Action::Idle), Pose::Idle);
    let clip = rig_clip(world, model.rig(), idle);
    let mut stands = mannequin(world, clip.clone());
    stands.hold(Some(Seconds(0.0)));
    world.entity_mut(head).insert(stands);
    Some(Posing {
        clip,
        drew: Vec::new(),
    })
}

/// Whether the body of `sitting`, which stands whole, stands as it is to be pictured: once it is
/// in its clip, what it draws stays where it is, and the still is aimed at that.
fn has_posed(world: &mut World, sitting: &mut PortraitSitting) -> bool {
    let Some(posing) = &mut sitting.posing else {
        return true;
    };
    if world.resource::<PendingClips>().awaits(&posing.clip) {
        return false;
    }
    let body = world.get::<Body>(sitting.head);
    let drawn = body.map_or_else(Vec::new, |body| body.drawn_boxes(world));
    let before = std::mem::replace(&mut posing.drew, drawn);
    if posing.drew.is_empty() || posing.drew != before {
        return false;
    }
    let corners = posing.drew.iter().flatten().copied();
    let bounds = corners.fold((Vec3::MAX, Vec3::MIN), |(min, max), corner| {
        (min.min(corner), max.max(corner))
    });
    still::aim(world, sitting.still, frame_round(bounds));
    sitting.posing = None;
    true
}

/// The meshes a face of a body looking as `appearance` is drawn with, as its portrait shows it:
/// none until its model is loaded, or when its body shows nothing in a portrait.
pub fn face_meshes(content: &Content, appearance: &Appearance) -> Vec<String> {
    let sitter = Sitter::made(appearance, LookFraming::Face);
    framed(content, &sitter).map_or_else(Vec::new, |(figure, _)| {
        figure.skins.into_iter().map(|skin| skin.mesh).collect()
    })
}

/// The square a still of a body looking as `appearance`, framed as `framing`, fits from the front,
/// at the size its model is made, its feet at the origin: none until its model is loaded, or for a
/// face, when its body shows nothing in a portrait.
pub fn frame_of(
    content: &Content,
    appearance: &Appearance,
    framing: LookFraming,
) -> Option<StillFrame> {
    framed(content, &Sitter::made(appearance, framing)).map(|(_, frame)| frame)
}

/// What a still of `of` shows, and the square it fits from the front: the parts the appearance
/// alone lays on its body, and of those for a face only the ones that cover a region the body's
/// portrait shows.
fn framed(content: &Content, of: &Sitter) -> Option<(Figure, StillFrame)> {
    let model = ActorModel::loaded(content, of.appearance.body)?;
    let mut bare = look(content, &of.appearance, &BTreeMap::new());
    let figure = match of.framing {
        LookFraming::Body => model.dressed(&bare),
        LookFraming::Face => {
            let shown = model.def().shown_in_portrait();
            bare.pieces.retain(|laid| {
                let worn = model.piece(laid.piece);
                worn.is_some_and(|worn| worn.covers_any(&shown))
            });
            Figure {
                rig: model.rig().tree.clone(),
                skins: model.pieces(&bare),
            }
        }
    };
    let models = &content.built::<GltfInfos>().0;
    let bounds = figure
        .skins
        .iter()
        .filter_map(|skin| models.get(&skin.mesh))
        .map(|info| info.bounds)
        .reduce(|one, other| MeshBounds {
            min: one.min.min(other.min),
            max: one.max.max(other.max),
        })?;
    Some((figure, frame_round((bounds.min, bounds.max))))
}

/// The square that shows all that lies between `min` and `max`.
fn frame_round((min, max): (Vec3, Vec3)) -> StillFrame {
    let size = max - min;
    StillFrame {
        center: (min + max) / 2.0,
        side: size.x.max(size.y) * ROOM,
    }
}

#[derive(PartialEq)]
enum HeadStanding {
    Rising,
    Whole,
    /// A skin's model or something it is made of failed to load, so it never shows.
    Failed,
}

/// How far the body standing under `head` is: whole once every skin of it is bound to its rig and
/// shown.
fn head_standing(world: &World, head: Entity) -> HeadStanding {
    let Some(children) = world.get::<Children>(head) else {
        return HeadStanding::Rising;
    };
    let assets = world.resource::<AssetServer>();
    let skins: Vec<(Entity, &WorldAssetRoot)> = children
        .iter()
        .filter_map(|child| Some((child, world.get::<WorldAssetRoot>(child)?)))
        .collect();
    let failed = skins.iter().any(|(_, file)| {
        matches!(
            assets.get_load_states(&file.0),
            Some((LoadState::Failed(_), _, _) | (_, _, RecursiveDependencyLoadState::Failed(_)))
        )
    });
    let shown = |(skin, _): &(Entity, &WorldAssetRoot)| {
        world.get::<Visibility>(*skin) != Some(&Visibility::Hidden)
    };
    if failed {
        HeadStanding::Failed
    } else if !skins.is_empty() && skins.iter().all(shown) {
        HeadStanding::Whole
    } else {
        HeadStanding::Rising
    }
}

/// How much wider than the head its portrait is, so that no part of it touches the edge.
const ROOM: f32 = 1.1;
