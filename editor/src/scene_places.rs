//! The places in scenes the editor keeps for its user (what is selected, hidden and open, what was
//! typed or asked for): each goes along with its node, whatever changes the scene.

use std::collections::{BTreeSet, HashMap};

use crate::app::Editor;
use crate::doc::{path_of, pointer_of};
use crate::forms::node_and_field;
use crate::modal::{ModalDialog, PickRowThen};
use crate::project::scene_files::scene_file;
use crate::project::{NodesSince, Project, RowSelection, SceneVersion, file_pointer};
use crate::tabs::EditorPage;
use crate::views::area::view_key;

/// Which versions of the scenes the places kept in them are of.
#[derive(Default)]
pub(crate) struct ScenePlaces {
    kept: HashMap<String, KeptPlaces>,
    selection: Option<(String, SceneVersion)>,
}

struct KeptPlaces {
    version: SceneVersion,
    /// The rows hidden and the folders open that went with their nodes, which come back with them.
    hidden: Vec<GoneRow>,
    open: Vec<GoneRow>,
}

/// A row whose node is gone, where it stood in the last version of the scene that had it.
struct GoneRow {
    row: String,
    version: SceneVersion,
}

impl ScenePlaces {
    /// Forgets the rows of `bundle`'s scene hidden as their nodes went.
    pub fn shows_everything(&mut self, bundle: &str) {
        if let Some(kept) = self.kept.get_mut(bundle) {
            kept.hidden.clear();
        }
    }
}

impl Editor {
    /// Has every place kept in a scene follow its node to where the files now have it. What is kept of
    /// a scene that isn't told of yet waits until it is.
    pub(crate) fn follow_scenes(&mut self) {
        let Some(project) = &mut self.project else {
            return;
        };
        let mut places = std::mem::take(&mut project.scene_places);
        self.follow_kept(&mut places);
        self.follow_selection(&mut places);
        if let Some(project) = &mut self.project {
            project.scene_places = places;
        }
    }

    /// Has what is kept of each scene stay with it where `moved` says its file went, which leaves every
    /// node of it at its place.
    pub(crate) fn move_scenes(&mut self, moved: &dyn Fn(&str) -> Option<String>) {
        if let Some(project) = &mut self.project {
            let places = &mut project.scene_places;
            let kept = std::mem::take(&mut places.kept).into_iter();
            places.kept = kept
                .map(|(bundle, kept)| (moved(&bundle).unwrap_or(bundle), kept))
                .collect();
            if let Some((bundle, _)) = &mut places.selection
                && let Some(now) = moved(bundle)
            {
                *bundle = now;
            }
        }
        let scenes = self.remembered().map_or_else(Vec::new, |game| {
            let kept = game.scene_rows.keys().chain(game.scene_trees.keys());
            kept.filter_map(|bundle| Some((bundle.clone(), moved(bundle)?)))
                .collect()
        });
        if scenes.is_empty() {
            return;
        }
        self.remember(|game| {
            for (was, now) in scenes {
                if let Some(rows) = game.scene_rows.remove(&was) {
                    game.scene_rows.insert(now.clone(), rows);
                }
                if let Some(tree) = game.scene_trees.remove(&was) {
                    game.scene_trees.insert(now, tree);
                }
            }
        });
        self.follow_scenes();
    }

    /// Selects `selection`, whose parts stood where it says in the version `version` of their scene,
    /// or in the one the files hold for none.
    pub(crate) fn select_as_of(&mut self, selection: RowSelection, version: Option<SceneVersion>) {
        self.selection = selection;
        let bundle = self.selection.scene().map(str::to_owned);
        if let Some(project) = &mut self.project {
            project.scene_places.selection = bundle.zip(version);
        }
        self.follow_scenes();
    }

