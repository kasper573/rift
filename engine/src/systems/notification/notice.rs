//! What a script tells a player without being asked: the notice, and the step that sends it.

use std::borrow::Cow;

use bevy::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{IntroAppearance, Notification, NotificationKind, notify};
use crate::core::audio::playback::SfxId;
use crate::core::content::{Content, ImageRef, RowCheck, SchemaMark, serial};
use crate::core::math::Rgba;
use crate::core::script::{
    Arrow, Compiler, EffectCall, EffectDef, EffectStep, Expr, LoweredOwners, Lowering, NEXT, Node,
    Reach, ReachDef, ScriptFault, Value, ValueType, WordsDef,
};
use crate::core::text::TextFx;
use crate::core::units::Seconds;
use crate::systems::aim::{self as effects, AimedAll, Reaching, is_character};
use crate::systems::dialogue::text::{LineTakes, ScriptText};
use crate::systems::npc::{NPC_RUNNER, Npc, NpcDef, NpcId};

const MOST_WORDS: usize = 30;

/// What appears on a player's screen without being asked for.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Notice {
    /// What it says, in at most 30 words, a value counting as one.
    #[schemars(transform = LineTakes::Styles.marked())]
    pub text: ScriptText,
    /// Who tells it, and how it is drawn.
    #[serde(rename = "as")]
    pub look: NoticeLook,
    /// How long it stays.
    #[schemars(transform = SchemaMark::Blank.with("as long as it takes to read"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lasts: Option<Seconds>,
}

/// How a notice a script sends is drawn; the game itself raises others.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum NoticeLook {
    /// Told by nobody, under a heading.
    Narration {
        /// What stands over the text.
        #[schemars(transform = LineTakes::NoStyle.marked())]
        heading: ScriptText,
        /// The sound it comes with.
        #[schemars(transform = SchemaMark::Blank.with("no sound"))]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sound: Option<SfxId>,
    },
    /// A title across the screen.
    Intro {
        /// The words across the screen, moving as the one tag round all of them says.
        #[schemars(transform = LineTakes::OneMotion.marked())]
        heading: ScriptText,
        /// The sound it comes with.
        #[schemars(transform = SchemaMark::Blank.with("no sound"))]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sound: Option<SfxId>,
        /// The colour of the heading.
        #[schemars(transform = SchemaMark::Blank.with("the usual colour"))]
        #[serde(
            default,
            with = "serial::color::maybe",
            skip_serializing_if = "Option::is_none"
        )]
        #[schemars(schema_with = "serial::color::schema")]
        tint: Option<Rgba>,
        /// The picture over the heading.
        #[schemars(transform = SchemaMark::Blank.with("no picture"))]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        picture: Option<ImageRef>,
    },
    /// Said by someone, under their name and in their voice.
    Speech {
        /// Who says it.
        #[schemars(transform = SchemaMark::Blank.with("whoever the script belongs to"))]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<NpcId>,
    },
}

/// The notice the step written at `step` of the file `file` sends.
pub fn sent_at<'c>(content: &'c Content, file: &str, step: &str) -> Option<&'c Notice> {
    let nodes = content.built::<LoweredOwners>().nodes();
    let mut written = nodes.iter().filter(|node| {
        node.site
            .is_some_and(|site| site.file == file && site.pointer(content) == step)
    });
    written.find_map(|lowered| match lowered.node {
        Node::Effect(effect) => effect.downcast_ref::<Notify>().map(|notify| &notify.notice),
        _ => None,
    })
}

impl Notice {
    /// The notice as a step sends it: each value its words name is one kept there, or an input.
    pub fn lowered(&self, cx: &mut Lowering) -> Notice {
        let look = match &self.look {
            NoticeLook::Narration { heading, sound } => NoticeLook::Narration {
                heading: heading.lowered(cx),
                sound: *sound,
            },
            NoticeLook::Intro {
                heading,
                sound,
                tint,
                picture,
            } => NoticeLook::Intro {
                heading: heading.lowered(cx),
                sound: *sound,
                tint: *tint,
                picture: picture.clone(),
            },
            NoticeLook::Speech { by } => NoticeLook::Speech { by: *by },
        };
        Notice {
            text: self.text.lowered(cx),
            look,
            lasts: self.lasts,
        }
    }

    /// What a player is told, each value of the notice as `values` has it and said by `owner` where
    /// the notice names nobody: nothing where neither is there to say it.
    pub fn notification(
        &self,
        content: &Content,
        owner: Option<NpcId>,
        values: &[Value],
    ) -> Option<Notification> {
        let (of_text, of_heading) = values.split_at(self.text.values().len().min(values.len()));
        let kind = match &self.look {
            NoticeLook::Narration { heading, sound } => NotificationKind::Narration {
                label: Cow::Owned(heading.said(of_heading).plain_words(content)),
                sfx: *sound,
            },
            NoticeLook::Intro {
                heading,
                sound,
                tint,
                picture,
            } => NotificationKind::Intro {
                title: heading.said(of_heading),
                appearance: IntroAppearance {
                    tint: *tint,
                    picture: picture.clone(),
                },
                sfx: *sound,
            },
            NoticeLook::Speech { by } => NotificationKind::Speech {
                speaker: (*by).or(owner)?,
            },
        };
        Some(Notification {
            kind,
            text: self.text.said(of_text),
            lasts: self.lasts,
        })
    }

