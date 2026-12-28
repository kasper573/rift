use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::ops::ControlFlow;
use std::sync::{Arc, Mutex, PoisonError};
use ui::glyph::phosphor;
use ui::menu;
use ui::theme;
use ui::tree::RowKey;
use ui::words;

use engine::core::content::{ContentFile, ErrorPlace, ThingRef, table_of};
use engine::systems::area::group::{GroupCopy, GroupDef};
use engine::systems::area::prop::PropDef;
use engine::systems::area::scene::{MAX_GROUP_DEPTH, SceneNode};
use engine::systems::area::{AreaModule, LifeKind, TerrainDef};
use engine::systems::build::{BuildingDef, FloorDef, WallDef};
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::way::WayDef;
use ui::egui::Ui;
use ui::glyph::Mark;

use super::flags::{Flag, SceneFlags};
use super::ground_shares::{GroundShare, KeptShares};
use super::nodes::{self, Landing, Remap};
pub use super::scene_outline::SceneRow;
use super::scene_outline::{GROUND, Outline, RowId, parent_id};
use super::sky_marks::SkyMarks;
use super::{AreaSnapshot, shapes, warps};
use crate::app::Editor;
use crate::clipboard::{Clipboard, SceneClip};
use crate::doc::{SceneDoc, path_of};
use crate::icons::{self, KindIcon};
use crate::keymap::EditorKey;
use crate::picker::Dragged;
use crate::project::{ContentEdit, Project, SceneVersion, scene_file};
use crate::scene_graph;
use crate::tree::{self, DropAt, Eye, ToggleState, TreeDrop, TreeRow, TreeSource};
use crate::widgets;
use engine::core::content::LoadReport;

/// What the scene list's menus and keys ask for.
#[derive(Clone, Debug)]
pub enum SceneAction {
    Rename(String),
    /// Frames what the nodes cover and selects them, or frames the area with none.
    GoTo(Vec<String>),
    /// Opens a row, as a double click on it does.
    Open(String),
    OpenSavedGroup(String),
    Unpack(String),
    ReturnWarp(String),
    MoveTo(Vec<String>),
    Group(Vec<String>),
    Ungroup(Vec<String>),
    Hide(Vec<String>),
    Copy(Vec<String>),
    Cut(Vec<String>),
    /// Picks up what was copied as a card.
    Paste,
    Duplicate(Vec<String>),
    SaveForReuse(Vec<String>),
    Delete(Vec<String>),
    OpenAll,
    CloseAll,
    ShowEverything,
    /// Picks up the card of a terrain or a liquid, by its file.
    PickUp(String),
    /// Frames where most of a terrain or a liquid lies, by its file.
    FrameGround(String),
}

impl SceneAction {
    /// Has the rows it is about go where `follow` has them. Gives whether any is left.
    pub(super) fn follow(&mut self, follow: &dyn Fn(&str) -> Option<String>) -> bool {
        match self {
            SceneAction::Rename(row)
            | SceneAction::Open(row)
            | SceneAction::OpenSavedGroup(row)
            | SceneAction::Unpack(row)
            | SceneAction::ReturnWarp(row) => match follow(row) {
                Some(now) => {
                    *row = now;
                    true
                }
                None => false,
            },
            SceneAction::GoTo(rows)
            | SceneAction::MoveTo(rows)
            | SceneAction::Group(rows)
            | SceneAction::Ungroup(rows)
            | SceneAction::Hide(rows)
            | SceneAction::Copy(rows)
            | SceneAction::Cut(rows)
            | SceneAction::Duplicate(rows)
            | SceneAction::SaveForReuse(rows)
            | SceneAction::Delete(rows) => {
                let of_all = rows.is_empty();
                *rows = rows.iter().filter_map(|row| follow(row)).collect();
                of_all || !rows.is_empty()
            }
            SceneAction::Paste
            | SceneAction::OpenAll
            | SceneAction::CloseAll
            | SceneAction::ShowEverything
            | SceneAction::PickUp(_)
            | SceneAction::FrameGround(_) => true,
        }
    }

    /// Whether it is done to nodes as the files have them.
    pub(super) fn is_on_files(&self) -> bool {
        match self {
            SceneAction::Unpack(_)
            | SceneAction::ReturnWarp(_)
            | SceneAction::MoveTo(_)
            | SceneAction::Group(_)
            | SceneAction::Ungroup(_)
            | SceneAction::Hide(_)
            | SceneAction::Copy(_)
            | SceneAction::Cut(_)
            | SceneAction::Duplicate(_)
            | SceneAction::SaveForReuse(_)
            | SceneAction::Delete(_) => true,
            SceneAction::Rename(_)
            | SceneAction::GoTo(_)
            | SceneAction::Open(_)
            | SceneAction::OpenSavedGroup(_)
            | SceneAction::Paste
            | SceneAction::OpenAll
            | SceneAction::CloseAll
            | SceneAction::ShowEverything
            | SceneAction::PickUp(_)
            | SceneAction::FrameGround(_) => false,
        }
    }

    /// Whether it writes to the game folder, as opposed to only changing what the view shows.
    pub fn writes(&self) -> bool {
        !matches!(
            self,
            SceneAction::GoTo(_)
                | SceneAction::Open(_)
                | SceneAction::OpenSavedGroup(_)
                | SceneAction::Copy(_)
                | SceneAction::Paste
                | SceneAction::OpenAll
                | SceneAction::CloseAll
                | SceneAction::PickUp(_)
                | SceneAction::FrameGround(_)
        )
    }
}

/// The scene of an area or a saved group as a tree: its nodes in order, neighbours of one kind
/// folded into a row, buildings opened into storeys, and the ground last.
pub struct SceneSource<'a> {
    snapshot: &'a AreaSnapshot,
    outline: Arc<Outline>,
    ground: Arc<[GroundShare]>,
    narrowed: Option<Arc<Narrowed>>,
    needle: String,
    holding: HashSet<String>,
    problems: Arc<HashMap<String, String>>,
    /// What the sky the view is shown under makes of the modules that follow it, where there is one.
    pub(super) by_sky: Option<Arc<SkyMarks>>,
    gathered: Arc<Mutex<KeptGathered>>,
    read_only: Option<String>,
    can_paste: bool,
}

/// What a scene's rows are found from, kept between frames while what it was found from stays.
#[derive(Default)]
pub struct SceneKept {
    outline: Option<KeptOutline>,
    narrowed: Option<Arc<Narrowed>>,
    problems: Option<KeptProblems>,
    pub(super) shares: KeptShares,
    gathered: Arc<Mutex<KeptGathered>>,
}

/// What the rows that gather others tell of them, kept while all it was found from stays: a row may
/// gather a whole scene, and is drawn every frame.
#[derive(Default)]
struct KeptGathered {
    from: Option<GatheredFrom>,
    rows: HashMap<String, Gathered>,
    /// What is wrong with the first of the nodes each row gathers, where something is.
    problems: HashMap<String, String>,
}

struct GatheredFrom {
    made: u64,
    flags: Arc<SceneFlags>,
    problems: Arc<HashMap<String, String>>,
    by_sky: Option<Arc<SkyMarks>>,
}

/// What the nodes a fold or a storey gathers come to together.
#[derive(Clone)]
struct Gathered {
    count: usize,
    first: Option<String>,
    hidden: ToggleState,
    /// The times they show at, where all of them share those.
    hours: Option<String>,
}

