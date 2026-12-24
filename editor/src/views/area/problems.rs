//! What the loader finds wrong with an area, where the designer can act on it: counted over
//! its stage, and with a way to go there and, when the problem knows where its module would be
//! fine, to move it there.

use std::collections::{HashMap, HashSet};

use engine::core::content::{
    Content, ContentFile, ContentProblem, ErrorPlace, LoadError, RULES_FILE, fields_file, table_of,
};
use engine::core::geometry::inside_outline;
use engine::core::math::Pos;
use engine::core::script::{OwnerRow, Scripts};
use engine::core::units::Meters;
use engine::systems::GameSettings;
use engine::systems::area::scene::{SceneNode, scene_file};
use engine::systems::area::thing::Thing;
use engine::systems::area::{
    self, AREA_RUNNER, AreaDef, AreaId, AreaModule, AreaPlace, OBJECT_RUNNER, Warps,
};
use engine::systems::area_instance::EntersInstance;
use engine::systems::npc::{NPC_RUNNER, NpcId};

use super::{nodes, warps};
use crate::app::Editor;
use crate::forms::metres;
use crate::landing::PagePlace;
use crate::project::files::bundle_of;
use crate::project::{RowSelection, scene_kept_in};
use crate::scene_graph;
use crate::tabs::EditorPage;

/// A problem the loader found, placed for the editor: the file and the scene node it is on, and the
/// spot it suggests when it names one.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub file: String,
    pub pointer: String,
    pub text: String,
    pub node: Option<String>,
    pub suggested: Option<Pos<Meters>>,
}

impl Problem {
    pub fn of(error: &LoadError) -> Problem {
        let pointer = match &error.at {
            ErrorPlace::Json { pointer, .. } => pointer.clone(),
            _ => String::new(),
        };
        let node = scene_graph::node_pointer(&pointer);
        Problem {
            file: error.file.clone(),
            pointer,
            text: error.problem.to_string(),
            node: (!node.is_empty() && scene_kept_in(&error.file).is_some()).then_some(node),
            suggested: error.problem.spot,
        }
    }

    /// Whether the problem says where what it is on would be fine.
    pub(crate) fn movable(&self) -> bool {
        self.bundle().is_some() && self.node.is_some() && self.suggested.is_some()
    }

    /// The field the problem is on, in words: the last named step of where it is.
    pub fn field(&self) -> String {
        self.pointer
            .rsplit('/')
            .find(|step| !step.is_empty() && step.parse::<usize>().is_err())
            .map(|step| step.replace('_', " "))
            .unwrap_or_default()
    }

    /// The bundle the problem is in, when it is in an area's or a saved group's files.
    pub fn bundle(&self) -> Option<&str> {
        bundle_of(&self.file)
            .map(|(bundle, _)| bundle)
            .filter(|bundle| {
                engine::core::content::table_of(bundle).is_some_and(|table| {
                    table == AreaDef::TABLE
                        || table == engine::systems::area::group::GroupDef::TABLE
                })
            })
    }
}

/// Every problem the last load found: what the folder doesn't load for, and what is wrong
/// with the world it loads as.
pub fn all(editor: &Editor) -> Vec<Problem> {
    let Some(project) = &editor.project else {
        return Vec::new();
    };
    let refused = project.report.iter().flat_map(|report| &report.errors);
    refused
        .chain(project.gaps.iter())
        .chain(project.flaws.iter())
        .chain(project.hints.iter())
        .map(Problem::of)
        .collect()
}

/// The rule the hints on the doors of an area go by: what `found` tells is the hint in words.
pub(crate) const DOOR_HINT: &str = "door";

