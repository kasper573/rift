//! The layers page: the skeleton's groups, and the layers that move its bodies beyond their clips,
//! each with its fields; the view's preview runs them as the client runs them while it plays an
//! action, and takes a click on the joint new roots and layers start from. A leg that is not a
//! chain down the tree is refused with the joint named, as the loader refuses it.

use std::collections::BTreeMap;

use engine::core::content::gltf::NodeTree;
use engine::core::render::world::layers::Gait;
use engine::core::units::{Hertz, Meters, Radians, Seconds};
use engine::systems::actor::skeleton::{
    BlendCurve, GroupName, JointName, Layer, Leg, LoopStart, SkeletonDef,
};
use engine::systems::actor::stance::StanceId;
use engine::systems::actor::{Action, Motion, Pose};
use strum::VariantArray;
use ui::egui::{self, RichText, Ui, Vec2};
use ui::face;
use ui::input::NumberField;
use ui::menu;
use ui::{chip, controls, form, panel, sheet, theme};

use super::preview;
use super::rigging::{Rigging, joint_names};
use crate::app::Editor;
use crate::project::ContentEdit;
use crate::tabs::shown_path;

/// The actions a layer may run during: never a hit or a death, which play their clip alone.
const CALM: [Action; 4] = [Action::Idle, Action::Walk, Action::Run, Action::Talk];

/// What the layers page keeps: the chosen layer, and the joint new entries start from.
#[derive(Default)]
pub struct LayersState {
    pub layer: usize,
    pub joint: Option<String>,
    pub new_group: String,
    /// Whether the next joint clicked on the stage is where new entries start.
    pub picking: bool,
}

/// Every leg of `layers` that is not a chain down `rig`, as the loader words it.
pub fn refusals(rig: &NodeTree, layers: &[Layer]) -> Vec<String> {
    let mut refusals = Vec::new();
    for layer in layers {
        for (_, joint) in layer.joints() {
            if rig.named(joint.as_str()).is_none() {
                refusals.push(format!("{joint} is not a joint of our rig"));
            }
        }
        let Layer::Feet { legs, .. } = layer else {
            continue;
        };
        for leg in legs {
            for pair in leg.joints.windows(2) {
                let (Some(upper), Some(lower)) =
                    (rig.named(pair[0].as_str()), rig.named(pair[1].as_str()))
                else {
                    continue;
                };
                if lower == upper || !rig.descends(lower, upper) {
                    refusals.push(format!(
                        "leg {:?}: {} is not a descendant of {}",
                        leg.name, pair[1], pair[0]
                    ));
                    break;
                }
            }
        }
    }
    refusals
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str, def: &SkeletonDef, rigging: &Rigging) {
    let Some(rig) = rigging.rig.clone() else {
        form::hint(
            ui,
            "Pick our rig's files on the rigs page to give it groups and layers.",
        );
        return;
    };
    let width = ui.available_width();
    let list_width = (width * 0.4).clamp(260.0, 420.0);
    let [left, right] = panel::split(ui, list_width);
    panel::body(ui, left, |ui| {
        egui::ScrollArea::vertical()
            .id_salt(("layers", key))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                groups(editor, ui, key, def, &rig);
                ui.add_space(10.0);
                easing(editor, ui, key, def);
                ui.add_space(10.0);
                layers(editor, ui, key, def, rigging, &rig);
            });
    });
    panel::body(ui, right, |ui| stage(editor, ui, key, def, rigging));
}

/// The view's preview, the skeleton's layers running there as the client runs them while it plays
/// an action; while the joint new entries start from is being picked, the joint clicked there.
fn stage(editor: &mut Editor, ui: &mut Ui, key: &str, def: &SkeletonDef, rigging: &Rigging) {
    let lit = editor.views.skeleton.views.view(key).layers.joint.clone();
    let lit: Vec<&str> = lit.as_deref().into_iter().collect();
    let Some(previewed) = preview::show(editor, ui, key, def, rigging, &lit, 24.0) else {
        return;
    };
    let layers = &mut editor.views.skeleton.views.view_mut(key).layers;
    if let Some(clicked) = previewed.picked {
        layers.joint = Some(clicked);
        layers.picking = false;
    }
    let hint = if layers.picking {
        "Click a joint: new roots and layers start from it."
    } else if def.layers.is_empty() {
        "No layers to run: the body plays its clip alone."
    } else {
        "The layers run as the client runs them while the preview plays an action, and an action \
         that covers ground walks a loop."
    };
    form::hint(ui, hint);
}

