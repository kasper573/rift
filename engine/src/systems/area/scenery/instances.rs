//! The props of an area's scenery and the copies its covers strew, as the GPU draws them from the
//! scenery's arena. The props stand in the nodes of a tree over the ground ([`tree`]): every
//! chunk the sight reaches holds all of its props, and the ground past it stands in wider nodes
//! the farther it lies, each holding what shows from there, as many nodes as the view's budget
//! allows. A node is worked out off the frame from the area's content and the ground at the
//! node's level, nearest the sight first, and sent to the GPU within the frame's upload budget,
//! unseen: what stood over its ground, a wider node or finer ones, is drawn until everything
//! replacing it stands dressed, and gives way to it in one change. The copies of the covers'
//! pieces stand by chunk within the reach: those the view tells apart as they are strewn, short
//! of those the GPU thins away at that distance however near the eye comes, and of a crowd it
//! doesn't tell apart as few as the grain leaves, each grown to cover as much.

use std::borrow::Cow;
use std::collections::{BTreeSet, VecDeque};
use std::ops::Deref;
use std::sync::Arc;

use bevy::camera::primitives::Aabb;
use bevy::gltf::{Gltf, GltfMaterial};
use bevy::math::{DVec2, DVec3};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::renderer::RenderDevice;
use bevy::tasks::futures::check_ready;

use super::covers::CopyPiece;
use super::expand::{self, ChunkSpan, LaidChunk, PaintChunk, SceneryChunk};
use super::kinds::{PropKindAsked, PropKinds};
use super::lids::lids_over;
use super::made_from::{Held, MadeOtherwise};
use super::plan::{Detail, KEEP_SHARE, Plan, Seen, Sight};
use super::props;
use super::resting::Resting;
use super::tree::{self, Crowds, SceneryNode, ShownProp, Thinning};
use super::{Shortfall, Shortfalls, Streaming, distance_to, ground_loaded, held_heights};
use crate::core::assets;
use crate::core::content::load::FileHashes;
use crate::core::content::{Content, ImageRef};
use crate::core::derived::DerivedKey;
use crate::core::ground::{
    HeightReads, Heightfield, HousedIn, LaidGround, LiquidReads, LiquidSurface, MadeTerrains,
    PaintMap,
};
use crate::core::jobs::Handoff;
use crate::core::math::{Offset, Pos, Rect, Size};
use crate::core::parts::PartKey;
use crate::core::render::camera::Lens;
use crate::core::render::video::{PropDetail, VideoPreferences, ViewDistance};
use crate::core::render::world::cover::{self, Place};
use crate::core::render::world::gpu::arena::{
    BuildingNumbers, ColorVariety, DoorPart, DressedProp, Housed, InstanceArena, InstanceChange,
    InstanceChanges, InstanceRecord, LeafHash, MadeModel, ModelKey, ModelSize, PartMaterial,
    PreparedModel, PreparedPart, PropModels,
};
use crate::core::render::world::gpu::canopy::{Canopy, CanopySpot, StandLook};
use crate::core::render::world::gpu::clipmap::GroundClipmap;
use crate::core::render::world::gpu::impostor::{
    self, AtlasKey, BakeMaterialKey, ImpostorFrame, ImpostorKeys, ImpostorStore, LookBakeKey,
    LookFromAbove, WearBakeKey,
};
use crate::core::render::world::gpu::upload;
use crate::core::render::world::lids::{CardShape, GroundLids, UprightCard};
use crate::core::render::world::lod::{self, GRAIN_PIXELS};
use crate::core::render::world::material::{self, MaterialLook, WorldMaterial};
use crate::core::render::{RenderOrigin, WorldPlace};
use crate::core::units::StoreyPos;
use crate::core::units::{GROUND_ORIGIN, MeterSize, Meters, Storey};
use crate::core::vfx::shader::CompiledVfxShaders;
use crate::core::work::{OffFrame, Work, WorkKind, WorkStep, WorkTask, off_frame};
use crate::systems::area::ModuleKey;
use crate::systems::area::PropSource;
use crate::systems::area::carve::CutModel;
use crate::systems::area::grown::GrownChunk;
use crate::systems::area::material::{MaterialDef, MaterialId};
use crate::systems::area::prop::{PropDef, PropId, Scatter};
use crate::systems::area::sky::{SkyCondition, SkyOver};
use crate::systems::area::stand::GrownLately;
use crate::systems::area::stood_things::CutSource;
use crate::systems::area::{Area, PropPlacement};
use crate::systems::build;
use crate::systems::build::{BuiltKey, BuiltPiece, BuiltShape};

/// The lots of props and copies a sight takes in picked.
pub static PICKING: WorkKind = WorkKind::new("Picking props", WorkStep::Standing);
/// A lot's props and copies stood.
pub static STANDING_LOTS: WorkKind = WorkKind::new("Standing props", WorkStep::Standing);
/// The canopy of the trees that stand laid.
pub static CANOPY: WorkKind = WorkKind::new("Laying the canopy", WorkStep::Standing);

/// What a scenery holds in its arena: the lots standing there, by their keys, those being worked
/// out and those worked out waiting for room in a frame's budget, the models of every prop they
/// draw, held so they stay loaded while any of them stands, what they draw dressed in its
/// materials, and the lots standing for ground since sculpted or painted anew.
pub(super) struct Instances {
    arena: InstanceArena,
    /// The rows the pieces of the covers are drawn at, for the lots worked out off the frame.
    copies: Arc<CopyRows>,
    made: Made,
    canopy: CanopyLaying,
    /// The models of the cut walls wanted, by their rows.
    cut_models: HashMap<u32, ModelKey>,
    /// The models of the built shapes wanted, by their rows.
    built_models: HashMap<u32, MadeModel>,
    expanding: HashMap<u64, (Lot, WorkTask<Expanded>)>,
    expanded: VecDeque<(u64, Lot, Expanded)>,
    models: HashMap<PropId, Handle<Gltf>>,
    /// The models what is dressed is still drawn as, until it is dressed in those they gave way to.
    outgoing: Vec<Handle<Gltf>>,
    dressing: Dressing,
    /// The detail what is dressed was dressed for: a change of it dresses everything again.
    dressed_for: Option<PropDetail>,
    /// How many models had been replaced by what their files hold since, when what is dressed was
    /// dressed.
    dressed_since: u64,
    standing: StandingLots,
    stale: HashSet<u64>,
    /// The lots set working out over ground that has changed since: they stand stale.
    retouched: HashSet<u64>,
    /// Counts each time the props standing change.
    props_revision: u64,
    wanted: Option<Wanted>,
    /// The lots of the latest plan being picked off the frame, for what they are picked for.
    picking: Option<(PickedFor, WorkTask<Picked>)>,
}

/// What a scenery's instances are stood by that follows from its area and the content alone, all of
/// it made anew by [`Made::of`] whenever either changes.
pub(super) struct Made {
    /// How big the model of every prop the area stands is, placed or scattered, as the content
    /// measured it: the nodes above the leaves keep those wide enough to show.
    sizes: Extents,
    /// What the area's props look like from above, as far as that is known, for the canopy, and
    /// those still asked about, each by the key its kind is kept under.
    looks: HashMap<PropId, LookFromAbove>,
    looks_asked: Vec<(PropId, DerivedKey)>,
    /// The props that name the node of their model that is the leaf of a door, each with that name
    /// and drawn as the rest of it with its leaf apart.
    leafed: Arc<Leafed>,
    /// The rows the area's cut walls are drawn at, for the lots worked out off the frame.
    cuts: Arc<CutRows>,
    /// The rows the shapes the area's buildings build are drawn at, for the lots worked out off
    /// the frame.
    built: Arc<BuiltRows>,
    doors: Doors,
}

/// What of a scenery's instances what they are next made of an area goes on from: nothing for one
/// that stood nothing yet.
#[derive(Default)]
pub(super) struct Outlasting {
    cuts: Arc<CutRows>,
    built: Arc<BuiltRows>,
    /// What the lots standing draw.
    drawn: HashSet<Drawn>,
    /// The props whose models are held.
    models: Vec<PropId>,
}

impl Outlasting {
    /// What the instances hold of `content`, the content they stand. A lot may stand on that draws
    /// a prop the content lacks, which nothing of it can be made of otherwise.
    pub(super) fn held(&self, content: &Content) -> Held {
        let table = content.table::<PropDef>();
        let defs = (self.models.iter()).filter_map(|prop| Some((*prop, table.get(*prop)?)));
        let mut held = Held::default();
        for (prop, def) in defs {
            held.props.insert(prop);
            held.materials.extend(def.materials.values());
        }
        held.materials
            .extend(self.built.materials.values().flatten());
        held
    }
}

impl Made {
    /// What the instances of `area` are stood by, no look from above known yet and every door shut.
    pub(super) fn of(content: &Content, area: &Area, before: &Outlasting) -> Made {
        let Outlasting {
            cuts, built, drawn, ..
        } = before;
        // What the area before is drawn by may come to be drawn while this is made.
        let cut_drawn = |row| drawn.contains(&Drawn::Cut(row)) || cuts.draws(row);
        let built_drawn = |row| drawn.contains(&Drawn::Built(row)) || built.of_area.contains(&row);
        Made {
            sizes: sizes_of(content, &area.prop_kinds()),
            looks: HashMap::default(),
            looks_asked: looks_to_ask(content, &area.prop_kinds()),
            leafed: Arc::new(leafed_among(content)),
            cuts: Arc::new(CutRows::following(cuts, area, cut_drawn)),
            built: Arc::new(BuiltRows::following(built, (content, area), built_drawn)),
            doors: Doors::of(content, area),
        }
    }

    /// Takes over from `last` what stands on, the looks but of the props that are `otherwise` and
    /// each door's leaf as far as it stands turned where its source `stays`, and lets
    /// go of the rows only the area before was drawn at but those `drawn` still.
    fn take_over(
        &mut self,
        last: Made,
        otherwise: &MadeOtherwise,
        drawn: impl Fn(Drawn) -> bool,
        stays: impl Fn(PartKey<ModuleKey>) -> bool,
    ) {
        let known = |prop: PropId| {
            let look = last.looks.get(&prop);
            look.filter(|_| !otherwise.props.contains(&prop))
        };
        let looks = &mut self.looks;
        self.looks_asked.retain(|(prop, _)| match known(*prop) {
            Some(look) => {
                looks.insert(*prop, *look);
                false
            }
            None => true,
        });
        Arc::make_mut(&mut self.cuts).keep(|row| drawn(Drawn::Cut(row)));
        Arc::make_mut(&mut self.built).keep(|row| drawn(Drawn::Built(row)));
        let doors = &self.doors.doors;
        self.doors.turned = (last.doors.turned.into_iter())
            .filter(|(source, _)| stays(*source) && doors.contains_key(source))
            .collect();
    }
}

/// What a plan's lots are picked for: the plan, the sizes of the area's props (the tree reaches
/// as far as the largest shows), and the view's budget.
#[derive(Clone)]
struct PickedFor {
    plan: Arc<Plan>,
    sizes: Extents,
    budget: TreeBudget,
}

impl PickedFor {
    fn same(&self, other: &PickedFor) -> bool {
        Arc::ptr_eq(&self.plan, &other.plan)
            && Arc::ptr_eq(&self.sizes, &other.sizes)
            && self.budget == other.budget
    }
}

/// How much of the tree a view stands at the most: so many nodes, each above the leaves holding
/// so many props of a source.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TreeBudget {
    nodes: usize,
    props: u32,
}

impl TreeBudget {
    /// The budget the player's view distance gives the views of `world`.
    fn of(world: &World) -> TreeBudget {
        let distance = world
            .get_resource::<VideoPreferences>()
            .map_or_else(ViewDistance::default, |video| video.view_distance);
        TreeBudget {
            nodes: distance.most_scenery_nodes(),
            props: distance.most_props_a_node(),
        }
    }
}

/// The lots the latest plan wants, worked out once for it: whether every one of them stood fresh
/// and dressed when they were last gone over, with nothing standing changed since, so that a
/// plan wanting the same lots has nothing to stand; whether they stood so already for the plan
/// before; and whether what the plan doesn't keep has been let go of since.
struct Wanted {
    picked_for: PickedFor,
    lots: Vec<Lot>,
    /// How many times wider than the sight itself stands it a node must be for the sight to
    /// ask for its four: 1 where the plan's count of nodes held all it asked for.
    split_over: f64,
    stood: bool,
    carried: bool,
    cleared: bool,
    /// Whether the ground or what stands on it changed since the lots were picked: they stand
    /// on, as the lots of a plan before do, until they are picked anew.
    outdated: bool,
}

impl Instances {
    /// Whether anything is still drawn in the dress it had before a change.
    pub(super) fn outdated(&self) -> bool {
        !self.dressing.to_redress.is_empty()
    }

    /// What the arena of an area holding the content's props and strewing `copies` holds, with
    /// the room `world` gives it.
    pub(super) fn new(
        world: &World,
        content: &Content,
        area: &Area,
        copies: Vec<CopyPiece>,
    ) -> Instances {
        Instances {
            arena: InstanceArena::new(room_in(world)),
            copies: Arc::new(CopyRows::following(&CopyRows::default(), copies, |_| false)),
            made: Made::of(content, area, &Outlasting::default()),
            canopy: CanopyLaying::default(),
            cut_models: HashMap::default(),
            built_models: HashMap::default(),
            expanding: HashMap::default(),
            expanded: VecDeque::new(),
            models: HashMap::default(),
            outgoing: Vec::new(),
            dressing: Dressing::default(),
            dressed_for: None,
            dressed_since: 0,
            standing: StandingLots::default(),
            stale: HashSet::default(),
            retouched: HashSet::default(),
            props_revision: 0,
            wanted: None,
            picking: None,
        }
    }

    /// What of these the next made of an area goes on from.
    pub(super) fn outlasting(&self) -> Outlasting {
        Outlasting {
            cuts: self.made.cuts.clone(),
            built: self.made.built.clone(),
            drawn: self.dressing.lots.keys().copied().collect(),
            models: self.models.keys().copied().collect(),
        }
    }

    /// What the instances of `content` hold beside what they have the world draw, told piece by
    /// piece.
    pub(super) fn told(&self, content: &Content, area: &Area) -> Vec<String> {
        let Instances {
            made,
            // Handed to the world to draw as they come to be.
            arena: _,
            copies: _,
            canopy: _,
            cut_models: _,
            built_models: _,
            models: _,
            outgoing: _,
            dressing: _,
            dressed_for: _,
            dressed_since: _,
            standing: _,
            // Where the work for it has got to.
            expanding: _,
            expanded: _,
            stale: _,
            retouched: _,
            props_revision: _,
            wanted: _,
            picking: _,
        } = self;
        let Made {
            sizes,
            looks,
            looks_asked,
            leafed,
            doors,
            // What stands for a cut or a built shape names its row, whichever that is.
            cuts: _,
            built: _,
        } = made;
        let sizes = (sizes.iter()).map(|(prop, size)| format!("{} {size:?}", prop.path(content)));
        let looks = (looks.iter())
            .map(|(prop, look)| format!("{} from above {look:?}", prop.path(content)));
        let asked = (looks_asked.iter())
            .map(|(prop, _)| format!("{} yet to be seen from above", prop.path(content)));
        let leafed = (leafed.iter())
            .map(|(prop, leaf)| format!("{} has the leaf {leaf}", prop.path(content)));
        (sizes.chain(looks).chain(asked).chain(leafed))
            .chain(doors.told(area))
            .collect()
    }

    /// How many props stand in the arena's leaves, where every prop of a chunk stands.
    pub(super) fn props(&self) -> u32 {
        self.counted(|lot| matches!(lot, Lot::Node(node) if node.level == 0))
    }

    /// How many copies of its covers' pieces stand in the arena.
    pub(super) fn copies(&self) -> u32 {
        self.counted(|lot| matches!(lot, Lot::Copies(..)))
    }

    /// The source of the instance at `instance` among the arena's, none for a cover's copy.
    pub(super) fn source_of(&self, instance: u32) -> Option<PartKey<ModuleKey>> {
        let (key, local) = self.arena.chunk_of(instance)?;
        self.standing
            .get(&key)?
            .sources
            .get(local as usize)
            .copied()
            .flatten()
    }

    /// How many of the instances the arena draws, in leaves and in the nodes above them alike,
    /// stand for `module`.
    pub(super) fn count_standing_for(&self, module: ModuleKey) -> usize {
        let standing = self.standing.of_module(module);
        standing.filter(|stands| stands.lot.shown).count()
    }

