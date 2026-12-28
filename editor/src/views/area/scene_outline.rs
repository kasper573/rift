//! Which rows a scene lists and where: its nodes as they are written, neighbours of one kind
//! folded into a row, and each building opened into its storeys with what stands on them inside it.
//! It moves nothing in the scene.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::{ControlFlow, Range};
use std::slice;
use std::sync::Arc;

use engine::core::content::FolderReader;
use engine::core::geometry::inside_outline;
use engine::core::math::{Pos, Rect, Size};
use engine::core::parts::Places;
use engine::core::units::{Meters, Storey};
use engine::systems::area::prop::PropId;
use engine::systems::area::scene::{SceneGroup, SceneNode};
use engine::systems::area::{AreaModule, GroupId, LifeKind};
use engine::systems::build::{BuildingId, FloorId, WallId};
use engine::systems::way::WayId;
use ui::tree::RowKey;

use super::{enclose, nodes, warps};
use crate::doc::ops::{NodeMove, NodePath};
use crate::doc::{NodesChanged, SceneDoc, node_at, pointer_of};

/// The row of the group of the ground, last in the list.
pub(crate) const GROUND: &str = "#ground";
const PATCH: &str = "#ground/";
const FOLD: &str = "#fold";
const STOREY: &str = "#storey/";

/// What a row of the scene list stands for.
pub(crate) enum RowId<'a> {
    /// A node of the scene, by its pointer in it.
    Node(&'a str),
    /// Neighbours of one kind.
    Fold,
    Storey {
        building: &'a str,
        storey: Storey,
    },
    /// The group of the ground.
    Ground,
    /// A terrain or a liquid of the ground, by its file.
    Patch(&'a str),
}

impl RowId<'_> {
    pub(crate) fn of(id: &str) -> RowId<'_> {
        if id == GROUND {
            return RowId::Ground;
        }
        if let Some(path) = id.strip_prefix(PATCH) {
            return RowId::Patch(path);
        }
        if id.ends_with(FOLD) {
            return RowId::Fold;
        }
        let storey = id.split_once(STOREY).and_then(|(building, index)| {
            Some(RowId::Storey {
                building,
                storey: Storey(index.parse().ok()?),
            })
        });
        storey.unwrap_or(RowId::Node(id))
    }
}

pub(crate) fn patch_id(path: &str) -> String {
    format!("{PATCH}{path}")
}

/// The pointer of the group a node is written in, "" at the top.
pub(crate) fn parent_id(pointer: &str) -> String {
    pointer
        .rfind("/children/")
        .map_or_else(String::new, |at| pointer[..at].to_owned())
}

/// A row of the scene list as it is listed: the group its nodes are written in and which of them it
/// is of, so that listing a scene's rows spells out the pointer of none.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SceneRow {
    Node {
        holder: Arc<str>,
        index: usize,
    },
    /// Neighbours of one kind, from the node `first` on.
    Fold {
        holder: Arc<str>,
        first: usize,
    },
    /// A storey of the building at `index`.
    Storey {
        holder: Arc<str>,
        index: usize,
        storey: u8,
    },
    Ground,
    Patch(Arc<str>),
}

impl RowKey for SceneRow {
    fn name(&self) -> Cow<'_, str> {
        Cow::Owned(match self {
            SceneRow::Node { holder, index } => nodes::child(holder, *index),
            SceneRow::Fold { holder, first } => format!("{}{FOLD}", nodes::child(holder, *first)),
            SceneRow::Storey {
                holder,
                index,
                storey,
            } => format!("{}{STOREY}{storey}", nodes::child(holder, *index)),
            SceneRow::Ground => return Cow::Borrowed(GROUND),
            SceneRow::Patch(path) => patch_id(path),
        })
    }

    fn named(name: &str) -> Option<SceneRow> {
        let place = |pointer: &str| {
            let (holder, index) = nodes::place_of(pointer)?;
            Some((Arc::<str>::from(holder), index))
        };
        Some(match RowId::of(name) {
            RowId::Ground => SceneRow::Ground,
            RowId::Patch(path) => SceneRow::Patch(path.into()),
            RowId::Fold => {
                let (holder, first) = place(name.strip_suffix(FOLD)?)?;
                SceneRow::Fold { holder, first }
            }
            RowId::Storey { building, storey } => {
                let (holder, index) = place(building)?;
                SceneRow::Storey {
                    holder,
                    index,
                    storey: storey.0,
                }
            }
            RowId::Node(pointer) => {
                let (holder, index) = place(pointer)?;
                SceneRow::Node { holder, index }
            }
        })
    }
}

