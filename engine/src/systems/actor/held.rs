//! What a body shows: the item in each of its hands. Replicated with the actor, so the stance and the
//! props drawn derive from the same state on the server and on every client. A player's is mirrored
//! from its equipped hands; an npc's is written in its file and is looks alone.

use std::collections::BTreeMap;

use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::ActorModel;
use super::skeleton::{Hand, LocalOffset, LocalTurn};
use super::stance::{self, HandIndex, StanceId};
use crate::core::content::Content;
use crate::core::content::SchemaMark;
use crate::core::script::{
    Arrow, Compiler, EffectCall, EffectDef, EffectStep, Expr, FlowKey, Instances, NEXT, RunnerKind,
    ScriptFault,
};
use crate::core::units::{Hertz, Meters};
use crate::systems::aim;
use crate::systems::area::PropId;
use crate::systems::item::{Grip, ItemId, KeptOff, PropAxis, PropHold, Steady};
use crate::systems::npc::NPC_RUNNER;

/// The item each hand of a body shows; a two-hander sits under both hands it takes.
#[derive(Component, Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Held {
    pub hands: BTreeMap<HandIndex, ItemId>,
}

/// A prop a body holds in its first hand that is no item of its own, sitting there as its grip says.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct ToolInHand {
    /// The prop seen in the hand.
    pub prop: PropId,
    #[schemars(extend("default" = Grip::default()))]
    #[serde(default, skip_serializing_if = "Grip::is_identity")]
    pub grip: Grip,
}

/// Hands busy at work no item of theirs shows: for as long as it is on a body, its hands show the
/// tool alone, or nothing, and everything the body holds is put away.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(from = "HandsOnTheWire", into = "HandsOnTheWire")]
pub struct HandsAtWork {
    pub tool: Option<ToolInHand>,
}

/// A prop a script put in a body's first hand for as long as its run lasts: the hand shows it
/// alone, in place of what the body holds, and nothing of the body's own changes hands.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(from = "ToolOnTheWire", into = "ToolOnTheWire")]
pub struct Wielded {
    pub tool: ToolInHand,
}

/// The run of a script that put a prop in a body's hand, which the prop leaves with.
#[derive(Component)]
pub struct WieldedFor(FlowKey);

/// Shows a prop in the first hand of a body until the run of the script that asked ends: no item
/// of the body's own, and what it holds is put away for as long.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = SchemaMark::System.with("actor"))]
pub struct Wield {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    pub prop: PropId,
    #[schemars(extend("default" = Grip::default()))]
    #[serde(default, skip_serializing_if = "Grip::is_identity")]
    pub grip: Grip,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for Wield {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = aim::aim(cx, &self.who)?;
        let tool = ToolInHand {
            prop: self.prop,
            grip: self.grip,
        };
        Ok(Box::new(move |world, flow, cx| {
            if let Some(actor) = aim::aimed(world, cx, &who) {
                world
                    .entity_mut(actor)
                    .insert((Wielded { tool }, WieldedFor(flow)));
            }
            EffectStep::Done
        }))
    }
}

/// Takes the prop a script put in a hand out of it once the run that put it there has ended.
pub fn unwield(world: &mut World) {
    let over: Vec<Entity> = {
        let instances = world.resource::<Instances>();
        world
            .try_query::<(Entity, &WieldedFor)>()
            .map(|mut wielding| {
                wielding
                    .iter(world)
                    .filter(|(_, run)| !instances.runs(run.0))
                    .map(|(actor, _)| actor)
                    .collect()
            })
            .unwrap_or_default()
    };
    for actor in over {
        world.entity_mut(actor).remove::<(Wielded, WieldedFor)>();
    }
}

/// A stance a script put a body in with nothing in its hands: it holds until cleared, and gives way
/// to the stance of anything the body's hands show.
#[derive(Component, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct ScriptedStance(pub StanceId);