impl SceneKept {
    /// The rows of the scene as it was listed last, with its version then.
    pub(crate) fn outline(&self) -> Option<(SceneVersion, &Outline)> {
        let kept = self.outline.as_ref()?;
        Some((kept.of, &kept.outline))
    }
}

impl GatheredFrom {
    fn is_of(&self, source: &SceneSource) -> bool {
        let by_sky = self.by_sky.as_ref().map(Arc::as_ptr);
        self.made == source.snapshot.made
            && Arc::ptr_eq(&self.flags, &source.snapshot.flags)
            && Arc::ptr_eq(&self.problems, &source.problems)
            && by_sky == source.by_sky.as_ref().map(Arc::as_ptr)
    }
}

/// The rows of the scene `doc` reads, neighbours of one kind folded where `folds`.
struct KeptOutline {
    of: SceneVersion,
    doc: Arc<SceneDoc>,
    folds: bool,
    outline: Arc<Outline>,
}

impl KeptOutline {
    /// The rows of `snapshot`'s scene, following from `kept` where an edit of its scene left this one.
    fn of(snapshot: &AreaSnapshot, folds: bool, kept: Option<KeptOutline>) -> KeptOutline {
        let (doc, reader) = (&snapshot.doc, &snapshot.reader);
        let outline = match kept.filter(|kept| kept.folds == folds) {
            // The rows tell of no file, so they stand whatever became of the rest of the game.
            Some(kept) if kept.of == snapshot.version || kept.doc.reads_as(doc) => kept.outline,
            Some(mut kept) if let Some(changed) = doc.since(&kept.doc) => {
                let rows = Arc::make_mut(&mut kept.outline);
                rows.follow((&kept.doc, doc), changed, reader, folds);
                kept.outline
            }
            _ => Arc::new(Outline::of(snapshot.nodes(), reader, folds)),
        };
        KeptOutline {
            of: snapshot.version,
            doc: doc.clone(),
            folds,
            outline,
        }
    }
}

/// What the filter leaves of a scene, kept while neither changes: finding it walks every row.
struct Narrowed {
    from: (u64, String),
    /// The rows shown, and the folders above them.
    shown: HashSet<String>,
    /// The rows that pass the filter, among those shown.
    hits: HashSet<String>,
}

/// The problems a scene's rows show, kept while the load report and the scene stay the same:
/// finding them reads every error of the report.
struct KeptProblems {
    report: Option<Arc<LoadReport>>,
    made: u64,
    problems: Arc<HashMap<String, String>>,
}

