//! A card painted by the game's own card stage, beside the form that dresses it.

use engine::core::card::CardMaterial;
use engine::core::stage::card::StagedCard;
use ui::egui::{LayerId, Ui};
use ui::motion;

/// Paints a card and hands it to the game's card stage, to lie under the game's lamp in
/// `material` and turn toward the pointer as it will in the game.
pub(super) fn on_stage(
    staged: &mut Vec<(StagedCard, LayerId)>,
    ui: &mut Ui,
    material: &CardMaterial,
    paint: impl FnOnce(&mut Ui),
) {
    let layer = ui.layer_id();
    let since = motion::mark(ui.ctx(), layer);
    let flat = ui.scope(paint).response.rect;
    let card = StagedCard {
        key: ui.id().with("staged card"),
        runs: motion::lifted(ui.ctx(), layer, since),
        flat,
        pose: None,
        turns: true,
        material: material.clone(),
    };
    staged.push((card, layer));
}
