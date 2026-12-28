//! Copies of a saved group name its things by the names its file gives them, so a change of those
//! names is a change of every copy that says something of a thing so named.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use engine::core::content::{ContentFile, FolderReader, Said, table_of};
use engine::systems::area::AreaModule;
use engine::systems::area::group::{GroupCopy, GroupDef, OwnOfCopy};
use engine::systems::area::scene::SceneNode;

use super::nodes;
use crate::doc::ops::{NodeMove, follow_through};
use crate::doc::{SceneEdit, node_at, path_of};
use crate::project::{ContentEdit, Project, scene_kept_in};

/// The names a change to a saved group took from its things, each with the name the thing has
/// after it: none where it is gone or goes by no name.
#[derive(Default)]
pub(super) struct Renamed(HashMap<String, Option<String>>);

impl Renamed {
    /// What `moves` and the renames made with them did to the names of `before`, which came to
    /// `after`.
    pub(super) fn between(
        before: &[SceneNode],
        after: &[SceneNode],
        moves: &[NodeMove],
    ) -> Renamed {
        let mut renamed = HashMap::new();
        nodes::walk(before, &mut |pointer, node| {
            let Some(name) = node.name() else {
                return;
            };
            let now = path_of(pointer)
                .and_then(|path| follow_through(moves, &path))
                .and_then(|path| node_at(after, &path)?.name());
            if now != Some(name) {
                renamed.insert(name.to_owned(), now.map(str::to_owned));
            }
        });
        if !renamed.is_empty() {
            nodes::walk(after, &mut |_, node| {
                if let Some(name) = node.name() {
                    renamed.remove(name);
                }
            });
        }
        Renamed(renamed)
    }

    /// Has every copy of `group`, wherever one stands but in `except`, say what it says of its
    /// things by their names after the change, as part of `edit`.
    pub(super) fn follow(
        &self,
        edit: &mut ContentEdit,
        project: &Project,
        group: &str,
        except: Option<&str>,
    ) -> Result<(), String> {
        if self.0.is_empty() {
            return Ok(());
        }
        let mut bundles = holding_copies(project, group);
        bundles.retain(|bundle| bundle != group && Some(bundle.as_str()) != except);
        for bundle in bundles {
            let Some(read) = nodes::bundle_in(project, &bundle) else {
                continue;
            };
            read.write_in(edit, &project.reader(), &bundle, |scene| {
                self.follow_in(scene, project, group);
            })?;
        }
        Ok(())
    }

    /// `follow` for the copies of one scene.
    pub(super) fn follow_in(&self, scene: &mut SceneEdit, project: &Project, group: &str) {
        if self.0.is_empty() {
            return;
        }
        let reader = project.reader();
        let mut followed = Vec::new();
        nodes::walk(scene.nodes(), &mut |pointer, node| {
            if let Some(copy) = nodes::copy_of(node).filter(|copy| !copy.own.is_empty()) {
                let own = self.followed(project, &reader, group, copy, &copy.own);
                if own != copy.own {
                    followed.push((pointer.to_owned(), own));
                }
            }
        });
        for (pointer, own) in followed {
            if let Some(AreaModule::Group(copy)) = scene.module_mut(&pointer) {
                copy.own = own;
            }
        }
    }

    /// `own`, said of the things of `copy`, by their names after the change.
    fn followed(
        &self,
        project: &Project,
        reader: &FolderReader,
        group: &str,
        copy: &GroupCopy,
        own: &BTreeMap<String, Said>,
    ) -> BTreeMap<String, Said> {
        let Some(based_on) = reader.path_of(copy.based_on) else {
            return own.clone();
        };
        let nested: HashMap<String, GroupCopy> = match project.read::<GroupDef>(based_on) {
            Ok(def) => nodes::modules(&def.children)
                .into_iter()
                .filter_map(|part| match part.module {
                    AreaModule::Group(nested) => Some((nested.name.clone()?, nested)),
                    _ => None,
                })
                .collect(),
            Err(_) => HashMap::new(),
        };
        own.iter()
            .filter_map(|(name, said)| {
                let now = match self.0.get(name).filter(|_| based_on == group) {
                    Some(now) => now.clone()?,
                    None => name.clone(),
                };
                let inner = nested.get(name).zip(said.differs());
                let said = match inner
                    .and_then(|(copy, fields)| Some((copy, OwnOfCopy::read(fields).ok()?)))
                {
                    Some((copy, mut inner)) if !inner.own.is_empty() => {
                        inner.own = self.followed(project, reader, group, copy, &inner.own);
                        inner.said()?
                    }
                    _ => said.clone(),
                };
                Some((now, said))
            })
            .collect()
    }
}

/// The areas and saved groups a copy of `group` stands in, be it within a copy of another group.
fn holding_copies(project: &Project, group: &str) -> BTreeSet<String> {
    let usages = project.usages_now();
    let mut holding = BTreeSet::new();
    let mut groups = vec![group.to_owned()];
    while let Some(group) = groups.pop() {
        let copied_in = usages.of_content(&group).files().filter_map(scene_kept_in);
        for bundle in copied_in {
            let is_group = table_of(bundle) == Some(GroupDef::TABLE);
            if holding.insert(bundle.to_owned()) && is_group {
                groups.push(bundle.to_owned());
            }
        }
    }
    holding
}
