//! The space between what stands under one another. A thing states how far below what is above it it
//! stands, and two that state it of the same place get the larger, never both. What comes first in a
//! column that `starts` stands at its top, since the margin round the column is there already.

use egui::{Context, Id, LayerId, Rangef, Ui};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spaces {
    pub groups: f32,
    pub over_heading: f32,
    pub under_heading: f32,
}

impl Spaces {
    /// For windows of a set size, whose every line counts.
    pub const TIGHT: Spaces = Spaces {
        groups: 9.0,
        over_heading: 11.0,
        under_heading: 9.0,
    };
    /// For pages and panels, which scroll.
    pub const ROOMY: Spaces = Spaces {
        groups: 11.0,
        over_heading: 22.0,
        under_heading: 9.0,
    };
}

pub fn keep(ctx: &Context, spaces: Spaces) {
    ctx.data_mut(|data| data.insert_temp(Id::new(KEPT), spaces));
}

pub fn group(ui: &mut Ui) {
    let least = spaces(ui).groups;
    at_least(ui, least);
}

pub fn over_heading(ui: &mut Ui) {
    let least = spaces(ui).over_heading;
    at_least(ui, least);
}

pub fn under_heading(ui: &mut Ui) {
    let least = spaces(ui).under_heading;
    at_least(ui, least);
}

pub fn starts(ui: &Ui) {
    hold(ui, f32::INFINITY);
}

pub(crate) fn held(ui: &Ui) -> Option<f32> {
    let here = Place::next_in(ui);
    let held: Option<HeldSpace> = ui.data(|data| data.get_temp(Id::new(HELD)));
    held.filter(|held| held.over.is(&here))
        .map(|held| held.space)
}

pub(crate) fn hold(ui: &Ui, space: f32) {
    let over = Place::next_in(ui);
    ui.data_mut(|data| data.insert_temp(Id::new(HELD), HeldSpace { over, space }));
}

fn spaces(ui: &Ui) -> Spaces {
    ui.data(|data| data.get_temp(Id::new(KEPT)))
        .unwrap_or(Spaces::TIGHT)
}

fn at_least(ui: &mut Ui, least: f32) {
    let there = held(ui).unwrap_or(ui.spacing().item_spacing.y);
    if there < least {
        ui.add_space(least - there);
    }
    hold(ui, there.max(least));
}

#[derive(Clone, Copy)]
struct HeldSpace {
    over: Place,
    space: f32,
}

#[derive(Clone, Copy)]
struct Place {
    pass: u64,
    layer: LayerId,
    top: f32,
    across: Rangef,
}

impl Place {
    fn next_in(ui: &Ui) -> Place {
        Place {
            pass: ui.ctx().cumulative_pass_nr(),
            layer: ui.layer_id(),
            top: ui.cursor().top(),
            across: ui.max_rect().x_range(),
        }
    }

    fn is(&self, other: &Place) -> bool {
        self.pass == other.pass
            && self.layer == other.layer
            && (self.top - other.top).abs() < 0.5
            && self.across.intersects(other.across)
    }
}

const KEPT: &str = "spaces kept";
const HELD: &str = "space held";