    fn heading(&self) -> Option<&ScriptText> {
        match &self.look {
            NoticeLook::Narration { heading, .. } | NoticeLook::Intro { heading, .. } => {
                Some(heading)
            }
            NoticeLook::Speech { .. } => None,
        }
    }

    /// The values the notice reads: those of its text, then those of its heading.
    fn values(&self) -> impl Iterator<Item = &Expr> {
        let heading = self.heading().into_iter().flat_map(WordsDef::values);
        self.text.values().into_iter().chain(heading)
    }

    fn check(&self, cx: &Compiler) -> Result<(), ScriptFault> {
        let words = self.text.word_count();
        if words > MOST_WORDS {
            return Err(ScriptFault::new(
                "too many words",
                format!("at most {MOST_WORDS} words, a value counting as one, got {words}"),
            ));
        }
        let mut check = RowCheck::default();
        for line in std::iter::once(&self.text).chain(self.heading()) {
            line.check_unspoken("", &mut check);
        }
        if let Some(error) = check.into_errors().into_iter().next() {
            return Err(ScriptFault::new(error.problem.rule, error.problem.expected));
        }
        match &self.look {
            NoticeLook::Narration { heading, .. } => check_plain(heading),
            NoticeLook::Intro { heading, .. } => check_whole(heading),
            NoticeLook::Speech { by } => check_speaker(cx, *by),
        }
    }
}

/// A narration's heading is lettered in one way, whatever it says.
fn check_plain(heading: &ScriptText) -> Result<(), ScriptFault> {
    if heading.runs().iter().all(|run| run.fx().is_empty()) {
        return Ok(());
    }
    Err(ScriptFault::new(
        "styles in plain text",
        "words alone: the heading of a narration is shown plain and takes no styles",
    ))
}

/// An intro's heading is lettered and moves as one.
fn check_whole(heading: &ScriptText) -> Result<(), ScriptFault> {
    let runs = heading.runs();
    let moves_alike = runs.windows(2).all(|pair| pair[0].fx() == pair[1].fx());
    let mut worn = runs.iter().flat_map(|run| run.fx());
    if moves_alike && worn.all(|fx| matches!(fx, TextFx::Motion(_))) {
        return Ok(());
    }
    Err(ScriptFault::new(
        "styles in a heading",
        "one of <wave>, <shake> and <pulse> round the whole heading, or none",
    ))
}

fn check_speaker(cx: &Compiler, by: Option<NpcId>) -> Result<(), ScriptFault> {
    if by.is_none() && cx.owner() != NPC_RUNNER {
        return Err(ScriptFault::new(
            "nobody to say it",
            "an npc who says it: this is no npc's to do",
        ));
    }
    let owner = || cx.owner_row().map(|row| row.id::<NpcDef>());
    match by.or_else(owner) {
        Some(speaker) if speaker.get(cx.content).voice().is_none() => Err(ScriptFault::new(
            "needs a voice",
            format!("an npc with a voice, got {}", speaker.path(cx.content)),
        )),
        _ => Ok(()),
    }
}

/// Shows a notice.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notify {
    /// Who is shown it: the characters this names, one or several. Defaults to the subject.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    /// What they are shown.
    pub notice: Notice,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub next: Arrow,
}

impl EffectDef for Notify {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(NEXT => next);
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let who = effects::aim_all_anywhere(cx, &self.who)?;
        self.notice.check(cx)?;
        let values = self
            .notice
            .values()
            .map(|value| cx.expr(value, ValueType::Text))
            .collect::<Result<Vec<_>, _>>()?;
        let notice = self.notice.clone();
        Ok(Box::new(move |world, flow, cx| {
            let aimed = effects::aimed_all_anywhere(world, cx, &who);
            let said: Vec<_> = values.iter().map(|value| value(world, cx)).collect();
            let owner = cx
                .owner
                .and_then(|owner| world.get::<Npc>(owner))
                .map(|npc| npc.def);
            let content = world.resource::<Content>();
            let Some(notification) = notice.notification(content, owner, &said) else {
                return EffectStep::Done;
            };
            match aimed {
                AimedAll::Here(actors) => {
                    // Whoever speaks it is an entity of this world.
                    let speaker = cx.owner;
                    let characters: Vec<Entity> = actors
                        .into_iter()
                        .filter(|&actor| is_character(world, actor))
                        .collect();
                    for actor in characters {
                        notify(world, actor, speaker, notification.clone());
                    }
                    EffectStep::Done
                }
                AimedAll::Elsewhere(client) => effects::carry(
                    world,
                    flow,
                    cx,
                    client,
                    Reaching::quietly(NEXT),
                    move |world, player| {
                        notify(world, player, None, notification);
                        Ok(())
                    },
                ),
            }
        }))
    }
    fn reach(&self, _cx: &Compiler) -> Vec<Reach> {
        vec![Reach::new(Notifies(self.notice.text.source().to_owned()))]
    }
}

/// A script that may tell a player the words, as they are written.
#[derive(Clone, Debug, PartialEq)]
pub struct Notifies(pub String);

impl ReachDef for Notifies {}
