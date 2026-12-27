//! What creatures do, how they come and go, and the triggers about them.

use super::body::{Attack, FaceTarget, FaceToward, Outcome, WalkTarget, WalkTo, Wander};
use super::summon::{Despawn, SetAttitude, SpawnNear, SpawnNpcs};
use super::{Attacked, CameNear, Defeated, DiedHere, NPC_RUNNER, NpcDef, NpcId};
use crate::core::content::SchemaMark;
use crate::core::script::formula::owner_words;
use crate::core::script::steps::{failing_steps, plain_steps, triggers};
use crate::core::script::{
    Arrow, Expr, Fill, HandedOn, Lowering, Named, NumberFormula, REFUSED, Says, ScriptEvent,
    StepGroup, UnableReason, VariableType, Vocabulary, Who, WhoOrPlaceInput, WhoOrSpot,
    WholeFormula, WordForm, WordSays,
};
use crate::core::units::Meters;
use crate::systems::area::object::Who as Among;
use crate::systems::area::script::AREA_RUNNER;
use crate::systems::area::steps::Where;
use crate::systems::combat::Attitude;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<FaceStep>(
            "face",
            StepGroup::Body,
            Says::new(
                "Face",
                "Turns someone toward a spot or someone.",
                "*face {who|@}* toward {toward}",
            ),
        )
        .step::<AttackStep>(
            "attack",
            StepGroup::Fight,
            Says::new(
                "Attack",
                "Goes after someone until they fall or get away.",
                "*attack* {target} within {within:m}, priority {priority}",
            ),
        )
        .step::<WalkToStep>(
            "walk_to",
            StepGroup::World,
            Says::new(
                "Walk to",
                "Walks to a spot or someone.",
                "*walk to* {to} within {within:m}, priority {priority}",
            ),
        )
        .step::<WanderStep>(
            "wander",
            StepGroup::World,
            Says::new(
                "Wander",
                "Strolls about where it lives.",
                "*wander*< within {within:m}>, priority {priority}",
            ),
        )
        .step::<SetAttitudeStep>(
            "set_attitude",
            StepGroup::Fight,
            Says::new(
                "Become friendly or hostile",
                "Changes how the creature stands to players.",
                "*become* {attitude}",
            ),
        )
        .step::<SpawnStep>(
            "spawn",
            StepGroup::World,
            Says::new(
                "Spawn",
                "Brings creatures into the world.",
                "*spawn* <{count} >{npc} at {at|@}, spread over {spread:m}<, seen by {seen_by} alone>",
            ),
        )
        .step::<DespawnStep>(
            "despawn",
            StepGroup::World,
            Says::new(
                "Despawn",
                "Takes someone out of the world.",
                "*despawn {who}*",
            ),
        )
        .trigger::<WhenNear>(
            "when_near",
            Says::new(
                "When someone comes near",
                "Someone comes within a distance.",
                "When someone comes near · within {within:m}< · {who}>< · {npc}>",
            ),
        )
        .trigger::<WhenAttacked>(
            "when_attacked",
            Says::new(
                "When attacked",
                "Someone attacks the creature.",
                "When attacked",
            ),
        )
        .trigger::<WhenDefeated>(
            "when_defeated",
            Says::new("When defeated", "The creature falls.", "When defeated"),
        )
        .trigger::<WhenDied>(
            "when_died",
            Says::new(
                "When someone falls",
                "Someone falls in the area.",
                "When someone falls< · {who}>",
            ),
        )
        .word::<CreatureWord>("creature", WordSays::new(WordForm::Bare, "The creature itself"))
        .takes::<NpcDef>("npc");
}

plain_steps! {
    FaceStep {
        #[schemars(transform = SchemaMark::Lacked.with("someone or a place to face"))]
        toward: Where<WhoOrSpot>,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        who: Option<Who>,
    } => |step, cx| FaceToward {
        who: face_who(cx, &step.who),
        toward: match &step.toward {
            Where::Spot(place) => FaceTarget::Place(*place),
            Where::Formula(formula) => FaceTarget::Actor(cx.formula(formula)),
            Where::Named(named) => {
                let refused = format!("a spot of an area or a formula, not {:?}", named.place);
                FaceTarget::Actor(cx.wrong("wrong type", refused))
            }
        },
        next: Arrow::default(),
    };
    WanderStep {
        #[schemars(transform = SchemaMark::Blank.with("the creature's leash"))]
        within: Option<NumberFormula>,
        priority: u8,
    } only for [NPC_RUNNER] => |step, cx| Wander {
        leash: cx.formula_if(&step.within),
        priority: step.priority,
        next: Arrow::default(),
    };
    SetAttitudeStep { attitude: Attitude } only for [NPC_RUNNER] => |step, _cx| SetAttitude {
        attitude: step.attitude,
        next: Arrow::default(),
    };
    SpawnStep {
        npc: Named<NpcDef>,
        #[schemars(extend("default" = 1))]
        count: Option<WholeFormula>,
        spread: Meters,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        at: Option<Where<WhoOrPlaceInput>>,
        #[schemars(transform = SchemaMark::Blank.with("everyone"))]
        seen_by: Option<Who>,
    } => |step, cx| SpawnNpcs {
        npc: step.npc.lower(cx),
        count: cx.how_many(&step.count),
        spread: step.spread,
        near: near(cx, &step.at),
        seen_by: cx.formula_if(&step.seen_by),
        next: Arrow::default(),
    };
}

