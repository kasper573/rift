//! What the page of a recipe book knows of its fields.

use engine::core::content::{name_of, word_for};
use engine::core::units::{Percent, Seconds};
use engine::systems::crafting::{Recipe, RecipeBookDef, RecipeId};
use engine::systems::item::{ItemId, ItemStack};
use engine::{field, field_names};
use serde_json::Value;

use crate::forms::PageTerms;
use crate::project::Project;

pub(crate) fn terms_of() -> PageTerms {
    PageTerms {
        first: field_names!(RecipeBookDef, recipes),
        tucked: field_names!(RecipeBookDef, work, mark),
        settles: Some(tell_apart),
        ..PageTerms::default()
    }
}

/// Gives each recipe that goes by the name of one before it a name of its own, which saves and
/// masteries know it by: two that make the same item go by that item's.
fn tell_apart(project: &Project, value: &mut Value) {
    let reader = project.reader();
    let Ok(mut book) = reader.row_from_json::<RecipeBookDef>(value) else {
        return;
    };
    let mut taken: Vec<String> = Vec::new();
    let mut renamed = false;
    for recipe in &mut book.recipes {
        if taken.contains(&recipe.key.0) {
            recipe.key = RecipeId(word_for(&recipe.key.0, &taken));
            renamed = true;
        }
        taken.push(recipe.key.0.clone());
    }
    if let Some(held) = value.pointer_mut(field!(RecipeBookDef, recipes))
        && renamed
        && let Ok(recipes) = reader.to_json(&book.recipes)
    {
        *held = recipes;
    }
}

/// How long a craft of a recipe takes until its page says.
const FRESH_TAKES: Seconds = Seconds(1.0);

/// Adds to `book` a recipe making one `made`, the item at `makes`, from one `taken`.
pub(crate) fn push_recipe(book: &mut RecipeBookDef, makes: &str, made: ItemId, taken: ItemId) {
    let name = made.made_as().unwrap_or_else(|| name_of(makes).to_owned());
    let recipe = Recipe {
        key: RecipeId(name),
        makes: vec![ItemStack::new(made, 1)],
        from: vec![ItemStack::new(taken, 1)],
        takes: FRESH_TAKES,
        work: None,
        chance: Percent::WHOLE,
        mastery: false,
    };
    take_in(book, recipe);
}

/// Adds `recipe` to `book`, by its key where no other recipe has it.
pub(crate) fn take_in(book: &mut RecipeBookDef, mut recipe: Recipe) {
    let taken: Vec<String> = (book.recipes.iter())
        .map(|recipe| recipe.key.0.clone())
        .collect();
    if taken.contains(&recipe.key.0) {
        recipe.key = RecipeId(word_for(&recipe.key.0, &taken));
    }
    book.recipes.push(recipe);
}
