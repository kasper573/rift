//! What a designer does to the land of an area from the stage: raises it from a recipe, as
//! `rift raise` does, and names it, as `rift regions` does, each beside the work and as one
//! step to undo.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use bevy::tasks::Task;
use bevy::tasks::futures::check_ready;
use engine::core::content::WrittenFiles;
use engine::core::work::{WorkKind, WorkStep};
use engine::systems::area::AreaDef;
use engine::systems::area::landform::{self, AreaLand, LAND_FOLDER, LandId};
use engine::systems::area::scene::SceneNode;
use engine::systems::region::naming::{self, LandNamesId, NAMED_FOLDER};

use super::nodes;
use crate::app::Editor;
use crate::doc::SceneChanges;
use crate::project::{ContentEdit, FileBytes};
use crate::tabs::file_title;

/// The land of an area raised from its recipe.
pub static RAISING: WorkKind = WorkKind::new("Raising the land", WorkStep::Refining);

/// The regions of an area drawn from its land.
pub static NAMING: WorkKind = WorkKind::new("Naming the land", WorkStep::Refining);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LandAction {
    /// Raise the land the recipe makes over the area, from the area's seed.
    Raise(LandId),
    /// Draw the regions the file of names lays out from the land into the scene.
    Name(LandNamesId),
}

/// What is done to the land beside the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LandWorkKind {
    Raise,
    Name,
}

impl LandWorkKind {
    pub fn says(self) -> &'static str {
        match self {
            LandWorkKind::Raise => "Raising the land",
            LandWorkKind::Name => "Naming the land",
        }
    }

    /// The folder of the scene the work lays what it makes into, in place of what it laid
    /// there before.
    fn folder(self) -> &'static str {
        match self {
            LandWorkKind::Raise => LAND_FOLDER,
            LandWorkKind::Name => NAMED_FOLDER,
        }
    }
}

/// Work on the land under way beside the work: what it makes once it is done, whether it was
/// cancelled, and when it began.
pub struct LandWork {
    pub kind: LandWorkKind,
    label: String,
    task: Task<std::io::Result<Shaped>>,
    cancelled: Arc<AtomicBool>,
    pub began: Instant,
}

impl LandWork {
    pub fn label(&self) -> &str {
        &self.label
    }

    /// Cancels the work: what it makes is never laid.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }
}

/// The area as work on its land leaves it, with the files of its ground that changed, its
/// fields, and what the designer is told once it is laid.
struct Shaped {
    area: AreaDef,
    written: WrittenFiles,
    fields: (String, Vec<u8>),
    told: Option<String>,
}

pub fn act(editor: &mut Editor, view_key: &str, action: LandAction) {
    match action {
        LandAction::Raise(land) => raise(editor, view_key, Some(land)),
        LandAction::Name(names) => name(editor, view_key, Some(names)),
    }
}

/// Raises the land of the view's area from the recipe it names.
pub fn raise_view(editor: &mut Editor, view_key: &str) {
    raise(editor, view_key, None);
}

/// Names the land of the view's area as the file of names it names lays it out.
pub fn name_view(editor: &mut Editor, view_key: &str) {
    name(editor, view_key, None);
}

/// Raises the land of the view's area beside the work: of the recipe `land` when it names one,
/// else of the recipe the area names already.
fn raise(editor: &mut Editor, view_key: &str, land: Option<LandId>) {
    let bundle = editor.views.area.view(view_key).bundle.clone();
    let (Some(reader), Some(nodes::SceneBundle::Area(before))) =
        (editor.reader(), nodes::bundle_of(editor, &bundle))
    else {
        editor.toast("A blueprint has no ground to raise land on; raise it in an area");
        return;
    };
    if busy(editor, view_key) {
        return;
    }
    let mut area = (*before).clone();
    if let Some(recipe) = land {
        area.land = Some(AreaLand {
            recipe,
            seed: before.land.map_or(1, |named| named.seed),
        });
    }
    let Some(named) = area.land else {
        editor
            .toast("The area names no land recipe: arm one on the Land shelf and click the stage");
        return;
    };
    let recipe = reader
        .path_of(named.recipe)
        .map_or("a recipe", file_title)
        .to_owned();
    let label = format!("Raise {recipe} over {}", file_title(&bundle));
    let target = bundle;
    let cancelled = Arc::new(AtomicBool::new(false));
    let task = editor.work.spawn(&RAISING, async move {
        landform::raise_named(&reader, &mut area).map_err(std::io::Error::other)?;
        let changed = area.ground_files_changed(&before, &target);
        let written = reader.write_only(&target, &area, move |file| changed.contains(file))?;
        let fields = reader.write_fields(&target, &area)?;
        Ok(Shaped {
            area,
            written,
            fields,
            told: None,
        })
    });
    editor.views.area.view_mut(view_key).land_work = Some(LandWork {
        kind: LandWorkKind::Raise,
        label,
        task,
        cancelled,
        began: Instant::now(),
    });
}

