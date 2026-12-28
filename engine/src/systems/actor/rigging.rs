//! What a body moves on, as the game plays it: the joints of its model, every clip its files hold
//! by its name, and what the clips played on it are made for.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use bevy::math::Quat;

use super::body::{BodyDef, BorrowedClips, Swapped};
use super::skeleton::{ClipName, JointName, KeptTo, MAX_CLIP, MAX_JOINTS, MIN_CLIP};
use crate::core::content::gltf::{GltfClip, GltfInfo, NodeTree, Rest, TreeNode};
use crate::core::content::{ContentProblem, ModelRef, RowCheck, nearest, retarget};
use crate::core::units::Seconds;

/// The joints a body and every body based on it move on, and every clip any of them plays. They
/// share one, since what is drawn from it is made once for each.
pub struct BodyRig {
    pub tree: Arc<NodeTree>,
    /// Every clip played on it, each once, by its place here.
    pub clips: Vec<PlayedClip>,
    /// The parts of a body some clip is kept to, each the joints it begins at with all under them.
    pub kept: Vec<BTreeSet<usize>>,
    index: HashMap<ClipName, usize>,
    retarget: Vec<BorrowedClips>,
}

/// A clip as a rig plays it: which animation of which file it is, how long it plays, and the
/// joints it was made on when those are not the rig's own.
#[derive(Clone, Debug, PartialEq)]
pub struct PlayedClip {
    pub name: ClipName,
    pub file: ModelRef,
    pub animation: usize,
    pub length: Seconds,
    /// Which of its body's `retarget` it was made on.
    pub source: Option<usize>,
}

impl BodyRig {
    /// Where among its clips `clip` is, when some body on it plays or marks it.
    pub fn played(&self, clip: &ClipName) -> Option<usize> {
        self.index.get(clip).copied()
    }

    /// Each joint of ours one of those the clips of `source` are made on moves, with that joint of
    /// theirs, by name.
    pub fn joint_pairs(&self, source: usize) -> Vec<(String, String)> {
        joint_pairs(&self.retarget[source])
    }

    /// The joints a clip kept to `part` moves.
    pub fn part(&self, part: KeptTo) -> &BTreeSet<usize> {
        &self.kept[part.0]
    }
}

/// The joints of a body's model and every clip its files hold, before it is known which are played.
pub struct RigFiles<'i> {
    infos: &'i HashMap<String, Arc<GltfInfo>>,
    model: ModelRef,
    retarget: Vec<BorrowedClips>,
    tree: Arc<NodeTree>,
    held: BTreeMap<ClipName, PlayedClip>,
    played: BTreeSet<ClipName>,
    kept: Vec<BTreeSet<usize>>,
}

