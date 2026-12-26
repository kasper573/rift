//! What a thing does to move bodies, and what it asks of where they are.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::displace::{BLOCKED, Displace, DisplaceTravel, DisplaceWay, Trail};
use super::query::{ClearLine, OffsetPoint, PointAhead, PositionOf};
use crate::core::content::{SchemaMark, serial};
use crate::core::script::formula::plain_words;
use crate::core::script::{
    After, Arrow, Else, Expr, FallsOn, Formula, GroundFormula, Lowering, MovedFacingFormula,
    MovedToFormula, NumberFormula, StepDef, Steps, ValueType, Vocabulary, WhoAll, Why,
};
use crate::core::units::{Degrees, Meters, MetersPerSec, Seconds};
use crate::core::vfx::VfxId;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<MoveStep>("move")
        .word::<SpotWord>("spot")
        .word::<OffsetWord>("offset")
        .word::<ClearLineWord>("clear_line");
}

/// How a step moves someone.
#[derive(JsonSchema, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum MoveWay {
    Ground {
        speed: MetersPerSec,
    },
    Vanish {
        seconds: Seconds,
        #[schemars(extend("default" = true))]
        #[serde(default = "serial::yes", skip_serializing_if = "serial::is_true")]
        clear: bool,
    },
    Air {
        seconds: Seconds,
        #[schemars(extend("default" = 0.0))]
        #[serde(default, skip_serializing_if = "Meters::is_zero")]
        arc: Meters,
    },
}

/// The effect drawn along the way someone is moved, and how wide.
#[derive(JsonSchema, Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveTrail {
    pub effect: VfxId,
    pub width: Meters,
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveStep {
    #[schemars(transform = SchemaMark::Lacked.with("a place"))]
    pub to: MovedToFormula,
    #[schemars(transform = SchemaMark::Lacked.with("a way to move"))]
    pub by: MoveWay,
    pub up: Option<Meters>,
    pub down: Option<Meters>,
    pub face: Option<MovedFacingFormula>,
    pub trail: Option<MoveTrail>,
    pub wait: Option<bool>,
    pub then: Option<Steps>,
    pub who: Option<WhoAll>,
    pub r#else: Option<Else>,
}

impl StepDef for MoveStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Me)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let who = cx.who(&self.who);
        let (to, face) = cx.moving(|cx| (spot(cx, &self.to), cx.formula_if(&self.face)));
        let effect = Displace {
            who,
            to,
            by: DisplaceWay {
                travel: match self.by {
                    MoveWay::Ground { speed } => DisplaceTravel::Ground { speed },
                    MoveWay::Vanish { seconds, clear } => DisplaceTravel::Vanish { seconds, clear },
                    MoveWay::Air { seconds, arc } => DisplaceTravel::Air { seconds, arc },
                },
                up: self.up.unwrap_or_default(),
                down: self.down,
            },
            face,
            trail: self.trail.map(|trail| Trail {
                vfx: trail.effect,
                width: trail.width,
            }),
            wait: self.wait.unwrap_or(true),
            next: Arrow::default(),
            blocked: Arrow::default(),
        };
        let came_off = match &self.then {
            Some(steps) => cx.list("then", 0, steps, after.clone()),
            None => after.clone(),
        };
        cx.failing_apart(
            effect,
            &came_off,
            &after,
            &self.r#else,
            &[(BLOCKED, Why::Blocked)],
        )
    }

    fn lists(&self) -> Vec<&Steps> {
        let mut lists: Vec<&Steps> = self.then.iter().collect();
        lists.extend(Else::lists(&self.r#else));
        lists
    }
}

/// The spot `said` gives, which may name someone who stands there, or whoever a skill is aimed at.
pub fn spot(cx: &mut Lowering, said: &Formula) -> Expr {
    let said = cx.formula(said);
    match cx.type_known(&said) {
        Some(ValueType::Actor | ValueType::Actors) => where_is(cx, said),
        _ => said,
    }
}

fn where_is(cx: &Lowering, who: Expr) -> Expr {
    Expr::query(PositionOf {
        of: (!cx.is_subject(&who)).then(|| Box::new(who)),
    })
}

plain_words! {
    SpotWord { of: Box<GroundFormula> } gives Point => |word, cx| {
        let of = cx.formula(&word.of);
        where_is(cx, of)
    };
    OffsetWord {
        from: Box<GroundFormula>,
        toward: Option<Box<GroundFormula>>,
        by: Box<NumberFormula>,
        turned: Option<Degrees>,
    } gives Point => |word, cx| {
        let from = cx.formula(&word.from);
        let by = Box::new(cx.formula(&word.by));
        match &word.toward {
            Some(toward) => {
                if word.turned.is_some() {
                    cx.fault("one of two", "`toward` or `turned`");
                }
                let toward = Box::new(cx.formula(toward));
                Expr::query(OffsetPoint { from: Box::new(from), toward, by })
            }
            None => Expr::query(PointAhead {
                of: (!cx.is_subject(&from)).then(|| Box::new(from)),
                by,
                turned: word.turned.unwrap_or_default(),
            }),
        }
    };
    ClearLineWord { from: Box<GroundFormula>, to: Box<GroundFormula> } gives Boolean => |word, cx| Expr::query(ClearLine {
        from: Box::new(cx.formula(&word.from)),
        to: Box::new(cx.formula(&word.to)),
    });
}
