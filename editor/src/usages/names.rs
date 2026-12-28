//! What one file names, held so that a change to a scene costs the nodes it changed: a node's place in
//! the file changes as others come and go before it, so what a node names is told from the node on.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use engine::core::content::{FolderReader, Reference};
use engine::systems::registry;
use imbl::Vector;

use super::Named;
use crate::doc::ops::{Held, NodeMove, NodePath};
use crate::doc::{SceneChanges, pointer_of};
use crate::project::scene_files::{SceneChange, keeps_area_scene, node_of, put_in, scene_file};

/// Where in its file something is named: in which part, and which of what the part names it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct PlaceInFile {
    part: PartRank,
    nth: u32,
}

/// Where a part comes in its file: the parts are in the order of their ranks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct PartRank(u64);

/// How far apart parts are ranked, so many can come between two before any is ranked anew.
const RANK_GAP: u64 = 1 << 32;

pub(super) type NamedPlace = (Named, PlaceInFile);

/// What a file names: each node at the top of a scene is a part of its own, and any other file is one.
#[derive(Clone)]
pub(super) struct FileNames {
    parts: Vector<PartNames>,
    of_scene: bool,
}

#[derive(Clone)]
struct PartNames {
    rank: PartRank,
    /// Each with its pointer from the part on, in the order they are written.
    references: Arc<[Reference]>,
}

impl PartNames {
    fn nothing(rank: PartRank) -> PartNames {
        PartNames {
            rank,
            references: Arc::new([]),
        }
    }
}

impl FileNames {
    /// What the file at `path` names, `references` as they are read from it.
    pub fn of(path: &str, references: Vec<Reference>) -> FileNames {
        let of_scene = keeps_area_scene(path);
        let mut parts: BTreeMap<usize, Vec<Reference>> = BTreeMap::new();
        for reference in references {
            let node = node_of(&reference.pointer).filter(|_| of_scene);
            let part = node.and_then(|(node, _)| node.first().copied());
            let pointer = match part {
                Some(at) => reference.pointer[1 + at.to_string().len()..].to_owned(),
                None => reference.pointer.clone(),
            };
            let named = Reference {
                pointer,
                ..reference
            };
            parts.entry(part.unwrap_or(0)).or_default().push(named);
        }
        let count = parts.last_key_value().map_or(0, |(last, _)| last + 1);
        let ranked = (1..).map(|nth| PartRank(nth * RANK_GAP)).zip(0..count);
        let parts = ranked.map(|(rank, at)| PartNames {
            rank,
            references: parts.remove(&at).unwrap_or_default().into(),
        });
        FileNames {
            parts: parts.collect(),
            of_scene,
        }
    }

    /// Each reference at its pointer in the file, in the order they are written.
    pub fn iter(&self) -> impl Iterator<Item = (String, &Reference)> {
        let parts = self.parts.iter().enumerate();
        parts.flat_map(move |(at, part)| {
            let references = part.references.iter();
            references.map(move |reference| (self.pointer(at, reference), reference))
        })
    }

    /// The reference at `place`, and which part of the file holds it.
    pub fn at(&self, place: &PlaceInFile) -> Option<(usize, &Reference)> {
        let part = self.part_ranked(place.part)?;
        let reference = self.parts.get(part)?.references.get(place.nth as usize)?;
        Some((part, reference))
    }

    /// The pointer in the file of `reference`, one of the part at `part`.
    pub fn pointer(&self, part: usize, reference: &Reference) -> String {
        if self.of_scene {
            format!("/{part}{}", reference.pointer)
        } else {
            reference.pointer.clone()
        }
    }

    pub fn places(&self) -> impl Iterator<Item = NamedPlace> {
        self.parts.iter().flat_map(places_of)
    }

    /// Everything it names, each once.
    pub fn named(&self) -> BTreeSet<Named> {
        self.places().map(|(named, _)| named).collect()
    }

