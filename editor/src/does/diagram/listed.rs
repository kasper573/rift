//! The list a node of a script is picked from: every kind the thing can have under the heading of
//! its group, and what a wire can lead to of the nodes there are.

use std::collections::BTreeMap;

use engine::core::script::{ScriptOwner, StepGroup, Vocabulary};

use strum::VariantArray;
use ui::diagram::DiagramPicked;
use ui::egui::{Id, Rect, Ui};
use ui::face::TextRole;
use ui::{draft, form, ink, input, menu};

use super::super::following::ScriptOf;
use super::super::row;
use super::super::script::{PageScript, facts_of};
use super::node::NodeSaid;
use super::{SCRIPT, ScriptView};
use crate::forms::FormCx;
use crate::keymap::EditorKey;
use crate::shown::{self, ShownPicker, ShownPickerRow};

/// What was picked in the list.
pub(super) enum NodePicked {
    /// A node of the kind written with the word.
    New(&'static str),
    /// The node at the key.
    There(String),
}

struct Entry {
    group: &'static str,
    name: String,
    means: &'static str,
    gives: NodePicked,
}

const TRIGGERS: &str = "Triggers";
const THERE: &str = "In this script";
const WIDTH: f32 = 260.0;
const TALL: f32 = 380.0;

/// Draws the list while one is asked for, of the script of the thing at `path` of the page: what was
/// picked in it.
pub(super) fn show(
    ui: &Ui,
    cx: &FormCx,
    (of, path): (&ScriptOf, &str),
    (script, said): (&PageScript, &[NodeSaid]),
    view: &mut ScriptView,
) -> Option<NodePicked> {
    let adding = view.adding.as_ref()?;
    let entries = entries(cx, (of, path), (script, said), adding.from.is_some());
    let id = ui.id().with("list of nodes");
    let mut open = true;
    let picked = menu::at(
        ui.ctx(),
        id,
        ui.layer_id(),
        adding.screen,
        &mut open,
        |ui| {
            ui.set_width(WIDTH);
            list(ui, id, entries)
        },
    );
    let picked = picked.flatten();
    if picked.is_none() && !open {
        view.adding = None;
        if let DiagramPicked::Nodes(nodes) = &view.picked
            && let Some(node) = nodes.first()
        {
            view.view.go_to(node.clone());
        }
    }
    picked
}

fn entries(
    cx: &FormCx,
    (of, path): (&ScriptOf, &str),
    (script, said): (&PageScript, &[NodeSaid]),
    wired: bool,
) -> Vec<Entry> {
    let known = Vocabulary::get();
    let facts = cx.holds(path, |thing| facts_of(of.table, thing));
    let facts = facts.unwrap_or_default();
    let inputs = BTreeMap::new();
    let owner = cx
        .content
        .as_ref()
        .zip(of.owner)
        .map(|(content, kind)| ScriptOwner {
            content,
            kind,
            facts: &facts,
            inputs: &inputs,
        });
    let mut entries = Vec::new();
    let mut offer = |group: &'static str, word: &'static str| {
        if let Some(says) = row::says(word) {
            entries.push(Entry {
                group,
                name: says.name.to_owned(),
                means: says.means,
                gives: NodePicked::New(word),
            });
        }
    };
    if !wired {
        let mut words: Vec<_> = known.trigger_names().collect();
        words.retain(|word| match &owner {
            Some(owner) => known.trigger_is_for(word, owner),
            None => true,
        });
        words.into_iter().for_each(|word| offer(TRIGGERS, word));
    }
    for group in StepGroup::VARIANTS {
        let mut words: Vec<_> = known.step_names().collect();
        words.retain(|word| {
            known.step_group(word) == *group
                && owner
                    .as_ref()
                    .is_none_or(|owner| known.step_is_for(word, owner))
        });
        words
            .into_iter()
            .for_each(|word| offer(group.title(), word));
    }
    if wired {
        let steps = said.iter().filter(|said| {
            let node = script.node(&said.key);
            node.is_some_and(|node| !node.is_trigger)
        });
        entries.extend(steps.map(|said| Entry {
            group: THERE,
            name: said.called().to_owned(),
            means: "",
            gives: NodePicked::There(said.key.clone()),
        }));
    }
    entries
}

/// The open list, narrowed by what is typed in it: what was picked.
fn list(ui: &mut Ui, id: Id, entries: Vec<Entry>) -> Option<NodePicked> {
    let (search_id, lit_id) = (id.with("typed"), id.with("lit"));
    if menu::opened_afresh(ui, id) {
        draft::clear_draft(ui, search_id);
        ui.data_mut(|data| data.remove_temp::<usize>(lit_id));
    }
    let mut typed = draft::draft_of(ui, search_id).unwrap_or_default();
    let search = menu::search_box(ui, &mut typed, "Find a node");
    input::default_focus(ui, &search);
    if search.changed() {
        draft::set_draft(ui, search_id, &typed);
        ui.data_mut(|data| data.remove_temp::<usize>(lit_id));
    }
    let needle = typed.trim().to_lowercase();
    // What does as is typed is found too, by those of whose names none has that in it.
    let mut found: Vec<Entry> = Vec::new();
    let named = |entry: &Entry| entry.name.to_lowercase().contains(&needle);
    let by_name = entries.iter().any(named);
    for entry in entries {
        let fits = named(&entry) || !by_name && entry.means.to_lowercase().contains(&needle);
        if fits {
            found.push(entry);
        }
    }
    let was = ui.data(|data| data.get_temp::<usize>(lit_id));
    let was = was.unwrap_or_else(|| nearest(&found, &needle));
    let mut lit = was.min(found.len().saturating_sub(1));
    let (up, down) = ui.input(|input| {
        let way = EditorKey::Move.arrow(input);
        (way == Some([0, -1]), way == Some([0, 1]))
    });
    if up {
        lit = lit.saturating_sub(1);
    }
    if down {
        lit = (lit + 1).min(found.len().saturating_sub(1));
    }
    if up || down {
        ui.data_mut(|data| data.insert_temp(lit_id, lit));
    }
    let entered = ui.input(|input| EditorKey::Confirm.pressed(input));
    let mut picked = entered.then_some(lit);
    let mut rows = Vec::new();
    menu::list(TALL).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut under = "";
        for (index, entry) in found.iter().enumerate() {
            if entry.group != under {
                under = entry.group;
                ui.add_space(5.0);
                let heading = TextRole::Band.widget_text(entry.group, ink::RUBRIC);
                ui.add(ui::egui::Label::new(heading).selectable(false));
            }
            let row = menu::line(ui, &entry.name, "", index == lit);
            let row = if entry.means.is_empty() {
                row
            } else {
                row.on_hover_text(entry.means)
            };
            if (up || down || search.changed()) && index == lit {
                row.scroll_to_me(None);
            }
            if row.clicked() {
                picked = Some(index);
            }
            rows.push(row.rect.intersect(ui.clip_rect()));
        }
        if found.is_empty() {
            form::hint(ui, "No node is called that");
        }
    });
    tell(ui, (&typed, search.rect), &found, &rows, lit);
    let picked = picked.filter(|picked| *picked < found.len())?;
    ui.close();
    Some(found.swap_remove(picked).gives)
}

