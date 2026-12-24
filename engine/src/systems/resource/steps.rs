//! What a thing does with what is harvested, and what it asks of it.

use super::{Extracted, RESOURCE_RUNNER, RanOut, Resources, SetLeft};
use crate::core::script::formula::plain_words;
use crate::core::script::steps::{headings, plain_steps};
use crate::core::script::{
    Arrow, Expr, Formula, Named, NoHeading, ScriptEvent, Them, Vocabulary, Who,
};
use crate::systems::area::PropDef;
use crate::systems::item::ItemId;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<SetLeftStep>("set_left")
        .trigger::<WhenHarvested>("when_harvested")
        .word::<ResourcesWord>("resources")
        .takes::<PropDef>("prop");
}

plain_steps! {
    SetLeftStep { left: Formula, who: Who } => |step, cx| SetLeft {
        who: cx.formula(&step.who.0),
        left: cx.formula(&step.left),
        next: Arrow::default(),
    };
}

headings! {
    WhenHarvested { item: Option<ItemId>, emptied: Option<bool> }
        them |_owner| Them::Subject;
        answers |held, at| match (at.owner, held.emptied.unwrap_or(false), held.item) {
            (RESOURCE_RUNNER, false, item) => Ok(ScriptEvent::new(Extracted { item })),
            (RESOURCE_RUNNER, true, None) => Ok(ScriptEvent::new(RanOut {})),
            _ => Err(NoHeading::NotHere),
        };
}

plain_words! {
    ResourcesWord {
        kind: Option<Named<PropDef>>,
        within: Box<Formula>,
        from: Option<Box<Formula>>,
    } => |word, cx| Expr::query(Resources {
        resource: word.kind.as_ref().map(|kind| kind.lower(cx)),
        within: Box::new(cx.formula(&word.within)),
        from: crate::systems::roster::around_whom(cx, word.from.as_deref()),
    });
}
