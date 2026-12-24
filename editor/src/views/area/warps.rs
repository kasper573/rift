//! Doors: a place that sends whoever enters it to a place in another area, with its other end
//! there. What a door does is written as the script its place runs; [`door_step`] is the one
//! place that knows how.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::draw::{DrawCx, DrawnChange, Gesture, Laid, Lays, Refused, box_outline};
use super::{AreaSnapshot, nodes};
use crate::app::Editor;
use crate::forms::put_at;
use crate::project::{ContentEdit, IdPaths, Project};
use crate::rows;
use crate::tabs::file_title;
use engine::core::content::{Content, ContentFile, ContentScope, Over, table_of};
use engine::core::geometry::inside_outline;
use engine::core::ground::{self, GroundSize};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::script::{
    Arrow, Fill, Node, PlaceValue, ScriptDef, ScriptEffect, ScriptEvent, ScriptId, ScriptModule,
    VarValue, Variable, VariableType,
};
use engine::core::units::{Degrees, Meters, Storey};
use engine::field;
use engine::systems::area::object::{Entered, Who};
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::scene::{SceneGroup, SceneNode};
use engine::systems::area::warp::Warp;
use engine::systems::area::{
    self, AreaDef, AreaModule, AreaPlace, OBJECT_RUNNER, ObjectShape, Place, Thing,
};
use engine::systems::area_instance::effect::{EnterInstance, LeaveInstance};
use engine::systems::interact::ThingUse;
use engine::systems::reward::Reward;

/// How wide and deep the place of a door is.
pub const DOOR_PLACE: (Meters, Meters) = (Meters(2.0), Meters(1.0));

/// How far outside a door's middle whoever comes through it arrives.
const OUTSIDE: f64 = 1.5;

/// Where a door leads: an area of the game, or one made with the door, by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeadsTo {
    Area(String),
    NewArea(String),
}

/// What is set on the card of a door: where it leads, what marks it, and where leaving a private
/// copy comes back to.
#[derive(Clone, Debug, Default)]
pub struct DoorCard {
    pub leads_to: Option<LeadsTo>,
    /// The prop that marks each end, by its path: the one most of the game's doors use until one
    /// is chosen.
    pub marked_by: Option<String>,
    /// Whether nothing marks the door, chosen over the game's own mark.
    pub unmarked: bool,
    pub back_to: Option<Pos<Meters>>,
}

impl DoorCard {
    /// The prop that marks the door, by its path: the one chosen, else the one most of the
    /// game's doors use.
    pub fn mark(&self, content: &Content) -> Option<String> {
        if self.unmarked {
            return None;
        }
        self.marked_by.clone().or_else(|| usual_mark(content))
    }
}

/// A door a gesture lays: the group at this end, which a click's ghost shows, and what its other
/// end takes.
#[derive(Clone)]
pub struct DoorPlan {
    /// The group laid here, its place not saying yet where it leads.
    pub here: SceneNode,
    leads_to: LeadsTo,
    mark: Option<String>,
    at: Pos<Meters>,
    turn: Degrees,
    back_to: Option<Pos<Meters>>,
    /// What the area it is laid in is called, which its other end is named after.
    here_name: String,
}

/// What a door does when someone enters its place.
enum DoorStep {
    /// Sends them to a place.
    SendTo(Place),
    /// Lets them into a private copy of the area of `to`, leaving which comes back to `back`.
    EnterCopy { to: Place, back: Place },
    /// Sends them out of the private copy they are in.
    WayOut,
}