    /// What `selection`, whose parts stood where it says in the version `version` of their scene, is
    /// in the one the files hold: no part of a scene that isn't told of yet.
    pub(crate) fn selected_now(
        &self,
        mut selection: RowSelection,
        version: Option<SceneVersion>,
    ) -> RowSelection {
        let scene = selection.scene().map(str::to_owned);
        if let Some(((project, bundle), was)) = self.project.as_ref().zip(scene).zip(version) {
            let since = project.nodes_since(&bundle, was);
            if waits(project, &bundle, &since) {
                selection.parts.clear();
            }
            selection.parts = followed(&since, &selection.parts);
        }
        selection
    }

    /// The version of its scene the parts selected are of.
    pub(crate) fn selected_in(&self) -> Option<SceneVersion> {
        let (project, bundle) = (self.project.as_ref()?, self.selection.scene()?);
        let of = project.scene_places.selection.as_ref();
        let of = of.filter(|(of, _)| of == bundle);
        of.map_or_else(|| project.files.scene_version(bundle), |(_, at)| Some(*at))
    }

    fn follow_selection(&mut self, places: &mut ScenePlaces) {
        let Some((project, bundle)) = self.project.as_ref().zip(self.selection.scene()) else {
            places.selection = None;
            return;
        };
        let Some(now) = project.files.scene_version(bundle) else {
            return;
        };
        let was = places.selection.take_if(|(of, _)| of == bundle);
        let bundle = bundle.to_owned();
        if let Some((_, was)) = was
            && was != now
        {
            let since = project.nodes_since(&bundle, was);
            if waits(project, &bundle, &since) {
                places.selection = Some((bundle, was));
                return;
            }
            self.selection.parts = followed(&since, &self.selection.parts);
        }
        places.selection = Some((bundle, now));
    }

    fn follow_kept(&mut self, places: &mut ScenePlaces) {
        self.keep_places(places);
        for (bundle, kept) in &mut places.kept {
            let Some(project) = &self.project else {
                return;
            };
            let Some(now) = project.files.scene_version(bundle) else {
                continue;
            };
            if kept.version == now {
                continue;
            }
            let since = project.nodes_since(bundle, kept.version);
            if waits(project, bundle, &since) {
                continue;
            }
            self.follow_rows(bundle, kept, &since);
            self.follow_shown(bundle, &since);
            kept.version = now;
        }
    }

    /// Notes the version of every scene places are kept in and none of which is noted.
    fn keep_places(&self, places: &mut ScenePlaces) {
        let Some((project, game)) = self.project.as_ref().zip(self.remembered()) else {
            return;
        };
        let rows = game.scene_rows.keys().chain(game.scene_trees.keys());
        let open = self.tabs.pages().filter_map(EditorPage::scene);
        for bundle in rows.map(String::as_str).chain(open) {
            if places.kept.contains_key(bundle) {
                continue;
            }
            if let Some(version) = project.files.scene_version(bundle) {
                let kept = KeptPlaces {
                    version,
                    hidden: Vec::new(),
                    open: Vec::new(),
                };
                places.kept.insert(bundle.to_owned(), kept);
            }
        }
    }

