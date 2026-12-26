//! What a thing does with quests, and what it asks of them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::effects::{AcceptQuest, CANCELLED, CompleteTask, Decide, FailQuest, OfferQuest, TurnIn};
use super::query::{OnQuest, QuestCooling, QuestDone, QuestResetsIn, TaskDone};
use super::{Accepted, Completed, Failed, QUEST_RUNNER, QuestDef, QuestId};
use crate::core::content::SchemaMark;
use crate::core::script::formula::asking_words;
use crate::core::script::steps::{failing_steps, headings, plain_steps};
use crate::core::script::{
    After, Arrow, DECLINED, Else, Expr, FallsOn, Lowering, NoHeading, REFUSED, ScriptEvent,
    StepDef, Steps, Them, Vocabulary, Who, WhoAllAnywhere, WhoAnywhere, Why,
};
use crate::systems::area_instance::GoalTask;
use crate::systems::area_instance::effect::CompleteGoal;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<OfferQuestStep>("offer_quest")
        .step::<HandInStep>("hand_in")
        .step::<FinishTaskStep>("finish_task")
        .step::<DecideStep>("decide")
        .step::<FailQuestStep>("fail_quest")
        .trigger::<WhenQuest>("when_quest")
        .word::<QuestWord>("quest")
        .word::<TaskDoneWord>("task_done")
        .word::<ResetsInWord>("resets_in")
        .takes::<QuestDef>("quest");
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferQuestStep {
    pub quest: QuestId,
    pub asks: Option<bool>,
    pub who: Option<Who>,
    pub r#else: Option<Else>,
}

impl StepDef for OfferQuestStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let who = cx.who(&self.who);
        let quest = self.quest;
        if self.asks.unwrap_or(true) {
            let effect = OfferQuest {
                who,
                quest,
                accepted: Arrow::default(),
                declined: Arrow::default(),
                refused: Arrow::default(),
            };
            let failures = [(DECLINED, Why::Declined), (REFUSED, Why::Refused)];
            cx.failing(effect, &after, &self.r#else, &failures)
        } else {
            let effect = AcceptQuest {
                who,
                quest,
                done: Arrow::default(),
                refused: Arrow::default(),
            };
            cx.failing(effect, &after, &self.r#else, &[(REFUSED, Why::Refused)])
        }
    }

    fn lists(&self) -> Vec<&Steps> {
        Else::lists(&self.r#else)
    }
}

failing_steps! {
    HandInStep { quest: QuestId, who: Option<Who> } falls on Them
        fails [(REFUSED, Why::Refused), (CANCELLED, Why::Declined)]
        => |step, cx| TurnIn {
            who: cx.who(&step.who),
            quest: step.quest,
            done: Arrow::default(),
            refused: Arrow::default(),
            cancelled: Arrow::default(),
        };
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishTaskStep {
    pub task: String,
    pub quest: Option<QuestId>,
    pub who: Option<WhoAllAnywhere>,
}

impl StepDef for FinishTaskStep {
    fn falls_on() -> Option<FallsOn> {
        Some(FallsOn::Them)
    }

    fn lower(&self, cx: &mut Lowering, after: After) -> After {
        let task = self.task.clone();
        let next = Arrow::default();
        match self.quest {
            Some(quest) => {
                let who = cx.who(&self.who);
                cx.effect(
                    CompleteTask {
                        who,
                        quest,
                        task,
                        next,
                    },
                    &after,
                )
            }
            None => {
                if self.who.is_some() {
                    cx.fault("wrong type", "a goal of the instance is everyone's");
                }
                let task = GoalTask(task);
                cx.effect(CompleteGoal { task, next }, &after)
            }
        }
    }
}

plain_steps! {
    DecideStep { quest: QuestId, path: String, who: Option<WhoAnywhere> } falls on Them => |step, cx| Decide {
        who: cx.who(&step.who),
        quest: step.quest,
        path: step.path.clone(),
        next: Arrow::default(),
    };
    FailQuestStep { quest: QuestId, who: Option<WhoAnywhere> } falls on Them => |step, cx| FailQuest {
        who: cx.who(&step.who),
        quest: step.quest,
        next: Arrow::default(),
    };
}

/// What a quest comes to for whoever is on it.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuestTurn {
    Accepted,
    Completed,
    Failed,
}

headings! {
    WhenQuest {
        #[schemars(transform = SchemaMark::Lacked.with("a turn of the quest"))]
        turns: QuestTurn,
    }
        them |_owner| Them::Subject;
        answers |held, at| {
            if at.owner != QUEST_RUNNER {
                return Err(NoHeading::NotHere);
            }
            Ok(match held.turns {
                QuestTurn::Accepted => ScriptEvent::new(Accepted {}),
                QuestTurn::Completed => ScriptEvent::new(Completed {}),
                QuestTurn::Failed => ScriptEvent::new(Failed {}),
            })
        };
}

/// How a quest stands with someone.
#[derive(JsonSchema, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuestStands {
    Active,
    Done,
    Cooling,
}

asking_words! {
    QuestWord { quest: QuestId, is: QuestStands } gives Boolean => |word, _cx, of| {
        let quest = word.quest;
        match word.is {
            QuestStands::Active => Expr::query(OnQuest { of, quest }),
            QuestStands::Done => Expr::query(QuestDone { of, quest }),
            QuestStands::Cooling => Expr::query(QuestCooling { of, quest }),
        }
    };
    TaskDoneWord { quest: QuestId, task: String } gives Boolean => |word, _cx, of| Expr::query(TaskDone {
        of,
        quest: word.quest,
        task: word.task.clone(),
    });
    ResetsInWord { quest: QuestId } gives Text => |word, _cx, of| Expr::query(QuestResetsIn {
        of,
        quest: word.quest,
    });
}