    /// Every instance the arena draws that stands for `module` in a leaf, where it stands whole; those
    /// of the nodes above are left out.
    pub(super) fn standing_for(&self, module: ModuleKey) -> impl Iterator<Item = u32> {
        let standing = self.standing.of_module(module);
        standing
            .filter(|StandsFor { lot, .. }| {
                lot.shown && matches!(lot.lot, Lot::Node(node) if node.level == 0)
            })
            .filter_map(|stands| Some(self.arena.first_of(stands.key)? + stands.instance))
    }

    /// Takes in the area's prop sources changed, by what was `made` of the area as it is now, the
    /// props they stood standing until what replaces them does: the lots of props on the stretches
    /// of its ground in `touched` stand anew, and every other lot keeps standing, each of its props
    /// standing for its source but where that is `apart`. What is `otherwise` is drawn so once it can
    /// be, in the dress it had until then.
    pub(super) fn sources_changed(
        &mut self,
        ground: Rect<Meters>,
        made: Made,
        touched: &[Rect<Meters>],
        otherwise: &MadeOtherwise,
        apart: &HashSet<PartKey<ModuleKey>>,
    ) {
        let stays = |source: PartKey<ModuleKey>| !apart.contains(&source);
        let last = std::mem::replace(&mut self.made, made);
        let lots = &self.dressing.lots;
        (self.made).take_over(last, otherwise, |drawn| lots.contains_key(&drawn), stays);
        let (built, cuts) = (&self.made.built, &self.made.cuts);
        self.dressing.redress(|drawn| match drawn {
            Drawn::Prop(prop) | Drawn::Leaf(prop) => otherwise.props.contains(&prop),
            Drawn::Cut(row) => {
                (cuts.models.get(&row)).is_some_and(|cut| otherwise.props.contains(&cut.prop))
            }
            Drawn::Built(row) => (built.materials.get(&row)).is_some_and(|drawn_in| {
                let mut drawn_in = drawn_in.iter();
                drawn_in.any(|material| otherwise.materials.contains(material))
            }),
            Drawn::Copy(_) => false,
        });
        self.built_models
            .retain(|row, _| built.shapes.contains_key(row));
        let another = (self.models).extract_if(|prop, _| otherwise.models.contains(prop));
        let another: Vec<Handle<Gltf>> = another.map(|(_, model)| model).collect();
        let of_another =
            |cut: &ModelKey| another.iter().any(|model| cut.base() == Some(model.id()));
        self.cut_models
            .retain(|row, cut| cuts.models.contains_key(row) && !of_another(cut));
        self.outgoing.extend(another);
        let props = |lot: &Lot| matches!(lot, Lot::Node(_));
        self.expanding.retain(|_, (lot, _)| !props(lot));
        self.expanded.retain(|(_, lot, _)| !props(lot));
        for &source in apart {
            self.standing.forget(source);
        }
        for (key, standing) in self.standing.iter() {
            if !props(&standing.lot) {
                continue;
            }
            let bounds = standing.lot.bounds(ground);
            if touched.iter().any(|stretch| stretch.intersects(&bounds)) {
                self.stale.insert(*key);
            }
        }
        self.props_revision += 1;
        self.pick_again();
    }

    /// Has the canopy laid again, of what stands and grows in the area now.
    pub(super) fn canopy_changed(&mut self) {
        self.canopy.revision += 1;
    }

    /// Strews `copies` in place of the pieces strewn, what those strewed standing until what
    /// replaces it does: on all the ground where any that stay strew `otherwise`, else where the
    /// ground comes to be painted for those that come and go.
    pub(super) fn copies_changed(&mut self, copies: Vec<CopyPiece>, otherwise: bool) {
        let lots = &self.dressing.lots;
        self.copies = Arc::new(CopyRows::following(&self.copies, copies, |row| {
            lots.contains_key(&Drawn::Copy(row))
        }));
        // One worked out for the pieces of before may draw a piece no longer among them.
        let props = |lot: &Lot| matches!(lot, Lot::Node(_));
        self.expanding.retain(|_, (lot, _)| props(lot));
        self.expanded.retain(|(_, lot, _)| props(lot));
        if otherwise {
            self.retouch(|lot| !props(lot));
        }
    }

    /// A number that changes each time the props standing in the arena do.
    pub(super) fn props_revision(&self) -> u64 {
        self.props_revision
    }

    fn counted(&self, of: impl Fn(Lot) -> bool) -> u32 {
        self.standing
            .values()
            .filter(|standing| of(standing.lot))
            .map(|standing| standing.instances)
            .sum()
    }

    /// Works out anew what stands on the stretches of `ground` in `changed`, sculpted or painted
    /// anew, what stands there standing until what replaces it does. A lot being worked out there
    /// stands all the same once it is, and is worked out again: the ground changes while a brush
    /// is dragged, and what stands on it follows as fast as it can be worked out.
    pub(super) fn ground_changed(&mut self, ground: Rect<Meters>, changed: &[Rect<Meters>]) {
        self.retouch(|lot| lot.over_any(ground, changed));
    }

    /// Works out anew the copies strewn on the stretches of `ground` in `changed`, something else
    /// lying over it than before, as [`Instances::ground_changed`] does all that stands there.
    pub(super) fn lids_changed(&mut self, ground: Rect<Meters>, changed: &[Rect<Meters>]) {
        self.retouch(|lot| matches!(lot, Lot::Copies(..)) && lot.over_any(ground, changed));
    }

    fn retouch(&mut self, touched: impl Fn(&Lot) -> bool) {
        let retouched: Vec<u64> = self
            .expanding
            .iter()
            .filter(|(_, (lot, _))| touched(lot))
            .map(|(key, _)| *key)
            .chain(
                self.expanded
                    .iter()
                    .filter(|(_, lot, _)| touched(lot))
                    .map(|(key, ..)| *key),
            )
            .collect();
        self.retouched.extend(retouched);
        self.stale.extend(
            self.standing
                .iter()
                .filter(|(_, standing)| touched(&standing.lot))
                .map(|(key, _)| *key),
        );
        self.pick_again();
    }

    /// Has the lots wanted picked anew, those picked before standing on until they are.
    fn pick_again(&mut self) {
        if let Some(wanted) = self.wanted.as_mut() {
            wanted.outdated = true;
            wanted.stood = false;
        }
        self.picking = None;
    }
}

/// What a chunk of the arena holds: the props standing in a node of the tree over the ground, or
/// the copies a chunk's covers strew there as a view shows them from as near as a detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Lot {
    Node(SceneryNode),
    Copies(SceneryChunk, Detail),
}

impl Lot {
    /// The ground the lot stands over.
    fn bounds(self, ground: Rect<Meters>) -> Rect<Meters> {
        match self {
            Lot::Node(node) => node.bounds(ground),
            Lot::Copies(chunk, _) => chunk.bounds(ground),
        }
    }

    /// Whether the lot stands over any of `stretches` of `ground`.
    fn over_any(self, ground: Rect<Meters>, stretches: &[Rect<Meters>]) -> bool {
        let bounds = self.bounds(ground);
        stretches.iter().any(|stretch| stretch.intersects(&bounds))
    }

    /// Whether `other` stands over the same ground as this lot, at whatever detail.
    fn same_place(self, other: Lot) -> bool {
        match (self, other) {
            (Lot::Node(a), Lot::Node(b)) => a == b,
            (Lot::Copies(a, _), Lot::Copies(b, _)) => a == b,
            _ => false,
        }
    }

    /// The two keys the lot may stand at in the arena: one for what stands, the other for what
    /// replaces it.
    fn keys(self) -> [u64; 2] {
        let (kind, index) = match self {
            Lot::Node(node) => (
                0,
                u64::from(node.level) << (2 * NODE_PLACE_BITS)
                    | u64::from(node.row) << NODE_PLACE_BITS
                    | u64::from(node.column),
            ),
            Lot::Copies(chunk, _) => (
                COPIES_KEY,
                u64::from(chunk.row) << PLACE_BITS | u64::from(chunk.column),
            ),
        };
        [kind | index, kind | REPLACING_KEY | index]
    }
}

const COPIES_KEY: u64 = 1 << 63;
const REPLACING_KEY: u64 = 1 << 62;
/// The bits of a key the column of a copies lot's place takes, under its row's.
const PLACE_BITS: u32 = 30;
/// The bits of a node's key its column and its row each take, under its level's.
const NODE_PLACE_BITS: u32 = 28;

/// The lots standing in the arena, by their keys, found by the modules their instances stand for too.
#[derive(Default)]
struct StandingLots {
    lots: HashMap<u64, Standing>,
    by_module: HashMap<ModuleKey, HashSet<u64>>,
}

/// An instance that stands for a module: its place among those of the lot at `key`.
struct StandsFor<'a> {
    key: u64,
    lot: &'a Standing,
    instance: u32,
    source: PartKey<ModuleKey>,
}

impl StandsFor<'_> {
    /// How it stands, its leaf turned as its door is.
    fn record(&self, doors: &Doors) -> InstanceRecord {
        self.leaf().map_or_else(
            || self.lot.records[self.instance as usize],
            |leaf| leaf.swung(doors.turned(Some(self.source))),
        )
    }

    /// Itself as the leaf of a door, where it is one.
    fn leaf(&self) -> Option<&StoodLeaf> {
        let mut leaves = self.lot.leaves.iter();
        leaves.find(|leaf| leaf.instance == self.instance)
    }
}

impl StandingLots {
    fn insert(&mut self, key: u64, standing: Standing) -> Option<Standing> {
        let stood = self.remove(key);
        for module in standing.modules.each() {
            self.by_module.entry(module).or_default().insert(key);
        }
        self.lots.insert(key, standing);
        stood
    }

    fn remove(&mut self, key: u64) -> Option<Standing> {
        let stood = self.lots.remove(&key)?;
        for module in stood.modules.each() {
            if let Some(lots) = self.by_module.get_mut(&module) {
                lots.remove(&key);
                if lots.is_empty() {
                    self.by_module.remove(&module);
                }
            }
        }
        Some(stood)
    }

    fn get_mut(&mut self, key: u64) -> Option<&mut Standing> {
        self.lots.get_mut(&key)
    }

    /// Every instance that stands for `module`, but for those that stand for what it no longer is.
    fn of_module(&self, module: ModuleKey) -> impl Iterator<Item = StandsFor<'_>> {
        let lots = self.by_module.get(&module).into_iter().flatten();
        let lots = lots.filter_map(|key| Some((*key, self.lots.get(key)?)));
        lots.flat_map(move |(key, lot)| {
            let instances = lot.modules.of_module(module);
            instances.filter_map(move |instance| {
                Some(StandsFor {
                    key,
                    lot,
                    instance,
                    source: lot.sources[instance as usize]?,
                })
            })
        })
    }

    /// Has what stands for `source` stand for nothing, which has changed since.
    fn forget(&mut self, source: PartKey<ModuleKey>) {
        let stands = self.of_module(source.node);
        let stands = stands.filter(|stands| stands.source == source);
        let stands: Vec<(u64, u32)> = stands.map(|stands| (stands.key, stands.instance)).collect();
        for (key, instance) in stands {
            if let Some(lot) = self.get_mut(key) {
                lot.sources[instance as usize] = None;
            }
        }
    }
}

impl Deref for StandingLots {
    type Target = HashMap<u64, Standing>;

    fn deref(&self) -> &HashMap<u64, Standing> {
        &self.lots
    }
}

/// The places of a lot's instances, by the module each stands for.
#[derive(Default)]
struct ModuleInstances(Vec<(ModuleKey, u32)>);

impl ModuleInstances {
    fn of(sources: &[Option<PartKey<ModuleKey>>]) -> ModuleInstances {
        let stands = (0..).zip(sources);
        let stands = stands.filter_map(|(instance, source)| Some(((*source)?.node, instance)));
        let mut instances: Vec<(ModuleKey, u32)> = stands.collect();
        instances.sort_unstable();
        ModuleInstances(instances)
    }

    fn each(&self) -> impl Iterator<Item = ModuleKey> {
        let modules = self.0.chunk_by(|(a, _), (b, _)| a == b);
        modules.filter_map(|of| Some(of.first()?.0))
    }

    fn of_module(&self, module: ModuleKey) -> impl Iterator<Item = u32> + use<'_> {
        let from = self.0.partition_point(|(of, _)| *of < module);
        let of = self.0[from..].iter();
        of.take_while(move |(of, _)| *of == module)
            .map(|(_, instance)| *instance)
    }
}

/// A lot standing in the arena, what it draws, how many instances it holds, and for a lot of
/// props the source of each, none for one since changed while the lot stands until what replaces
/// it does.
struct Standing {
    lot: Lot,
    drawn: HashSet<Drawn>,
    instances: u32,
    sources: Vec<Option<PartKey<ModuleKey>>>,
    modules: ModuleInstances,
    /// How each instance standing for a module stands, its leaves shut.
    records: Vec<InstanceRecord>,
    leaves: Vec<StoodLeaf>,
    /// The instances set aside, by their places among the lot's.
    aside: HashSet<u32>,
    /// The key of what stood at the lot's place before, drawn on until this lot is dressed, so
    /// the place is never bare while the models it needs load.
    replacing: Option<u64>,
    /// Whether the arena draws it: a node stands unseen until everything replacing what was
    /// drawn over its ground stands dressed.
    shown: bool,
}

/// What the lots standing draw, each with how many of them draw it, what of it is dressed in its
/// materials and what has yet to be: kept as lots come and go, so that no frame goes over every
/// lot standing to tell.
#[derive(Default)]
struct Dressing {
    lots: HashMap<Drawn, u32>,
    dressed: HashSet<Drawn>,
    bare: HashSet<Drawn>,
    /// What is dressed for what has changed since, drawn in that dress until it is dressed again.
    to_redress: HashSet<Drawn>,
}

impl Dressing {
    /// Whether everything `standing` draws is dressed.
    fn covers(&self, standing: &Standing) -> bool {
        self.bare.is_empty() || !standing.drawn.iter().any(|drawn| self.bare.contains(drawn))
    }

    /// Counts in a lot that stands from now on, by what it draws.
    fn stands(&mut self, drawn: &HashSet<Drawn>) {
        for &drawn in drawn {
            *self.lots.entry(drawn).or_default() += 1;
            if !self.dressed.contains(&drawn) {
                self.bare.insert(drawn);
            }
        }
    }

    /// Counts out a lot that stands no longer, by what it drew.
    fn leaves(&mut self, drawn: &HashSet<Drawn>) {
        for drawn in drawn {
            let Some(lots) = self.lots.get_mut(drawn) else {
                continue;
            };
            *lots -= 1;
            if *lots == 0 {
                self.lots.remove(drawn);
                self.bare.remove(drawn);
                self.to_redress.remove(drawn);
            }
        }
    }

    fn dress(&mut self, drawn: Drawn) {
        self.bare.remove(&drawn);
        self.to_redress.remove(&drawn);
        self.dressed.insert(drawn);
    }

    /// Has all of what is dressed that `otherwise` tells of dressed again.
    fn redress(&mut self, otherwise: impl Fn(Drawn) -> bool) {
        let dressed = self.dressed.iter().copied();
        self.to_redress
            .extend(dressed.filter(|drawn| otherwise(*drawn)));
    }

    /// What has yet to be dressed: the bare first, as they show nothing until they are.
    fn undressed(&self) -> Vec<Drawn> {
        self.bare.iter().chain(&self.to_redress).copied().collect()
    }

    /// Lets go of the dress of everything neither a lot standing nor one of `coming` draws:
    /// what it let go of.
    fn shed(&mut self, coming: &HashSet<Drawn>) -> Vec<Drawn> {
        let lots = &self.lots;
        let shed: Vec<Drawn> = self
            .dressed
            .extract_if(|dressed| !lots.contains_key(dressed) && !coming.contains(dressed))
            .collect();
        for drawn in &shed {
            self.to_redress.remove(drawn);
        }
        shed
    }
}

/// What an instance in the arena is drawn as: a prop, a copy strewn by a piece of the covers, or
/// what a building builds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Drawn {
    Prop(PropId),
    /// The leaf of a door whose model names one, drawn apart so it turns while the rest of the
    /// door, drawn as the prop, stands.
    Leaf(PropId),
    /// A copy a piece of the covers strews, by the piece's row among them ([`CopyRows`]).
    Copy(u32),
    /// A wall the gates standing in it cut, by its row among the cut ([`CutRows`]).
    Cut(u32),
    /// A shape a building builds, by its row among the built ([`BuiltRows`]).
    Built(u32),
}

