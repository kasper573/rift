//! Warps: a place that sends whoever enters it to a place in another area, with its other end
//! there. [`WarpStep::script`] is the one place that knows how a warp says it.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use super::draw::{DrawCx, DrawnChange, Gesture, Laid, Lays, Refused, box_outline};
use super::{AreaSnapshot, nodes};
use crate::app::Editor;
use crate::does::wiring;
use crate::forms::put_at;
use crate::names::{Naming, title_of_file};
use crate::project::{ContentEdit, IdPaths, Project};
use crate::rows;
use engine::core::content::{Content, ContentFile, ContentScope, GameFact, Over, table_of};
use engine::core::geometry::inside_outline;
use engine::core::ground::{self, GroundSize};
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::script::{Behaviour, Facts, Formula, Handed, NEXT, NodeDoes, Script};
use engine::core::units::{Degrees, Meters};
use engine::core::work::OffFrame;
use engine::field;
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::scene::{SceneGroup, SceneNode};
use engine::systems::area::steps::{Destination, SendToStep, WhenEntered, Where};
use engine::systems::area::{
    self, AREA_RUNNER, Area, AreaDef, AreaModule, AreaModuleKind, AreaPlace, ObjectShape, Place,
    Thing,
};
use engine::systems::area_instance::steps::EnterInstanceStep;
use engine::systems::interact::ThingUse;

/// How wide and deep the place of a warp is.
pub const WARP_PLACE: (Meters, Meters) = (Meters(2.0), Meters(1.0));

/// How far outside a warp's middle whoever comes through it arrives.
const OUTSIDE: f64 = 1.5;

/// Where a warp leads: an area of the game, or one made with the warp, by its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeadsTo {
    Area(String),
    NewArea(String),
}

/// What is set on the card of a warp: where it leads, what marks it, and where leaving a private
/// copy comes back to.
#[derive(Clone, Debug, Default)]
pub struct WarpCard {
    pub leads_to: Option<LeadsTo>,
    /// The prop that marks each end, by its path: the one most of the game's warps use until one
    /// is chosen.
    pub marked_by: Option<String>,
    /// Whether nothing marks the warp, chosen over the game's own mark.
    pub unmarked: bool,
    pub back_to: Option<Pos<Meters>>,
}

impl WarpCard {
    /// The prop that marks the warp, by its path: the one chosen, else the one most of the
    /// game's warps use.
    pub fn mark(&self, content: &Content) -> Option<String> {
        if self.unmarked {
            return None;
        }
        self.marked_by.clone().or_else(|| usual_mark(content))
    }

    /// Goes along with the files it names, where `moved` tells they went.
    pub(super) fn follow(&mut self, moved: &dyn Fn(&str) -> Option<String>) {
        let leads_to = self.leads_to.iter_mut().filter_map(|to| match to {
            LeadsTo::Area(path) => Some(path),
            LeadsTo::NewArea(_) => None,
        });
        for path in leads_to.chain(&mut self.marked_by) {
            if let Some(to) = moved(path) {
                *path = to;
            }
        }
    }
}

/// A warp a gesture lays: the group at this end, which a click's ghost shows, and what its other
/// end takes.
#[derive(Clone)]
pub struct WarpPlan {
    /// The group laid here, its place not saying yet where it leads.
    pub here: SceneNode,
    leads_to: LeadsTo,
    mark: Option<String>,
    at: Pos<Meters>,
    turn: Degrees,
    back_to: Option<Pos<Meters>>,
    /// Where whoever goes through it comes out, once it is looked for.
    lands: Option<WarpLands>,
    /// What the area it is laid in is called, which its other end is named after.
    here_name: String,
}

/// What a warp does when someone enters its place.
enum WarpStep {
    /// Sends them to a place.
    SendTo(Place),
    /// Lets them into a private copy of the area of `to`, leaving which comes back to `back`.
    EnterCopy { to: Place, back: Place },
    /// Sends them out of the private copy they are in.
    WayOut,
}

