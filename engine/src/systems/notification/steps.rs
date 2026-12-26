//! What a thing has players told and hear.

use super::PlaySound;
use super::notice::{Notice, Notify};
use crate::core::audio::playback::SfxDef;
use crate::core::content::SchemaMark;
use crate::core::script::steps::plain_steps;
use crate::core::script::{Arrow, Named, Says, StepGroup, Vocabulary, Who, WhoAllAnywhere};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<NotifyStep>(
            "notify",
            StepGroup::Talk,
            Says::new(
                "Notify",
                "A notice on the screen of someone.",
                "*notify {who}*: {notice}",
            ),
        )
        .step::<SoundStep>(
            "sound",
            StepGroup::Show,
            Says::new(
                "Sound",
                "Plays a sound where it happens.",
                "*sound* {sound}<, heard by {heard_by} alone>",
            ),
        );
}

plain_steps! {
    NotifyStep {
        notice: Notice,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAllAnywhere,
    } => |step, cx| Notify {
        who: cx.whom(&step.who),
        notice: step.notice.lowered(cx),
        next: Arrow::default(),
    };
    SoundStep {
        sound: Named<SfxDef>,
        #[schemars(transform = SchemaMark::Blank.with("everyone near"))]
        heard_by: Option<Who>,
    } => |step, cx| PlaySound {
        sfx: step.sound.lower(cx),
        heard_by: cx.formula_if(&step.heard_by),
        next: Arrow::default(),
    };
}
