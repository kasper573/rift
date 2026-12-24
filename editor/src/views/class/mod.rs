//! A class's page: its levels, its skill tree and the skills that teaches, drawn as parts of the
//! page beside the fields of its type.

mod levels;
pub(crate) mod tree;

pub(crate) use tree::out_of_place;

use engine::core::content::ContentFile;
use engine::systems::class::ClassDef;
use engine::systems::skill::SkillDef;
use engine::systems::stat::StatKind;
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use ui::egui::{self, Ui};
use ui::{controls, face, words};

use crate::app::Editor;
use crate::forms::{self, FormAction, FormChange, FormCx, PageTerms, name_of_thing};
use crate::project::Project;
use crate::row_form;
use crate::schema;
use crate::views::look;

pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_beside(editor, ui, ClassDef::TABLE, key);
    look::beside::<ClassDef>(editor, ui, key, |_, _, _| {});
}

pub(crate) fn terms_of(project: &Project, class: &Value, own_levels: bool) -> PageTerms {
    let mut terms = PageTerms {
        first: field_names!(
            ClassDef,
            name,
            icon,
            flavour,
            starting_items,
            starting_mana,
            skill_points,
            tree
        ),
        drawn: vec![
            (field_name!(ClassDef, skill_points), levels::show),
            (field_name!(ClassDef, tree), taught),
        ],
        ..PageTerms::default()
    };
    terms.hidden.extend(field_names!(ClassDef, stats, xp));
    if class.pointer(field!(ClassDef, backdrop)).is_none() {
        terms.hidden.insert(field_name!(ClassDef, backdrop_frame));
    }
    if let Ok(settings) = project.settings() {
        let full = settings.player.stats.clone().filled().get(StatKind::Mana);
        let at = field!(ClassDef, starting_mana).to_owned();
        terms.begins.insert(at, full.into());
    }
    if !own_levels {
        let (xp, points) = levels::begun(class);
        terms.offered.push(forms::OfferedField {
            name: field_name!(ClassDef, xp),
            fresh: xp,
            with: vec![(field_name!(ClassDef, skill_points), points)],
        });
    }
    terms
}

/// The skill tree, and under it the numbers of the skills it teaches.
fn taught(ui: &mut Ui, cx: &mut FormCx, class: &mut Map<String, Value>) -> FormChange {
    let changed = tree::show(ui, cx, class);
    let nodes = class.get(field_name!(ClassDef, tree));
    let nodes = nodes.and_then(Value::as_array).into_iter().flatten();
    let at = field!(engine::systems::class::SkillNode, skill);
    let skills: Vec<String> = nodes
        .filter_map(|node| Some(node.pointer(at)?.as_str()?.to_owned()))
        .collect();
    ui.add_space(8.0);
    forms::headed(ui, cx, "Skills it teaches");
    if skills.is_empty() {
        ui.label(face::small_faint("None yet"));
        return changed;
    }
    numbers(ui, cx, &skills);
    let names: Vec<String> = skills
        .iter()
        .map(|path| name_of_thing(cx.project, path))
        .collect();
    if controls::link(ui, "Change them in the table of skills").clicked() {
        cx.actions.push(FormAction::OpenThoseWith {
            table: SkillDef::TABLE,
            pointer: None,
            values: names,
        });
    }
    ui.add_space(6.0);
    changed
}

/// What each of `skills` costs and does, rank by rank, a row each.
fn numbers(ui: &mut Ui, cx: &mut FormCx, skills: &[String]) {
    let root = cx.shapes.shape_of(SkillDef::TABLE);
    let columns = [
        field!(SkillDef, points),
        field!(SkillDef, power),
        field!(SkillDef, mana),
        field!(SkillDef, cooldown),
    ];
    egui::Grid::new(ui.id().with("skills taught"))
        .num_columns(columns.len() + 1)
        .spacing([22.0, 5.0])
        .show(ui, |ui| {
            ui.label(face::small_faint("Name"));
            for at in columns {
                let field = schema::property(root, &at[1..]);
                ui.label(face::small_faint(schema::label(&at[1..], field)));
            }
            ui.end_row();
            for path in skills {
                let name = name_of_thing(cx.project, path);
                if controls::link(ui, &name).clicked() {
                    cx.actions.push(FormAction::OpenRow {
                        table: SkillDef::TABLE.to_owned(),
                        key: path.clone(),
                    });
                }
                let laid = cx.project.laid_json(path);
                for at in columns {
                    let said = laid.as_ref().and_then(|laid| laid.pointer(at));
                    ui.label(face::small(by_rank(said)));
                }
                ui.end_row();
            }
        });
}

/// A number at each rank in its order, or the one it is at all of them.
fn by_rank(told: Option<&Value>) -> String {
    match told {
        None | Some(Value::Null) => "—".to_owned(),
        Some(Value::Array(each)) => {
            let each: Vec<String> = each.iter().map(plainly).collect();
            each.join(" · ")
        }
        Some(all) => plainly(all),
    }
}

fn plainly(number: &Value) -> String {
    number.as_f64().map_or_else(String::new, words::figure)
}
