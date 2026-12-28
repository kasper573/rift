//! What led each scene from one version to another: what is known of a node by where it stood in one
//! version of its scene is found by it in every other, however the scene came there.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::{Arc, OnceLock};

use engine::core::content::{ContentFile, ContentScope, FolderReader};
use engine::core::jobs::Handoff;
use engine::core::work::{Work, WorkStep, WorkTask};
use engine::systems::area::AreaDef;
use engine::systems::area::group::GroupDef;
use engine::systems::area::scene::SceneNode;

use super::files::FileStamp;
use super::scene_files::scene_file;
use super::{Project, ProjectFiles};
use crate::doc::ops::NodePath;
use crate::doc::{NodeTold, NodesChanged, NodesMatched, path_of, pointer_of};
use crate::pools::{PooledWork, drop_in_background};

/// A version of a scene: a scene taken back to what it was is of the version it was of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SceneVersion(FileStamp);

/// What was done to the nodes of a scene between two versions of it.
pub enum NodesSince {
    Same,
    /// What leads from the one to the other, in turn.
    Changed(Vec<NodesLed>),
    /// It isn't told yet: the scene was written by something else than an edit of its nodes, and
    /// which of them is which is still being found, or the scene doesn't read.
    Unknown,
}

/// What led the nodes of a scene from one version to the next.
#[derive(Clone)]
pub enum NodesLed {
    Edited(Arc<NodesChanged>),
    /// Told from the nodes of either side.
    Matched(Arc<NodesMatched>),
}

impl NodesSince {
    /// Where the node that stood at `path` stands after it, none where it is gone.
    pub fn follow(&self, path: &[usize]) -> Option<NodePath> {
        let led: &[NodesLed] = match self {
            NodesSince::Same | NodesSince::Unknown => &[],
            NodesSince::Changed(led) => led,
        };
        led.iter()
            .try_fold(path.to_vec(), |path, led| led.follow(&path))
    }

    /// Where the node that stood at `pointer` stands after it: none where it is gone, or where that isn't
    /// told yet.
    pub fn place(&self, pointer: &str) -> Option<String> {
        match self {
            NodesSince::Same => Some(pointer.to_owned()),
            NodesSince::Unknown => None,
            NodesSince::Changed(_) => Some(pointer_of(&self.follow(&path_of(pointer)?)?)),
        }
    }

    /// What was done in all, where nothing but edits of the nodes led there.
    pub fn edited(self) -> Option<Arc<NodesChanged>> {
        let led = match self {
            NodesSince::Same => Vec::new(),
            NodesSince::Changed(led) => led,
            NodesSince::Unknown => return None,
        };
        let edits = led.into_iter().map(|led| match led {
            NodesLed::Edited(nodes) => Some(nodes),
            NodesLed::Matched(_) => None,
        });
        let edits: Vec<Arc<NodesChanged>> = edits.collect::<Option<_>>()?;
        let joined = edits
            .into_iter()
            .reduce(|led, later| Arc::new(led.then(&later)));
        Some(joined.unwrap_or_default())
    }
}

impl NodesLed {
    pub fn follow(&self, path: &[usize]) -> Option<NodePath> {
        match self {
            NodesLed::Edited(nodes) => nodes.follow(path),
            NodesLed::Matched(nodes) => nodes.follow(path),
        }
    }

    /// Where those it made, changed or named otherwise stand after it.
    pub fn changed(&self) -> &[NodePath] {
        match self {
            NodesLed::Edited(nodes) => &nodes.changed,
            NodesLed::Matched(nodes) => nodes.changed(),
        }
    }

    fn taken_back(&self) -> NodesLed {
        match self {
            NodesLed::Edited(nodes) => NodesLed::Edited(Arc::new(nodes.taken_back())),
            NodesLed::Matched(nodes) => NodesLed::Matched(Arc::new(nodes.taken_back())),
        }
    }
}

impl Made {
    fn by(of: SceneVersion, nodes: NodesLed) -> Made {
        Made {
            of,
            nodes,
            taken_back: OnceLock::new(),
        }
    }

