//! What a thing does with quests, and what it asks of them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::effects::{AcceptQuest, CANCELLED, CompleteTask, Decide, FailQuest, OfferQuest, TurnIn};
use super::query::{OnQuest, QuestCooling, QuestDone, QuestResetsIn, TaskDone};
use super::{Accepted, Completed, Failed, QUEST_RUNNER, QuestDef, QuestId};
use crate::core::content::{GameText, SchemaMark};
use crate::core::script::formula::asking_words;
use crate::core::script::steps::{plain_steps, triggers};
use crate::core::script::{
    ACCEPTED, Arrow, DECLINED, Dot, Entry, Expr, Failure, HandedOn, Hands, IF_UNABLE, Lowering,
    REFUSED, RunnerKind, Says, ScriptEvent, ScriptOwner, StepDef, StepGroup, UnableReason,
    Vocabulary, Who, WhoAllAnywhere, WhoAnywhere, WordForm, WordSays,
};
use crate::systems::area_instance::effect::CompleteGoal;
use crate::systems::area_instance::{GoalTask, read_task};

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<OfferQuestStep>(
            "offer_quest",
            StepGroup::Quests,
            Says::new(
                "Offer a quest",
                "Shows the quest's card, with Accept and Decline.",
                "*offer a quest:* {quest} to *{who}*",
            ),
        )
        .step::<HandInStep>(
            "hand_in",
            StepGroup::Quests,
            Says::new(
                "Hand in a quest",
                "Takes the quest back and gives its reward.",
                "*hand in a quest:* {quest} for *{who}*",
            ),
        )
        .step::<FinishTaskStep>(
            "finish_task",
            StepGroup::Quests,
            Says::new(
                "Finish a task",
                "Counts a task of a quest as done.",
                "*finish task* {task}< of {quest}>< for {who}>",
            ),
        )
        .step::<DecideStep>(
            "decide",
            StepGroup::Quests,
            Says::new(
                "Decide",
                "Takes one of the ways a quest can go.",
                "*decide* {quest}: {path} for *{who}*",
            ),
        )
        .step::<FailQuestStep>(
            "fail_quest",
            StepGroup::Quests,
            Says::new(
                "Fail a quest",
                "Someone fails the quest.",
                "*fail* {quest} for *{who}*",
            ),
        )
        .trigger::<WhenQuest>(
            "when_quest",
            Says::new(
                "When the quest turns",
                "A player accepts, completes or fails the quest.",
                "When {turns}",
            ),
        )
        .word::<QuestWord>(
            "quest",
            WordSays::new(
                WordForm::CallIs {
                    takes: &["quest"],
                    is: "is",
                    said: &[("active", "on it"), ("cooling", "done for today")],
                },
                "Where someone stands with a quest",
            ),
        )
        .word::<TaskDoneWord>(
            "task_done",
            WordSays::new(
                WordForm::call(&["quest", "task"]),
                "Whether someone did a task of a quest",
            ),
        )
        .word::<ResetsInWord>(
            "resets_in",
            WordSays::new(
                WordForm::call(&["quest"]),
                "How long until someone can do a quest again",
            ),
        )
        .takes::<QuestDef>("quest");
}

/// The dots of a quest handed in: it was, or its player put that off.
pub const HANDED_IN: &str = "handed_in";
pub const NOT_YET: &str = "not_yet";

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OfferQuestStep {
    pub quest: QuestId,
    #[schemars(extend("default" = true))]
    pub asks: Option<bool>,
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: Who,
}

impl OfferQuestStep {
    const FAILS: &'static [Failure] = &[(REFUSED, UnableReason::UnavailableQuest)];

    fn asks(&self) -> bool {
        self.asks.unwrap_or(true)
    }
}

