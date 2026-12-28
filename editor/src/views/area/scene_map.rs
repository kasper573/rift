//! Where each module of a scene lies on the ground of its picture, and how the map marks it and the
//! pointer finds it there. It is worked out beside the frames with the picture and shown from the
//! same frame on, so a mark never stands for something the picture shows elsewhere or not at all;
//! and what it holds of a module is kept from scene to scene until the module, or what it stands on,
//! is another.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use bevy::math::DVec3;
use engine::core::content::Content;
use engine::core::ground::{GroundHeight, GroundReader};
use engine::core::math::{Pos, Rect};
use engine::core::spatial::SpatialIndex;
use engine::core::units::{MeterPos, Meters};
use engine::core::work::OffFrame;
use engine::systems::actor::Hitbox;
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::{Area, AreaModule, LaidModule, Picture, PlacedModule, Thing};
use engine::systems::movement::Bodies;
use engine::systems::npc::NpcDef;
use rayon::prelude::*;
use ui::egui::{Pos2, Rect as ERect};

use super::camera::AreaCanvas;
use super::cast::CastSpots;
use super::flags::SceneFlags;
use super::hour::DayPreview;
use super::nodes::SceneBundle;
use super::overlays;
use super::shapes::{self, LineKind, MarkShape};
use crate::doc::{DocModule, NodeGrid, NodeId, SceneDoc};
use crate::project::IdPaths;

pub struct SceneMap {
    /// The scene as the content holds it that the picture is of.
    doc: Arc<SceneDoc>,
    /// Every module that takes room on the ground.
    pub(super) marks: NodeGrid<Mark>,
    /// Those of them the map draws whether or not anything asks for them.
    pub(super) drawn_unasked: NodeGrid<()>,
    /// Those the viewport outlines on the ground whether or not anything asks for them.
    pub(super) outlined_unasked: NodeGrid<()>,
    /// How high the tallest of their bodies stands.
    pub(super) tallest: Meters,
    /// Those that are there or not, or are otherwise, by the sky they are shown under.
    pub(super) follow_sky: NodeGrid<()>,
    /// Everyone and everything that may stand on it by itself.
    pub(super) cast: CastSpots,
    /// The picture's floors, buildings and ways, by the ground each takes.
    pub(super) on_ground: OnGround,
}

/// The floors, buildings and ways of a picture, those copies bring among them, found by the ground
/// they take.
pub(super) struct OnGround {
    /// Each by its place among the picture's modules.
    placed: Vec<(usize, Rect<Meters>)>,
    index: SpatialIndex,
}

impl OnGround {
    fn of(content: &Content, placed: &[PlacedModule]) -> OnGround {
        let placed: Vec<(usize, Rect<Meters>)> = (placed.iter().enumerate())
            .filter_map(|(at, placed)| {
                let half = match &placed.module {
                    LaidModule::Floor(_) | LaidModule::Building(_) => 0.0,
                    LaidModule::Way(way) => way.width(content).0 / 2.0,
                    _ => return None,
                };
                let bounds = shapes::laid_bounds(&placed.module)?;
                Some((at, bounds.inflate(half, half)))
            })
            .collect();
        let mut index = SpatialIndex::new(GROUND_CELL);
        index.refile(placed.iter().map(|(_, bounds)| *bounds));
        OnGround { placed, index }
    }

    /// The places of those near `reach`, in order: all that meet it, and maybe some beside it.
    pub(super) fn near(&self, reach: Rect<Meters>) -> Vec<usize> {
        let near = self.index.within(reach);
        let mut near: Vec<usize> = near.map(|at| self.placed[at].0).collect();
        near.sort_unstable();
        near
    }
}

/// The side of the cells what lies on the ground is filed under.
const GROUND_CELL: Meters = Meters(32.0);

/// How the map marks a module and the pointer finds it. Of the ground it stands on it holds nothing
/// but the lines bent over it: how high the ground lies is read where a pick or the view comes to
/// it, so mapping a scene reads no ground, however much of it the scene lies on.
#[derive(Clone)]
pub(super) struct Mark {
    pub footing: Arc<Footing>,
    /// Whether the pointer may pick it at all.
    pub selectable: bool,
    /// How high it stands over the ground under its bounds, for a pick to catch it above the
    /// ground: nothing for what lies flat.
    pub stands: Meters,
    pub shown: bool,
}

