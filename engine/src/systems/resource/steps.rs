//! What a thing does with what is harvested, and what it asks of it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::{Extracted, RESOURCE_RUNNER, RanOut, Resources, SetLeft};
use crate::core::content::SchemaMark;
use crate::core::script::formula::plain_words;
use crate::core::script::steps::plain_steps;
use crate::core::script::{
    Arrow, Expr, HandedOn, Hands, Named, NoTrigger, NumberFormula, RunnerKind, Says, ScriptEvent,
    ScriptOwner, SpotFormula, Stated, StepGroup, TriggerDef, Vocabulary, WhoAll, WholeFormula,
    WordForm, WordSays,
};
use crate::systems::area::PropDef;
use crate::systems::item::ItemId;
use crate::systems::item::steps::goods;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<SetLeftStep>(
            "set_left",
            StepGroup::World,
            Says::new(
                "Set how many are left",
                "Says how much a thing to harvest still holds.",
                "*set how many are left* of {who} to {left}",
            ),
        )
        .trigger::<WhenHarvested>(
            "when_harvested",
            Says::new(
                "When harvested",
                "Someone takes of what it holds.",
                "When harvested< · {item}><?emptied  · as the last is taken>",
            ),
        )
        .word::<ResourcesWord>(
            "resources",
            WordSays::new(
                WordForm::keyed(&["kind", "within"], &["from"]),
                "The things to harvest near",
            ),
        )
        .takes::<PropDef>("prop");
}

plain_steps! {
    SetLeftStep { left: WholeFormula, who: WhoAll } => |step, cx| SetLeft {
        who: cx.formula(&step.who.0),
        left: cx.formula(&step.left),
        next: Arrow::default(),
    };
}

#[skip_serializing_none]
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WhenHarvested {
    #[schemars(transform = SchemaMark::Blank.with("anything"))]
    pub item: Option<ItemId>,
    #[schemars(extend("default" = false))]
    pub emptied: Option<bool>,
}

impl WhenHarvested {
    fn is_emptied(&self) -> bool {
        self.emptied.unwrap_or(false)
    }
}

impl TriggerDef for WhenHarvested {
    fn owners() -> &'static [RunnerKind] {
        &[RESOURCE_RUNNER]
    }

    fn hands(_owner: &ScriptOwner) -> Vec<Hands> {
        let [harvester, goods, how_many] = goods("harvester");
        vec![harvester.always(), goods.sometimes(), how_many.sometimes()]
    }

    fn event(&self, _owner: &ScriptOwner) -> Result<ScriptEvent, NoTrigger> {
        match (self.is_emptied(), self.item) {
            (false, item) => Ok(ScriptEvent::new(Extracted { item })),
            (true, None) => Ok(ScriptEvent::new(RanOut {})),
            (true, Some(_)) => Err(NoTrigger::Unmeant("item")),
        }
    }

    fn hands_so_far(stated: &Stated, _owner: &ScriptOwner) -> Vec<HandedOn> {
        let emptied = stated.read(field_name!(WhenHarvested, emptied));
        let [harvester, goods, how_many] = goods("harvester");
        if emptied.unwrap_or(false) {
            vec![harvester]
        } else {
            vec![harvester, goods, how_many]
        }
    }

    /// One that runs out was emptied of nothing to tell of.
    fn hands_it(&self, _name: &str) -> bool {
        !self.is_emptied()
    }
}

plain_words! {
    ResourcesWord {
        kind: Option<Named<PropDef>>,
        within: Box<NumberFormula>,
        from: Option<Box<SpotFormula>>,
    } gives Actors => |word, cx| Expr::query(Resources {
        resource: word.kind.as_ref().map(|kind| kind.lower(cx)),
        within: Box::new(cx.formula(&word.within)),
        from: crate::systems::roster::around_whom(cx, word.from.as_deref()),
    });
}