/// The joint new roots, layers and legs start from: picked here, or clicked on the stage.
fn joint_picker(editor: &mut Editor, ui: &mut Ui, key: &str, rig: &NodeTree) -> Option<String> {
    let names = joint_names(rig);
    let view = editor.views.skeleton.views.view_mut(key);
    let mut joint = view
        .layers
        .joint
        .clone()
        .filter(|joint| names.contains(joint))
        .or_else(|| names.first().cloned());
    let mut picking = view.layers.picking;
    ui.horizontal(|ui| {
        ui.label(theme::muted("at joint"));
        controls::combo(("layers-joint", key))
            .selected_text(joint.clone().unwrap_or_default())
            .width(160.0)
            .show_ui(ui, |ui| {
                for name in &names {
                    ui.selectable_value(&mut joint, Some(name.clone()), name);
                }
            });
        ui.toggle_value(&mut picking, "click it on the stage");
    });
    let view = editor.views.skeleton.views.view_mut(key);
    view.layers.joint = joint.clone();
    view.layers.picking = picking;
    joint
}

fn groups(editor: &mut Editor, ui: &mut Ui, key: &str, def: &SkeletonDef, rig: &NodeTree) {
    let groups = def.groups.clone();
    form::section_count(ui, "Groups", groups.len());
    let mut changed: Option<BTreeMap<GroupName, Vec<JointName>>> = None;
    for (group, roots) in &groups {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(group.as_str()).strong());
            for (at, root) in roots.iter().enumerate() {
                let (_, closed) = chip::closable(ui, root.as_str());
                if closed {
                    let mut fewer = groups.clone();
                    let left = fewer.get_mut(group).expect("the group listed");
                    left.remove(at);
                    if left.is_empty() {
                        fewer.remove(group);
                    }
                    changed = Some(fewer);
                }
            }
        });
    }
    let joint = joint_picker(editor, ui, key, rig);
    let view = editor.views.skeleton.views.view_mut(key);
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut view.layers.new_group)
                .hint_text("group")
                .desired_width(120.0),
        );
        let name = view.layers.new_group.trim().to_owned();
        if controls::button_if(ui, !name.is_empty() && joint.is_some(), "+ Add root")
            .on_hover_text("the joint and everything under it join the group")
            .clicked()
            && let Some(joint) = &joint
        {
            let mut more = groups.clone();
            let roots = more.entry(GroupName::new(name)).or_default();
            if !roots.iter().any(|root| root.0 == *joint) {
                roots.push(JointName::new(joint.clone()));
            }
            changed = Some(more);
        }
    });
    form::hint(
        ui,
        "A group is the joints under its roots; a set may keep a clip to one, over the body's \
         resting clip. No joint is in two groups.",
    );
    if let Some(groups) = changed {
        super::edits::set_groups(editor, key, groups);
    }
}

/// How long the bodies take to turn, to blend from one clip into the next, moving or at rest, to
/// shift from one turn of a cell's clips to the next and to close a hand, how their clips blend,
/// and where their loops begin.
fn easing(editor: &mut Editor, ui: &mut Ui, key: &str, def: &SkeletonDef) {
    sheet::section(ui, "Easing");
    let mut edited = def.easing;
    let mut begins = def.loop_start;
    egui::Grid::new(("easing", key))
        .num_columns(2)
        .spacing(Vec2::new(10.0, 6.0))
        .show(ui, |ui| {
            number(ui, "turn · s", &mut edited.turn.0, 0.0..=2.0);
            number(ui, "crossfade · s", &mut edited.crossfade.0, 0.0..=2.0);
            number(ui, "at rest · s", &mut edited.rest.0, 0.0..=4.0);
            number(ui, "shift · s", &mut edited.shift.0, 0.0..=4.0);
            number(ui, "clasp · s", &mut edited.clasp.0, 0.0..=2.0);
            ui.label(theme::muted("clips blend"));
            controls::combo(("easing-curve", key))
                .selected_text(curve_label(edited.curve))
                .show_ui(ui, |ui| {
                    for curve in [BlendCurve::Even, BlendCurve::Eased] {
                        ui.selectable_value(&mut edited.curve, curve, curve_label(curve));
                    }
                });
            ui.end_row();
            ui.label(theme::muted("loops begin"));
            controls::combo(("loop-start", key))
                .selected_text(loop_start_label(begins))
                .show_ui(ui, |ui| {
                    for start in [LoopStart::AtStart, LoopStart::Anywhere] {
                        ui.selectable_value(&mut begins, start, loop_start_label(start));
                    }
                });
            ui.end_row();
        });
    if edited != def.easing {
        super::edits::change(editor, key, "Change the easing", |skeleton| {
            skeleton.easing = edited;
            Ok(())
        });
    }
    if begins != def.loop_start {
        super::edits::change(editor, key, "Change where loops begin", |skeleton| {
            skeleton.loop_start = begins;
            Ok(())
        });
    }
}