impl WarpStep {
    /// What the place of a warp does.
    fn script(self, content: &Content) -> Option<Script> {
        let entered = wiring::trigger_of(WhenEntered {
            who: None,
            first: None,
            place: None,
        });
        let facts = Facts::default();
        let (whoever, _) = wiring::about(content, entered.does.name(), AREA_RUNNER, &facts)?;
        let who = Formula::value(&whoever);
        let spot = |place| Destination::Where(Where::Spot(place));
        let mut sends = match self {
            WarpStep::SendTo(to) => wiring::step_of(SendToStep {
                to: spot(to),
                who: who.into(),
            }),
            WarpStep::WayOut => wiring::step_of(SendToStep {
                to: Destination::WayOut,
                who: who.into(),
            }),
            WarpStep::EnterCopy { to, back } => wiring::step_of(EnterInstanceStep {
                to: Where::Spot(to),
                return_to: Where::Spot(back),
                reward: None,
                who: who.into(),
            }),
        };
        let mut script = Script::default();
        let entered = wiring::add_to(&mut script, entered);
        let from = BTreeMap::from([(entered.clone(), whoever.clone())]);
        sends.reads.insert(whoever, from);
        let sends = wiring::add_to(&mut script, sends);
        let entered = script.nodes.get_mut(&entered)?;
        entered.to.insert(NEXT.to_owned(), sends);
        Some(script)
    }
}

