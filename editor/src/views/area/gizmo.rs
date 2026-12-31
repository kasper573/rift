use bevy::math::DVec3;
use engine::core::math::{Offset, Pos, Rect};
use engine::core::units::{Degrees, Meters};
use engine::systems::area::AreaModule;
use strum::VariantArray;
use ui::egui::{self, Color32, Painter, Pos2, Stroke as EStroke};
use ui::glyph::Mark;

use super::camera::AreaCanvas;
use super::select::selected_nodes;
use super::{AreaDrag, AreaFrame, handles, shapes};
use crate::app::Editor;
use crate::keymap::EditorKey;
use crate::shown::ShownHandle;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray)]
pub enum StageTool {
    Select,
    #[default]
    Move,
    Turn,
    Scale,
}

impl StageTool {
    pub(super) fn key(self) -> EditorKey {
        match self {
            StageTool::Select => EditorKey::SelectTool,
            StageTool::Move => EditorKey::MoveTool,
            StageTool::Turn => EditorKey::TurnTool,
            StageTool::Scale => EditorKey::ScaleTool,
        }
    }

    pub(super) fn said(self) -> &'static str {
        match self {
            StageTool::Select => "Select",
            StageTool::Move => "Move",
            StageTool::Turn => "Turn",
            StageTool::Scale => "Scale",
        }
    }

    pub(super) fn mark(self) -> Mark {
        match self {
            StageTool::Select => Mark::Pointer,
            StageTool::Move => Mark::Move,
            StageTool::Turn => Mark::Reload,
            StageTool::Scale => Mark::Scale,
        }
    }

    fn works_on(self, module: &AreaModule) -> bool {
        match self {
            StageTool::Select => false,
            StageTool::Move => true,
            StageTool::Turn => turns_freely(module) || matches!(module, AreaModule::Building(_)),
            StageTool::Scale => matches!(module, AreaModule::Thing(_)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
pub enum GroundAxis {
    East,
    South,
}

impl GroundAxis {
    fn way(self) -> Offset<Meters> {
        match self {
            GroundAxis::East => Offset::new(1.0, 0.0),
            GroundAxis::South => Offset::new(0.0, 1.0),
        }
    }

    pub(super) fn keep(self, (dx, dy): (f64, f64)) -> (f64, f64) {
        match self {
            GroundAxis::East => (dx, 0.0),
            GroundAxis::South => (0.0, dy),
        }
    }

    fn ink(self) -> Color32 {
        match self {
            GroundAxis::East => Color32::from_rgb(230, 70, 70),
            GroundAxis::South => Color32::from_rgb(80, 130, 240),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GizmoPart {
    Arrow(GroundAxis),
    Ring,
    Knob,
}

const REACH: f32 = 72.0;
/// The room left in the middle of it, where what is selected is itself dragged.
const HOLLOW: f32 = 16.0;
const NEAR: f32 = 7.0;
const RING_CORNERS: usize = 48;
const TWICE: f32 = 96.0;
const TURN_SNAP: f64 = 15.0;
const SCALE_SNAP: f64 = 0.1;

struct Gizmo {
    about: Pos<Meters>,
    lines: Vec<(GizmoPart, Vec<Pos2>)>,
}

impl Gizmo {
    fn of(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Option<Gizmo> {
        let view = editor.views.area.view(view_key);
        let tool = view.tool;
        if view.draws() || tool == StageTool::Select || view.picks_a_part() {
            return None;
        }
        let selected = selected_nodes(editor, frame);
        let does = (selected.iter())
            .filter_map(|node| frame.module(node))
            .any(|module| tool.works_on(module));
        if !does {
            return None;
        }
        let about = match view.drag {
            Some(AreaDrag::Turn { about, .. } | AreaDrag::Scale { about, .. }) => about,
            _ => (selected.iter())
                .filter_map(|node| frame.module_bounds(node))
                .reduce(|a: Rect<Meters>, b| a.union(&b))?
                .center(),
        };
        Some(Gizmo::about(tool, about, &frame.canvas))
    }

    fn about(tool: StageTool, about: Pos<Meters>, canvas: &AreaCanvas) -> Gizmo {
        let stands = DVec3::new(about.x, canvas.height_at(about).0, about.y);
        let seen = canvas.origin().render_point(stands);
        let from_eye = Meters(f64::from(canvas.view().eye().distance(seen)));
        let metres = f64::from(1.0 / canvas.view().pixels_per_meter(from_eye));
        let on_screen = |by: Offset<Meters>, pixels: f32| {
            let by = by * (f64::from(pixels) * metres);
            canvas.point_at(stands + DVec3::new(by.x, 0.0, by.y))
        };
        let middle = canvas.point_at(stands);
        let lines = match tool {
            StageTool::Select => Vec::new(),
            StageTool::Move => (GroundAxis::VARIANTS.iter())
                .map(|&axis| {
                    let ends = [HOLLOW, REACH].map(|pixels| on_screen(axis.way(), pixels));
                    (GizmoPart::Arrow(axis), ends.to_vec())
                })
                .collect(),
            StageTool::Turn => {
                let corner = |nth: usize| {
                    let turn = std::f64::consts::TAU * nth as f64 / RING_CORNERS as f64;
                    on_screen(Offset::new(turn.cos(), turn.sin()), REACH)
                };
                vec![(GizmoPart::Ring, (0..=RING_CORNERS).map(corner).collect())]
            }
            StageTool::Scale => {
                let up = |pixels: f32| middle - egui::vec2(0.0, pixels);
                vec![(GizmoPart::Knob, vec![up(HOLLOW), up(REACH)])]
            }
        };
        Gizmo { about, lines }
    }

    fn part_at(&self, screen: Pos2) -> Option<GizmoPart> {
        let off = |line: &[Pos2]| {
            (line.windows(2))
                .map(|ends| handles::from_stretch(screen, ends[0], ends[1]))
                .fold(f32::INFINITY, f32::min)
        };
        (self.lines.iter())
            .map(|(part, line)| (*part, off(line)))
            .filter(|(_, off)| *off <= NEAR)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(part, _)| part)
    }
}

pub(super) fn grasped(
    editor: &Editor,
    view_key: &str,
    frame: &AreaFrame,
    screen: Pos2,
) -> Option<AreaDrag> {
    let gizmo = Gizmo::of(editor, view_key, frame)?;
    let about = gizmo.about;
    Some(match gizmo.part_at(screen)? {
        GizmoPart::Arrow(axis) => AreaDrag::Move {
            from: frame.canvas.to_ground(screen)?,
            moved: false,
            along: Some(axis),
        },
        GizmoPart::Ring => AreaDrag::Turn {
            about,
            from: frame.canvas.to_ground(screen)?,
        },
        GizmoPart::Knob => AreaDrag::Scale {
            about,
            from: screen,
        },
    })
}

pub(super) fn turned_by(
    about: Pos<Meters>,
    from: Pos<Meters>,
    to: Pos<Meters>,
    unsnapped: bool,
) -> Degrees {
    let angle = |at: Pos<Meters>| (at.y - about.y).atan2(at.x - about.x).to_degrees();
    let step = if unsnapped { 1.0 } else { TURN_SNAP };
    let by = (angle(to) - angle(from)).rem_euclid(360.0);
    Degrees((((by / step).round() * step).rem_euclid(360.0)) as f32)
}

pub(super) fn scaled_by(moved: egui::Vec2) -> f32 {
    ((moved.x - moved.y) / TWICE).exp2()
}

pub(super) fn turn(module: &mut AreaModule, by: Degrees) {
    let turned = |turn: Degrees| Degrees((turn.0 + by.0).rem_euclid(360.0));
    match module {
        AreaModule::Thing(thing) => thing.turn = turned(thing.turn),
        AreaModule::Group(copy) => copy.turn = turned(copy.turn),
        AreaModule::Life(life) if life.at.is_some() => life.facing = turned(life.facing),
        // Its walls stand on the lattice, which only a quarter turn lays on itself.
        module => {
            for _ in 0..(by.0 / 90.0).round() as usize % 4 {
                shapes::turn(module, true);
            }
        }
    }
}

pub(super) fn scale(module: &mut AreaModule, by: f32, unsnapped: bool) {
    if let AreaModule::Thing(thing) = module {
        let step = if unsnapped { 0.01 } else { SCALE_SNAP };
        let scaled = (f64::from(thing.scale * by) / step).round() * step;
        thing.scale = scaled.clamp(SMALLEST_SCALE, LARGEST_SCALE) as f32;
    }
}

pub(super) const SMALLEST_SCALE: f64 = 0.1;
pub(super) const LARGEST_SCALE: f64 = 10.0;

fn turns_freely(module: &AreaModule) -> bool {
    match module {
        AreaModule::Thing(_) | AreaModule::Group(_) => true,
        AreaModule::Life(life) => life.at.is_some(),
        _ => false,
    }
}

pub(super) fn overlay(editor: &Editor, painter: &Painter, view_key: &str, frame: &AreaFrame) {
    let Some(gizmo) = Gizmo::of(editor, view_key, frame) else {
        return;
    };
    let held = match editor.views.area.view(view_key).drag {
        Some(AreaDrag::Move {
            along: Some(axis), ..
        }) => Some(GizmoPart::Arrow(axis)),
        Some(AreaDrag::Turn { .. }) => Some(GizmoPart::Ring),
        Some(AreaDrag::Scale { .. }) => Some(GizmoPart::Knob),
        Some(_) => return,
        None => frame.pointer.and_then(|pointer| gizmo.part_at(pointer)),
    };
    for (part, line) in &gizmo.lines {
        let is_held = held == Some(*part);
        let ink = match part {
            _ if is_held => handles::HANDLE_INK,
            GizmoPart::Arrow(axis) => axis.ink(),
            GizmoPart::Ring | GizmoPart::Knob => Color32::from_rgb(80, 200, 90),
        };
        let stroke = EStroke::new(if is_held { 4.0 } else { 3.0 }, ink);
        painter.add(egui::Shape::line(line.clone(), stroke));
        let (Some(first), Some(last)) = (line.first(), line.last()) else {
            continue;
        };
        match part {
            GizmoPart::Arrow(_) => {
                let way = (*last - *first).normalized();
                let across = egui::vec2(-way.y, way.x);
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        *last + way * 14.0,
                        *last - across * 6.0,
                        *last + across * 6.0,
                    ],
                    ink,
                    EStroke::NONE,
                ));
            }
            GizmoPart::Knob => {
                let knob = egui::Rect::from_center_size(*last, egui::Vec2::splat(12.0));
                painter.rect_filled(knob, 2.0, ink);
            }
            GizmoPart::Ring => {}
        }
    }
    if held.is_some() {
        painter.ctx().set_cursor_icon(egui::CursorIcon::Grab);
    }
}

pub(super) fn shown(editor: &Editor, view_key: &str, frame: &AreaFrame) -> Vec<ShownHandle> {
    let Some(gizmo) = Gizmo::of(editor, view_key, frame) else {
        return Vec::new();
    };
    let told = |(part, line): &(GizmoPart, Vec<Pos2>)| {
        let moves = match part {
            GizmoPart::Arrow(GroundAxis::East) => "move east",
            GizmoPart::Arrow(GroundAxis::South) => "move south",
            GizmoPart::Ring => "turn",
            GizmoPart::Knob => "scale",
        };
        Some(ShownHandle {
            moves: moves.to_owned(),
            picked: false,
            at: *line.last()?,
        })
    };
    gizmo.lines.iter().filter_map(told).collect()
}
