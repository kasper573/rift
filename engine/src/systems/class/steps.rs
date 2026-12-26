//! What a thing does with experience, and what it asks of levels and classes.

use super::query::{IsClass, Level, SpentSkillPoints};
use super::{ClassDef, ClassId, GrantXp, LeveledUp};
use crate::core::script::formula::asking_words;
use crate::core::script::steps::{headings, plain_steps};
use crate::core::script::{Arrow, Expr, Them, Vocabulary, WhoAnywhere, WholeFormula};
use crate::systems::area::script::AREA_RUNNER;
use crate::systems::area::steps::only;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<GiveExperienceStep>("give_experience")
        .trigger::<WhenLevelled>("when_levelled")
        .word::<LevelWord>("level")
        .word::<IsClassWord>("is_class")
        .word::<SpentPointsWord>("spent_points")
        .takes::<ClassDef>("class");
}

plain_steps! {
    GiveExperienceStep { amount: WholeFormula, who: Option<WhoAnywhere> } falls on Them => |step, cx| GrantXp {
        who: cx.who(&step.who),
        xp: cx.formula(&step.amount),
        next: Arrow::default(),
    };
}

headings! {
    WhenLevelled {}
        them |_owner| Them::Subject;
        answers |_held, at| only(at.owner, &[AREA_RUNNER], LeveledUp {});
}

asking_words! {
    LevelWord {} gives Integer => |_word, _cx, of| Expr::query(Level { of });
    IsClassWord { class: ClassId } gives Boolean => |word, _cx, of| Expr::query(IsClass { of, class: word.class });
    SpentPointsWord {} gives Integer => |_word, _cx, of| Expr::query(SpentSkillPoints { of });
}