    /// Has the rows hidden and the folders open in the scene list go with their nodes.
    fn follow_rows(&mut self, bundle: &str, kept: &mut KeptPlaces, since: &NodesSince) {
        let Some((project, game)) = self.project.as_ref().zip(self.remembered()) else {
            return;
        };
        let follow_all = |rows: Option<&BTreeSet<String>>, gone: &mut Vec<GoneRow>| {
            let mut now = BTreeSet::new();
            for back in std::mem::take(gone) {
                match project.nodes_since(bundle, back.version) {
                    NodesSince::Unknown => gone.push(back),
                    since => match follow(&since, &back.row) {
                        Some(row) => drop(now.insert(row)),
                        None => gone.push(back),
                    },
                }
            }
            for row in rows.into_iter().flatten() {
                match follow(since, row) {
                    Some(row) => drop(now.insert(row)),
                    None => gone.push(GoneRow {
                        row: row.clone(),
                        version: kept.version,
                    }),
                }
            }
            now
        };
        let rows = game.scene_rows.get(bundle).map(|rows| &rows.hidden);
        let folders = game.scene_trees.get(bundle).map(|tree| &tree.open);
        let hidden = follow_all(rows, &mut kept.hidden);
        let open = follow_all(folders, &mut kept.open);
        let stay = |were: Option<&BTreeSet<String>>, now: &BTreeSet<String>| {
            were.map_or(now.is_empty(), |were| were == now)
        };
        if stay(rows, &hidden) && stay(folders, &open) {
            return;
        }
        self.remember(|game| {
            if hidden.is_empty() {
                game.scene_rows.remove(bundle);
            } else {
                game.scene_rows.entry(bundle.to_owned()).or_default().hidden = hidden;
            }
            if open.is_empty() {
                game.scene_trees.remove(bundle);
            } else {
                game.scene_trees.entry(bundle.to_owned()).or_default().open = open;
            }
        });
    }

    /// Has what the page of `bundle` and what is asked about it keep of its nodes go with them.
    fn follow_shown(&mut self, bundle: &str, since: &NodesSince) {
        let front = self.tabs.in_front().and_then(EditorPage::scene);
        if front == Some(bundle) {
            self.form.follow_nodes(bundle, since);
        }
        if let Some(view) = self.views.area.views.get_mut(&view_key(bundle)) {
            view.scene.follow(&|row| follow(since, row));
        }
        if let Some(pick) = &mut self.pick
            && pick.file == scene_file(bundle)
        {
            match follow_place(bundle, since, &pick.pointer) {
                Some(pointer) => pick.pointer = pointer,
                None => self.pick = None,
            }
        }
        self.dialogs.retain_mut(|dialog| {
            let ModalDialog::PickRow(asks) = dialog else {
                return true;
            };
            let PickRowThen::MoveNodes {
                bundle: of,
                ids,
                folders,
            } = &mut asks.then
            else {
                return true;
            };
            if of != bundle {
                return true;
            }
            *ids = ids.iter().filter_map(|id| follow(since, id)).collect();
            folders.retain_mut(|(_, folder)| match follow(since, folder) {
                Some(now) => {
                    *folder = now;
                    true
                }
                None => folder.is_empty(),
            });
            asks.options = folders.iter().map(|(label, _)| label.clone()).collect();
            !ids.is_empty()
        });
    }
}

/// Whether what is kept of `bundle`'s scene is to wait to be told where its nodes went: a scene
/// nothing leads to from where it was, as one moved to another file, is never told of.
fn waits(project: &Project, bundle: &str, since: &NodesSince) -> bool {
    matches!(since, NodesSince::Unknown) && project.matches_nodes(bundle)
}

/// Where `rows` of the scene list stand now, without those that are gone.
fn followed(since: &NodesSince, rows: &[String]) -> Vec<String> {
    (rows.iter()).filter_map(|row| follow(since, row)).collect()
}

/// The row of the scene list `row` is now: a node by its pointer, or one of the rows told by a node's.
/// The rows of the ground are of no node.
fn follow(since: &NodesSince, row: &str) -> Option<String> {
    let (pointer, told_by) = row.split_at(row.find('#').unwrap_or(row.len()));
    if pointer.is_empty() {
        return Some(row.to_owned());
    }
    let now = pointer_of(&since.follow(&path_of(pointer)?)?);
    Some(format!("{now}{told_by}"))
}

/// Where the value at `place` of the scene file of `bundle` stands now.
fn follow_place(bundle: &str, since: &NodesSince, place: &str) -> Option<String> {
    let within = file_pointer(bundle, "");
    let (node, field) = node_and_field(place.strip_prefix(&within)?)?;
    let node = pointer_of(&since.follow(&node)?);
    Some(format!("{within}{node}{field}"))
}