fn curve_label(curve: BlendCurve) -> &'static str {
    match curve {
        BlendCurve::Even => "at an even pace",
        BlendCurve::Eased => "eased in and out",
    }
}

fn loop_start_label(start: LoopStart) -> &'static str {
    match start {
        LoopStart::AtStart => "at their start, in step",
        LoopStart::Anywhere => "anywhere, each body its own",
    }
}

fn layers(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    def: &SkeletonDef,
    rigging: &Rigging,
    rig: &NodeTree,
) {
    let layers = def.layers.clone();
    let stances: Vec<(StanceId, String)> = editor.loaded().map_or_else(Vec::new, |content| {
        def.stances
            .iter()
            .map(|set| (set.stance, set.stance.get(&content).name.clone()))
            .collect()
    });
    let chosen = editor
        .views
        .skeleton
        .views
        .view(key)
        .layers
        .layer
        .min(layers.len().saturating_sub(1));
    form::section_count(ui, "Layers", layers.len());
    let mut pick = None;
    let mut removed = None;
    for (index, layer) in layers.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui
                .add(egui::Button::selectable(index == chosen, summary(layer)))
                .clicked()
            {
                pick = Some(index);
            }
            if controls::remove(ui, "layer").clicked() {
                removed = Some(index);
            }
        });
    }
    let from = editor
        .views
        .skeleton
        .views
        .view(key)
        .layers
        .joint
        .clone()
        .or_else(|| joint_names(rig).first().cloned());
    let mut added = None;
    if let Some(from) = &from {
        ui.menu_button(format!("+ Add layer at {from}"), |ui| {
            for (label, layer) in fresh_layers(def, rig, from) {
                if menu::entry(ui, label).clicked() {
                    added = Some(layer);
                    ui.close();
                }
            }
        });
    }
    if let Some(index) = removed {
        let mut fewer = layers.clone();
        fewer.remove(index);
        set(editor, key, Some(rig), fewer, "Remove a layer", false);
    }
    if let Some(layer) = added {
        let mut more = layers.clone();
        more.push(layer);
        if set(editor, key, Some(rig), more, "Add a layer", false) {
            pick = Some(layers.len());
        }
    }
    if let Some(index) = pick {
        editor.views.skeleton.views.view_mut(key).layers.layer = index;
    }
    let Some(layer) = layers.get(chosen) else {
        form::hint(
            ui,
            "No layers: the bodies play their clips alone. Feet plant on the ground, a chain \
             springs behind, a wave sways down a spine, a squash keeps a blob's volume, a carry \
             holds an arm out through whatever a stance plays.",
        );
        return;
    };
    ui.add_space(8.0);
    form::rule(ui);
    let mut edited = layer.clone();
    fields(ui, key, rigging, rig, &stances, &from, &mut edited);
    for refusal in refusals(rig, std::slice::from_ref(&edited)) {
        ui.colored_label(theme::DANGER, refusal);
    }
    if edited != *layer {
        let mut changed = layers.clone();
        changed[chosen] = edited;
        set(editor, key, Some(rig), changed, "Change a layer", true);
    }
}

/// Sets the layers when every leg is a chain down the rig, else says which joint is not.
pub(super) fn set(
    editor: &mut Editor,
    key: &str,
    rig: Option<&NodeTree>,
    layers: Vec<Layer>,
    label: &str,
    merging: bool,
) -> bool {
    if let Some(rig) = rig
        && let Some(refusal) = refusals(rig, &layers).into_iter().next()
    {
        editor.toast(format!("{}: {refusal}", shown_path(key)));
        return false;
    }
    let mut edit = ContentEdit::new(format!("{label} in {}", shown_path(key)));
    if merging {
        edit = edit.merging();
    }
    editor.change(edit, key, |skeleton: &mut SkeletonDef| {
        skeleton.layers = layers;
        Ok(())
    })
}

fn summary(layer: &Layer) -> String {
    match layer {
        Layer::Feet { legs, gait, .. } => {
            format!("feet · {} legs · {}", legs.len(), gait.as_ref())
        }
        Layer::Chain { from, follow, .. } => {
            format!("chain · {from}{}", if *follow { " · follows" } else { "" })
        }
        Layer::Wave { from, .. } => format!("wave · {from}"),
        Layer::Squash { joint, .. } => format!("squash · {joint}"),
        Layer::Carry { from, clip, .. } => format!("carry · {from} · {}", clip.shown()),
    }
}

