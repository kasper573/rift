//! The box of a colour a layer draws in: the colour itself or the name whoever plays the effect
//! fills it by, how solid it is and how bright.

use engine::core::math::{Rgb, Rgba};
use engine::core::vfx::{ColorFill, ParamValue, VfxColor, VfxDef};
use ui::egui::{Rect, Ui};
use ui::input::NumberField;
use ui::{chip, colour, face, menu};

use crate::forms::{FormAction, FormChange, FormCx};

/// The colours an effect lets whoever plays it choose, each with the one it has otherwise.
pub(super) fn named_colours(def: &VfxDef) -> Vec<(String, Rgb)> {
    let params = def.params.iter();
    params
        .filter_map(|(name, value)| match value {
            ParamValue::Color(colour) => Some((name.to_owned(), solid(*colour))),
            _ => None,
        })
        .collect()
}

pub(super) fn colour(
    ui: &mut Ui,
    cx: &mut FormCx,
    held: &mut VfxColor,
    named: &[(String, Rgb)],
    path: &str,
) -> FormChange {
    let mut changed = false;
    ui.horizontal(|ui| {
        match held.color.clone() {
            ColorFill::Value(mut rgb) => {
                if colour::solid(ui, path, &mut rgb.0) {
                    held.color = ColorFill::Value(rgb);
                    changed = true;
                }
            }
            ColorFill::Param(name) => {
                let (chip, off) = chip::closable(ui, &name);
                chip.on_hover_text("Chosen by whoever plays the effect");
                if off {
                    let own = named.iter().find(|(known, _)| *known == name);
                    held.color = ColorFill::Value(own.map_or(Rgb::WHITE, |(_, rgb)| *rgb));
                    changed = true;
                }
            }
        }
        let mut solid = (held.alpha * 100.0).round();
        ui.label(face::small("Solid"));
        let field = NumberField::new((path, "solid"), &mut solid)
            .range(0.0..=100.0)
            .unit("%");
        if field.width(SHARE).show(ui) {
            held.alpha = solid / 100.0;
            changed = true;
        }
        ui.label(face::small("Brightness"));
        let field =
            NumberField::new((path, "brightness"), &mut held.brightness).range(0.0..=MOST_BRIGHT);
        changed |= field.width(SHARE).show(ui);
        menu::button(ui, "…", |ui| {
            if held.named().is_none() && menu::entry(ui, LET_CHOOSE).clicked() {
                cx.actions.push(FormAction::LetChoose {
                    pointer: path.to_owned(),
                });
            }
            for (name, _) in named {
                if held.named() != Some(name) && menu::entry(ui, format!("Take {name}")).clicked() {
                    held.color = ColorFill::Param(name.clone());
                    changed = true;
                }
            }
        });
    });
    if changed {
        FormChange::at(path)
    } else {
        FormChange::default()
    }
}

/// What a field of a layer offers besides its box.
#[derive(Clone, Copy, Default)]
pub(super) struct FieldOffers {
    /// Whoever plays the effect can be let choose the value.
    pub choice: bool,
    /// The value can be given keys to change by.
    pub keys: bool,
}

/// The menu of the field at `path`, which a right click on its row at `rect` opens: whether it is
/// to change over time.
pub(super) fn field_menu(
    ui: &Ui,
    cx: &mut FormCx,
    rect: Rect,
    path: &str,
    offers: FieldOffers,
) -> bool {
    if !offers.choice && !offers.keys {
        return false;
    }
    let id = ui.id().with(("field menu", path));
    let picked = menu::of_area(ui, id, rect, |ui| {
        let keyed = offers.keys && menu::entry(ui, OVER_TIME).clicked();
        if offers.choice && menu::entry(ui, LET_CHOOSE).clicked() {
            cx.actions.push(FormAction::LetChoose {
                pointer: path.to_owned(),
            });
        }
        keyed
    });
    picked.unwrap_or(false)
}

pub(super) const OVER_TIME: &str = "Change over time";
pub(crate) const LET_CHOOSE: &str = "Let whoever plays this choose it";
const SHARE: f32 = 62.0;
/// As bright as a box lets a colour be made: past it, any colour is drawn white.
const MOST_BRIGHT: f32 = 100.0;

fn solid(colour: Rgba) -> Rgb {
    let [r, g, b, _] = colour.into();
    Rgb([r, g, b])
}