impl Drawn {
    /// The prop the arena draws it as: the kinds of what is drawn take turns, as there is no telling
    /// how many of any a scenery comes to draw.
    fn id(self) -> u32 {
        let (turn, row) = match self {
            Drawn::Prop(prop) => (0, prop.raw()),
            Drawn::Leaf(prop) => (1, prop.raw()),
            Drawn::Copy(row) => (2, row),
            Drawn::Cut(row) => (3, row),
            Drawn::Built(row) => (4, row),
        };
        Drawn::KINDS * row + turn
    }

    const KINDS: u32 = 5;

    /// The prop drawn whole as the arena's prop `id`, none where that is anything else.
    fn whole(id: u32) -> Option<PropId> {
        (id.is_multiple_of(Drawn::KINDS)).then(|| PropId::new(id / Drawn::KINDS))
    }

    /// How `shown` is drawn, the cut walls of its area standing at `cuts`: as the cut of it the
    /// gates standing in it make, if any do.
    fn of(cuts: &CutRows, shown: &ShownProp) -> Drawn {
        match shown.source.and_then(|source| cuts.of_area.get(&source)) {
            Some(&row) => Drawn::Cut(row),
            None => Drawn::Prop(shown.placed.prop),
        }
    }
}

/// The row each piece of the covers that strews copies is drawn at, kept for as long as the piece
/// is among the covers' or a lot standing draws it: a lot that stands on through a change of the
/// covers draws what it drew.
#[derive(Default)]
struct CopyRows {
    pieces: HashMap<u32, CopyPiece>,
    /// The rows of the pieces the covers strew now, in their order.
    strewn: Vec<u32>,
}

impl CopyRows {
    /// The rows of `pieces`, each where `before` had it, and of the pieces `before` had that
    /// `drawn` tells are drawn still; a piece new to the covers takes the first row free, never
    /// one `before` held, so no row stands for another piece than it did.
    fn following(
        before: &CopyRows,
        pieces: Vec<CopyPiece>,
        drawn: impl Fn(u32) -> bool,
    ) -> CopyRows {
        let mut kept: HashMap<u32, CopyPiece> = (before.pieces.iter())
            .filter(|(row, _)| drawn(**row))
            .map(|(row, piece)| (*row, piece.clone()))
            .collect();
        let mut free = 0;
        let strewn = pieces
            .into_iter()
            .map(|piece| {
                let held = (before.strewn.iter())
                    .find(|row| before.pieces[*row].material == piece.material);
                let row = held.copied().unwrap_or_else(|| {
                    while kept.contains_key(&free) || before.pieces.contains_key(&free) {
                        free += 1;
                    }
                    free
                });
                kept.insert(row, piece);
                row
            })
            .collect();
        CopyRows {
            pieces: kept,
            strewn,
        }
    }

    /// The pieces the covers strew now, each with its row.
    fn strewn(&self) -> impl Iterator<Item = (u32, &CopyPiece)> + Clone {
        self.strewn.iter().map(|row| (*row, &self.pieces[row]))
    }
}

/// The row each shape the area's buildings build is drawn at, kept for as long as the shape is
/// among the area's or a lot standing draws it: a lot that stands on through a change of the
/// area draws what it drew.
#[derive(Clone, Default)]
struct BuiltRows {
    rows: HashMap<BuiltKey, u32>,
    shapes: HashMap<u32, Arc<BuiltShape>>,
    /// The materials each shape is drawn in: a shape drawn on may be of kinds the content of now
    /// lacks, so it can't be asked again.
    materials: HashMap<u32, Vec<MaterialId>>,
    /// The rows of the area's own shapes.
    of_area: HashSet<u32>,
}

impl BuiltRows {
    /// The rows of `area`'s shapes, each where `before` had it, and of the shapes `before` had
    /// that `drawn` tells are drawn still; a shape new to the area takes the first row free,
    /// never one `before` held, so no row stands for another shape than it did while a model
    /// made for it may linger.
    fn following(
        before: &BuiltRows,
        (content, area): (&Content, &Area),
        drawn: impl Fn(u32) -> bool,
    ) -> BuiltRows {
        let shapes_of = area.built_shapes().map(|shape| (shape.key, shape));
        let wanted: HashMap<BuiltKey, &Arc<BuiltShape>> = shapes_of.collect();
        let mut rows = HashMap::default();
        let mut shapes = HashMap::default();
        let mut materials = HashMap::default();
        for (key, row) in &before.rows {
            let (Some(stood), Some(drawn_in)) = (before.shapes.get(row), before.materials.get(row))
            else {
                continue;
            };
            let (shape, drawn_in) = match wanted.get(key) {
                Some(shape) if !Arc::ptr_eq(shape, stood) => (*shape, shape.materials(content)),
                Some(_) => (stood, drawn_in.clone()),
                None if drawn(*row) => (stood, drawn_in.clone()),
                None => continue,
            };
            rows.insert(*key, *row);
            shapes.insert(*row, shape.clone());
            materials.insert(*row, drawn_in);
        }
        let mut free = 0;
        for shape in area.built_shapes() {
            if rows.contains_key(&shape.key) {
                continue;
            }
            while shapes.contains_key(&free) || before.shapes.contains_key(&free) {
                free += 1;
            }
            rows.insert(shape.key, free);
            shapes.insert(free, shape.clone());
            materials.insert(free, shape.materials(content));
        }
        let of_area = rows.iter().filter(|(key, _)| wanted.contains_key(*key));
        BuiltRows {
            of_area: of_area.map(|(_, row)| *row).collect(),
            rows,
            shapes,
            materials,
        }
    }

    /// Lets go of the rows of no shape of the area but those `drawn`.
    fn keep(&mut self, drawn: impl Fn(u32) -> bool) {
        let kept = |row: u32| self.of_area.contains(&row) || drawn(row);
        self.rows.retain(|_, row| kept(*row));
        self.shapes.retain(|row, _| kept(*row));
        self.materials.retain(|row, _| kept(*row));
    }

    /// How wide the widest of the shapes is.
    fn largest(&self) -> Option<Meters> {
        self.shapes
            .values()
            .map(|shape| extent_of(shape))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    }
}

/// The row each of the area's cut walls is drawn at, kept for as long as the cut is among the
/// area's or a lot standing draws it: a lot that stands on through a change of the area draws
/// what it drew.
#[derive(Clone, Default)]
struct CutRows {
    models: HashMap<u32, CutModel>,
    /// The row of each of the area's walls that is cut.
    of_area: HashMap<PartKey<ModuleKey>, u32>,
}

impl CutRows {
    /// The rows of `area`'s cuts, each where `before` had it, and of the cuts `before` had that
    /// `drawn` tells are drawn still; a cut new to the area takes the first row free, never one
    /// `before` held, so no row stands for another cut than it did while a model made for it
    /// may linger.
    fn following(before: &CutRows, area: &Area, drawn: impl Fn(u32) -> bool) -> CutRows {
        let wanted = area.parts.every::<CutSource>().into_iter();
        let wanted: Vec<(PartKey<ModuleKey>, CutModel)> = wanted
            .filter_map(|(key, cut)| {
                let source = cut.source(key.node);
                let wall = area.parts.part::<PropSource>(source)?.placed()?;
                let openings = cut.carved.openings().into();
                let prop = wall.prop;
                Some((source, CutModel { prop, openings }))
            })
            .collect();
        let stays = |model: &CutModel| wanted.iter().any(|(_, wanted)| wanted == model);
        let mut models: HashMap<u32, CutModel> = before
            .models
            .iter()
            .filter(|(row, model)| stays(model) || drawn(**row))
            .map(|(row, model)| (*row, model.clone()))
            .collect();
        let mut free = 0;
        let mut of_area = HashMap::default();
        for (source, cut) in wanted {
            let kept = (models.iter()).find(|(_, model)| **model == cut);
            let row = kept.map(|(row, _)| *row).unwrap_or_else(|| {
                while models.contains_key(&free) || before.models.contains_key(&free) {
                    free += 1;
                }
                models.insert(free, cut);
                free
            });
            of_area.insert(source, row);
        }
        CutRows { models, of_area }
    }

    /// Lets go of the rows of no cut of the area but those `drawn`.
    fn keep(&mut self, drawn: impl Fn(u32) -> bool) {
        let of_area: HashSet<u32> = self.of_area.values().copied().collect();
        self.models
            .retain(|row, _| of_area.contains(row) || drawn(*row));
    }

    /// Whether a cut of the area is drawn at `row`.
    fn draws(&self, row: u32) -> bool {
        self.of_area.values().any(|drawn| *drawn == row)
    }
}

/// The part of a building the prop of `source` stands in: none for one a stand grows.
fn housing_of(area: &Area, source: Option<PartKey<ModuleKey>>) -> Option<HousedIn> {
    let stands = area.parts.part::<PropSource>(source?)?;
    stands.housed
}

/// How wide across its widest side `shape` is.
fn extent_of(shape: &BuiltShape) -> Meters {
    ModelSize::filling(shape.low, shape.high).extent
}

/// A lot worked out: its instances, what they are drawn as, and for a lot of props the source
/// of each, none for one a stand grows.
struct Expanded {
    records: Vec<InstanceRecord>,
    drawn: HashSet<Drawn>,
    sources: Vec<Option<PartKey<ModuleKey>>>,
    modules: ModuleInstances,
    /// The instances drawn as the leaf of a door apart from the rest of it.
    leaves: HashSet<u32>,
}

/// How big each prop's model is, for the far field to keep the props wide enough to show: none
/// until every model of the area's props is prepared.
type Extents = Arc<HashMap<PropId, ModelSize>>;

/// A canopy worked out, with where it differs from the one laid before it when that is known.
type CanopyWorked = (Arc<Canopy>, Option<Vec<Rect<Meters>>>);

/// The canopy over the area's ground, as far as it has come: the canopy being worked out for a
/// revision of the prop sources, with where it differs from the one laid before, and the one
/// laid last, for the revision it was worked out for; each with whether every kind's look was
/// known to it, or it leaves out those still on their way.
#[derive(Default)]
struct CanopyLaying {
    making: Option<(CanopyFor, WorkTask<CanopyWorked>)>,
    laid: Option<(CanopyFor, Arc<Canopy>)>,
    /// Counts each time what stands or grows in the area comes to look otherwise from above.
    revision: u64,
}

/// Stands in the arena every lot the plan reaches, as far as the frame's budget goes: how many of
/// them don't stand yet, by the kind of lot. The plan's lots are picked off the frame, the lots
/// of the plan before standing on until they are.
pub(super) fn stand(
    world: &mut World,
    streaming: &mut Streaming,
    plan: &Arc<Plan>,
    root: Entity,
) -> Shortfalls {
    let room = room_in(world);
    if streaming.instances.arena.room() != room {
        refit(world, &mut streaming.instances, root, room);
    }
    let extents = streaming.instances.made.sizes.clone();
    let picked_for = PickedFor {
        plan: plan.clone(),
        sizes: extents.clone(),
        budget: TreeBudget::of(world),
    };
    let picking = pick(world, streaming, &picked_for);
    let Some(wanted) = streaming.instances.wanted.as_mut() else {
        return picking;
    };
    if wanted.stood {
        return picking;
    }
    let lots = std::mem::take(&mut wanted.lots);
    let picked = (wanted.picked_for.budget, wanted.split_over);
    let mut shortfalls = stand_lots(world, streaming, plan, root, (&lots, extents, picked));
    let stood = ![shortfalls.props, shortfalls.copies, shortfalls.far]
        .into_iter()
        .any(Shortfall::any)
        && streaming
            .instances
            .standing
            .values()
            .all(|standing| standing.replacing.is_none())
        && !streaming.instances.outdated();
    if let Some(kept) = streaming.instances.wanted.as_mut() {
        kept.lots = lots;
        kept.stood = stood;
        kept.carried = false;
    }
    shortfalls += picking;
    shortfalls
}

/// The records an arena has room for in `world`, on the device that draws it where one does.
fn room_in(world: &World) -> u32 {
    InstanceArena::pooled_room(world.get_resource::<RenderDevice>())
}

/// Lets go of everything the arena holds and makes it anew with `room` records, for the lots
/// wanted to stand in it anew.
fn refit(world: &mut World, instances: &mut Instances, root: Entity, room: u32) {
    instances.arena = InstanceArena::new(room);
    instances.standing = StandingLots::default();
    instances.stale.clear();
    instances.retouched.clear();
    instances.dressing = Dressing::default();
    instances.dressed_for = None;
    instances.props_revision += 1;
    if let Some(wanted) = instances.wanted.as_mut() {
        wanted.stood = false;
        wanted.carried = false;
    }
    changed(world, root, [InstanceChange::Dropped]);
}

/// Takes the lots picked off the frame once they are, and sets them being picked for
/// `picked_for` when neither they nor the lots wanted are for it: what has yet to stand while
/// they are picked, missing where the plan looks at ground the lots wanted don't hold for. Lots
/// picked for a plan the view has since moved on from are taken all the same: a view moving on
/// asks for a plan anew every few frames, and one that waited for the lots of the latest plan
/// alone would take none while it moves.
fn pick(world: &mut World, streaming: &mut Streaming, picked_for: &PickedFor) -> Shortfalls {
    let instances = &mut streaming.instances;
    if let Some((for_, task)) = instances.picking.take() {
        match Handoff::of(world).take(task) {
            Ok(Picked { lots, split_over }) => {
                let stood = instances
                    .wanted
                    .take()
                    .is_some_and(|before| before.stood && same_lots(&before.lots, &lots));
                instances.wanted = Some(Wanted {
                    picked_for: for_,
                    lots,
                    split_over,
                    stood,
                    carried: stood,
                    cleared: false,
                    outdated: false,
                });
            }
            Err(task) => instances.picking = Some((for_, task)),
        }
    }
    let wanted = instances.wanted.as_ref();
    if wanted.is_some_and(|wanted| !wanted.outdated && wanted.picked_for.same(picked_for)) {
        return Shortfalls::default();
    }
    let reached = wanted.is_some_and(|wanted| {
        let (before, now) = (&wanted.picked_for.plan.seen, &picked_for.plan.seen);
        before.at().distance_to(now.at()) < before.holds_within().0
    });
    if instances.picking.is_none() {
        let ground = streaming.area.size.bounds();
        let seen = picked_for.plan.seen;
        let heights = streaming.heights.clone();
        let copies = instances.copies.clone();
        let largest = largest_extent(instances);
        let nodes = picked_for.budget.nodes;
        let task = streaming.work.spawn(
            &PICKING,
            off_frame(move |off| {
                wanted_lots(heights.whole(off), &copies, largest, (&seen, ground), nodes)
            }),
        );
        instances.picking = Some((picked_for.clone(), task));
    }
    let waiting = Shortfall {
        missing: u32::from(!reached),
        stale: 0,
        ahead: u32::from(reached),
    };
    Shortfalls {
        props: waiting,
        ..default()
    }
}

/// Whether `a` and `b` hold the same lots, in whatever order.
fn same_lots(a: &[Lot], b: &[Lot]) -> bool {
    a.len() == b.len() && {
        let held: HashSet<&Lot> = a.iter().collect();
        b.iter().all(|lot| held.contains(lot))
    }
}

