//! What the page of a recipe book knows of its fields.

use engine::core::content::word_for;
use engine::systems::crafting::{RecipeBookDef, RecipeId};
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
