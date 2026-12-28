//! Where each module of a scene lies on the ground of its picture, and how the map marks it and the
//! pointer finds it there. It is worked out beside the frames with the picture and shown from the
//! same frame on, so a mark never stands for something the picture shows elsewhere or not at all;
//! and it stands by the edit: only the marks of what an edit changed, and of what stands on ground
//! or by rows that it did, are made again.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::{Arc, OnceLock};

use bevy::math::DVec3;
use engine::core::content::{Content, ContentScope};
use engine::core::ground::{GroundHeight, GroundReader};
use engine::core::math::{Pos, Rect, Size};
use engine::core::parts::{KindWork, NodeEdits, PartSet, PartsChange, Places};
use engine::core::units::{MeterPos, Meters};
use engine::core::work::OffFrame;
use engine::systems::area::{Area, AreaModule, Picture, SceneNode};
use engine::systems::movement::Bodies;
use imbl::OrdMap;
use rayon::prelude::*;
use ui::egui::{Pos2, Rect as ERect};

use super::camera::AreaCanvas;
use super::mapped::cast::CastSpots;
use super::mapped::on_ground::OnGround;
use super::mapped::{
    FootingShape, IN_NO_ORDER, MAPPED_KINDS, Mapped, MappedOn, MappedScene, MayFollowSky,
    OutlinedUnasked, StandsTall,
};
use super::nodes::SceneBundle;
use super::shapes::LineKind;
use crate::doc::{NodeId, NodesChanged, SceneDoc};
use crate::project::IdPaths;

pub struct SceneMap {
    /// The scene as the content holds it that the picture is of.
    doc: Arc<SceneDoc>,
    mapped: PartSet<MappedScene>,
    /// The mark of each module that takes room.
    marks: OrdMap<NodeId, Arc<Mark>>,
    /// Those the map draws though nothing asks for them.
    drawn_unasked: Places<NodeId>,
    /// The rows of the scene left out of the picture.
    hidden: HashSet<NodeId>,
    /// Everyone and everything that may stand on it by itself.
    pub(super) cast: CastSpots,
    /// The picture's floors, buildings and ways, by the ground each takes.
    pub(super) on_ground: OnGround,
}

/// How the map marks a module and the pointer finds it. Of the ground it stands on it holds nothing
/// but the lines bent over it: how high the ground lies is read where a pick or the view comes to
/// it, so mapping a scene reads no ground, however much of it the scene lies on.
pub(super) struct Mark {
    pub footing: Arc<Footing>,
    /// Whether the pointer may pick it at all.
    pub selectable: bool,
    /// How high it stands over the ground under its bounds, for a pick to catch it above the
    /// ground: nothing for what lies flat.
    pub stands: Meters,
}

/// A scene of `content` and what its picture shows of it.
pub(crate) struct SceneStood<'a> {
    pub content: &'a Content,
    /// The scene, its ids those of the content.
    pub bundle: SceneBundle,
    pub picture: &'a Picture,
    /// The rows of the scene left out of the picture.
    pub hidden: &'a BTreeSet<String>,
}

/// The map a scene had, which that of the scene now goes on from.
#[derive(Clone, Copy)]
pub(crate) struct MapBefore<'a> {
    pub area: &'a Area,
    pub map: &'a Arc<SceneMap>,
    /// What an edit changed among the scene's nodes since, where that is all that led from there.
    pub changed: Option<&'a Arc<NodesChanged>>,
}

impl SceneMap {
    /// The map of the scene `stood`, which goes on from the one `before`.
    pub(crate) fn of(
        stood: SceneStood,
        before: Option<MapBefore>,
        off: &OffFrame,
    ) -> Arc<SceneMap> {
        let SceneStood {
            content,
            bundle,
            picture,
            hidden,
        } = stood;
        let area = &*picture.area;
        let doc = match before.map(|before| (&before.map.doc, before.changed)) {
            Some((doc, _)) if doc.bundle().same(&bundle) => doc.clone(),
            Some((doc, _)) if doc.bundle().same_scene(&bundle) => Arc::new(doc.reading(bundle)),
            Some((doc, Some(changed))) => Arc::new(doc.changed(bundle, changed.clone())),
            _ => Arc::new(SceneDoc::of(bundle)),
        };
        let was = before.map(|before| &**before.map);
        let on = MappedOn {
            ground: area.heights.size().bounds(),
            bodies: area.bodies,
        };
        let mapped = PartSet::standing(
            &MAPPED_KINDS,
            was.map(|was| &was.mapped),
            edits(&doc, content, was),
            (content, Arc::new(on)),
            off,
        );
        let cast = before.map(|before| (&before.map.cast, before.area));
        let on_ground = before.map(|before| (&before.map.on_ground, before.area));
        let mut map = SceneMap {
            hidden: hidden.iter().filter_map(|row| doc.id(row)).collect(),
            cast: CastSpots::of(content, area, cast, off),
            on_ground: OnGround::of(content, area, on_ground, off),
            doc,
            mapped,
            marks: was.map_or_else(OrdMap::new, |was| was.marks.clone()),
            drawn_unasked: was.map_or_else(Places::default, |was| was.drawn_unasked.clone()),
        };
        map.mark_again(before, area, off);
        Arc::new(map)
    }