/// A layer of each kind starting at `from`, as the add menu offers them: a carry once the skeleton
/// has a stance to carry in, posed by its idle until another clip is picked.
fn fresh_layers(def: &SkeletonDef, rig: &NodeTree, from: &str) -> Vec<(&'static str, Layer)> {
    let joint = JointName::new(from);
    let during = CALM.to_vec();
    let carry = def.stances.first().zip(
        def.named(None, None, &Motion::Action(Action::Idle), Pose::Idle)
            .map(|(cell, _)| cell.nth(0).clip.clone()),
    );
    let mut fresh = vec![
        (
            "feet · a leg ending here",
            Layer::Feet {
                legs: vec![leg_to(rig, from, "leg 1")],
                gait: Gait::Lateral,
                stride: Meters(0.6),
                lift: Meters(0.1),
                step: Seconds(0.2),
                lead: 0.5,
                most_rise: Meters(0.5),
                most_pitch: 0.5,
                most_roll: 0.0,
                settle: Seconds(0.12),
                during: vec![Action::Walk, Action::Run],
            },
        ),
        (
            "chain · springing from here",
            Layer::Chain {
                from: joint.clone(),
                follow: false,
                stiffness: 0.5,
                drag: 0.4,
                gravity: 0.0,
                during: during.clone(),
            },
        ),
        (
            "wave · swaying from here",
            Layer::Wave {
                from: joint.clone(),
                amplitude: Radians(0.3),
                hz: Hertz(1.0),
                lag: 1.0,
                during: during.clone(),
            },
        ),
        (
            "squash · this joint",
            Layer::Squash {
                joint,
                by_speed: 0.1,
                on_step: 0.2,
                ease: Seconds(0.15),
                most: 0.6,
                during: during.clone(),
            },
        ),
    ];
    if let Some((set, clip)) = carry {
        fresh.push((
            "carry · holding from here",
            Layer::Carry {
                from: JointName::new(from),
                clip,
                stance: set.stance,
                ease: Seconds(0.25),
                during,
            },
        ));
    }
    fresh
}

/// A leg ending at `foot`: the foot and the two joints above it, from the top down.
fn leg_to(rig: &NodeTree, foot: &str, name: &str) -> Leg {
    let mut joints = Vec::new();
    let mut at = rig.named(foot);
    while let Some(node) = at
        && joints.len() < 3
    {
        if !rig.joints().any(|joint| joint == node) {
            break;
        }
        joints.push(JointName::new(rig.nodes[node].name.clone()));
        at = rig.nodes[node].parent;
    }
    joints.reverse();
    Leg {
        name: name.to_owned(),
        joints,
    }
}

