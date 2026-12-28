//! The places in scenes the editor keeps for its user (what is selected, hidden and open, what was
//! typed or asked for): each goes along with its node, whatever changes the scene.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Deref;

use engine::core::jobs::Handoff;
use engine::core::work::WorkTask;
use engine::systems::area::AreaModule;

use crate::app::Editor;
use crate::doc::ops::NodePath;
use crate::doc::{HeldNode, NodeTold, Unplaced, node_at, path_of, pointer_of};
use crate::forms::node_and_field;
use crate::modal::{ModalDialog, PickRowThen};
use crate::project::history::PickedPiece;
use crate::project::scene_files::scene_file;
use crate::project::{
    NodesFound, NodesSince, Project, RowSelection, SceneFrom, SceneVersion, file_pointer,
};
use crate::tabs::EditorPage;
use crate::views::area::view_key;

/// What the user is told of a node asked for that the files lack.
pub(crate) const NOT_THERE: &str = "It isn't there any more";

/// Which versions of the scenes the places kept in them are of.
#[derive(Default)]
pub(crate) struct ScenePlaces {
    kept: HashMap<String, KeptPlaces>,
    /// The scenes whose rows remembered from before the game opened are being found among their nodes,
    /// or that don't read in the version these were last looked for in.
    finding: HashMap<String, Finding>,
    /// What was asked of nodes that are still to be told where they went, in the order it was asked.
    asked: Vec<AskedOfNodes>,
}

struct AskedOfNodes {
    bundle: String,
    version: SceneVersion,
    act: Box<dyn FnOnce(&mut Editor) + Send + Sync>,
}

/// What the user has selected. Only an [`Editor`] changes it, so that no part of it is taken for one
/// of another version of its scene.
#[derive(Clone, Debug, Default)]
pub struct Selected(RowSelection);

impl Deref for Selected {
    type Target = RowSelection;

    fn deref(&self) -> &RowSelection {
        &self.0
    }
}

enum Finding {
    UnderWay(WorkTask<NodesFound>),
    Missed(SceneVersion),
}

struct KeptPlaces {
    version: SceneVersion,
    /// The rows hidden and the folders open that went with their nodes, which come back with them.
    hidden: Vec<GoneRow>,
    open: Vec<GoneRow>,
}

/// What the nodes of a scene are told by, each by its place.
type NodesTold = BTreeMap<String, NodeTold>;

/// The nodes of a scene that rows are kept of, to be told from what `from` gives.
struct Untold {
    bundle: String,
    nodes: BTreeSet<String>,
    from: SceneFrom,
    /// What leads from the version `nodes` stand in to the one `from` gives.
    since: NodesSince,
    /// What was told of them before, which stands where `from` gives nothing.
    known: NodesTold,
}

impl Untold {
    fn told(self) -> (String, NodesTold) {
        let Some(scene) = self.from.nodes(&self.bundle) else {
            return (self.bundle, self.known);
        };
        let told = self.nodes.into_iter().filter_map(|stood| {
            let now = path_of(&self.since.place(&stood)?)?;
            let told = NodeTold::of(node_at(&scene.nodes, &now)?, &scene.scope);
            Some((stood, told))
        });
        (self.bundle, told.collect())
    }
}

impl KeptPlaces {
    fn of(version: SceneVersion) -> KeptPlaces {
        KeptPlaces {
            version,
            hidden: Vec::new(),
            open: Vec::new(),
        }
    }
}

/// A row whose node is gone, where it stood in the last version of the scene that had it.
struct GoneRow {
    row: String,
    version: SceneVersion,
}