impl<'i> RigFiles<'i> {
    /// What the files of `body` hold: nothing where it has no model, or one that didn't decode,
    /// which that file's own error tells of. What is wrong with them is said of `body`.
    pub fn read(
        body: &BodyDef,
        infos: &'i HashMap<String, Arc<GltfInfo>>,
        cx: &mut RowCheck,
    ) -> Option<RigFiles<'i>> {
        let model = body.model.rig()?;
        let info = infos.get(model.as_str())?;
        let tree = Arc::new(read_joints(info));
        check_rig(&tree, cx);
        let mut held: BTreeMap<ClipName, PlayedClip> = BTreeMap::new();
        let mut twice = BTreeSet::new();
        let borrowed = body.retarget.iter().enumerate();
        let borrowed =
            borrowed.flat_map(|(source, of)| of.clips.iter().map(move |file| (file, Some(source))));
        for (file, source) in std::iter::once((model, None)).chain(borrowed) {
            let Some(info) = infos.get(file.as_str()) else {
                continue;
            };
            for (animation, clip) in info.clips.iter().enumerate() {
                let name = ClipName::new(clip.name.clone());
                let played = PlayedClip {
                    name: name.clone(),
                    file: file.clone(),
                    animation,
                    length: clip.length,
                    source,
                };
                if let Some(first) = held.get(&name) {
                    if twice.insert(name.clone()) {
                        cx.error(
                            "",
                            "clip twice",
                            format!(
                                "two files hold a clip {name}: {} and {}",
                                file_name(first.file.as_str()),
                                file_name(file.as_str())
                            ),
                            "a name of its own for each clip, so rename one",
                        );
                    }
                    continue;
                }
                held.insert(name, played);
            }
        }
        let files = RigFiles {
            infos,
            model: model.clone(),
            retarget: body.retarget.clone(),
            tree,
            held,
            played: BTreeSet::new(),
            kept: Vec::new(),
        };
        files.check_borrowed(cx);
        Some(files)
    }

    /// Whether `body` moves on the same files.
    pub fn serve(&self, body: &BodyDef) -> bool {
        body.model.rig() == Some(&self.model) && body.retarget == self.retarget
    }

    pub fn tree(&self) -> &NodeTree {
        &self.tree
    }

    /// Every clip the files hold.
    pub fn clips(&self) -> impl Iterator<Item = &PlayedClip> {
        self.held.values()
    }

    pub fn clip(&self, name: &ClipName) -> Option<&PlayedClip> {
        self.held.get(name)
    }

    /// Has `clip` among those played.
    pub fn play(&mut self, clip: &ClipName) {
        self.played.insert(clip.clone());
    }

    /// The part of the body from `roots` down, as one a clip is kept to. None is the whole body.
    pub fn keep(&mut self, roots: &[JointName]) -> Option<KeptTo> {
        if roots.is_empty() {
            return None;
        }
        let part: BTreeSet<usize> = self.under(roots).collect();
        let known = self.kept.iter().position(|kept| *kept == part);
        Some(KeptTo(known.unwrap_or_else(|| {
            self.kept.push(part);
            self.kept.len() - 1
        })))
    }

    /// Each joint of `roots`, and all under them.
    pub fn under(&self, roots: &[JointName]) -> impl Iterator<Item = usize> {
        let roots: Vec<usize> = roots
            .iter()
            .filter_map(|root| self.tree.named(root.as_str()))
            .collect();
        self.tree
            .joints()
            .filter(move |&joint| roots.iter().any(|&root| self.tree.descends(joint, root)))
    }

    /// Each joint `held` picks that `clip` turns at its first moment, with that turn.
    pub fn opening(&self, clip: &ClipName, held: impl Fn(usize) -> bool) -> Vec<(usize, Quat)> {
        let Some((played, info)) = self.info_of(clip) else {
            return Vec::new();
        };
        let opening = &info.clips[played.animation].opening;
        let held = self.tree.joints().filter(|&joint| held(joint));
        let Some(source) = played.source else {
            return held
                .filter_map(|joint| {
                    let name = &self.tree.nodes[joint].name;
                    opening
                        .iter()
                        .find(|(node, _)| info.tree.nodes[*node].name == *name)
                        .map(|(_, turn)| (joint, *turn))
                })
                .collect();
        };
        let pairs: Vec<(usize, usize)> = joint_pairs(&self.retarget[source])
            .into_iter()
            .filter_map(|(ours, his)| Some((self.tree.named(&ours)?, info.tree.named(&his)?)))
            .collect();
        let mut pose: Vec<Rest> = info.tree.nodes.iter().map(|node| node.rest).collect();
        for (node, turn) in opening {
            pose[*node].rotation = *turn;
        }
        let ours = retarget::retargeted_pose(&self.tree, &info.tree, &pairs, &pose);
        held.filter(|joint| {
            pairs
                .iter()
                .any(|(ours, his)| ours == joint && opening.iter().any(|(node, _)| node == his))
        })
        .map(|joint| (joint, ours[joint].rotation))
        .collect()
    }

    /// Every joint `clip` moves, by its place among ours.
    pub fn moved(&self, clip: &ClipName) -> BTreeSet<usize> {
        let Some((played, info)) = self.info_of(clip) else {
            return BTreeSet::new();
        };
        let targets = info.clips[played.animation].targets.iter();
        let names = targets.map(|&node| info.tree.nodes[node].name.as_str());
        match played.source {
            None => names.filter_map(|name| self.tree.named(name)).collect(),
            Some(source) => {
                let joints = &self.retarget[source].joints;
                names
                    .filter_map(|name| joints.get(&JointName::new(name)))
                    .filter_map(|ours| self.tree.named(ours.as_str()))
                    .collect()
            }
        }
    }

    /// The sets of joints no part a clip is kept to cuts in two, as many as a mask of a body has
    /// bits for beside the joints of no part.
    pub fn splits(&self) -> usize {
        let parts_of = |joint: usize| -> Vec<usize> {
            let kept = self.kept.iter().enumerate();
            kept.filter(|(_, part)| part.contains(&joint))
                .map(|(at, _)| at)
                .collect()
        };
        let split: BTreeSet<Vec<usize>> = self.tree.joints().map(parts_of).collect();
        split.iter().filter(|parts| !parts.is_empty()).count()
    }

    /// The rig, with the clips and the parts the bodies on it were found to play.
    pub fn build(self) -> Arc<BodyRig> {
        let mut held = self.held;
        let clips: Vec<PlayedClip> = self
            .played
            .iter()
            .filter_map(|clip| held.remove(clip))
            .collect();
        Arc::new(BodyRig {
            tree: self.tree,
            index: clips
                .iter()
                .enumerate()
                .map(|(at, played)| (played.name.clone(), at))
                .collect(),
            clips,
            kept: self.kept,
            retarget: self.retarget,
        })
    }

    fn info_of(&self, clip: &ClipName) -> Option<(&PlayedClip, &'i GltfInfo)> {
        let played = self.held.get(clip)?;
        Some((played, self.infos.get(played.file.as_str())?))
    }

    /// Every pair of joints is one of theirs and one of ours.
    fn check_borrowed(&self, cx: &mut RowCheck) {
        for (index, borrowed) in self.retarget.iter().enumerate() {
            let infos: Vec<&Arc<GltfInfo>> = borrowed
                .clips
                .iter()
                .filter_map(|file| self.infos.get(file.as_str()))
                .collect();
            let theirs: BTreeSet<JointName> = infos
                .iter()
                .flat_map(|info| info.tree.joints().map(|at| &info.tree.nodes[at].name))
                .map(JointName::new)
                .collect();
            for (his, ours) in &borrowed.joints {
                let at = format!("/retarget/{index}/joints/{his}");
                if !infos.is_empty() && !theirs.contains(his) {
                    let mut problem = unknown("joint", his.as_str(), &theirs);
                    problem.found = format!("the clips have no joint {his}");
                    cx.problem(at.clone(), problem);
                }
                check_joint(&self.tree, at, ours, cx);
            }
        }
    }
}