    fn taken_back(&self) -> &NodesLed {
        self.taken_back.get_or_init(|| self.nodes.taken_back())
    }
}

impl ProjectFiles {
    /// The version of the scene of `bundle` these files hold.
    pub fn scene_version(&self, bundle: &str) -> Option<SceneVersion> {
        self.same_as(&scene_file(bundle)).map(SceneVersion)
    }
}

/// Every version told of, whatever order they were told in: every two that something leads between are
/// of one tree.
#[derive(Default)]
pub(super) struct SceneVersions {
    /// Each with what led to it, none for the one its tree began with.
    made: HashMap<SceneVersion, Option<Made>>,
    /// The scenes something else than an edit of their nodes wrote, by their bundles, until every
    /// version of each is matched with the one before it.
    matching: HashMap<String, SceneMatching>,
}

/// What led to a version from another.
struct Made {
    of: SceneVersion,
    nodes: NodesLed,
    taken_back: OnceLock<NodesLed>,
}

/// A version of a scene with what reads it.
pub(super) struct SceneSide {
    pub version: SceneVersion,
    pub reader: Arc<FolderReader>,
}

struct SceneMatching {
    /// The last version that read, unless the job under way has it.
    last: Option<(SceneVersion, SceneFrom)>,
    under_way: Option<WorkTask<MatchEnded>>,
    /// Those to be matched next, each with what it is matched from where an edit led there from the one
    /// before.
    waiting: VecDeque<(Option<SceneSide>, SceneSide)>,
    /// The version last told of.
    newest: SceneVersion,
}

#[derive(Clone)]
pub(crate) enum SceneFrom {
    /// What was held of the scene as it stood: its file may hold something else by now.
    Held(Arc<FolderReader>),
    /// The files as they stand, which are read where nothing held them.
    Files(Arc<FolderReader>),
    Read(SceneNodes),
}

/// The nodes of a scene, their ids among `scope`'s paths.
#[derive(Clone)]
pub(crate) struct SceneNodes {
    pub nodes: Arc<Vec<SceneNode>>,
    pub scope: ContentScope,
}

struct MatchEnded {
    last: (SceneVersion, SceneFrom),
    led: Option<(SceneVersion, SceneVersion, NodesLed)>,
}

/// The nodes remembered of a scene, each by the place it is remembered at: where those it still has
/// stand in the version they were looked for in and what they are told by in it, none where that
/// doesn't read.
pub(crate) type NodesFound = (
    SceneVersion,
    Option<HashMap<NodePath, (NodePath, NodeTold)>>,
);

static MATCHING: PooledWork = PooledWork::behind("Matching a scene's nodes", WorkStep::Loading);

impl Project {
    /// The nodes of `bundle`'s scene, where something read it since it was last written.
    pub(crate) fn nodes_held(&self, bundle: &str) -> Option<SceneNodes> {
        held_nodes(&self.holding_reader(), bundle)
    }

    /// The newest version of `bundle`'s scene that reads, as far as that is known, with what its nodes
    /// are had from.
    pub(crate) fn last_reading(&self, bundle: &str) -> Option<(SceneVersion, SceneFrom)> {
        self.scene_versions.last_reading(bundle).or_else(|| {
            let now = self.files.scene_version(bundle)?;
            Some((now, SceneFrom::Files(Arc::new(self.holding_reader()))))
        })
    }

    /// Finds, off the frame, those that `told` tells of among the nodes of `bundle`'s scene.
    pub(crate) fn find_nodes(
        &self,
        bundle: &str,
        told: BTreeMap<NodePath, NodeTold>,
    ) -> Option<WorkTask<NodesFound>> {
        let version = self.files.scene_version(bundle)?;
        let (reader, bundle) = (self.holding_reader(), bundle.to_owned());
        Some(MATCHING.work_out(&self.work, move |_| {
            let found = read_nodes(&reader, &bundle)
                .map(|scene| NodeTold::find(&told, (&scene.nodes, &scene.scope)));
            (version, found)
        }))
    }
}

