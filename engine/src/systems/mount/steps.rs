//! What a thing does with mounts, and what it asks of them.

use super::effect::{Dismount, Mount};
use super::query::Riding;
use crate::core::script::formula::asking_words;
use crate::core::script::steps::failing_steps;
use crate::core::script::{Arrow, Expr, REFUSED, Vocabulary, Who, WhoAnywhere, Why};
use crate::systems::actor::{BodyDef, BodyId};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<MountStep>("mount")
        .step::<DismountStep>("dismount")
        .word::<RidingWord>("riding")
        .takes::<BodyDef>("body");
}

failing_steps! {
    MountStep { mount: BodyId, who: Option<Who> } falls on Me fails [(REFUSED, Why::Refused)]
        => |step, cx| Mount {
            who: cx.who(&step.who),
            mount: step.mount,
            next: Arrow::default(),
            refused: Arrow::default(),
        };
    DismountStep { who: Option<WhoAnywhere> } falls on Me fails [(REFUSED, Why::Refused)] => |step, cx| Dismount {
        who: cx.who(&step.who),
        next: Arrow::default(),
        refused: Arrow::default(),
    };
}

asking_words! {
    RidingWord {} gives Boolean => |_word, _cx, of| Expr::query(Riding { of });
}