/// The chosen layer's fields, edited in place.
fn fields(
    ui: &mut Ui,
    key: &str,
    rigging: &Rigging,
    rig: &NodeTree,
    stances: &[(StanceId, String)],
    from: &Option<String>,
    layer: &mut Layer,
) {
    ui.label(RichText::new(summary(layer)).strong());
    let names = joint_names(rig);
    let joint_field = |ui: &mut Ui, id: &str, joint: &mut JointName| {
        controls::combo((id.to_owned(), key))
            .selected_text(joint.as_str())
            .width(150.0)
            .show_ui(ui, |ui| {
                for name in &names {
                    ui.selectable_value(joint, JointName::new(name.clone()), name);
                }
            });
    };
    egui::Grid::new(("layer-fields", key))
        .num_columns(2)
        .spacing(Vec2::new(10.0, 6.0))
        .show(ui, |ui| match layer {
            Layer::Feet {
                legs,
                gait,
                stride,
                lift,
                step,
                lead,
                most_rise,
                most_pitch,
                most_roll,
                settle,
                ..
            } => {
                ui.label(theme::muted("gait"));
                controls::combo(("layer-gait", key))
                    .selected_text(gait.as_ref())
                    .show_ui(ui, |ui| {
                        for other in Gait::VARIANTS {
                            ui.selectable_value(gait, *other, other.as_ref());
                        }
                    });
                ui.end_row();
                number(ui, "stride · m", &mut stride.0, 0.05..=4.0);
                number(ui, "lift · m", &mut lift.0, 0.0..=1.0);
                number(ui, "step · s", &mut step.0, 0.01..=2.0);
                number(ui, "lead · strides", lead, 0.0..=2.0);
                number(ui, "most rise · m", &mut most_rise.0, 0.0..=2.0);
                number(ui, "most pitch", most_pitch, 0.0..=2.0);
                number(ui, "most roll", most_roll, 0.0..=2.0);
                number(ui, "settle · s", &mut settle.0, 0.0..=2.0);
                ui.label(theme::muted("legs"));
                ui.vertical(|ui| {
                    let mut removed = None;
                    for (index, leg) in legs.iter_mut().enumerate() {
                        ui.horizontal(|ui| {
                            ui.add(egui::TextEdit::singleline(&mut leg.name).desired_width(80.0));
                            ui.label(face::mono(
                                leg.joints
                                    .iter()
                                    .map(JointName::as_str)
                                    .collect::<Vec<_>>()
                                    .join(" → "),
                            ));
                            if controls::remove(ui, "leg").clicked() {
                                removed = Some(index);
                            }
                        });
                    }
                    if let Some(index) = removed {
                        legs.remove(index);
                    }
                    if let Some(foot) = from
                        && controls::button(ui, format!("+ Leg ending at {foot}")).clicked()
                    {
                        let name = format!("leg {}", legs.len() + 1);
                        legs.push(leg_to(rig, foot, &name));
                    }
                });
                ui.end_row();
            }
            Layer::Chain {
                from,
                follow,
                stiffness,
                drag,
                gravity,
                ..
            } => {
                ui.label(theme::muted("from"));
                joint_field(ui, "chain-from", from);
                ui.end_row();
                ui.label(theme::muted("follows the path"));
                controls::tick(ui, follow);
                ui.end_row();
                number(ui, "stiffness", stiffness, 0.0..=4.0);
                number(ui, "drag", drag, 0.0..=1.0);
                number(ui, "gravity", gravity, 0.0..=10.0);
            }
            Layer::Wave {
                from,
                amplitude,
                hz,
                lag,
                ..
            } => {
                ui.label(theme::muted("from"));
                joint_field(ui, "wave-from", from);
                ui.end_row();
                number(ui, "amplitude · rad", &mut amplitude.0, 0.0..=1.5);
                number(ui, "hz", &mut hz.0, 0.05..=10.0);
                number(ui, "lag", lag, 0.0..=4.0);
            }
            Layer::Squash {
                joint,
                by_speed,
                on_step,
                ease,
                most,
                ..
            } => {
                ui.label(theme::muted("joint"));
                joint_field(ui, "squash-joint", joint);
                ui.end_row();
                number(ui, "by speed", by_speed, 0.0..=1.0);
                number(ui, "on step", on_step, 0.0..=1.0);
                number(ui, "ease · s", &mut ease.0, 0.0..=2.0);
                number(ui, "most · share", most, 0.0..=0.95);
            }
            Layer::Carry {
                from,
                clip,
                stance,
                ease,
                ..
            } => {
                ui.label(theme::muted("from"));
                joint_field(ui, "carry-from", from);
                ui.end_row();
                ui.label(theme::muted("as posed by"));
                let mut posed = Some(clip.clone());
                super::pickers::clip_picker(
                    ui,
                    "",
                    ("layer-carry", key),
                    rigging,
                    &mut posed,
                    None,
                );
                if let Some(posed) = posed {
                    *clip = posed;
                }
                ui.end_row();
                ui.label(theme::muted("in stance"));
                let named = stances
                    .iter()
                    .find(|(known, _)| known == stance)
                    .map_or("", |(_, name)| name.as_str());
                controls::combo(("layer-stance", key))
                    .selected_text(named)
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for (known, name) in stances {
                            ui.selectable_value(stance, *known, name);
                        }
                    });
                ui.end_row();
                number(ui, "ease · s", &mut ease.0, 0.0..=2.0);
            }
        });
    let during = match layer {
        Layer::Feet { during, .. }
        | Layer::Chain { during, .. }
        | Layer::Wave { during, .. }
        | Layer::Squash { during, .. }
        | Layer::Carry { during, .. } => during,
    };
    ui.horizontal(|ui| {
        ui.label(theme::muted("during"));
        for action in CALM {
            let mut on = during.contains(&action);
            if controls::check(ui, &mut on, action.as_ref()).changed() {
                if on {
                    during.push(action);
                } else {
                    during.retain(|other| *other != action);
                }
            }
        }
    });
}

fn number<N: Copy + PartialOrd + std::fmt::Display + std::str::FromStr>(
    ui: &mut Ui,
    label: &str,
    value: &mut N,
    range: std::ops::RangeInclusive<N>,
) {
    ui.label(theme::muted(label));
    NumberField::new(value).range(range).show(ui);
    ui.end_row();
}
