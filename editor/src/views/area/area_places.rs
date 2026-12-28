//! What happens in an area and the warps of it: the place that is the whole area, which holds the
//! area's own behaviour and the sounds heard where no place has any, and the warps into the area
//! and out of it, worked out of every file that leads somewhere.

use engine::core::content::{Content, ContentFile, name_of, table_of};
use engine::core::script::{Script, ScriptNode, Trigger};
use engine::core::work::OffFrame;
use engine::systems::GameSettings;
use engine::systems::area::group::GroupDef;
use engine::systems::area::scene::SceneNode;
use engine::systems::area::steps::{WhenEntered, WhenLeft, WhenTime};
use engine::systems::area::{self, AreaDef, AreaModule, AreaPlace, LaidModule, TimeOfDayName};
use ui::egui::{self, Ui};
use ui::field::{FieldRoom, FieldState};
use ui::fold::FoldCard;
use ui::glyph::Mark;
use ui::link::{self, LinkPress};
use ui::{controls, form, menu};

use super::area_parts::{self, Part};
use super::{AreaSnapshot, area_told, inspect, nodes, pins, view_key, warps};
use crate::app::Editor;
use crate::does::wiring;
use crate::forms::{self, FormAction, FormChange, FormCx, name_of_thing};
use crate::overview::GameState;
use crate::project::{ContentEdit, file_pointer, scene_file, scene_kept_in};
use crate::scene_graph;

/// What can begin the script of a place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Heading {
    Enters,
    Leaves,
    Begins(TimeOfDayName),
}

impl Heading {
    pub fn words(&self) -> String {
        match self {
            Heading::Enters => "When someone enters".to_owned(),
            Heading::Leaves => "When someone leaves".to_owned(),
            Heading::Begins(time) => format!("When {} begins", time.0),
        }
    }

    fn trigger(&self) -> ScriptNode {
        match self {
            Heading::Enters => wiring::trigger_of(WhenEntered {
                who: None,
                first: None,
                place: None,
            }),
            Heading::Leaves => wiring::trigger_of(WhenLeft {
                who: None,
                place: None,
            }),
            Heading::Begins(time) => wiring::trigger_of(WhenTime { time: time.clone() }),
        }
    }

    /// A script it begins, which does nothing yet.
    pub(super) fn script(&self) -> Script {
        let mut script = Script::default();
        wiring::add_to(&mut script, self.trigger());
        script
    }

    /// What can begin the script of a place: someone entering it or leaving it, and each time of the
    /// game's day beginning.
    pub(super) fn of_a_place(content: Option<&Content>) -> Vec<Heading> {
        let times: Vec<TimeOfDayName> = content
            .and_then(|content| content.try_built::<GameSettings>()?.daylight.as_ref())
            .map(|cycle| cycle.times.iter().map(|time| time.name.clone()).collect())
            .unwrap_or_default();
        [Heading::Enters, Heading::Leaves]
            .into_iter()
            .chain(times.into_iter().map(Heading::Begins))
            .collect()
    }

    /// The menu of `headings` to add: the one picked.
    pub(super) fn pick(ui: &mut Ui, headings: Vec<Heading>) -> Option<Heading> {
        let mut picked = None;
        ui.menu_button("+ When…", |ui| {
            for heading in headings {
                if menu::entry(ui, heading.words()).clicked() {
                    picked = Some(heading);
                    ui.close();
                }
            }
        });
        picked
    }

    fn is(&self, trigger: &Trigger) -> bool {
        match self {
            Heading::Enters => trigger
                .downcast_ref::<WhenEntered>()
                .is_some_and(|entered| entered.first != Some(true)),
            Heading::Leaves => trigger.downcast_ref::<WhenLeft>().is_some(),
            Heading::Begins(time) => trigger
                .downcast_ref::<WhenTime>()
                .is_some_and(|began| began.time == *time),
        }
    }
}