/// What is wrong with `name`, which is no `what` of those `known`, with the nearest that is.
pub fn unknown<N: AsRef<str>>(
    what: &str,
    name: &str,
    known: impl IntoIterator<Item = N>,
) -> ContentProblem {
    let known: Vec<String> = known
        .into_iter()
        .map(|known| known.as_ref().to_owned())
        .collect();
    let rule = match what {
        "clip" => "unknown clip",
        "joint" => "unknown joint",
        "piece" => "unknown piece",
        "paint" => "unknown paint",
        "group" => "unknown group",
        "hand" => "unknown hand",
        "slot" => "unknown slot",
        _ => "unknown name",
    };
    let nearest = nearest(&known, name);
    let expected = if known.is_empty() {
        format!("none, since there is no {what} at all")
    } else {
        format!("a {what} there is")
    };
    ContentProblem::new(rule, format!("there is no {what} {name}"), expected).near(nearest)
}

/// Every joint `body` names is one of its model's, and every leg a chain down it.
pub fn check_joints(body: &BodyDef, tree: &NodeTree, cx: &mut RowCheck) {
    for (at, _, play) in body.every_play() {
        let Some(turns) = play.turns() else {
            continue;
        };
        if let Some(only) = &turns.only {
            match only.all() {
                [one] => check_joint(tree, format!("{at}/only"), one, cx),
                several => check_each(tree, &format!("{at}/only"), several, cx),
            }
        }
        for (clip, joints) in &turns.clips_only {
            check_each(tree, &format!("{at}/clips_only/{clip}"), joints, cx);
        }
    }
    for (index, arm) in body.carries.iter().enumerate() {
        check_joint(tree, format!("/carries/{index}/from"), &arm.from, cx);
    }
    for (index, hand) in body.hands.iter().enumerate() {
        let at = format!("/hands/{index}");
        check_joint(tree, format!("{at}/at/joint"), &hand.at.joint, cx);
        if let Some(clasp) = &hand.clasp {
            check_each(tree, &format!("{at}/clasp/fingers"), &clasp.fingers, cx);
        }
    }
    if let Some(chest) = &body.chest {
        check_chest(body, tree, chest, cx);
    }
    if let Some(feet) = &body.feet {
        let mut planted = BTreeSet::new();
        check_legs(tree, "/feet/legs", &feet.legs, &mut planted, cx);
        for (index, more) in feet.more.iter().enumerate() {
            check_legs(
                tree,
                &format!("/feet/more/{index}/legs"),
                &more.legs,
                &mut planted,
                cx,
            );
        }
    }
    for (index, spring) in body.springs.iter().enumerate() {
        check_each(tree, &format!("/springs/{index}/from"), &spring.from, cx);
    }
    for (index, sway) in body.sways.iter().enumerate() {
        check_each(tree, &format!("/sways/{index}/from"), &sway.from, cx);
    }
    if let Some(squash) = &body.squash {
        check_joint(tree, "/squash/joint".to_owned(), &squash.joint, cx);
        for (index, more) in squash.more.iter().enumerate() {
            check_joint(tree, format!("/squash/more/{index}/joint"), &more.joint, cx);
        }
    }
    if let Some(ridden) = &body.ridden {
        check_joint(
            tree,
            "/ridden/seat/joint".to_owned(),
            &ridden.seat.joint,
            cx,
        );
    }
}