/// The rows of a scene, by the folder row holding them.
#[derive(Clone, Default)]
pub(crate) struct Outline {
    /// What each folder but a fold holds, the scene itself under none.
    lists: HashMap<Option<SceneRow>, Vec<SceneRow>>,
    folds: Folds,
    /// The storey each row listed in one is in.
    storeys: HashMap<SceneRow, SceneRow>,
}

/// How many neighbours each fold holds, by the first of them in the group they are written in: a scene
/// may be one long run, so nothing is kept of the others.
#[derive(Clone, Default)]
struct Folds(HashMap<Arc<str>, BTreeMap<usize, usize>>);

impl Folds {
    fn put(&mut self, holder: &Arc<str>, first: usize, count: usize) {
        let folds = self.0.entry(holder.clone()).or_default();
        folds.insert(first, count);
    }

    fn remove(&mut self, row: &SceneRow) {
        if let SceneRow::Fold { holder, first } = row
            && let Some(folds) = self.0.get_mut(holder)
        {
            folds.remove(first);
            if folds.is_empty() {
                self.0.remove(holder);
            }
        }
    }

    /// How many the fold `row` holds, none for a row that is no fold.
    fn count(&self, row: &SceneRow) -> Option<usize> {
        let SceneRow::Fold { holder, first } = row else {
            return None;
        };
        self.0.get(holder)?.get(first).copied()
    }

    /// The fold that holds the node `row`.
    fn holding(&self, row: &SceneRow) -> Option<SceneRow> {
        let SceneRow::Node { holder, index } = row else {
            return None;
        };
        let (first, count) = self.0.get(holder)?.range(..=index).next_back()?;
        (*index < first + count).then(|| SceneRow::Fold {
            holder: holder.clone(),
            first: *first,
        })
    }

    fn rows(&self) -> impl Iterator<Item = SceneRow> {
        self.0.iter().flat_map(|(holder, folds)| {
            folds.keys().map(|&first| SceneRow::Fold {
                holder: holder.clone(),
                first,
            })
        })
    }
}

impl Outline {
    /// The rows of `scene`, neighbours of one kind folded where `folds`.
    pub(crate) fn of(scene: &[SceneNode], paths: &FolderReader, folds: bool) -> Outline {
        let mut outline = Outline::default();
        outline.group("", scene, paths, folds);
        outline
    }

    /// The row `row`, or where it is a fold led by another member now, that fold.
    pub(crate) fn fold_now(&self, row: &str) -> String {
        let led_by = row.strip_suffix(FOLD).filter(|_| {
            let fold = SceneRow::named(row);
            fold.is_some_and(|fold| self.folds.count(&fold).is_none())
        });
        let fold = led_by.and_then(|member| self.folds.holding(&SceneRow::named(member)?));
        fold.map_or_else(|| row.to_owned(), |fold| fold.name().into_owned())
    }

    /// Where the fold `row` goes with the first of its members that `follow` has anywhere.
    pub(crate) fn follow_fold(
        &self,
        row: &str,
        follow: impl Fn(&str) -> Option<String>,
    ) -> Option<String> {
        let fold = SceneRow::named(&self.fold_now(row))?;
        let mut members = self.members(&fold)?;
        members.find_map(|member| follow(&format!("{}{FOLD}", member.name())))
    }

    /// The rows inside the row `folder`, none for a row that holds none.
    pub(crate) fn rows(&self, folder: &str) -> Option<Vec<SceneRow>> {
        let folder = SceneRow::named(folder);
        let members = folder.as_ref().and_then(|fold| self.members(fold));
        if let Some(members) = members {
            return Some(members.collect());
        }
        self.lists.get(&folder).cloned()
    }

    pub(crate) fn is_folder(&self, row: &SceneRow) -> bool {
        self.folds.count(row).is_some() || self.lists.contains_key(&Some(row.clone()))
    }

    pub(crate) fn parent(&self, id: &str) -> String {
        let row = SceneRow::named(id);
        let held = row.as_ref().and_then(|row| {
            let fold = self.folds.holding(row);
            fold.or_else(|| self.storeys.get(row).cloned())
        });
        match (held, row) {
            (Some(folder), _) => folder.name().into_owned(),
            (None, Some(SceneRow::Node { holder, .. } | SceneRow::Fold { holder, .. })) => {
                holder.as_ref().to_owned()
            }
            (None, Some(SceneRow::Storey { holder, index, .. })) => nodes::child(&holder, index),
            _ => String::new(),
        }
    }

