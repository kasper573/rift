//! What a thing does to move bodies, and what it asks of where they are.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::displace::{BLOCKED, Displace, DisplaceTravel, DisplaceWay, Trail};
use super::query::{ClearLine, OffsetPoint, PointAhead, PositionOf};
use crate::core::content::{SchemaMark, serial};
use crate::core::script::formula::plain_words;
use crate::core::script::steps::failing_steps;
use crate::core::script::{
    Arrow, Expr, Formula, GroundFormula, Lowering, MovedFacingFormula, MovedToFormula,
    NumberFormula, Says, StepGroup, UnableReason, ValueType, Vocabulary, WhoAll, WordForm,
    WordSays,
};
use crate::core::units::{Degrees, Meters, MetersPerSec, Seconds};
use crate::core::vfx::VfxId;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<MoveStep>(
            "move",
            StepGroup::Body,
            Says::new(
                "Move",
                "Carries someone to a spot: on the ground, vanishing or through the air.",
                "*move {who|@}* to {to}, {by}<, facing {face}>",
            )
            .parts(&[
                ("ground", "walking at {speed} m a second"),
                ("vanish", "vanishing for {seconds:s}"),
                ("air", "through the air for {seconds:s}"),
            ]),
        )
        .word::<SpotWord>(
            "spot",
            WordSays::new(WordForm::call(&["of"]), "Where someone stands"),
        )
        .word::<OffsetWord>(
            "offset",
            WordSays::new(
                WordForm::keyed(&["from", "toward", "by"], &["turned"]),
                "A spot so far from another",
            ),
        )
        .word::<ClearLineWord>(
            "clear_line",
            WordSays::new(
                WordForm::call(&["from", "to"]),
                "Whether nothing stands between the two",
            ),
        );
}

/// How a step moves someone.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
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
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveTrail {
    pub effect: VfxId,
    pub width: Meters,
}

failing_steps! {
    MoveStep {
        #[schemars(transform = SchemaMark::Lacked.with("a place"))]
        to: MovedToFormula,
        #[schemars(transform = SchemaMark::Lacked.with("a way to move"))]
        by: MoveWay,
        #[schemars(extend("default" = 0.0))]
        up: Option<Meters>,
        #[schemars(transform = SchemaMark::Blank.with("any depth"))]
        down: Option<Meters>,
        face: Option<MovedFacingFormula>,
        trail: Option<MoveTrail>,
        #[schemars(extend("default" = true))]
        wait: Option<bool>,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        who: Option<WhoAll>,
    } fails [(BLOCKED, UnableReason::BlockedWay)] => |step, cx| {
        let who = cx.whom_or_itself(&step.who);
        let (to, face) = cx.moving(|cx| (spot(cx, &step.to), cx.formula_if(&step.face)));
        Displace {
            who,
            to,
            by: DisplaceWay {
                travel: match step.by {
                    MoveWay::Ground { speed } => DisplaceTravel::Ground { speed },
                    MoveWay::Vanish { seconds, clear } => DisplaceTravel::Vanish { seconds, clear },
                    MoveWay::Air { seconds, arc } => DisplaceTravel::Air { seconds, arc },
                },
                up: step.up.unwrap_or_default(),
                down: step.down,
            },
            face,
            trail: step.trail.map(|trail| Trail {
                vfx: trail.effect,
                width: trail.width,
            }),
            wait: step.wait.unwrap_or(true),
            next: Arrow::default(),
            blocked: Arrow::default(),
        }
    };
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
