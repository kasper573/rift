//! What a command does, and the heading of its being sent.

use super::{COMMAND_RUNNER, Invoked, ListCommands};
use crate::core::script::steps::{headings, plain_steps};
use crate::core::script::{Arrow, Them, Vocabulary, WhoAnywhere};
use crate::systems::area::steps::only;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<ListCommandsStep>("list_commands")
        .trigger::<WhenSent>("when_sent");
}

plain_steps! {
    ListCommandsStep { who: Option<WhoAnywhere> } falls on Them => |step, cx| ListCommands {
        who: cx.who(&step.who),
        next: Arrow::default(),
    };
}

headings! {
    WhenSent {}
        them |_owner| Them::Nobody;
        answers |_held, at| only(at.owner, &[COMMAND_RUNNER], Invoked {});
}