/// The place that is the whole area, the first of the scene without an outline.
pub fn whole_place(editor: &Editor, bundle: &str) -> Option<(String, AreaPlace)> {
    let read = nodes::bundle_of(editor, bundle)?;
    let is_whole = |node: &SceneNode| {
        let module = node.as_module();
        matches!(module, Some(AreaModule::Place(place)) if place.outlines.is_empty())
    };
    let (pointer, found) = nodes::find(read.nodes(), &is_whole)?;
    match found.as_module()? {
        AreaModule::Place(place) => Some((pointer, place.clone())),
        _ => None,
    }
}

/// Has `heading` begin the script of the area's own place, the place made where the area has none, as
/// one step. A script it begins already is left as it is.
pub fn add_when(editor: &mut Editor, bundle: &str, heading: &Heading) -> Result<(), String> {
    let held = whole_place(editor, bundle);
    let script = held.as_ref().and_then(|(_, place)| place.script.as_ref());
    let mut triggers = script.into_iter().flat_map(Script::triggers);
    if triggers.any(|(_, trigger)| heading.is(trigger)) {
        return Ok(());
    }
    let read = nodes::bundle_of(editor, bundle)
        .ok_or_else(|| format!("{} doesn't read", name_of(bundle)))?;
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let reader = project.reader();
    let mut edit = ContentEdit::new(format!("Add {}", heading.words()));
    read.write_in(&mut edit, &reader, bundle, |scene| match &held {
        Some((node, _)) => {
            if let Some(AreaModule::Place(place)) = scene.module_mut(node) {
                let script = place.script.get_or_insert_default();
                wiring::add_to(script, heading.trigger());
            }
        }
        None => {
            let place = SceneNode::module(AreaModule::Place(AreaPlace {
                script: Some(heading.script()),
                ..AreaPlace::default()
            }));
            nodes::SceneTree::new(scene).append(vec![place]);
        }
    })?;
    editor.try_apply(edit)
}

/// Takes the sounds off the area's own place, and the place with them where nothing else is in it.
pub(super) fn take_sounds(editor: &mut Editor, bundle: &str) {
    let Some((node, mut place)) = whole_place(editor, bundle) else {
        return;
    };
    place.sounds.clear();
    let bare = place.name.is_none()
        && place.shows_name.is_none()
        && place.inside.is_none()
        && !place.safe
        && place.scatter.is_none()
        && place.fog.is_none()
        && place.behaviour().is_empty();
    let area = editor.name_of(bundle);
    nodes::change_scene(editor, bundle, |scene| {
        if bare {
            nodes::SceneTree::new(scene).remove(std::slice::from_ref(&node));
        } else {
            *scene.module_mut(&node)? = AreaModule::Place(place);
        }
        Some(format!("Take the sounds off {area}"))
    });
}

pub(super) fn sound_card(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    if !area_parts::parts(editor, bundle).contains(&Part::Sound) {
        return;
    }
    let held = area_told::told(editor, bundle).and_then(|told| told.whole.clone());
    // The area's own place is made with the first sound, where the scene will write it: a place
    // of nothing is none the game takes.
    let node = match &held {
        Some((node, _)) => node.clone(),
        None => {
            let rows = nodes::bundle_of(editor, bundle).map_or(0, |read| read.nodes().len());
            format!("/{rows}")
        }
    };
    let mut place = held
        .as_ref()
        .map(|(_, place)| place.clone())
        .unwrap_or_default();
    let count = place.sounds.len();
    let sentence = format!("{count} sound{}", ui::words::plural(count));
    let path = format!("{}/sounds", file_pointer(bundle, &node));
    let id = egui::Id::new(("area sounds", bundle));
    let open = !ui.data(|data| data.get_temp::<bool>(id).unwrap_or(false));
    let mut taken = false;
    let mut turned = false;
    let changed = module_form(editor, bundle, &node, |cx| {
        let mut changed = FormChange::default();
        turned = FoldCard {
            id,
            title: "Sound where no place has its own",
            sentence: &sentence,
            state: FieldState::Empty,
            said: None,
            open,
            marked: false,
            room: FieldRoom::Narrow,
        }
        .show(
            ui,
            |ui| taken = controls::remove(ui, "the sounds").clicked(),
            |ui| changed = forms::of_type(ui, cx, &mut place.sounds, &path),
        )
        .turned;
        changed
    });
    if turned {
        ui.data_mut(|data| data.insert_temp(id, open));
    }
    if taken {
        area_parts::take_part(editor, bundle, Part::Sound);
    } else if changed.is_some_and(|changed| changed.is_some()) {
        match held {
            Some(_) => write_place(editor, bundle, &node, place, "Edit sounds of"),
            None if place.sounds.is_empty() => {}
            None => {
                let area = editor.name_of(bundle);
                nodes::change_scene(editor, bundle, |scene| {
                    let place = SceneNode::module(AreaModule::Place(place));
                    nodes::SceneTree::new(scene).append(vec![place]);
                    Some(format!("Add sounds to {area}"))
                });
            }
        }
    }
}