    /// Marks anew what came since the map `before` and what lies where the ground does otherwise. The
    /// lines of those that came or were bent there are bent at once, for them to show with the picture
    /// they are of.
    fn mark_again(&mut self, before: Option<MapBefore>, area: &Area, off: &OffFrame) {
        let was = before.map(|before| &**before.map);
        let change = PartsChange::between(was.map(|was| &was.mapped), &self.mapped);
        for (key, mapped) in change.went::<Mapped>() {
            self.marks.remove(&key.node);
            if mapped.drawn_unasked {
                self.drawn_unasked.take(key.node, mapped.shape.bounds);
            }
        }
        let mut again: BTreeMap<NodeId, &Mapped> = (change.came::<Mapped>().into_iter())
            .map(|(key, mapped)| (key.node, mapped))
            .collect();
        for (&id, mapped) in again.iter().filter(|(_, mapped)| mapped.drawn_unasked) {
            self.drawn_unasked.put(id, mapped.shape.bounds);
        }
        let came: BTreeSet<NodeId> = again.keys().copied().collect();
        let moved = before.map_or_else(Vec::new, |before| ground_moved(before.area, area));
        for &moved in &moved {
            let near = self.mapped.near::<Mapped>(moved);
            again.extend(near.into_iter().map(|(key, mapped)| (key.node, mapped)));
        }
        let again = again.into_iter();
        let again: Vec<_> = again
            .map(|(id, mapped)| (id, Arc::new(Mark::of(mapped))))
            .collect();
        if let Some(was) = was {
            again.par_iter().for_each(|(id, mark)| {
                let there = was.doc.counterpart(&self.doc, *id);
                let Some(before) = there.and_then(|id| was.mark(id)) else {
                    return mark.footing.bend(area, off);
                };
                match before.footing.bent() {
                    Some(_) if came.contains(id) => mark.footing.bend(area, off),
                    Some(bent) => mark.footing.bend_again(bent, &moved, area, off),
                    None => {}
                }
            });
        }
        self.marks.extend(again);
    }

    /// The scene mapped, whose nodes its ids are of.
    pub(crate) fn doc(&self) -> &SceneDoc {
        &self.doc
    }

    /// The mark of `id`, a module of the scene mapped that takes room.
    pub(super) fn mark(&self, id: NodeId) -> Option<&Mark> {
        self.marks.get(&id).map(|mark| &**mark)
    }

    /// Whether the map draws the node `id`, which neither it nor a folder above it is left out of.
    pub(super) fn shows(&self, id: NodeId) -> bool {
        !self.doc.lies_in(id, &self.hidden)
    }

    /// Every module that takes room within `reach`, in no order.
    pub(super) fn within(&self, reach: Rect<Meters>) -> impl Iterator<Item = (NodeId, &Mark)> {
        let within = self.mapped.near::<Mapped>(reach).into_iter();
        within.filter_map(|(key, _)| Some((key.node, self.mark(key.node)?)))
    }

    /// Those within `reach`, and maybe some beside it, that the map draws though nothing asks for them,
    /// in the order of their ids.
    pub(super) fn drawn_unasked(&self, reach: Rect<Meters>) -> impl Iterator<Item = NodeId> {
        let within = self.drawn_unasked.within(reach).into_iter();
        within.filter(|id| self.shows(*id))
    }

    /// Every module that takes the room `at` lies in, in no order.
    pub(super) fn at(&self, at: Pos<Meters>) -> impl Iterator<Item = (NodeId, &Mark)> {
        let around = self.within(Rect::new(at, Size::zero()));
        around.filter(move |(_, mark)| mark.footing.bounds.contains(at))
    }

    /// Those within `reach` the viewport outlines on the ground though nothing asks for them, each
    /// with the room it takes.
    pub(super) fn outlined_unasked(
        &self,
        reach: Rect<Meters>,
    ) -> impl Iterator<Item = (NodeId, Rect<Meters>)> {
        let within = self.mapped.near::<OutlinedUnasked>(reach).into_iter();
        let within = within.map(|(key, OutlinedUnasked(bounds))| (key.node, *bounds));
        within.filter(|(id, _)| self.shows(*id))
    }