/// The card of a door to another area: a click lays one with its other end, a drag the same
/// turned to face where it ends, and Ctrl takes the door under the pointer, never its other end.
pub fn door(gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = *gesture
        .points
        .first()
        .ok_or_else(|| Refused::because("The gesture names no point"))?;
    if gesture.take_away {
        return door_at(cx, at)
            .map(|(pointer, name)| {
                Lays::one(DrawnChange::Remove(pointer), format!("takes away {name}"))
            })
            .ok_or_else(|| Refused::because("No door stands here to take away"));
    }
    if table_of(cx.bundle) != Some(AreaDef::TABLE) {
        return Err(Refused::because("A door leads from an area: lay it in one"));
    }
    let leads_to =
        (cx.card.door.leads_to.clone()).ok_or_else(|| Refused::because("Say where it leads"))?;
    let there = match &leads_to {
        LeadsTo::Area(path) if path == cx.bundle => {
            return Err(Refused::because("A door leads to another area"));
        }
        LeadsTo::Area(path) => cx
            .names
            .get(path)
            .cloned()
            .unwrap_or_else(|| file_title(path).to_owned()),
        LeadsTo::NewArea(name) if name.trim().is_empty() => {
            return Err(Refused::because("Say what the new area is called"));
        }
        LeadsTo::NewArea(name) => name.trim().to_owned(),
    };
    let turn = match gesture.points.as_slice() {
        [from, to] if from.distance_to(*to) > 0.25 => {
            let toward = *to - *from;
            Degrees(((-toward.x).atan2(toward.y).to_degrees() as f32).rem_euclid(360.0))
        }
        _ => cx.card.turn,
    };
    let mark = cx.card.door.mark(cx.content);
    let prop = match &mark {
        Some(path) => Some(
            cx.reader
                .id_of::<PropDef>(path)
                .ok_or_else(|| Refused::because("What marks the door doesn't load"))?,
        ),
        None => None,
    };
    let size = (cx.card.click_lays).unwrap_or(Size::new(DOOR_PLACE.0.0, DOOR_PLACE.1.0));
    let siblings = nodes::children_in(cx.nodes, cx.card.goes_into.as_deref().unwrap_or(""))
        .unwrap_or_default();
    let name = nodes::free_name(&format!("Door to {there}"), siblings);
    let here = end_group(cx.content, name.clone(), at, turn, size, prop, Vec::new());
    let mut lays = Lays::one(
        DrawnChange::Door(Box::new(DoorPlan {
            here,
            leads_to,
            mark,
            at,
            turn,
            back_to: cx.card.door.back_to,
            here_name: (cx.names.get(cx.bundle).cloned())
                .unwrap_or_else(|| file_title(cx.bundle).to_owned()),
        })),
        name,
    );
    if prop.is_none() {
        lays = lays.noting("no mark: players won't see it");
    }
    Ok(lays)
}

