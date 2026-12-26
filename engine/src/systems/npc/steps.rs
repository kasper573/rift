//! What creatures do, how they come and go, and the headings about them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::body::{Attack, FaceTarget, FaceToward, Outcome, WalkTarget, WalkTo, Wander};
use super::summon::{Despawn, SetAttitude, ShownFor, SpawnNear, SpawnNpcs};
use super::{Attacked, CameNear, Defeated, DiedHere, NPC_RUNNER, NpcDef, NpcId};
use crate::core::content::SchemaMark;
use crate::core::script::steps::{failing_steps, headings, plain_steps};
use crate::core::script::{
    After, Arrow, Expr, Fill, Lowering, Named, NumberFormula, REFUSED, RunnerKind, StepDef, Steps,
    Them, VariableType, Vocabulary, Who, WhoOrPlaceInput, WhoOrSpot, WholeFormula, Why,
};
use crate::core::units::Meters;
use crate::systems::area::object::Who as Among;
use crate::systems::area::script::AREA_RUNNER;
use crate::systems::area::steps::{Where, only};
use crate::systems::combat::Attitude;
use crate::systems::item::steps::SeenBy;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<FaceStep>("face")
        .step::<AttackStep>("attack")
        .step::<WalkToStep>("walk_to")
        .step::<WanderStep>("wander")
        .step::<SetAttitudeStep>("set_attitude")
        .step::<SpawnStep>("spawn")
        .step::<DespawnStep>("despawn")
        .trigger::<WhenNear>("when_near")
        .trigger::<WhenAttacked>("when_attacked")
        .trigger::<WhenDefeated>("when_defeated")
        .trigger::<WhenDied>("when_died")
        .takes::<NpcDef>("npc");
}

plain_steps! {
    FaceStep {
        #[schemars(transform = SchemaMark::Lacked.with("someone or a place to face"))]
        toward: Where<WhoOrSpot>,
        who: Option<Who>,
    } falls on Me => |step, cx| FaceToward {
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
    WanderStep { within: Option<NumberFormula>, priority: u8 } only for [NPC_RUNNER] => |step, cx| Wander {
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
        count: Option<WholeFormula>,
        spread: Meters,
        at: Option<Where<WhoOrPlaceInput>>,
        seen_by: Option<SeenBy>,
    } => |step, cx| SpawnNpcs {
        npc: step.npc.lower(cx),
        count: cx.how_many(&step.count),
        spread: step.spread,
        near: near(cx, &step.at),
        shown: match step.seen_by.unwrap_or(SeenBy::Everyone) {
            SeenBy::Everyone => ShownFor::Everyone,
            SeenBy::Them => ShownFor::Subject,
        },
        next: Arrow::default(),
    };
}

/// Who turns. The effect turns a creature that names nobody, and elsewhere whoever the flow is
/// about.
fn face_who(cx: &mut Lowering, who: &Option<Who>) -> Option<Expr> {
    if who.is_none() && cx.owner().kind == NPC_RUNNER {
        return None;
    }
    let turning = cx.someone(who);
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
        None => cx.me_or("a spot"),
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
    DespawnStep { who: Option<Who> } falls on Them fails [(REFUSED, Why::Refused)] => |step, cx| Despawn {
        who: cx.who(&step.who),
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
            (Outcome::Blocked.name(), Why::Blocked),
            (Outcome::Interrupted.name(), Why::CalledAway)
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
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttackStep {
    pub target: Who,
    #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
    pub within: NumberFormula,
    pub priority: u8,
    pub then: Option<Steps>,
    pub r#else: Option<Steps>,
}

impl StepDef for AttackStep {
    fn owners() -> &'static [RunnerKind] {
        &[NPC_RUNNER]
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let effect = Attack {
            target: cx.formula(&self.target),
            within: cx.formula(&self.within),
            priority: self.priority,
            defeated: Arrow::default(),
            lost: Arrow::default(),
            interrupted: Arrow::default(),
        };
        let fell = match &self.then {
            Some(steps) => cx.list("then", 0, steps, after.clone()),
            None => after.clone(),
        };
        let outcomes = [
            (Outcome::Lost.name(), Why::Lost),
            (Outcome::Interrupted.name(), Why::CalledAway),
        ];
        let got_away = match &self.r#else {
            Some(steps) => cx.answer_each(steps, &outcomes, &after),
            None => outcomes.map(|(output, _)| (output, after.clone())).to_vec(),
        };
        let answers = got_away
            .into_iter()
            .map(|(output, entry)| (output, cx.arrow(&entry)))
            .collect();
        cx.answering(effect, &fell, answers)
    }

    fn lists(&self) -> Vec<&Steps> {
        self.then.iter().chain(&self.r#else).collect()
    }
}

headings! {
    WhenNear {
        #[schemars(transform = SchemaMark::Lacked.with("a distance"))]
        within: Meters,
        who: Option<Among>,
        npc: Option<NpcId>,
        fliers: Option<bool>,
    }
        them |_owner| Them::Subject;
        answers |held, at| only(at.owner, &[NPC_RUNNER], CameNear {
            within: held.within,
            by: held.who.unwrap_or(Among::Characters),
            fliers: held.fliers.unwrap_or(true),
            npc: held.npc,
        });
    WhenAttacked {}
        them |_owner| Them::Subject;
        answers |_held, at| only(at.owner, &[NPC_RUNNER], Attacked {});
    WhenDefeated {}
        them |_owner| Them::Subject;
        answers |_held, at| only(at.owner, &[NPC_RUNNER], Defeated {});
    WhenDied { who: Option<Among> }
        them |_owner| Them::Subject;
        answers |held, at| only(at.owner, &[AREA_RUNNER], DiedHere {
            by: held.who.unwrap_or(Among::Characters),
        });
}