    /// Those within `reach` that may be there or not, or be otherwise, by the sky they are shown under.
    pub(super) fn following_sky(&self, reach: Rect<Meters>) -> impl Iterator<Item = NodeId> {
        let within = self.mapped.near::<MayFollowSky>(reach).into_iter();
        within.map(|(key, _)| key.node)
    }

    /// How high the tallest of their bodies stands.
    pub(super) fn tallest(&self) -> Meters {
        let tallest = self.mapped.summed::<StandsTall>().last();
        tallest.map_or(Meters(0.0), |StandsTall(tall)| *tall)
    }

    /// What the edit that led here cost the map, by what it holds.
    pub(crate) fn work(&self) -> impl Iterator<Item = (&'static str, KindWork)> + '_ {
        let around = self.cast.work().iter().chain(self.on_ground.work());
        let work = self.mapped.work().iter().chain(around);
        work.map(|(kind, work)| (*kind, *work))
    }
}

/// What leads from the scene `was` mapped to that of `doc`, read among the files of `content`.
fn edits(doc: &SceneDoc, content: &Content, was: Option<&SceneMap>) -> NodeEdits<MappedScene> {
    let same_ids = |was: &SceneMap| {
        ContentScope::of(was.mapped.content()).same_ids(&ContentScope::of(content))
    };
    let stand = |id: NodeId| match doc.node(id)? {
        SceneNode::Module(module) => Some((id, IN_NO_ORDER, module.clone())),
        SceneNode::Group(_) => None,
    };
    if let Some(was) = was.filter(|was| same_ids(was))
        && let Some(modules) = doc.modules_since(&was.doc)
    {
        return NodeEdits {
            gone: modules.gone,
            stand: modules.stand.into_iter().filter_map(stand).collect(),
        };
    }
    let stood = was.into_iter().flat_map(|was| was.mapped.nodes());
    NodeEdits {
        gone: (stood.map(|(id, _)| id))
            .filter(|&id| !doc.holds(id))
            .collect(),
        stand: (doc.modules_by_id())
            .filter_map(|(id, _)| stand(id))
            .collect(),
    }
}

/// The ground that lies otherwise in `now` than in `was`, with as much round it as a height is read
/// between.
fn ground_moved(was: &Area, now: &Area) -> Vec<Rect<Meters>> {
    let (was, now) = (&was.heights, &now.heights);
    let moved = if now.size() == was.size() && now.relief() == was.relief() {
        now.differing(was)
    } else {
        vec![now.size().bounds().union(&was.size().bounds())]
    };
    let moved = moved.into_iter();
    moved.map(|moved| moved.inflate(1.0, 1.0)).collect()
}

impl Mark {
    fn of(mapped: &Mapped) -> Mark {
        Mark {
            footing: Arc::new(Footing::shaped(mapped.shape.clone())),
            selectable: mapped.selectable,
            stands: mapped.stands,
        }
    }
}

/// A module as it lies on the ground: its shape, and the lines that is drawn with.
pub(super) struct Footing {
    shape: Arc<FootingShape>,
    /// All of it over the terrain, once it is drawn and the terrain is at hand to its finest.
    bent: OnceLock<Arc<Bent>>,
}

impl std::ops::Deref for Footing {
    type Target = FootingShape;

    fn deref(&self) -> &FootingShape {
        &self.shape
    }
}

/// Lines over the ground.
pub(super) type Lines = Arc<[Arc<[DVec3]>]>;

/// What a module is drawn with, over the ground as it lies.
pub(super) struct Bent {
    /// The middle of what a glance measures.
    middle: DVec3,
    /// The ways round it, each closed back to its start.
    pub outlines: Lines,
    pub shape: Vec<(Arc<[DVec3]>, LineKind)>,
    /// Where the light of one that is only that stands, and how high over it its bulb is.
    pub bulb: Option<(DVec3, Meters)>,
}

impl Footing {
    /// The footing of `module`, whose ids are among `ids`' files.
    pub fn of(
        content: &Content,
        ids: &impl IdPaths,
        module: &AreaModule,
        bounds: Rect<Meters>,
        walked_by: &Bodies,
    ) -> Footing {
        let shape = FootingShape::of(content, ids, module, bounds, walked_by);
        Footing::shaped(Arc::new(shape))
    }

    fn shaped(shape: Arc<FootingShape>) -> Footing {
        Footing {
            shape,
            bent: OnceLock::new(),
        }
    }