impl DoorPlan {
    /// Writes both ends into `edit`: this end into the group at `folder` of the area at
    /// `bundle`, the other into the area it leads to, which is made first where it is new, and
    /// the script either end runs where the game has none yet.
    pub fn write(
        &self,
        editor: &Editor,
        edit: &mut ContentEdit,
        bundle: &str,
        folder: &str,
    ) -> Result<(), String> {
        let project = editor.project.as_ref().ok_or("no folder is open")?;
        let content = (project.content.clone()).ok_or("The game doesn't load")?;
        let there_path = match &self.leads_to {
            LeadsTo::Area(path) => path.clone(),
            LeadsTo::NewArea(name) => {
                let path = rows::place_for(project, AreaDef::TABLE, name)
                    .ok_or("An area can't go by that name")?;
                crate::make::content_file(edit, project, AreaDef::TABLE, &path, name.trim())?;
                sized(edit, project, &path)?;
                path
            }
        };
        let made = project.reader_after(edit);
        let there_def = made
            .read::<AreaDef>(&there_path)
            .map_err(|_| format!("{} doesn't read", file_title(&there_path)))?;
        let private = there_def.private.is_some();
        let wanted: &[TakenBy] = if private {
            &[enters_copy, leads_out]
        } else {
            &[sends_to]
        };
        let mut scripts = Vec::new();
        for (wanted, name) in wanted.iter().zip(if private {
            ["door_in", "way_out"]
        } else {
            ["door", "door"]
        }) {
            scripts.push(match door_script(&content, *wanted) {
                Some(found) => found,
                None => new_door_script(edit, project, bundle, name, private, scripts.len())?,
            });
        }
        let reader = project.reader();
        let after = project.reader_after(edit);
        let id = |path: &str| {
            after
                .id_of::<AreaDef>(path)
                .ok_or_else(|| format!("{} doesn't read", file_title(path)))
        };
        let (here_id, there_id) = (id(bundle)?, id(&there_path)?);
        let script = |(path, _): &(String, Vec<String>)| {
            after
                .id_of::<ScriptDef>(path)
                .ok_or_else(|| format!("{} doesn't read", file_title(path)))
        };
        let arrives = match &self.leads_to {
            LeadsTo::NewArea(_) => middle_of(&there_def),
            LeadsTo::Area(path) => {
                let loaded = content
                    .by_path::<AreaDef>(path)
                    .ok_or_else(|| format!("{} doesn't load", file_title(path)))?;
                let there = area::load(&content, loaded);
                let start = (project.settings().ok())
                    .filter(|settings| reader.path_of(settings.start.area) == Some(path.as_str()))
                    .map_or_else(|| middle_of(&there_def), |settings| settings.start.at);
                there
                    .walk()
                    .nearest_where(start, there.bodies.spacing(), |_| true)
                    .ok_or_else(|| format!("{} has no ground to walk on", file_title(path)))?
            }
        };
        let size = Size::new(DOOR_PLACE.0.0, DOOR_PLACE.1.0);
        let there_at = arrives + Offset::new(0.0, -OUTSIDE);
        let outside = self.at + self.turn.rotate(Offset::new(0.0, OUTSIDE));
        let back = match self.back_to {
            Some(back) => back,
            None => {
                let here = content
                    .by_path::<AreaDef>(bundle)
                    .map(|loaded| area::load(&content, loaded));
                let door = Rect::new(
                    self.at - Offset::new(size.width / 2.0, size.width / 2.0),
                    Size::new(size.width, size.width),
                );
                here.and_then(|here| {
                    here.walk()
                        .nearest_where(outside, here.bodies.spacing(), |at| !door.contains(at))
                })
                .unwrap_or(outside)
            }
        };
        let (to, back) = (
            Place::ground(there_id, arrives),
            Place::ground(here_id, back),
        );
        let (here_step, there_step) = if private {
            (DoorStep::EnterCopy { to, back }, DoorStep::WayOut)
        } else {
            (DoorStep::SendTo(to), DoorStep::SendTo(back))
        };
        let here_does = door_step(script(&scripts[0])?, &scripts[0].1, here_step);
        let other = scripts.last().ok_or("The door has no script")?;
        let there_does = door_step(script(other)?, &other.1, there_step);
        let prop = match &self.mark {
            Some(path) => after.id_of::<PropDef>(path),
            None => None,
        };
        let mut here = self.here.clone();
        if let SceneNode::Group(group) = &mut here {
            for child in &mut group.children {
                let SceneNode::Module(module) = child else {
                    continue;
                };
                match module.as_mut() {
                    AreaModule::Place(place) => place.scripts = here_does.clone(),
                    AreaModule::Thing(thing) => thing.prop = prop,
                    _ => {}
                }
            }
        }
        let here_name = &self.here_name;
        let read = |path: &str| -> Result<nodes::SceneBundle, String> {
            match nodes::bundle_in(project, path) {
                Some(read) => read.read_among(&reader, &after),
                None => Ok(nodes::SceneBundle::Area(std::sync::Arc::new(
                    after
                        .read::<AreaDef>(path)
                        .map_err(|_| format!("{} doesn't read", file_title(path)))?,
                ))),
            }
        };
        let there_read = read(&there_path)?;
        let there_name = nodes::free_name(&format!("Door to {here_name}"), there_read.nodes());
        let there = end_group(
            &content,
            there_name,
            there_at,
            Degrees(0.0),
            size,
            prop,
            there_does,
        );
        there_read.write_in(edit, &after, &there_path, |scene| {
            nodes::SceneTree::new(scene).append("", vec![there]);
        })?;
        read(bundle)?.write_in(edit, &after, bundle, |scene| {
            nodes::SceneTree::new(scene).append(folder, vec![here]);
        })
    }
}