    /// Every row holding rows, but the list itself.
    pub(crate) fn folders(&self) -> impl Iterator<Item = String> {
        let lists = self.lists.keys().flatten();
        let lists = lists.map(|row| row.name().into_owned());
        lists.chain(self.folds.rows().map(|row| row.name().into_owned()))
    }

    /// Goes through the nodes the row `id`, a fold or a storey, gathers, by their pointers, until
    /// `each` breaks off: spelt out one at a time, since a row may gather a whole scene.
    pub(crate) fn each_gathered(&self, id: &str, mut each: impl FnMut(&str) -> ControlFlow<()>) {
        let mut spelt = String::new();
        let mut node = |row: SceneRow| {
            let SceneRow::Node { holder, index } = row else {
                return ControlFlow::Continue(());
            };
            spelt.clear();
            nodes::spell_child(&mut spelt, &holder, index);
            each(&spelt)
        };
        let row = SceneRow::named(id);
        let mut gathered = self.gathered(&row).iter();
        let _ = gathered.try_for_each(|row| match self.members(row) {
            Some(mut members) => members.try_for_each(&mut node),
            None => node(row.clone()),
        });
    }

    /// How many nodes the row `id`, a fold or a storey, gathers, and the first of them.
    pub(crate) fn counted(&self, id: &str) -> (usize, Option<String>) {
        let row = SceneRow::named(id);
        let counts = self.gathered(&row).iter().map(|row| match row {
            SceneRow::Node { .. } => 1,
            row => self.folds.count(row).unwrap_or(0),
        });
        let mut first = None;
        self.each_gathered(id, |node| {
            first = Some(node.to_owned());
            ControlFlow::Break(())
        });
        (counts.sum(), first)
    }

    /// The rows, folds among them, whose nodes `row` gathers: itself where it is a fold.
    fn gathered<'r>(&'r self, row: &'r Option<SceneRow>) -> &'r [SceneRow] {
        match row {
            Some(fold) if self.folds.count(fold).is_some() => slice::from_ref(fold),
            row => self.lists.get(row).map_or(&[], Vec::as_slice),
        }
    }

    /// The nodes the row `id` stands for: itself, or those it gathers.
    pub(crate) fn nodes_of(&self, id: &str) -> Vec<String> {
        match RowId::of(id) {
            RowId::Node(pointer) => vec![pointer.to_owned()],
            RowId::Fold | RowId::Storey { .. } => {
                let mut nodes = Vec::new();
                self.each_gathered(id, |node| {
                    nodes.push(node.to_owned());
                    ControlFlow::Continue(())
                });
                nodes
            }
            RowId::Ground | RowId::Patch(_) => Vec::new(),
        }
    }

