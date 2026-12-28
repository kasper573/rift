//! A node of a scene held on to from frame to frame, while anything may change the scene under it.

use super::{path_of, pointer_of};
use crate::forms::node_and_field;
use crate::project::scene_files::scene_kept_in;
use crate::project::{NodesSince, Project, SceneVersion, file_pointer};

/// A node of a scene, by where it stood in one version of it: where it stands in another has to be
/// asked, as every edit may move it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldNode {
    bundle: String,
    node: String,
    version: SceneVersion,
}

/// Why a node held on to stands nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unplaced {
    /// The scene holds it no more.
    Gone,
    /// It isn't told yet: until it is, nothing may be done with the node.
    Untold,
}

impl HeldNode {
    /// The node at `node` of the scene of `bundle` in its version `version`.
    pub fn new(bundle: &str, node: impl Into<String>, version: SceneVersion) -> HeldNode {
        HeldNode {
            bundle: bundle.to_owned(),
            node: node.into(),
            version,
        }
    }

    /// The area or the saved group whose scene it is of.
    pub fn bundle(&self) -> &str {
        &self.bundle
    }

    /// The version of its scene it stood in where it is known to.
    pub fn version(&self) -> SceneVersion {
        self.version
    }

    /// Where it stands in the version `version` of its scene.
    pub fn place(&self, project: &Project, version: SceneVersion) -> Result<String, Unplaced> {
        if version == self.version {
            return Ok(self.node.clone());
        }
        match project.nodes_between(self.version, version) {
            NodesSince::Same => Ok(self.node.clone()),
            NodesSince::Unknown if project.matches_nodes(&self.bundle) => Err(Unplaced::Untold),
            NodesSince::Unknown => Err(Unplaced::Gone),
            since => {
                let stood = path_of(&self.node).ok_or(Unplaced::Gone)?;
                let stands = since.follow(&stood).ok_or(Unplaced::Gone)?;
                Ok(pointer_of(&stands))
            }
        }
    }

    /// Whether it stands in the version `version` of its scene, stating what it did.
    pub fn is_unchanged(&self, project: &Project, version: SceneVersion) -> bool {
        match project.nodes_between(self.version, version) {
            NodesSince::Same => true,
            NodesSince::Unknown => false,
            NodesSince::Changed(steps) => path_of(&self.node).is_some_and(|mut path| {
                steps.iter().all(|step| match step.follow(&path) {
                    Some(now) => {
                        path = now;
                        !step.changed().contains(&path)
                    }
                    None => false,
                })
            }),
        }
    }

    /// Goes on from the version `version`, where it stands in that.
    pub fn follow(&mut self, project: &Project, version: SceneVersion) -> Result<(), Unplaced> {
        if version != self.version {
            (self.node, self.version) = (self.place(project, version)?, version);
        }
        Ok(())
    }
}

/// A value in a file held on to from frame to frame, by where it stood: one a node of a scene states
/// goes with that node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeldValue {
    file: String,
    at: ValueAt,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ValueAt {
    File(String),
    Node(HeldNode, String),
}

impl HeldValue {
    /// What stands at `pointer` of `file` as the files hold it.
    pub fn new(project: &Project, file: &str, pointer: &str) -> HeldValue {
        let in_scene = || {
            let bundle = scene_kept_in(file)?;
            let version = project.files.scene_version(bundle)?;
            let (node, field) = node_and_field(pointer.strip_prefix(&file_pointer(bundle, ""))?)?;
            let node = HeldNode::new(bundle, pointer_of(&node), version);
            Some(ValueAt::Node(node, field.to_owned()))
        };
        HeldValue {
            file: file.to_owned(),
            at: in_scene().unwrap_or_else(|| ValueAt::File(pointer.to_owned())),
        }
    }

    pub fn file(&self) -> &str {
        &self.file
    }

    /// The node that states it: none where it is no node's.
    pub fn node(&self) -> Option<&HeldNode> {
        match &self.at {
            ValueAt::File(_) => None,
            ValueAt::Node(node, _) => Some(node),
        }
    }

    /// Where it stands in its file as the files hold it.
    pub fn place(&self, project: &Project) -> Result<String, Unplaced> {
        match &self.at {
            ValueAt::File(pointer) => Ok(pointer.clone()),
            ValueAt::Node(node, field) => {
                let version = project.files.scene_version(&node.bundle);
                let node_now = node.place(project, version.ok_or(Unplaced::Gone)?)?;
                Ok(format!("{}{field}", file_pointer(&node.bundle, &node_now)))
            }
        }
    }

    /// Goes on from where it stands in the files as they are.
    pub fn follow(&mut self, project: &Project) -> Result<(), Unplaced> {
        let ValueAt::Node(node, _) = &mut self.at else {
            return Ok(());
        };
        let version = project.files.scene_version(&node.bundle);
        node.follow(project, version.ok_or(Unplaced::Gone)?)
    }
}

/// One of a list that something of a scene holds, by its place there. What the list holds has no
/// name, so it is taken for the one picked for as long as there are as many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeldPlace {
    place: usize,
    among: Option<usize>,
}

impl HeldPlace {
    pub fn new(place: usize) -> HeldPlace {
        HeldPlace { place, among: None }
    }

    pub fn place(self) -> usize {
        self.place
    }

    /// Takes in that the list holds `now`: whether the one picked is still among them.
    pub fn stays(&mut self, now: usize) -> bool {
        self.among.replace(now).is_none_or(|before| before == now) && self.place < now
    }
}
