//! What an item's page knows of its fields: what its category gives it, and what that rules out.

use std::sync::Arc;

use engine::systems::equipment::category::{EquipmentCategoryDef, HeldAs};
use engine::systems::item::{ItemDef, MATERIAL};
use engine::{field, field_name};
use serde_json::Value;

use crate::forms::{LentValue, PageTerms};
use crate::project::Project;

const CATEGORY: &str = field_name!(ItemDef, category);
/// What lasts for as long as the item is borne.
const LASTING: &str = field_name!(ItemDef, while_active);
/// The fields the page starts with.
const FIRST: &[&str] = &[
    field_name!(ItemDef, name),
    field_name!(ItemDef, icon),
    field_name!(ItemDef, art),
    CATEGORY,
    field_name!(ItemDef, rarity),
    ItemDef::LOOK,
    ItemDef::SOUNDS,
    field_name!(ItemDef, flavour),
];

pub(crate) fn terms_of(project: &Project, item: &Value) -> PageTerms {
    let mut terms = PageTerms {
        first: FIRST,
        ..PageTerms::default()
    };
    let money = item.pointer(field!(ItemDef, money)) == Some(&Value::Bool(true));
    if money {
        terms.hidden.insert(ItemDef::STACK);
    }
    let picked = item.pointer(field!(ItemDef, category));
    match picked.and_then(Value::as_str) {
        None => {
            terms.called.insert(LASTING, "While equipped or carried");
        }
        Some(MATERIAL) => {
            terms.called.insert(LASTING, "While carried");
            terms.barred.extend([
                ItemDef::GRIP,
                ItemDef::LOOKS,
                ItemDef::DAMAGE_TYPE,
                ItemDef::STANCE,
                ItemDef::SKILLS,
            ]);
        }
        Some(word) => {
            if let Ok(category) = project.read::<EquipmentCategoryDef>(word) {
                given_by(project, &category, &mut terms);
            }
        }
    }
    terms
}

fn given_by(project: &Project, category: &Arc<EquipmentCategoryDef>, terms: &mut PageTerms) {
    let reader = project.reader();
    let whose = &category.name;
    let none_of: &[&'static str] = match category.held {
        Some(HeldAs::Hand) => &[ItemDef::LOOKS],
        Some(HeldAs::Tool) => &[ItemDef::LOOKS, ItemDef::DAMAGE_TYPE],
        None => &[ItemDef::GRIP, ItemDef::STANCE, ItemDef::DAMAGE_TYPE],
    };
    terms.barred.extend(none_of);
    // Using what is worn or held puts it on.
    terms.barred.insert(field_name!(ItemDef, uses_skill));
    let mut lend = |field: &'static str, path: Option<&str>| {
        if let Some(path) = path {
            let lent = LentValue {
                value: Value::from(path),
                from: format!("its category, {whose}"),
            };
            terms.lent.insert(field, lent);
        }
    };
    lend(
        ItemDef::LOOK,
        category.look.and_then(|look| reader.path_of(look)),
    );
    lend(ItemDef::SOUNDS, reader.path_of(category.sounds));
    let mut begin = |field: &'static str, word: Option<&str>| {
        if let Some(word) = word {
            terms.begins.insert(format!("/{field}"), Value::from(word));
        }
    };
    let stance = category.stance.and_then(|stance| reader.path_of(stance));
    begin(ItemDef::STANCE, stance);
    let harm = category.damage_type.and_then(|harm| reader.path_of(harm));
    begin(ItemDef::DAMAGE_TYPE, harm);
    if !category.skills.is_empty() {
        let skills = category.skills.iter();
        let paths = skills.filter_map(|skill| reader.path_of(*skill));
        let begins = paths.map(Value::from).collect();
        let at = format!("/{}", ItemDef::SKILLS);
        terms.begins.insert(at, begins);
    }
}