impl Mark {
    fn is(&self, other: &Mark) -> bool {
        Arc::ptr_eq(&self.footing, &other.footing)
            && self.selectable == other.selectable
            && self.stands == other.stands
            && self.shown == other.shown
    }
}

/// A scene of `content` and what its picture shows of it.
pub(crate) struct SceneStood<'a> {
    pub content: &'a Content,
    /// The scene, its ids those of the content.
    pub bundle: SceneBundle,
    pub picture: &'a Picture,
    /// What each copy of a saved group covers on the ground, by its node's pointer.
    pub copy_bounds: &'a HashMap<String, Rect<Meters>>,
    /// The rows of the scene left out of the picture.
    pub hidden: &'a BTreeSet<String>,
}

impl SceneMap {
    /// The map of the scene `stood`, which goes on from `before`, a map with the area it was of: that
    /// very map where it says all there is to say of this scene too.
    pub(crate) fn of(
        stood: SceneStood,
        before: Option<(&Area, &Arc<SceneMap>)>,
        off: &OffFrame,
    ) -> Arc<SceneMap> {
        let SceneStood {
            content,
            bundle,
            picture,
            copy_bounds,
            hidden,
        } = stood;
        let area = &*picture.area;
        let doc = match before.map(|(_, before)| &before.doc) {
            Some(doc) if doc.bundle().same(&bundle) => doc.clone(),
            Some(doc) if doc.bundle().same_scene(&bundle) => Arc::new(doc.reading(bundle)),
            _ => Arc::new(SceneDoc::of(bundle)),
        };
        let flags = SceneFlags::of(doc.nodes(), hidden);
        let kept = before.map(|(was, map)| Kept::of(map, area, was));
        let modules: Vec<DocModule> = doc.modules().collect();
        let marked: Vec<(DocModule, Mark)> = (modules.par_iter())
            .filter_map(|&module| {
                let copy = match module.module {
                    AreaModule::Group(_) => copy_bounds.get(module.pointer).copied(),
                    _ => None,
                };
                let bounds = shapes::bounds(module.module, copy)?;
                let footing = match &kept {
                    Some(kept) => kept.footing(content, module, bounds, off),
                    None => {
                        let footing =
                            Footing::of(content, content, module.module, bounds, &area.bodies);
                        Arc::new(footing)
                    }
                };
                let mark = Mark {
                    footing,
                    selectable: super::is_selectable(module.module),
                    stands: standing_height(content, module.module),
                    shown: !flags.hidden(module.pointer),
                };
                Some((module, mark))
            })
            .collect();
        let among = |takes: &dyn Fn(&AreaModule) -> bool| {
            let taken = (marked.iter()).filter(|(module, mark)| mark.shown && takes(module.module));
            NodeGrid::new(taken.map(|(module, mark)| (module.id, mark.footing.bounds, ())))
        };
        let sky = DayPreview::default().shown(content, 0, area.weather.first());
        let map = SceneMap {
            drawn_unasked: among(&|module| {
                !overlays::outlined_on_ground(content, content, module)
                    && overlays::shown_unasked(module)
            }),
            outlined_unasked: among(&|module| {
                overlays::outlined_on_ground(content, content, module)
                    && overlays::shown_unasked(module)
            }),
            tallest: (marked.iter())
                .map(|(_, mark)| mark.stands)
                .fold(Meters(0.0), |a, b| if b.0 > a.0 { b } else { a }),
            follow_sky: {
                let follows = |module: &AreaModule| sky.following(content, module).is_some();
                let ids: HashSet<NodeId> = (marked.par_iter())
                    .filter(|(module, _)| follows(module.module))
                    .map(|(module, _)| module.id)
                    .collect();
                let marked = (marked.iter()).filter(|(module, _)| ids.contains(&module.id));
                NodeGrid::new(marked.map(|(module, mark)| (module.id, mark.footing.bounds, ())))
            },
            cast: CastSpots::of(content, picture),
            on_ground: OnGround::of(content, &picture.placed),
            marks: NodeGrid::new(
                (marked.iter())
                    .map(|(module, mark)| (module.id, mark.footing.bounds, mark.clone())),
            ),
            doc: doc.clone(),
        };
        match before {
            Some((_, before)) if before.says_as(&map) => before.clone(),
            _ => Arc::new(map),
        }
    }

