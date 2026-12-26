//! The steps of a talk.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::text::ScriptText;
use super::{Aside, ScriptLine, Speaker};
use crate::core::content::SchemaMark;
use crate::core::script::{
    After, Arrow, Choice, ChoiceLabel, ChoiceReveal, DialogueCamera, DialogueLine, Lowering,
    ScriptSite, SpokenLine, StepDef, Steps, Vocabulary, YesNoFormula,
};
use crate::systems::actor::skeleton::GestureName;
use crate::systems::area::script::OBJECT_RUNNER;
use crate::systems::npc::{NPC_RUNNER, NpcDef, NpcId};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<SayStep>("say")
        .step::<ChooseStep>("choose");
}

/// Who says a line, where that is not the thing whose talk it is.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug)]
#[serde(from = "SaidByRow", into = "SaidByRow")]
#[schemars(with = "SaidByRow")]
pub enum SaidBy {
    Narrator,
    /// The player's own character.
    Them,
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
    Them,
}

impl From<SaidByRow> for SaidBy {
    fn from(row: SaidByRow) -> SaidBy {
        match row {
            SaidByRow::Word(SaidByWord::Narrator) => SaidBy::Narrator,
            SaidByRow::Word(SaidByWord::Them) => SaidBy::Them,
            SaidByRow::Npc(npc) => SaidBy::Npc(npc),
        }
    }
}

impl From<SaidBy> for SaidByRow {
    fn from(by: SaidBy) -> SaidByRow {
        match by {
            SaidBy::Narrator => SaidByRow::Word(SaidByWord::Narrator),
            SaidBy::Them => SaidByRow::Word(SaidByWord::Them),
            SaidBy::Npc(npc) => SaidByRow::Npc(npc),
        }
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SayStep {
    #[schemars(transform = SchemaMark::Lacked.with("its words"))]
    pub text: ScriptText,
    #[schemars(title = "Speaker")]
    #[schemars(transform = SchemaMark::Blank.with("whose talk it is"))]
    pub by: Option<SaidBy>,
    pub gesture: Option<GestureName>,
    #[schemars(transform = SchemaMark::Blank.with("over the shoulder"))]
    pub camera: Option<DialogueCamera>,
    pub r#else: Option<Steps>,
    pub id: Option<String>,
}

impl SayStep {
    fn said(&self, cx: &mut Lowering) -> ScriptLine {
        let by = match self.by {
            Some(SaidBy::Narrator) => Speaker::Narrator,
            Some(SaidBy::Them) => Speaker::Character,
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
        if self.text.is_blank() {
            cx.lacks("the words of the line");
        }
        ScriptLine {
            by,
            gesture: self.gesture.clone(),
            camera: self.camera,
            text: self.text.lowered(cx),
        }
    }
}

/// Whether the owner's lines are said beside what its listener has open.
fn remarks(cx: &Lowering) -> bool {
    Vocabulary::get().spec(cx.owner().kind).remarks
}

impl StepDef for SayStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        if !remarks(cx) {
            // A line is spoken with those that follow it, as `line` tells it.
            return after;
        }
        if self.r#else.is_some() || self.id.is_some() {
            cx.fault(
                "said in passing",
                "a line said beside what is open is neither left nor remembered",
            );
        }
        let line = self.said(cx);
        cx.effect(
            Aside {
                line,
                next: Arrow::default(),
            },
            &after,
        )
    }

    fn line(&self, cx: &mut Lowering) -> Option<SpokenLine<'_>> {
        if remarks(cx) {
            return None;
        }
        Some(SpokenLine {
            words: self.text.source().to_owned(),
            line: DialogueLine::new(self.said(cx)),
            left: self.r#else.as_ref(),
            id: self.id.as_deref(),
        })
    }

    fn lists(&self) -> Vec<&Steps> {
        self.r#else.iter().collect()
    }
}

#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ChooseStep(pub Vec<OfferedAnswer>);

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
    pub r#do: Option<Steps>,
}

impl StepDef for ChooseStep {
    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let mut offered = Vec::new();
        for (index, answer) in self.0.iter().enumerate().rev() {
            let entry = match &answer.r#do {
                Some(steps) => cx.list(&format!("{index}/do"), index as u32, steps, after.clone()),
                None => after.clone(),
            };
            let to = cx.arrow(&entry);
            if answer.label.is_blank() {
                cx.lacks("the words of an answer");
            }
            let choose = cx.site();
            offered.push(Choice {
                label: ChoiceLabel::new(answer.label.lowered(cx)),
                requires: cx.formula_if(&answer.requires),
                reveal: answer.reveal.clone(),
                warn: None,
                to,
                site: Some(ScriptSite {
                    pointer: format!("{}/{index}", choose.pointer),
                    ..choose
                }),
            });
        }
        offered.reverse();
        cx.answers(offered)
    }

    fn lists(&self) -> Vec<&Steps> {
        self.0
            .iter()
            .filter_map(|answer| answer.r#do.as_ref())
            .collect()
    }
}