/// Stands the lots of `wanted`, as much as a frame's budget allows, and how much of each part of
/// them has yet to stand.
fn stand_lots(
    world: &mut World,
    streaming: &mut Streaming,
    plan: &Plan,
    root: Entity,
    (wanted, extents, (budget, split_over)): (&[Lot], Extents, (TreeBudget, f64)),
) -> Shortfalls {
    let ground = streaming.area.size.bounds();
    let wanted_at: HashMap<[u64; 2], Lot> = wanted.iter().map(|&lot| (lot.keys(), lot)).collect();
    // What is missing is told by the sight itself: its reach and its horizon, without what a
    // plan adds ahead of them.
    let largest = largest_extent(&streaming.instances);
    let now = streaming.sight.map(|sight| {
        let mut now = Seen::of(sight, streaming.heights.at_hand());
        now.reach = sight.reach;
        let horizon = tree_reach(sight.horizon, largest, sight.lens).unwrap_or(sight.reach);
        (now, horizon.0)
    });
    let taken_in = streaming
        .sight
        .map(|sight| Reaches::of(&streaming.instances.copies, sight));
    let view = streaming
        .view
        .map(|view| (view, *world.resource::<RenderOrigin>()));
    let instances = &mut streaming.instances;
    instances
        .expanding
        .retain(|key, (lot, _)| wanted_at.get(&sibling_keys(*key)) == Some(lot));
    instances
        .expanded
        .retain(|(key, lot, _)| wanted_at.get(&sibling_keys(*key)) == Some(lot));
    let mut finished = Vec::new();
    instances
        .expanding
        .retain(|key, (lot, task)| match check_ready(task) {
            Some(expanded) => {
                finished.push((*key, *lot, expanded));
                false
            }
            None => true,
        });
    instances.expanded.extend(finished);
    send(world, streaming, root);
    dress(world, streaming, root);
    retire(world, streaming, root);
    swap(world, streaming, root, wanted);
    let expanded_keys: HashSet<u64> = streaming
        .instances
        .expanded
        .iter()
        .map(|(key, ..)| *key)
        .collect();
    let shown_nodes: Vec<SceneryNode> = streaming
        .instances
        .standing
        .values()
        .filter(|standing| standing.shown)
        .filter_map(|standing| match standing.lot {
            Lot::Node(node) => Some(node),
            Lot::Copies(..) => None,
        })
        .collect();
    let mut over_shown = None;
    let mut shortfalls = Shortfalls::default();
    let mut to_work_out = Vec::new();
    for &lot in wanted {
        let keys = lot.keys();
        let instances = &streaming.instances;
        let standing_as = |key: &u64| {
            instances
                .standing
                .get(key)
                .filter(|standing| standing.lot == lot)
        };
        let drawn = |standing: &Standing| standing.shown && instances.dressing.covers(standing);
        let fresh = keys
            .iter()
            .filter(|key| !instances.stale.contains(*key))
            .find_map(standing_as);
        if fresh.is_some_and(drawn) {
            continue;
        }
        let shortfall = match lot {
            Lot::Node(node) if node.level == 0 => &mut shortfalls.props,
            Lot::Node(_) => &mut shortfalls.far,
            Lot::Copies(..) => &mut shortfalls.copies,
        };
        let standing_there = |key: &u64| {
            instances
                .standing
                .get(key)
                .filter(|standing| standing.lot.same_place(lot))
        };
        let in_view = match (lot, &view) {
            (Lot::Node(node), Some((view, origin))) if node.level > 0 => {
                let bounds = lot.bounds(ground);
                let (low, high) = held_heights(streaming.heights.at_hand(), bounds);
                let spare = bounds.size.width + largest.map_or(0.0, |largest| largest.0);
                view.may_see(
                    origin.world_point(bounds.min(), Meters(low.0 - spare)),
                    origin.world_point(bounds.max(), Meters(high.0 + spare)),
                )
            }
            _ => true,
        };
        let asked_for = in_view
            && match lot {
                Lot::Node(node) => now.as_ref().is_none_or(|(now, horizon)| {
                    tree::due(
                        node,
                        ground,
                        (now, streaming.heights.at_hand()),
                        (*horizon, split_over),
                    )
                }),
                Lot::Copies(..) => {
                    taken_in.is_none_or(|reaches| reaches.copies_over(lot.bounds(ground)))
                }
            };
        let mut finer_drawn = || match lot {
            Lot::Node(node) => over_shown
                .get_or_insert_with(|| nodes_over(&shown_nodes))
                .contains(&node),
            Lot::Copies(..) => false,
        };
        let short = if !asked_for {
            &mut shortfall.ahead
        } else if keys.iter().filter_map(standing_as).any(drawn) {
            &mut shortfall.stale
        } else if finer_drawn() || keys.iter().filter_map(standing_there).any(drawn) {
            &mut shortfall.ahead
        } else {
            &mut shortfall.missing
        };
        *short += 1;
        if fresh.is_some() {
            continue;
        }
        let waiting = keys
            .iter()
            .any(|key| instances.expanding.contains_key(key) || expanded_keys.contains(key));
        if !waiting {
            to_work_out.push((lot, in_view));
        }
    }
    // The lots the view may see come first: among them, and among the rest, in the order the
    // plan picked them.
    to_work_out.sort_by_key(|(_, in_view)| !in_view);
    let mut shared = None;
    for (lot, _) in to_work_out {
        if streaming.instances.expanding.len() >= EXPANDING_AT_ONCE {
            break;
        }
        let keys = lot.keys();
        let finest = !matches!(lot, Lot::Node(node) if node.ground_spacing().is_some());
        if finest && !ground_loaded(streaming, lot.bounds(ground)) {
            continue;
        }
        let instances = &mut streaming.instances;
        let key = match keys
            .iter()
            .find(|key| !instances.standing.contains_key(*key))
        {
            Some(&free) => free,
            None => {
                let [first, replacing] = keys;
                let still_dressing = |key: &u64| {
                    instances
                        .standing
                        .get(key)
                        .is_some_and(|standing| standing.replacing.is_some())
                };
                let newer = if still_dressing(&first) {
                    first
                } else {
                    replacing
                };
                take_away(world, instances, root, newer);
                newer
            }
        };
        let shared = shared.get_or_insert_with(|| SharedGround::of(streaming));
        let task = expansion(
            streaming,
            (&plan.seen, &*shared),
            ground,
            lot,
            (extents.clone(), budget),
        );
        streaming.instances.retouched.remove(&key);
        streaming
            .instances
            .expanding
            .insert(key, (lot, streaming.work.spawn(&STANDING_LOTS, task)));
    }
    shortfalls
}

/// Gives the ground over to the nodes wanted there once they stand: a node drawn that the plan
/// no longer wants gives way when every node of `wanted` over its ground stands dressed, all of
/// them shown and it let go in one change, so nothing drawn leaves before what replaces it
/// stands; a node wanted over ground nothing else is drawn on shows as soon as it stands
/// dressed; and a node neither wanted nor drawn is let go.
fn swap(world: &mut World, streaming: &mut Streaming, root: Entity, wanted: &[Lot]) {
    let instances = &mut streaming.instances;
    let wanted: HashSet<SceneryNode> = wanted
        .iter()
        .filter_map(|lot| match lot {
            Lot::Node(node) => Some(*node),
            Lot::Copies(..) => None,
        })
        .collect();
    let mut ready = HashSet::new();
    let mut drawn = HashSet::new();
    let mut unseen = Vec::new();
    for (key, standing) in instances.standing.iter() {
        let Lot::Node(node) = standing.lot else {
            continue;
        };
        if standing.shown {
            drawn.insert(node);
        } else if !wanted.contains(&node) {
            unseen.push(*key);
        }
        if instances.dressing.covers(standing) {
            ready.insert(node);
        }
    }
    let leaving: Vec<SceneryNode> = drawn
        .iter()
        .filter(|node| !wanted.contains(*node))
        .copied()
        .collect();
    let mut shown: HashSet<SceneryNode> = HashSet::new();
    let mut left = Vec::new();
    let mut held = Vec::new();
    for &node in &leaving {
        let replacing: Vec<SceneryNode> = match wanted_over(&wanted, node) {
            Some(wider) => vec![wider],
            None => wanted
                .iter()
                .filter(|wanted| node.holds(**wanted))
                .copied()
                .collect(),
        };
        if replacing.iter().all(|node| ready.contains(node)) {
            shown.extend(replacing);
            left.push(node);
        } else {
            held.push(node);
        }
    }
    shown.extend(
        wanted
            .iter()
            .filter(|node| ready.contains(*node) && !drawn.contains(*node))
            .filter(|node| {
                !held
                    .iter()
                    .any(|held| held.holds(**node) || node.holds(*held))
            })
            .copied(),
    );
    let mut changes = Vec::new();
    for node in shown {
        if drawn.contains(&node) {
            continue;
        }
        let keys = Lot::Node(node).keys();
        let dressed = |key: &u64| {
            instances
                .standing
                .get(key)
                .is_some_and(|standing| instances.dressing.covers(standing))
        };
        let replaced = |key: &u64| {
            keys.iter().any(|other| {
                instances
                    .standing
                    .get(other)
                    .is_some_and(|standing| standing.replacing == Some(*key))
            })
        };
        let Some(&key) = keys
            .iter()
            .find(|key| dressed(key) && replaced(key))
            .or_else(|| keys.iter().find(|key| dressed(key)))
        else {
            continue;
        };
        if let Some(standing) = instances.standing.get_mut(key) {
            standing.shown = true;
            instances.props_revision += 1;
            changes.push(InstanceChange::Shown { chunk: key });
        }
    }
    changed(world, root, changes);
    for node in left {
        for key in Lot::Node(node).keys() {
            take_away(world, instances, root, key);
        }
    }
    for key in unseen {
        take_away(world, instances, root, key);
    }
}

/// The node of `wanted` that `node` stands within, itself left out.
fn wanted_over(wanted: &HashSet<SceneryNode>, node: SceneryNode) -> Option<SceneryNode> {
    let mut wider = node;
    while wider.level < SceneryNode::TOP {
        wider = wider.parent();
        if wanted.contains(&wider) {
            return Some(wider);
        }
    }
    None
}

/// Every node that one of `nodes` stands within, the nodes themselves left out.
fn nodes_over(nodes: &[SceneryNode]) -> HashSet<SceneryNode> {
    let mut over = HashSet::new();
    for &node in nodes {
        let mut wider = node;
        while wider.level < SceneryNode::TOP {
            wider = wider.parent();
            if !over.insert(wider) {
                break;
            }
        }
    }
    over
}

/// Lets go of every lot of copies standing past what the plan keeps, and of any being worked out
/// there, and of the dress of everything no lot left draws, and the model too unless it is one
/// of the area's own props: those are loaded and their impostors baked as the area is readied,
/// and are kept while it stands, so a walk back to one finds its model and its atlas rather than
/// loading and baking them again. The tree's nodes give way to one another as they stand.
pub(super) fn clear(world: &mut World, streaming: &mut Streaming, plan: &Plan, root: Entity) {
    let mut carried = false;
    if let Some(wanted) = streaming.instances.wanted.as_mut()
        && wanted.stood
    {
        if wanted.cleared {
            return;
        }
        wanted.cleared = true;
        carried = wanted.carried;
    }
    let ground = streaming.area.size.bounds();
    let keep = plan.seen.reach.0 * KEEP_SHARE;
    let largest = largest_extent(&streaming.instances);
    let heights = streaming.heights.at_hand();
    let instances = &streaming.instances;
    let strewn: HashSet<SceneryChunk> = (instances.wanted.iter())
        .filter(|_| !instances.stale.is_empty())
        .flat_map(|wanted| &wanted.lots)
        .filter_map(|lot| match lot {
            Lot::Copies(chunk, _) => Some(*chunk),
            Lot::Node(_) => None,
        })
        .collect();
    // What was strewn before a change, and is not to be strewn again, goes.
    let outlived =
        |key: &u64, chunk: &SceneryChunk| instances.stale.contains(key) && !strewn.contains(chunk);
    let kept = |lot: Lot| match lot {
        Lot::Node(_) => true,
        Lot::Copies(..) => {
            let bounds = lot.bounds(ground);
            distance_to(bounds, plan.seen.at()) <= keep
                && shown(largest, heights, &plan.seen, bounds, KEEP_SHARE)
        }
    };
    let gone: Vec<u64> = instances
        .standing
        .iter()
        .filter(|(key, standing)| match &standing.lot {
            Lot::Node(_) => false,
            Lot::Copies(chunk, _) => !kept(standing.lot) || outlived(key, chunk),
        })
        .map(|(key, _)| *key)
        .collect();
    let instances = &mut streaming.instances;
    instances.expanding.retain(|_, (lot, _)| kept(*lot));
    instances.expanded.retain(|(_, lot, _)| kept(*lot));
    // Lots that stood as they did for the plan before, all of them swept after since, leave
    // nothing to sweep when none goes.
    if carried && gone.is_empty() {
        return;
    }
    for key in gone {
        take_away(world, instances, root, key);
    }
    let coming: HashSet<Drawn> = instances
        .expanded
        .iter()
        .flat_map(|(.., expanded)| &expanded.drawn)
        .copied()
        .collect();
    let props: HashSet<PropId> = instances
        .dressing
        .lots
        .keys()
        .chain(&coming)
        .filter_map(|drawn| prop_of(&instances.made.cuts, &instances.copies, *drawn))
        .collect();
    instances.models.retain(|prop, _| props.contains(prop));
    let models = &instances.models;
    instances
        .cut_models
        .retain(|_, cut| models.values().any(|model| Some(model.id()) == cut.base()));
    let lots = &instances.dressing.lots;
    instances.built_models.retain(|row, _| {
        let drawn = Drawn::Built(*row);
        lots.contains_key(&drawn) || coming.contains(&drawn)
    });
    let changes: Vec<InstanceChange> = instances
        .dressing
        .shed(&coming)
        .into_iter()
        .map(|drawn| InstanceChange::Undressed { prop: drawn.id() })
        .collect();
    changed(world, root, changes);
}

/// Lets the GPU go of everything the scenery under `root` held in its arena.
pub(super) fn drop_arena(world: &mut World, root: Entity) {
    changed(world, root, [InstanceChange::Dropped]);
}

/// The most lots being worked out at once.
const EXPANDING_AT_ONCE: usize = 64;

/// The lots picked for a plan, and how many times wider than the sight itself stands it a node
/// must be for the sight to ask for its four, where the plan's count of nodes ran out.
struct Picked {
    lots: Vec<Lot>,
    split_over: f64,
}