    /// The nodes `row` holds, where it is a fold.
    fn members<'r>(&self, row: &'r SceneRow) -> Option<impl Iterator<Item = SceneRow> + use<'r>> {
        let count = self.folds.count(row)?;
        let SceneRow::Fold { holder, first } = row else {
            return None;
        };
        let members = *first..*first + count;
        Some(members.map(|index| SceneRow::Node {
            holder: holder.clone(),
            index,
        }))
    }

    /// Brings the rows of the scene `was` to those of `now`, which an edit left with `changed`
    /// changed: only the groups whose rows that can move are listed again.
    pub(crate) fn follow(
        &mut self,
        (was, now): (&SceneDoc, &SceneDoc),
        changed: &NodesChanged,
        paths: &FolderReader,
        folds: bool,
    ) {
        let moved = Moved::by(&changed.moves);
        let mut lists: BTreeSet<&[usize]> = BTreeSet::new();
        for path in &changed.changed {
            let nodes = || Some((node_at(was.nodes(), path)?, node_at(now.nodes(), path)?));
            let (_, holder) = path.split_last().unwrap_or((&0, path));
            let lists_alike = match &moved {
                Some(moved) => moved.holds(path),
                None => nodes().is_some_and(|(was, now_node)| {
                    lists_alike((was, now_node), group_at(now, holder), paths)
                }),
            };
            if !lists_alike {
                lists.insert(holder);
            }
            // A group stands where the warp in it does.
            lists.extend(above(now, holder));
        }
        if let Some(moved) = &moved {
            lists.insert(&moved.holder);
            lists.extend(above(now, &moved.holder));
        }
        for holder in &lists {
            self.forget(&pointer_of(holder), was);
        }
        if let Some(moved) = &moved {
            for (folder, _) in moved.groups(was) {
                self.forget_all(&folder, was);
            }
            for (folder, group) in moved.groups(now) {
                self.group(&folder, &group.children, paths, folds);
            }
        }
        for holder in lists {
            self.list(&pointer_of(holder), group_at(now, holder), paths, folds);
        }
    }

    /// Lets go of the rows of the group `folder` of `was`, but not of those of the groups in it.
    fn forget(&mut self, folder: &str, was: &SceneDoc) {
        let listed = self.lists.remove(&SceneRow::named(folder));
        for row in listed.unwrap_or_default() {
            self.storeys.remove(&row);
            let Some(members) = self.members(&row) else {
                self.forget_within(row, was);
                continue;
            };
            self.folds.remove(&row);
            for member in members {
                self.forget_within(member, was);
            }
        }
    }

    /// Lets go of what the row `row` of `was` holds, but not where it is a group.
    fn forget_within(&mut self, row: SceneRow, was: &SceneDoc) {
        let row = Some(row);
        if !self.lists.contains_key(&row) {
            return;
        }
        let id = row.map_or_else(String::new, |row| row.name().into_owned());
        if !matches!(was.at(&id), Some(SceneNode::Group(_))) {
            self.forget(&id, was);
        }
    }

    /// Lets go of the rows of the group `folder` of `was` and of every group in it.
    fn forget_all(&mut self, folder: &str, was: &SceneDoc) {
        self.forget(folder, was);
        let children = was.at(folder).map_or(&[][..], SceneNode::children);
        for (index, node) in children.iter().enumerate() {
            if nodes::is_group(node) {
                self.forget_all(&nodes::child(folder, index), was);
            }
        }
    }

    /// The rows of the group `folder`, which holds `nodes`, and of every group in it.
    fn group(&mut self, folder: &str, nodes: &[SceneNode], paths: &FolderReader, folds: bool) {
        self.list(folder, nodes, paths, folds);
        for (index, node) in nodes.iter().enumerate() {
            if let SceneNode::Group(group) = node {
                self.group(&nodes::child(folder, index), &group.children, paths, folds);
            }
        }
    }

    /// The rows of the group `folder`, which holds `nodes`, but not those of the groups in it.
    fn list(&mut self, folder: &str, nodes: &[SceneNode], paths: &FolderReader, folds: bool) {
        let holder: Arc<str> = folder.into();
        let buildings: Vec<(usize, Vec<Rooms>)> = nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| Some((index, storeys_of(node)?)))
            .collect();
        let mut filed = Places::default();
        for (nth, (_, storeys)) in buildings.iter().enumerate() {
            for (storey, rooms) in storeys.iter().enumerate() {
                let corners = rooms.iter().flatten().copied();
                filed.put((nth, storey), Rect::from_points(corners));
            }
        }
        let home = |node: &SceneNode| {
            let (points, storey) = standing(node, paths)?;
            let first = Rect::new(*points.first()?, Size::new(0.0, 0.0));
            filed.within(first).into_iter().find(|&(nth, of)| {
                let rooms = &buildings[nth].1[of];
                let holds = |at: &Pos<Meters>| rooms.iter().any(|room| inside_outline(room, *at));
                of == storey.index() && points.iter().all(holds)
            })
        };
        let mut housed: Vec<usize> = Vec::new();
        let mut inside: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
        if !buildings.is_empty() {
            for (index, node) in nodes.iter().enumerate() {
                if let Some(home) = home(node) {
                    housed.push(index);
                    inside.entry(home).or_default().push(index);
                }
            }
        }
        let mut housed = housed.into_iter().peekable();
        let outside = (0..nodes.len()).filter(|index| housed.next_if_eq(index).is_none());
        let rows = self.fill((&holder, nodes), outside, folds);
        self.lists.insert(SceneRow::named(folder), rows);
        for (nth, (building, storeys)) in buildings.iter().enumerate() {
            let opened: Vec<SceneRow> = (0..storeys.len())
                .map(|storey| {
                    let row = SceneRow::Storey {
                        holder: holder.clone(),
                        index: *building,
                        storey: u8::try_from(storey).unwrap_or(u8::MAX),
                    };
                    let standing = inside.remove(&(nth, storey)).unwrap_or_default();
                    let rows = self.fill((&holder, nodes), standing, folds);
                    for held in &rows {
                        self.storeys.insert(held.clone(), row.clone());
                    }
                    self.lists.insert(Some(row.clone()), rows);
                    row
                })
                .collect();
            let house = SceneRow::Node {
                holder: holder.clone(),
                index: *building,
            };
            self.lists.insert(Some(house), opened);
        }
    }

    /// The rows a folder shows of the nodes at `indices` of `nodes`, those of the group at `holder`.
    fn fill(
        &mut self,
        (holder, nodes): (&Arc<str>, &[SceneNode]),
        indices: impl IntoIterator<Item = usize>,
        folds: bool,
    ) -> Vec<SceneRow> {
        let mut rows = Vec::new();
        let mut run: Option<Range<usize>> = None;
        for index in indices {
            match &mut run {
                Some(run)
                    if folds
                        && run.end == index
                        && reads_alike(&nodes[index - 1], &nodes[index]) =>
                {
                    run.end += 1;
                }
                run => {
                    let ended = run.replace(index..index + 1);
                    rows.extend(ended.map(|run| self.row_of(holder, run)));
                }
            }
        }
        rows.extend(run.map(|run| self.row_of(holder, run)));
        rows
    }

    /// The row of the neighbours `run`: a fold where they are several.
    fn row_of(&mut self, holder: &Arc<str>, run: Range<usize>) -> SceneRow {
        let (holder, first) = (holder.clone(), run.start);
        if run.len() == 1 {
            return SceneRow::Node {
                holder,
                index: first,
            };
        }
        self.folds.put(&holder, first, run.len());
        SceneRow::Fold { holder, first }
    }
}

