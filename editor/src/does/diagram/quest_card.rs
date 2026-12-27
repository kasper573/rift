//! The body of a node that offers a quest or takes it back: whose quest it is while that is picked,
//! and what a player can answer to it.

use engine::field;
use engine::systems::quest::steps::HandInStep;
use engine::systems::quest::{QuestDef, pick_label};
use serde_json::Value;
use ui::egui::{self, Margin, Ui};
use ui::{face, sheet};

use super::super::{line, row};
use super::node::NodeSaid;
use crate::forms::{self, FormChange, FormCx};

/// Draws the node `said`, whose body `body`, at `at` of its page, has the shape `shape`: its fields
/// while it is picked, and what the player says to hand the quest in.
pub(super) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    said: &NodeSaid,
    (shape, body, at): (&Value, &mut Value, &str),
) -> FormChange {
    let changed = if said.opened {
        forms::node_fields(ui, cx, shape, body, at, &[])
    } else {
        FormChange::default()
    };
    if said.word == row::HANDS_IN {
        let quest = body.pointer(field!(HandInStep, quest));
        if let Some((title, says)) = quest.and_then(Value::as_str).and_then(|at| says(cx, at)) {
            answers(ui, title, &says);
        }
    }
    changed
}

/// What a player can say to hand in the quest at `path`, as they read it, and what that is called:
/// one line for each reward to choose from, or the quest's own.
fn says(cx: &FormCx, path: &str) -> Option<(&'static str, Vec<String>)> {
    let content = cx.content.as_ref()?;
    // The content's own, as what a quest names is known only among what it was read with.
    let quests = content.table::<QuestDef>();
    let quest = quests.get(quests.id_of(path)?)?;
    if quest.pick_one().is_empty() {
        let own = quest.hand_over.as_ref()?;
        return Some(("Answer", vec![line::plainly(cx.project, own.source())]));
    }
    let picks = quest.pick_one().iter();
    let says = picks.map(|pick| pick_label(content, *pick).plain_words(content));
    Some(("Rewards to choose from", says.collect()))
}

fn answers(ui: &mut Ui, title: &str, says: &[String]) {
    sheet::section(ui, title);
    for says in says {
        let inset = Margin::symmetric(8, 3);
        egui::Frame::new().inner_margin(inset).show(ui, |ui| {
            ui.add(
                egui::Label::new(face::secondary(says))
                    .selectable(false)
                    .wrap(),
            );
        });
    }
}
