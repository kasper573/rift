//! What players will read of a row, worked out by the code the game works it out with, so what
//! the designer sees beside the form is what ships.

use engine::core::content::Content;
use engine::core::script::{OwnerRow, Scripts};
use engine::systems::combat::effects::{Damages, dealt_lines};
use engine::systems::messages;
use engine::systems::skill::{SkillId, SkillKind, casting};
use engine::systems::status::{StatusEffectId, effects, traits};
use ui::egui::Ui;
use ui::{form, sheet, theme};

/// A status's tooltip: its types, what its script holds on its carrier, and its description.
pub(super) fn status(ui: &mut Ui, content: &Content, effect: StatusEffectId) {
    if !content.has_built::<Scripts>() {
        return;
    }
    let def = effect.get(content);
    sheet::section(ui, "Players will read");
    let kinds: Vec<&str> = def
        .types
        .iter()
        .map(|kind| kind.get(content).name.as_str())
        .collect();
    if !kinds.is_empty() {
        ui.label(theme::muted(kinds.join(" · ")));
    }
    let held = traits::lines(content, OwnerRow::of_row(effect));
    for line in &held {
        ui.label(line.plain_words(content));
    }
    if !def.description.is_empty() {
        ui.label(theme::faint(def.description.as_str()));
    }
    if held.is_empty() && def.description.is_empty() {
        form::hint(
            ui,
            "nothing yet: its script holds no trait, and it has no description",
        );
    }
}

/// What a skill's card works out from its script: what it deals and applies, and whether its aim
/// shows where it lands its user.
pub(super) fn skill(ui: &mut Ui, content: &Content, skill: SkillId) {
    if !content.has_built::<Scripts>() {
        return;
    }
    let def = skill.get(content);
    let row = OwnerRow::of_row(skill);
    let messages = messages::of(content);
    sheet::section(ui, "Players will read");
    let kinds: Vec<&str> = def
        .types
        .iter()
        .map(|kind| kind.get(content).name.as_str())
        .collect();
    if !kinds.is_empty() {
        ui.label(theme::muted(kinds.join(" · ")));
    }
    let dealt = dealt_lines(content, row, None);
    for line in &dealt {
        ui.label(line);
    }
    let applied: Vec<String> = effects::applied_by(content, row)
        .into_iter()
        .map(|status| status.get(content).name.clone())
        .collect();
    if !applied.is_empty() {
        let listed = messages.interface.listed_words(applied.clone());
        ui.label(messages.combat.applies(listed));
    }
    if dealt.is_empty() && applied.is_empty() {
        form::hint(
            ui,
            "nothing of what it deals or applies: its script does neither",
        );
    }
    let may = content.built::<Scripts>().may_do(row);
    if may.reaching::<Damages>().any(|blow| blow.of.is_none()) {
        ui.label(theme::warn(
            "a damage effect of its script names no type: nothing resists that blow, and no \
             Armor lowers it",
        ));
    }
    if casting::displaces(content, skill).is_some() {
        form::hint(
            ui,
            "its aim draws a landing marker: its script takes its user to the aimed point",
        );
    }
    if def.types.is_empty() && def.kind != SkillKind::Passive {
        form::hint(
            ui,
            "it has no skill type: no ban, ward or might that names a type reaches it",
        );
    }
}