/// Fills the hands of the npc whose script this is with items to show, each placed in turn as
/// equipping places it; what that puts back is left out.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("npc body"))]
pub struct SetHeld {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<ItemId>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for SetHeld {
    fn owners(&self) -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }
    fn needs_subject(&self) -> bool {
        false
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, _cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let items = self.items.clone();
        Ok(Box::new(move |world, _, cx| {
            if let Some(npc) = cx.owner {
                let content = world.resource::<Content>().clone();
                let shown = Held {
                    hands: listed(&content, hands_of(world, npc).len(), &items).hands,
                };
                world.entity_mut(npc).insert(shown);
            }
            EffectStep::Done
        }))
    }
}

/// The stance the actor stands in: the one the items its hands show put it in, else the one a
/// script put it in.
pub fn stance_of(world: &World, actor: Entity) -> Option<StanceId> {
    let content = world.resource::<Content>();
    world
        .get::<Held>(actor)
        .filter(|_| world.get::<HandsAtWork>(actor).is_none())
        .and_then(|wearing| stance::of_hands(content, &wearing.hands))
        .or_else(|| {
            world
                .get::<ScriptedStance>(actor)
                .map(|scripted| scripted.0)
        })
}

/// The hands the actor's body has, in order.
pub fn hands_of(world: &World, actor: Entity) -> &[Hand] {
    super::appearance::model_of(world, actor).map_or(&[], ActorModel::hands)
}

/// Where an item lands among `slots` hands already showing `held`, and what it puts back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    pub hands: BTreeMap<HandIndex, ItemId>,
    /// What was there and did not slide to a free hand, once each, in hand order.
    pub returned: Vec<ItemId>,
}

/// Puts `item` among `slots` hands showing `held`, in `hand` when one is picked, any hand being
/// fine for any item, else where its stance's hand says: its main hand first, its off hand second,
/// the first free hand for either; it takes as many hands on from there as it needs, or the last
/// ones when too few are left. What was in those hands slides to the next free hand if its own
/// stance allows it there, else comes back.
pub fn place(
    content: &Content,
    slots: usize,
    held: &BTreeMap<HandIndex, ItemId>,
    item: ItemId,
    hand: Option<HandIndex>,
) -> Placement {
    let Some(stance) = stance::of_item(content, item).filter(|_| slots > 0) else {
        return Placement {
            hands: held.clone(),
            returned: Vec::new(),
        };
    };
    let held_in = stance.get(content).held_in;
    let takes = usize::from(held_in.hands()).clamp(1, slots);
    let free = |start: usize| (start..start + takes).all(|hand| !held.contains_key(&hand_at(hand)));
    let start = match hand.or(held_in.first()) {
        Some(hand) => hand.index().min(slots - takes),
        None => (0..=slots - takes).find(|&start| free(start)).unwrap_or(0),
    };
    let taken: Vec<HandIndex> = (start..start + takes).map(hand_at).collect();
    let mut displaced: Vec<ItemId> = Vec::new();
    for hand in &taken {
        if let Some(&there) = held.get(hand)
            && !displaced.contains(&there)
        {
            displaced.push(there);
        }
    }
    let mut hands: BTreeMap<HandIndex, ItemId> = held
        .iter()
        .filter(|(hand, there)| !taken.contains(hand) && !displaced.contains(there))
        .map(|(&hand, &there)| (hand, there))
        .collect();
    for hand in taken {
        hands.insert(hand, item);
    }
    let mut returned = Vec::new();
    for there in displaced {
        let next = (0..slots)
            .map(hand_at)
            .find(|hand| !hands.contains_key(hand));
        let slides = next
            .zip(stance::of_item(content, there))
            .filter(|(hand, stance)| {
                let held_in = stance.get(content).held_in;
                held_in.hands() == 1 && held_in.first().is_none_or(|first| *hand == first)
            });
        match slides {
            Some((hand, _)) => {
                hands.insert(hand, there);
            }
            None => returned.push(there),
        }
    }
    Placement { hands, returned }
}