/// Where an edit moved nodes about: within one group, from one of its nodes on.
struct Moved {
    holder: NodePath,
    from: usize,
}

impl Moved {
    fn by(moves: &[NodeMove]) -> Option<Moved> {
        let ats = moves.iter().map(NodeMove::at);
        let around = |a: &[usize], b: &[usize]| a.iter().zip(b).take_while(|(a, b)| a == b).count();
        let first = moves.first()?.at();
        let depth = (ats.clone())
            .map(|at| around(first, at).min(at.len().saturating_sub(1)))
            .min()?;
        Some(Moved {
            holder: first[..depth].to_vec(),
            from: ats.filter_map(|at| at.get(depth)).min().copied()?,
        })
    }

    /// Whether the node at `path` is within what moved.
    fn holds(&self, path: &[usize]) -> bool {
        let below = path.strip_prefix(&self.holder[..]);
        below.is_some_and(|below| below.first().is_some_and(|&at| at >= self.from))
    }

    /// The groups among the nodes of `doc` that moved, by their pointers.
    fn groups<'a>(&self, doc: &'a SceneDoc) -> impl Iterator<Item = (String, &'a SceneGroup)> {
        let folder = pointer_of(&self.holder);
        let nodes = group_at(doc, &self.holder)
            .iter()
            .enumerate()
            .skip(self.from);
        nodes.filter_map(move |(index, node)| match node {
            SceneNode::Group(group) => Some((nodes::child(&folder, index), &**group)),
            SceneNode::Module(_) => None,
        })
    }
}

/// The nodes the group at `holder` of `doc` holds, those at the top for the scene itself.
fn group_at<'a>(doc: &'a SceneDoc, holder: &[usize]) -> &'a [SceneNode] {
    if holder.is_empty() {
        return doc.nodes();
    }
    node_at(doc.nodes(), holder).map_or(&[], SceneNode::children)
}

/// The group holding the group at `holder`, where buildings beside that one may list it.
fn above<'a>(doc: &SceneDoc, holder: &'a [usize]) -> Option<&'a [usize]> {
    let (_, above) = holder.split_last()?;
    has_buildings(group_at(doc, above)).then_some(above)
}

fn has_buildings(nodes: &[SceneNode]) -> bool {
    let is_building = |node: &SceneNode| matches!(node.as_module(), Some(AreaModule::Building(_)));
    nodes.iter().any(is_building)
}

