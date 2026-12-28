//! Where each module of a scene lies on the ground of its picture, and how the map marks it and the
//! pointer finds it there. It is worked out beside the frames with the picture and shown from the
//! same frame on, so a mark never stands for something the picture shows elsewhere or not at all;
//! and what it holds of a module is kept from scene to scene until the module, or what it stands on,
//! is another.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, OnceLock};

use bevy::math::DVec3;
use engine::core::content::Content;
use engine::core::ground::{GroundHeight, GroundReader};
use engine::core::math::{Pos, Rect};
use engine::core::units::{MeterPos, Meters};
use engine::core::work::OffFrame;
use engine::systems::actor::Hitbox;
use engine::systems::area::prop::{PropDef, PropId};
use engine::systems::area::{Area, AreaModule, LaidModule, Picture, Thing};
use engine::systems::npc::NpcDef;
use rayon::prelude::*;
use ui::egui::{Pos2, Rect as ERect};

use super::camera::AreaCanvas;
use super::flags::SceneFlags;
use super::hour::DayPreview;
use super::nodes::SceneBundle;
use super::{overlays, shapes};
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
    /// The modules that are there or not, or are otherwise, by the sky they are shown under.
    pub(super) follow_sky: Vec<NodeId>,
    /// The same of what stands by itself, each by its place among the picture's modules.
    pub(super) stand_by_sky: Vec<usize>,
}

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
                    None => Arc::new(Footing::of(content, content, module.module, bounds)),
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
            follow_sky: (modules.par_iter())
                .filter(|module| sky.following(content, module.module).is_some())
                .map(|module| module.id)
                .collect(),
            stand_by_sky: (picture.placed.iter().enumerate())
                .filter(|(_, placed)| {
                    matches!(
                        placed.module,
                        LaidModule::Resident(_) | LaidModule::Object(_)
                    )
                })
                .map(|(index, _)| index)
                .collect(),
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
            && self.follow_sky == other.follow_sky
            && self.stand_by_sky == other.stand_by_sky
    }

    /// The scene mapped, whose nodes its ids are of.
    pub(crate) fn doc(&self) -> &SceneDoc {
        &self.doc
    }

    /// The mark of `id`, a module of the scene mapped that takes room.
    pub(super) fn mark(&self, id: NodeId) -> Option<&Mark> {
        self.marks.get(id).map(|(_, _, mark)| mark)
    }

    /// The mark of `module` of `doc`, where it is the very module that was mapped.
    pub(super) fn mark_of(&self, doc: &SceneDoc, module: DocModule) -> Option<&Mark> {
        let id = self.doc.counterpart(doc, module.id)?;
        std::ptr::eq(self.doc.module(id)?, module.module)
            .then(|| self.mark(id))
            .flatten()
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
        let (now, was) = (&area.heights, &was.heights);
        let compares = now.size() == was.size() && now.relief() == was.relief();
        let modules = map.doc.modules_by_id();
        Kept {
            map,
            by_module: modules.map(|(id, module)| (address(module), id)).collect(),
            area,
            moved: compares.then(|| now.differing(was)),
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
            Some(was) => (was.unbent(), was.is_bent()),
            None => {
                let there = self.map.doc.id(module.pointer);
                let before = there.and_then(|id| self.map.mark(id));
                (
                    Footing::of(content, content, module.module, bounds),
                    before.is_none_or(|before| before.footing.is_bent()),
                )
            }
        };
        if shows && overlays::outlined_on_ground(content, content, module.module) {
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

/// Where a module lies on the ground: its rectangle and the rectangle a glance at it measures (a
/// prop's footprint).
pub(super) struct Footing {
    pub bounds: Rect<Meters>,
    pub glanced: Rect<Meters>,
    /// What a thing stands as.
    pub prop: Option<Arc<PropDef>>,
    /// The ways round it on the ground: those it was drawn with, else that round its rectangle.
    outlines: Vec<Vec<Pos<Meters>>>,
    /// The outlines bent over the terrain, once they are drawn and it is at hand to its finest.
    bent: OnceLock<Lines>,
}

/// Lines over the ground, each closed back to its start.
pub(super) type Lines = Arc<[Arc<[DVec3]>]>;

impl Footing {
    /// The footing of `module`, whose ids are among `ids`' files.
    pub fn of(
        content: &Content,
        ids: &impl IdPaths,
        module: &AreaModule,
        bounds: Rect<Meters>,
    ) -> Footing {
        let prop = prop_of(content, ids, module).cloned();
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
            bent: OnceLock::new(),
        }
    }

    fn unbent(&self) -> Footing {
        Footing {
            bounds: self.bounds,
            glanced: self.glanced,
            prop: self.prop.clone(),
            outlines: self.outlines.clone(),
            bent: OnceLock::new(),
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
        let glanced = canvas.glance(self.glanced)?;
        let (at, across) = glanced;
        canvas.shows(at, across).then_some(glanced)
    }

    /// Whether its lines lie on the terrain as it is to its finest.
    pub fn is_bent(&self) -> bool {
        self.bent.get().is_some()
    }

    /// The outlines bent over the terrain of `area`, which a frame has at hand coarser than it is
    /// until they are bent beside it.
    pub fn lines(&self, area: &Area) -> Lines {
        if let Some(bent) = self.bent.get() {
            return bent.clone();
        }
        let mut ground = area.heights.at_hand().reader();
        let lines = self.over(&mut ground);
        if ground.makes_do() {
            return lines;
        }
        self.bent.get_or_init(|| lines).clone()
    }

    pub fn bend(&self, area: &Area, off: &OffFrame) {
        self.bent
            .get_or_init(|| self.over(&mut area.heights.whole(off).reader()));
    }

    /// The outlines over `ground`, in pieces no longer than `BENT_STEP`.
    fn over(&self, ground: &mut GroundReader<'_, GroundHeight>) -> Lines {
        (self.outlines.iter())
            .map(|corners| {
                let mut round: Vec<DVec3> = (0..corners.len())
                    .flat_map(|side| {
                        let (from, to) = (corners[side], corners[(side + 1) % corners.len()]);
                        let pieces = (from.distance(to).0 / BENT_STEP.0)
                            .ceil()
                            .clamp(1.0, MOST_PIECES) as usize;
                        (0..pieces).map(move |piece| from.lerp(to, piece as f64 / pieces as f64))
                    })
                    .map(|at| DVec3::new(at.x, ground.height_at(at).0, at.y))
                    .collect();
                round.extend(round.first().copied());
                round.into()
            })
            .collect()
    }

    /// The box on the screen around the rectangle.
    pub fn screen_box(&self, canvas: &AreaCanvas) -> ERect {
        canvas.rect(self.bounds)
    }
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
