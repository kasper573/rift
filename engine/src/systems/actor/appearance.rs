//! What an actor looks like: its own appearance, a body and the pieces it wears besides, with what
//! it has on laid over it.

use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Hitbox;
use super::body::{BodyDef, BodyId};
use super::held::{self, Held};
use super::look_def::{LaidLook, LookDef};
use super::model::{ActorModel, WornPiece};
use super::pieces::{PieceId, Pieces};
use super::rigging;
use super::skeleton::{Colours, EquipmentSlot, PieceKey};
use crate::core::content::{Content, ContentProblem, RowCheck, SchemaMark};
use crate::core::geometry::Capsule;
use crate::core::script::{Arrow, Compiler, EffectDef, EffectStep, NEXT, ScriptFault};
use crate::core::script::{EffectCall, RunnerKind};
use crate::core::units::Meters;
use crate::systems::item::{ItemId, Wear};
use crate::systems::npc::{NPC_RUNNER, Npc};

/// An actor's own look without its gear: a body, pieces of its wardrobe laid over those it has on of
/// itself, colours painted over the body's, and how many times the body's own size it stands.
#[derive(Component, JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Appearance {
    pub body: BodyId,
    pub pieces: Vec<PieceId>,
    pub colours: Colours,
    pub size: BodySize,
}

impl Appearance {
    pub fn of(body: BodyId) -> Appearance {
        Appearance {
            body,
            pieces: Vec::new(),
            colours: Colours::default(),
            size: BodySize::OWN,
        }
    }

    /// The capsule the body is hit in, grown with it.
    pub fn hitbox(&self, content: &Content) -> Hitbox {
        let body = ActorModel::get(content, self.body).hitbox();
        Hitbox(Capsule {
            radius: Meters(body.radius.0 * f64::from(self.size.0)),
            height: Meters(body.height.0 * f64::from(self.size.0)),
        })
    }
}

/// How many times its own size a body stands, its hitbox grown with it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(transparent)]
pub struct BodySize(pub f32);

impl BodySize {
    /// The size a body is made at.
    pub const OWN: BodySize = BodySize(1.0);

    pub fn is_own(&self) -> bool {
        *self == BodySize::OWN
    }
}

impl Default for BodySize {
    fn default() -> BodySize {
        BodySize::OWN
    }
}

/// The pieces a body draws, in the order they were laid.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyLook {
    pub pieces: Vec<LaidPiece>,
}

/// A piece a body draws, and the colours it is painted in over the body's.
#[derive(Clone, Debug, PartialEq)]
pub struct LaidPiece {
    pub piece: PieceId,
    pub colours: Colours,
}

/// What a body looks like wearing `worn`: laid in order, what it has on of itself, then what its
/// appearance adds, then the pieces of each worn item that has a look for the body, in the order the
/// body lists its slots. Every piece is painted in the appearance's colours over the body's, and a
/// worn item's pieces in the item's colours over those.
pub fn look(
    content: &Content,
    appearance: &Appearance,
    worn: &BTreeMap<EquipmentSlot, ItemId>,
) -> BodyLook {
    let model = ActorModel::get(content, appearance.body);
    let colours = &appearance.colours;
    let own = model.wears().iter().chain(&appearance.pieces);
    let own = own.map(|&piece| LaidPiece {
        piece,
        colours: colours.clone(),
    });
    let slots = &appearance.body.get(content).slots;
    let worn_pieces = slots
        .iter()
        .filter_map(|slot| worn.get(slot))
        .filter_map(|item| worn_look(content, *item, appearance.body))
        .flat_map(|look| {
            let colours = look.colours.over(colours);
            let pieces = pieces_in(content, &look, appearance.body);
            pieces.into_iter().map(move |piece| LaidPiece {
                piece,
                colours: colours.clone(),
            })
        });
    laid(model, own.chain(worn_pieces))
}

/// The pieces left showing once `layers` are laid in order on `model`: each piece replaces the
/// pieces before it that cover any region it covers, and once all are laid, every piece covering a
/// region one of them hides is taken off. One the body can't wear is not laid.
pub fn laid(model: &ActorModel, layers: impl IntoIterator<Item = LaidPiece>) -> BodyLook {
    let of = |laid: &LaidPiece| model.piece(laid.piece);
    let mut pieces: Vec<LaidPiece> = Vec::new();
    for layer in layers {
        let Some(WornPiece { covers, .. }) = of(&layer) else {
            continue;
        };
        pieces.retain(|laid| {
            laid.piece != layer.piece && !of(laid).is_some_and(|worn| worn.covers_any(covers))
        });
        pieces.push(layer);
    }
    let hidden: Vec<_> = pieces
        .iter()
        .filter_map(of)
        .flat_map(|worn| worn.hides.iter().cloned())
        .collect();
    pieces.retain(|laid| !of(laid).is_some_and(|worn| worn.covers_any(&hidden)));
    BodyLook { pieces }
}