/// The card of a warp to another area: a click lays one with its other end, a drag the same
/// turned to face where it ends, and Ctrl takes the warp under the pointer, never its other end.
pub fn warp(gesture: &Gesture, cx: &DrawCx) -> Laid {
    let at = *gesture
        .points
        .first()
        .ok_or_else(|| Refused::because("The gesture names no point"))?;
    if gesture.take_away {
        return warp_at(cx, at)
            .map(|(pointer, name)| {
                Lays::one(DrawnChange::Remove(pointer), format!("takes away {name}")).named(name)
            })
            .ok_or_else(|| Refused::because("No warp stands here to take away"));
    }
    if table_of(cx.bundle) != Some(AreaDef::TABLE) {
        return Err(Refused::because("A warp leads from an area: lay it in one"));
    }
    let leads_to =
        (cx.card.warp.leads_to.clone()).ok_or_else(|| Refused::because("Say where it leads"))?;
    let there = match &leads_to {
        LeadsTo::Area(path) if path == cx.bundle => {
            return Err(Refused::because("A warp leads to another area"));
        }
        LeadsTo::Area(path) => cx.names.called(path),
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
    let mark = cx.card.warp.mark(cx.content);
    let prop = match &mark {
        Some(path) => Some(
            cx.reader
                .id_of::<PropDef>(path)
                .ok_or_else(|| Refused::because("What marks the warp doesn't load"))?,
        ),
        None => None,
    };
    let size = (cx.card.click_lays).unwrap_or(Size::new(WARP_PLACE.0.0, WARP_PLACE.1.0));
    let siblings = nodes::children_in(cx.scene.nodes(), &cx.within.folder).unwrap_or_default();
    let name = nodes::free_name(&format!("Warp to {there}"), siblings);
    let here = end_group(cx.content, name.clone(), at, turn, size, prop, None);
    let mut lays = Lays::one(
        DrawnChange::Warp(Box::new(WarpPlan {
            here,
            leads_to,
            mark,
            at,
            turn,
            back_to: cx.card.warp.back_to,
            lands: None,
            here_name: cx.names.called(cx.bundle),
        })),
        name.clone(),
    )
    .named(name);
    if prop.is_none() {
        lays = lays.noting("no mark: players won't see it");
    }
    Ok(lays)
}

/// Where whoever goes through a warp comes out.
#[derive(Clone, Copy)]
struct WarpLands {
    /// In the area it leads to: none in one made with it, whose middle that is.
    there: Option<Pos<Meters>>,
    /// Back in the area it stands in.
    back: Pos<Meters>,
}

/// Where a warp's ends are looked for.
pub struct WarpLooks {
    there: Option<(Arc<Area>, Pos<Meters>, String)>,
    here: Option<Arc<Area>>,
}

impl WarpPlan {
    /// What tells where the warp of the area at `bundle` comes out: none where that is known.
    pub fn looks(&self, editor: &Editor, bundle: &str) -> Result<Option<WarpLooks>, String> {
        if self.lands.is_some() {
            return Ok(None);
        }
        let project = editor.project.as_ref().ok_or("no folder is open")?;
        let content = (project.content.clone()).ok_or("The game doesn't load")?;
        let there = match &self.leads_to {
            LeadsTo::NewArea(_) => None,
            LeadsTo::Area(path) => {
                let title = title_of_file(path);
                let loaded = (content.by_path::<AreaDef>(path))
                    .ok_or_else(|| format!("{title} doesn't load"))?;
                let there = area::loaded(&content, loaded)
                    .ok_or_else(|| format!("{title} doesn't stand yet"))?;
                let def = (project.read_so_far::<AreaDef>(path))
                    .ok_or_else(|| format!("{title} doesn't read"))?;
                let reader = project.reader();
                let start = (project.settings().ok())
                    .filter(|settings| reader.path_of(settings.start.area) == Some(path.as_str()))
                    .map_or_else(|| middle_of(&def), |settings| settings.start.at);
                Some((there.clone(), start, title))
            }
        };
        let here = content.by_path::<AreaDef>(bundle);
        let here = here
            .and_then(|loaded| area::loaded(&content, loaded))
            .cloned();
        Ok(Some(WarpLooks { there, here }))
    }

    /// The warp with where it comes out looked for.
    pub fn landing(mut self, looks: WarpLooks, off: &OffFrame) -> Result<WarpPlan, String> {
        let there = match looks.there {
            None => None,
            Some((there, start, title)) => {
                let walk = there.whole(off).walk();
                let lands = walk.nearest_where(start, there.bodies.spacing(), |_| true);
                Some(lands.ok_or_else(|| format!("{title} has no ground to walk on"))?)
            }
        };
        let outside = self.at + self.turn.rotate(Offset::new(0.0, OUTSIDE));
        let wide = WARP_PLACE.0.0;
        let warp = Rect::new(
            self.at - Offset::new(wide / 2.0, wide / 2.0),
            Size::new(wide, wide),
        );
        let beside = || {
            let here = looks.here?;
            let walk = here.whole(off).walk();
            walk.nearest_where(outside, here.bodies.spacing(), |at| !warp.contains(at))
        };
        let back = self.back_to.or_else(beside).unwrap_or(outside);
        self.lands = Some(WarpLands { there, back });
        Ok(self)
    }

    /// Writes both ends into `edit`: this end into the group at `folder` of the area at
    /// `bundle`, the other into the area it leads to, which is made first where it is new.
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
                let path = rows::place_for(project, AreaDef::TABLE, name);
                crate::make::content_file(edit, project, AreaDef::TABLE, &path, name.trim())?;
                sized(edit, project, &path)?;
                path
            }
        };
        let after = project.reader_after(edit);
        let there_def = after
            .read_so_far::<AreaDef>(&there_path)
            .ok_or_else(|| format!("{} doesn't read", title_of_file(&there_path)))?
            .row;
        let private = there_def.private.is_some();
        let reader = project.reader();
        let id = |path: &str| {
            after
                .id_of::<AreaDef>(path)
                .ok_or_else(|| format!("{} doesn't read", title_of_file(path)))
        };
        let (here_id, there_id) = (id(bundle)?, id(&there_path)?);
        let lands = self
            .lands
            .ok_or("Where it comes out isn't looked for yet")?;
        let arrives = lands.there.unwrap_or_else(|| middle_of(&there_def));
        let size = Size::new(WARP_PLACE.0.0, WARP_PLACE.1.0);
        let there_at = arrives + Offset::new(0.0, -OUTSIDE);
        let (to, back) = (
            Place::ground(there_id, arrives),
            Place::ground(here_id, lands.back),
        );
        let (here_step, there_step) = if private {
            (WarpStep::EnterCopy { to, back }, WarpStep::WayOut)
        } else {
            (WarpStep::SendTo(to), WarpStep::SendTo(back))
        };
        let here_does = here_step.script(&content);
        let prop = match &self.mark {
            Some(path) => after.id_of::<PropDef>(path),
            None => None,
        };
        let mut here = self.here.clone();
        if let SceneNode::Group(group) = &mut here {
            for child in &mut Arc::make_mut(group).children {
                let SceneNode::Module(module) = child else {
                    continue;
                };
                match Arc::make_mut(module) {
                    AreaModule::Place(place) => place.script = here_does.clone(),
                    AreaModule::Thing(thing) => thing.prop = prop,
                    _ => {}
                }
            }
        }
        let here_name = &self.here_name;
        let read = |path: &str| -> Result<nodes::SceneBundle, String> {
            match nodes::bundle_in(project, path) {
                Some(read) => read.read_among(&reader, &after),
                None => Ok(nodes::SceneBundle::Area(
                    after
                        .read::<AreaDef>(path)
                        .map_err(|_| format!("{} doesn't read", title_of_file(path)))?,
                )),
            }
        };
        let there_read = read(&there_path)?;
        let there_name = nodes::free_name(&format!("Warp to {here_name}"), there_read.nodes());
        let there = end_group(
            &content,
            there_name,
            there_at,
            Degrees(0.0),
            size,
            prop,
            there_step.script(&content),
        );
        there_read.write_in(edit, &after, &there_path, |scene| {
            nodes::SceneTree::new(scene).append(vec![there]);
        })?;
        let mut added = Ok(Vec::new());
        read(bundle)?.write_in(edit, &after, bundle, |scene| {
            added = nodes::SceneTree::new(scene).append_in(folder, vec![here]);
        })?;
        added.map(drop)
    }
}

