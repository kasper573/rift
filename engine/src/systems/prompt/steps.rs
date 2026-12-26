//! What a thing does with goods handed over in a talk.

use super::query::Offered;
use super::{ItemPrompt, TakeOffer};
use crate::core::content::SchemaMark;
use crate::core::script::formula::plain_words;
use crate::core::script::steps::failing_steps;
use crate::core::script::{Arrow, CLOSED, Expr, FallsOn, REFUSED, Vocabulary, Who, Why};
use crate::systems::dialogue::text::ScriptText;
use crate::systems::item::ItemId;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<AskForItemsStep>("ask_for_items")
        .step::<TakeOfferedStep>("take_offered")
        .word::<OfferedWord>("offered");
}

failing_steps! {
    AskForItemsStep {
        title: String,
        text: Option<ScriptText>,
        #[schemars(transform = SchemaMark::Lacked.with("a number of slots"))]
        slots: u32,
        who: Option<Who>,
    } falls on Them fails [(CLOSED, Why::Declined)] => |step, cx| {
        ItemPrompt {
            who: cx.who(&step.who),
            title: step.title.clone(),
            text: step.text.as_ref().map(|text| text.lowered(cx)),
            slots: step.slots,
            submitted: Arrow::default(),
            closed: Arrow::default(),
        }
    };
    TakeOfferedStep { who: Option<Who> } falls on Them fails [(REFUSED, Why::Refused)] => |step, cx| TakeOffer {
        who: cx.who(&step.who),
        done: Arrow::default(),
        refused: Arrow::default(),
    };
}

plain_words! {
    OfferedWord { item: Option<ItemId> } gives Integer => |word, cx| {
        let of = cx.who_or(&None::<Who>, FallsOn::Them).map(Box::new);
        Expr::query(Offered { of, item: word.item })
    };
}
