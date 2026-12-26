//! What a command does, what it is told, and the trigger of its being sent.

use super::{COMMAND_RUNNER, Invoked, ListCommands};
use crate::core::content::SchemaMark;
use crate::core::script::formula::owner_words;
use crate::core::script::steps::{plain_steps, triggers};
use crate::core::script::{
    Arrow, HandedOn, Says, ScriptEvent, StepGroup, Vocabulary, WhoAnywhere, WordForm, WordSays,
};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ListCommandsStep>(
            "list_commands",
            StepGroup::Open,
            Says::new(
                "List the commands",
                "Tells someone what they may type in chat.",
                "*list the commands* to *{who}*",
            ),
        )
        .trigger::<WhenSent>(
            "when_sent",
            Says::new("When sent", "A player sends the command.", "When sent"),
        )
        .word::<SenderWord>(
            "sender",
            WordSays::new(WordForm::Bare, "Whoever sent the command"),
        );
}

plain_steps! {
    ListCommandsStep {
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } => |step, cx| ListCommands {
        who: cx.whom(&step.who),
        next: Arrow::default(),
    };
}

triggers! {
    WhenSent {}
        of &[COMMAND_RUNNER],
        answers |_held, _owner| Ok(ScriptEvent::new(Invoked {})),
        hands on |owner| {
            let inputs = owner.inputs.iter();
            let typed = inputs.map(|(name, takes)| HandedOn::input(name.clone(), takes.clone()));
            typed.map(HandedOn::always).collect()
        };
}

owner_words! {
    SenderWord for [COMMAND_RUNNER];
}
