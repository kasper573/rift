//! What a thing does with recipes, and what it asks of them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_with::skip_serializing_none;

use super::query::MastersRecipe;
use super::{
    CraftSource, ItemCrafted, MasterRecipe, OpenCrafting, RECIPE_BOOK_RUNNER, RecipeBookDef,
    RecipeBookId, RecipeId, RecipeKey,
};
use crate::core::script::formula::asking_words;
use crate::core::script::steps::{headings, plain_steps};
use crate::core::script::{Arrow, Expr, Them, Vocabulary, Who, WhoAnywhere};
use crate::systems::area::steps::only;
use crate::systems::dialogue::text::ScriptText;
use crate::systems::item::ItemId;

pub fn scripting(vocabulary: &mut Vocabulary) {
    vocabulary
        .step::<TeachRecipeStep>("teach_recipe")
        .step::<OpenCraftingStep>("open_crafting")
        .trigger::<WhenCrafted>("when_crafted")
        .word::<KnowsRecipeWord>("knows_recipe")
        .takes::<RecipeBookDef>("recipe_book");
}

/// A book whose recipes can be made: all of them, or those of some items.
#[skip_serializing_none]
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenedBook {
    pub book: RecipeBookId,
    pub items: Option<Vec<ItemId>>,
}

plain_steps! {
    TeachRecipeStep { book: RecipeBookId, recipe: RecipeId, who: Option<WhoAnywhere> } falls on Them
        => |step, cx| MasterRecipe {
            who: cx.who(&step.who),
            recipe: RecipeKey { book: step.book, recipe: step.recipe.clone() },
            next: Arrow::default(),
        };
    OpenCraftingStep {
        title: String,
        text: Option<ScriptText>,
        books: Vec<OpenedBook>,
        who: Option<Who>,
    } falls on Them => |step, cx| {
        let from = step.books.iter().map(|opened| match &opened.items {
            None => CraftSource::Book { book: opened.book },
            Some(items) => CraftSource::Subset { book: opened.book, items: items.clone() },
        });
        OpenCrafting {
            who: cx.who(&step.who),
            title: step.title.clone(),
            text: step.text.as_ref().map(|text| text.lowered(cx)),
            from: from.collect(),
            closed: Arrow::default(),
        }
    };
}

headings! {
    WhenCrafted { item: Option<ItemId> }
        them |_owner| Them::Subject;
        answers |held, at| only(at.owner, &[RECIPE_BOOK_RUNNER], ItemCrafted { item: held.item });
}

asking_words! {
    KnowsRecipeWord { book: RecipeBookId, recipe: RecipeId } gives Boolean => |word, _cx, of| {
        Expr::query(MastersRecipe {
            of,
            recipe: RecipeKey { book: word.book, recipe: word.recipe.clone() },
        })
    };
}
