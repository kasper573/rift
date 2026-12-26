//! How many of something: a box for the count and right beside it what picks the thing, as wide as
//! what it names, and a list of such pairs. Whoever shows them draws both boxes.

use egui::{Align, Layout, Rect, Response, Ui, Vec2};

use crate::controls::{self, CONTROL_HEIGHT};
use crate::glyph::Mark;

/// What the box of a count says while it holds nothing.
pub const COUNT_HINT: &str = "count";

/// How wide the box of a count is.
pub const COUNT: f32 = 58.0;
const GAP: f32 = 4.0;
const CROSS: f32 = 16.0;

/// The most room a list takes beside the thing an entry names.
pub const BESIDE_THING: f32 = COUNT + CROSS + CONTROL_HEIGHT + 3.0 * GAP;

/// The boxes of a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CountedPart {
    Count,
    Thing,
}

/// A count and the thing it is of, side by side, each drawn by `draw`.
pub fn pair(ui: &mut Ui, mut draw: impl FnMut(&mut Ui, CountedPart)) -> Response {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = GAP;
        boxes(ui, &mut draw);
    })
    .response
}

fn boxes(ui: &mut Ui, draw: &mut impl FnMut(&mut Ui, CountedPart)) {
    let size = Vec2::new(COUNT, CONTROL_HEIGHT);
    ui.allocate_ui_with_layout(size, Layout::top_down(Align::Min), |ui| {
        ui.set_width(COUNT);
        draw(ui, CountedPart::Count);
    });
    ui.vertical(|ui| draw(ui, CountedPart::Thing));
}

/// A list of pairs as it was drawn.
pub struct CountedList {
    /// Where each entry stands, and the cross that removes it.
    pub entries: Vec<(Rect, Rect)>,
    /// The entry whose cross was pressed.
    pub removed: Option<usize>,
    /// The button that adds one.
    pub adder: Response,
}

/// The pairs `names` calls by name, one under another, each with a cross that removes it, and after
/// the last the button that adds one, which is all there is of an empty list. `adds` says what it
/// adds, and `draw` draws the boxes of the entry at a place.
pub fn list(
    ui: &mut Ui,
    adds: &str,
    names: &[String],
    mut draw: impl FnMut(&mut Ui, usize, CountedPart),
) -> CountedList {
    let mut entries = Vec::new();
    let mut removed = None;
    let mut adder = None;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(GAP);
        for (index, name) in names.iter().enumerate() {
            let last = index + 1 == names.len();
            let mut cross = Rect::NOTHING;
            let entry = ui.horizontal_top(|ui| {
                let things = (ui.available_width() - CROSS - CONTROL_HEIGHT - 2.0 * GAP).max(0.0);
                ui.scope_builder(
                    egui::UiBuilder::new().layout(Layout::left_to_right(Align::Min)),
                    |ui| {
                        ui.set_max_width(things);
                        boxes(ui, &mut |ui: &mut Ui, part| draw(ui, index, part));
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(CROSS, CONTROL_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let remove = controls::remove(ui, &format!("Remove {name}"));
                        cross = remove.rect;
                        if remove.clicked() {
                            removed = Some(index);
                        }
                    },
                );
                if last {
                    adder = Some(controls::tool(ui, Mark::Plus, adds, true));
                }
            });
            entries.push((entry.response.rect, cross));
        }
        if names.is_empty() {
            adder = Some(controls::tool(ui, Mark::Plus, adds, true));
        }
    });
    CountedList {
        entries,
        removed,
        adder: adder.expect("drawn after the last entry, or where there is none"),
    }
}