impl SceneVersions {
    /// Takes in that `nodes` were changed in a scene of the version `was`, which made it `now`. A
    /// version something leads to from `was` already is one the scene came back to.
    pub fn led(&mut self, was: SceneVersion, now: SceneVersion, nodes: NodesLed) {
        self.made.entry(was).or_default();
        if self.made.contains_key(&now) && self.meeting(was, now).is_some() {
            return;
        }
        // What was told to lead to `now` is told to lead from it, so that `was` can.
        let mut next = Some((now, Made::by(was, nodes)));
        while let Some((version, made)) = next.take() {
            let before = self.made.insert(version, Some(made)).flatten();
            next = before.map(|before| {
                let back = before.taken_back().clone();
                let taken_back = OnceLock::from(before.nodes);
                let made = Made {
                    of: version,
                    nodes: back,
                    taken_back,
                };
                (before.of, made)
            });
        }
    }

    pub fn between(&self, was: SceneVersion, now: SceneVersion) -> NodesSince {
        if was == now {
            return NodesSince::Same;
        }
        let Some([back, on]) = self.meeting(was, now) else {
            return NodesSince::Unknown;
        };
        let back = back.into_iter().map(|made| made.taken_back().clone());
        let on = on.into_iter().rev().map(|made| made.nodes.clone());
        NodesSince::Changed(back.chain(on).collect())
    }

    /// What led to each of the two versions from the nearest that both come of, the last first. None
    /// where they come of none.
    fn meeting(&self, was: SceneVersion, now: SceneVersion) -> Option<[Vec<&Made>; 2]> {
        let mut met = [was, now].map(|version| HashMap::from([(version, 0)]));
        let mut next = [Some(was), Some(now)];
        let mut led: [Vec<&Made>; 2] = [Vec::new(), Vec::new()];
        if was == now {
            return Some(led);
        }
        // Either is gone back from by turns, so that two near each other are found near, however much
        // led to both.
        while next.iter().any(Option::is_some) {
            for (side, other) in [(0, 1), (1, 0)] {
                let made = next[side].and_then(|version| self.made.get(&version)?.as_ref());
                let Some(made) = made else {
                    next[side] = None;
                    continue;
                };
                led[side].push(made);
                if let Some(&steps) = met[other].get(&made.of) {
                    led[other].truncate(steps);
                    return Some(led);
                }
                met[side].insert(made.of, led[side].len());
                next[side] = Some(made.of);
            }
        }
        None
    }

    /// Whether which nodes of the scene of `bundle` are which is still to be found.
    pub fn is_matching(&self, bundle: &str) -> bool {
        self.matching.contains_key(bundle)
    }

    /// Whether which nodes of the scene of `bundle` are which is being found: of one that doesn't read,
    /// it is found once it does.
    pub fn is_under_way(&self, bundle: &str) -> bool {
        let matching = self.matching.get(bundle);
        matching.is_some_and(|matching| matching.under_way.is_some())
    }

    /// Whether which nodes of any scene are which is being found.
    pub fn any_under_way(&self) -> bool {
        (self.matching.values()).any(|matching| matching.under_way.is_some())
    }

    /// The last version of the scene of `bundle` that read, where those since are still to be matched
    /// with it.
    fn last_reading(&self, bundle: &str) -> Option<(SceneVersion, SceneFrom)> {
        self.matching.get(bundle)?.last.clone()
    }

    /// Finds, off the frame, which nodes of the scene of `bundle` as `now` has it are which of those
    /// `was` has.
    pub fn match_nodes(&mut self, work: &Work, bundle: &str, was: SceneSide, now: SceneSide) {
        let matching = self.matching.entry(bundle.to_owned());
        let matching = matching.or_insert_with(|| SceneMatching {
            last: Some((was.version, SceneFrom::Held(was.reader.clone()))),
            under_way: None,
            waiting: VecDeque::new(),
            newest: was.version,
        });
        let edited = matching.newest != was.version;
        matching.newest = now.version;
        matching.waiting.push_back((edited.then_some(was), now));
        matching.go_on(work, bundle);
    }