    fn says_as(&self, other: &SceneMap) -> bool {
        fn ids<T>(grid: &NodeGrid<T>) -> impl Iterator<Item = NodeId> + '_ {
            grid.iter().map(|(id, ..)| *id)
        }
        let marks = |map: &SceneMap| map.marks.iter().count();
        Arc::ptr_eq(&self.doc, &other.doc)
            && marks(self) == marks(other)
            && (self.marks.iter().zip(other.marks.iter()))
                .all(|((id, _, mark), (other_id, _, other))| id == other_id && mark.is(other))
            && ids(&self.drawn_unasked).eq(ids(&other.drawn_unasked))
            && ids(&self.outlined_unasked).eq(ids(&other.outlined_unasked))
            && ids(&self.follow_sky).eq(ids(&other.follow_sky))
            && self.cast.says_as(&other.cast)
            && self.on_ground.placed == other.on_ground.placed
    }

    /// The scene mapped, whose nodes its ids are of.
    pub(crate) fn doc(&self) -> &SceneDoc {
        &self.doc
    }

    /// The mark of `id`, a module of the scene mapped that takes room.
    pub(super) fn mark(&self, id: NodeId) -> Option<&Mark> {
        self.marks.get(id).map(|(_, _, mark)| mark)
    }
}

/// What a map before holds that the next may go on holding.
struct Kept<'a> {
    map: &'a SceneMap,
    /// Its modules by where in memory each is, wherever in the scene it lies since.
    by_module: HashMap<usize, NodeId>,
    area: &'a Area,
    /// The ground that lies otherwise since: none where all of it may.
    moved: Option<Vec<Rect<Meters>>>,
}

impl<'a> Kept<'a> {
    fn of(map: &'a SceneMap, area: &'a Area, was: &Area) -> Kept<'a> {
        let modules = map.doc.modules_by_id();
        Kept {
            map,
            by_module: modules.map(|(id, module)| (address(module), id)).collect(),
            area,
            moved: (area.bodies == was.bodies).then(|| area.heights.differing(&was.heights)),
        }
    }

    /// The footing of `module` of the scene mapped now, which takes `bounds`: the one it had, where it
    /// is the very module it was on the very ground. A line drawn so far is bent anew at once, and so
    /// is that of a module that came, for it to show with the picture it is of.
    fn footing(
        &self,
        content: &Content,
        module: DocModule,
        bounds: Rect<Meters>,
        off: &OffFrame,
    ) -> Arc<Footing> {
        let was = (self.by_module.get(&address(module.module)))
            .and_then(|&id| self.map.mark(id))
            .map(|mark| &mark.footing)
            .filter(|was| {
                was.bounds == bounds && was.prop_is(prop_of(content, content, module.module))
            });
        let (footing, shows) = match was {
            Some(was) if self.stays(bounds) => return was.clone(),
            Some(was) => (was.unbent(), was.bent().is_some()),
            None => {
                let there = self.map.doc.id(module.pointer);
                let before = there.and_then(|id| self.map.mark(id));
                (
                    Footing::of(content, content, module.module, bounds, &self.area.bodies),
                    before.is_none_or(|before| before.footing.bent().is_some()),
                )
            }
        };
        if shows {
            footing.bend(self.area, off);
        }
        Arc::new(footing)
    }

    fn stays(&self, ground: Rect<Meters>) -> bool {
        let reach = ground.inflate(GROUND_REACH.0, GROUND_REACH.0);
        (self.moved.as_ref())
            .is_some_and(|moved| !moved.iter().any(|moved| moved.intersects(&reach)))
    }
}

/// How far round a point the samples lie that its height is read between.
const GROUND_REACH: Meters = Meters(1.0);

fn address(module: &AreaModule) -> usize {
    std::ptr::from_ref(module).addr()
}

