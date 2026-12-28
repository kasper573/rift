//! What a thing does with recipes, and what it asks of them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::query::MastersRecipe;
use super::{
    CraftSource, ItemCrafted, MasterRecipe, OpenCrafting, RECIPE_BOOK_RUNNER, RecipeBookDef,
    RecipeBookId, RecipeId, RecipeKey,
};
use crate::core::content::{GameText, SchemaMark};
use crate::core::script::formula::asking_words;
use crate::core::script::steps::{plain_steps, triggers};
use crate::core::script::{
    Arrow, Expr, HandedOn, Says, ScriptEvent, StepGroup, Vocabulary, Who, WhoAnywhere, WordForm,
    WordSays,
};
use crate::systems::dialogue::text::ScriptText;
use crate::systems::item::ItemId;
use crate::systems::item::steps::goods;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<TeachRecipeStep>(
            "teach_recipe",
            StepGroup::Goods,
            Says::new(
                "Teach a recipe",
                "Someone knows the recipe from then on.",
                "*teach {who}* {recipe} of {book}",
            ),
        )
        .step::<OpenCraftingStep>(
            "open_crafting",
            StepGroup::Open,
            Says::new(
                "Open crafting",
                "Opens a window of recipes to make.",
                "*open crafting* {title} for *{who}*",
            ),
        )
        .trigger::<WhenCrafted>(
            "when_crafted",
            Says::new(
                "When crafted",
                "Something of the book is made.",
                "When crafted< · {item}>",
            ),
        )
        .word::<KnowsRecipeWord>(
            "knows_recipe",
            WordSays::new(
                WordForm::call(&["book", "recipe"]),
                "Whether someone knows a recipe",
            ),
        )
        .takes::<RecipeBookDef>("recipe_book");
}

/// A book whose recipes can be made: all of them, or those of some items.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenedBook {
    pub book: RecipeBookId,
    #[schemars(transform = SchemaMark::Blank.with("every recipe"))]
    pub items: Option<Vec<ItemId>>,
}

plain_steps! {
    TeachRecipeStep {
        book: RecipeBookId,
        recipe: RecipeId,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: WhoAnywhere,
    }
        => |step, cx| MasterRecipe {
            who: cx.whom(&step.who),
            recipe: RecipeKey { book: step.book, recipe: step.recipe.clone() },
            next: Arrow::default(),
        };
    OpenCraftingStep {
        title: GameText,
        text: Option<ScriptText>,
        books: Vec<OpenedBook>,
        #[schemars(transform = SchemaMark::Lacked.with("someone"))]
        who: Who,
    } => |step, cx| {
        let from = step.books.iter().map(|opened| match &opened.items {
            None => CraftSource::Book { book: opened.book },
            Some(items) => CraftSource::Subset { book: opened.book, items: items.clone() },
        });
        OpenCrafting {
            who: cx.whom(&step.who),
            title: step.title.clone(),
            text: step.text.as_ref().map(|text| text.lowered(cx)),
            from: from.collect(),
            closed: Arrow::default(),
        }
    };
}

triggers! {
    WhenCrafted {
        #[schemars(transform = SchemaMark::Blank.with("anything"))]
        item: Option<ItemId>,
    }
        of &[RECIPE_BOOK_RUNNER],
        answers |held, _owner| Ok(ScriptEvent::new(ItemCrafted { item: held.item })),
        hands on |_owner| goods("crafter").map(HandedOn::always).into();
}

asking_words! {
    KnowsRecipeWord { book: RecipeBookId, recipe: RecipeId } gives Boolean => |word, _cx, of| {
        Expr::query(MastersRecipe {
            of,
            recipe: RecipeKey { book: word.book, recipe: word.recipe.clone() },
        })
    };
}
