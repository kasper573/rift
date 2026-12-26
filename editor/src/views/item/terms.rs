//! What an item's page knows of its fields: what its category gives it, and what that rules out.

use std::sync::Arc;

use engine::core::content::ContentFile;
use engine::systems::actor::stance::StanceRow;
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::equipment::category::{EquipmentCategoryDef, HeldAs};
use engine::systems::item::{ItemDef, MATERIAL};
use engine::systems::resource::work::WorkDef;
use engine::systems::skill::SkillDef;
use engine::{field, field_name};
use serde_json::Value;
use ui::words;

use crate::forms::{FieldLead, LentValue, PageTerms, name_in};
use crate::names::in_words;
use crate::project::Project;

const CATEGORY: &str = field_name!(ItemDef, category);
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
/// The most categories named under a category not picked yet.
const NAMED: usize = 2;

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
            terms.said.insert(CATEGORY, what_there_is(project));
        }
        Some(MATERIAL) => {
            let why = "only for what is worn or held";
            for field in [
                ItemDef::GRIP,
                ItemDef::LOOKS,
                ItemDef::DAMAGE_TYPE,
                ItemDef::STANCE,
                ItemDef::SKILLS,
            ] {
                terms.barred.insert(field, why.to_owned());
            }
            let said = "Neither worn nor held: it is carried, and used from the bag";
            terms.said.insert(CATEGORY, said.to_owned());
            terms.leads.insert(CATEGORY, others(project, MATERIAL));
        }
        Some(word) => {
            if let Ok(category) = project.read::<EquipmentCategoryDef>(word) {
                given_by(project, &category, &mut terms);
            }
            terms.leads.insert(CATEGORY, others(project, word));
        }
    }
    terms
}

fn given_by(project: &Project, category: &Arc<EquipmentCategoryDef>, terms: &mut PageTerms) {
    let reader = project.reader();
    let whose = &category.name;
    terms.said.insert(CATEGORY, brings(project, category));
    let mut bar = |fields: &[&'static str], why: &str| {
        for field in fields {
            terms.barred.insert(field, why.to_owned());
        }
    };
    let put_on = "using what is worn or held puts it on";
    match category.held {
        Some(HeldAs::Hand) => bar(&[ItemDef::LOOKS], "only for what is worn"),
        Some(HeldAs::Tool) => {
            bar(&[ItemDef::LOOKS], "only for what is worn");
            bar(&[ItemDef::DAMAGE_TYPE], "only for what is held in a hand");
        }
        None => bar(
            &[ItemDef::GRIP, ItemDef::STANCE, ItemDef::DAMAGE_TYPE],
            "only for what is held",
        ),
    }
    bar(&[field_name!(ItemDef, uses_skill)], put_on);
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
    // What the menu says holds is what the item is given of its own, to be changed from there.
    let mut begin = |field: &'static str, table: &str, word: Option<&str>| {
        if let Some(word) = word {
            let name = name_in(project, table, word).to_lowercase();
            terms.holds.insert(field, format!("{name}, from {whose}"));
            terms.begins.insert(format!("/{field}"), Value::from(word));
        }
    };
    let stance = category.stance.and_then(|stance| reader.path_of(stance));
    begin(ItemDef::STANCE, StanceRow::TABLE, stance);
    let harm = category.damage_type.and_then(|harm| reader.path_of(harm));
    begin(ItemDef::DAMAGE_TYPE, DamageTypeDef::TABLE, harm);
    let taught = taught(project, category);
    if !taught.is_empty() {
        let holds = format!("{taught}, from {whose}");
        terms.holds.insert(ItemDef::SKILLS, holds);
        let skills = category.skills.iter();
        let paths = skills.filter_map(|skill| reader.path_of(*skill));
        let begins = paths.map(Value::from).collect();
        let at = format!("/{}", ItemDef::SKILLS);
        terms.begins.insert(at, begins);
    }
}

/// What every item of `category` has from it, in a line.
fn brings(project: &Project, category: &EquipmentCategoryDef) -> String {
    let reader = project.reader();
    let worn = match (category.held, &category.slot) {
        (Some(HeldAs::Hand), _) => "Held in a hand".to_owned(),
        (Some(HeldAs::Tool), _) => "Held as a tool".to_owned(),
        (None, Some(slot)) => format!("Worn on the {}", in_words(&slot.0).to_lowercase()),
        (None, None) => "Neither held nor worn yet".to_owned(),
    };
    let stance = category.stance.and_then(|stance| reader.path_of(stance));
    let work = category.work.and_then(|work| reader.path_of(work));
    let harm = category.damage_type.and_then(|harm| reader.path_of(harm));
    let taught = taught(project, category);
    let parts = [
        Some(worn),
        stance.map(|path| {
            format!(
                "{} stance",
                name_in(project, StanceRow::TABLE, path).to_lowercase()
            )
        }),
        work.map(|word| {
            format!(
                "does {}",
                name_in(project, WorkDef::TABLE, word).to_lowercase()
            )
        }),
        (!taught.is_empty()).then(|| format!("teaches {taught}")),
        harm.map(|word| {
            let harm = name_in(project, DamageTypeDef::TABLE, word);
            format!("deals {} damage", harm.to_lowercase())
        }),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

fn taught(project: &Project, category: &EquipmentCategoryDef) -> String {
    let reader = project.reader();
    let skills = category
        .skills
        .iter()
        .filter_map(|skill| reader.path_of(*skill));
    let names: Vec<String> = skills
        .map(|path| name_in(project, SkillDef::TABLE, path))
        .collect();
    names.join(", ")
}

/// The categories there are to pick, and what picking one decides.
fn what_there_is(project: &Project) -> String {
    let mut names: Vec<String> = project
        .names_of(EquipmentCategoryDef::TABLE)
        .iter()
        .map(|word| name_in(project, EquipmentCategoryDef::TABLE, word))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    let mut listed = vec!["Not worn or held".to_owned()];
    match names.len() {
        count if count > NAMED + 1 => {
            let last = names.pop().unwrap_or_default();
            listed.extend(names.into_iter().take(NAMED));
            listed.extend(["…".to_owned(), last]);
        }
        _ => listed.extend(names),
    }
    let listed = listed.join(" · ");
    format!("{listed}. This decides where it is worn, how it is held and what it teaches.")
}

/// The items of the category that goes by `word`.
fn others(project: &Project, word: &str) -> FieldLead {
    let named = match word {
        MATERIAL => "Not worn or held".to_owned(),
        word => name_in(project, EquipmentCategoryDef::TABLE, word),
    };
    let paths = project.files.paths_of(ItemDef::TABLE).into_iter();
    let of_it = paths.filter(|path| {
        let laid = project.laid_json(path);
        laid.is_some_and(|item| {
            item.pointer(field!(ItemDef, category))
                .and_then(Value::as_str)
                == Some(word)
        })
    });
    let count = of_it.count();
    FieldLead {
        words: format!("Used by {}", words::counted(count, "item")),
        table: ItemDef::TABLE,
        pointer: Some(field!(ItemDef, category)),
        values: vec![named],
    }
}
