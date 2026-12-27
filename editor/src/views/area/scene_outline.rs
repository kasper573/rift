//! Which rows a scene lists and where: its nodes as they are written, neighbours of one kind
//! folded into a row, and each building opened into its storeys with what stands on them inside it.
//! It moves nothing in the scene.

use std::collections::{BTreeSet, HashMap};

use engine::core::content::FolderReader;
use engine::core::geometry::inside_outline;
use engine::core::math::Pos;
use engine::core::units::{Meters, Storey};
use engine::systems::area::prop::PropId;
use engine::systems::area::scene::{SceneGroup, SceneNode};
use engine::systems::area::{AreaModule, GroupId, LifeKind};
use engine::systems::build::{BuildingId, FloorId, WallId};
use engine::systems::way::WayId;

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

/// The rows of a scene, by the folder row holding them.
#[derive(Clone, Default)]
pub(crate) struct Outline {
    lists: HashMap<String, Vec<String>>,
    /// The folder of each row that isn't listed in the group it is written in.
    parents: HashMap<String, String>,
}

impl Outline {
    /// The rows of `scene`, neighbours of one kind folded where `folds`.
    pub(crate) fn of(scene: &[SceneNode], paths: &FolderReader, folds: bool) -> Outline {
        let mut outline = Outline::default();
        outline.group("", scene, paths, folds);
        outline
    }

    /// The rows inside the row `folder`, none for a row that holds none.
    pub(crate) fn rows(&self, folder: &str) -> Option<&[String]> {
        self.lists.get(folder).map(Vec::as_slice)
    }

    pub(crate) fn parent(&self, id: &str) -> String {
        self.parents
            .get(id)
            .cloned()
            .unwrap_or_else(|| parent_id(id))
    }

    /// Every row holding rows, but the list itself.
    pub(crate) fn folders(&self) -> impl Iterator<Item = &String> {
        self.lists.keys().filter(|folder| !folder.is_empty())
    }

    /// The nodes the row `id`, a fold or a storey, gathers.
    pub(crate) fn gathered<'a>(&'a self, id: &str) -> impl Iterator<Item = &'a str> + Clone {
        let rows = self.rows(id).unwrap_or_default();
        rows.iter().flat_map(|row| {
            let folded = match RowId::of(row) {
                RowId::Fold => self.rows(row),
                _ => None,
            };
            let row = std::slice::from_ref(row);
            folded.unwrap_or(row).iter().map(String::as_str)
        })
    }

    /// The nodes the row `id` stands for: itself, or those it gathers.
    pub(crate) fn nodes_of(&self, id: &str) -> Vec<String> {
        match RowId::of(id) {
            RowId::Node(pointer) => vec![pointer.to_owned()],
            RowId::Fold | RowId::Storey { .. } => self.gathered(id).map(str::to_owned).collect(),
            RowId::Ground | RowId::Patch(_) => Vec::new(),
        }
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
        for row in self.lists.remove(folder).unwrap_or_default() {
            self.parents.remove(&row);
            if !matches!(was.at(&row), Some(SceneNode::Group(_))) {
                self.forget(&row, was);
            }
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
        let pointer = |index: usize| nodes::child(folder, index);
        let buildings: Vec<(usize, Vec<Rooms>)> = nodes
            .iter()
            .enumerate()
            .filter_map(|(index, node)| Some((index, storeys_of(node)?)))
            .collect();
        let homes: Vec<Option<(usize, usize)>> = nodes
            .iter()
            .map(|node| {
                if buildings.is_empty() {
                    return None;
                }
                let (points, storey) = standing(node, paths)?;
                buildings.iter().find_map(|(building, storeys)| {
                    let rooms = storeys.get(storey.index())?;
                    let holds =
                        |at: &Pos<Meters>| rooms.iter().any(|room| inside_outline(room, *at));
                    (points.iter().all(holds)).then_some((*building, storey.index()))
                })
            })
            .collect();
        let alike: Vec<Option<Alike>> = nodes.iter().map(Alike::of).collect();
        let at_home = |home: Option<(usize, usize)>| {
            let homes = &homes;
            (0..homes.len()).filter(move |&index| homes[index] == home)
        };
        let listed: Vec<usize> = at_home(None).collect();
        let rows = self.fill(folder, &listed, &alike, &pointer, folds);
        self.lists.insert(folder.to_owned(), rows);
        for (building, storeys) in &buildings {
            let house = pointer(*building);
            let opened: Vec<String> = (0..storeys.len())
                .map(|storey| {
                    let id = format!("{house}{STOREY}{storey}");
                    let standing: Vec<usize> = at_home(Some((*building, storey))).collect();
                    let rows = self.fill(&id, &standing, &alike, &pointer, folds);
                    for row in &rows {
                        self.parents.insert(row.clone(), id.clone());
                    }
                    self.parents.insert(id.clone(), house.clone());
                    self.lists.insert(id.clone(), rows);
                    id
                })
                .collect();
            self.lists.insert(house, opened);
        }
    }

    /// The rows the folder `list` shows of the nodes at `indices` of a group.
    fn fill(
        &mut self,
        list: &str,
        indices: &[usize],
        alike: &[Option<Alike>],
        pointer: &impl Fn(usize) -> String,
        folds: bool,
    ) -> Vec<String> {
        let neighbours = |a: &usize, b: &usize| {
            folds && *b == *a + 1 && alike[*a].is_some() && alike[*a] == alike[*b]
        };
        let mut rows = Vec::new();
        for run in indices.chunk_by(neighbours) {
            let [first, _, ..] = run else {
                rows.extend(run.iter().map(|&index| pointer(index)));
                continue;
            };
            let fold = format!("{}{FOLD}", pointer(*first));
            let members: Vec<String> = run.iter().map(|&index| pointer(index)).collect();
            for member in &members {
                self.parents.insert(member.clone(), fold.clone());
            }
            self.parents.insert(fold.clone(), list.to_owned());
            self.lists.insert(fold.clone(), members);
            rows.push(fold);
        }
        rows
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
            SceneNode::Group(group) => Some((nodes::child(&folder, index), group)),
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

/// Where `node` stands, for what a storey lists: things, lives, copies and warps.
fn standing(node: &SceneNode, paths: &FolderReader) -> Option<(Vec<Pos<Meters>>, Storey)> {
    match node {
        SceneNode::Module(module) => match module.as_ref() {
            AreaModule::Thing(thing) => Some((vec![thing.at], thing.storey)),
            AreaModule::Life(life) => {
                let points = life.at.map_or_else(|| life.outline.clone(), |at| vec![at]);
                (!points.is_empty()).then_some((points, life.storey))
            }
            AreaModule::Group(copy) => Some((vec![copy.at], Storey::GROUND)),
            AreaModule::Place(place) if warps::is_warp(module, paths) => {
                let outline = place.outlines.first()?;
                let count = outline.len() as f64;
                let middle = Pos::new(
                    outline.iter().map(|at| at.x).sum::<f64>() / count,
                    outline.iter().map(|at| at.y).sum::<f64>() / count,
                );
                Some((vec![middle], Storey::GROUND))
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
