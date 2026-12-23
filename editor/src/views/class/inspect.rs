use std::collections::BTreeMap;
use ui::controls;
use ui::drag;
use ui::egui;
use ui::face;
use ui::form;
use ui::menu;
use ui::paint;
use ui::panel;
use ui::sheet;
use ui::theme;

use engine::core::content::{ContentFile, FolderReader};
use engine::core::script::Expr;
use engine::field;
use engine::systems::class::{ClassDef, LearnedFirst, NodeKey, SkillNode, SkillTree};
use engine::systems::skill::{Rank, SkillDef, SkillId};
use ui::egui::{Sense, Stroke, Ui, Vec2};

use super::tree::{self, CarriedNode, NodeSkill};
use super::{edit, node_of, select_node};
use crate::app::Editor;
use crate::forms::{self, FormChange, FormCx};
use crate::picker;
use crate::project::RowSelection;
use crate::tabs::shown_path;
use ui::input::NumberField;

const DROP_HEIGHT: f32 = 30.0;

pub fn show(editor: &mut Editor, ui: &mut Ui, selection: &RowSelection) {
    let Some(node) = node_of(selection).map(NodeKey::from) else {
        return;
    };
    let key = selection.keys[0].clone();
    let Some(Ok(read)) = editor.read::<ClassDef>(&key) else {
        return;
    };
    let (Some(project), Some(reader)) = (&editor.project, editor.reader()) else {
        return;
    };
    let tree = read.tree.clone();
    let Some(mut held) = tree.node(node.as_str()).cloned() else {
        ui.label(theme::muted(format!("node {node} is gone")));
        return;
    };
    let skills = tree::node_skills(project, &tree);
    let level_count = read.xp.len().max(1) as u32;
    let shapes = editor.shapes;
    let mut changed = FormChange::default();
    let mut removed = false;
    editor.with_form(
        ClassDef::TABLE,
        Some(&key),
        shapes.shape_of(ClassDef::TABLE),
        |cx| {
            egui::ScrollArea::vertical()
                .id_salt(("class-node", &key, &node))
                .show(ui, |ui| {
                    ui.label(
                        face::mono(format!("{} › node {node}", shown_path(&key)))
                            .color(theme::CODE)
                            .size(12.0),
                    );
                    ui.add_space(6.0);
                    let path = format!("{}{node}", super::TREE_PART);
                    changed |= fields(ui, cx, &reader, &mut held, &path);
                    sheet::section(ui, "access requirements");
                    let around = Around {
                        tree: &tree,
                        skills: &skills,
                        node: &node,
                        level_count,
                    };
                    changed |= requirements(ui, cx, &around, &mut held, &path);
                    ui.add_space(10.0);
                    if controls::danger(ui, "Remove node").clicked() {
                        removed = true;
                    }
                });
        },
    );
    let mut class = (*read).clone();
    if removed {
        tree::remove_node(&mut class.tree, &node);
        editor.write_content_as(edit(&key, "Remove node"), &key, &class);
        select_node(editor, &key, None);
    } else if changed.is_some() {
        if let Some(kept) = class.tree.0.iter_mut().find(|kept| kept.key == node) {
            *kept = held;
        }
        editor.write_content_as(edit(&key, "Edit node").merging(), &key, &class);
    }
}

/// What the requirements of `node` are picked among.
struct Around<'a> {
    tree: &'a SkillTree,
    skills: &'a BTreeMap<NodeKey, NodeSkill>,
    node: &'a NodeKey,
    level_count: u32,
}

impl Around<'_> {
    /// The skills of the tree the node may still ask for beside `after`: those that don't lead to
    /// it themselves.
    fn requirable(&self, after: &[LearnedFirst]) -> impl Iterator<Item = SkillId> + use<'_> {
        let own = self.tree.node(self.node.as_str()).map(|node| node.skill);
        let asked: Vec<SkillId> = after.iter().map(|first| first.skill).collect();
        self.tree
            .0
            .iter()
            .map(|node| node.skill)
            .filter(move |skill| {
                own.is_some_and(|own| own != *skill && !self.tree.depends_on(*skill, own))
                    && !asked.contains(skill)
            })
    }
}

fn fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    reader: &FolderReader,
    node: &mut SkillNode,
    path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    form::kv(ui, "skill", |ui| {
        let mut skill = reader.path_of(node.skill).unwrap_or_default().to_owned();
        let skill_path = format!("{path}{}", field!(SkillNode, skill));
        if picker::row(ui, cx, SkillDef::TABLE, &mut skill, &skill_path)
            && let Some(picked) = reader.id_of::<SkillDef>(&skill)
        {
            node.skill = picked;
            changed = FormChange::at(path);
        }
    });
    for (axis, at) in ["column", "row"].into_iter().zip(&mut node.at.0) {
        form::kv(ui, axis, |ui| {
            if NumberField::new(at).show(ui) {
                changed = FormChange::at(path);
            }
        });
    }
    changed
}