/// Gives the area just made at `path` in `edit` the smallest ground an area has, which is all a
/// new area lacks to be one: its size is its own to state, and grows from there on its page.
fn sized(edit: &mut ContentEdit, project: &Project, path: &str) -> Result<(), String> {
    let made = project.reader_after(edit);
    let doesnt_read = || format!("{} doesn't read", title_of_file(path));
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

/// One end of a warp: a group named `name` holding its place, `size` across round `at` and
/// turned `turn`, which does what `script` says, and its mark where it has one.
fn end_group(
    content: &Content,
    name: String,
    at: Pos<Meters>,
    turn: Degrees,
    size: Size<Meters>,
    mark: Option<PropId>,
    script: Option<Script>,
) -> SceneNode {
    let half = Offset::new(size.width / 2.0, size.height / 2.0);
    let outline = box_outline(Rect::new(Pos::new(0.0, 0.0) - half, size))
        .into_iter()
        .map(|corner| at + turn.rotate(corner.to_vector()))
        .collect();
    let mut children = vec![SceneNode::module(AreaModule::Place(AreaPlace {
        outlines: vec![outline],
        script,
        ..AreaPlace::default()
    }))];
    if mark.is_some() {
        children.push(SceneNode::module(AreaModule::Thing(Thing {
            prop: mark,
            turn,
            used: Some(Over::whole(
                &ContentScope::of(content),
                &ThingUse::default(),
            )),
            ..Thing::at(at)
        })));
    }
    SceneNode::group(SceneGroup {
        name: Some(name),
        children,
    })
}

/// Whether `module` is a warp: a place that sends whoever enters it to a place.
pub(crate) fn is_warp(module: &AreaModule, paths: &impl IdPaths) -> bool {
    match module {
        AreaModule::Place(place) => !warp_destinations(&place.behaviour(), paths).is_empty(),
        _ => false,
    }
}

/// The warp round `at`: the group that holds its place, else the place itself, by where it is
/// written, with what it is called.
fn warp_at(cx: &DrawCx, at: Pos<Meters>) -> Option<(String, String)> {
    let mut here = cx.round(AreaModuleKind::Place, at, Meters(0.0));
    let (pointer, place) = here.find_map(|(pointer, module)| match module {
        AreaModule::Place(place)
            if is_warp(module, cx.reader)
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
            nodes::node(cx.scene.nodes(), folder).is_some_and(|node| {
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
            nodes::node(cx.scene.nodes(), folder)
                .and_then(SceneNode::name)
                .unwrap_or("the warp")
                .to_owned(),
        ),
        None => (
            pointer.to_owned(),
            place.name.clone().unwrap_or_else(|| "the warp".to_owned()),
        ),
    })
}

/// The prop that marks most of the game's warps, by its path: what stands, alone, in a group
/// with a warp's place. The first by path where several mark as many.
pub(crate) fn usual_mark(content: &Content) -> Option<String> {
    content.fact::<UsualMark>().0
}

#[derive(Clone, PartialEq)]
struct UsualMark(Option<String>);

impl GameFact for UsualMark {
    fn of(content: &Content) -> UsualMark {
        UsualMark(most_marked_by(content))
    }
}

fn most_marked_by(content: &Content) -> Option<String> {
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
            let warp = group.children.iter().any(|child| match child {
                SceneNode::Module(module) => is_warp(module, content),
                SceneNode::Group(_) => false,
            });
            if let (true, Some(thing), None) = (warp, things.next(), things.next())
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

/// Every spot what is said in `does` sends someone to, by the path of its area and its ground: by
/// a step, or by a spot handed to shared behaviour.
pub(crate) fn warp_destinations(
    does: &Behaviour,
    paths: &impl IdPaths,
) -> Vec<(String, Pos<Meters>)> {
    let mut spots: Vec<Place> = Vec::new();
    let nodes = does.script.iter().flat_map(|script| script.nodes.values());
    for node in nodes {
        let NodeDoes::Step(step) = &node.does else {
            continue;
        };
        let sent = step.downcast_ref::<SendToStep>();
        let sent = sent.and_then(|sends| match &sends.to {
            Destination::Where(to) => to.spot(),
            _ => None,
        });
        let enters = step.downcast_ref::<EnterInstanceStep>();
        let entered = enters.and_then(|enters| enters.to.spot());
        spots.extend(sent.or(entered));
    }
    let handed = (does.routines.iter()).flat_map(|used| used.with.values());
    spots.extend(handed.filter_map(|handed| match handed {
        Handed::Place(place) => place.downcast_ref::<Place>().copied(),
        Handed::Formula(_) => None,
    }));
    spots
        .into_iter()
        .filter_map(|spot| Some((paths.path_of(spot.area)?.to_owned(), spot.at)))
        .collect()
}

/// Whether the area at `to` has a warp that leads to the one at `here`: one that doesn't read is
/// taken to have it, so nothing is laid into it.
pub(crate) fn has_way_back(project: &Project, here: &str, to: &str) -> bool {
    let Some(there) = nodes::bundle_in(project, to) else {
        return true;
    };
    let reader = project.reader();
    nodes::modules(there.nodes()).iter().any(|module| {
        (module.module.behaviour()).is_some_and(|does| {
            warp_destinations(&does, reader.as_ref())
                .iter()
                .any(|(area, _)| area == here)
        })
    })
}

/// Lays the other end of the warp at `node` again in the area it leads to, as one step: a warp
/// marked alike beside where this one arrives, which sends back to just outside this one.
pub(crate) fn return_warp(editor: &mut Editor, frame: &AreaSnapshot, node: &str) {
    let Some((place, _)) = warp_end(frame, node) else {
        editor.warn(NOWHERE);
        return;
    };
    let (place, content, bundle) = (place.clone(), frame.content.clone(), frame.bundle.clone());
    let (frame, node) = (frame.clone(), node.to_owned());
    editor.run_busy(
        "Laying the way back",
        move |_, off| {
            let here = content.by_path::<AreaDef>(&bundle)?;
            let area = area::loaded(&content, here)?;
            let sends = ObjectShape::Outlines(place.outlines.clone().into());
            let walk = area.whole(off).walk();
            walk.nearest_where(place.bounds()?.center(), area.bodies.spacing(), |at| {
                !sends.covers(at) && !area::warps_at(&content, here, at)
            })
        },
        move |editor, back| {
            let back = back.ok_or("No ground to walk on outside the warp to come back to");
            let edit = back
                .map_err(str::to_owned)
                .and_then(|back| warp_back(editor, &frame, &node, back));
            match edit {
                Ok(edit) => {
                    editor.apply(edit);
                }
                Err(why) => editor.warn(why),
            }
        },
    );
}

const NOWHERE: &str = "It leads nowhere to come back from";

/// The edit that lays the other end of the warp at `node`, which comes out at `back`.
fn warp_back(
    editor: &Editor,
    frame: &AreaSnapshot,
    node: &str,
    back: Pos<Meters>,
) -> Result<ContentEdit, String> {
    let project = editor.project.as_ref().ok_or("no folder is open")?;
    let content = (project.content.clone()).ok_or("The game doesn't load")?;
    let reader = project.reader();
    let (place, mark) = warp_end(frame, node).ok_or(NOWHERE)?;
    let mark = match mark {
        WarpMark::Of(prop) => prop.and_then(|prop| frame.reader.path_of(prop).map(str::to_owned)),
        WarpMark::Unknown => usual_mark(&content),
    };
    let (there_path, arrives) = warp_destinations(&place.behaviour(), reader.as_ref())
        .into_iter()
        .next()
        .ok_or(NOWHERE)?;
    let doesnt_read = |path: &str| format!("{} doesn't read", title_of_file(path));
    let there_def =
        (project.read_so_far::<AreaDef>(&there_path)).ok_or_else(|| doesnt_read(&there_path))?;
    let private = there_def.private.is_some();
    let here_name = frame.called(&frame.bundle);
    let mut edit = ContentEdit::new(format!("Add a warp back to {here_name}"));
    let after = project.reader_after(&edit);
    let here_id =
        (after.id_of::<AreaDef>(&frame.bundle)).ok_or_else(|| doesnt_read(&frame.bundle))?;
    let step = if private {
        WarpStep::WayOut
    } else {
        WarpStep::SendTo(Place::ground(here_id, back))
    };
    let mark = mark
        .map(|path| (after.id_of::<PropDef>(&path)).ok_or("What marks the warp doesn't load"))
        .transpose()?;
    let there_read = (nodes::bundle_in(project, &there_path))
        .ok_or_else(|| doesnt_read(&there_path))?
        .read_among(&reader, &after)?;
    let there = end_group(
        &content,
        nodes::free_name(&format!("Warp to {here_name}"), there_read.nodes()),
        arrives + Offset::new(0.0, -OUTSIDE),
        Degrees(0.0),
        Size::new(WARP_PLACE.0.0, WARP_PLACE.1.0),
        mark,
        step.script(&content),
    );
    there_read.write_in(&mut edit, &after, &there_path, |scene| {
        nodes::SceneTree::new(scene).append(vec![there]);
    })?;
    Ok(edit)
}

/// What marks an end of a warp.
enum WarpMark {
    /// What stands with it in its group, if anything does.
    Of(Option<PropId>),
    /// It stands in no group, so nothing tells.
    Unknown,
}

/// The end of a warp at `node`, the warp's place or the group that holds it: the place, and what
/// marks it.
fn warp_end<'a>(frame: &'a AreaSnapshot, node: &str) -> Option<(&'a AreaPlace, WarpMark)> {
    let around = |node: &str| {
        let (group, _) = node.rsplit_once("/children/")?;
        frame.scene_node(group)
    };
    let found = match frame.scene_node(node)? {
        SceneNode::Module(module) if is_warp(module, frame.reader.as_ref()) => {
            around(node).filter(|group| warps_in(group, frame) == 1)
        }
        _ => None,
    };
    let found = found.or_else(|| frame.scene_node(node))?;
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
        AreaModule::Place(place) if is_warp(module, frame.reader.as_ref()) => Some(place),
        _ => None,
    })?;
    let mark = match found {
        SceneNode::Module(_) => WarpMark::Unknown,
        SceneNode::Group(_) => WarpMark::Of(held.iter().find_map(|module| match module {
            AreaModule::Thing(thing) => thing.prop,
            _ => None,
        })),
    };
    Some((place, mark))
}

/// How many warps `group` holds itself: what stands with only one of them is that warp's.
fn warps_in(group: &SceneNode, frame: &AreaSnapshot) -> usize {
    let warp = |child: &&SceneNode| match child {
        SceneNode::Module(module) => is_warp(module, frame.reader.as_ref()),
        SceneNode::Group(_) => false,
    };
    group.children().iter().filter(warp).count()
}