impl<'a> SceneSource<'a> {
    pub fn new(
        project: &Project,
        snapshot: &'a AreaSnapshot,
        selected: &[String],
        filter: &str,
        kept: &mut SceneKept,
        can_paste: bool,
    ) -> SceneSource<'a> {
        let problems = kept.problems.take().filter(|kept| {
            kept.made == snapshot.made
                && match (&kept.report, &project.report) {
                    (Some(kept), Some(now)) => Arc::ptr_eq(kept, now),
                    (None, None) => true,
                    _ => false,
                }
        });
        let problems = problems.unwrap_or_else(|| KeptProblems {
            report: project.report.clone(),
            made: snapshot.made,
            problems: Arc::new(self::problems(project, snapshot)),
        });
        let found = problems.problems.clone();
        kept.problems = Some(problems);
        let needle = filter.trim().to_lowercase();
        // Nothing folds while the rows are narrowed, which lists every hit as it is.
        let rows = KeptOutline::of(snapshot, needle.is_empty(), kept.outline.take());
        let outline = rows.outline.clone();
        kept.outline = Some(rows);
        let mut source = SceneSource {
            snapshot,
            outline,
            ground: kept.shares.last(),
            narrowed: None,
            needle,
            holding: HashSet::new(),
            problems: found,
            by_sky: None,
            gathered: kept.gathered.clone(),
            read_only: project.read_only.clone(),
            can_paste,
        };
        for id in selected {
            let mut parent = source.parent(id);
            while !parent.is_empty() {
                let above = source.parent(&parent);
                source.holding.insert(parent);
                parent = above;
            }
        }
        if !source.needle.is_empty() {
            let from = (snapshot.made, source.needle.clone());
            let narrowed = match kept.narrowed.take() {
                Some(kept) if kept.from == from => kept,
                _ => Arc::new(source.narrow(from)),
            };
            kept.narrowed = Some(narrowed.clone());
            source.narrowed = Some(narrowed);
        }
        source
    }

    /// The rows of `open`, each fold by the member that leads it now, whichever it was opened by.
    pub(super) fn open_now(&self, open: &BTreeSet<String>) -> BTreeSet<String> {
        open.iter().map(|row| self.outline.fold_now(row)).collect()
    }

    /// The nodes the rows `ids` stand for, in the order given, each once.
    pub fn nodes_of(&self, ids: &[String]) -> Vec<String> {
        let mut seen = HashSet::new();
        ids.iter()
            .flat_map(|id| self.outline.nodes_of(id))
            .filter(|node| seen.insert(node.clone()))
            .collect()
    }

    /// The rows that stand for the selected `nodes`: a closed fold all of whose members are
    /// selected stands for them.
    pub(crate) fn rows_for(&self, nodes: &[String], open: &BTreeSet<String>) -> Vec<String> {
        let selected: HashSet<&str> = nodes.iter().map(String::as_str).collect();
        let mut whole: HashMap<String, bool> = HashMap::new();
        let mut rows = Vec::new();
        for node in nodes {
            let folder = self.outline.parent(node);
            let folded = matches!(RowId::of(&folder), RowId::Fold)
                && !open.contains(&folder)
                && match whole.get(&folder) {
                    Some(true) => continue,
                    Some(false) => false,
                    None => {
                        let mut all = true;
                        self.outline.each_gathered(&folder, |member| {
                            all = selected.contains(member);
                            goes_on_while(all)
                        });
                        whole.insert(folder.clone(), all);
                        all
                    }
                };
            rows.push(if folded { folder } else { node.clone() });
        }
        rows
    }

    /// The share of the ground row `id`, when it is one.
    pub(crate) fn patch(&self, id: &str) -> Option<&GroundShare> {
        let RowId::Patch(path) = RowId::of(id) else {
            return None;
        };
        self.ground.iter().find(|share| share.path == path)
    }

    /// How many the filter found, a row of several alike as each of them.
    pub(crate) fn hit_count(&self) -> Option<usize> {
        self.narrowed.as_ref().map(|narrowed| {
            let folded = |id: &&String| matches!(RowId::of(id), RowId::Fold);
            narrowed.hits.len() - narrowed.hits.iter().filter(folded).count()
        })
    }

    /// Where a drop lands among the nodes: beside the node a row stands for, or why nothing is
    /// dropped there.
    pub(crate) fn landing(&self, drop: &TreeDrop) -> Result<TreeDrop, String> {
        let node = |id: &str, last: bool| match RowId::of(id) {
            RowId::Node(pointer) => Ok(pointer.to_owned()),
            RowId::Storey { building, .. } => Ok(building.to_owned()),
            RowId::Fold => {
                let members = self.outline.rows(id).unwrap_or_default();
                let end = if last {
                    members.last()
                } else {
                    members.first()
                };
                end.map(|end| end.name().into_owned())
                    .ok_or_else(|| "Nothing to drop beside".to_owned())
            }
            RowId::Ground | RowId::Patch(_) => Err(GROUND_STAYS.to_owned()),
        };
        let beside = |pointer: String, at: DropAt| TreeDrop {
            folder: parent_id(&pointer),
            at,
            onto: None,
        };
        let onto = drop
            .onto
            .clone()
            .filter(|onto| matches!(RowId::of(onto), RowId::Node(_)));
        let landing = match &drop.at {
            DropAt::Before(id) | DropAt::After(id) if id == GROUND => TreeDrop {
                folder: String::new(),
                at: DropAt::End,
                onto: None,
            },
            DropAt::Before(id) => {
                let pointer = node(id, false)?;
                beside(pointer.clone(), DropAt::Before(pointer))
            }
            DropAt::After(id) => {
                let pointer = node(id, true)?;
                beside(pointer.clone(), DropAt::After(pointer))
            }
            at @ (DropAt::First | DropAt::End) => match RowId::of(&drop.folder) {
                RowId::Storey { .. } => {
                    return Err(
                        "A storey lists what stands in it: move that on the stage".to_owned()
                    );
                }
                RowId::Node(folder) if self.snapshot.module(folder).is_none() => TreeDrop {
                    folder: folder.to_owned(),
                    at: at.clone(),
                    onto: None,
                },
                _ if *at == DropAt::First && matches!(RowId::of(&drop.folder), RowId::Fold) => {
                    let pointer = node(&drop.folder, false)?;
                    beside(pointer.clone(), DropAt::Before(pointer))
                }
                _ => {
                    let pointer = node(&drop.folder, true)?;
                    beside(pointer.clone(), DropAt::After(pointer))
                }
            },
        };
        Ok(TreeDrop { onto, ..landing })
    }

    fn narrow(&self, from: (u64, String)) -> Narrowed {
        let mut shown = HashSet::new();
        let mut hits = HashSet::new();
        let mut stack = self.all_children("");
        while let Some(row) = stack.pop() {
            let id = row.name().into_owned();
            stack.extend(self.all_children(&id));
            let named = !matches!(RowId::of(&id), RowId::Storey { .. } | RowId::Ground);
            if !named || !self.name_of(&id).to_lowercase().contains(&self.needle) {
                continue;
            }
            hits.insert(id.clone());
            shown.insert(id.clone());
            let mut parent = self.parent(&id);
            while !parent.is_empty() {
                let above = self.parent(&parent);
                shown.insert(parent);
                parent = above;
            }
        }
        Narrowed { from, shown, hits }
    }

    fn all_children(&self, id: &str) -> Vec<SceneRow> {
        if id == GROUND {
            let shares = self.ground.iter();
            return (shares.map(|share| SceneRow::Patch(share.path.as_str().into()))).collect();
        }
        let ground = (id.is_empty() && !self.ground.is_empty()).then_some(SceneRow::Ground);
        let mut rows = self.outline.rows(id).unwrap_or_default();
        rows.extend(ground);
        rows
    }

    /// What the row `id` is called.
    pub(crate) fn name_of(&self, id: &str) -> String {
        match RowId::of(id) {
            RowId::Node(pointer) => (self.snapshot.scene_node(pointer))
                .map(|node| self.node_name(node))
                .unwrap_or_default(),
            RowId::Fold => {
                let first = self.first_gathered(id);
                first.map(|first| self.node_name(first)).unwrap_or_default()
            }
            RowId::Storey { storey, .. } => format!("Storey {}", storey.number()),
            RowId::Ground => "Ground".to_owned(),
            RowId::Patch(path) => self.snapshot.called(path),
        }
    }

    fn node_name(&self, node: &SceneNode) -> String {
        self.snapshot.node_label(node)
    }

    fn icon_of(&self, node: &SceneNode) -> Option<KindIcon> {
        let warp = |module: &AreaModule| warps::is_warp(module, self.snapshot.reader.as_ref());
        let SceneNode::Module(module) = node else {
            let holds_warp = node
                .children()
                .iter()
                .any(|child| matches!(child, SceneNode::Module(module) if warp(module)));
            return holds_warp.then(|| KindIcon::plain(phosphor::SPIRAL));
        };
        Some(match module.as_ref() {
            AreaModule::Thing(_) => icons::of_table(PropDef::TABLE),
            AreaModule::Life(life) => {
                let what = life.shares().next().and_then(|(_, share)| share.what);
                icons::of_table(match what {
                    Some(LifeKind::Prop(_)) => PropDef::TABLE,
                    _ => NpcDef::TABLE,
                })
            }
            module @ AreaModule::Place(_) if warp(module) => KindIcon::plain(phosphor::SPIRAL),
            AreaModule::Place(_) => KindIcon::plain(phosphor::POLYGON),
            AreaModule::Group(_) => icons::of_table(GroupDef::TABLE),
            AreaModule::Building(_) => icons::of_table(BuildingDef::TABLE),
            AreaModule::Wall(_) => icons::of_table(WallDef::TABLE),
            AreaModule::Floor(_) => icons::of_table(FloorDef::TABLE),
            AreaModule::Way(_) => icons::of_table(WayDef::TABLE),
        })
    }

    /// What a copy's row says on hover: which group it is of, how many copies stand here, and the
    /// way into it.
    fn copy_tip(&self, copy: &GroupCopy) -> String {
        let group = self
            .snapshot
            .reader
            .path_of(copy.based_on)
            .map_or_else(String::new, |group| self.snapshot.called(group));
        let count = self.snapshot.doc.copies_of(copy.based_on);
        format!(
            "Based on {group}, {} here.\nA double click opens the group's page.",
            words::counted(count, "copy")
        )
    }

    /// The first node the row `id`, a fold or a storey, gathers.
    fn first_gathered(&self, id: &str) -> Option<&SceneNode> {
        self.snapshot.scene_node(&self.gathered(id).first?)
    }

    fn gathered(&self, id: &str) -> Gathered {
        let mut kept = self.gathered.lock().unwrap_or_else(PoisonError::into_inner);
        if !kept.from.as_ref().is_some_and(|from| from.is_of(self)) {
            kept.rows.clear();
            kept.problems = self.problems_gathered();
            kept.from = Some(GatheredFrom {
                made: self.snapshot.made,
                flags: self.snapshot.flags.clone(),
                problems: self.problems.clone(),
                by_sky: self.by_sky.clone(),
            });
        }
        if let Some(gathered) = kept.rows.get(id) {
            return gathered.clone();
        }
        let gathered = self.gather(id);
        kept.rows.insert(id.to_owned(), gathered.clone());
        gathered
    }

    /// What the nodes the row `id` gathers come to together. A row may gather a whole scene and is
    /// gathered anew after every edit, so no node is gone to that can't tell anything more.
    fn gather(&self, id: &str) -> Gathered {
        let (count, first) = self.outline.counted(id);
        Gathered {
            hidden: self.hidden_among(id),
            hours: self.hours_shared(id),
            count,
            first,
        }
    }

    fn hidden_among(&self, id: &str) -> ToggleState {
        let flags = &self.snapshot.flags;
        if flags.hides_none() {
            return ToggleState::Off;
        }
        let (mut all_hidden, mut own) = (true, false);
        self.outline.each_gathered(id, |node| {
            let flag = flags.row(node);
            all_hidden = flag.on();
            own |= flag == Flag::Own;
            goes_on_while(all_hidden)
        });
        match (all_hidden, own) {
            (false, _) => ToggleState::Off,
            (true, true) => ToggleState::Own,
            (true, false) => ToggleState::Inherited,
        }
    }

    /// What is wrong with the first of the nodes each fold and storey gathers, by its row.
    fn problems_gathered(&self) -> HashMap<String, String> {
        let mut written: Vec<(&String, &String)> = self.problems.iter().collect();
        written.sort_by_key(|(node, _)| path_of(node));
        let mut found = HashMap::new();
        for (node, problem) in written {
            let mut row = self.outline.parent(node);
            while let RowId::Fold | RowId::Storey { .. } = RowId::of(&row) {
                let above = self.outline.parent(&row);
                found.entry(row).or_insert_with(|| problem.clone());
                row = above;
            }
        }
        found
    }

    /// The times all of the nodes are there at, where they share those.
    fn hours_shared(&self, id: &str) -> Option<String> {
        let mut shared: Option<String> = None;
        self.outline.each_gathered(id, |node| {
            let hours = self.hours(node);
            let alike = shared.is_none() || shared == hours;
            shared = hours.filter(|_| alike);
            goes_on_while(shared.is_some())
        });
        shared
    }

    /// The times the module at `id` is there at, where it shows only at times.
    fn hours(&self, id: &str) -> Option<String> {
        self.by_sky.as_ref()?.hours(id)
    }

    /// The row of the fold or the storey `id`, called `name`.
    fn gathered_row(&self, id: &str, name: String) -> TreeRow {
        let Gathered {
            count,
            hidden,
            hours,
            ..
        } = self.gathered(id);
        let gathered = self.gathered.lock().unwrap_or_else(PoisonError::into_inner);
        let problem = gathered.problems.get(id).cloned();
        let eye = (count > 0).then_some(Eye {
            hidden,
            disabled: self.read_only.is_some(),
        });
        TreeRow {
            folder: true,
            spoken: Some(format!("{name}, {count} inside")),
            matched: tree::matched(&name, &self.needle),
            name,
            count: Some(count),
            detail: hours.unwrap_or_default(),
            dim: eye.is_some_and(|eye| eye.hidden != ToggleState::Off),
            eye,
            problem,
            holds_selected: self.holding.contains(id),
            tip: self.read_only.clone(),
            ..TreeRow::default()
        }
    }

    fn node_row(&self, id: &str, node: &SceneNode) -> TreeRow {
        let mut name = self.node_name(node);
        if let SceneNode::Module(module) = node
            && let AreaModule::Life(life) = module.as_ref()
            && let Some(count) = life.count.filter(|count| *count > 1)
        {
            name = format!("{name} × {count}");
        }
        let flag = self.snapshot.flags.row(id);
        let folder = SceneRow::named(id).is_some_and(|row| self.is_folder(&row));
        let mut row = TreeRow {
            folder,
            matched: tree::matched(&name, &self.needle),
            name: name.clone(),
            icon: self.icon_of(node),
            eye: Some(Eye {
                hidden: match flag {
                    Flag::Off => ToggleState::Off,
                    Flag::Own => ToggleState::Own,
                    Flag::Inherited => ToggleState::Inherited,
                },
                disabled: self.read_only.is_some(),
            }),
            detail: self.hours(id).unwrap_or_default(),
            dim: flag.on()
                || self
                    .narrowed
                    .as_ref()
                    .is_some_and(|narrowed| !narrowed.hits.contains(id)),
            problem: self.problems.get(id).cloned(),
            holds_selected: self.holding.contains(id),
            ..TreeRow::default()
        };
        match node {
            SceneNode::Group(_) => {
                let count = self.snapshot.count_inside(id);
                row.count = Some(count);
                row.spoken = Some(format!("{name}, group, {count} inside"));
            }
            SceneNode::Module(module) => {
                let kind = module.kind().tag().replace('_', " ");
                row.spoken = Some(format!("{name}, {kind}"));
                if let AreaModule::Group(copy) = module.as_ref() {
                    row.mark = Some((Mark::Link, theme::MUTED));
                    row.tip = Some(self.copy_tip(copy));
                }
            }
        }
        let by_sky = self.by_sky.as_ref();
        if let Some(following) = by_sky.and_then(|marks| marks.following(id)) {
            row.dim |= following.away;
            let said = if following.away {
                format!("Not there at the hour shown: {}", following.words)
            } else {
                format!("Follows the sky: {}", following.words)
            };
            row.tip = Some(match row.tip.take() {
                Some(tip) => format!("{tip}\n\n{said}"),
                None => said,
            });
        }
        if let Some(reason) = &self.read_only {
            row.tip = Some(reason.clone());
        }
        row
    }

    fn module_menu(&self, ui: &mut Ui, id: &str, node: &SceneNode) -> Option<SceneAction> {
        let one = || vec![id.to_owned()];
        let mut picked = None;
        let mut item = |ui: &mut Ui, text: &str, key: Option<EditorKey>, action: SceneAction| {
            let clicked = match key {
                Some(key) => ui.add(widgets::shortcut_button(text, key)).clicked(),
                None => menu::entry(ui, text).clicked(),
            };
            if clicked {
                picked = Some(action);
                ui.close();
            }
        };
        let copy = nodes::copy_of(node).is_some();
        item(
            ui,
            "Rename",
            Some(EditorKey::Rename),
            SceneAction::Rename(id.to_owned()),
        );
        item(
            ui,
            "Go to",
            Some(EditorKey::FrameSelection),
            SceneAction::GoTo(one()),
        );
        if copy {
            item(
                ui,
                "Open its page",
                Some(EditorKey::Confirm),
                SceneAction::OpenSavedGroup(id.to_owned()),
            );
            item(
                ui,
                "Make it stand alone",
                None,
                SceneAction::Unpack(id.to_owned()),
            );
        } else {
            item(
                ui,
                "Open",
                Some(EditorKey::Confirm),
                SceneAction::Open(id.to_owned()),
            );
        }
        ui.separator();
        item(ui, "Move to group…", None, SceneAction::MoveTo(one()));
        item(
            ui,
            "Group",
            Some(EditorKey::Group),
            SceneAction::Group(one()),
        );
        ui.separator();
        item(ui, "Hide", None, SceneAction::Hide(one()));
        ui.separator();
        item(ui, "Copy", Some(EditorKey::Copy), SceneAction::Copy(one()));
        item(ui, "Cut", Some(EditorKey::Cut), SceneAction::Cut(one()));
        item(
            ui,
            "Duplicate",
            Some(EditorKey::Duplicate),
            SceneAction::Duplicate(one()),
        );
        if !copy {
            item(
                ui,
                "Save for reuse…",
                None,
                SceneAction::SaveForReuse(one()),
            );
            ui.separator();
            let module = match node {
                SceneNode::Module(module) => Some(module.as_ref()),
                _ => None,
            };
            let does = module.and_then(AreaModule::behaviour);
            let warp = does.is_some_and(|does| {
                let paths = self.snapshot.reader.as_ref();
                !warps::warp_destinations(&does, paths).is_empty()
            });
            if menu::entry_if(ui, warp, "Add a warp back").clicked() {
                picked = Some(SceneAction::ReturnWarp(id.to_owned()));
                ui.close();
            }
        }
        ui.separator();
        if ui
            .add(widgets::shortcut_button("Delete", EditorKey::Delete))
            .clicked()
        {
            picked = Some(SceneAction::Delete(one()));
            ui.close();
        }
        picked
    }

    fn folder_menu(&self, ui: &mut Ui, id: &str) -> Option<SceneAction> {
        let one = || vec![id.to_owned()];
        let mut picked = None;
        let mut item = |ui: &mut Ui, text: &str, key: Option<EditorKey>, action: SceneAction| {
            let clicked = match key {
                Some(key) => ui.add(widgets::shortcut_button(text, key)).clicked(),
                None => menu::entry(ui, text).clicked(),
            };
            if clicked {
                picked = Some(action);
                ui.close();
            }
        };
        item(
            ui,
            "Rename",
            Some(EditorKey::Rename),
            SceneAction::Rename(id.to_owned()),
        );
        item(
            ui,
            "Go to",
            Some(EditorKey::FrameSelection),
            SceneAction::GoTo(one()),
        );
        item(
            ui,
            "Group",
            Some(EditorKey::Group),
            SceneAction::Group(one()),
        );
        item(ui, "Ungroup", None, SceneAction::Ungroup(one()));
        item(ui, "Move to group…", None, SceneAction::MoveTo(one()));
        ui.separator();
        item(ui, "Hide", None, SceneAction::Hide(one()));
        ui.separator();
        item(ui, "Copy", Some(EditorKey::Copy), SceneAction::Copy(one()));
        item(ui, "Cut", Some(EditorKey::Cut), SceneAction::Cut(one()));
        if self.can_paste {
            item(ui, "Paste", Some(EditorKey::Paste), SceneAction::Paste);
        }
        item(
            ui,
            "Duplicate",
            Some(EditorKey::Duplicate),
            SceneAction::Duplicate(one()),
        );
        item(
            ui,
            "Save for reuse…",
            None,
            SceneAction::SaveForReuse(one()),
        );
        ui.separator();
        let count = self.snapshot.count_inside(id);
        item(
            ui,
            &format!("Delete group and its {}", words::counted(count, "thing")),
            Some(EditorKey::Delete),
            SceneAction::Delete(one()),
        );
        picked
    }

    fn many_menu(&self, ui: &mut Ui, ids: &[String]) -> Option<SceneAction> {
        let all = || ids.to_vec();
        let mut picked = None;
        let mut item = |ui: &mut Ui, text: &str, key: Option<EditorKey>, action: SceneAction| {
            let clicked = match key {
                Some(key) => ui.add(widgets::shortcut_button(text, key)).clicked(),
                None => menu::entry(ui, text).clicked(),
            };
            if clicked {
                picked = Some(action);
                ui.close();
            }
        };
        ui.label(theme::muted(format!("{} rows", ids.len())).size(12.0));
        item(
            ui,
            "Go to",
            Some(EditorKey::FrameSelection),
            SceneAction::GoTo(all()),
        );
        item(
            ui,
            "Group",
            Some(EditorKey::Group),
            SceneAction::Group(all()),
        );
        item(ui, "Move to group…", None, SceneAction::MoveTo(all()));
        ui.separator();
        item(ui, "Hide", None, SceneAction::Hide(all()));
        ui.separator();
        item(ui, "Copy", Some(EditorKey::Copy), SceneAction::Copy(all()));
        item(ui, "Cut", Some(EditorKey::Cut), SceneAction::Cut(all()));
        item(
            ui,
            "Duplicate",
            Some(EditorKey::Duplicate),
            SceneAction::Duplicate(all()),
        );
        item(
            ui,
            "Save for reuse…",
            None,
            SceneAction::SaveForReuse(all()),
        );
        ui.separator();
        item(
            ui,
            &format!("Delete {} rows", ids.len()),
            Some(EditorKey::Delete),
            SceneAction::Delete(all()),
        );
        picked
    }

    fn patch_menu(&self, ui: &mut Ui, path: &str) -> Option<SceneAction> {
        let mut picked = None;
        let entries = [
            (
                "Pick up",
                EditorKey::ArmUnderPointer,
                SceneAction::PickUp(path.to_owned()),
            ),
            (
                "Go to",
                EditorKey::FrameSelection,
                SceneAction::FrameGround(path.to_owned()),
            ),
        ];
        for (text, key, action) in entries {
            if ui.add(widgets::shortcut_button(text, key)).clicked() {
                picked = Some(action);
                ui.close();
            }
        }
        picked
    }

    fn empty_menu(&self, ui: &mut Ui) -> Option<SceneAction> {
        let mut picked = None;
        let mut item = |ui: &mut Ui, text: &str, key: Option<EditorKey>, action: SceneAction| {
            let clicked = match key {
                Some(key) => ui.add(widgets::shortcut_button(text, key)).clicked(),
                None => menu::entry(ui, text).clicked(),
            };
            if clicked {
                picked = Some(action);
                ui.close();
            }
        };
        if self.can_paste {
            item(ui, "Paste", Some(EditorKey::Paste), SceneAction::Paste);
        }
        ui.separator();
        item(ui, "Open all", None, SceneAction::OpenAll);
        item(ui, "Close all", None, SceneAction::CloseAll);
        ui.separator();
        item(ui, "Show everything", None, SceneAction::ShowEverything);
        picked
    }
}