/// The hands a wear list shows: each listed item placed in turn as equipping places it, so a list
/// shows what equipping its items in that order would, and what that puts back is left out.
pub fn listed(content: &Content, slots: usize, items: &[ItemId]) -> Placement {
    items.iter().fold(Placement::default(), |shown, &item| {
        let placed = place(content, slots, &shown.hands, item, None);
        Placement {
            hands: placed.hands,
            returned: [shown.returned, placed.returned].concat(),
        }
    })
}

fn hand_at(index: usize) -> HandIndex {
    HandIndex(index as u8)
}

// A file leaves out the parts of a grip that are none, which a binary format cannot tell from
// missing ones, so the wire carries every part.
#[derive(Serialize, Deserialize)]
struct ToolOnTheWire(
    PropId,
    LocalOffset,
    LocalTurn,
    PropAxis,
    Option<HoldOnTheWire>,
);

#[derive(Serialize, Deserialize)]
enum HoldOnTheWire {
    Strapped(Option<[Meters; 3]>, Option<Hertz>, Option<f32>),
    Hangs(Option<[Meters; 3]>, Option<Hertz>, Option<f32>),
    Steady([Meters; 3], Hertz, f32),
}

impl From<PropHold> for HoldOnTheWire {
    fn from(hold: PropHold) -> HoldOnTheWire {
        match hold {
            PropHold::Strapped(KeptOff { at, hz, damping }) => {
                HoldOnTheWire::Strapped(at, hz, damping)
            }
            PropHold::Hangs(KeptOff { at, hz, damping }) => HoldOnTheWire::Hangs(at, hz, damping),
            PropHold::Steady(Steady { at, hz, damping }) => HoldOnTheWire::Steady(at, hz, damping),
        }
    }
}

impl From<HoldOnTheWire> for PropHold {
    fn from(hold: HoldOnTheWire) -> PropHold {
        match hold {
            HoldOnTheWire::Strapped(at, hz, damping) => {
                PropHold::Strapped(KeptOff { at, hz, damping })
            }
            HoldOnTheWire::Hangs(at, hz, damping) => PropHold::Hangs(KeptOff { at, hz, damping }),
            HoldOnTheWire::Steady(at, hz, damping) => PropHold::Steady(Steady { at, hz, damping }),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct HandsOnTheWire(Option<ToolOnTheWire>);

impl From<ToolInHand> for ToolOnTheWire {
    fn from(ToolInHand { prop, grip }: ToolInHand) -> ToolOnTheWire {
        ToolOnTheWire(
            prop,
            grip.offset,
            grip.turn,
            grip.symmetry,
            grip.hold.map(HoldOnTheWire::from),
        )
    }
}

impl From<ToolOnTheWire> for ToolInHand {
    fn from(ToolOnTheWire(prop, offset, turn, symmetry, hold): ToolOnTheWire) -> ToolInHand {
        ToolInHand {
            prop,
            grip: Grip {
                offset,
                turn,
                symmetry,
                hold: hold.map(PropHold::from),
            },
        }
    }
}

impl From<Wielded> for ToolOnTheWire {
    fn from(wielded: Wielded) -> ToolOnTheWire {
        wielded.tool.into()
    }
}

impl From<ToolOnTheWire> for Wielded {
    fn from(tool: ToolOnTheWire) -> Wielded {
        Wielded { tool: tool.into() }
    }
}

impl From<HandsAtWork> for HandsOnTheWire {
    fn from(hands: HandsAtWork) -> HandsOnTheWire {
        HandsOnTheWire(hands.tool.map(ToolOnTheWire::from))
    }
}

impl From<HandsOnTheWire> for HandsAtWork {
    fn from(HandsOnTheWire(tool): HandsOnTheWire) -> HandsAtWork {
        HandsAtWork {
            tool: tool.map(ToolInHand::from),
        }
    }
}