impl StepDef for OfferQuestStep {
    fn dots() -> &'static [Dot] {
        &[
            Dot::Always(ACCEPTED),
            Dot::Sometimes(DECLINED),
            Dot::Always(IF_UNABLE),
        ]
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![HandedOn::reason(Self::FAILS).always()]
    }

    fn has_dot(&self, _dot: &str, _owner: RunnerKind) -> bool {
        self.asks()
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let who = cx.whom(&self.who);
        let quest = self.quest;
        let accepted = cx.out(ACCEPTED);
        let unable = cx.unable(UnableReason::UnavailableQuest);
        if self.asks() {
            let effect = OfferQuest {
                who,
                quest,
                accepted: Arrow::default(),
                declined: Arrow::default(),
                refused: Arrow::default(),
            };
            let declined = cx.out(DECLINED);
            let answers = vec![(DECLINED, declined), (REFUSED, unable)];
            cx.answering(effect, accepted, answers)
        } else {
            let effect = AcceptQuest {
                who,
                quest,
                done: Arrow::default(),
                refused: Arrow::default(),
            };
            cx.answering(effect, accepted, vec![(REFUSED, unable)])
        }
    }
}

#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HandInStep {
    pub quest: QuestId,
    #[schemars(transform = SchemaMark::Lacked.with("someone"))]
    pub who: Who,
}

impl HandInStep {
    const FAILS: &'static [Failure] = &[(REFUSED, UnableReason::UnfinishedQuest)];
}

impl StepDef for HandInStep {
    fn dots() -> &'static [Dot] {
        &[
            Dot::Always(HANDED_IN),
            Dot::Always(NOT_YET),
            Dot::Always(IF_UNABLE),
        ]
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        vec![HandedOn::reason(Self::FAILS).always()]
    }

    fn lower(&self, cx: &mut Lowering) -> Entry {
        let effect = TurnIn {
            who: cx.whom(&self.who),
            quest: self.quest,
            done: Arrow::default(),
            refused: Arrow::default(),
            cancelled: Arrow::default(),
        };
        let handed_in = cx.out(HANDED_IN);
        let not_yet = cx.out(NOT_YET);
        let unable = cx.unable(UnableReason::UnfinishedQuest);
        let answers = vec![(REFUSED, unable), (CANCELLED, not_yet)];
        cx.answering(effect, handed_in, answers)
    }
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FinishTaskStep {
    #[serde(deserialize_with = "read_task")]
    pub task: String,
    pub quest: Option<QuestId>,
    pub who: Option<WhoAllAnywhere>,
}

impl StepDef for FinishTaskStep {
    fn lower(&self, cx: &mut Lowering) -> Entry {
        let task = self.task.clone();
        let next = Arrow::default();
        match (self.quest, &self.who) {
            (Some(quest), Some(who)) => {
                let who = cx.whom(who);
                cx.effect(CompleteTask {
                    who,
                    quest,
                    task,
                    next,
                })
            }
            (Some(_), None) => {
                cx.lacks("someone whose quest it is");
                Entry::Through(next)
            }
            (None, who) => {
                if who.is_some() {
                    cx.fault("wrong type", "a goal of the instance is everyone's");
                }
                let task = GoalTask(task);
                cx.effect(CompleteGoal { task, next })
            }
        }
    }
}

plain_steps! {
    DecideStep {
        quest: QuestId,
        path: GameText,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } => |step, cx| Decide {
        who: cx.whom(&step.who),
        quest: step.quest,
        path: step.path.to_string(),
        next: Arrow::default(),
    };
    FailQuestStep {
        quest: QuestId,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    } => |step, cx| FailQuest {
        who: cx.whom(&step.who),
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

triggers! {
    WhenQuest {
        #[schemars(transform = SchemaMark::Lacked.with("a turn of the quest"))]
        turns: QuestTurn,
    }
        of &[QUEST_RUNNER],
        answers |held, _owner| Ok(match held.turns {
            QuestTurn::Accepted => ScriptEvent::new(Accepted {}),
            QuestTurn::Completed => ScriptEvent::new(Completed {}),
            QuestTurn::Failed => ScriptEvent::new(Failed {}),
        }),
        hands on |_owner| vec![HandedOn::subject("player").always()];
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
