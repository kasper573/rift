//! What the card in hand would stand, shown as what it will be: the buildings and the walls of
//! what the next gesture lays, built as the game builds them, each where it would land.

use std::collections::HashSet;
use std::sync::Arc;

use bevy::prelude::*;
use engine::core::content::{ContentScope, rescoped};
use engine::core::render::world::opacity::Opacity;
use engine::core::render::{RenderOrigin, WorldPlace};
use engine::systems::area::prop::{PropDef, PropId, PropPlacement};
use engine::systems::area::scenery::{BuiltShown, ShowsBuilt, ShowsProp};
use engine::systems::area::{AreaModule, InHand, LaidModule, PlacedModule, SceneNode};
use engine::systems::build::{BuiltKey, BuiltPiece, BuiltShape};
use ui::egui;

use super::ahead::{Ahead, Shown};
use super::draw::{self, DrawnChange, Held, MOST_GHOSTS, OFF_SCREEN};
use super::{AreaFrame, WrittenStroke};
use super::{nodes, shapes};
use crate::app::Editor;
use crate::project::FilesStep;

/// What the gesture in hand, or the next one from under the pointer, would stand. Nothing where
/// it takes away, and nothing inside a building, whose roof would hide the storey worked on.
pub(super) fn of<'a>(editor: &Editor, view_key: &str, frame: &'a AreaFrame) -> &'a InHand {
    frame.in_hand.get_or_init(|| {
        let inside = editor.views.area.view(view_key).inside.is_some();
        let takes_away = frame.response.ctx.input(Held::of).take_away;
        let nodes = match draw::would_lay(editor, view_key, frame) {
            Some(Ok(lays)) if !inside && !takes_away => standing_nodes(frame, &lays.changes),
            _ => Vec::new(),
        };
        if nodes.is_empty() {
            return InHand::default();
        }
        let area = frame.area().at_hand();
        let laid = area.laid_in_hand(&frame.content, &nodes);
        let walls = (laid.iter())
            .filter(|placed| matches!(placed.module, LaidModule::Wall(_)))
            .filter_map(|placed| shapes::laid_bounds(&placed.module));
        let beside: Vec<&PlacedModule> = walls
            .flat_map(|wall| frame.on_ground_within(wall))
            .collect();
        area.stands_in_hand(&frame.content, beside.iter().copied(), &laid)
    })
}

/// The nodes of `changes` that would stand something built or keep something stocked, as the game
/// loaded names their files. A life that stands already shows whom it keeps by itself.
fn standing_nodes(frame: &AreaFrame, changes: &[DrawnChange]) -> Vec<SceneNode> {
    let mut held: Vec<AreaModule> = Vec::new();
    for change in changes {
        match change {
            DrawnChange::Add(module) => held.push(module.clone()),
            DrawnChange::Set(_, module @ (AreaModule::Building(_) | AreaModule::Wall(_))) => {
                held.push(module.clone());
            }
            DrawnChange::AddNodes(added) => {
                held.extend(nodes::modules(added).into_iter().map(|part| part.module));
            }
            _ => {}
        }
    }
    let to = ContentScope::of(&frame.content);
    held.iter()
        .filter(|module| is_built_or_stocked(module))
        .take(MOST_GHOSTS)
        .filter_map(|module| rescoped(module, frame.reader.scope(), &to).ok())
        .map(SceneNode::module)
        .collect()
}

/// Whether `module` stands something built or keeps something stocked, or may as a copy does.
pub(super) fn is_built_or_stocked(module: &AreaModule) -> bool {
    match module {
        AreaModule::Building(_) | AreaModule::Wall(_) | AreaModule::Group(_) => true,
        AreaModule::Life(life) => !life.outline.is_empty(),
        _ => false,
    }
}

/// The corners of the boxes `held` fills, on the screen.
pub(super) fn corners(frame: &AreaFrame, held: &InHand) -> Vec<egui::Pos2> {
    let built =
        (held.pieces.iter()).map(|piece| (place_of(piece), piece.shape.low, piece.shape.high));
    let props = held.props.iter().filter_map(|placed| {
        let info = placed.prop.get(&frame.content).info(&frame.content)?;
        Some((stands(frame, placed), info.bounds.min, info.bounds.max))
    });
    built
        .chain(props)
        .flat_map(|(place, low, high)| {
            (0..8).map(move |corner| {
                let end = |axis: usize| [low, high][corner >> axis & 1][axis];
                place.out_of_model(Vec3::new(end(0), end(1), end(2)))
            })
        })
        .map(|corner| frame.canvas.point_at(corner))
        .filter(|corner| frame.canvas.screen.expand(OFF_SCREEN).contains(*corner))
        .collect()
}