/// What the area's own place does, or, where the area has no such place, what can begin the script of
/// one.
pub(super) fn whens(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let held = area_told::told(editor, bundle).and_then(|told| told.whole.clone());
    if let Some((node, place)) = held {
        let path = file_pointer(bundle, &node);
        let mut module = AreaModule::Place(place);
        let changed = module_form(editor, bundle, &node, |cx| {
            inspect::what_it_does(ui, cx, &mut module, &path)
        });
        if let (Some(true), AreaModule::Place(place)) = (changed, module) {
            write_place(editor, bundle, &node, place, "Edit what happens in");
        }
        return;
    }
    let headings = Heading::of_a_place(editor.loaded().as_ref());
    if let Some(heading) = Heading::pick(ui, headings)
        && let Err(why) = add_when(editor, bundle, &heading)
    {
        editor.warn(why);
    }
}

/// Draws with `add` the forms of the module at `node` of the scene, then does what they asked for.
fn module_form<R>(
    editor: &mut Editor,
    bundle: &str,
    node: &str,
    add: impl FnOnce(&mut FormCx) -> R,
) -> Option<R> {
    let mut actions: Vec<FormAction> = Vec::new();
    let made = {
        let shapes = editor.shapes;
        let Editor {
            project,
            form,
            shapes: editor_shapes,
            ..
        } = editor;
        let project = project.as_ref()?;
        let table = table_of(bundle).unwrap_or(AreaDef::TABLE);
        let mut cx = FormCx::new(
            project,
            &shapes.scene_module,
            editor_shapes,
            form,
            &mut actions,
        )
        .editing(table, Some(bundle))
        .errors_of(&scene_file(bundle));
        add(&mut cx)
    };
    for action in actions {
        if let Err(error) = inspect::act_on_module(editor, bundle, node, action) {
            editor.warn(error);
        }
    }
    Some(made)
}

fn write_place(editor: &mut Editor, bundle: &str, node: &str, place: AreaPlace, verb: &str) {
    let area = editor.name_of(bundle);
    nodes::change_scene(editor, bundle, |scene| {
        *scene.module_mut(node)? = AreaModule::Place(place);
        Some(format!("{verb} {area}"))
    });
}

/// A warp between this area and another: the other area, and the node of the warp's scene.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct AreaWarp {
    pub area: String,
    pub node: String,
}

/// The warps of other areas that lead here, each by its area and its node there.
pub(super) fn warps_in(game: &GameState, bundle: &str, _: &OffFrame) -> Vec<AreaWarp> {
    let arrivals = pins::arrivals((&game.files, &game.usages, &game.reader), bundle);
    let grouped = (arrivals.iter())
        .filter_map(|arrival| scene_kept_in(&arrival.file))
        .any(|scene| table_of(scene) == Some(GroupDef::TABLE));
    let copied = (game.content.as_ref())
        .filter(|_| grouped)
        .map(|content| copied_warps_in(content, bundle))
        .unwrap_or_default();
    let mut warps: Vec<AreaWarp> = (arrivals.into_iter())
        .filter_map(|arrival| {
            let area = scene_kept_in(&arrival.file)?;
            (area != bundle && table_of(area) == Some(AreaDef::TABLE)).then(|| AreaWarp {
                area: area.to_owned(),
                node: scene_graph::node_pointer(&arrival.pointer),
            })
        })
        .chain(copied)
        .collect();
    warps.sort();
    warps.dedup();
    warps
}