fn requirements(
    ui: &mut Ui,
    cx: &mut FormCx,
    around: &Around,
    held: &mut SkillNode,
    node_path: &str,
) -> FormChange {
    let mut changed = learned_first(ui, cx, around, &mut held.after, node_path);
    let path = format!("{node_path}{}", field!(SkillNode, level));
    let of = format!("of {}", around.level_count);
    let mut remove = false;
    if let Some(level) = &mut held.level {
        requirement(ui, "Level", &mut remove, |ui| {
            form::kv(ui, "level", |ui| {
                let field = NumberField::new(level).range(1..=around.level_count);
                if field.unit(&of).show(ui) {
                    changed = FormChange::at(&path);
                }
            });
        });
    }
    if remove {
        held.level = None;
        changed = FormChange::at(&path);
    }
    let path = format!("{node_path}{}", field!(SkillNode, requires));
    let mut remove = false;
    if let Some(condition) = &mut held.requires {
        requirement(ui, "Condition", &mut remove, |ui| {
            changed |= forms::of_type(ui, cx, condition, &path);
        });
    }
    if remove {
        held.requires = None;
        changed = FormChange::at(&path);
    }
    if held.after.is_empty() && held.level.is_none() && held.requires.is_none() {
        ui.label(theme::faint("a root: available from the start").size(12.5));
    }
    ui.add_space(4.0);
    menu::button(ui, "+ add requirement", |ui| {
        let first = around.requirable(&held.after).next();
        let skill = controls::button_if(ui, first.is_some(), "Skill")
            .on_disabled_hover_text("No other skill of the tree can be required here");
        if skill.clicked()
            && let Some(skill) = first
        {
            held.after.push(LearnedFirst {
                skill,
                rank: Rank::FIRST,
            });
            changed = FormChange::at(node_path);
            ui.close();
        }
        if controls::button_if(ui, held.level.is_none(), "Level").clicked() {
            held.level = Some(2);
            changed = FormChange::at(node_path);
            ui.close();
        }
        if controls::button_if(ui, held.requires.is_none(), "Condition").clicked() {
            held.requires = Some(Expr::Bool(true));
            changed = FormChange::at(node_path);
            ui.close();
        }
    });
    if let Some(dropped) = drop_slot(ui) {
        let node = around.node;
        let carried = around.tree.node(dropped.as_str()).map(|node| node.skill);
        match carried {
            Some(_) if dropped == *node => {
                cx.state.status = vec!["a node can't require itself".to_owned()];
            }
            Some(skill) if held.after.iter().any(|first| first.skill == skill) => {
                cx.state.status = vec![format!("{dropped} is already required")];
            }
            Some(skill) if around.tree.depends_on(skill, held.skill) => {
                cx.state.status = vec![format!("{dropped} already needs {node}")];
            }
            Some(skill) => {
                held.after.push(LearnedFirst {
                    skill,
                    rank: Rank::FIRST,
                });
                changed = FormChange::at(node_path);
            }
            None => {}
        }
    }
    changed
}

/// The skills that must be learned before the node's.
fn learned_first(
    ui: &mut Ui,
    cx: &mut FormCx,
    around: &Around,
    after: &mut Vec<LearnedFirst>,
    node_path: &str,
) -> FormChange {
    let mut changed = FormChange::default();
    let path = format!("{node_path}{}", field!(SkillNode, after));
    let reader = cx.project.reader();
    let name = |skill: SkillId| shown_path(reader.path_of(skill).unwrap_or_default()).to_owned();
    let mut remove = None;
    let open: Vec<SkillId> = around.requirable(after).collect();
    for (index, first) in after.iter_mut().enumerate() {
        let mut gone = false;
        requirement(ui, "Skill", &mut gone, |ui| {
            form::kv(ui, "skill", |ui| {
                controls::combo(("requirement-node", index))
                    .width(ui.available_width() - 8.0)
                    .selected_text(face::mono(name(first.skill)).size(13.0))
                    .show_ui(ui, |ui| {
                        for &other in &open {
                            if ui.selectable_label(false, name(other)).clicked() {
                                first.skill = other;
                                changed = FormChange::at(&path);
                            }
                        }
                    });
            });
            let node = around.tree.node_of(first.skill);
            let ranks = node
                .and_then(|node| around.skills.get(&node.key))
                .map_or(1, NodeSkill::ranks);
            form::kv(ui, "rank", |ui| {
                let mut draft = first.rank.0.min(ranks);
                let of = format!("of {ranks}");
                NumberField::new(&mut draft)
                    .range(1..=ranks)
                    .unit(&of)
                    .show(ui);
                if draft != first.rank.0 {
                    first.rank = Rank(draft);
                    changed = FormChange::at(&path);
                }
            });
        });
        if gone {
            remove = Some(index);
        }
    }
    if let Some(index) = remove {
        after.remove(index);
        changed = FormChange::at(&path);
    }
    changed
}

/// A tile of one requirement, which can be taken off.
fn requirement(ui: &mut Ui, title: &str, remove: &mut bool, body: impl FnOnce(&mut Ui)) {
    panel::tile_across(ui, false, |ui| {
        ui.horizontal(|ui| {
            ui.label(theme::strong(title));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                *remove = controls::remove(ui, "Remove")
                    .on_hover_text("Remove this requirement")
                    .clicked();
            });
        });
        body(ui);
    });
    ui.add_space(4.0);
}

/// While a node is carried from the canvas, a slot to drop it on; the node let go of over it.
fn drop_slot(ui: &mut Ui) -> Option<NodeKey> {
    let carried = drag::carried::<CarriedNode>(ui.ctx())?;
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), DROP_HEIGHT), Sense::hover());
    let lit = response.contains_pointer();
    paint::dashed_rect(
        ui.painter(),
        rect,
        Stroke::new(1.0, if lit { theme::ACCENT } else { theme::BORDER }),
        5.0,
        3.0,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        format!("drop to require {} at rank 1", carried.0),
        egui::FontId::proportional(12.5),
        if lit { theme::TEXT } else { theme::MUTED },
    );
    drag::dropped::<CarriedNode>(&response).map(|dropped| dropped.0)
}
