//! The step that speaks.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::text::ScriptText;
use super::{Aside, ScriptLine, Speaker};
use crate::core::content::SchemaMark;
use crate::core::script::{
    Arrow, Choice, ChoiceLabel, ChoiceReveal, DiagramPos, DialogueCamera, DialogueLine, Dot, Entry,
    HeldWay, Lowering, NEXT, NodeKey, RunnerKind, Says, Spoken, StepDef, StepGroup, Vocabulary,
    YesNoFormula,
};
use crate::systems::actor::skeleton::GestureName;
use crate::systems::area::script::OBJECT_RUNNER;
use crate::systems::npc::{NPC_RUNNER, NpcDef, NpcId};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary.step::<DialogueStep>(
        "dialogue",
        StepGroup::Talk,
        Says::new(
            "Dialogue",
            "Says a line, and can offer answers.",
            "<*{by}:* >“{text|…}”;;<{gesture}>",
        )
        .words(&[
            ("by", "narrator", "the narrator"),
            ("by", "player", "the player"),
        ])
        .parts(&[("answers", "“{label}”<, if {requires}>")]),
    );
}

/// Who says a line, where that is not the thing whose talk it is.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug)]
#[serde(from = "SaidByRow", into = "SaidByRow")]
#[schemars(with = "SaidByRow")]
pub enum SaidBy {
    Narrator,
    /// The player's own character.
    Player,
    Npc(NpcId),
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy)]
#[serde(untagged)]
enum SaidByRow {
    Word(SaidByWord),
    Npc(NpcId),
}

#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum SaidByWord {
    Narrator,
    Player,
}

impl From<SaidByRow> for SaidBy {
    fn from(row: SaidByRow) -> SaidBy {
        match row {
            SaidByRow::Word(SaidByWord::Narrator) => SaidBy::Narrator,
            SaidByRow::Word(SaidByWord::Player) => SaidBy::Player,
            SaidByRow::Npc(npc) => SaidBy::Npc(npc),
        }
    }
}

impl From<SaidBy> for SaidByRow {
    fn from(by: SaidBy) -> SaidByRow {
        match by {
            SaidBy::Narrator => SaidByRow::Word(SaidByWord::Narrator),
            SaidBy::Player => SaidByRow::Word(SaidByWord::Player),
            SaidBy::Npc(npc) => SaidByRow::Npc(npc),
        }
    }
}

/// Says a line, offers answers to it, or to the line said before, or both.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialogueStep {
    #[schemars(transform = SchemaMark::Blank.with("the line before"))]
    pub text: Option<ScriptText>,
    #[schemars(title = "Speaker")]
    #[schemars(transform = SchemaMark::Blank.with("whose talk it is"))]
    pub by: Option<SaidBy>,
    pub gesture: Option<GestureName>,
    #[schemars(transform = SchemaMark::Blank.with("over the shoulder"))]
    pub camera: Option<DialogueCamera>,
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<OfferedAnswer>,
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferedAnswer {
    /// The words the player answers with.
    #[schemars(title = "Says")]
    pub label: ScriptText,
    /// What must hold for the player to pick it.
    #[schemars(title = "Shown when")]
    #[schemars(transform = SchemaMark::Blank.with("always"))]
    pub requires: Option<YesNoFormula>,
    /// What the player sees of it before picking it: that it is there while locked, what it needs,
    /// costs or gains.
    #[schemars(title = "Shows")]
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reveal: Vec<ChoiceReveal>,
    /// The node it leads to: the talk ends where it names none.
    #[schemars(transform = SchemaMark::Wire.with(true))]
    pub to: Option<NodeKey>,
    /// The bends of the wire that leaves it, which the game never reads.
    #[schemars(transform = SchemaMark::Wire.with(true))]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bends: Vec<DiagramPos>,
}

const ANSWERS: &str = field!(DialogueStep, answers);

impl StepDef for DialogueStep {
    fn dots() -> &'static [Dot] {
        &[Dot::Sometimes(NEXT), Dot::Each(ANSWERS)]
    }

    fn has_dot(&self, _dot: &str, _owner: RunnerKind) -> bool {
        self.answers.is_empty()
    }

    fn ways(&self) -> Vec<HeldWay<'_>> {
        let answers = self.answers.iter().enumerate();
        let ways = answers.map(|(index, answer)| HeldWay {
            pointer: format!("{ANSWERS}/{index}"),
            to: answer.to.as_ref(),
            bends: &answer.bends,
        });
        ways.collect()
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        if !self.answers.is_empty() || self.id.is_some() {
            cx.fault(
                "said in passing",
                "a line said beside what is open is neither answered nor remembered",
            );
        }
        let Some(text) = &self.text else {
            cx.lacks(WORDS);
            return Entry::Through(Arrow::default());
        };
        let line = self.said(text, cx);
        cx.effect(Aside {
            line,
            next: Arrow::default(),
        })
    }

    fn spoken(&self, cx: &mut Lowering) -> Option<Spoken> {
        if remarks(cx) {
            return None;
        }
        if self.text.is_none() {
            if self.answers.is_empty() {
                cx.lacks(WORDS);
            }
            if self.by.is_some() || self.gesture.is_some() || self.camera.is_some() {
                cx.fault("wrong type", "how a line is said, where the node says one");
            }
        }
        let line = self.text.as_ref().map(|text| self.said(text, cx));
        Some(Spoken {
            line: line.map(DialogueLine::new),
            answers: self.offered(cx),
            id: self.id.clone(),
            words: self
                .text
                .as_ref()
                .map(|text| text.source().to_owned())
                .unwrap_or_default(),
        })
    }
}

const WORDS: &str = "the words of the line";

/// Whether the owner's lines are said beside what its listener has open.
fn remarks(cx: &Lowering) -> bool {
    Vocabulary::get().spec(cx.owner().kind).remarks
}

impl DialogueStep {
    fn said(&self, text: &ScriptText, cx: &mut Lowering) -> ScriptLine {
        let by = match self.by {
            Some(SaidBy::Narrator) => Speaker::Narrator,
            Some(SaidBy::Player) => Speaker::Character,
            Some(SaidBy::Npc(npc)) => Speaker::Npc(npc),
            None => match cx.owner().kind {
                NPC_RUNNER => Speaker::Npc(cx.owner().id::<NpcDef>()),
                OBJECT_RUNNER => Speaker::Object,
                _ if remarks(cx) => Speaker::Object,
                _ => {
                    cx.fault("nobody here", "nobody says this line: say who");
                    Speaker::Narrator
                }
            },
        };
        if self.gesture.is_some() && !matches!(by, Speaker::Npc(_)) {
            cx.fault("a gesture nobody makes", "a creature that says the line");
        }
        if text.is_blank() {
            cx.lacks(WORDS);
        }
        ScriptLine {
            by,
            gesture: self.gesture.clone(),
            camera: self.camera,
            text: text.lowered(cx),
        }
    }

    fn offered(&self, cx: &mut Lowering) -> Vec<Choice> {
        let answers = self.answers.iter().enumerate();
        let offered = answers.map(|(index, answer)| {
            let field = field_name!(DialogueStep, answers);
            cx.in_field(&format!("{field}/{index}"), |cx| {
                if answer.label.is_blank() {
                    cx.lacks("the words of an answer");
                }
                Choice {
                    label: ChoiceLabel::new(answer.label.lowered(cx)),
                    requires: cx.asked_again(|cx| cx.formula_if(&answer.requires)),
                    reveal: answer.reveal.clone(),
                    warn: None,
                    to: cx.way(&answer.to),
                    site: Some(cx.site()),
                }
            })
        });
        offered.collect()
    }
}