/// Whether a node lists as `now` where it listed as `was`, among `siblings`.
fn lists_alike(
    (was, now): (&SceneNode, &SceneNode),
    siblings: &[SceneNode],
    paths: &FolderReader,
) -> bool {
    Alike::of(was) == Alike::of(now)
        && !has_buildings(std::slice::from_ref(was))
        && !has_buildings(std::slice::from_ref(now))
        && (!has_buildings(siblings) || standing(was, paths) == standing(now, paths))
}

/// The outlines of the rooms of one storey of a building.
type Rooms = Vec<Vec<Pos<Meters>>>;

/// The rooms of each storey of `node`, when it is a building.
fn storeys_of(node: &SceneNode) -> Option<Vec<Rooms>> {
    let SceneNode::Module(module) = node else {
        return None;
    };
    let AreaModule::Building(building) = module.as_ref() else {
        return None;
    };
    let storeys = (0..building.storeys.len()).map(|storey| {
        let storey = Storey(u8::try_from(storey).unwrap_or(u8::MAX));
        enclose::outlines(building, storey)
    });
    Some(storeys.collect())
}

/// What two modules share to read as one kind.
#[derive(PartialEq)]
enum Alike {
    Thing(Option<PropId>),
    /// One creature or plant standing at a spot, so a count of rows counts them.
    Life(LifeKind),
    Copy(GroupId),
    Place {
        strewn: bool,
    },
    Wall(WallId),
    Floor(FloorId),
    Way(WayId),
    Building(BuildingId),
}

impl Alike {
    /// None for what never folds: a group, a warp, or a module with a name of its own.
    fn of(node: &SceneNode) -> Option<Alike> {
        let SceneNode::Module(module) = node else {
            return None;
        };
        if module.name().is_some() {
            return None;
        }
        Some(match module.as_ref() {
            AreaModule::Thing(thing) => Alike::Thing(thing.prop),
            AreaModule::Life(life) => {
                let alone = life.at.is_some()
                    && life.count.is_none_or(|count| count == 1)
                    && life.waves.is_none();
                match life.who.as_slice() {
                    [share] if alone => Alike::Life(share.what?),
                    _ => return None,
                }
            }
            AreaModule::Group(copy) => Alike::Copy(copy.based_on),
            AreaModule::Place(place) if place.behaviour().is_empty() => Alike::Place {
                strewn: place.scatter.is_some(),
            },
            AreaModule::Place(_) => return None,
            AreaModule::Wall(run) => Alike::Wall(run.wall),
            AreaModule::Floor(floor) => Alike::Floor(floor.floor),
            AreaModule::Way(way) => Alike::Way(way.way),
            AreaModule::Building(building) => Alike::Building(building.building),
        })
    }
}

/// Whether two neighbours fold into one row.
fn reads_alike(a: &SceneNode, b: &SceneNode) -> bool {
    Alike::of(a).is_some_and(|a| Alike::of(b) == Some(a))
}

/// Where `node` stands, for what a storey lists: things, lives, copies and warps.
fn standing<'n>(
    node: &'n SceneNode,
    paths: &FolderReader,
) -> Option<(Cow<'n, [Pos<Meters>]>, Storey)> {
    match node {
        SceneNode::Module(module) => match module.as_ref() {
            AreaModule::Thing(thing) => Some((slice::from_ref(&thing.at).into(), thing.storey)),
            AreaModule::Life(life) => {
                let points = (life.at.as_ref()).map_or(life.outline.as_slice(), slice::from_ref);
                (!points.is_empty()).then_some((points.into(), life.storey))
            }
            AreaModule::Group(copy) => Some((slice::from_ref(&copy.at).into(), Storey::GROUND)),
            AreaModule::Place(place) if warps::is_warp(module, paths) => {
                let outline = place.outlines.first()?;
                let count = outline.len() as f64;
                let middle = Pos::new(
                    outline.iter().map(|at| at.x).sum::<f64>() / count,
                    outline.iter().map(|at| at.y).sum::<f64>() / count,
                );
                Some((vec![middle].into(), Storey::GROUND))
            }
            _ => None,
        },
        SceneNode::Group(group) => {
            let warp = |child: &&SceneNode| matches!(child, SceneNode::Module(module) if warps::is_warp(module, paths));
            let place = group.children.iter().find(warp)?;
            let mark = group.children.iter().find(|child| {
                matches!(child, SceneNode::Module(module)
                    if matches!(module.as_ref(), AreaModule::Thing(_)))
            });
            standing(mark.unwrap_or(place), paths)
        }
    }
}