/// The pieces `item` lays over `body`: those of its look for it, none when it has no look for it or
/// is not worn on the body.
pub fn worn_pieces(content: &Content, item: ItemId, body: BodyId) -> Vec<PieceId> {
    worn_look(content, item, body).map_or_else(Vec::new, |look| pieces_in(content, &look, body))
}

fn pieces_in(content: &Content, look: &LaidLook, body: BodyId) -> Vec<PieceId> {
    let pieces = content.built::<Pieces>();
    look.wears
        .iter()
        .filter_map(|key| pieces.of(content, body, key))
        .collect()
}

/// The look `item` has for `body`: the one for the body itself, else the one for what it is based
/// on.
fn worn_look(content: &Content, item: ItemId, body: BodyId) -> Option<LaidLook> {
    let Some(Wear::Worn { looks, .. }) = item.get(content).wear(content) else {
        return None;
    };
    let for_body = |body: BodyId| {
        let mut looks = looks.iter().filter_map(|look| look.laid(content));
        looks.find(|look| look.body == body)
    };
    for_body(body).or_else(|| for_body(content.table::<BodyDef>().based_on(body)?))
}

/// Every piece of `wears`, listed at `at`, is one `body` can wear.
pub fn check_wears(
    content: &Content,
    body: BodyId,
    wears: &[PieceKey],
    at: &str,
    cx: &mut RowCheck,
) {
    let def = body.get(content);
    cx.count(at, wears.len(), 0, super::body::MAX_PIECES, "pieces");
    for (index, key) in wears.iter().enumerate() {
        if def.pieces().any(|(_, known, _)| known == key) {
            continue;
        }
        let base = content.table::<BodyDef>().based_on(body);
        let left_behind = base.filter(|base| {
            let mut pieces = base.get(content).pieces();
            pieces.any(|(_, known, piece)| known == key && piece.only_here)
        });
        let problem = match left_behind {
            Some(base) => ContentProblem::new(
                "piece of another body",
                format!(
                    "{} can't wear {key}: it is only for {}",
                    body.name(content),
                    base.name(content)
                ),
                format!("a piece {} has", body.name(content)),
            ),
            None => rigging::unknown("piece", key.as_str(), def.pieces().map(|(_, key, _)| key)),
        };
        cx.problem(format!("{at}/{index}"), problem);
    }
}

/// Every colour `colours` names, stated at `at`, is for a paint `body` has.
pub fn check_colours(
    content: &Content,
    body: BodyId,
    colours: &Colours,
    at: &str,
    cx: &mut RowCheck,
) {
    let def = body.get(content);
    for paint in colours
        .0
        .keys()
        .filter(|paint| !def.paints.contains_key(*paint))
    {
        let mut problem = rigging::unknown("paint", paint.as_str(), def.paints.keys());
        problem.found = format!("{} has no paint {paint}", body.name(content));
        cx.problem(format!("{at}/{paint}"), problem);
    }
}

/// Dresses the npc whose script this is in another look, in which it stands at its own size where the
/// look says none.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc body"))]
pub struct SetAppearance {
    /// The look it takes.
    pub look: LookDef,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for SetAppearance {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let mut fits = RowCheck::default();
        self.look.check(cx.content, "/look", &mut fits);
        if let Some(error) = fits.into_errors().into_iter().next() {
            return Err(ScriptFault::new(error.problem.rule, error.problem.expected));
        }
        let taken = self.look.resolve(cx.content);
        let sized = self
            .look
            .laid(cx.content)
            .is_some_and(|look| look.size.is_some());
        Ok(Box::new(move |world, _, cx| {
            if let Some(npc) = cx.owner {
                let own = world
                    .get::<Npc>(npc)
                    .and_then(|npc| npc.def.get(world.resource::<Content>()).size);
                let size = own.filter(|_| !sized).unwrap_or(taken.size);
                change(
                    world,
                    npc,
                    Appearance {
                        size,
                        ..taken.clone()
                    },
                );
            }
            EffectStep::Done
        }))
    }
}

/// Gives `actor` a new appearance: it is hit as the new body is, and its hands show what they held
/// as far as the new body has hands.
pub fn change(world: &mut World, actor: Entity, appearance: Appearance) {
    let content = world.resource::<Content>().clone();
    let model = ActorModel::get(&content, appearance.body);
    if let Some(shown) = world.get::<Held>(actor) {
        let mut items: Vec<ItemId> = Vec::new();
        for &item in shown.hands.values() {
            if !items.contains(&item) {
                items.push(item);
            }
        }
        let shown = Held {
            hands: held::listed(&content, model.hands().len(), &items).hands,
        };
        world.entity_mut(actor).insert(shown);
    }
    let hitbox = appearance.hitbox(&content);
    world.entity_mut(actor).insert((hitbox, appearance));
}

/// The body an actor has, when it has an appearance.
pub fn model_of(world: &World, actor: Entity) -> Option<&ActorModel> {
    let appearance = world.get::<Appearance>(actor)?;
    Some(ActorModel::get(
        world.resource::<Content>(),
        appearance.body,
    ))
}