/// Gives the area just made at `path` in `edit` the smallest ground an area has, which is all a
/// new area lacks to be one: its size is its own to state, and grows from there on its page.
fn sized(edit: &mut ContentEdit, project: &Project, path: &str) -> Result<(), String> {
    let made = project.reader_after(edit);
    let doesnt_read = || format!("{} doesn't read", file_title(path));
    let mut laid = made.laid_json(path).ok_or_else(doesnt_read)?;
    let smallest = GroundSize {
        width: ground::MIN_SIDE,
        height: ground::MIN_SIDE,
    };
    put_at(
        &mut laid,
        field!(AreaDef, size),
        Some(made.to_json(&smallest)?),
    );
    let own = engine::systems::registry().own_fields(AreaDef::TABLE, laid);
    let stated = made.stating(path, &own).ok_or_else(doesnt_read)?;
    edit.hold(path, stated);
    Ok(())
}

/// The middle of the ground of `area`.
fn middle_of(area: &AreaDef) -> Pos<Meters> {
    Pos::new(
        f64::from(area.size.width) / 2.0,
        f64::from(area.size.height) / 2.0,
    )
}

/// One end of a door: a group named `name` holding its place, `size` across round `at` and
/// turned `turn`, which does `does`, and its mark where it has one.
fn end_group(
    content: &Content,
    name: String,
    at: Pos<Meters>,
    turn: Degrees,
    size: Size<Meters>,
    mark: Option<PropId>,
    does: Vec<ScriptModule>,
) -> SceneNode {
    let half = Offset::new(size.width / 2.0, size.height / 2.0);
    let outline = box_outline(Rect::new(Pos::new(0.0, 0.0) - half, size))
        .into_iter()
        .map(|corner| at + turn.rotate(corner.to_vector()))
        .collect();
    let mut children = vec![SceneNode::module(AreaModule::Place(AreaPlace {
        outlines: vec![outline],
        scripts: does,
        ..AreaPlace::default()
    }))];
    if mark.is_some() {
        children.push(SceneNode::module(AreaModule::Thing(Thing {
            name: None,
            prop: mark,
            at,
            turn,
            scale: 1.0,
            storey: Storey::GROUND,
            lift: Meters(0.0),
            light: None,
            when: None,
            used: Some(Over::whole(
                &ContentScope::of(content),
                &ThingUse::default(),
            )),
            scripts: Vec::new(),
        })));
    }
    SceneNode::Group(SceneGroup {
        name: Some(name),
        children,
    })
}

/// What the place of a door runs to do `step`: the script at `script`, told the places `step`
/// names through the variables `takes`, in the order the script takes them.
fn door_step(script: ScriptId, takes: &[String], step: DoorStep) -> Vec<ScriptModule> {
    let places = match step {
        DoorStep::SendTo(to) => vec![to],
        DoorStep::EnterCopy { to, back } => vec![to, back],
        DoorStep::WayOut => Vec::new(),
    };
    let values: BTreeMap<String, VarValue> = (takes.iter().cloned())
        .zip(
            places
                .into_iter()
                .map(|place| VarValue::Place(PlaceValue::new(place))),
        )
        .collect();
    vec![ScriptModule { script, values }]
}

/// What tells a script that is one end of a door of some kind: the variables it takes, where it
/// is one.
type TakenBy = fn(&ScriptDef) -> Option<Vec<String>>;

/// The script among the game's that is what `wanted` asks for, by its path, with the variables
/// `wanted` says it takes: the first by path where there are several.
fn door_script(content: &Content, wanted: TakenBy) -> Option<(String, Vec<String>)> {
    content
        .table::<ScriptDef>()
        .iter()
        .filter_map(|(id, def)| Some((id.path(content).to_owned(), wanted(def)?)))
        .min_by(|a, b| a.0.cmp(&b.0))
}

/// The one thing `script` does when someone enters what runs it: none where it does anything
/// else, or more.
fn on_entering(script: &ScriptDef) -> Option<&ScriptEffect> {
    if script.runs_on != OBJECT_RUNNER || script.nodes.len() != 2 {
        return None;
    }
    let mut does = None;
    let mut entered = false;
    for node in script.nodes.values() {
        match node {
            Node::On { event, .. } if event.downcast_ref::<Entered>().is_some() => entered = true,
            Node::Effect(effect) => does = Some(effect),
            _ => return None,
        }
    }
    does.filter(|_| entered)
}

