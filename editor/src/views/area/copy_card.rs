//! The card of a copy of a saved group: what it is based on, and its parts, each as the group has it
//! or with what this copy says of its own.

use std::collections::{BTreeMap, HashSet};

use engine::core::content::{ContentScope, Said};
use engine::core::script::Behaviour;
use engine::core::work::{WorkKind, WorkStep};
use engine::systems::area::AreaModule;
use engine::systems::area::group::{GroupCopy, GroupDef};
use engine::{field_name, field_names};
use serde_json::{Map, Value};
use ui::egui::{self, Align, Layout, Ui};
use ui::glyph::{self, Mark};
use ui::{chip, controls, sheet, space, theme};

use super::inspect::{Followups, beneath, name_field, stage_fields, without_kinds};
use super::nodes::{self, SceneBundle, StagedGroup};
use super::over::{fields_over, typed_over};
use super::{AreaAction, AreaSnapshot, placement, shapes};
use crate::app::Editor;
use crate::forms::{Beneath, FormCx};
use crate::names::title_of_file;
use crate::project::{ContentEdit, Project};
use crate::rows;

static COUNTING: WorkKind = WorkKind::new("Counting copies", WorkStep::Loading);

/// A part of a saved group which had no name until a copy changed it, by where it is in the file of
/// the group, and the name it is given.
#[derive(Clone)]
pub struct NamedPart {
    pub group: String,
    pub part: String,
    pub name: String,
}