/// Where a prop not laid yet stands on the ground of the area.
fn stands(frame: &AreaFrame, placed: &PropPlacement) -> WorldPlace {
    let area = frame.area();
    (area.snap_surfaces().for_props_of(&frame.content))
        .stand((area.heights.at_hand(), area.liquid.at_hand()), placed)
}

fn place_of(piece: &BuiltPiece) -> WorldPlace {
    WorldPlace {
        rotation: Quat::from_rotation_y(-piece.yaw.radians().0),
        ..WorldPlace::at(piece.at, piece.foot)
    }
}

/// What a viewport is asked to stand of an edit over a scene that is yet to hold it.
#[derive(Clone)]
pub struct AskedAhead {
    /// The change the scene is of.
    pub(super) over: FilesStep,
    pub(super) models: AskedInHand,
    /// The nodes of the scene it stands in place of.
    pub(super) stands_for: Arc<HashSet<String>>,
    /// The ground of it, by the revision it is laid by: none where it changes none.
    pub(super) ground: Option<u64>,
    /// The change it is of.
    pub(super) made: FilesStep,
    /// That change where it is all there is to see of it.
    pub(super) step: Option<FilesStep>,
}

impl AskedAhead {
    /// Which of `asked` stands over the scene of the change `stands`, with the nodes it stands in
    /// place of there: the latest over another, in place of none, until one is worked out over that.
    pub(super) fn standing(
        asked: &[AskedAhead],
        stands: Option<FilesStep>,
    ) -> Option<(&AskedAhead, Option<&HashSet<String>>)> {
        if let Some(over) = asked.iter().find(|asked| Some(asked.over) == stands) {
            return Some((over, Some(&over.stands_for)));
        }
        let ahead = |asked: &&AskedAhead| stands.is_none_or(|stands| asked.made > stands);
        let latest = asked.iter().filter(ahead).max_by_key(|asked| asked.made)?;
        Some((latest, None))
    }
}

impl AskedAhead {
    pub(super) fn of(
        frame: &AreaFrame,
        ahead: &Ahead,
        written: Option<&WrittenStroke>,
    ) -> Vec<AskedAhead> {
        let asked = |shown| AskedAhead::over(frame, shown, written);
        ahead.shown().iter().map(asked).collect()
    }

    fn over(frame: &AreaFrame, shown: &Shown, written: Option<&WrittenStroke>) -> AskedAhead {
        let held = &shown.stands;
        let known = |placed: &PropPlacement| {
            let prop = (frame.content).by_path::<PropDef>(placed.prop.path(&shown.content))?;
            Some(PropPlacement {
                prop,
                ..placed.clone()
            })
        };
        let props = held.props.iter().chain(&held.things).filter_map(known);
        AskedAhead {
            models: AskedInHand::standing(frame, &held.pieces, props),
            stands_for: shown.stands_for.clone(),
            ground: shown.ground.as_ref().map(|ground| {
                let laid = written.filter(|written| written.step == shown.step);
                laid.map_or(ground.revision, |written| written.terrain.revision)
            }),
            over: shown.over,
            made: shown.step,
            step: shown.whole.then_some(shown.step),
        }
    }
}

/// What a viewport is asked to show of what is in hand, each where it would stand.
#[derive(Clone, Default)]
pub struct AskedInHand(Vec<(HandModel, WorldPlace)>);

#[derive(Clone)]
enum HandModel {
    Built(Arc<BuiltShape>),
    Prop(PropId),
}

#[derive(Clone, Copy, PartialEq)]
enum HandKey {
    Built(BuiltKey),
    Prop(PropId),
}

impl AskedInHand {
    pub(super) fn of(frame: &AreaFrame, held: &InHand) -> AskedInHand {
        AskedInHand::standing(frame, &held.pieces, held.props.iter().cloned())
    }