/// Names the land of the view's area beside the work: as `names` lays it out when it names a
/// file, else as the file the area names already does.
fn name(editor: &mut Editor, view_key: &str, names: Option<LandNamesId>) {
    let bundle = editor.views.area.view(view_key).bundle.clone();
    let (Some(reader), Some(nodes::SceneBundle::Area(before))) =
        (editor.reader(), nodes::bundle_of(editor, &bundle))
    else {
        editor.toast("A blueprint has no land to name; name it in an area");
        return;
    };
    if busy(editor, view_key) {
        return;
    }
    let mut area = (*before).clone();
    area.names = names.or(area.names);
    let Some(named) = area.names else {
        editor
            .toast("The area names no land names: arm one on the Places shelf and click the stage");
        return;
    };
    let file = reader
        .path_of(named)
        .map_or("its names", file_title)
        .to_owned();
    let label = format!("Name the land of {} by {file}", file_title(&bundle));
    let target = bundle;
    let cancelled = Arc::new(AtomicBool::new(false));
    let task = editor.work.spawn(&NAMING, async move {
        let named = naming::name_named(&reader, &mut area).map_err(std::io::Error::other)?;
        let fields = reader.write_fields(&target, &area)?;
        let left_out: Vec<String> = named.left_out.into_iter().map(|key| key.0).collect();
        Ok(Shaped {
            area,
            written: WrittenFiles::default(),
            fields,
            told: (!left_out.is_empty()).then(|| {
                format!(
                    "No land to grow on, so left out: {}",
                    ui::words::join_and(&left_out)
                )
            }),
        })
    });
    editor.views.area.view_mut(view_key).land_work = Some(LandWork {
        kind: LandWorkKind::Name,
        label,
        task,
        cancelled,
        began: Instant::now(),
    });
}

/// Whether work on the land of the view's area is under way already, saying so when it is.
fn busy(editor: &mut Editor, view_key: &str) -> bool {
    let Some(work) = &editor.views.area.view(view_key).land_work else {
        return false;
    };
    let says = format!("{} already", work.kind.says());
    editor.toast(says);
    true
}

/// Lays what work on the land made once it is done, as one step, and keeps how long a raise
/// took for the estimate the next one shows.
pub fn poll(editor: &mut Editor, view_key: &str) {
    let view = editor.views.area.view_mut(view_key);
    let Some(work) = &mut view.land_work else {
        return;
    };
    let Some(shaped) = check_ready(&mut work.task) else {
        return;
    };
    let Some(work) = view.land_work.take() else {
        return;
    };
    let bundle = view.bundle.clone();
    if work.cancelled.load(Ordering::Acquire) {
        editor.toast(format!(
            "{} was cancelled, and nothing of it was laid",
            work.kind.says()
        ));
        return;
    }
    let shaped = match shaped {
        Ok(shaped) => shaped,
        Err(error) => {
            editor.toast(format!("{}: {error}", work.label));
            return;
        }
    };
    let (Some(reader), Some(nodes::SceneBundle::Area(before))) =
        (editor.reader(), nodes::bundle_of(editor, &bundle))
    else {
        return;
    };
    let mut edit = ContentEdit::new(work.label.clone());
    let Shaped {
        mut area,
        written,
        fields,
        told,
    } = shaped;
    for (file, bytes) in written.files.into_iter().chain([fields]) {
        edit.write(file, FileBytes::from(bytes));
    }
    for file in written.removed {
        edit.remove(file);
    }
    let folder = work.kind.folder();
    let of_the_land =
        |node: &SceneNode| matches!(node, SceneNode::Folder(held) if held.label == folder);
    let laid: Vec<SceneNode> = area
        .scene
        .iter()
        .filter(|node| of_the_land(node))
        .cloned()
        .collect();
    let stood: Vec<String> = before
        .scene
        .iter()
        .enumerate()
        .filter(|(_, node)| of_the_land(node))
        .map(|(place, _)| format!("/{place}"))
        .collect();
    area.scene = before.scene.clone();
    let shaped = nodes::SceneBundle::Area(Arc::new(area));
    if laid.is_empty() && stood.is_empty() {
        edit.change_scene(&reader, &bundle, shaped, SceneChanges::default());
    } else if let Err(why) = shaped.write_in(&mut edit, &reader, &bundle, |scene, _| {
        let mut tree = nodes::SceneTree::new(scene);
        tree.remove(&stood);
        tree.append("", laid);
    }) {
        editor.toast(format!("{}: {why}", work.label));
        return;
    }
    if !editor.apply(edit) {
        return;
    }
    if let Some(told) = told {
        editor.toast(told);
    }
    if work.kind == LandWorkKind::Raise {
        let took = work.began.elapsed().as_secs_f32();
        editor.settings.raises_took.insert(bundle, took);
        editor.save_settings();
    }
}