/// Every lot a view of `seen` takes in over `ground`, nearest first: the nodes of the tree its
/// props stand in, `nodes` of them at the most, picked a lead ahead of the sight, and the
/// copies of every chunk within as far as the view shows any piece's, worked out
/// for the detail the nearest eye shows the chunk at, or the finest that thins nothing nearer
/// than that. With no horizon set, the tree reaches as far as the lens still draws the largest
/// prop the area stands, `largest` across.
fn wanted_lots(
    heights: HeightReads<'_>,
    copies: &CopyRows,
    largest: Option<Meters>,
    (seen, ground): (&Seen, Rect<Meters>),
    nodes: usize,
) -> Picked {
    let at = seen.at();
    let lens = seen.lens();
    let horizon = tree_reach(seen.horizon, largest, lens)
        .map_or(seen.reach, |horizon| seen.ahead_of(horizon));
    let cut = tree::wanted_nodes(ground, seen, heights, horizon.0, nodes);
    let split_over = cut.split_over;
    let wanted: Vec<Lot> = cut.nodes.into_iter().map(Lot::Node).collect();
    if copies.strewn.is_empty() {
        return Picked {
            lots: wanted,
            split_over,
        };
    }
    let reaches = Reaches::of(
        copies,
        Sight {
            reach: seen.reach,
            ..seen.sight
        },
    );
    let whole = seen.detail(whole_within(copies, lens).0);
    // Copies stand only as far as the view shows them, so the chunks gone over are as many
    // whatever the sight's reach.
    let reach = reaches.copies;
    let around = Rect::new(
        at - Offset::new(reach, reach),
        Size::new(2.0 * reach, 2.0 * reach),
    );
    let mut strewn: Vec<(SceneryChunk, Lot)> = Vec::new();
    for chunk in SceneryChunk::within(ground, around) {
        let bounds = chunk.bounds(ground);
        if !reaches.copies_over(bounds) || !shown(largest, heights, seen, bounds, 1.0) {
            continue;
        }
        let (low, high) = super::held_heights(heights, bounds);
        let detail = seen.detail(seen.over(bounds, low, high)).max(whole);
        strewn.push((chunk, Lot::Copies(chunk, detail)));
    }
    strewn.sort_by(|(a, _), (b, _)| {
        let (a, b) = (
            seen.order(a.bounds(ground).center()),
            seen.order(b.bounds(ground).center()),
        );
        a.0.cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    Picked {
        lots: nearest_first(
            wanted,
            strewn.into_iter().map(|(_, lot)| lot),
            (seen, ground),
        ),
        split_over,
    }
}

/// The lots of `nodes` and `copies`, each nearest first already, as one run nearest first: a
/// lot of either goes before every lot of the other that lies farther off, so what is strewn
/// at the eyes' feet never waits for the far field to stand.
fn nearest_first(
    nodes: Vec<Lot>,
    copies: impl Iterator<Item = Lot>,
    (seen, ground): (&Seen, Rect<Meters>),
) -> Vec<Lot> {
    let order = |lot: &Lot| seen.order(lot.bounds(ground).center());
    let sooner = |a: (bool, f64), b: (bool, f64)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).is_lt();
    let (mut nodes, mut copies) = (nodes.into_iter().peekable(), copies.peekable());
    let mut lots = Vec::with_capacity(nodes.len());
    while let Some(copy) = copies.peek() {
        let copy_order = order(copy);
        while let Some(node) = nodes.next_if(|node| !sooner(copy_order, order(node))) {
            lots.push(node);
        }
        lots.extend(copies.next());
    }
    lots.extend(nodes);
    lots
}

/// Whether any eye of `seen` stands near enough to `bounds` on `heights` for a prop as large as
/// `largest` to show a pixel there, its reach stretched `share` times: what lies farther stands
/// for nothing. Where the area stands no prop, everything may show.
fn shown(
    largest: Option<Meters>,
    heights: HeightReads<'_>,
    seen: &Seen,
    bounds: Rect<Meters>,
    share: f64,
) -> bool {
    largest.is_none_or(|extent| {
        let (low, high) = super::held_heights(heights, bounds);
        seen.over(bounds, low, high) <= seen.lens().shown_within(extent).0 * share
    })
}

/// How far off a sight the tree of its props reaches: to its `horizon` where it has one, else
/// as far as its `lens` still draws the largest prop of the area, `largest` across. None where
/// the area stands no prop.
fn tree_reach(horizon: Option<Meters>, largest: Option<Meters>, lens: Lens) -> Option<Meters> {
    horizon.or_else(|| largest.map(|extent| lens.shown_within(extent)))
}

/// The extent of the largest of the area's props, none where it stands none.
fn largest_extent(instances: &Instances) -> Option<Meters> {
    instances
        .made
        .sizes
        .values()
        .map(|size| size.extent)
        .chain(instances.made.built.largest())
        .max_by(|a, b| a.0.total_cmp(&b.0))
}

/// How far around an eye at `at` the copies are taken in: as far as the view shows their
/// blades, within the reach.
#[derive(Clone, Copy)]
struct Reaches {
    at: Pos<Meters>,
    copies: f64,
}

impl Reaches {
    fn of(copies: &CopyRows, sight: Sight) -> Reaches {
        let reach = sight.reach.0;
        Reaches {
            at: sight.at,
            copies: copies
                .strewn()
                .map(|(_, piece)| sight.lens.shown_within(piece.largest()).0)
                .fold(0.0, f64::max)
                .min(reach),
        }
    }

    fn copies_over(self, bounds: Rect<Meters>) -> bool {
        distance_to(bounds, self.at) < self.copies
    }
}

/// Lays the canopy over the terrain's clipmap as the area's props stand now, worked out off the
/// frame once every prop's look from above is known: how much of it has yet to be laid.
pub(super) fn lay_canopy(world: &mut World, streaming: &mut Streaming) -> Shortfall {
    let known = take_looks(world, streaming);
    let instances = &mut streaming.instances;
    let wanted = CanopyFor {
        revision: instances.canopy.revision,
        whole: known,
    };
    // One worked out for what stood a while ago is laid all the same, and the next worked out from
    // it: however fast the edits follow one another, the canopy goes on after them.
    let finished = (instances.canopy.making.as_mut())
        .and_then(|(made_for, task)| Some((*made_for, check_ready(task)?)));
    if let Some((made_for, (canopy, changed))) = finished {
        instances.canopy.making = None;
        if let Some(mut clipmap) = world.get_mut::<GroundClipmap>(streaming.terrain) {
            clipmap.cover(canopy.clone(), changed);
        }
        instances.canopy.laid = Some((made_for, canopy));
    }
    let laid_for = instances
        .canopy
        .laid
        .as_ref()
        .map(|(laid_for, _)| *laid_for);
    // A canopy laid while some kind's look comes leaves that kind out, and is laid again once
    // every look has come.
    let lays = match laid_for {
        Some(laid_for) => laid_for != wanted && (known || laid_for.revision != wanted.revision),
        None => true,
    };
    if lays && instances.canopy.making.is_none() {
        let area = streaming.area.clone();
        let sizes = instances.made.sizes.clone();
        let looks = instances.made.looks.clone();
        let before = instances.canopy.laid.as_ref().map(|(_, laid)| laid.clone());
        let task = streaming.work.spawn(&CANOPY, async move {
            let canopy = Canopy::new(
                canopy_spots(&area, &sizes, &looks),
                stand_looks(&area, &sizes, &looks),
            );
            let changed = before.and_then(|before| canopy.changed_from(&before));
            (Arc::new(canopy), changed)
        });
        instances.canopy.making = Some((wanted, task));
    }
    // What a canopy laid has yet to reach of the ground's levels is the ground's to tell.
    Shortfall {
        missing: u32::from(laid_for.is_none()),
        stale: u32::from(laid_for.is_some_and(|laid| laid.revision != wanted.revision)),
        ahead: u32::from(laid_for.is_some_and(|laid| !laid.whole)),
    }
}

/// What a canopy was worked out for: a revision of the prop sources, and whether every kind's
/// look was known to it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct CanopyFor {
    revision: u64,
    whole: bool,
}

/// What the props of `area` look like from above: the ground a placed prop hides is its look's
/// cover of the square framing its model's sphere, at its scale, where it stands; a scatter's
/// over its region, as many a square metre as it strews.
fn canopy_spots(
    area: &Area,
    sizes: &HashMap<PropId, ModelSize>,
    looks: &HashMap<PropId, LookFromAbove>,
) -> Vec<CanopySpot> {
    let hides = |prop: PropId| Some(Hiding::of(sizes.get(&prop)?, looks.get(&prop)?));
    (area.parts.every::<PropSource>().into_iter())
        .filter_map(|(_, source)| match (source.placed(), source.strewn()) {
            (Some(placed), _) => {
                let size = sizes.get(&placed.prop)?;
                let hiding = hides(placed.prop)?;
                let scale = f64::from(placed.scale);
                let framed = 2.0 * size.radius.0 * scale;
                let strewn = (framed * framed).recip() as f32;
                let scaled = placed.scale * placed.scale;
                Some(CanopySpot {
                    region: Rect::new(
                        Pos::new(placed.at.x - framed / 2.0, placed.at.y - framed / 2.0),
                        Size::new(framed, framed),
                    ),
                    cover: strewn * hiding.ground * scaled,
                    side: strewn * hiding.side * scaled,
                    color: hiding.color,
                    lit: hiding.lit,
                    extent: Meters(size.extent.0 * scale),
                    per_square_meter: strewn,
                })
            }
            (None, Some(strewn)) => {
                let mix = &strewn.scatter;
                let hiding = strewn_hiding(mix, &hides)?;
                let (min, max) = (mix.size.min, mix.size.max);
                let mean_square = (min * min + min * max + max * max) / 3.0;
                let thick = mix.per_square_meter * strewn.fills();
                Some(CanopySpot {
                    region: strewn.bounds(),
                    cover: thick * hiding.ground * mean_square,
                    side: thick * hiding.side * mean_square,
                    color: hiding.color,
                    lit: hiding.lit,
                    extent: Meters(f64::from(hiding.extent * (min + max) / 2.0)),
                    per_square_meter: thick,
                })
            }
            _ => None,
        })
        .collect()
}

/// What the stands of each of `area`'s terrains look like from above, by the terrain's place: a
/// square metre painted by the terrain hides what a stand's props do, as many a square metre as
/// the stand grows.
fn stand_looks(
    area: &Area,
    sizes: &HashMap<PropId, ModelSize>,
    looks: &HashMap<PropId, LookFromAbove>,
) -> Vec<Vec<StandLook>> {
    let hides = |prop: PropId| Some(Hiding::of(sizes.get(&prop)?, looks.get(&prop)?));
    let mut by_slot: Vec<Vec<StandLook>> = vec![Vec::new(); area.terrains.len()];
    for grown in area.stands().grown() {
        let stand = &grown.stand;
        let kinds = stand.props.iter().map(|kind| (kind.prop, kind.share));
        let Some(hiding) = props_hiding(kinds, &hides) else {
            continue;
        };
        let (min, max) = (stand.size.min, stand.size.max);
        let mean_square = (min * min + min * max + max * max) / 3.0;
        let Some(looks) = by_slot.get_mut(grown.slot) else {
            continue;
        };
        looks.push(StandLook {
            cover: grown.grown_per_square_meter() as f32 * hiding.ground * mean_square,
            side: grown.grown_per_square_meter() as f32 * hiding.side * mean_square,
            color: hiding.color,
            lit: hiding.lit,
            extent: Meters(f64::from(hiding.extent * (min + max) / 2.0)),
            per_square_meter: grown.grown_per_square_meter() as f32,
            thick: grown.clumps().cloned(),
        });
    }
    by_slot
}

/// The ground a prop hides from above at its model's size, how much of itself it shows from the
/// side, its colour from above and how much of a light from above it turns back, and how wide
/// it is.
#[derive(Clone, Copy)]
struct Hiding {
    ground: f32,
    side: f32,
    color: Vec3,
    lit: f32,
    extent: f32,
}

impl Hiding {
    /// What a prop of a model of `size` hides, looking as `look` from above: the ground under
    /// its look's cover of the square framing its model's sphere, and from the side as tall as
    /// its model stands and as wide as that ground is across.
    fn of(size: &ModelSize, look: &LookFromAbove) -> Hiding {
        let framed = 2.0 * size.radius.0 as f32;
        let ground = look.cover * framed * framed;
        Hiding {
            ground,
            side: size.tall.0 as f32 * ground.sqrt(),
            color: Vec3::new(look.color.red, look.color.green, look.color.blue),
            lit: look.lit,
            extent: size.extent.0 as f32,
        }
    }
}

/// What `mix`'s props hide from above, one of them on average, as a patch strews them alike.
fn strewn_hiding(mix: &Scatter, hides: &impl Fn(PropId) -> Option<Hiding>) -> Option<Hiding> {
    props_hiding(mix.props.iter().map(|&prop| (prop, 1.0)), hides)
}

/// What one of `props` hides from above on average, each as common among them as its share
/// says: how they look weighs by the ground each hides as well.
fn props_hiding(
    props: impl Iterator<Item = (PropId, f32)>,
    hides: &impl Fn(PropId) -> Option<Hiding>,
) -> Option<Hiding> {
    let hidings: Vec<(Hiding, f32)> = props
        .filter_map(|(prop, share)| Some((hides(prop)?, share)))
        .collect();
    let shares: f32 = hidings.iter().map(|(_, share)| share).sum();
    if shares <= 0.0 {
        return None;
    }
    let ground: f32 = hidings
        .iter()
        .map(|(hiding, share)| hiding.ground * share)
        .sum();
    let seen = ground.max(f32::EPSILON);
    let mean = |of: fn(&Hiding) -> f32| {
        hidings
            .iter()
            .map(|(hiding, share)| of(hiding) * hiding.ground * share)
            .sum::<f32>()
            / seen
    };
    Some(Hiding {
        ground: ground / shares,
        side: hidings
            .iter()
            .map(|(hiding, share)| hiding.side * share)
            .sum::<f32>()
            / shares,
        color: hidings
            .iter()
            .map(|(hiding, share)| hiding.color * hiding.ground * *share)
            .sum::<Vec3>()
            / seen,
        lit: mean(|hiding| hiding.lit),
        extent: mean(|hiding| hiding.extent),
    })
}

/// The part of its model each door's prop names as its leaf.
type Leafed = HashMap<PropId, Arc<str>>;

/// The props of `content` that name the leaf of a door in their model, each with that name.
fn leafed_among(content: &Content) -> Leafed {
    let props = content.table::<PropDef>().ids();
    props
        .filter_map(|prop| Some((prop, leaf_of(prop.get(content))?.into())))
        .collect()
}

/// How big the model of each of `props` of `content` that has one is, as the content measured it,
/// with how far its shaders draw past it.
fn sizes_of(content: &Content, props: &BTreeSet<PropId>) -> Extents {
    Arc::new(
        props
            .iter()
            .filter_map(|&prop| {
                let def = prop.get(content);
                def.model_file()?;
                let size = def.info(content).map_or(
                    ModelSize {
                        extent: Meters(0.0),
                        tall: Meters(0.0),
                        radius: Meters(0.0),
                    },
                    |info| ModelSize::filling(info.bounds.min, info.bounds.max),
                );
                Some((prop, size.grown(props::overhang(content, def))))
            })
            .collect(),
    )
}

/// Each of `props` of `content`, with the key how its kind is seen from above is kept under.
fn looks_to_ask(content: &Content, props: &BTreeSet<PropId>) -> Vec<(PropId, DerivedKey)> {
    props
        .iter()
        .map(|&prop| (prop, PropKinds::key(content, prop)))
        .collect()
}

/// Takes in what the area's props look like from above as far as it has come, of those still
/// asked about: whether every one is known now, a kind nothing sees from above with no look.
fn take_looks(world: &mut World, streaming: &mut Streaming) -> bool {
    let instances = &mut streaming.instances;
    if instances.made.looks_asked.is_empty() {
        return true;
    }
    let mut kinds = world.resource_mut::<PropKinds>();
    let content = &streaming.content;
    let looks = &mut instances.made.looks;
    instances.made.looks_asked.retain(|(prop, key)| {
        match kinds.ask(&streaming.work, (key, content, *prop)) {
            PropKindAsked::Coming => true,
            PropKindAsked::Seen(seen) => {
                looks.insert(*prop, seen.look);
                false
            }
            PropKindAsked::Unseen => false,
        }
    });
    instances.made.looks_asked.is_empty()
}

/// How near the eye every piece's copies stand as they are strewn: each told apart from the next,
/// and none so small the GPU thins it.
fn whole_within(copies: &CopyRows, lens: Lens) -> Meters {
    let showing = |pixels_per_meter: f32| lens.pixels_per_meter(Meters(1.0)) / pixels_per_meter;
    Meters(f64::from(
        copies
            .strewn()
            .map(|(_, piece)| {
                let smallest = piece.extent.0 as f32 * piece.spread.size.0;
                let apart = GRAIN_PIXELS * piece.spread.per_square_meter.max(f32::EPSILON).sqrt();
                showing(GRAIN_PIXELS / smallest.max(f32::EPSILON)).min(showing(apart))
            })
            .fold(f32::INFINITY, f32::min),
    ))
}

/// The other key of the pair `key` belongs to, with `key` itself.
fn sibling_keys(key: u64) -> [u64; 2] {
    let first = key & !REPLACING_KEY;
    [first, first | REPLACING_KEY]
}

/// The work of laying out `lot` to stand at `key`, off the frame.
fn expansion(
    streaming: &Streaming,
    (seen, shared): (&Seen, &SharedGround),
    ground: Rect<Meters>,
    lot: Lot,
    (extents, budget): (Extents, TreeBudget),
) -> impl Future<Output = Expanded> + Send + 'static {
    let anchor = lot.bounds(ground).origin;
    let content = streaming.content.clone();
    let area = streaming.area.clone();
    let lying = shared.clone();
    let copies = streaming.instances.copies.clone();
    let built = streaming.instances.made.built.clone();
    let cuts = streaming.instances.made.cuts.clone();
    let leafed = streaming.instances.made.leafed.clone();
    let numbers = streaming.numbers.clone();
    let lens = seen.lens();
    off_frame(move |off| match lot {
        Lot::Node(node) => match node.chunk() {
            Some(chunk) => props_expanded(
                &area,
                &lying,
                (ground, chunk),
                &extents,
                (&built, &cuts, &leafed, &numbers),
                off,
            ),
            None => node_expanded(
                &area,
                (&lying, off),
                (ground, node),
                &extents,
                Thinning::of(node.level, lens, budget.props),
                (&built, &cuts, &leafed, &numbers),
            ),
        },
        Lot::Copies(chunk, detail) => {
            let ground = Ground {
                laid: lying.laid(&area),
                bounds: ground,
                lids: &|stretch| lids_over((&content, &area), &lying, stretch, off),
            };
            copies_expanded(&ground, &copies, chunk, (lens, detail), anchor, off)
        }
    })
}

/// The ground as it stands when work on it is set out, shared by all the work set out then: each
/// copy of the ground copies the whole table of its tiles.
#[derive(Clone)]
pub(super) struct SharedGround {
    pub heights: Arc<Heightfield>,
    pub paint: Arc<PaintMap>,
    pub liquid: Arc<LiquidSurface>,
    grown: Arc<GrownLately>,
    /// Where it isn't the area's own.
    apart: Vec<Rect<Meters>>,
    pub resting: Resting,
    /// The terrains made on it, each terrain read by its place among the area's.
    made: MadeTerrains,
}