/// The variable a place is filled from, where it is one.
fn var_of(fill: &Fill<Place>) -> Option<String> {
    match fill {
        Fill::Var { var } => Some(var.clone()),
        Fill::Const(_) => None,
    }
}

/// Whether `script` sends whoever enters to a place it is told, and through which variable.
fn sends_to(script: &ScriptDef) -> Option<Vec<String>> {
    let warp = on_entering(script)?.downcast_ref::<Warp>()?;
    Some(vec![var_of(&warp.to)?])
}

/// Whether `script` lets whoever enters into a private copy it is told, to come back to a place
/// it is told, and through which variables.
fn enters_copy(script: &ScriptDef) -> Option<Vec<String>> {
    let enters = on_entering(script)?.downcast_ref::<EnterInstance>()?;
    Some(vec![var_of(&enters.to)?, var_of(&enters.return_to)?])
}

/// Whether `script` sends whoever enters out of the private copy they are in.
pub(super) fn leads_out(script: &ScriptDef) -> Option<Vec<String>> {
    on_entering(script)?
        .downcast_ref::<LeaveInstance>()
        .map(|_| Vec::new())
}

/// Writes into `edit` the script a door runs, beside the area at `beside`: into a private copy
/// and out of one for the first and the second of a `private` door, else to a place. Gives its
/// path and the variables it takes.
fn new_door_script(
    edit: &mut ContentEdit,
    project: &Project,
    beside: &str,
    name: &str,
    private: bool,
    nth: usize,
) -> Result<(String, Vec<String>), String> {
    let place = Variable {
        ty: VariableType::Place,
        table: None,
        default: None,
    };
    let var = |name: &str| Fill::Var {
        var: name.to_owned(),
    };
    let (takes, does): (&[&str], ScriptEffect) = match (private, nth) {
        (false, _) => (
            &["to"],
            ScriptEffect::new(Warp {
                who: None,
                to: var("to"),
                next: Arrow::default(),
            }),
        ),
        (true, 0) => (
            &["to", "return_to"],
            ScriptEffect::new(EnterInstance {
                who: None,
                to: var("to"),
                rewards: Reward::default(),
                return_to: var("return_to"),
                next: Arrow::default(),
                refused: Arrow::default(),
            }),
        ),
        (true, _) => (
            &[],
            ScriptEffect::new(LeaveInstance {
                who: None,
                next: Arrow::default(),
            }),
        ),
    };
    let mut entered = Arrow::default();
    entered.point(Some("does"));
    let script = ScriptDef {
        variables: (takes.iter())
            .map(|name| ((*name).to_owned(), place.clone()))
            .collect(),
        nodes: BTreeMap::from([
            (
                "entered".to_owned(),
                Node::On {
                    event: ScriptEvent::new(Entered {
                        by: Who::Characters,
                    }),
                    next: entered,
                },
            ),
            ("does".to_owned(), Node::Effect(does)),
        ]),
        ..ScriptDef::running_on(OBJECT_RUNNER)
    };
    let path = rows::new_path(
        &project.files.with(&edit.changes),
        beside.rsplit_once('/').map_or("", |(folder, _)| folder),
        ScriptDef::TABLE,
        name,
    );
    edit.write_content(project, &path, &script)?;
    Ok((path, takes.iter().map(|name| (*name).to_owned()).collect()))
}

/// Whether `module` is a door: a place that sends whoever enters it to a place.
pub(crate) fn is_door(module: &AreaModule, paths: &impl IdPaths) -> bool {
    match module {
        AreaModule::Place(place) => !warp_destinations(&place.scripts, paths).is_empty(),
        _ => false,
    }
}