impl ScenePlaces {
    /// Whether something asked of nodes waits for them to be told apart.
    pub fn has_asked(&self) -> bool {
        !self.asked.is_empty()
    }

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
        self.find_remembered(&mut places);
        self.follow_kept(&mut places);
        self.follow_selection();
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
        }
        for key in &mut self.selection.0.keys {
            if let Some(now) = moved(key) {
                *key = now;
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
                    game.scene_trees.insert(now.clone(), tree);
                }
                if let Some(nodes) = game.scene_nodes.remove(&was) {
                    game.scene_nodes.insert(now, nodes);
                }
            }
        });
        self.follow_scenes();
    }

    /// Has `act`, on nodes of the scene of `bundle` by where its version `version` has them, done once
    /// it is told where they are in the files: at once where it is.
    pub(crate) fn once_told(
        &mut self,
        bundle: &str,
        version: SceneVersion,
        act: impl FnOnce(&mut Editor) + Send + Sync + 'static,
    ) {
        let asked = AskedOfNodes {
            bundle: bundle.to_owned(),
            version,
            act: Box::new(act),
        };
        match &mut self.project {
            Some(project) if !asked.is_next(project, &project.scene_places.asked) => {
                project.scene_places.asked.push(asked);
            }
            _ => (asked.act)(self),
        }
    }

    /// Has `act` done with where the files hold `node`, once that is told: where they lack it, its user
    /// is told.
    pub(crate) fn once_placed(
        &mut self,
        node: HeldNode,
        act: impl FnOnce(&mut Editor, String) + Send + Sync + 'static,
    ) {
        let (bundle, version) = (node.bundle().to_owned(), node.version());
        self.once_told(&bundle, version, move |editor| match editor.stands(&node) {
            Ok(stands) => act(editor, stands),
            Err(why) => editor.warn(why),
        });
    }

    /// Has `act`, on a part of `node` told by its place in that, done as [`Editor::once_placed`] does it:
    /// a node that states anything else by then may hold another part there, so it is left as it is.
    pub(crate) fn once_placed_as_it_was(
        &mut self,
        node: HeldNode,
        act: impl FnOnce(&mut Editor, String) + Send + Sync + 'static,
    ) {
        self.once_placed(node.clone(), move |editor, stands| {
            let files = editor.project.as_ref();
            let is_as_it_was = files.is_some_and(|project| {
                let version = project.files.scene_version(node.bundle());
                version.is_some_and(|version| node.is_unchanged(project, version))
            });
            if is_as_it_was {
                act(editor, stands);
            } else {
                editor.warn("It was changed meanwhile");
            }
        });
    }

    /// Where the files hold `node`, or why that isn't told.
    pub(crate) fn stands(&self, node: &HeldNode) -> Result<String, &'static str> {
        let project = self.project.as_ref().ok_or(NOT_THERE)?;
        let version = project.files.scene_version(node.bundle());
        let stands = node.place(project, version.ok_or(NOT_THERE)?);
        stands.map_err(|unplaced| match unplaced {
            Unplaced::Gone => NOT_THERE,
            Unplaced::Untold => "Its scene doesn't read: mend the file first",
        })
    }

    /// Does what was asked of nodes that are told of by now.
    pub(crate) fn do_asked(&mut self) {
        while let Some(project) = &mut self.project {
            let asked = &project.scene_places.asked;
            let mut each = asked.iter().enumerate();
            let next = each.position(|(at, one)| one.is_next(project, &asked[..at]));
            let Some(next) = next else {
                return;
            };
            let asked = project.scene_places.asked.remove(next);
            (asked.act)(self);
        }
    }

    /// The version of the scene of `bundle` that what is kept and asked of its nodes is of.
    pub(crate) fn places_of(&self, bundle: &str) -> Option<SceneVersion> {
        let project = self.project.as_ref()?;
        let kept = project.scene_places.kept.get(bundle);
        let kept = kept.map(|kept| kept.version);
        kept.or_else(|| project.files.scene_version(bundle))
    }

    pub fn select(&mut self, rows: RowSelection) {
        self.selection = Selected(rows);
        self.follow_selection();
    }

    /// Selects the nodes at `nodes` of the scene of `bundle`, by where the files have them.
    pub fn select_nodes(&mut self, bundle: &str, nodes: Vec<String>) {
        let files = self.project.as_ref().map(|project| &project.files);
        if let Some(now) = files.and_then(|files| files.scene_version(bundle)) {
            self.select(RowSelection::nodes(bundle, nodes, now));
        }
    }

    /// Leaves the things `gone` tells of out of what is selected.
    pub(crate) fn unselect(&mut self, gone: impl Fn(&String) -> bool) {
        self.selection.0.keys.retain(|key| !gone(key));
    }

    /// Selects the thing the selected parts are of, and none of them.
    pub(crate) fn unselect_parts(&mut self) {
        self.selection.0.parts.clear();
    }

    /// Picks `piece` of the only part selected, all of it for none.
    pub(crate) fn pick_piece(&mut self, piece: Option<PickedPiece>) {
        self.selection.0.pick_piece(piece);
    }

    fn follow_selection(&mut self) {
        let Some((project, bundle)) = self.project.as_ref().zip(self.selection.scene()) else {
            return;
        };
        let versions = (self.selection.of()).zip(project.files.scene_version(bundle));
        let Some((was, now)) = versions.filter(|(was, now)| was != now) else {
            return;
        };
        let since = project.nodes_since(bundle, was);
        if waits(project, bundle, &since) {
            return;
        }
        let scene = (self.selection.piece()).and_then(|_| project.nodes_held(bundle));
        let nodes = scene.as_ref().map(|scene| scene.nodes.as_slice());
        let selected = &mut self.selection.0;
        selected.followed(now, |part| follow(&since, part));
        selected.follow_piece(|part| {
            let node = node_at(nodes?, &path_of(part)?)?;
            match node.as_module()? {
                AreaModule::Place(place) => Some(&place.outlines),
                _ => None,
            }
        });
    }

    /// Whether the rows kept of `bundle`'s scene are by where the files have its nodes: one that is still
    /// to be told apart from what it was keeps them by where they were.
    pub(crate) fn keeps_places_as_filed(&self, bundle: &str) -> bool {
        self.project.as_ref().is_none_or(|project| {
            let now = project.files.scene_version(bundle);
            let kept = project.scene_places.kept.get(bundle);
            kept.is_none_or(|kept| Some(kept.version) == now)
        })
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

    /// Has the rows remembered of each scene from before the game opened stand where their nodes do now,
    /// whatever was done to the scene meanwhile.
    fn find_remembered(&mut self, places: &mut ScenePlaces) {
        let Some((project, game)) = self.project.as_ref().zip(self.remembered()) else {
            return;
        };
        let mut found = Vec::new();
        for (bundle, told) in &game.scene_nodes {
            let Some(now) = project.files.scene_version(bundle) else {
                continue;
            };
            if places.kept.contains_key(bundle) {
                continue;
            }
            match places.finding.remove(bundle) {
                Some(Finding::UnderWay(task)) => match Handoff::AsDone.take(task) {
                    Ok((version, Some(nodes))) => found.push((bundle.clone(), version, nodes)),
                    Ok((version, None)) => {
                        places
                            .finding
                            .insert(bundle.clone(), Finding::Missed(version));
                    }
                    Err(task) => {
                        places
                            .finding
                            .insert(bundle.clone(), Finding::UnderWay(task));
                    }
                },
                Some(Finding::Missed(version)) if version == now => {
                    places
                        .finding
                        .insert(bundle.clone(), Finding::Missed(version));
                }
                _ => {
                    let told = told.iter();
                    let told = told.filter_map(|(row, told)| Some((path_of(row)?, told.clone())));
                    if let Some(task) = project.find_nodes(bundle, told.collect()) {
                        places
                            .finding
                            .insert(bundle.clone(), Finding::UnderWay(task));
                    }
                }
            }
        }
        for (bundle, version, nodes) in found {
            let told = self
                .remembered()
                .and_then(|game| game.scene_nodes.get(&bundle));
            let told: BTreeSet<String> = told
                .into_iter()
                .flat_map(|told| told.keys().cloned())
                .collect();
            let follow = |row: &String| {
                let pointer = row.split('#').next().unwrap_or_default();
                if !told.contains(pointer) {
                    return Some(row.clone());
                }
                follow_by(&|path| Some(nodes.get(path)?.0.clone()), row)
            };
            let stand = nodes.values();
            let stand = stand.map(|(now, told)| (pointer_of(now), told.clone()));
            self.remember(|game| {
                if let Some(rows) = game.scene_rows.get_mut(&bundle) {
                    rows.hidden = rows.hidden.iter().filter_map(follow).collect();
                }
                if let Some(tree) = game.scene_trees.get_mut(&bundle) {
                    tree.open = tree.open.iter().filter_map(follow).collect();
                }
                game.scene_nodes.insert(bundle.clone(), stand.collect());
            });
            places.kept.insert(bundle, KeptPlaces::of(version));
        }
    }

    /// Remembers what the node of each row hidden or open in the scenes is told by, so that it is found
    /// again whatever is done to its scene while the game isn't open, then does `then`: at once where
    /// no row is kept, else with the editor waiting for the nodes to be told.
    pub(crate) fn tell_kept_nodes(
        &mut self,
        label: &str,
        then: impl FnOnce(&mut Editor) + Send + 'static,
    ) {
        let Some((project, game)) = self.project.as_ref().zip(self.remembered()) else {
            return then(self);
        };
        let bundles: BTreeSet<&String> = (game.scene_rows.keys())
            .chain(game.scene_trees.keys())
            .collect();
        let mut told = BTreeMap::new();
        let mut untold = Vec::new();
        for bundle in bundles {
            let before = game.scene_nodes.get(bundle);
            let Some(kept) = project.scene_places.kept.get(bundle) else {
                told.extend(before.map(|before| (bundle.clone(), before.clone())));
                continue;
            };
            let hidden = game.scene_rows.get(bundle).map(|rows| &rows.hidden);
            let open = game.scene_trees.get(bundle).map(|tree| &tree.open);
            let rows = hidden.into_iter().chain(open).flatten();
            let nodes = rows.filter_map(|row| row.split('#').next());
            let nodes: BTreeSet<String> = (nodes.filter(|node| !node.is_empty()))
                .map(str::to_owned)
                .collect();
            let before = before.cloned().unwrap_or_default();
            let known = before
                .into_iter()
                .filter(|(node, _)| nodes.contains(node))
                .collect::<BTreeMap<_, _>>();
            match project.last_reading(bundle) {
                Some((version, from)) => untold.push(Untold {
                    bundle: bundle.clone(),
                    since: project.nodes_between(kept.version, version),
                    nodes,
                    from,
                    known,
                }),
                None => drop(told.insert(bundle.clone(), known)),
            }
        }
        if untold.is_empty() {
            self.keep_told(told);
            return then(self);
        }
        self.run_busy(
            label,
            move |_, _| {
                told.extend(untold.into_iter().map(Untold::told));
                told
            },
            |editor, told| {
                editor.keep_told(told);
                then(editor);
            },
        );
    }

    fn keep_told(&mut self, told: BTreeMap<String, NodesTold>) {
        if let Some(game) = self.remembered_mut() {
            game.scene_nodes = told;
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
            if places.kept.contains_key(bundle) || game.scene_nodes.contains_key(bundle) {
                continue;
            }
            if let Some(version) = project.files.scene_version(bundle) {
                places
                    .kept
                    .insert(bundle.to_owned(), KeptPlaces::of(version));
            }
        }
    }

    /// Has the rows hidden and the folders open in the scene list go with their nodes.
    fn follow_rows(&mut self, bundle: &str, kept: &mut KeptPlaces, since: &NodesSince) {
        let Some((project, game)) = self.project.as_ref().zip(self.remembered()) else {
            return;
        };
        let view = self.views.area.views.get(&view_key(bundle));
        let listed = view.and_then(|view| view.scene.kept.outline());
        let listed = listed.map(|(listed_in, outline)| {
            let back = project.nodes_between(kept.version, listed_in);
            (back, project.nodes_since(bundle, listed_in), outline)
        });
        // Which rows a fold holds is known of the scene as it was listed last, which more than one change
        // may have followed.
        let follow_fold = |row: &str| {
            let (back, since, outline) = listed.as_ref()?;
            outline.follow_fold(&follow(back, row)?, |row| follow(since, row))
        };
        let follow_row = |row: &str| follow(since, row).or_else(|| follow_fold(row));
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
                match follow_row(row) {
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

impl AskedOfNodes {
    /// Whether it is done now, `before` being what was asked before it: once its nodes are told of, and
    /// so are the places kept in their scene.
    fn is_next(&self, project: &Project, before: &[AskedOfNodes]) -> bool {
        let is_told = |version| {
            let since = project.nodes_since(&self.bundle, version);
            !matches!(since, NodesSince::Unknown) || !project.is_matching_nodes(&self.bundle)
        };
        let kept = project.scene_places.kept.get(&self.bundle);
        !before.iter().any(|before| before.bundle == self.bundle)
            && is_told(self.version)
            && kept.is_none_or(|kept| is_told(kept.version))
    }
}

/// Whether what is kept of `bundle`'s scene is to wait to be told where its nodes went: a scene
/// nothing leads to from where it was, as one moved to another file, is never told of.
fn waits(project: &Project, bundle: &str, since: &NodesSince) -> bool {
    matches!(since, NodesSince::Unknown) && project.matches_nodes(bundle)
}

/// The row of the scene list `row` is now: a node by its pointer, or one of the rows told by a node's.
/// The rows of the ground are of no node.
fn follow(since: &NodesSince, row: &str) -> Option<String> {
    follow_by(&|path| since.follow(path), row)
}

fn follow_by(now: &dyn Fn(&[usize]) -> Option<NodePath>, row: &str) -> Option<String> {
    let (pointer, told_by) = row.split_at(row.find('#').unwrap_or(row.len()));
    if pointer.is_empty() {
        return Some(row.to_owned());
    }
    let stands = pointer_of(&now(&path_of(pointer)?)?);
    Some(format!("{stands}{told_by}"))
}

/// Where the value at `place` of the scene file of `bundle` stands now.
fn follow_place(bundle: &str, since: &NodesSince, place: &str) -> Option<String> {
    let within = file_pointer(bundle, "");
    let (node, field) = node_and_field(place.strip_prefix(&within)?)?;
    let node = pointer_of(&since.follow(&node)?);
    Some(format!("{within}{node}{field}"))
}