/// Who turns. The effect turns a creature that names nobody, and elsewhere whoever the flow is
/// about.
fn face_who(cx: &mut Lowering, who: &Option<Who>) -> Option<Expr> {
    if who.is_none() && cx.owner().kind == NPC_RUNNER {
        return None;
    }
    let turning = cx.someone_or_itself(who);
    (cx.owner_has_body() || !cx.is_subject(&turning)).then_some(turning)
}

fn near(cx: &mut Lowering, at: &Option<Where<WhoOrPlaceInput>>) -> SpawnNear {
    let who = match at {
        Some(Where::Spot(place)) => return SpawnNear::Place(Fill::Const(*place)),
        Some(Where::Formula(formula)) if cx.input_type(formula) == Some(VariableType::Place) => {
            let var = cx.input_named_by(formula, "a spot of an area");
            return SpawnNear::Place(Fill::Var { var });
        }
        Some(Where::Named(named)) => return SpawnNear::Named(named.place.clone()),
        Some(Where::Formula(formula)) => cx.formula(formula),
        None => cx.itself_or("a spot"),
    };
    if cx.is_subject(&who) {
        SpawnNear::Subject
    } else if cx.is_owner(&who) {
        SpawnNear::Owner
    } else {
        SpawnNear::Actor(who)
    }
}

failing_steps! {
    DespawnStep {
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: Who,
    } fails [(REFUSED, UnableReason::NothingSpawned)] => |step, cx| Despawn {
        who: cx.whom(&step.who),
        done: Arrow::default(),
        refused: Arrow::default(),
    };
    WalkToStep {
        #[schemars(transform = SchemaMark::Lacked.with("a place"))]
        to: Where<Who>,
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: NumberFormula,
        priority: u8,
    }
        only for [NPC_RUNNER]
        fails [
            (Outcome::Blocked.name(), UnableReason::BlockedWay),
            (Outcome::Interrupted.name(), UnableReason::Interruption)
        ]
        => |step, cx| WalkTo {
            to: match &step.to {
                Where::Spot(place) => WalkTarget::Place(*place),
                Where::Named(named) => WalkTarget::Object(named.place.clone()),
                Where::Formula(formula) => WalkTarget::Actor(cx.formula(formula)),
            },
            within: cx.formula(&step.within),
            priority: step.priority,
            arrived: Arrow::default(),
            blocked: Arrow::default(),
            interrupted: Arrow::default(),
        };
    AttackStep {
        target: Who,
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: NumberFormula,
        priority: u8,
    }
        only for [NPC_RUNNER]
        fails [
            (Outcome::Lost.name(), UnableReason::LostTarget),
            (Outcome::Interrupted.name(), UnableReason::Interruption)
        ]
        => |step, cx| Attack {
            target: cx.formula(&step.target),
            within: cx.formula(&step.within),
            priority: step.priority,
            defeated: Arrow::default(),
            lost: Arrow::default(),
            interrupted: Arrow::default(),
        };
}

triggers! {
    WhenNear {
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: Meters,
        #[schemars(extend("default" = Among::Characters))]
        who: Option<Among>,
        #[schemars(transform = SchemaMark::Blank.with("any"))]
        npc: Option<NpcId>,
        #[schemars(extend("default" = true))]
        fliers: Option<bool>,
    }
        of &[NPC_RUNNER],
        answers |held, _owner| Ok(ScriptEvent::new(CameNear {
            within: held.within,
            by: held.who.unwrap_or(Among::Characters),
            fliers: held.fliers.unwrap_or(true),
            npc: held.npc,
        })),
        hands on |_owner| vec![HandedOn::subject("approacher").always()];
    WhenAttacked {}
        of &[NPC_RUNNER],
        answers |_held, _owner| Ok(ScriptEvent::new(Attacked {})),
        hands on |_owner| vec![HandedOn::subject("attacker").always()];
    WhenDefeated {}
        of &[NPC_RUNNER],
        answers |_held, _owner| Ok(ScriptEvent::new(Defeated {})),
        hands on |_owner| vec![HandedOn::subject("victor").always()];
    WhenDied {
        #[schemars(extend("default" = Among::Characters))]
        who: Option<Among>,
    }
        of &[AREA_RUNNER],
        answers |held, _owner| Ok(ScriptEvent::new(DiedHere {
            by: held.who.unwrap_or(Among::Characters),
        })),
        hands on |_owner| vec![HandedOn::subject("fallen").always()];
}

owner_words! {
    CreatureWord for [NPC_RUNNER];
}