/// The door round `at`: the group that holds its place, else the place itself, by where it is
/// written, with what it is called.
fn door_at(cx: &DrawCx, at: Pos<Meters>) -> Option<(String, String)> {
    let (pointer, place) = cx.modules().find_map(|(pointer, module)| match module {
        AreaModule::Place(place)
            if is_door(module, cx.reader)
                && place
                    .outlines
                    .iter()
                    .any(|outline| inside_outline(outline, at)) =>
        {
            Some((pointer, place))
        }
        _ => None,
    })?;
    let group = nodes::place_of(pointer)
        .map(|(folder, _)| folder)
        .filter(|folder| {
            nodes::node(cx.nodes, folder).is_some_and(|node| {
                nodes::is_group(node)
                    && nodes::modules(node.children()).iter().all(|held| {
                        matches!(held.module, AreaModule::Place(_) | AreaModule::Thing(_))
                    })
                    && node.children().len() <= 2
            })
        });
    Some(match group {
        Some(folder) => (
            folder.to_owned(),
            nodes::node(cx.nodes, folder)
                .and_then(SceneNode::name)
                .unwrap_or("the door")
                .to_owned(),
        ),
        None => (
            pointer.to_owned(),
            place.name.clone().unwrap_or_else(|| "the door".to_owned()),
        ),
    })
}

/// The prop that marks most of the game's doors, by its path: what stands, alone, in a group
/// with a door's place. The first by path where several mark as many.
pub(crate) fn usual_mark(content: &Content) -> Option<String> {
    let mut marks: HashMap<&str, usize> = HashMap::new();
    for area in content.table::<AreaDef>().rows() {
        nodes::walk(&area.scene, &mut |_, node| {
            let SceneNode::Group(group) = node else {
                return;
            };
            let mut things = group.children.iter().filter_map(|child| match child {
                SceneNode::Module(module) => match module.as_ref() {
                    AreaModule::Thing(thing) => Some(thing),
                    _ => None,
                },
                SceneNode::Group(_) => None,
            });
            let door = group.children.iter().any(|child| match child {
                SceneNode::Module(module) => is_door(module, content),
                SceneNode::Group(_) => false,
            });
            if let (true, Some(thing), None) = (door, things.next(), things.next())
                && let Some(prop) = thing.prop
            {
                *marks.entry(prop.path(content)).or_default() += 1;
            }
        });
    }
    marks
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)))
        .map(|(path, _)| path.to_owned())
}

/// Every place `scripts` lead to, by the path of its area and its ground.
pub(crate) fn warp_destinations(
    scripts: &[ScriptModule],
    paths: &impl IdPaths,
) -> Vec<(String, Pos<Meters>)> {
    scripts
        .iter()
        .flat_map(|script| script.values.values())
        .filter_map(|value| match value {
            VarValue::Place(place) => {
                let place = crate::views::script::nodes::place_of(place);
                Some((paths.path_of(place.area)?.to_owned(), place.at))
            }
            _ => None,
        })
        .collect()
}

/// Whether the area at `to` has a door that leads to the one at `here`: one that doesn't read is
/// taken to have it, so nothing is laid into it.
pub(crate) fn has_way_back(project: &Project, here: &str, to: &str) -> bool {
    let Some(there) = nodes::bundle_in(project, to) else {
        return true;
    };
    let reader = project.reader();
    nodes::modules(there.nodes()).iter().any(|module| {
        (module.module.scripts()).is_some_and(|scripts| {
            warp_destinations(scripts, reader.as_ref())
                .iter()
                .any(|(area, _)| area == here)
        })
    })
}

/// Lays the other end of the door at `node` again in the area it leads to, as one step: a door
/// marked alike beside where this one arrives, which sends back to just outside this one.
pub(crate) fn return_door(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    match door_back(editor, frame, node) {
        Ok((edit, said)) => {
            if editor.apply(edit) {
                editor.tell(said);
            }
        }
        Err(why) => editor.warn(why),
    }
}