impl TreeSource for SceneSource<'_> {
    type Action = SceneAction;
    type Row = SceneRow;

    fn listing(&self) -> u64 {
        let mut hasher = std::hash::DefaultHasher::new();
        self.snapshot.made.hash(&mut hasher);
        self.needle.hash(&mut hasher);
        for share in self.ground.iter() {
            share.path.hash(&mut hasher);
        }
        hasher.finish()
    }

    fn children(&self, id: &str) -> Vec<SceneRow> {
        let mut children = self.all_children(id);
        if let Some(narrowed) = &self.narrowed {
            children.retain(|child| narrowed.shown.contains(&*child.name()));
        }
        children
    }

    fn parent(&self, id: &str) -> String {
        match RowId::of(id) {
            RowId::Patch(_) => GROUND.to_owned(),
            RowId::Ground => String::new(),
            _ => self.outline.parent(id),
        }
    }

    fn is_folder(&self, row: &SceneRow) -> bool {
        *row == SceneRow::Ground || self.outline.is_folder(row)
    }

    fn row(&self, id: &str) -> TreeRow {
        match RowId::of(id) {
            RowId::Node(pointer) => (self.snapshot.scene_node(pointer))
                .map(|node| self.node_row(pointer, node))
                .unwrap_or_default(),
            RowId::Fold => {
                let count = self.gathered(id).count;
                let mut row = self.gathered_row(id, format!("{} × {count}", self.name_of(id)));
                let first = self.first_gathered(id);
                row.icon = first.and_then(|first| self.icon_of(first));
                row
            }
            RowId::Storey { .. } => {
                let mut row = self.gathered_row(id, self.name_of(id));
                row.icon = Some(KindIcon::plain(phosphor::STAIRS));
                row
            }
            RowId::Ground => TreeRow {
                folder: true,
                name: self.name_of(id),
                ..TreeRow::default()
            },
            RowId::Patch(path) => {
                let name = self.name_of(id);
                let share = self.patch(id).map_or(0.0, |share| share.share);
                let detail = match (share * 100.0).round() as u32 {
                    0 => "<1 %".to_owned(),
                    percent => format!("{percent} %"),
                };
                let table = table_of(path);
                TreeRow {
                    icon: Some(icons::of_table(if table == Some(LiquidDef::TABLE) {
                        LiquidDef::TABLE
                    } else {
                        TerrainDef::TABLE
                    })),
                    matched: tree::matched(&name, &self.needle),
                    spoken: Some(format!("{name}, {detail} of the ground")),
                    name,
                    detail,
                    ..TreeRow::default()
                }
            }
        }
    }

    fn menu(&self, ui: &mut Ui, ids: &[String]) -> Option<SceneAction> {
        if let [one] = ids
            && let RowId::Patch(path) = RowId::of(one)
        {
            return self.patch_menu(ui, path);
        }
        if self.read_only.is_some() {
            ui.label(theme::muted("The game folder is open in another editor").size(12.5));
            return None;
        }
        match ids {
            [] => self.empty_menu(ui),
            [one] if let RowId::Node(pointer) = RowId::of(one) => {
                let node = self.snapshot.scene_node(pointer)?.clone();
                if nodes::is_group(&node) {
                    self.folder_menu(ui, pointer)
                } else {
                    self.module_menu(ui, pointer, &node)
                }
            }
            rows => {
                let nodes = self.nodes_of(rows);
                if nodes.is_empty() {
                    ui.label(theme::muted("The ground is painted, not placed").size(12.5));
                    return None;
                }
                self.many_menu(ui, &nodes)
            }
        }
    }

    fn drop_tip(&self, dragged: &[String], drop: &TreeDrop) -> Result<String, String> {
        for id in dragged {
            match RowId::of(id) {
                RowId::Ground | RowId::Patch(_) => return Err(GROUND_STAYS.to_owned()),
                RowId::Storey { .. } => {
                    return Err("A storey is changed on the stage, not moved".to_owned());
                }
                RowId::Node(_) | RowId::Fold => {}
            }
        }
        if let Some(reason) = &self.read_only {
            return Err(reason.clone());
        }
        let drop = self.landing(drop)?;
        let dragged = self.nodes_of(dragged);
        if let Some(onto) = &drop.onto
            && self
                .snapshot
                .scene_node(onto)
                .and_then(nodes::copy_of)
                .is_some()
        {
            return Err(
                "A copy holds nothing of its own: double-click it to change its saved group"
                    .to_owned(),
            );
        }
        if dragged
            .iter()
            .any(|id| drop.folder == *id || drop.folder.starts_with(&format!("{id}/")))
        {
            return Err("A group can't go inside itself".to_owned());
        }
        let folder_depth = match drop.folder.as_str() {
            "" => 0,
            folder => nodes::depth(folder) + 1,
        };
        let deepest = dragged
            .iter()
            .filter_map(|id| self.snapshot.scene_node(id))
            .map(|node| usize::from(nodes::is_group(node)) + nodes::folders_inside(node))
            .max()
            .unwrap_or(0);
        if folder_depth + deepest > MAX_GROUP_DEPTH {
            return Err(format!("Groups nest at most {MAX_GROUP_DEPTH} deep"));
        }
        let into = match drop.folder.as_str() {
            "" => "the top level".to_owned(),
            folder => self.name_of(folder),
        };
        let what = match dragged.as_slice() {
            [one] => self.name_of(one),
            many => format!("{} rows", many.len()),
        };
        Ok(format!("Move {what} into {into}"))
    }

    fn ordered(&self) -> bool {
        true
    }

    fn click_folds(&self) -> bool {
        false
    }

    fn narrowed(&self) -> bool {
        self.narrowed.is_some()
    }

    fn carried(&self, _: &[String]) -> Option<Dragged> {
        None
    }
}