    /// Where a glance at it falls on the screen of `canvas` and how many pixels across it shows there:
    /// none where nothing of it is in the window.
    pub fn glance(&self, canvas: &AreaCanvas) -> Option<(Pos2, f32)> {
        let glanced = match self.bent.get() {
            Some(bent) => canvas.glance_from(canvas.on_ground(bent.middle), self.glanced),
            None => canvas.glance(self.glanced),
        };
        glanced.filter(|(at, across)| canvas.shows(*at, *across))
    }

    /// What it is drawn with, once that lies on the terrain as it is to its finest.
    pub fn bent(&self) -> Option<&Arc<Bent>> {
        self.bent.get()
    }

    /// What it is drawn with over the terrain of `area`, which a frame has at hand coarser than it is
    /// until it is bent beside it.
    pub fn over(&self, area: &Area) -> Arc<Bent> {
        if let Some(bent) = self.bent.get() {
            return bent.clone();
        }
        let mut ground = area.heights.at_hand().reader();
        let bent = Arc::new(self.bent_over(&mut ground));
        if ground.makes_do() {
            return bent;
        }
        self.bent.get_or_init(|| bent).clone()
    }

    pub fn bend(&self, area: &Area, off: &OffFrame) {
        self.bent
            .get_or_init(|| Arc::new(self.bent_over(&mut area.heights.whole(off).reader())));
    }

    /// Bends it as it was `bent` before the ground of `area` `moved` under it: only what lies there is
    /// read again, so a long line costs no more than the ground that is otherwise.
    fn bend_again(&self, bent: &Bent, moved: &[Rect<Meters>], area: &Area, off: &OffFrame) {
        self.bent
            .get_or_init(|| Arc::new(bent.over(&mut area.heights.whole(off).reader(), moved)));
    }

    fn bent_over(&self, ground: &mut GroundReader<'_, GroundHeight>) -> Bent {
        let shape = self.shape.marked.lines.iter();
        let shape = shape.map(|line| {
            (
                line_over(ground, &line.points, line.kind.closes()),
                line.kind,
            )
        });
        let shape = shape.collect();
        let outlines = self.outlines.iter();
        Bent {
            shape,
            outlines: outlines
                .map(|points| line_over(ground, points, true))
                .collect(),
            middle: on(ground, self.glanced.center()),
            bulb: (self.shape.marked.bulb).map(|(at, height)| (on(ground, at), height)),
        }
    }

    /// The box on the screen around the rectangle.
    pub fn screen_box(&self, canvas: &AreaCanvas) -> ERect {
        canvas.rect(self.bounds)
    }
}

impl Bent {
    /// This over `ground`, which lies otherwise where it `moved` alone.
    fn over(&self, ground: &mut GroundReader<'_, GroundHeight>, moved: &[Rect<Meters>]) -> Bent {
        let mut again = |spot: DVec3| {
            let at = Pos::new(spot.x, spot.z);
            if moved.iter().any(|moved| moved.contains(at)) {
                on(ground, at)
            } else {
                spot
            }
        };
        let mut line = |line: &Arc<[DVec3]>| -> Arc<[DVec3]> {
            line.iter().map(|spot| again(*spot)).collect()
        };
        Bent {
            shape: (self.shape.iter())
                .map(|(points, kind)| (line(points), *kind))
                .collect(),
            outlines: self.outlines.iter().map(&mut line).collect(),
            middle: again(self.middle),
            bulb: self.bulb.map(|(at, height)| (again(at), height)),
        }
    }
}

fn on(ground: &mut GroundReader<'_, GroundHeight>, at: Pos<Meters>) -> DVec3 {
    DVec3::new(at.x, ground.height_at(at).0, at.y)
}

/// The line through `points` over `ground`, in pieces no longer than `BENT_STEP`, and back to its
/// start where it `closes`.
fn line_over(
    ground: &mut GroundReader<'_, GroundHeight>,
    points: &[Pos<Meters>],
    closes: bool,
) -> Arc<[DVec3]> {
    let start = points.first().filter(|_| closes);
    let mut line: Vec<DVec3> = (points.iter())
        .zip(points[1.min(points.len())..].iter().chain(start))
        .flat_map(|(from, to)| {
            let pieces = (from.distance(*to).0 / BENT_STEP.0)
                .ceil()
                .clamp(1.0, MOST_PIECES) as usize;
            (0..pieces).map(move |piece| from.lerp(*to, piece as f64 / pieces as f64))
        })
        .map(|at| on(ground, at))
        .collect();
    line.extend(start.or(points.last()).map(|&end| on(ground, end)));
    line.into()
}

/// How long the pieces of a module's outline are at most, and how many a side takes at most: the
/// outline bends with the terrain as far as a view shows the bends.
const BENT_STEP: Meters = Meters(4.0);
const MOST_PIECES: f64 = 32.0;