/// The card of `copy`, the node `node` of a scene, drawn at `path` of the form: whether it changed.
pub(super) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    copy: &mut GroupCopy,
    out: &mut Followups,
    node: &str,
    path: &str,
    picked: Option<&str>,
) -> bool {
    let reader = cx.project.reader();
    let Some(group) = reader.path_of(copy.based_on).map(str::to_owned) else {
        return false;
    };
    space::group(ui);
    ui.horizontal_wrapped(|ui| {
        let (_, alone) = chip::closable(ui, &format!("Based on {}", title_of_file(&group)));
        if alone {
            out.actions.push(AreaAction::Unpack(node.to_owned()));
        }
        if let Some(content) = cx.content.clone() {
            let asked = (cx.project.content_generation, group.clone());
            let of = group.clone();
            let work = (&cx.project.work, &COUNTING);
            let count = (cx.state.copies).of(work, asked, move || {
                let count = placement::copy_count(&content, &of);
                Some((of, count))
            });
            if let Some((counted, count)) = count
                && *counted == group
            {
                ui.label(theme::muted(count.as_str()).size(12.5));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if controls::button(ui, "Open its page").clicked() {
            out.actions.push(AreaAction::OpenSavedGroup(group.clone()));
        }
        let every = controls::button_if(ui, !copy.own.is_empty(), "Change for every copy");
        if every.clicked() {
            out.actions
                .push(AreaAction::ChangeForEveryCopy(node.to_owned()));
        }
        every.on_disabled_hover_text("This copy says nothing of its own");
    });
    let turned = typed_over(
        ui,
        cx,
        copy,
        (&[], &[]),
        path,
        field_names!(GroupCopy, name, at, based_on, own),
    );
    let Ok(def) = cx.project.read::<GroupDef>(&group) else {
        return turned;
    };
    sheet::section(ui, "Its parts");
    let of = CopyOf {
        def: &def,
        group: &group,
        path,
        picked,
    };
    parts(ui, cx, copy, of, out) | turned
}

/// The group a copy's parts are listed from: its file, where the copy is in the form, and the
/// part picked on the stage.
struct CopyOf<'a> {
    def: &'a GroupDef,
    group: &'a str,
    path: &'a str,
    picked: Option<&'a str>,
}

/// Leaves the part picked on the stage out of its copy, as one step: whether a part was picked.
pub(super) fn leave_picked_out(editor: &mut Editor, view_key: &str, frame: &AreaSnapshot) -> bool {
    if placement::picked_part(editor, view_key, frame).is_none() {
        return false;
    }
    let Some(picked) = editor.views.area.view_mut(view_key).copy_part.take() else {
        return false;
    };
    let placement::CopyPart { node, part } = picked;
    editor.once_placed(part.clone(), move |editor, _| {
        let bundle = node.bundle().to_owned();
        editor.once_placed(node, move |editor, node| {
            let part = editor.stands(&part).map_err(str::to_owned);
            if let Err(why) = part.and_then(|part| leave_out(editor, &bundle, &node, &part)) {
                editor.warn(why);
            }
        });
    });
    true
}

fn leave_out(editor: &mut Editor, bundle: &str, node: &str, part: &str) -> Result<(), String> {
    let (Some(project), Some(read)) = (editor.project.as_ref(), nodes::bundle_of(editor, bundle))
    else {
        return Ok(());
    };
    let Some(AreaModule::Group(copy)) = nodes::module(read.nodes(), node) else {
        return Ok(());
    };
    let reader = project.reader();
    let group = (reader.path_of(copy.based_on)).ok_or("The copy's group is gone")?;
    let def = (project.read::<GroupDef>(group)).map_err(|_| format!("{group} doesn't read"))?;
    let left = (nodes::node(&def.children, part)).ok_or("The group has no such part")?;
    let label = shapes::node_label(left, reader.as_ref(), project);
    let taken: HashSet<String> = def.names().into_iter().map(str::to_owned).collect();
    let (name, named) = match left.name() {
        Some(name) => (name.to_owned(), Vec::new()),
        None => {
            let name = rows::free_name(&label, &taken);
            let named = vec![NamedPart {
                group: group.to_owned(),
                part: part.to_owned(),
                name: name.clone(),
            }];
            (name, named)
        }
    };
    let mut edit = ContentEdit::new(format!("Leave {label} out of {}", title_of_file(group)));
    read.write(&mut edit, project, bundle, |scene| {
        if let Some(AreaModule::Group(copy)) = scene.module_mut(node) {
            copy.own.insert(name.clone(), Said::TakenOff);
        }
    })?;
    name_parts(&mut edit, project, named)?;
    editor.apply(edit);
    Ok(())
}

fn parts(
    ui: &mut Ui,
    cx: &mut FormCx,
    copy: &mut GroupCopy,
    of: CopyOf,
    out: &mut Followups,
) -> bool {
    let CopyOf {
        def,
        group,
        path,
        picked,
    } = of;
    let reader = cx.project.reader();
    let taken: HashSet<String> = def.names().into_iter().map(str::to_owned).collect();
    let mut listed = Vec::new();
    nodes::walk(&def.children, &mut |pointer, node| {
        listed.push((pointer.to_owned(), node));
    });
    let mut changed = false;
    for (pointer, node) in listed {
        let label = shapes::node_label(node, reader.as_ref(), cx.project);
        let named = node.name().map(str::to_owned);
        let name = named
            .clone()
            .unwrap_or_else(|| rows::free_name(&label, &taken));
        let said = copy.own.get(&name).filter(|_| named.is_some());
        let state = match said {
            None => "",
            Some(Said::TakenOff) => "left out",
            Some(Said::Differs(_)) => "changed here",
        };
        let part = node.as_module();
        let mut now = PartAct::None;
        let open = egui::Id::new(("part of a copy", path, &pointer));
        let picked = picked == Some(pointer.as_str());
        let shown =
            part.is_some() && (picked || ui.data(|data| data.get_temp(open).unwrap_or(false)));
        ui.horizontal(|ui| {
            ui.add_space(12.0 * nodes::depth(&pointer).saturating_sub(1) as f32);
            if chip::toggle(ui, &label, shown).clicked() && part.is_some() {
                ui.data_mut(|data| data.insert_temp(open, !shown));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !state.is_empty() {
                    if glyph::button(ui, Mark::Undo, 12.0, theme::MUTED, "Back to the group's")
                        .clicked()
                    {
                        now = PartAct::Back;
                    }
                    ui.label(theme::muted(state).size(12.5));
                } else if glyph::button(ui, Mark::Cross, 11.0, theme::MUTED, "Leave it out here")
                    .clicked()
                {
                    now = PartAct::LeaveOut;
                }
            });
        });
        if let Some(part) = part.filter(|_| shown && !matches!(said, Some(Said::TakenOff))) {
            let scope = reader.scope();
            let own = said.and_then(Said::differs).cloned().unwrap_or_default();
            let at = format!("{path}/own/{}", name.replace('~', "~0").replace('/', "~1"));
            if let Some(own) = part_fields(ui, cx, scope, part, own, &title_of_file(group), &at) {
                now = PartAct::Says(own);
            }
        }
        let says = match now {
            PartAct::None => continue,
            PartAct::Back => None,
            PartAct::LeaveOut => Some(Said::TakenOff),
            PartAct::Says(own) => (!own.is_empty()).then_some(Said::Differs(own)),
        };
        if named.is_none() && says.is_some() {
            out.named.push(NamedPart {
                group: group.to_owned(),
                part: pointer,
                name: name.clone(),
            });
        }
        match says {
            Some(said) => copy.own.insert(name, said),
            None => copy.own.remove(&name),
        };
        changed = true;
    }
    changed
}

