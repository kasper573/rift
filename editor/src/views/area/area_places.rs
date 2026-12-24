//! What happens in an area and the doors of it: the place that is the whole area, which holds the
//! area's own behaviour and the sounds heard where no place has any, and the ways into the area
//! and out of it, worked out of every file that leads somewhere.

use std::collections::BTreeMap;

use engine::core::content::{Content, ContentFile, FolderReader, name_of, table_of};
use engine::core::script::{Arrow, EventKind, Node, ScriptDef, ScriptEvent, ScriptModule};
use engine::systems::GameSettings;
use engine::systems::area::object::{Entered, Left, Who};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::sky::TimeBegan;
use engine::systems::area::{AreaDef, AreaModule, AreaPlace, OBJECT_RUNNER, TimeOfDayName};
use ui::egui::{self, Ui};
use ui::field::{FieldRoom, FieldState};
use ui::fold::FoldCard;
use ui::glyph::Mark;
use ui::{controls, form, menu};

use super::area_parts::{self, Part};
use super::{AreaSnapshot, inspect, nodes, pins, view_key, warps};
use crate::app::Editor;
use crate::forms::{self, FormAction, FormChange, FormCx, name_of_thing};
use crate::project::{ContentEdit, Project, file_pointer, scene_file, scene_kept_in};
use crate::{rows, scene_graph};

/// A heading what happens at a place can stand under.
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

    fn event(&self) -> ScriptEvent {
        match self {
            Heading::Enters => ScriptEvent::new(Entered {
                by: Who::Characters,
            }),
            Heading::Leaves => ScriptEvent::new(Left {
                by: Who::Characters,
            }),
            Heading::Begins(time) => ScriptEvent::new(TimeBegan { time: time.clone() }),
        }
    }

    /// The headings a place can stand under: someone entering it or leaving it, and each time of
    /// the game's day beginning.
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

    fn answered_by(&self, script: &ScriptDef) -> bool {
        match self {
            Heading::Enters => script.answers(EventKind::of::<Entered>()),
            Heading::Leaves => script.answers(EventKind::of::<Left>()),
            Heading::Begins(time) => script.nodes.values().any(|node| {
                matches!(node, Node::On { event, .. }
                    if event.downcast_ref::<TimeBegan>().is_some_and(|began| began.time == *time))
            }),
        }
    }
}

/// The place that is the whole area, the first of the scene without an outline.
pub fn whole_place(editor: &Editor, bundle: &str) -> Option<(String, AreaPlace)> {
    let read = nodes::bundle_of(editor, bundle)?;
    let mut found = None;
    nodes::walk(read.nodes(), &mut |pointer, node| {
        if found.is_none()
            && let SceneNode::Module(module) = node
            && let AreaModule::Place(place) = &**module
            && place.outlines.is_empty()
        {
            found = Some((pointer.to_owned(), place.clone()));
        }
    });
    found
}

/// Has the area's own place answer `heading` with a script of its own, the place made where the
/// area has none, as one step. A heading already answered is left as it is.
pub fn add_when(editor: &mut Editor, bundle: &str, heading: &Heading) -> Result<(), String> {
    let place = whole_place(editor, bundle);
    let (node, scripts) = match &place {
        Some((node, place)) => (Some(node.as_str()), place.scripts.as_slice()),
        None => (None, [].as_slice()),
    };
    answer(editor, bundle, node, scripts, heading)
}

/// Has the place at `node` of the scene answer `heading` with a script of its own, as one step. A
/// heading already answered is left as it is.
pub fn add_when_to(
    editor: &mut Editor,
    bundle: &str,
    node: &str,
    heading: &Heading,
) -> Result<(), String> {
    let read = nodes::bundle_of(editor, bundle)
        .ok_or_else(|| format!("{} doesn't read", name_of(bundle)))?;
    let scripts = nodes::module(read.nodes(), node)
        .and_then(AreaModule::scripts)
        .cloned()
        .unwrap_or_default();
    answer(editor, bundle, Some(node), &scripts, heading)
}

/// Gives the place at `node`, which runs `scripts`, a script of its own that answers `heading`:
/// the place that is the whole area, made with it, where there is no `node`.
fn answer(
    editor: &mut Editor,
    bundle: &str,
    node: Option<&str>,
    scripts: &[ScriptModule],
    heading: &Heading,
) -> Result<(), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let answered = scripts.iter().any(|module| {
        (project.reader().path_of(module.script))
            .and_then(|path| project.read::<ScriptDef>(path).ok())
            .is_some_and(|script| heading.answered_by(&script))
    });
    if answered {
        return Ok(());
    }
    let read = nodes::bundle_of(editor, bundle)
        .ok_or_else(|| format!("{} doesn't read", name_of(bundle)))?;
    let mut edit = ContentEdit::new(format!("Add {}", heading.words()));
    let (reader, module) = heading_script(&mut edit, project, bundle, heading)?;
    let read = read.read_among(&project.reader(), &reader)?;
    read.write_in(&mut edit, &reader, bundle, |scene| match node {
        Some(node) => {
            if let Some(scripts) = scene.module_mut(node).and_then(AreaModule::scripts_mut) {
                scripts.push(module);
            }
        }
        None => {
            let place = AreaPlace {
                scripts: vec![module],
                ..AreaPlace::default()
            };
            let place = SceneNode::module(AreaModule::Place(place));
            nodes::SceneTree::new(scene).append("", vec![place]);
        }
    })?;
    editor.try_apply(edit)
}

