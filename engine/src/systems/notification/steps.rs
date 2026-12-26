//! What a thing has players told and hear.

use super::notice::{Notice, Notify};
use super::{Audience, PlaySound};
use crate::core::audio::playback::SfxDef;
use crate::core::script::steps::plain_steps;
use crate::core::script::{Arrow, Named, Vocabulary, WhoAllAnywhere};
use crate::systems::item::steps::SeenBy;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<NotifyStep>("notify")
        .step::<SoundStep>("sound");
}

plain_steps! {
    NotifyStep { notice: Notice, who: Option<WhoAllAnywhere> } falls on Them => |step, cx| Notify {
        who: cx.who(&step.who),
        notice: step.notice.lowered(cx),
        next: Arrow::default(),
    };
    SoundStep { sound: Named<SfxDef>, heard_by: Option<SeenBy> } => |step, cx| PlaySound {
        sfx: step.sound.lower(cx),
        audience: match step.heard_by.unwrap_or(SeenBy::Everyone) {
            SeenBy::Everyone => Audience::Everyone,
            SeenBy::Them => Audience::Subject,
        },
        next: Arrow::default(),
    };
}