/// Every clip `body` names, and every one it marks, is in one of its files, short enough and long
/// enough to play, and moves only joints it can. `base` is the body it is based on.
pub fn check_clips(body: &BodyDef, base: Option<&BodyDef>, files: &RigFiles, cx: &mut RowCheck) {
    let swapped = Swapped::of(&body.swap);
    let twin_of = |clip: &ClipName| {
        let bases = base
            .into_iter()
            .flat_map(BodyDef::clips)
            .map(|(_, own)| own);
        let marked = base.into_iter().flat_map(|base| base.marks.keys());
        bases
            .chain(marked)
            .find(|own| *own != clip && swapped.word(own.as_str()) == clip.0)
    };
    let mut seen = BTreeSet::new();
    for (at, clip) in body.clips() {
        let first = seen.insert(clip);
        let Some(played) = files.clip(clip) else {
            match twin_of(clip) {
                // The words that call for the twin are this body's own, where the clip may be named
                // by the one it is based on alone.
                Some(own) if first => cx.error(
                    "/swap",
                    "missing twin",
                    format!("the twin {clip} of {own} is missing"),
                    "a clip of that name in the body's files, or another clip played instead",
                ),
                Some(_) => {}
                None => {
                    let known = files.clips().map(|clip| &clip.name);
                    cx.problem(at, unknown("clip", clip.as_str(), known));
                }
            }
            continue;
        };
        if !first {
            continue;
        }
        let length = played.length.millis();
        if length < MIN_CLIP || length > MAX_CLIP {
            cx.error(
                at.clone(),
                "clip length",
                format!("{clip} runs {:.0} ms", length.0),
                "a clip that runs 100 ms to 60 s",
            );
        }
        if played.source.is_none()
            && let Some(stray) = stray_of(files, played)
        {
            cx.error(
                at,
                "moves no joint",
                format!("{clip} moves {stray}, which draws a mesh"),
                "a clip that moves only joints of the model",
            );
        }
    }
    for (clip, marks) in &body.marks {
        let at = format!("/marks/{clip}");
        let Some(played) = files.clip(clip) else {
            if twin_of(clip).is_none() {
                let known = files.clips().map(|clip| &clip.name);
                cx.problem(at, unknown("clip", clip.as_str(), known));
            }
            continue;
        };
        let length = played.length.millis();
        let steps = marks.steps.iter().enumerate();
        let sounds = marks.sounds.iter().enumerate();
        let moments = marks
            .hit
            .map(|hit| ("hit".to_owned(), "the hit", hit))
            .into_iter()
            .chain(steps.map(|(index, step)| (format!("steps/{index}"), "a footstep", *step)))
            .chain(sounds.filter_map(|(index, sound)| {
                Some((format!("sounds/{index}/at"), "a sound", sound.at?))
            }));
        for (field, what, moment) in moments.filter(|(.., moment)| *moment > length) {
            cx.error(
                format!("{at}/{field}"),
                "mark past the clip",
                format!(
                    "{what} is at {:.0} ms, and {clip} ends at {:.0} ms",
                    moment.0, length.0
                ),
                "a moment within the clip",
            );
        }
    }
}

/// Each joint of ours one of those `borrowed` is made on moves, with that joint of theirs, by name.
pub fn joint_pairs(borrowed: &BorrowedClips) -> Vec<(String, String)> {
    borrowed
        .joints
        .iter()
        .map(|(his, ours)| (ours.0.clone(), his.0.clone()))
        .collect()
}

/// Every joint a model holds. One hanging under a mesh hangs under nothing, where it stands.
pub fn read_joints(info: &GltfInfo) -> NodeTree {
    let tree = &info.tree;
    let worlds = tree.worlds();
    let joints: Vec<usize> = tree.joints().collect();
    let place = |node: usize| joints.iter().position(|&joint| joint == node);
    let nodes = joints
        .iter()
        .map(|&joint| {
            let node = &tree.nodes[joint];
            let rest = match node.parent {
                Some(parent) if tree.nodes[parent].mesh => {
                    let (scale, rotation, translation) =
                        worlds[joint].to_scale_rotation_translation();
                    Rest {
                        translation,
                        rotation,
                        scale,
                    }
                }
                _ => node.rest,
            };
            TreeNode {
                name: node.name.clone(),
                parent: node.parent.and_then(place),
                rest,
                mesh: false,
            }
        })
        .collect();
    NodeTree { nodes }
}