    fn standing(
        frame: &AreaFrame,
        pieces: &[BuiltPiece],
        props: impl Iterator<Item = PropPlacement>,
    ) -> AskedInHand {
        let built =
            (pieces.iter()).map(|piece| (HandModel::Built(piece.shape.clone()), place_of(piece)));
        let props = props.map(|placed| (HandModel::Prop(placed.prop), stands(frame, &placed)));
        AskedInHand(built.chain(props).collect())
    }

    fn keys(&self) -> Vec<HandKey> {
        let key = |model: &HandModel| match model {
            HandModel::Built(shape) => HandKey::Built(shape.key),
            HandModel::Prop(prop) => HandKey::Prop(*prop),
        };
        self.0.iter().map(|(model, _)| key(model)).collect()
    }
}

/// How much shows of what is in hand: less than the whole, so it is told from what stands.
pub(super) const HELD: Opacity = Opacity(0.7);

/// The models of what is in hand, standing in a viewport. What takes another shape shows once all
/// of it is built, what it was standing until then.
pub(super) struct StandingInHand {
    shows: Opacity,
    shown: Option<HandModels>,
    coming: Option<HandModels>,
}

struct HandModels {
    root: Entity,
    models: Vec<(HandKey, Entity)>,
}

impl StandingInHand {
    /// Nothing yet, what comes to stand showing as `shows` says.
    pub fn new(shows: Opacity) -> StandingInHand {
        StandingInHand {
            shows,
            shown: None,
            coming: None,
        }
    }

    /// Stands what is `asked` for under `parent`, in place of what stood: whether it stands.
    pub fn stand(&mut self, world: &mut World, asked: &AskedInHand, parent: Entity) -> bool {
        if asked.0.is_empty() {
            self.clear(world);
            return true;
        }
        let keys = asked.keys();
        if self.shown.as_ref().is_some_and(|shown| shown.is(&keys)) {
            despawn(world, self.coming.take());
        } else if !self.coming.as_ref().is_some_and(|coming| coming.is(&keys)) {
            despawn(world, self.coming.take());
            self.coming = Some(HandModels::spawn(world, asked, &keys, (parent, self.shows)));
        }
        if let Some(coming) = self.coming.take_if(|coming| coming.built(world)) {
            world.entity_mut(coming.root).insert(Visibility::Inherited);
            despawn(world, self.shown.replace(coming));
        }
        let origin = *world.resource::<RenderOrigin>();
        for models in [&self.shown, &self.coming].into_iter().flatten() {
            if !models.is(&keys) {
                continue;
            }
            for ((_, model), (_, place)) in models.models.iter().zip(&asked.0) {
                if let Some(mut stands) = world.get_mut::<Transform>(*model) {
                    stands.set_if_neq(place.transform(&origin));
                }
            }
        }
        self.shown.as_ref().is_some_and(|shown| shown.is(&keys))
    }

    pub fn clear(&mut self, world: &mut World) {
        despawn(world, self.shown.take());
        despawn(world, self.coming.take());
    }
}

impl HandModels {
    fn spawn(
        world: &mut World,
        asked: &AskedInHand,
        keys: &[HandKey],
        (parent, shows): (Entity, Opacity),
    ) -> HandModels {
        let root = world
            .spawn((
                Transform::default(),
                Visibility::Hidden,
                shows,
                ChildOf(parent),
            ))
            .id();
        let models = (asked.0.iter().zip(keys))
            .map(|((model, _), key)| {
                let stood = match model {
                    HandModel::Built(shape) => {
                        world.spawn((ShowsBuilt(shape.clone()), ChildOf(root)))
                    }
                    HandModel::Prop(prop) => world.spawn((ShowsProp(*prop), ChildOf(root))),
                };
                (*key, stood.id())
            })
            .collect();
        HandModels { root, models }
    }

    fn is(&self, keys: &[HandKey]) -> bool {
        self.models.iter().map(|(key, _)| key).eq(keys)
    }

    fn built(&self, world: &World) -> bool {
        self.models.iter().all(|(key, model)| match key {
            HandKey::Built(_) => world.get::<BuiltShown>(*model).is_some(),
            HandKey::Prop(_) => true,
        })
    }
}

fn despawn(world: &mut World, models: Option<HandModels>) {
    if let Some(models) = models {
        world.despawn(models.root);
    }
}