impl SharedGround {
    pub(super) fn of(streaming: &Streaming) -> SharedGround {
        SharedGround {
            heights: Arc::new(streaming.heights.clone()),
            paint: Arc::new(streaming.paint.clone()),
            liquid: Arc::new(streaming.liquid.clone()),
            grown: streaming.grown.clone(),
            apart: (streaming.laid_over.as_ref())
                .map_or_else(Vec::new, |laid_over| laid_over.apart.clone()),
            resting: streaming.resting,
            made: match &streaming.places {
                Some(places) => streaming.area.made_terrains.read_as(places.clone()),
                None => streaming.area.made_terrains.clone(),
            },
        }
    }

    /// The ground as it lies under the air of `area`, the area it is of.
    pub(super) fn laid<'a>(&'a self, area: &'a Area) -> LaidGround<'a> {
        LaidGround {
            made: &self.made,
            ..area.laid_on(&self.heights, &self.paint, &self.liquid)
        }
    }

    /// The heights and the liquid what stands on the ground rests on.
    pub(super) fn surfaces<'g>(&'g self, off: &'g OffFrame) -> (HeightReads<'g>, LiquidReads<'g>) {
        (self.heights.whole(off), self.liquid.whole(off))
    }

    /// What the stands of `area`, the area it is of, grow in `chunk`.
    pub(super) fn grown_in(
        &self,
        area: &Area,
        chunk: SceneryChunk,
        off: &OffFrame,
    ) -> Arc<GrownChunk> {
        let ground = area.size.bounds();
        let bounds = chunk.bounds(ground);
        if !self.apart.iter().any(|apart| apart.intersects(&bounds)) {
            return area.grown_in(chunk, off);
        }
        let (stands, clearing) = (area.stands(), area.strew_clearing());
        (self.grown).grown_in(stands, (self.laid(area), off), clearing, ground, chunk)
    }
}

/// The props standing in `chunk` of `area`'s `ground` as the arena holds them, placed, scattered
/// and grown by its terrains' stands, each on the ground under it as it is `lying`, their models as
/// large as `extents` says, and what its buildings there build.
fn props_expanded(
    area: &Area,
    lying: &SharedGround,
    (ground, chunk): (Rect<Meters>, SceneryChunk),
    extents: &HashMap<PropId, ModelSize>,
    (built, cuts, leafed, numbers): (&BuiltRows, &CutRows, &Leafed, &BuildingNumbers),
    off: &OffFrame,
) -> Expanded {
    let anchor = chunk.bounds(ground).origin;
    let crowds = Crowds::new(area, extents);
    let span = ChunkSpan::of(chunk);
    let grown = lying.grown_in(area, chunk, off);
    let shown: Vec<ShownProp> = expand::sourced_props_within(area, &span)
        .into_iter()
        .map(|(source, _, placed)| crowds.sourced(source, placed.clone()))
        .chain((grown.props.iter()).map(|grown| crowds.grown(grown.clone())))
        .filter(|shown| extents.contains_key(&shown.placed.prop))
        .collect();
    let drawn: Vec<Drawn> = shown.iter().map(|shown| Drawn::of(cuts, shown)).collect();
    let mut expanded = Expanded {
        records: shown
            .iter()
            .zip(&drawn)
            .map(|(shown, drawn)| {
                prop_record(
                    area.snap_surfaces()
                        .stand(lying.surfaces(off), &shown.placed),
                    (shown, drawn.id()),
                    (anchor, numbers.housed(housing_of(area, shown.source))),
                )
            })
            .collect(),
        drawn: drawn.into_iter().collect(),
        sources: shown.iter().map(|shown| shown.source).collect(),
        modules: ModuleInstances::default(),
        leaves: HashSet::default(),
    };
    stand_leaves(&mut expanded, leafed);
    stand_built(
        &mut expanded,
        area,
        (built, numbers),
        (&span, anchor),
        |_| true,
    );
    expanded.modules = ModuleInstances::of(&expanded.sources);
    expanded
}

/// The props standing in `node`, above the leaves of `area`'s `ground`, as the arena holds them:
/// those of its sources `thinning` keeps, each on the ground under it as it lies at the node's
/// level, and what its buildings there build that shows as large as a prop placed by itself must.
fn node_expanded(
    area: &Area,
    (lying, off): (&SharedGround, &OffFrame),
    (ground, node): (Rect<Meters>, SceneryNode),
    extents: &HashMap<PropId, ModelSize>,
    thinning: Thinning,
    (built, cuts, leafed, numbers): (&BuiltRows, &CutRows, &Leafed, &BuildingNumbers),
) -> Expanded {
    let anchor = node.bounds(ground).origin;
    let mut shown = tree::node_props(
        area,
        (lying.laid(area), off),
        (ground, node),
        extents,
        thinning,
    );
    shown.retain(|shown| extents.contains_key(&shown.placed.prop));
    let stands = |placed: &PropPlacement| match node.ground_spacing() {
        Some(spacing) => area
            .snap_surfaces()
            .stand_from_afar(lying.surfaces(off), placed, spacing),
        None => area.snap_surfaces().stand(lying.surfaces(off), placed),
    };
    let drawn: Vec<Drawn> = shown.iter().map(|shown| Drawn::of(cuts, shown)).collect();
    let mut expanded = Expanded {
        records: shown
            .iter()
            .zip(&drawn)
            .map(|(shown, drawn)| {
                prop_record(
                    stands(&shown.placed),
                    (shown, drawn.id()),
                    (anchor, numbers.housed(housing_of(area, shown.source))),
                )
            })
            .collect(),
        drawn: drawn.into_iter().collect(),
        sources: shown.iter().map(|shown| shown.source).collect(),
        modules: ModuleInstances::default(),
        leaves: HashSet::default(),
    };
    stand_leaves(&mut expanded, leafed);
    let span = node.chunks(ground);
    stand_built(
        &mut expanded,
        area,
        (built, numbers),
        (&span, anchor),
        |piece| {
            let shows =
                lod::coarsest_grain_drawn_at(extent_of(&piece.shape).0, tree::share_at(piece.at));
            shows >= thinning.least_placed()
        },
    );
    expanded.modules = ModuleInstances::of(&expanded.sources);
    expanded
}

/// Adds to `expanded` the leaf of each door among its props whose model names one, `leafed`,
/// standing where its door stands.
fn stand_leaves(expanded: &mut Expanded, leafed: &Leafed) {
    for instance in 0..expanded.records.len() {
        let record = expanded.records[instance];
        let Some(door) = Drawn::whole(record.prop).filter(|prop| leafed.contains_key(prop)) else {
            continue;
        };
        let leaf = Drawn::Leaf(door);
        expanded.leaves.insert(expanded.records.len() as u32);
        expanded.records.push(InstanceRecord {
            prop: leaf.id(),
            ..record
        });
        expanded.sources.push(expanded.sources[instance]);
        expanded.drawn.insert(leaf);
    }
}

/// Adds to `expanded` what `area`'s buildings build in the chunks of `span`, of the pieces
/// `keeps` keeps, each told from `anchor` and standing for the source of what it is built of.
fn stand_built(
    expanded: &mut Expanded,
    area: &Area,
    (built, numbers): (&BuiltRows, &BuildingNumbers),
    (span, anchor): (&ChunkSpan, Pos<Meters>),
    keeps: impl Fn(&BuiltPiece) -> bool,
) {
    for (source, piece) in expand::pieces_within(area, span) {
        let Some(&row) = built.rows.get(&piece.shape.key) else {
            continue;
        };
        if !keeps(piece) {
            continue;
        }
        let drawn = Drawn::Built(row);
        expanded.records.push(InstanceRecord {
            position: [
                (piece.at.x - anchor.x) as f32,
                piece.foot.0 as f32,
                (piece.at.y - anchor.y) as f32,
            ],
            yaw: -piece.yaw.radians().0,
            scale: 1.0,
            prop: drawn.id(),
            seed: tree::seed_standing_at(piece.at),
            lean: [0.0, 0.0],
            housed: numbers.housed(piece.housed),
        });
        expanded.drawn.insert(drawn);
        expanded.sources.push(Some(source));
    }
}

/// The ground copies are strewn over, the bounds of all of it, and what lies over a stretch of it.
struct Ground<'a> {
    laid: LaidGround<'a>,
    bounds: Rect<Meters>,
    lids: &'a (dyn Fn(Rect<Meters>) -> GroundLids + Sync),
}

/// The copies the pieces of `copies` strew in `chunk` of `ground` as a view through `lens` shows
/// them at `detail`, as the arena holds them: of a piece the view
/// tells apart, every copy it strews short of those the GPU thins away there; of one it doesn't,
/// as few as the grain leaves, each grown to cover as much; and nothing of a piece too small to
/// show, nor of what would stand up through something lying over the ground.
fn copies_expanded(
    ground: &Ground,
    copies: &CopyRows,
    chunk: SceneryChunk,
    (lens, detail): (Lens, Detail),
    anchor: Pos<Meters>,
    off: &OffFrame,
) -> Expanded {
    let bounds = chunk.bounds(ground.bounds);
    let pixels_per_meter = lens.pixels_per_meter(detail.distance());
    let mut records = Vec::new();
    let mut drawn = HashSet::default();
    let shown = |piece: &CopyPiece| detail.distance().0 <= lens.shown_within(piece.largest()).0;
    let (laid, lids): (Vec<LaidChunk>, Option<GroundLids>) =
        if copies.strewn().any(|(_, piece)| shown(piece)) {
            let laid = paint_chunks(bounds).map(|paint| LaidChunk::of(ground.laid, paint, off));
            (laid.collect(), Some((ground.lids)(bounds)))
        } else {
            (Vec::new(), None)
        };
    let grows = |piece: &CopyPiece, place: &Place| {
        // A copy grown to stand for others lies no higher than the largest of its kind.
        let scale = place.scale.min(piece.spread.size.1);
        let aside = piece.foot.0 * f64::from(scale);
        let reach = Rect::new(place.at, Size::zero()).inflate(aside, aside);
        let over = lids.as_ref().map(|lids| lids.over(reach));
        over.is_none_or(|over| {
            ![DVec2::X, DVec2::Y].into_iter().any(|way| {
                over.pierced_by(&UprightCard {
                    foot: DVec3::new(place.at.x, place.height.0, place.at.y),
                    half: way * aside,
                    tall: piece.height.0 * f64::from(scale),
                    shape: CardShape::Sheet,
                })
            })
        })
    };
    for (row, piece) in copies.strewn() {
        let extent = piece.extent.0 as f32;
        if !shown(piece) {
            continue;
        }
        let told_apart = piece.spread.told_apart(extent, pixels_per_meter);
        let spread = if told_apart {
            piece.spread
        } else {
            piece.spread.grained(extent, pixels_per_meter)
        };
        let before = records.len();
        for paint in &laid {
            let places = expand::strewn_in(paint, piece.cover, &spread, piece.grown.as_ref());
            records.extend(
                places
                    .iter()
                    .filter(|place| !told_apart || kept(place, extent, pixels_per_meter))
                    .filter(|place| grows(piece, place))
                    .map(|place| copy_record(place, Drawn::Copy(row).id(), anchor)),
            );
        }
        if records.len() > before {
            drawn.insert(Drawn::Copy(row));
        }
    }
    Expanded {
        records,
        drawn,
        sources: Vec::new(),
        modules: ModuleInstances::default(),
        leaves: HashSet::default(),
    }
}

/// Whether the GPU draws the copy at `place`, `extent` across at its size, anywhere as far off the
/// eye as a view at `pixels_per_meter` shows it or farther: one too small for the grain is kept by
/// its seed, as one of the share of its kind the view draws there.
fn kept(place: &Place, extent: f32, pixels_per_meter: f32) -> bool {
    let across = extent * place.scale * pixels_per_meter;
    f64::from(place.seed) < lod::share_drawn(f64::from(across / GRAIN_PIXELS))
}

/// The chunks of paint whose first cell lies in `bounds`, so every chunk of paint is strewn by
/// one chunk of the scenery alone.
fn paint_chunks(bounds: Rect<Meters>) -> impl Iterator<Item = PaintChunk> {
    let side = PaintChunk::SIDE.0;
    let first = |at: f64, origin: f64| ((at - origin) / side).ceil().max(0.0) as u32;
    let origin = GROUND_ORIGIN;
    let columns = first(bounds.min_x(), origin.x)..first(bounds.max_x(), origin.x);
    let rows = first(bounds.min_y(), origin.y)..first(bounds.max_y(), origin.y);
    rows.flat_map(move |row| {
        columns
            .clone()
            .map(move |column| PaintChunk { column, row })
    })
}

/// Sends the lots worked out to the arena, nearest first as they were asked for, as many as the
/// frame's budget and the arena's room hold, wanting the models of what they draw, each to take
/// the place of what stands at its pair's other key once it is dressed. A lot the arena has no
/// room for waits, and what stands at its place shows meanwhile. A node is sent unseen, to be
/// shown once it may take the ground over.
fn send(world: &mut World, streaming: &mut Streaming, root: Entity) {
    while let Some((_, _, expanded)) = streaming.instances.expanded.front() {
        let records = expanded.records.len();
        if !streaming.instances.arena.has_room_for(records) {
            return;
        }
        if !upload::spend(world, records * InstanceRecord::BYTES as usize) {
            return;
        }
        let Some((key, lot, expanded)) = streaming.instances.expanded.pop_front() else {
            return;
        };
        let mut models_of = HashMap::new();
        for &drawn in &expanded.drawn {
            let row = drawn.id();
            let Some(prop) = prop_of(
                &streaming.instances.made.cuts,
                &streaming.instances.copies,
                drawn,
            ) else {
                if let Drawn::Built(built) = drawn {
                    models_of.insert(row, built_model(world, streaming, built));
                }
                continue;
            };
            let def = prop.get(&streaming.content);
            let Some(file) = def.model_file() else {
                continue;
            };
            let model = streaming
                .instances
                .models
                .entry(prop)
                .or_insert_with(|| {
                    let model = assets::model(
                        world.resource::<crate::core::work::Work>(),
                        world.resource::<AssetServer>(),
                        file.to_owned(),
                    );
                    if let Some(mut models) = world.get_resource_mut::<PropModels>() {
                        models.want(
                            &model,
                            build::cut_ever(&streaming.content, prop),
                            leaf_of(def),
                        );
                    }
                    model
                })
                .clone();
            let key = match drawn {
                Drawn::Cut(row) => {
                    let openings = streaming.instances.made.cuts.models[&row].openings.clone();
                    *streaming
                        .instances
                        .cut_models
                        .entry(row)
                        .or_insert_with(|| {
                            world
                                .get_resource_mut::<PropModels>()
                                .map_or(ModelKey::Whole(model.id()), |mut models| {
                                    models.want_cut(&model, openings)
                                })
                        })
                }
                _ => match door_part(&streaming.instances.made.leafed, drawn) {
                    Some((leaf, part)) => want_part(world, &model, leaf, part),
                    None => ModelKey::Whole(model.id()),
                },
            };
            models_of.insert(row, key);
        }
        let instances = &mut streaming.instances;
        let anchor = lot.bounds(streaming.area.size.bounds()).origin;
        let shown = matches!(lot, Lot::Copies(..));
        let leaves = instances.made.doors.leaves_of(&expanded);
        let mut drawn = Cow::Borrowed(&expanded.records);
        for leaf in &leaves {
            let turned = instances
                .made
                .doors
                .turned(expanded.sources[leaf.instance as usize]);
            drawn.to_mut()[leaf.instance as usize] = leaf.swung(turned);
        }
        let aside: HashSet<u32> = (streaming.aside.modules.iter())
            .flat_map(|module| expanded.modules.of_module(*module))
            .collect();
        for &instance in &aside {
            let stands = &mut drawn.to_mut()[instance as usize];
            *stands = set_aside(stands);
        }
        let placed = instances
            .arena
            .insert(key, &drawn, |prop| models_of[&prop], (anchor, shown))
            .expect("the arena had room for the lot before anything else changed in it");
        if instances.retouched.remove(&key) {
            instances.stale.insert(key);
        } else {
            instances.stale.remove(&key);
        }
        if matches!(lot, Lot::Node(_)) {
            instances.props_revision += 1;
        }
        let [first, replacing] = sibling_keys(key);
        let replaced = if key == first { replacing } else { first };
        instances.dressing.stands(&expanded.drawn);
        let stood = instances.standing.insert(
            key,
            Standing {
                lot,
                drawn: expanded.drawn,
                instances: expanded.records.len() as u32,
                records: if expanded.sources.is_empty() {
                    Vec::new()
                } else {
                    expanded.records
                },
                sources: expanded.sources,
                modules: expanded.modules,
                leaves,
                aside,
                replacing: instances
                    .standing
                    .contains_key(&replaced)
                    .then_some(replaced),
                shown,
            },
        );
        if let Some(stood) = stood {
            instances.dressing.leaves(&stood.drawn);
        }
        changed(world, root, placed);
    }
}