    /// Takes in what was matched since.
    pub fn poll_matching(&mut self, work: &Work, handoff: Handoff) {
        let ended: Vec<(String, MatchEnded)> = (self.matching.iter_mut())
            .filter_map(|(bundle, matching)| {
                let task = matching.under_way.take()?;
                match handoff.take(task) {
                    Ok(ended) => Some((bundle.clone(), ended)),
                    Err(task) => {
                        matching.under_way = Some(task);
                        None
                    }
                }
            })
            .collect();
        for (bundle, ended) in ended {
            let reads = ended.led.is_some();
            if let Some((was, now, nodes)) = ended.led {
                self.led(was, now, nodes);
            }
            let Some(matching) = self.matching.get_mut(&bundle) else {
                continue;
            };
            matching.last = Some(ended.last);
            matching.go_on(work, &bundle);
            if reads && matching.under_way.is_none() {
                drop_in_background(self.matching.remove(&bundle));
            }
        }
    }

    /// Waits until what is being matched is.
    pub fn finish_matching(&mut self, work: &Work) {
        while self.any_under_way() {
            self.poll_matching(work, Handoff::NextFrame);
        }
    }
}

impl SceneMatching {
    fn go_on(&mut self, work: &Work, bundle: &str) {
        if self.under_way.is_some() || self.waiting.is_empty() {
            return;
        }
        let Some((last, (edited, now))) = self.last.take().zip(self.waiting.pop_front()) else {
            return;
        };
        let last = edited.map_or(last, |was| (was.version, SceneFrom::Held(was.reader)));
        let bundle = bundle.to_owned();
        self.under_way = Some(MATCHING.work_out(work, move |_| matched(&bundle, last, now)));
    }
}

impl SceneFrom {
    /// The nodes of the scene of `bundle`, none where nothing held it or it doesn't read.
    pub(crate) fn nodes(self, bundle: &str) -> Option<SceneNodes> {
        match self {
            SceneFrom::Held(reader) => held_nodes(&reader, bundle),
            SceneFrom::Files(reader) => read_nodes(&reader, bundle),
            SceneFrom::Read(nodes) => Some(nodes),
        }
    }
}

fn matched(bundle: &str, (version, from): (SceneVersion, SceneFrom), now: SceneSide) -> MatchEnded {
    let was = from.nodes(bundle);
    let Some(read) = read_nodes(&now.reader, bundle) else {
        let last = was.map_or(SceneFrom::Held(now.reader), SceneFrom::Read);
        return MatchEnded {
            last: (version, last),
            led: None,
        };
    };
    // Of a scene nothing read, no node is known by more than its place.
    let led = was.map_or_else(
        || NodesLed::Edited(Arc::default()),
        |was| {
            let matched = NodesMatched::of((&was.nodes, &was.scope), (&read.nodes, &read.scope));
            NodesLed::Matched(Arc::new(matched))
        },
    );
    MatchEnded {
        last: (now.version, SceneFrom::Read(read)),
        led: Some((version, now.version, led)),
    }
}

fn held_nodes(reader: &FolderReader, bundle: &str) -> Option<SceneNodes> {
    let row = reader.held().read(reader, bundle)?.read.row;
    let nodes = match row.downcast::<AreaDef>() {
        Ok(area) => area.scene.clone(),
        Err(row) => Arc::new(row.downcast::<GroupDef>().ok()?.children.clone()),
    };
    Some(SceneNodes {
        nodes,
        scope: reader.scope().clone(),
    })
}

fn read_nodes(reader: &FolderReader, bundle: &str) -> Option<SceneNodes> {
    let nodes = match engine::core::content::table_of(bundle) {
        Some(GroupDef::TABLE) => Arc::new(reader.read::<GroupDef>(bundle).ok()?.children.clone()),
        _ => reader.read::<AreaDef>(bundle).ok()?.scene.clone(),
    };
    Some(SceneNodes {
        nodes,
        scope: reader.scope().clone(),
    })
}