/// Why the ground's rows take no move, rename or delete.
pub(crate) const GROUND_STAYS: &str =
    "The ground isn't moved, renamed or deleted: paint it with its card";

/// Problems the loader found in the scene, on the rows of the nodes they're in and on every
/// folder above, which counts them; a copy also carries its saved group's own.
fn problems(project: &Project, snapshot: &AreaSnapshot) -> HashMap<String, String> {
    let mut found: HashMap<String, Vec<String>> = HashMap::new();
    let scene = scene_file(&snapshot.bundle);
    let mut broken_bundles: HashMap<String, String> = HashMap::new();
    for error in project.report.iter().flat_map(|report| &report.errors) {
        let text = error.problem.to_string();
        if error.file == scene {
            let ErrorPlace::Json { pointer, .. } = &error.at else {
                continue;
            };
            let node = scene_graph::node_pointer(pointer);
            if !node.is_empty() {
                found.entry(node).or_default().push(text);
            }
        } else if let Some(bundle) = owning_bundle(&error.file) {
            broken_bundles.entry(bundle).or_insert(text);
        }
    }
    let walked = if broken_bundles.is_empty() {
        &[][..]
    } else {
        snapshot.nodes()
    };
    nodes::walk(walked, &mut |pointer, node| {
        if let Some(copy) = nodes::copy_of(node)
            && let Some(group) = snapshot.reader.path_of(copy.based_on)
            && let Some(text) = broken_bundles.get(group)
        {
            found
                .entry(pointer.to_owned())
                .or_default()
                .push(format!("its saved group doesn't load: {text}"));
        }
    });
    let mut out: HashMap<String, String> = HashMap::new();
    let mut inside: HashMap<String, usize> = HashMap::new();
    for (pointer, texts) in &found {
        out.insert(pointer.clone(), texts.join("; "));
        let mut parent = parent_id(pointer);
        while !parent.is_empty() {
            *inside.entry(parent.clone()).or_default() += texts.len();
            parent = parent_id(&parent);
        }
    }
    for (folder, count) in inside {
        out.entry(folder)
            .or_insert_with(|| format!("{count} problem{} inside", words::plural(count)));
    }
    out
}