/// Where a module lies on the ground, whatever the ground's height there: its rectangle, the
/// rectangle a glance at it measures (a prop's footprint), and the lines it is drawn with.
pub(super) struct Footing {
    pub bounds: Rect<Meters>,
    pub glanced: Rect<Meters>,
    /// What a thing stands as.
    pub prop: Option<Arc<PropDef>>,
    /// The ways round it on the ground: those it was drawn with, else that round its rectangle.
    outlines: Vec<Vec<Pos<Meters>>>,
    shape: MarkShape,
    /// All of it over the terrain, once it is drawn and the terrain is at hand to its finest.
    bent: OnceLock<Arc<Bent>>,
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
        let prop = prop_of(content, ids, module).cloned();
        let shape = MarkShape::of(module, bounds, prop.as_deref(), walked_by.radius);
        let glanced = match (module, &prop) {
            (AreaModule::Thing(thing), Some(prop)) => {
                (prop.footprint).bounds(thing.at, thing.turn, thing.scale)
            }
            _ => None,
        };
        let drawn: &[Vec<Pos<Meters>>] = match module {
            AreaModule::Life(life) => std::slice::from_ref(&life.outline),
            AreaModule::Place(place) => &place.outlines,
            _ => &[],
        };
        let mut outlines: Vec<_> = (drawn.iter())
            .filter(|outline| !outline.is_empty())
            .cloned()
            .collect();
        if outlines.is_empty() {
            outlines.push(engine::core::geometry::corners(bounds).to_vec());
        }
        Footing {
            bounds,
            glanced: glanced.unwrap_or(bounds),
            prop,
            outlines,
            shape,
            bent: OnceLock::new(),
        }
    }

    fn unbent(&self) -> Footing {
        Footing {
            prop: self.prop.clone(),
            outlines: self.outlines.clone(),
            shape: self.shape.clone(),
            bent: OnceLock::new(),
            ..*self
        }
    }

    fn prop_is(&self, prop: Option<&Arc<PropDef>>) -> bool {
        match (&self.prop, prop) {
            (Some(held), Some(prop)) => Arc::ptr_eq(held, prop),
            (None, None) => true,
            _ => false,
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

    fn bent_over(&self, ground: &mut GroundReader<'_, GroundHeight>) -> Bent {
        let shape = self.shape.lines.iter();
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
            bulb: (self.shape.bulb).map(|(at, height)| (on(ground, at), height)),
        }
    }

    /// The box on the screen around the rectangle.
    pub fn screen_box(&self, canvas: &AreaCanvas) -> ERect {
        canvas.rect(self.bounds)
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

fn prop_of<'c>(
    content: &'c Content,
    ids: &impl IdPaths,
    module: &AreaModule,
) -> Option<&'c Arc<PropDef>> {
    let AreaModule::Thing(Thing {
        prop: Some(prop), ..
    }) = module
    else {
        return None;
    };
    let props = content.table::<PropDef>();
    props.shared(props.id_of(ids.path_of(*prop)?)?)
}

/// How high the model of `prop` stands: none of a prop without one.
pub(super) fn model_height(content: &Content, prop: PropId) -> Option<Meters> {
    let model = prop.get(content).model.as_ref()?;
    let bounds = content.model(&model.path())?.bounds;
    Some(Meters(f64::from(bounds.max.y - bounds.min.y)))
}

/// How tall a module stands over the ground, for picking it by its body: one who stands somewhere by
/// the hitbox of its npc, a thing that is used by its prop; nothing for the flat ones, nor for props, which the
/// picture itself picks.
fn standing_height(content: &Content, module: &AreaModule) -> Meters {
    let stands = match module {
        AreaModule::Thing(Thing {
            used: Some(_),
            prop: Some(prop),
            ..
        }) => (content.table().get(*prop)).and_then(|_: &PropDef| model_height(content, *prop)),
        AreaModule::Life(life) => shapes::standing(life)
            .and_then(|(npc, _)| content.table::<NpcDef>().get(npc))
            .map(|npc| {
                let Hitbox(body) = npc.appearance(content).hitbox(content);
                body.height
            }),
        _ => None,
    };
    stands.unwrap_or(Meters(0.0))
}
