//! What a thing does with experience, and what it asks of levels and classes.

use super::query::{IsClass, Level, SpentSkillPoints};
use super::{ClassDef, ClassId, GrantXp, LeveledUp};
use crate::core::content::SchemaMark;
use crate::core::script::formula::asking_words;
use crate::core::script::steps::{plain_steps, triggers};
use crate::core::script::{
    Arrow, Expr, HandedOn, Says, ScriptEvent, StepGroup, Vocabulary, WhoAnywhere, WholeFormula,
    WordForm, WordSays,
};
use crate::systems::area::script::AREA_RUNNER;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<GiveExperienceStep>(
            "give_experience",
            StepGroup::Goods,
            Says::new(
                "Give experience",
                "Experience for someone.",
                "*give* {amount} experience to *{who}*",
            ),
        )
        .trigger::<WhenLevelled>(
            "when_levelled",
            Says::new(
                "When someone levels up",
                "A player reaches a new level in the area.",
                "When someone levels up",
            ),
        )
        .word::<LevelWord>(
            "level",
            WordSays::new(WordForm::call(&[]), "Someone's level"),
        )
        .word::<IsClassWord>(
            "is_class",
            WordSays::new(WordForm::call(&["class"]), "Whether someone is of a class"),
        )
        .word::<SpentPointsWord>(
            "spent_points",
            WordSays::new(WordForm::call(&[]), "The skill points someone spent"),
        )
        .takes::<ClassDef>("class");
}

plain_steps! {
    GiveExperienceStep {
        amount: WholeFormula,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } => |step, cx| GrantXp {
        who: cx.whom(&step.who),
        xp: cx.formula(&step.amount),
        next: Arrow::default(),
    };
}

triggers! {
    WhenLevelled {}
        of &[AREA_RUNNER],
        answers |_held, _owner| Ok(ScriptEvent::new(LeveledUp {})),
        hands on |_owner| vec![HandedOn::subject("player").always()];
}

asking_words! {
    LevelWord {} gives Integer => |_word, _cx, of| Expr::query(Level { of });
    IsClassWord { class: ClassId } gives Boolean => |word, _cx, of| Expr::query(IsClass { of, class: word.class });
    SpentPointsWord {} gives Integer => |_word, _cx, of| Expr::query(SpentSkillPoints { of });
}
