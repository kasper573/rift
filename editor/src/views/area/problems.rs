//! What the loader finds wrong with an area, where the designer can act on it: counted over
//! its stage, and with a way to go there and, when the problem knows where its module would be
//! fine, to move it there.

use std::collections::BTreeMap;

use engine::core::content::{ContentFile, ErrorPlace, LoadError, table_of};
use engine::core::math::Pos;
use engine::core::units::Meters;
use engine::systems::area::AreaDef;
use engine::systems::area::scene::scene_file;

use super::nodes;
use crate::app::Editor;
use crate::project::RowSelection;
use crate::project::files::{bundle_of, content_holding};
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
            node: (!node.is_empty() && error.file.ends_with(&format!("/{}", scene_name())))
                .then_some(node),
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

    /// The bundle the problem is in, when it is in an area's or a blueprint's files.
    pub fn bundle(&self) -> Option<&str> {
        bundle_of(&self.file)
            .map(|(bundle, _)| bundle)
            .filter(|bundle| {
                engine::core::content::table_of(bundle).is_some_and(|table| {
                    table == AreaDef::TABLE
                        || table == engine::systems::area::blueprint::BlueprintDef::TABLE
                })
            })
    }
}

fn scene_name() -> String {
    scene_file("").trim_start_matches('/').to_owned()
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
        .map(Problem::of)
        .collect()
}

/// The problems in `bundle`'s files.
pub(crate) fn in_bundle(editor: &Editor, bundle: &str) -> Vec<Problem> {
    all(editor)
        .into_iter()
        .filter(|problem| problem.bundle() == Some(bundle))
        .collect()
}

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
    }
}

/// Selects the scene's row at `node` on the page of `bundle`, which looks at where it stands.
pub(crate) fn select_node(editor: &mut Editor, bundle: &str, node: &str) {
    let Some(table) = table_of(bundle) else {
        return;
    };
    let bounds = nodes::bundle_of(editor, bundle).and_then(|read| {
        let module = nodes::module_node(read.nodes(), node)?;
        super::shapes::bounds(&module.module, None)
    });
    if let Some(bounds) = bounds {
        let center = bounds.center();
        let view = editor.views.area.ensure_view(bundle);
        view.camera.target = Pos::new(center.x, center.y);
        view.fitted = true;
    }
    editor.selection = RowSelection::parts(table, bundle, vec![node.to_owned()]);
}

/// Every problem by the thing it is wrong with, a content file or another file of the game.
pub fn by_thing(editor: &Editor) -> BTreeMap<String, Vec<Problem>> {
    let mut things: BTreeMap<String, Vec<Problem>> = BTreeMap::new();
    for problem in all(editor) {
        let thing = content_holding(&problem.file).unwrap_or(&problem.file);
        things.entry(thing.to_owned()).or_default().push(problem);
    }
    things
}

pub(crate) fn move_there(editor: &mut Editor, problem: &Problem) {
    let (Some(bundle), Some(node), Some(to)) =
        (problem.bundle(), problem.node.as_deref(), problem.suggested)
    else {
        return;
    };
    let reader = editor.reader();
    nodes::change_scene(editor, bundle, |scene| {
        let module = &mut scene.module_mut(node)?.module;
        let from = super::shapes::bounds(module, None)?.center();
        module.shift(to.x - from.x, to.y - from.y);
        Some(format!(
            "Move {} to {:.2}, {:.2}",
            reader
                .as_ref()
                .map(|reader| super::shapes::label(module, reader.as_ref()))
                .unwrap_or_default(),
            to.x,
            to.y
        ))
    });
}