fn door_back(
    editor: &Editor,
    frame: &AreaSnapshot,
    node: &str,
) -> Result<(ContentEdit, String), String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let content = (project.content.clone()).ok_or("The game doesn't load")?;
    let reader = project.reader();
    let nowhere = "It leads nowhere to come back from";
    let (place, mark) = door_end(frame, node).ok_or(nowhere)?;
    let bounds = (place.outlines.iter().flatten().copied())
        .fold(None::<Rect<Meters>>, |held, corner| {
            let at = Rect::new(corner, Size::zero());
            Some(held.map_or(at, |held| held.union(&at)))
        })
        .ok_or(nowhere)?;
    let (there_path, arrives) = warp_destinations(&place.scripts, reader.as_ref())
        .into_iter()
        .next()
        .ok_or(nowhere)?;
    let doesnt_read = |path: &str| format!("{} doesn't read", file_title(path));
    let there_def = (project.read::<AreaDef>(&there_path)).map_err(|_| doesnt_read(&there_path))?;
    let private = there_def.private.is_some();
    let here = (content.by_path::<AreaDef>(&frame.bundle))
        .and_then(|here| area::loaded(&content, here))
        .ok_or_else(|| doesnt_read(&frame.bundle))?;
    let door = ObjectShape::Outlines(place.outlines.clone().into());
    let back = here
        .walk()
        .nearest_where(bounds.center(), here.bodies.spacing(), |at| {
            !door.covers(at) && !here.doorways.iter().any(|warp| warp.shape.covers(at))
        })
        .ok_or("No ground to walk on outside the door to come back to")?;
    let here_name = (frame.names.get(&frame.bundle).cloned())
        .unwrap_or_else(|| file_title(&frame.bundle).to_owned());
    let mut edit = ContentEdit::new(format!("Door back to {here_name}"));
    let (wanted, name): (TakenBy, &str) = if private {
        (leads_out, "way_out")
    } else {
        (sends_to, "door")
    };
    let (script, takes) = match door_script(&content, wanted) {
        Some(found) => found,
        None => new_door_script(&mut edit, project, &frame.bundle, name, private, 1)?,
    };
    let after = project.reader_after(&edit);
    let script = (after.id_of::<ScriptDef>(&script)).ok_or_else(|| doesnt_read(&script))?;
    let here_id =
        (after.id_of::<AreaDef>(&frame.bundle)).ok_or_else(|| doesnt_read(&frame.bundle))?;
    let step = if private {
        DoorStep::WayOut
    } else {
        DoorStep::SendTo(Place::ground(here_id, back))
    };
    let there_read = (nodes::bundle_in(project, &there_path))
        .ok_or_else(|| doesnt_read(&there_path))?
        .read_among(&reader, &after)?;
    let there = end_group(
        &content,
        nodes::free_name(&format!("Door to {here_name}"), there_read.nodes()),
        arrives + Offset::new(0.0, -OUTSIDE),
        Degrees(0.0),
        Size::new(DOOR_PLACE.0.0, DOOR_PLACE.1.0),
        mark,
        door_step(script, &takes, step),
    );
    there_read.write_in(&mut edit, &after, &there_path, |scene| {
        nodes::SceneTree::new(scene).append("", vec![there]);
    })?;
    let there_name = (frame.names.get(&there_path).cloned())
        .unwrap_or_else(|| file_title(&there_path).to_owned());
    Ok((edit, format!("The door back stands in {there_name}")))
}

/// The end of a door at `node`, the door's place or the group that holds it: the place, and the
/// prop that marks it where the group holds one.
fn door_end<'a>(frame: &'a AreaSnapshot, node: &str) -> Option<(&'a AreaPlace, Option<PropId>)> {
    let found = frame.scene_node(node)?;
    let held: Vec<&AreaModule> = match found {
        SceneNode::Module(module) => vec![module.as_ref()],
        SceneNode::Group(group) => (group.children.iter())
            .filter_map(|child| match child {
                SceneNode::Module(module) => Some(module.as_ref()),
                SceneNode::Group(_) => None,
            })
            .collect(),
    };
    let place = held.iter().find_map(|module| match module {
        AreaModule::Place(place) if is_door(module, frame.reader.as_ref()) => Some(place),
        _ => None,
    })?;
    let mark = held.iter().find_map(|module| match module {
        AreaModule::Thing(thing) => thing.prop,
        _ => None,
    });
    Some((place, mark))
}

/// The names the objects of `placed` go by.
pub(crate) fn object_names(placed: &[area::group::Flattened]) -> HashSet<String> {
    area::objects(placed)
        .filter_map(|(_, object)| object.name.clone())
        .collect()
}