/// Has every instance drawn that the nodes set aside stand drawn no more, and those of nodes no
/// longer set aside drawn again: but for one whose module has changed since, which stays undrawn
/// until what replaces its lot stands.
pub(super) fn settle_aside(world: &mut World, streaming: &mut Streaming, root: Entity) {
    let aside = &mut streaming.aside;
    let unsettled = std::mem::replace(&mut aside.unsettled, aside.modules.clone());
    let instances = &mut streaming.instances;
    let mut settled = Vec::new();
    for module in unsettled {
        let goes = aside.modules.contains(&module);
        let standing = instances.standing.of_module(module);
        for stands in standing.filter(|stands| stands.lot.aside.contains(&stands.instance) != goes)
        {
            settled.push((
                stands.key,
                stands.instance,
                goes,
                stands.record(&instances.made.doors),
            ));
        }
    }
    let mut moved = Vec::new();
    for (key, instance, goes, stands) in settled {
        let Some(lot) = instances.standing.get_mut(key) else {
            continue;
        };
        let undrawn = set_aside(&stands);
        let between = if goes {
            lot.aside.insert(instance);
            [&stands, &undrawn]
        } else {
            lot.aside.remove(&instance);
            [&undrawn, &stands]
        };
        moved.extend(instances.arena.moved(key, instance, between));
    }
    changed(world, root, moved);
}

/// An instance standing as `stands`, drawn no more: of no size, so it covers and shades nothing.
fn set_aside(stands: &InstanceRecord) -> InstanceRecord {
    InstanceRecord {
        scale: 0.0,
        ..*stands
    }
}

/// Swings the leaf of every door a body of `bodies` comes to out of its way, and shut again
/// behind it.
pub(super) fn swing_doors(
    world: &mut World,
    streaming: &mut Streaming,
    root: Entity,
    bodies: &[StoreyPos],
) {
    let sky = SkyOver::of(world);
    let turned = streaming
        .instances
        .made
        .doors
        .turn(bodies, |when| sky.holds(when));
    if turned.is_empty() {
        return;
    }
    let instances = &streaming.instances;
    let moved: Vec<InstanceChange> = (turned.iter())
        .flat_map(|(door, &Turned { from, to })| {
            let standing = instances.standing.of_module(door.node);
            standing
                .filter(|stands| stands.source == *door)
                .filter(|stands| !stands.lot.aside.contains(&stands.instance))
                .filter_map(move |stands| {
                    let leaf = stands.leaf()?;
                    let swings = [&leaf.swung(from), &leaf.swung(to)];
                    (instances.arena).moved(stands.key, stands.instance, swings)
                })
        })
        .collect();
    changed(world, root, moved);
}

/// A door's leaf standing in a lot: its place among the lot's instances, how it stands shut, and
/// where its hinge lies from where it stands, in its model's metres as it is sized.
struct StoodLeaf {
    instance: u32,
    shut: InstanceRecord,
    hinge: Vec3,
}

impl StoodLeaf {
    /// The leaf turned about its hinge by `angle` from shut.
    fn swung(&self, angle: f32) -> InstanceRecord {
        let hinge =
            Vec3::from(self.shut.position) + Quat::from_rotation_y(self.shut.yaw) * self.hinge;
        let yaw = self.shut.yaw + angle;
        InstanceRecord {
            position: (hinge - Quat::from_rotation_y(yaw) * self.hinge).to_array(),
            yaw,
            ..self.shut
        }
    }
}

/// How far a door's leaf stood turned from shut, and stands now.
#[derive(Clone, Copy)]
struct Turned {
    from: f32,
    to: f32,
}

/// The doors of an area bodies go through, and how far each leaf stands turned from shut.
struct Doors {
    doors: HashMap<PartKey<ModuleKey>, Door>,
    /// Which doors a body standing in each cell of [`DOOR_CELL`] metres may reach.
    by_cell: HashMap<(i32, i32), Vec<PartKey<ModuleKey>>>,
    turned: HashMap<PartKey<ModuleKey>, f32>,
}

/// A door bodies go through, by where it stands: its middle and the storey it is set on, how
/// near a body comes before its leaf starts to turn, the way through it, which way round its
/// leaf turns toward that way, where its hinge lies from its middle in its model's metres,
/// whether its leaf is drawn apart from the rest of it, and the condition of the sky it stands
/// open under.
struct Door {
    at: Pos<Meters>,
    storey: Storey,
    reach: f64,
    through: DVec2,
    toward: f32,
    hinge: Vec3,
    apart: bool,
    when: Option<SkyCondition>,
}

impl Doors {
    /// The doors of `area`, every leaf shut.
    fn of(content: &Content, area: &Area) -> Doors {
        let doors: HashMap<PartKey<ModuleKey>, Door> = (area.parts.every::<PropSource>())
            .into_iter()
            .filter_map(|(source, stands)| {
                let (leaf, placed) = (stands.door.as_ref()?, stands.placed()?);
                let opening = placed.prop.get(content).opening.as_ref()?;
                let (low, high) = opening
                    .cut
                    .outline
                    .iter()
                    .fold((f64::MAX, f64::MIN), |(low, high), corner| {
                        (low.min(corner.x), high.max(corner.x))
                    });
                let scale = f64::from(placed.scale);
                let hinge = (opening.cut.hinge * scale).as_vec3();
                let turn = Quat::from_rotation_y(-placed.yaw.radians().0);
                let through = turn * opening.cut.through.way().as_vec3();
                let toward = Vec3::Y.cross(turn * -hinge).dot(through).signum();
                Some((
                    source,
                    Door {
                        at: placed.at,
                        storey: leaf.storey,
                        reach: (high - low) * scale * REACH_IN_WIDTHS,
                        through: DVec2::new(f64::from(through.x), f64::from(through.z)),
                        toward,
                        hinge,
                        apart: opening.leaf.is_some(),
                        when: leaf.when.clone(),
                    },
                ))
            })
            .collect();
        let mut by_cell: HashMap<(i32, i32), Vec<PartKey<ModuleKey>>> = HashMap::default();
        for (&source, door) in &doors {
            let [first, last] =
                [-door.reach, door.reach].map(|off| cell_of(door.at + Offset::new(off, off)));
            for column in first.0..=last.0 {
                for row in first.1..=last.1 {
                    by_cell.entry((column, row)).or_default().push(source);
                }
            }
        }
        Doors {
            doors,
            by_cell,
            turned: HashMap::default(),
        }
    }

    fn told(&self, area: &Area) -> Vec<String> {
        let Doors {
            doors,
            turned,
            // The doors again, by where they stand.
            by_cell: _,
        } = self;
        let told = doors.iter().map(|(source, door)| {
            let Door {
                at,
                storey,
                reach,
                through,
                toward,
                hinge,
                apart,
                when,
            } = door;
            // A key is only for as long as its scene is held.
            let module = area.place_of(source.node);
            format!(
                "door {} of module {module:?} at {at:?} {storey:?} reached from {reach} through \
                 {through} {toward} on {hinge} {apart} open under {}, turned {:?}",
                source.nth,
                super::told::written(when),
                turned.get(source),
            )
        });
        told.collect()
    }

    /// How far the leaf of the door `source` stands turned.
    fn turned(&self, source: Option<PartKey<ModuleKey>>) -> f32 {
        source
            .and_then(|source| self.turned.get(&source))
            .copied()
            .unwrap_or(0.0)
    }

    /// The leaves among the instances of a lot worked out: a door's leaf where it is drawn apart
    /// from the rest of it, else the whole door.
    fn leaves_of(&self, expanded: &Expanded) -> Vec<StoodLeaf> {
        expanded
            .sources
            .iter()
            .enumerate()
            .filter_map(|(instance, source)| {
                let door = self.doors.get(source.as_ref()?)?;
                if door.apart != expanded.leaves.contains(&(instance as u32)) {
                    return None;
                }
                Some(StoodLeaf {
                    instance: instance as u32,
                    shut: expanded.records[instance],
                    hinge: door.hinge,
                })
            })
            .collect()
    }

    /// Turns every leaf as `bodies` stand: out of the way of the nearest body within its door's
    /// reach, the farther the nearer it comes, a right angle once it is half as near, on the
    /// side it began to turn to until it is shut again, and shut where no body is near or the
    /// sky doesn't hold `holds` of the door's condition. Tells each leaf that turned.
    fn turn(
        &mut self,
        bodies: &[StoreyPos],
        holds: impl Fn(&SkyCondition) -> bool,
    ) -> HashMap<PartKey<ModuleKey>, Turned> {
        let mut nearest: HashMap<PartKey<ModuleKey>, (f64, f64)> = HashMap::default();
        for body in bodies {
            for source in self.by_cell.get(&cell_of(body.pos)).into_iter().flatten() {
                let door = &self.doors[source];
                let off = body.pos - door.at;
                let far = off.length();
                if body.storey != door.storey || far >= door.reach {
                    continue;
                }
                let side = off.x * door.through.x + off.y * door.through.y;
                let near = nearest.entry(*source).or_insert((far, side));
                if far < near.0 {
                    *near = (far, side);
                }
            }
        }
        let asked: HashSet<PartKey<ModuleKey>> =
            nearest.keys().chain(self.turned.keys()).copied().collect();
        let mut changed = HashMap::default();
        for source in asked {
            let door = &self.doors[&source];
            let stood = self.turned.get(&source).copied().unwrap_or(0.0);
            let open = door.when.as_ref().is_none_or(&holds);
            let wanted = nearest
                .get(&source)
                .filter(|_| open)
                .map_or(0.0, |&(far, side)| {
                    let share = ((door.reach - far) / (door.reach / 2.0)).clamp(0.0, 1.0) as f32;
                    let way = if stood == 0.0 {
                        -door.toward * side.signum() as f32
                    } else {
                        stood.signum()
                    };
                    way * share * std::f32::consts::FRAC_PI_2
                });
            if wanted == stood {
                continue;
            }
            if wanted == 0.0 {
                self.turned.remove(&source);
            } else {
                self.turned.insert(source, wanted);
            }
            let turned = Turned {
                from: stood,
                to: wanted,
            };
            changed.insert(source, turned);
        }
        changed
    }
}

/// The cell of [`DOOR_CELL`] metres `at` lies in.
fn cell_of(at: Pos<Meters>) -> (i32, i32) {
    (
        (at.x / DOOR_CELL).floor() as i32,
        (at.y / DOOR_CELL).floor() as i32,
    )
}

/// How wide the cells the doors are filed under are, in metres.
const DOOR_CELL: f64 = 8.0;

/// How near its door's middle a body comes before a leaf starts to turn, in widths of the door:
/// it stands at a right angle once the body is half as near, before the body reaches the leaf.
const REACH_IN_WIDTHS: f64 = 1.5;

/// Lets go of what stood at a place once what replaces it there stands dressed, which is drawn
/// from then on if what it replaces was.
fn retire(world: &mut World, streaming: &mut Streaming, root: Entity) {
    let instances = &streaming.instances;
    let retired: Vec<(u64, u64)> = instances
        .standing
        .iter()
        .filter_map(|(key, standing)| {
            let replaced = standing.replacing?;
            instances
                .dressing
                .covers(standing)
                .then_some((*key, replaced))
        })
        .collect();
    let instances = &mut streaming.instances;
    for (key, replaced) in retired {
        let was_shown = instances
            .standing
            .get(&replaced)
            .is_some_and(|standing| standing.shown);
        take_away(world, instances, root, replaced);
        if let Some(standing) = instances.standing.get_mut(key) {
            standing.replacing = None;
            if was_shown && !standing.shown {
                standing.shown = true;
                changed(world, root, [InstanceChange::Shown { chunk: key }]);
            }
        }
    }
}

/// Lets go of what stands at `key` in the arena.
fn take_away(world: &mut World, instances: &mut Instances, root: Entity, key: u64) {
    instances.stale.remove(&key);
    instances.retouched.remove(&key);
    if let Some(standing) = instances.standing.remove(key) {
        instances.dressing.leaves(&standing.drawn);
        if matches!(standing.lot, Lot::Node(_)) {
            instances.props_revision += 1;
        }
        changed(world, root, instances.arena.remove(key));
    }
}

/// Dresses everything the arena draws whose model is on the GPU, once every material it is drawn
/// in is ready: a prop each part of its model in the world material its glTF material and the
/// prop's looks give it, once every look's shader is compiled; a cover's copies each part in the
/// piece's material in the part's texture, once the texture has loaded.
fn dress(world: &mut World, streaming: &mut Streaming, root: Entity) {
    let detail = world
        .get_resource::<VideoPreferences>()
        .map_or_else(PropDetail::default, |video| video.detail);
    let instances = &mut streaming.instances;
    if instances.dressed_for != Some(detail) {
        if instances.dressed_for.is_some() {
            instances.dressing.redress(|_| true);
        }
        instances.dressed_for = Some(detail);
    }
    let replaced = world
        .get_resource::<PropModels>()
        .map_or(0, PropModels::replaced);
    if instances.dressed_since != replaced {
        instances.dressing.redress(|_| true);
        instances.dressed_since = replaced;
    }
    if streaming.instances.dressing.to_redress.is_empty() {
        streaming.instances.outgoing.clear();
    }
    for drawn in streaming.instances.dressing.undressed() {
        let Some(dressed) = dress_of(world, streaming, drawn) else {
            continue;
        };
        streaming.instances.dressing.dress(drawn);
        let prop = drawn.id();
        changed(
            world,
            root,
            [InstanceChange::Dressed {
                prop,
                dressed: Arc::new(dressed),
            }],
        );
    }
}

/// How the arena draws `drawn`, once its model is on the GPU and every material it is drawn in
/// is ready.
fn dress_of(world: &mut World, streaming: &Streaming, drawn: Drawn) -> Option<DressedProp> {
    let instances = &streaming.instances;
    if let Drawn::Built(row) = drawn {
        return built_dress(world, streaming, row);
    }
    let prop = prop_of(&instances.made.cuts, &instances.copies, drawn)?;
    // A lot that stands on may draw a prop the content of now lacks.
    streaming.content.table::<PropDef>().get(prop)?;
    let model = instances.models.get(&prop)?.clone();
    let key = match drawn {
        Drawn::Cut(cut) => *instances.cut_models.get(&cut)?,
        _ => match door_part(&instances.made.leafed, drawn) {
            Some((leaf, part)) => ModelKey::Part(model.id(), LeafHash::of(leaf), part),
            None => ModelKey::Whole(model.id()),
        },
    };
    let parts: Vec<Option<Handle<GltfMaterial>>> = world
        .get_resource::<PropModels>()?
        .parts(key)?
        .iter()
        .map(|part| part.gltf().cloned())
        .collect();
    match drawn {
        Drawn::Copy(piece) => copy_dress(world, instances.copies.pieces.get(&piece)?, &parts),
        Drawn::Prop(_) | Drawn::Leaf(_) | Drawn::Cut(_) | Drawn::Built(_) => {
            prop_dress(world, &streaming.content, prop, (&model, key), &parts)
        }
    }
}

/// The model of the built shape drawn at `row`, wanted on the GPU from now on.
fn built_model(world: &mut World, streaming: &mut Streaming, row: u32) -> ModelKey {
    let instances = &mut streaming.instances;
    if let Some(made) = instances.built_models.get(&row) {
        return made.key;
    }
    let built = &instances.made.built;
    let shape = (built.shapes.get(&row))
        .expect("a lot draws no built shape whose row was let go")
        .clone();
    let drawn_in = built.materials.get(&row).into_iter().flatten();
    let hash = shape.key.drawn_in(drawn_in.copied()).short();
    let work = world.resource::<Work>().clone();
    let content = streaming.content.clone();
    match world.get_resource_mut::<PropModels>() {
        Some(mut models) => {
            let made = models.want_made(&work, hash, move || prepared_built(&shape, &content));
            let key = made.key;
            instances.built_models.insert(row, made);
            key
        }
        None => ModelKey::Made(hash),
    }
}