/// What is worth a look about the doors of every area of `content` and stops nothing: a door
/// players can't see, an arrival a door there sends straight on, an area nothing in the game leads
/// to, and one there is no way back from.
pub(crate) fn door_hints(content: &Content) -> Vec<LoadError> {
    let settings = content.try_built::<GameSettings>();
    let start = settings.map(|settings| settings.start.area);
    let select = settings.and_then(|settings| settings.interface.character_select_area);
    let mut doors: Vec<Door> = Vec::new();
    for (area, def) in content.table::<AreaDef>().iter() {
        let mut marks: Vec<Pos<Meters>> = Vec::new();
        let mut found: Vec<Door> = Vec::new();
        nodes::walk(&def.scene, &mut |pointer, node| {
            let SceneNode::Module(module) = node else {
                return;
            };
            if let AreaModule::Thing(Thing {
                prop: Some(_), at, ..
            }) = module.as_ref()
            {
                marks.push(*at);
            }
            let does = module.behaviour().unwrap_or_default();
            let leads: Vec<(AreaId, Pos<Meters>)> = warps::warp_destinations(&does, content)
                .into_iter()
                .filter_map(|(path, at)| Some((content.by_path::<AreaDef>(&path)?, at)))
                .collect();
            if let (AreaModule::Place(place), false) = (module.as_ref(), leads.is_empty()) {
                let group = nodes::place_of(pointer)
                    .and_then(|(folder, _)| nodes::node(&def.scene, folder))
                    .and_then(SceneNode::name);
                found.push(Door {
                    area,
                    pointer: pointer.to_owned(),
                    name: (group.map(str::to_owned))
                        .or_else(|| place.name.clone())
                        .unwrap_or_else(|| "the door".to_owned()),
                    place,
                    leads,
                    marked: false,
                });
            }
        });
        for door in &mut found {
            let reach =
                (door.place.bounds()).map(|bounds| bounds.inflate(BY_THE_DOOR, BY_THE_DOOR));
            door.marked = reach.is_some_and(|reach| marks.iter().any(|at| reach.contains(*at)));
        }
        doors.append(&mut found);
    }
    let mut hints = Vec::new();
    let mut hint = |area: AreaId, pointer: &str, said: String| {
        let path = area.path(content);
        hints.push(LoadError {
            file: match pointer {
                "" => fields_file(path),
                _ => scene_file(path),
            },
            at: ErrorPlace::Json {
                line: 0,
                column: 0,
                pointer: pointer.to_owned(),
            },
            problem: ContentProblem::new(DOOR_HINT, said, String::new()).flaw(),
        });
    };
    for door in &doors {
        if !door.marked {
            hint(
                door.area,
                &door.pointer,
                format!("players can't see {}", door.name),
            );
        }
        for (to, at) in &door.leads {
            let sent_on = doors.iter().find(|there| {
                there.area == *to
                    && (there.place.outlines.iter()).any(|outline| inside_outline(outline, *at))
            });
            if let Some(there) = sent_on {
                let said = format!(
                    "whoever arrives through {} is sent straight on by {}",
                    door.name, there.name
                );
                hint(door.area, &door.pointer, said);
            }
        }
    }
    let ways = ways(content);
    for (area, def) in content.table::<AreaDef>().iter() {
        let way_in = (ways.iter()).any(|way| way.to == area && way.from != Some(area));
        let way_out = def.private.is_some()
            || (ways.iter()).any(|way| way.to != area && way.from.is_none_or(|from| from == area));
        if !way_in && Some(area) != start && Some(area) != select {
            hint(area, "", format!("nobody can reach {}", def.name));
        } else if way_in && !way_out {
            hint(area, "", format!("there is no way back from {}", def.name));
        }
    }
    hints
}

/// Something that may take a player to an area.
struct Way {
    /// The area it is taken in: none for what a player may do anywhere, as a skill or an item, or
    /// for someone no area places.
    from: Option<AreaId>,
    to: AreaId,
}