/// The copies of saved groups in other areas that bring a warp leading here.
fn copied_warps_in(content: &Content, bundle: &str) -> Vec<AreaWarp> {
    let others = content
        .ids::<AreaDef>()
        .map(|area| area.path(content))
        .filter(|area| *area != bundle);
    others
        .flat_map(|area| {
            copied_warps(content, area)
                .into_iter()
                .filter(|warp| warp.area == bundle)
                .map(|warp| AreaWarp {
                    area: area.to_owned(),
                    node: warp.node,
                })
        })
        .collect()
}

/// The warps the copies of saved groups bring to the area at `bundle`, each by the area it leads
/// to and the node of its copy.
fn copied_warps(content: &Content, bundle: &str) -> Vec<AreaWarp> {
    let Some(area) = content.by_path::<AreaDef>(bundle) else {
        return Vec::new();
    };
    let laid = area::laid(content, area);
    (laid.iter())
        .filter(|placed| !placed.chain.is_empty())
        .filter_map(|placed| match &placed.module {
            LaidModule::Object(object) => Some((laid.origin_of(placed), object)),
            _ => None,
        })
        .flat_map(|(node, object)| {
            (warps::warp_destinations(&object.behaviour, content).into_iter()).map(|(area, _)| {
                AreaWarp {
                    area,
                    node: node.to_string(),
                }
            })
        })
        .collect()
}

/// The warps here that lead to other areas, each by the area it leads to and its node here.
pub(super) fn warps_out(snapshot: &AreaSnapshot, _: &OffFrame) -> Vec<AreaWarp> {
    let mut warps = Vec::new();
    for (id, module) in snapshot.doc.modules_by_id() {
        let does = module.behaviour().unwrap_or_default();
        let leads = warps::warp_destinations(&does, snapshot.reader.as_ref());
        warps.extend(
            (leads.into_iter())
                .filter(|(area, _)| *area != snapshot.bundle)
                .filter_map(|(area, _)| {
                    let node = snapshot.doc.pointer(id)?.to_owned();
                    Some(AreaWarp { area, node })
                }),
        );
    }
    let copied = copied_warps(&snapshot.content, &snapshot.bundle);
    warps.extend(
        copied
            .into_iter()
            .filter(|warp| warp.area != snapshot.bundle),
    );
    warps.sort();
    warps.dedup();
    warps
}

pub(super) fn warps(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let Some(warps) = area_told::warps(editor, bundle) else {
        return;
    };
    let came = rows_of(editor, ui, "Warps in", &warps.inward);
    let left = rows_of(editor, ui, "Warps out", &warps.outward);
    if let Some((warp, press)) = came {
        editor.follow(press, |editor| editor.open_row(AreaDef::TABLE, &warp.area));
        editor.select_nodes(&warp.area, vec![warp.node]);
    }
    if let Some((warp, _)) = left {
        let bounds = AreaSnapshot::for_bundle(editor, bundle)
            .and_then(|snapshot| snapshot.module_bounds(&warp.node));
        editor.select_nodes(bundle, vec![warp.node]);
        if let Some(bounds) = bounds {
            let view = editor.views.area.view_mut(&view_key(bundle));
            view.camera.frame(bounds.inflate(1.0, 1.0));
        }
    }
}

/// A row for each warp, the first under `heading`: the one whose arrow was pressed.
fn rows_of(
    editor: &Editor,
    ui: &mut Ui,
    heading: &str,
    warps: &[AreaWarp],
) -> Option<(AreaWarp, LinkPress)> {
    let project = editor.project.as_ref()?;
    let mut pressed = None;
    for (index, warp) in warps.iter().enumerate() {
        form::kv(ui, if index == 0 { heading } else { "" }, |ui| {
            ui::chip::plain(ui, name_of_thing(project, &warp.area));
            let arrow = controls::tool(ui, Mark::Arrow, "Go to the warp", true);
            if let Some(press) = link::pressed(&arrow) {
                pressed = Some((warp.clone(), press));
            }
        });
    }
    pressed
}