/// Which of `found` is called the most as `typed`: so, else beginning so, else the first.
fn nearest(found: &[Entry], typed: &str) -> usize {
    let far = |entry: &Entry| {
        let name = entry.name.to_lowercase();
        (name != typed, !name.starts_with(typed))
    };
    let nearest = found.iter().enumerate().min_by_key(|(_, entry)| far(entry));
    nearest.map_or(0, |(index, _)| index)
}

fn tell(ui: &Ui, (typed, search): (&str, Rect), found: &[Entry], rows: &[Rect], lit: usize) {
    if !shown::probed(ui.ctx()) {
        return;
    }
    let mut groups: Vec<(String, usize)> = Vec::new();
    for entry in found {
        match groups.last_mut().filter(|(group, _)| group == entry.group) {
            Some((_, count)) => *count += 1,
            None => groups.push((entry.group.to_owned(), 1)),
        }
    }
    let shown = found.iter().zip(rows).enumerate();
    let shown = shown.filter(|(_, (_, rect))| rect.is_positive());
    shown::picker(
        ui.ctx(),
        ShownPicker {
            pointer: SCRIPT.to_owned(),
            rect: ui.min_rect(),
            search,
            typed: typed.to_owned(),
            new: None,
            groups,
            rows: shown
                .map(|(index, (entry, rect))| ShownPickerRow {
                    group: Some(entry.group.to_owned()),
                    name: entry.name.clone(),
                    apart: None,
                    file: None,
                    lit: index == lit,
                    rect: *rect,
                })
                .collect(),
        },
    );
}