enum PartAct {
    None,
    Back,
    LeaveOut,
    Says(Map<String, Value>),
}

/// The fields of `part` with what a copy says of it, `own`, over them: what it says, where that
/// changed.
fn part_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    scope: &ContentScope,
    part: &AreaModule,
    own: Map<String, Value>,
    group: &str,
    at: &str,
) -> Option<Map<String, Value>> {
    let mut under = beneath(cx, part);
    let groups = part.fields(scope);
    let alone_said = said_alone(&own, &groups);
    under.push(Beneath {
        whose: group.to_owned(),
        fields: groups,
    });
    let alone = without_kinds(ui, cx, part, &under)?;
    let mut hidden = vec![name_field(part)];
    hidden.extend(stage_fields(part));
    let of = match part {
        AreaModule::Thing(_) => fields_over::<engine::systems::area::Thing>,
        AreaModule::Wall(_) => fields_over::<engine::systems::build::WallRun>,
        AreaModule::Floor(_) => fields_over::<engine::systems::build::Floor>,
        AreaModule::Way(_) => fields_over::<engine::systems::way::Way>,
        AreaModule::Building(_) => fields_over::<engine::systems::build::Building>,
        AreaModule::Group(_) => fields_over::<GroupCopy>,
        AreaModule::Life(_) => fields_over::<engine::systems::area::Life>,
        AreaModule::Place(_) => fields_over::<engine::systems::area::AreaPlace>,
    };
    let mut told = None;
    ui.indent(at, |ui| {
        told = of(ui, cx, &own, (&under, &alone), at, &hidden);
        let Some(said) = alone_said else {
            return;
        };
        ui.label(theme::muted(said).size(12.5));
    });
    told
}

/// What of the part of a group, of fields `groups`, a copy that says `own` of it has whole in place
/// of the group's: its script, and lists.
fn said_alone(own: &Map<String, Value>, groups: &Map<String, Value>) -> Option<&'static str> {
    const SCRIPT: &str = field_name!(Behaviour, script);
    let script = own.contains_key(SCRIPT) && groups.contains_key(SCRIPT);
    Some(match (script, lists_alone(own, groups)) {
        (false, 0) => return None,
        (false, 1) => "This list stands alone",
        (false, _) => "These lists stand alone",
        (true, 0) => "This script stands alone",
        (true, 1) => "This script and this list stand alone",
        (true, _) => "This script and these lists stand alone",
    })
}

/// How many lists of the part of a group, of fields `groups`, a copy that says `own` of it has in
/// place of the group's.
fn lists_alone(own: &Map<String, Value>, groups: &Map<String, Value>) -> usize {
    own.iter()
        .filter(|(name, _)| *name != field_name!(Behaviour, script))
        .map(|(name, said)| match (said, groups.get(name)) {
            (Value::Array(_), Some(Value::Array(_))) => 1,
            (Value::Object(said), Some(Value::Object(held))) => lists_alone(said, held),
            _ => 0,
        })
        .sum()
}

/// Gives each of `parts` its name in the file of its saved group, as part of `edit`.
pub(super) fn name_parts(
    edit: &mut ContentEdit,
    project: &Project,
    parts: Vec<NamedPart>,
) -> Result<(), String> {
    let mut by_group: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for NamedPart { group, part, name } in parts {
        by_group.entry(group).or_default().push((part, name));
    }
    for (path, parts) in by_group {
        let def = project
            .read::<GroupDef>(&path)
            .map_err(|_| format!("{path} doesn't read"))?;
        let group = SceneBundle::Group(StagedGroup::of(def));
        group.write(edit, project, &path, |scene| {
            for (part, name) in parts {
                scene.rename(&part, Some(name));
            }
        })?;
    }
    Ok(())
}
