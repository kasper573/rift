//! What the scene as its files read holds over the scene the game has loaded: what was laid a
//! moment ago stands on the stage from its own file, for as long as the picture is still of the
//! game without it.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use engine::core::content::{Content, ContentScope, FolderReader, rescoped};
use engine::core::math::Rect;
use engine::core::units::Meters;
use engine::systems::area::group::{GroupCopy, GroupDef, standing_alone};
use engine::systems::area::{AreaDef, AreaModule, InHand, Picture, Pictured, SceneNode};

use super::nodes::{self, SceneModule};
use super::{in_hand, reuse};
use crate::project::Project;

#[derive(Default)]
pub(super) struct SinceLoaded {
    /// The saved groups the game has yet to load with, by the paths of their files.
    groups: BTreeSet<String>,
    /// What was laid, the things a copy brings each by itself, named as the game loaded names
    /// its files.
    laid: Vec<AreaModule>,
    /// What each copy covers on the map, by where it is written.
    copies: Vec<(String, Rect<Meters>)>,
    stands: OnceLock<InHand>,
}

impl SinceLoaded {
    pub fn of(
        project: &Project,
        content: &Content,
        pictured: Pictured,
        (reader, now): (&FolderReader, &[SceneNode]),
    ) -> SinceLoaded {
        let was: &[SceneNode] = match pictured {
            Pictured::Area(id) => {
                (content.table::<AreaDef>().get(id)).map_or(&[], |def| &def.scene)
            }
            Pictured::Group(id) => {
                (content.table::<GroupDef>().get(id)).map_or(&[], |def| &def.children)
            }
            _ => return SinceLoaded::default(),
        };
        let mut found = Vec::new();
        compare(was, now, "", &mut found);
        let mut parts = Vec::new();
        let mut copies = Vec::new();
        for laid in found {
            if let AreaModule::Group(copy) = laid.module {
                let covers = covered_by(content, reader, copy);
                copies.extend(covers.map(|covers| (laid.pointer, covers)));
            }
            if laid.anew {
                take_apart(reader, laid.module, DEEPEST, &mut parts);
            }
        }
        let to = ContentScope::of(content);
        let is_new = |path: &&String| {
            content.by_path::<GroupDef>(path).is_none()
                && !project.stands_as_loaded(path)
                && project.read::<GroupDef>(path).is_ok()
        };
        SinceLoaded {
            groups: (reader.paths_of::<GroupDef>().iter())
                .filter(is_new)
                .cloned()
                .collect(),
            laid: (parts.iter())
                .filter_map(|part| rescoped(part, reader.scope(), &to).ok())
                .collect(),
            copies,
            stands: OnceLock::new(),
        }
    }

    /// Whether the file at `path` is a saved group that reads, which the game has yet to load
    /// with.
    pub fn holds_group(&self, path: &str) -> bool {
        self.groups.contains(path)
    }

    pub fn copies(&self) -> &[(String, Rect<Meters>)] {
        &self.copies
    }

    /// What was laid, but for what comes and goes with the sky, which only the game loaded with
    /// it tells.
    pub fn laid(&self) -> impl Iterator<Item = &AreaModule> {
        self.laid.iter().filter(|module| match module {
            AreaModule::Thing(thing) => thing.when.is_none(),
            AreaModule::Life(life) => life.when.is_none(),
            _ => true,
        })
    }

    /// What stands of it on the ground of `picture`: what is built, the things and who lives in
    /// an outline.
    pub fn stands(&self, content: &Content, picture: &Picture) -> &InHand {
        self.stands.get_or_init(|| {
            let built: Vec<SceneNode> = (self.laid())
                .filter(|module| in_hand::is_built_or_stocked(module))
                .cloned()
                .map(SceneNode::module)
                .collect();
            let mut stands = if built.is_empty() {
                InHand::default()
            } else {
                (picture.area).in_hand(content, &picture.placed, &built)
            };
            stands
                .props
                .extend(self.laid().filter_map(|module| match module {
                    AreaModule::Thing(thing) => thing.placed(),
                    _ => None,
                }));
            stands
        })
    }
}

/// A module of the scene the game loaded doesn't show as it reads now: `anew` where nothing was
/// written there, else a copy that took the place of what it holds.
struct Laid<'n> {
    pointer: String,
    module: &'n AreaModule,
    anew: bool,
}

/// Finds what `now`, written at `at`, holds past the end of what `was` loaded there: what is laid
/// goes to the end of the scene or of a group.
fn compare<'n>(was: &[SceneNode], now: &'n [SceneNode], at: &str, found: &mut Vec<Laid<'n>>) {
    let is_copy = |module: &AreaModule| matches!(module, AreaModule::Group(_));
    for (index, node) in now.iter().enumerate() {
        let pointer = || format!("{at}/{index}");
        let stood = was.get(index);
        match (stood, node) {
            (None, SceneNode::Module(module)) => found.push(Laid {
                pointer: pointer(),
                module,
                anew: true,
            }),
            (Some(stood), SceneNode::Module(module))
                if is_copy(module) && !stood.as_module().is_some_and(is_copy) =>
            {
                found.push(Laid {
                    pointer: pointer(),
                    module,
                    anew: false,
                });
            }
            (None | Some(SceneNode::Group(_)), SceneNode::Group(group)) => {
                let held = stood.map_or(&[][..], SceneNode::children);
                compare(
                    held,
                    &group.children,
                    &format!("{}/children", pointer()),
                    found,
                );
            }
            _ => {}
        }
    }
}

/// How deep copies hold copies at the most, which a group the game has yet to check may pass.
const DEEPEST: usize = 8;

/// Puts `module` among `parts`, a copy as the things it brings.
fn take_apart(
    reader: &FolderReader,
    module: &AreaModule,
    deep: usize,
    parts: &mut Vec<AreaModule>,
) {
    let AreaModule::Group(copy) = module else {
        parts.push(module.clone());
        return;
    };
    let brought = if deep > 0 {
        parts_of(reader, copy)
    } else {
        None
    };
    for part in brought.into_iter().flatten() {
        take_apart(reader, &part.module, deep - 1, parts);
    }
}

/// The parts of `copy` as they stand, by the file of its group as `reader` reads it.
pub(super) fn parts_of(reader: &FolderReader, copy: &GroupCopy) -> Option<Vec<SceneModule>> {
    let group = reader
        .read::<GroupDef>(reader.path_of(copy.based_on)?)
        .ok()?;
    let stood = standing_alone(reader.scope(), &group, copy).ok()?;
    Some(nodes::modules(&stood.children))
}

/// What `copy` covers, by its group's file.
fn covered_by(content: &Content, reader: &FolderReader, copy: &GroupCopy) -> Option<Rect<Meters>> {
    let parts: Vec<SceneNode> = (parts_of(reader, copy)?.into_iter())
        .map(|part| SceneNode::module(part.module))
        .collect();
    reuse::covered(content, reader, &parts)
}