    /// Has these be what the scene names once `change` is done to it: the places that went and those
    /// that came by it. None where it is no change of the scene as these hold it.
    pub fn change(
        &mut self,
        reader: &FolderReader,
        change: &SceneChange,
    ) -> Option<(Vec<NamedPlace>, Vec<NamedPlace>)> {
        let mut changing = Changing {
            names: self,
            went: Vec::new(),
            stood: BTreeSet::new(),
            in_hand: Vec::new(),
        };
        let SceneChanges { moves, touched, .. } = &change.changes;
        for step in moves {
            changing.step(step)?;
        }
        if !changing.in_hand.is_empty() {
            return None;
        }
        let mut put: Vec<Vec<Placed>> = vec![Vec::new(); touched.len()];
        let written = put_in(change)?.to_string();
        let file = scene_file(&change.bundle);
        for reference in registry().references(reader, &file, &written) {
            let (node, within) = node_of(&reference.pointer)?;
            put.get_mut(node[0])?.push(Placed {
                node: node[1..].to_vec(),
                within: within.to_owned(),
                reference: reference.clone(),
            });
        }
        // What holds another is put first, so neither takes away what the other put.
        let mut order: Vec<usize> = (0..touched.len()).collect();
        order.sort_by_key(|at| touched[*at].len());
        for at in order {
            changing.put(&touched[at], std::mem::take(&mut put[at]))?;
        }
        let Changing { went, stood, .. } = changing;
        let came = stood.into_iter().filter_map(|rank| {
            let part = self.part_ranked(rank)?;
            self.parts.get(part)
        });
        let came = came.flat_map(places_of).collect();
        Some((went, came))
    }

    fn part_ranked(&self, rank: PartRank) -> Option<usize> {
        self.parts
            .binary_search_by_key(&rank, |part| part.rank)
            .ok()
    }

    /// A rank for a part put at `at`, before what stands there, where one is left.
    fn rank_at(&self, at: usize) -> Option<PartRank> {
        let before = at.checked_sub(1).and_then(|before| self.parts.get(before));
        let low = before.map_or(0, |part| part.rank.0);
        let high = match self.parts.get(at) {
            Some(part) => part.rank.0,
            None => low.checked_add(2 * RANK_GAP)?,
        };
        let middle = low + (high - low) / 2;
        (middle > low).then_some(PartRank(middle))
    }
}

fn places_of(part: &PartNames) -> impl Iterator<Item = NamedPlace> {
    let references = (0..).zip(part.references.iter());
    references.map(|(nth, reference)| {
        let place = PlaceInFile {
            part: part.rank,
            nth,
        };
        (Named::by(reference), place)
    })
}

/// Something a part names, and the node under the part it is in.
#[derive(Clone)]
struct Placed {
    node: NodePath,
    within: String,
    reference: Reference,
}

/// The names of a scene while a change is done to it.
struct Changing<'n> {
    names: &'n mut FileNames,
    /// Where the parts that aren't as they were before the change named what they did.
    went: Vec<NamedPlace>,
    /// Those of these parts that stand.
    stood: BTreeSet<PartRank>,
    in_hand: Vec<(Held, Vec<Placed>)>,
}