fn goes_on_while(open: bool) -> ControlFlow<()> {
    if open {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(())
    }
}

/// The area or saved group a file of the game folder sits in, when it sits in one.
fn owning_bundle(file: &str) -> Option<String> {
    let mut at = 0;
    while let Some(slash) = file[at..].find('/') {
        let folder = &file[..at + slash];
        if matches!(
            table_of(folder),
            Some(GroupDef::TABLE | engine::systems::area::AreaDef::TABLE)
        ) {
            return Some(folder.to_owned());
        }
        at += slash + 1;
    }
    None
}

/// Hides the nodes `ids` of `bundle`'s scene, by where the files have them, or shows them when all of
/// them are hidden already.
pub fn toggle_hidden(editor: &mut Editor, bundle: &str, ids: &[String]) {
    if !editor.keeps_places_as_filed(bundle) {
        return;
    }
    editor.remember(|game| {
        let rows = &mut game.scene_rows.entry(bundle.to_owned()).or_default().hidden;
        let all_hidden = ids.iter().all(|id| rows.contains(id));
        for id in ids {
            if all_hidden {
                rows.remove(id);
            } else {
                rows.insert(id.clone());
            }
        }
        if rows.is_empty() {
            game.scene_rows.remove(bundle);
        }
    });
    editor.follow_scenes();
}

/// Shows every row of `bundle`'s scene again.
pub(crate) fn show_everything(editor: &mut Editor, bundle: &str) {
    let mut shown = false;
    editor.remember(|game| shown = game.scene_rows.remove(bundle).is_some());
    if let Some(project) = &mut editor.project {
        project.scene_places.shows_everything(bundle);
    }
    if !shown {
        let area = editor.name_of(bundle);
        editor.warn(format!("Nothing in {area} to show"));
    }
}

/// Puts the rows `ids` into a new folder where the first was, as one step; answers its row and
/// the step's label.
pub fn group(
    editor: &mut Editor,
    snapshot: &AreaSnapshot,
    ids: &[String],
) -> Option<(String, String)> {
    let bundle = snapshot.bundle.clone();
    let ids = &snapshot.filed(editor, ids)?;
    let mut made = None;
    let mut step = String::new();
    nodes::change_scene(editor, &bundle, |scene| {
        let (folder, _) = nodes::restructure(scene, |tree| tree.group(ids, NEW_GROUP));
        let folder = folder?;
        let label = nodes::node(scene, &folder)?.name()?.to_owned();
        made = Some(folder);
        step = group_step(ids.len(), &label);
        Some(step.clone())
    });
    let folder = made?;
    editor.select_nodes(&bundle, vec![folder.clone()]);
    Some((folder, step))
}