/// Every way the game may take a player from one area to another: each step that sends them
/// somewhere or into a copy of their party's own, whoever does it, and each leaving of such a
/// copy, which its player may do at any time.
fn ways(content: &Content) -> Vec<Way> {
    let Some(scripts) = content.try_built::<Scripts>() else {
        return Vec::new();
    };
    let mut lives_in: HashMap<NpcId, HashSet<AreaId>> = HashMap::new();
    for area in content.ids::<AreaDef>() {
        for npc in area::npcs(area::placed(content, area)) {
            lives_in.entry(npc).or_default().insert(area);
        }
    }
    let taken = |runner: OwnerRow, to: AreaId| -> Vec<Way> {
        let from: Vec<Option<AreaId>> = match runner.kind {
            AREA_RUNNER | OBJECT_RUNNER => vec![Some(runner.id())],
            NPC_RUNNER if let Some(areas) = lives_in.get(&runner.id()) => {
                areas.iter().copied().map(Some).collect()
            }
            _ => vec![None],
        };
        from.into_iter().map(|from| Way { from, to }).collect()
    };
    let sent = (scripts.reaching::<Warps>().into_iter())
        .flat_map(|warps| taken(warps.row, warps.reach.0.area));
    let entered = (scripts.reaching::<EntersInstance>().into_iter()).flat_map(|enters| {
        let EntersInstance { to, return_to } = enters.reach;
        let left = Way {
            from: Some(to.area),
            to: return_to.area,
        };
        taken(enters.row, to.area).into_iter().chain([left])
    });
    sent.chain(entered).collect()
}

/// A place of an area that sends whoever enters it elsewhere.
struct Door<'a> {
    area: AreaId,
    pointer: String,
    name: String,
    place: &'a AreaPlace,
    /// Where it sends them: the area and the spot.
    leads: Vec<(AreaId, Pos<Meters>)>,
    /// Whether a thing players see stands by it.
    marked: bool,
}

/// How far from a door's place its mark may stand, in metres.
const BY_THE_DOOR: f64 = 1.0;

/// Opens where the problem is: the bundle's view with its node selected, or the row's own tab.
pub(crate) fn go_to(editor: &mut Editor, problem: &Problem) {
    if let Some(bundle) = problem.bundle() {
        if let Some(table) = table_of(bundle) {
            editor.open_page(EditorPage::for_row(table, bundle));
        }
        if let Some(node) = &problem.node {
            select_node(editor, bundle, node);
        }
        return;
    }
    if let Some((table, key)) = crate::project::files::content_of(&problem.file) {
        let (table, key) = (table.to_owned(), key.to_owned());
        editor.open_row(&table, &key);
        return;
    }
    if problem.file == RULES_FILE {
        let place = PagePlace {
            file: problem.file.clone(),
            pointer: problem.pointer.clone(),
        };
        editor.open_at(&place, false);
    }
}

/// Selects the scene's row at `node` on the page of `bundle`, which looks at where it stands.
pub(crate) fn select_node(editor: &mut Editor, bundle: &str, node: &str) {
    let Some(table) = table_of(bundle) else {
        return;
    };
    let bounds = nodes::bundle_of(editor, bundle).and_then(|read| {
        let module = nodes::module(read.nodes(), node)?;
        super::shapes::bounds(module, None)
    });
    if let Some(bounds) = bounds {
        let view = editor.views.area.ensure_view(bundle);
        view.camera.frame(bounds.inflate(1.0, 1.0));
        view.fitted = true;
    }
    editor.selection = RowSelection::parts(table, bundle, vec![node.to_owned()]);
}

pub(crate) fn move_there(editor: &mut Editor, problem: &Problem) {
    let (Some(bundle), Some(node), Some(to)) =
        (problem.bundle(), problem.node.as_deref(), problem.suggested)
    else {
        return;
    };
    let (reader, names) = (editor.reader(), editor.shown_names());
    nodes::change_scene(editor, bundle, |scene| {
        let module = scene.module_mut(node)?;
        let from = super::shapes::bounds(module, None)?.center();
        module.shift(to.x - from.x, to.y - from.y);
        Some(format!(
            "Move {} to {}, {}",
            reader
                .as_ref()
                .map(|reader| super::shapes::label(module, reader.as_ref(), names.as_ref()))
                .unwrap_or_default(),
            metres(to.x),
            metres(to.y)
        ))
    });
}
