//! What a thing does with mounts, and what it asks of them.

use super::MOUNT_RUNNER;
use super::effect::{Dismount, Mount};
use super::query::Riding;
use crate::core::content::SchemaMark;
use crate::core::script::formula::{asking_words, owner_words};
use crate::core::script::steps::failing_steps;
use crate::core::script::{
    Arrow, Expr, REFUSED, Says, StepGroup, UnableReason, Vocabulary, Who, WhoAnywhere, WordForm,
    WordSays,
};
use crate::systems::actor::{BodyDef, BodyId};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<MountStep>(
            "mount",
            StepGroup::Body,
            Says::new(
                "Mount",
                "Seats someone on a mount.",
                "*mount {who|@}* on {mount}",
            ),
        )
        .step::<DismountStep>(
            "dismount",
            StepGroup::Body,
            Says::new(
                "Dismount",
                "Takes someone off what they ride.",
                "*dismount {who|@}*",
            ),
        )
        .word::<RidingWord>(
            "riding",
            WordSays::new(WordForm::call(&[]), "Whether someone rides"),
        )
        .word::<RiderWord>("rider", WordSays::new(WordForm::Bare, "Who rides it"))
        .takes::<BodyDef>("body");
}

failing_steps! {
    MountStep {
        mount: BodyId,
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        who: Option<Who>,
    } fails [(REFUSED, UnableReason::BarredMount)]
        => |step, cx| Mount {
            who: cx.whom_or_itself(&step.who),
            mount: step.mount,
            next: Arrow::default(),
            refused: Arrow::default(),
        };
    DismountStep {
        #[schemars(transform = SchemaMark::Blank.with("default"))]
        who: Option<WhoAnywhere>,
    } fails [(REFUSED, UnableReason::NoGround)] => |step, cx| Dismount {
        who: cx.whom_or_itself(&step.who),
        next: Arrow::default(),
        refused: Arrow::default(),
    };
}

owner_words! {
    RiderWord for [MOUNT_RUNNER];
}

asking_words! {
    RidingWord {} gives Boolean => |_word, _cx, of| Expr::query(Riding { of });
}