/// A script beside `bundle` that answers `heading` with nothing under it yet, written into `edit`:
/// what reads the files with it, and the module that names it there.
pub(super) fn heading_script(
    edit: &mut ContentEdit,
    project: &Project,
    bundle: &str,
    heading: &Heading,
) -> Result<(FolderReader, ScriptModule), String> {
    let on = Node::On {
        event: heading.event(),
        next: Arrow::default(),
    };
    let file = rows::name_from(&format!("{} {}", name_of(bundle), heading.words()));
    let (_, reader, script) = rows::new_script(
        edit,
        project,
        bundle,
        &file,
        OBJECT_RUNNER,
        BTreeMap::from([("heading".to_owned(), on)]),
    )?;
    let module = ScriptModule {
        script,
        values: BTreeMap::new(),
    };
    Ok((reader, module))
}

/// How many sounds the area's own place holds: none where the area has no such place.
pub(super) fn sound_count(editor: &Editor, bundle: &str) -> Option<usize> {
    whole_place(editor, bundle).map(|(_, place)| place.sounds.len())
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
        && place.scripts.is_empty();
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
    let held = whole_place(editor, bundle);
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
            about: None,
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
                    nodes::SceneTree::new(scene).append("", vec![place]);
                    Some(format!("Add sounds to {area}"))
                });
            }
        }
    }
}

/// What the area's own place does, and the headings that can be added to it.
pub(super) fn whens(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    if let Some((node, mut place)) = whole_place(editor, bundle)
        && !place.scripts.is_empty()
    {
        let path = file_pointer(bundle, &node);
        let changed = module_form(editor, bundle, &node, |cx| {
            inspect::what_it_does(ui, cx, &mut place.scripts, &node, &path)
        });
        if changed == Some(true) {
            write_place(editor, bundle, &node, place, "Edit what happens in");
        }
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

/// A door between this area and another: the other area, and the node of the door's scene.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Way {
    pub area: String,
    pub node: String,
}

/// The doors of other areas that lead here, each by its area and its node there.
pub fn ways_in(editor: &Editor, bundle: &str) -> Vec<Way> {
    let mut ways: Vec<Way> = pins::arrivals(editor, bundle)
        .into_iter()
        .filter_map(|arrival| {
            let area = scene_kept_in(&arrival.file)?;
            (area != bundle && table_of(area) == Some(AreaDef::TABLE)).then(|| Way {
                area: area.to_owned(),
                node: scene_graph::node_pointer(&arrival.pointer),
            })
        })
        .collect();
    ways.sort();
    ways.dedup();
    ways
}

/// The doors here that lead to other areas, each by the area it leads to and its node here.
pub fn ways_out(snapshot: &AreaSnapshot) -> Vec<Way> {
    let mut ways = Vec::new();
    nodes::walk(snapshot.nodes(), &mut |pointer, node| {
        let SceneNode::Module(module) = node else {
            return;
        };
        let scripts = module.scripts().map_or(&[][..], Vec::as_slice);
        let leads = warps::warp_destinations(scripts, snapshot.reader.as_ref());
        ways.extend(
            (leads.into_iter())
                .filter(|(area, _)| *area != snapshot.bundle)
                .map(|(area, _)| Way {
                    area,
                    node: pointer.to_owned(),
                }),
        );
    });
    ways.sort();
    ways.dedup();
    ways
}

pub(super) fn ways(editor: &mut Editor, ui: &mut Ui, bundle: &str) {
    let inward = ways_in(editor, bundle);
    let outward = AreaSnapshot::for_bundle(editor, bundle)
        .map(|snapshot| ways_out(&snapshot))
        .unwrap_or_default();
    let came = rows_of(editor, ui, "Ways in", &inward);
    let left = rows_of(editor, ui, "Ways out", &outward);
    if let Some(way) = came {
        editor.open_row(AreaDef::TABLE, &way.area);
        nodes::select(editor, &way.area, vec![way.node]);
    }
    if let Some(way) = left {
        let bounds = AreaSnapshot::for_bundle(editor, bundle)
            .and_then(|snapshot| snapshot.module_bounds(&way.node));
        nodes::select(editor, bundle, vec![way.node]);
        if let Some(bounds) = bounds {
            let view = editor.views.area.view_mut(&view_key(bundle));
            view.camera.frame(bounds.inflate(1.0, 1.0));
        }
    }
}

/// A row for each way, the first under `heading`: the one whose arrow was pressed.
fn rows_of(editor: &Editor, ui: &mut Ui, heading: &str, ways: &[Way]) -> Option<Way> {
    let project = editor.project.as_ref()?;
    let mut pressed = None;
    for (index, way) in ways.iter().enumerate() {
        form::kv(ui, if index == 0 { heading } else { "" }, |ui| {
            ui::chip::plain(ui, name_of_thing(project, &way.area));
            if controls::tool(ui, Mark::Arrow, "Go to the door", true).clicked() {
                pressed = Some(way.clone());
            }
        });
    }
    pressed
}