fn group_step(count: usize, label: &str) -> String {
    format!("{} grouped into {label}", words::counted(count, "thing"))
}

/// Names the folder a grouping made, folded into the grouping's own step where that is the last.
pub fn rename_grouped(
    editor: &mut Editor,
    snapshot: &AreaSnapshot,
    id: &str,
    typed: &str,
    step: &str,
) {
    let last = editor.project.as_ref().and_then(|project| {
        let nothing_undone = project.history.redo_step().is_none();
        project.history.undo_step().filter(|_| nothing_undone)
    });
    if last.is_none_or(|last| last.label != step) {
        rename(editor, snapshot, id, typed);
        return;
    }
    let typed = typed.trim();
    let bundle = snapshot.bundle.clone();
    let pointer = match snapshot.stands(editor, id) {
        Ok(pointer) => pointer,
        Err(why) => {
            editor.warn(why);
            return;
        }
    };
    let Some(mut edit) = nodes::scene_edit(editor, &bundle, |scene| {
        let (folder, index) = nodes::place_of(&pointer)?;
        let siblings = nodes::children_in(scene, folder)?;
        let others: Vec<SceneNode> = siblings
            .iter()
            .enumerate()
            .filter(|(at, _)| *at != index)
            .map(|(_, sibling)| sibling.clone())
            .collect();
        let label = nodes::free_name(typed, &others);
        let count = siblings.get(index)?.children().len();
        scene.rename(&pointer, Some(label.clone()))?;
        Some(group_step(count, &label))
    }) else {
        return;
    };
    if typed.is_empty() {
        return;
    }
    edit = edit.amending(step);
    editor.apply(edit);
}

/// Takes the folders `ids` away, by where the files have them, what each held taking its place, as one
/// step.
pub fn ungroup(editor: &mut Editor, bundle: &str, ids: &[String]) {
    let pointers = ids.to_vec();
    let Some(reader) = editor.reader() else {
        return;
    };
    let names = editor.shown_names();
    nodes::change_scene(editor, bundle, |scene| {
        let labels: Vec<String> = pointers
            .iter()
            .filter_map(|pointer| nodes::node(scene, pointer))
            .filter(|node| nodes::is_group(node))
            .map(|node| shapes::node_label(node, reader.as_ref(), names.as_ref()))
            .collect();
        if labels.is_empty() {
            return None;
        }
        nodes::restructure(scene, |tree| tree.ungroup(&pointers));
        Some(format!("{} ungrouped", words::join_and(&labels)))
    });
}

const NEW_GROUP: &str = "New group";

/// Moves the nodes `ids` into the group at `folder` at `at`, as one step, the selection and open
/// folders following them.
pub fn move_rows(
    editor: &mut Editor,
    snapshot: &AreaSnapshot,
    ids: &[String],
    folder: &str,
    at: &DropAt,
) -> Result<(), String> {
    let landing = match at {
        DropAt::First => Landing::First,
        DropAt::End => Landing::End,
        DropAt::Before(id) => Landing::Before(id.clone()),
        DropAt::After(id) => Landing::After(id.clone()),
    };
    let in_files = |id: &str| snapshot.stands(editor, id);
    let landing = match landing {
        Landing::First | Landing::End => landing,
        Landing::Before(id) => Landing::Before(in_files(&id)?),
        Landing::After(id) => Landing::After(in_files(&id)?),
    };
    let folder_in_files = match folder {
        "" => String::new(),
        folder => in_files(folder)?,
    };
    let moved: Vec<String> = ids
        .iter()
        .map(|id| in_files(id))
        .collect::<Result<_, _>>()?;
    let (reader, names) = (snapshot.reader.clone(), snapshot.names.clone());
    let into_label = match folder {
        "" => "the top level".to_owned(),
        folder => snapshot
            .scene_node(folder)
            .map(|node| snapshot.node_label(node))
            .unwrap_or_default(),
    };
    let stays = ids
        .iter()
        .all(|id| nodes::place_of(id).is_some_and(|(parent, _)| parent == folder));
    let way = if stays { "within" } else { "into" };
    let mut landed = Vec::new();
    let applied = nodes::change_scene(editor, &snapshot.bundle, |scene| {
        let what = shapes::nodes_label(scene, &moved, reader.as_ref(), names.as_ref())?;
        let move_nodes =
            |tree: &mut nodes::SceneTree| tree.move_nodes(&moved, &folder_in_files, &landing);
        landed = nodes::restructure(scene, move_nodes).0?;
        Some(format!("{what} moved {way} {into_label}"))
    });
    if !applied {
        return Err("Nothing moved".to_owned());
    }
    editor.select_nodes(&snapshot.bundle, landed);
    Ok(())
}

/// How the scene graph of `bundle` is shown.
pub(crate) fn tree_view(editor: &Editor, bundle: &str) -> crate::user::TreeView {
    editor
        .remembered()
        .and_then(|game| game.scene_trees.get(bundle).cloned())
        .unwrap_or_default()
}

/// The topmost of the rows `ids` of one scene, by their pointers in it.
fn topmost(ids: &[String]) -> Vec<String> {
    let mut pointers = ids.to_vec();
    nodes::sort_in_scene_order(&mut pointers);
    pointers.dedup();
    let all = pointers.clone();
    pointers.retain(|pointer| {
        !all.iter()
            .any(|other| other != pointer && pointer.starts_with(&format!("{other}/")))
    });
    pointers
}

/// Copies the rows `ids`, folders with all they hold, placed from the top-left of what they
/// cover.
pub fn copy_rows(editor: &mut Editor, snapshot: &AreaSnapshot, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let bundle = snapshot.bundle.clone();
    let read = nodes::bundle_of(editor, &bundle);
    let scene = read.as_ref().map_or(&[][..], nodes::SceneBundle::nodes);
    let Some(ids) = snapshot.filed(editor, ids) else {
        return;
    };
    let copied: Vec<SceneNode> = topmost(&ids)
        .iter()
        .filter_map(|pointer| nodes::node(scene, pointer).cloned())
        .collect();
    if copied.is_empty() {
        return;
    }
    let reader = snapshot.reader.clone();
    let origin = super::reuse::covered(&snapshot.content, &reader, &copied)
        .map(|bounds| bounds.min())
        .unwrap_or(engine::core::math::Pos::new(0.0, 0.0));
    let shifted: Vec<SceneNode> = copied
        .into_iter()
        .map(|mut node| {
            super::reuse::shift_tree(&mut node, -origin.x, -origin.y);
            node
        })
        .collect();
    let count = shifted.len();
    let Some(nodes) = nodes::CopiedNodes::of(&reader, &shifted) else {
        editor.warn("What's selected doesn't copy");
        return;
    };
    editor.clipboard = Some(Clipboard::Scene(SceneClip {
        from: bundle,
        nodes,
        count,
        origin,
    }));
}

