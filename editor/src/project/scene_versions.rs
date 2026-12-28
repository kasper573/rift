//! What led each scene from one version to another: what is known of a node by where it stood in one
//! version of its scene is found by it in every other, however the scene came there.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, OnceLock};

use engine::core::content::{ContentFile, ContentScope, FolderReader};
use engine::core::jobs::Handoff;
use engine::core::work::{Work, WorkStep, WorkTask};
use engine::systems::area::AreaDef;
use engine::systems::area::group::GroupDef;
use engine::systems::area::scene::SceneNode;

use super::ProjectFiles;
use super::files::FileStamp;
use super::scene_files::scene_file;
use crate::doc::ops::NodePath;
use crate::doc::{NodesChanged, NodesMatched};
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

impl ProjectFiles {
    /// The version of the scene of `bundle` these files hold.
    pub fn scene_version(&self, bundle: &str) -> Option<SceneVersion> {
        self.same_as(&scene_file(bundle)).map(SceneVersion)
    }
}

/// Every version edits led to, each by the one it was made of.
#[derive(Default)]
pub(super) struct SceneVersions {
    origins: HashMap<SceneVersion, Origin>,
    /// The scenes something else than an edit of their nodes wrote, by their bundles, until every
    /// version of each is matched with the one before it.
    matching: HashMap<String, SceneMatching>,
}

struct Origin {
    /// How many edits made it of one no edit led to.
    depth: usize,
    made: Option<Made>,
}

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
    waiting: VecDeque<SceneSide>,
}

enum SceneFrom {
    /// What was held of the scene as it stood: its file may hold something else by now.
    Held(Arc<FolderReader>),
    Read(SceneNodes),
}

struct SceneNodes {
    nodes: Arc<Vec<SceneNode>>,
    scope: ContentScope,
}

struct MatchEnded {
    last: (SceneVersion, SceneFrom),
    led: Option<(SceneVersion, SceneVersion, NodesLed)>,
}

static MATCHING: PooledWork = PooledWork::behind("Matching a scene's nodes", WorkStep::Loading);

impl SceneVersions {
    /// Takes in that `nodes` were changed in a scene of the version `was`, which made it `now`. A
    /// version known already is one the scene came back to.
    pub fn led(&mut self, was: SceneVersion, now: SceneVersion, nodes: NodesLed) {
        let unmade = || Origin {
            depth: 0,
            made: None,
        };
        let depth = self.origins.entry(was).or_insert_with(unmade).depth + 1;
        if let Entry::Vacant(unknown) = self.origins.entry(now) {
            let made = Made {
                of: was,
                nodes,
                taken_back: OnceLock::new(),
            };
            unknown.insert(Origin {
                depth,
                made: Some(made),
            });
        }
    }

    pub fn between(&self, was: SceneVersion, now: SceneVersion) -> NodesSince {
        let (mut from, mut to) = (was, now);
        let (mut back, mut on) = (Vec::new(), Vec::new());
        let depth =
            |version: &SceneVersion| self.origins.get(version).map_or(0, |origin| origin.depth);
        while from != to {
            let goes_back = depth(&from) >= depth(&to);
            let left = if goes_back { from } else { to };
            let origin = self.origins.get(&left);
            let Some(made) = origin.and_then(|origin| origin.made.as_ref()) else {
                return NodesSince::Unknown;
            };
            if goes_back {
                let taken_back = made.taken_back.get_or_init(|| made.nodes.taken_back());
                back.push(taken_back.clone());
                from = made.of;
            } else {
                on.push(made.nodes.clone());
                to = made.of;
            }
        }
        if back.is_empty() && on.is_empty() {
            return NodesSince::Same;
        }
        back.extend(on.into_iter().rev());
        NodesSince::Changed(back)
    }

    /// Whether which nodes of the scene of `bundle` are which is still to be found.
    pub fn is_matching(&self, bundle: &str) -> bool {
        self.matching.contains_key(bundle)
    }

    /// Finds, off the frame, which nodes of the scene of `bundle` as `now` has it are which of those
    /// `was` has.
    pub fn match_nodes(&mut self, work: &Work, bundle: &str, was: SceneSide, now: SceneSide) {
        let matching = self.matching.entry(bundle.to_owned());
        let matching = matching.or_insert_with(|| SceneMatching {
            last: Some((was.version, SceneFrom::Held(was.reader))),
            under_way: None,
            waiting: VecDeque::new(),
        });
        matching.waiting.push_back(now);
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
        while (self.matching.values()).any(|matching| matching.under_way.is_some()) {
            self.poll_matching(work, Handoff::NextFrame);
        }
    }
}

impl SceneMatching {
    fn go_on(&mut self, work: &Work, bundle: &str) {
        if self.under_way.is_some() || self.waiting.is_empty() {
            return;
        }
        let Some((last, now)) = self.last.take().zip(self.waiting.pop_front()) else {
            return;
        };
        let bundle = bundle.to_owned();
        self.under_way = Some(MATCHING.work_out(work, move |_| matched(&bundle, last, now)));
    }
}

fn matched(bundle: &str, (version, from): (SceneVersion, SceneFrom), now: SceneSide) -> MatchEnded {
    let was = match from {
        SceneFrom::Read(nodes) => Some(nodes),
        SceneFrom::Held(reader) => held_nodes(&reader, bundle),
    };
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