impl Changing<'_> {
    fn step(&mut self, step: &NodeMove) -> Option<()> {
        match step {
            NodeMove::Inserted(at) => self.insert(at, Vec::new()),
            NodeMove::Removed(at) => self.take(at).map(|_| ()),
            NodeMove::Lifted(at, held) => {
                let lifted = self.take(at)?;
                self.in_hand.push((*held, lifted));
                Some(())
            }
            NodeMove::Landed(at, held) => {
                let lifted = self.in_hand.iter().position(|(known, _)| known == held)?;
                let (_, lifted) = self.in_hand.remove(lifted);
                self.insert(at, lifted)
            }
        }
    }

    /// Has the node at `at` name what is `named`, each told from the node on, and nothing else.
    fn put(&mut self, at: &[usize], named: Vec<Placed>) -> Option<()> {
        let (&part, node) = at.split_first()?;
        self.reach(part + 1)?;
        let mut names = self.placed(part)?;
        names.retain(|name| !name.node.starts_with(node));
        names.extend(under(node, named));
        self.set(part, names)
    }

    /// Puts a node that names what is `named` at `at`, before what stands there.
    fn insert(&mut self, at: &[usize], named: Vec<Placed>) -> Option<()> {
        let (&part, node) = at.split_first()?;
        let Some((&nth, holder)) = node.split_last() else {
            self.reach(part)?;
            let rank = self.rank_at(part)?;
            self.names.parts.insert(part, PartNames::nothing(rank));
            return self.set(part, named);
        };
        self.reach(part + 1)?;
        let mut names = self.placed(part)?;
        for name in &mut names {
            if let Some(at) = child_under(holder, &mut name.node)
                && *at >= nth
            {
                *at += 1;
            }
        }
        names.extend(under(node, named));
        self.set(part, names)
    }

    /// Takes the node at `at` out: what it names, told from the node on.
    fn take(&mut self, at: &[usize]) -> Option<Vec<Placed>> {
        let (&part, node) = at.split_first()?;
        self.reach(part + 1)?;
        let mut names = self.placed(part)?;
        let Some((&nth, holder)) = node.split_last() else {
            self.set(part, Vec::new())?;
            let taken = self.names.parts.remove(part);
            self.stood.remove(&taken.rank);
            return Some(names);
        };
        let taken = names.extract_if(.., |name| name.node.starts_with(node));
        let mut taken: Vec<Placed> = taken.collect();
        for name in &mut taken {
            name.node.drain(..node.len());
        }
        for name in &mut names {
            if let Some(at) = child_under(holder, &mut name.node)
                && *at > nth
            {
                *at -= 1;
            }
        }
        self.set(part, names)?;
        Some(taken)
    }

    /// What the part at `part` names, each with its node.
    fn placed(&self, part: usize) -> Option<Vec<Placed>> {
        let references = self.names.parts.get(part)?.references.iter();
        let placed = references.map(|reference| {
            let pointer = format!("/0{}", reference.pointer);
            let (node, within) = node_of(&pointer)?;
            Some(Placed {
                node: node[1..].to_vec(),
                within: within.to_owned(),
                reference: reference.clone(),
            })
        });
        placed.collect()
    }

    fn set(&mut self, part: usize, mut named: Vec<Placed>) -> Option<()> {
        named.sort_by(|a, b| a.node.cmp(&b.node));
        let references = named.into_iter().map(|name| {
            let mut node = vec![0];
            node.extend(name.node);
            let pointer = pointer_of(&node);
            Reference {
                pointer: format!("{}{}", &pointer["/0".len()..], name.within),
                ..name.reference
            }
        });
        let references = references.collect();
        let part = self.names.parts.get_mut(part)?;
        // A part changed twice named what it did before the change only until the first of them.
        if self.stood.insert(part.rank) {
            self.went.extend(places_of(part));
        }
        part.references = references;
        Some(())
    }

    /// Has there be `count` parts at least: of the nodes after the last that names anything, the file
    /// told nothing.
    fn reach(&mut self, count: usize) -> Option<()> {
        for at in self.names.parts.len()..count {
            let rank = self.rank_at(at)?;
            self.names.parts.push_back(PartNames::nothing(rank));
        }
        Some(())
    }

    /// A rank for a part put at `at`: where none is left there, every part is ranked anew.
    fn rank_at(&mut self, at: usize) -> Option<PartRank> {
        if let Some(rank) = self.names.rank_at(at) {
            return Some(rank);
        }
        let mut parts = Vector::new();
        let changed = std::mem::take(&mut self.stood);
        for (part, nth) in self.names.parts.iter().zip(1..) {
            if !changed.contains(&part.rank) {
                self.went.extend(places_of(part));
            }
            let rank = PartRank(nth * RANK_GAP);
            self.stood.insert(rank);
            let references = part.references.clone();
            parts.push_back(PartNames { rank, references });
        }
        self.names.parts = parts;
        self.names.rank_at(at)
    }
}

/// Which child of `holder` the way to `node` leads through, where it does.
fn child_under<'n>(holder: &[usize], node: &'n mut NodePath) -> Option<&'n mut usize> {
    if node.starts_with(holder) {
        node.get_mut(holder.len())
    } else {
        None
    }
}

/// `named`, told from the node at `node` on, as told from what holds that node.
fn under(node: &[usize], named: Vec<Placed>) -> impl Iterator<Item = Placed> {
    named.into_iter().map(move |mut name| {
        name.node.splice(0..0, node.iter().copied());
        name
    })
}