/// Copies each of the rows `ids` right after itself, a module a metre down and right of its
/// original, as one step.
pub(crate) fn duplicate_rows(editor: &mut Editor, snapshot: &AreaSnapshot, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let bundle = snapshot.bundle.clone();
    let Some(ids) = snapshot.filed(editor, ids) else {
        return;
    };
    let pointers = topmost(&ids);
    let (reader, names) = (snapshot.reader.clone(), snapshot.names.clone());
    let mut taken: HashSet<String> = snapshot.object_names();
    let mut made = Vec::new();
    let applied = nodes::change_scene(editor, &bundle, |scene| {
        let what = shapes::nodes_label(scene, &pointers, reader.as_ref(), names.as_ref())?;
        made = nodes::SceneTree::new(scene).duplicate(&pointers, |node| {
            let mut node = node.clone();
            super::reuse::shift_tree(&mut node, 1.0, 1.0);
            rename_objects(&mut node, &mut taken);
            node
        });
        Some(format!("{what} duplicated"))
    });
    if applied {
        editor.select_nodes(&bundle, made);
    }
}

/// Gives every thing inside `node` that has a name one no other thing of the bundle has.
pub(super) fn rename_objects(node: &mut SceneNode, taken: &mut HashSet<String>) {
    match node {
        SceneNode::Group(group) => {
            for child in &mut group.children {
                rename_objects(child, taken);
            }
        }
        SceneNode::Module(module) => {
            if let AreaModule::Thing(thing) = Arc::make_mut(module)
                && let Some(name) = &mut thing.name
            {
                let fresh = crate::rows::free_name(name, taken);
                taken.insert(fresh.clone());
                *name = fresh;
            }
        }
    }
}

/// Deletes the rows `ids`, a folder with all it holds, as one step that says what went.
pub fn delete_rows(editor: &mut Editor, snapshot: &AreaSnapshot, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let bundle = snapshot.bundle.clone();
    let Some(ids) = snapshot.filed(editor, ids) else {
        return;
    };
    let pointers = topmost(&ids);
    let (reader, names) = (snapshot.reader.clone(), snapshot.names.clone());
    let Some(edit) = nodes::scene_edit(editor, &bundle, |scene| {
        let mut modules = 0;
        let mut folders = Vec::new();
        for pointer in &pointers {
            let node = nodes::node(scene, pointer)?;
            nodes::walk(std::slice::from_ref(node), &mut |_, inner| {
                modules += usize::from(matches!(inner, SceneNode::Module(_)));
            });
            if nodes::is_group(node) {
                folders.push(shapes::node_label(node, reader.as_ref(), names.as_ref()));
            }
        }
        let label = match (pointers.as_slice(), folders.as_slice()) {
            ([_], [folder]) => format!(
                "{folder} deleted with the {} in it",
                words::counted(modules, "thing")
            ),
            _ => format!(
                "{} deleted",
                shapes::nodes_label(scene, &pointers, reader.as_ref(), names.as_ref())?
            ),
        };
        nodes::SceneTree::new(scene).remove(&pointers);
        Some(label)
    }) else {
        return;
    };
    if editor.apply(edit) {
        editor.unselect_parts();
    }
}

/// Moves each of the rows `ids` one place up or down among its siblings, as one step.
pub(crate) fn reorder_rows(
    editor: &mut Editor,
    snapshot: &AreaSnapshot,
    ids: &[String],
    step: i32,
) {
    if ids.is_empty() {
        return;
    }
    let bundle = snapshot.bundle.clone();
    let Some(pointers) = snapshot.filed(editor, ids) else {
        return;
    };
    let mut remap = Remap::new();
    let (reader, names) = (snapshot.reader.clone(), snapshot.names.clone());
    let applied = nodes::change_scene(editor, &bundle, |scene| {
        let what = match pointers.as_slice() {
            [one] => shapes::node_label(nodes::node(scene, one)?, reader.as_ref(), names.as_ref()),
            many => format!("{} rows", many.len()),
        };
        let ((), moved) = nodes::restructure(scene, |tree| tree.reorder(&pointers, step));
        if moved.is_empty() {
            return None;
        }
        remap = moved;
        Some(format!(
            "Move {what} {}",
            if step < 0 { "up" } else { "down" }
        ))
    });
    if applied {
        let parts = pointers
            .iter()
            .filter_map(|pointer| nodes::remapped(&remap, pointer))
            .collect();
        editor.select_nodes(&bundle, parts);
    }
}

/// Writes the name typed for the row `id`, a group's or a module's, as one step.
pub fn rename(editor: &mut Editor, snapshot: &AreaSnapshot, id: &str, typed: &str) {
    let typed = typed.trim();
    let Some(node) = snapshot.scene_node(id).cloned() else {
        return;
    };
    let (reader, names) = (snapshot.reader.clone(), snapshot.names.clone());
    let shown = snapshot.node_label(&node);
    if typed.is_empty() || shown == typed {
        return;
    }
    let bundle = snapshot.bundle.clone();
    let pointer = match snapshot.stands(editor, id) {
        Ok(pointer) => pointer,
        Err(why) => {
            editor.warn(why);
            return;
        }
    };
    let mut refused = None;
    let edit = nodes::scene_edit(editor, &bundle, |scene| {
        let (folder, index) = nodes::place_of(&pointer)?;
        let siblings = nodes::children_in(scene, folder)?;
        let taken = siblings.iter().enumerate().any(|(at, sibling)| {
            at != index
                && sibling
                    .name()
                    .is_some_and(|name| name.eq_ignore_ascii_case(typed))
        });
        if taken {
            refused = Some(format!(
                "{typed} is taken here: things side by side have names of their own"
            ));
            return None;
        }
        let was = shapes::node_label(siblings.get(index)?, reader.as_ref(), names.as_ref());
        scene.rename(&pointer, Some(typed.to_owned()))?;
        Some(format!("{was} renamed to {typed}"))
    });
    if let Some(refused) = refused {
        editor.warn(refused);
    }
    let Some(mut edit) = edit else {
        return;
    };
    let place = match node.as_module() {
        Some(AreaModule::Place(place)) => place.name.as_deref(),
        _ => None,
    };
    if let (Some(place), Some(project)) = (place, editor.project.as_ref()) {
        rename_in_texts(&mut edit, project, &bundle, (place, typed));
    }
    editor.apply(edit);
}

/// Has every text that names the place `from` of the area at `bundle` name it `to`: a place goes by
/// its name alone.
fn rename_in_texts(
    edit: &mut ContentEdit,
    project: &Project,
    bundle: &str,
    (from, to): (&str, &str),
) {
    for usage in project.usages_now().of_content(bundle).iter() {
        let named = usage
            .in_text
            .as_ref()
            .and_then(|thing| thing.place.as_deref());
        if named != Some(from) {
            continue;
        }
        edit.update_at_places(project, &usage.file, [usage.pointer.as_str()], |json| {
            usage.rewrite_in_text(json, |thing| {
                let renamed = ThingRef {
                    place: Some(to.to_owned()),
                    ..thing.clone()
                };
                (thing.place.as_deref() == Some(from)).then(|| renamed.written())
            })
        });
    }
}

/// Every group of the scene a row could move into, by its labels from the top, the top itself
/// first.
pub(crate) fn folders_of(snapshot: &AreaSnapshot) -> Vec<(String, String)> {
    let mut out = vec![("(top level)".to_owned(), String::new())];
    let mut labels: HashMap<String, String> = HashMap::new();
    nodes::walk(snapshot.nodes(), &mut |pointer, node| {
        if nodes::is_group(node) {
            let (parent, _) = nodes::place_of(pointer).unwrap_or(("", 0));
            let above = labels.get(parent).cloned();
            let label = snapshot.node_label(node);
            let path = match above {
                Some(above) => format!("{above} › {label}"),
                None => label,
            };
            labels.insert(pointer.to_owned(), path.clone());
            out.push((path, pointer.to_owned()));
        }
    });
    out
}