fn check_rig(tree: &NodeTree, cx: &mut RowCheck) {
    if tree.nodes.is_empty() {
        cx.error(
            "",
            "no joints",
            "the model has no joint",
            "a model with joints to move",
        );
        return;
    }
    let tops: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.parent.is_none())
        .map(|node| node.name.as_str())
        .collect();
    if tops.len() > 1 {
        cx.error(
            "",
            "several tops",
            format!("{} have no parent", tops.join(", ")),
            "one top joint carrying the body, with every other joint under it",
        );
    }
    let mut names = BTreeSet::new();
    for node in &tree.nodes {
        if !names.insert(&node.name) {
            cx.error(
                "",
                "joint twice",
                format!("two joints are called {}", node.name),
                "a name of its own for each joint",
            );
        }
    }
    if tree.nodes.len() > MAX_JOINTS {
        cx.error(
            "",
            "too many joints",
            format!("this model has {} joints", tree.nodes.len()),
            format!("at most {MAX_JOINTS}"),
        );
    }
}

fn check_joint(tree: &NodeTree, at: String, joint: &JointName, cx: &mut RowCheck) {
    if tree.named(joint.as_str()).is_none() {
        let known = tree.nodes.iter().map(|node| &node.name);
        let mut problem = unknown("joint", joint.as_str(), known);
        problem.found = format!("the model has no joint {joint}");
        cx.problem(at, problem);
    }
}

fn check_each(tree: &NodeTree, at: &str, joints: &[JointName], cx: &mut RowCheck) {
    for (index, joint) in joints.iter().enumerate() {
        check_joint(tree, format!("{at}/{index}"), joint, cx);
    }
}

/// The upper arm of a hand lies under the chest what it holds is kept off.
fn check_chest(body: &BodyDef, tree: &NodeTree, chest: &JointName, cx: &mut RowCheck) {
    let Some(above) = tree.named(chest.as_str()) else {
        check_joint(tree, "/chest".to_owned(), chest, cx);
        return;
    };
    for hand in &body.hands {
        let upper = tree
            .named(hand.at.joint.as_str())
            .and_then(|held| tree.nodes[held].parent)
            .and_then(|forearm| tree.nodes[forearm].parent);
        if !upper.is_some_and(|upper| upper != above && tree.descends(upper, above)) {
            cx.error(
                "/chest",
                "chest not above the arm",
                format!("the upper arm of {} is not under {chest}", hand.name),
                "a joint every hand's upper arm lies under",
            );
            return;
        }
    }
}

fn check_legs<'l>(
    tree: &NodeTree,
    at: &str,
    legs: &'l [Vec<JointName>],
    planted: &mut BTreeSet<&'l JointName>,
    cx: &mut RowCheck,
) {
    for (index, leg) in legs.iter().enumerate() {
        let at = format!("{at}/{index}");
        check_each(tree, &at, leg, cx);
        let joints: Option<Vec<usize>> = leg.iter().map(|name| tree.named(name.as_str())).collect();
        let Some(joints) = joints else {
            continue;
        };
        let chained = |pair: &[usize]| pair[0] != pair[1] && tree.descends(pair[1], pair[0]);
        if !joints.windows(2).all(chained) {
            cx.error(
                at.clone(),
                "not a chain",
                format!(
                    "leg {} isn't a chain of joints from the hip down",
                    index + 1
                ),
                "each joint of a leg beneath the one before",
            );
        }
        for (place, joint) in leg.iter().enumerate() {
            if !planted.insert(joint) {
                cx.error(
                    format!("{at}/{place}"),
                    "driven twice",
                    format!("{joint} is in two legs"),
                    "each joint in one leg",
                );
            }
        }
    }
}

/// A thing `played` moves that is no joint, where it moves one.
fn stray_of<'i>(files: &RigFiles<'i>, played: &PlayedClip) -> Option<&'i str> {
    let info = files.infos.get(played.file.as_str())?;
    let clip: &GltfClip = &info.clips[played.animation];
    let mut targets = clip.targets.iter();
    let stray = targets.find(|&&node| info.tree.nodes[node].mesh)?;
    Some(info.tree.nodes[*stray].name.as_str())
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
