//! Portraits: a still of an actor's head as its appearance alone makes it, with nothing worn,
//! for the interface to show beside what the actor says; and stills of a whole body the same way,
//! for the interface to show a look by.

use std::collections::BTreeMap;

use bevy::asset::{LoadState, RecursiveDependencyLoadState};
use bevy::prelude::*;
use ui::egui;

use super::Appearance;
use super::appearance::look;
use super::look::LookFraming;
use super::model::ActorModel;
use crate::core::content::Content;
use crate::core::content::gltf::MeshBounds;
use crate::core::content::media::GltfInfos;
use crate::core::render::world::body::{self, Figure};
use crate::core::stage::still::{self, StillFrame, TakenStill};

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

/// What a still is of: an appearance, and whether it shows the head or the whole body.
#[derive(Clone, Debug, PartialEq)]
struct Sitter {
    appearance: Appearance,
    framing: LookFraming,
}

impl ActorPortraits {
    /// The portrait of an actor looking as `appearance`, once it is taken.
    pub fn of(&self, appearance: &Appearance) -> Option<egui::TextureId> {
        self.framed(appearance, LookFraming::Face)
    }

    /// Whether an actor looking as `appearance` has a portrait, taken or still to take.
    pub fn has(&self, appearance: &Appearance) -> bool {
        let sitter = Sitter {
            appearance: appearance.clone(),
            framing: LookFraming::Face,
        };
        !self
            .taken
            .iter()
            .any(|(of, picture)| *of == sitter && picture.is_none())
    }

    /// Has the portrait of an actor looking as `appearance` taken, unless it is taken or on its
    /// way.
    pub fn ask(&mut self, appearance: &Appearance) {
        self.ask_framed(appearance, LookFraming::Face);
    }

    /// The still of `appearance` framed as `framing` asks, once it is taken.
    pub fn framed(&self, appearance: &Appearance, framing: LookFraming) -> Option<egui::TextureId> {
        let sitter = Sitter {
            appearance: appearance.clone(),
            framing,
        };
        self.taken
            .iter()
            .find(|(of, _)| *of == sitter)
            .and_then(|(_, picture)| picture.as_ref())
            .map(|picture| picture.texture)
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
        let sitter = Sitter {
            appearance: appearance.clone(),
            framing,
        };
        let known = self.taken.iter().any(|(of, _)| *of == sitter)
            || self.asked.contains(&sitter)
            || self.sitting.iter().any(|sitting| sitting.of == sitter);
        if !known {
            self.asked.push(sitter);
        }
    }
}

/// A still being taken: the still, and the body standing under it.
struct PortraitSitting {
    of: Sitter,
    still: Entity,
    head: Entity,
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
        for sitting in std::mem::take(&mut portraits.sitting) {
            let standing = head_standing(world, sitting.head);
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
            body::dress(world, head, &figure);
            portraits.sitting.push(PortraitSitting { of, still, head });
        }
    });
}

/// The meshes a face of a body looking as `appearance` is drawn with, as its portrait shows it:
/// none until its model is loaded, or when its body shows nothing in a portrait.
pub fn face_meshes(content: &Content, appearance: &Appearance) -> Vec<String> {
    let sitter = Sitter {
        appearance: appearance.clone(),
        framing: LookFraming::Face,
    };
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
    framed(
        content,
        &Sitter {
            appearance: appearance.clone(),
            framing,
        },
    )
    .map(|(_, frame)| frame)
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
                skins: model.clothes(&bare),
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
    let size = bounds.max - bounds.min;
    let frame = StillFrame {
        center: (bounds.min + bounds.max) / 2.0,
        side: size.x.max(size.y) * ROOM,
    };
    Some((figure, frame))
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
