//! What a pass of the interface drew, for the frame log and the probe: the panels the window is
//! parted into, the trees with the rows they showed, the stage with what it holds where it shows,
//! and how long the trees and the stage's overlays took to draw. Kept in egui's data for the pass, begun anew before each.

use std::time::Duration;

use bevy::math::Mat4;
use engine::core::math::Pos;
use engine::core::units::Meters;
use ui::egui::{self, Context, Id, Pos2, Rect};

use crate::views::area::camera::OrbitCamera;

#[derive(Clone, Default)]
pub struct ShownPass {
    /// Whether a probe asked for a snapshot of the pass, so it reports what only a probe reads.
    pub probed: bool,
    /// The spots of the ground a probe asked the stage to place in the window.
    pub asked_spots: Vec<Pos<Meters>>,
    pub panels: Vec<(&'static str, Rect)>,
    /// What a view drew over its stage that takes the pointer from it.
    pub covers: Vec<Rect>,
    pub trees: Vec<ShownTree>,
    pub stage: Option<ShownStage>,
    pub catalogue: Option<ShownCatalogue>,
    pub tree_time: Duration,
    pub overlay_time: Duration,
}

#[derive(Clone)]
pub struct ShownTree {
    pub name: &'static str,
    pub rect: Rect,
    pub rows: Vec<ShownRow>,
    pub selected: Vec<String>,
}

#[derive(Clone)]
pub struct ShownRow {
    pub id: String,
    pub rect: Rect,
    pub folder: bool,
    pub open: bool,
}

#[derive(Clone)]
pub struct ShownStage {
    pub rect: Rect,
    pub view_proj: Mat4,
    pub camera: OrbitCamera,
    pub farthest: Meters,
    /// What the stage holds nearest the middle of its rect, each by its scene row, where it shows.
    pub marks: Vec<(String, Pos2)>,
    /// The scene row a click at the pointer picks.
    pub picked: Option<String>,
    /// The ground under the pointer.
    pub pointer: Option<Pos<Meters>>,
    /// Where each spot a probe asked about shows: none for one out of the stage's rect.
    pub spots: Vec<Option<Pos2>>,
    pub drawing: ShownDrawing,
}

/// What is being drawn on the stage: the kind armed, what its ghost says and why it is
/// refused, the points of the gesture not yet ended, and the storey and building worked in.
#[derive(Clone, Default)]
pub struct ShownDrawing {
    pub armed: Option<String>,
    pub tip: Option<String>,
    pub refused: Option<String>,
    pub points: usize,
    pub storey: u8,
    pub inside: Option<String>,
}

#[derive(Clone)]
pub struct ShownCatalogue {
    pub shelf: &'static str,
    pub shelves: Vec<(&'static str, Rect)>,
    pub search: Rect,
    pub cards: Vec<ShownCard>,
    pub hotbar: Vec<ShownSlot>,
}

#[derive(Clone)]
pub struct ShownCard {
    pub kind: String,
    pub name: String,
    pub rect: Rect,
    pub armed: bool,
    pub refused: Option<String>,
}

#[derive(Clone)]
pub struct ShownSlot {
    pub digit: u8,
    pub kind: String,
    pub pinned: bool,
    pub armed: bool,
    pub rect: Rect,
}

/// Begins a pass, reporting what only a probe reads when `probed`: when a probe asked for it,
/// with the spots of the ground it asked the stage to place.
pub fn begin(ctx: &Context, probed: bool, asked_spots: Vec<Pos<Meters>>) {
    ctx.data_mut(|data| {
        data.insert_temp(
            id(),
            ShownPass {
                probed,
                asked_spots,
                ..ShownPass::default()
            },
        );
    });
}

/// The spots of the ground a probe asked the stage of the pass to place in the window.
pub fn asked_spots(ctx: &Context) -> Vec<Pos<Meters>> {
    ctx.data(|data| data.get_temp::<ShownPass>(id()))
        .map(|pass| pass.asked_spots)
        .unwrap_or_default()
}

/// What the pass begun last drew.
pub fn pass(ctx: &Context) -> ShownPass {
    ctx.data(|data| data.get_temp::<ShownPass>(id()))
        .unwrap_or_default()
}

pub fn probed(ctx: &Context) -> bool {
    ctx.data(|data| data.get_temp::<ShownPass>(id()))
        .is_some_and(|pass| pass.probed)
}

pub fn panel(ctx: &Context, name: &'static str, rect: Rect) {
    with_pass(ctx, |pass| pass.panels.push((name, rect)));
}

pub fn cover(ctx: &Context, rect: Rect) {
    with_pass(ctx, |pass| pass.covers.push(rect));
}

pub fn tree(ctx: &Context, tree: ShownTree, took: Duration) {
    with_pass(ctx, |pass| {
        pass.trees.push(tree);
        pass.tree_time += took;
    });
}

pub fn stage(ctx: &Context, stage: ShownStage) {
    with_pass(ctx, |pass| pass.stage = Some(stage));
}

/// Tells the pass of the catalogue it draws, where a probe asked for it.
pub fn catalogue(ctx: &Context, change: impl FnOnce(&mut ShownCatalogue)) {
    if probed(ctx) {
        with_pass(ctx, |pass| {
            change(pass.catalogue.get_or_insert(ShownCatalogue {
                shelf: "",
                shelves: Vec::new(),
                search: Rect::NOTHING,
                cards: Vec::new(),
                hotbar: Vec::new(),
            }));
        });
    }
}

pub fn overlays(ctx: &Context, took: Duration) {
    with_pass(ctx, |pass| pass.overlay_time += took);
}

fn with_pass(ctx: &Context, change: impl FnOnce(&mut ShownPass)) {
    ctx.data_mut(|data| change(data.get_temp_mut_or_default::<ShownPass>(id())));
}

fn id() -> Id {
    egui::Id::new("shown pass")
}