/// `shape` as the slabs hold it, a part for each material it is drawn in, told by the
/// material's place among the content's.
fn prepared_built(shape: &BuiltShape, content: &Content) -> PreparedModel {
    let model = shape.model(content);
    let (low, high) = model.bounds().unwrap_or((shape.low, shape.high));
    PreparedModel {
        parts: model
            .parts
            .into_iter()
            .map(|part| {
                PreparedPart::of(
                    PartMaterial::Made(part.material.raw()),
                    part.vertices,
                    &part.indices,
                )
            })
            .collect(),
        bounds: Aabb::from_min_max(low, high),
    }
}

/// How the arena draws the built shape at `row`, each part of its model in the material it was
/// built in, once every one of them is ready.
fn built_dress(world: &mut World, streaming: &Streaming, row: u32) -> Option<DressedProp> {
    let content = &streaming.content;
    let key = streaming.instances.built_models.get(&row)?.key;
    let shape = streaming.instances.made.built.shapes.get(&row)?;
    let parts = world.get_resource::<PropModels>()?.parts(key)?.to_vec();
    let drawn_in: Vec<&MaterialDef> = parts
        .iter()
        .filter_map(|part| match part {
            PartMaterial::Made(material) => Some(MaterialId::new(*material)),
            PartMaterial::Gltf(_) => None,
        })
        // A lot that stands on may draw a shape of materials the content of now lacks.
        .map(|material| content.table::<MaterialDef>().get(material))
        .collect::<Option<_>>()?;
    let looks: Vec<Option<MaterialLook>> = drawn_in
        .iter()
        .map(|material| props::compiled_look(world, content, "", material))
        .collect();
    let looks: Vec<MaterialLook> = looks.into_iter().collect::<Option<_>>()?;
    let materials: Vec<Handle<WorldMaterial>> = looks
        .iter()
        .map(|look| material::plain_material(world, look))
        .collect::<Option<_>>()?;
    let overhang = drawn_in
        .iter()
        .map(|material| material.reach(content))
        .fold(
            Meters(0.0),
            |most, overhang| {
                if overhang > most { overhang } else { most }
            },
        );
    let keys: Vec<BakeMaterialKey> = drawn_in
        .iter()
        .map(|material| BakeMaterialKey {
            color: [1.0; 4],
            texture: None,
            cutoff: 0.0,
            look: look_bake_key(content, material),
        })
        .collect();
    let model_hash = format!("built/{:032x}", shape.key.short());
    let impostor = want_atlas(world, (key, &model_hash), &keys, &materials, overhang);
    Some(DressedProp {
        shadows: looks.iter().map(|look| look.shadow).collect(),
        materials: materials.into_iter().map(Handle::untyped).collect(),
        fades: true,
        overhang,
        moves: drawn_in.iter().any(|material| material.moves(content)),
        translucency: looks
            .iter()
            .map(|look| look.translucency)
            .fold(0.0, f32::max),
        impostor: Some(impostor),
        variety: ColorVariety::default(),
    })
}

/// The atlas `prop` of `content` is drawn from far off, its impostor wanted, once its `model`
/// is on the GPU and can be dressed.
pub(super) fn impostor_of(
    world: &mut World,
    content: &Content,
    prop: PropId,
    model: &Handle<Gltf>,
) -> Option<AtlasKey> {
    let key = ModelKey::Whole(model.id());
    let parts: Vec<Option<Handle<GltfMaterial>>> = world
        .get_resource::<PropModels>()?
        .parts(key)?
        .iter()
        .map(|part| part.gltf().cloned())
        .collect();
    let keys = prop_dress(world, content, prop, (model, key), &parts)?.impostor?;
    Some(keys.whole)
}

/// How the arena draws `prop` of `content`, as the model `key` the arena holds of its glTF
/// `model`, drawn in `parts`.
fn prop_dress(
    world: &mut World,
    content: &Content,
    prop: PropId,
    (model, key): (&Handle<Gltf>, ModelKey),
    parts: &[Option<Handle<GltfMaterial>>],
) -> Option<DressedProp> {
    let def = prop.get(content);
    let looks = props::compiled_looks(world, content, def)?;
    let names: HashMap<AssetId<GltfMaterial>, String> = world
        .resource::<Assets<Gltf>>()
        .get(model.id())
        .map(|loaded| {
            loaded
                .named_materials
                .iter()
                .map(|(name, material)| (material.id(), name.to_string()))
                .collect()
        })
        .unwrap_or_default();
    let looks: Vec<Option<&MaterialLook>> = parts
        .iter()
        .map(|material| {
            material
                .as_ref()
                .and_then(|material| names.get(&material.id()))
                .and_then(|name| looks.iter().find(|look| look.material == *name))
        })
        .collect();
    let materials: Option<Vec<Handle<WorldMaterial>>> = parts
        .iter()
        .zip(&looks)
        .map(|(material, look)| material::part_material(world, model, material.as_ref(), *look))
        .collect();
    let materials = materials?;
    let overhang = props::overhang(content, def);
    let impostor = want_impostor(
        world,
        content,
        def,
        (model, key),
        parts,
        &looks,
        &materials,
        overhang,
    );
    let translucency = looks
        .iter()
        .flatten()
        .map(|look| look.translucency)
        .fold(0.0, f32::max);
    let shadows = looks
        .iter()
        .map(|look| def.shadow && material::casts_shadow(*look, false))
        .collect();
    Some(DressedProp {
        materials: materials.into_iter().map(Handle::untyped).collect(),
        shadows,
        fades: def.fade,
        overhang,
        moves: (def.materials.values()).any(|material| material.get(content).moves(content)),
        translucency,
        impostor,
        variety: def.varies.unwrap_or_default(),
    })
}

/// Wants the atlas of the model `key` the arena holds of the glTF `model`, dressed by
/// `materials`, the world materials its parts are drawn in under `looks`, framed `overhang` past
/// the model: read from the file kept for a model made of the same and dressed alike, else
/// baked. The atlas's key, and that of what glows of the model where anything does.
#[allow(clippy::too_many_arguments)]
fn want_impostor(
    world: &mut World,
    content: &Content,
    def: &PropDef,
    (model, model_key): (&Handle<Gltf>, ModelKey),
    parts: &[Option<Handle<GltfMaterial>>],
    looks: &[Option<&MaterialLook>],
    materials: &[Handle<WorldMaterial>],
    overhang: Meters,
) -> Option<ImpostorKeys> {
    let path = model.path().cloned()?;
    let keys: Vec<BakeMaterialKey> = parts
        .iter()
        .zip(looks)
        .map(|(material, look)| {
            let label = match material {
                Some(material) => material
                    .path()
                    .and_then(|path| path.label())
                    .map(|label| format!("{label}/std")),
                None => Some(format!("{}/std", GltfAssetLabel::DefaultMaterial)),
            };
            let standard = label
                .and_then(|label| {
                    world
                        .resource::<AssetServer>()
                        .get_handle::<StandardMaterial>(path.clone().with_label(label))
                })
                .and_then(|handle| world.resource::<Assets<StandardMaterial>>().get(&handle));
            let look = look.and_then(|look| {
                look_bake_key(content, def.materials.get(&look.material)?.get(content))
            });
            match standard {
                Some(standard) => BakeMaterialKey {
                    color: standard.base_color.to_linear().to_f32_array(),
                    texture: standard
                        .base_color_texture
                        .as_ref()
                        .and_then(|texture| texture.path())
                        .map(ToString::to_string),
                    cutoff: match standard.alpha_mode {
                        AlphaMode::Opaque => 0.0,
                        AlphaMode::Mask(cutoff) => cutoff,
                        _ => 0.5,
                    },
                    look,
                },
                None => BakeMaterialKey {
                    color: [1.0; 4],
                    texture: None,
                    cutoff: 0.0,
                    look,
                },
            }
        })
        .collect();
    let file_hash = content
        .built::<FileHashes>()
        .0
        .get(def.model_file()?)
        .map(|hash| hash.hash.clone())
        .unwrap_or_default();
    let model_hash = match model_key {
        ModelKey::Whole(_) | ModelKey::Made(_) => file_hash,
        ModelKey::Cut(_, openings) => format!("{file_hash}/cut/{openings:016x}"),
        ModelKey::Part(_, LeafHash(leaf), DoorPart::Leaf) => {
            format!("{file_hash}/leaf/{leaf:016x}")
        }
        ModelKey::Part(_, LeafHash(leaf), DoorPart::Frame) => {
            format!("{file_hash}/frame/{leaf:016x}")
        }
    };
    Some(want_atlas(
        world,
        (model_key, &model_hash),
        &keys,
        materials,
        overhang,
    ))
}

/// Wants the atlas of the model `model_key` the arena holds, made of what `model_hash` tells,
/// dressed by `materials`, each as its key among `keys` tells, framed `overhang` past the model.
/// The atlas's key, and that of what glows of the model where anything does.
fn want_atlas(
    world: &mut World,
    (model_key, model_hash): (ModelKey, &str),
    keys: &[BakeMaterialKey],
    materials: &[Handle<WorldMaterial>],
    overhang: Meters,
) -> ImpostorKeys {
    let models = world.get_resource::<PropModels>();
    let bounds = models.and_then(|models| models.bounds(model_key));
    let keys = ImpostorKeys::of(
        impostor::atlas_key(model_hash, overhang, keys),
        models.is_some_and(|models| models.glows(model_key)),
    );
    if let Some(bounds) = bounds
        && world.contains_resource::<ImpostorStore>()
    {
        let materials: Arc<[UntypedHandle]> =
            materials.iter().cloned().map(Handle::untyped).collect();
        let frame = ImpostorFrame { bounds, overhang };
        world
            .resource_mut::<ImpostorStore>()
            .want(model_key, keys, materials, frame);
    }
    keys
}

/// What of the look `material` gives a part its bake shows, as the content tells it: the
/// pictures and the shader it is drawn with, each by what it holds, its shader's parameters, how
/// translucent it is and how it wears. None for a shader the content didn't compile.
pub(super) fn look_bake_key(content: &Content, material: &MaterialDef) -> Option<LookBakeKey> {
    let hashes = content.built::<FileHashes>();
    let held = |picture: &Option<ImageRef>| {
        let hash = hashes.0.get(picture.as_ref()?.as_str())?;
        Some(hash.hash.clone())
    };
    let (shader, params) = match &material.drawn_by {
        Some(drawn_by) => {
            let compiled = content.built::<CompiledVfxShaders>();
            let source = &compiled.0.get(&drawn_by.shader)?.source;
            (
                Some(blake3::hash(source.as_bytes()).to_hex().to_string()),
                drawn_by.uniform(content),
            )
        }
        None => (None, crate::core::vfx::uniform::ParamsUniform::default()),
    };
    Some(LookBakeKey {
        color: held(&material.picture),
        normal: held(&material.relief),
        shader,
        params: params.bits(),
        translucency: material.translucency,
        wear: material.wear.as_ref().map(|wear| WearBakeKey {
            mask: held(&Some(wear.mask.clone())),
            mottle: held(&Some(wear.mottle.clone())),
            from: wear.from.0,
            to: wear.to.0,
        }),
    })
}

/// How the arena draws the copies `piece` strews, its prop's model drawn in `parts`: casting no
/// shadow, and never clearing.
fn copy_dress(
    world: &mut World,
    piece: &CopyPiece,
    parts: &[Option<Handle<GltfMaterial>>],
) -> Option<DressedProp> {
    let loaded = parts.iter().flatten().all(|material| {
        let texture = world
            .resource::<Assets<GltfMaterial>>()
            .get(material)
            .and_then(|material| material.base_color_texture.clone());
        texture.is_none_or(|texture| {
            world
                .resource::<AssetServer>()
                .is_loaded_with_dependencies(&texture)
        })
    });
    if !loaded {
        return None;
    }
    let materials: Option<Vec<UntypedHandle>> = parts
        .iter()
        .map(|material| {
            cover::copy_material(world, &piece.material, material.as_ref()).map(Handle::untyped)
        })
        .collect();
    let materials = materials?;
    Some(DressedProp {
        shadows: vec![false; materials.len()],
        materials,
        fades: false,
        overhang: Meters(0.0),
        moves: true,
        translucency: 0.0,
        impostor: None,
        variety: ColorVariety::default(),
    })
}

/// The prop `drawn` is a model of, none for what a building builds.
fn prop_of(cuts: &CutRows, copies: &CopyRows, drawn: Drawn) -> Option<PropId> {
    match drawn {
        Drawn::Prop(prop) | Drawn::Leaf(prop) => Some(prop),
        Drawn::Copy(row) => copies.pieces.get(&row).map(|piece| piece.prop),
        Drawn::Cut(row) => cuts.models.get(&row).map(|cut| cut.prop),
        Drawn::Built(_) => None,
    }
}

/// The model of the `part` of the door in the glTF `model` whose leaf is its node `leaf`, wanted on the
/// GPU from now on.
fn want_part(world: &mut World, model: &Handle<Gltf>, leaf: &Arc<str>, part: DoorPart) -> ModelKey {
    match world.get_resource_mut::<PropModels>() {
        Some(mut models) => models.want_part(model, leaf, part),
        None => ModelKey::Part(model.id(), LeafHash::of(leaf), part),
    }
}

/// The part of a door that `drawn` is drawn as, with the name of the door's leaf: none for what is
/// drawn as the whole of its model.
fn door_part(leafed: &Leafed, drawn: Drawn) -> Option<(&Arc<str>, DoorPart)> {
    match drawn {
        Drawn::Leaf(prop) => Some((leafed.get(&prop)?, DoorPart::Leaf)),
        Drawn::Prop(prop) => Some((leafed.get(&prop)?, DoorPart::Frame)),
        Drawn::Copy(_) | Drawn::Cut(_) | Drawn::Built(_) => None,
    }
}

/// The node of `def`'s model that is the leaf of a door, if it names one.
pub(super) fn leaf_of(def: &PropDef) -> Option<&str> {
    def.opening.as_ref()?.leaf.as_deref()
}

/// Hands the render world `changes` to the arena of the scenery under `root`.
fn changed(world: &mut World, root: Entity, changes: impl IntoIterator<Item = InstanceChange>) {
    if let Some(mut held) = world.get_resource_mut::<InstanceChanges>() {
        held.0
            .extend(changes.into_iter().map(|change| (root, change)));
    }
}

/// The instance of `shown`, drawn as the arena's prop `prop`, told from `anchor`, standing as
/// `stands` has it in the part of a building `housed` tells, with a seed drawn from where it
/// stands.
fn prop_record(
    stands: WorldPlace,
    (shown, prop): (&ShownProp, u32),
    (anchor, housed): (Pos<Meters>, Housed),
) -> InstanceRecord {
    let placed = &shown.placed;
    InstanceRecord {
        position: [
            (placed.at.x - anchor.x) as f32,
            stands.foot.0 as f32,
            (placed.at.y - anchor.y) as f32,
        ],
        yaw: -placed.yaw.radians().0,
        scale: placed.scale,
        prop,
        seed: shown.seed(),
        lean: (stands.rotation * Vec3::Y).xz().to_array(),
        housed,
    }
}

/// The instance of the copy at `place`, told from `anchor`, drawn as the arena's prop `prop`: its
/// seed in the upper 16 bits of the instance's, as the GPU thins it by, no crowd, as no node's
/// count thins a copy, and its tint in the lowest byte.
fn copy_record(place: &Place, prop: u32, anchor: Pos<Meters>) -> InstanceRecord {
    let seed = ((place.seed * SEED_STEPS) as u32).min(SEED_STEPS as u32 - 1);
    let tint = (place.tint.clamp(0.0, 1.0) * 255.0).round() as u32;
    InstanceRecord {
        position: [
            (place.at.x - anchor.x) as f32,
            place.height.0 as f32,
            (place.at.y - anchor.y) as f32,
        ],
        yaw: place.yaw.0,
        scale: place.scale,
        prop,
        seed: seed << 16 | tint,
        lean: [0.0, 0.0],
        housed: Housed::NOWHERE,
    }
}

/// The steps a copy's seed takes in the upper bits of its instance's.
const SEED_STEPS: f32 = 65_536.0;
