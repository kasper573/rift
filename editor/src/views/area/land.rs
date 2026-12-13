//! What a designer does to the land of an area from the stage: generates it from a recipe, as
//! `rift generate` does, and names it, as `rift regions` does, each as one step to undo. Both lay
//! anew what the area holds, so the editor waits on them, taking no input until they are laid.

use std::sync::Arc;
use std::time::Instant;

use engine::core::content::WrittenFiles;
use engine::systems::area::AreaDef;
use engine::systems::area::landform::{self, AreaLand, LAND_FOLDER, LandId};
use engine::systems::area::scene::SceneNode;
use engine::systems::region::naming::{self, LandNamesId, NAMED_FOLDER};

use super::nodes;
use crate::app::Editor;
use crate::doc::SceneChanges;
use crate::project::{ContentEdit, FileBytes};
use crate::tabs::file_title;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LandAction {
    /// Generate the land the recipe makes over the area, from the area's seed.
    Generate(LandId),
    /// Draw the regions the file of names lays out from the land into the scene.
    Name(LandNamesId),
}

pub fn act(editor: &mut Editor, view_key: &str, action: LandAction) {
    match action {
        LandAction::Generate(land) => generate(editor, view_key, Some(land)),
        LandAction::Name(names) => name(editor, view_key, Some(names)),
    }
}

/// Generates the land of the view's area from the recipe it names.
pub fn generate_view(editor: &mut Editor, view_key: &str) {
    generate(editor, view_key, None);
}

/// Names the land of the view's area as the file of names it names lays it out.
pub fn name_view(editor: &mut Editor, view_key: &str) {
    name(editor, view_key, None);
}

/// Generates the land of the view's area, the editor waiting on it: of the recipe `land` when it
/// names one, else of the recipe the area names already.
fn generate(editor: &mut Editor, view_key: &str, land: Option<LandId>) {
    let bundle = editor.views.area.view(view_key).bundle.clone();
    let (Some(reader), Some(nodes::SceneBundle::Area(before))) =
        (editor.reader(), nodes::bundle_of(editor, &bundle))
    else {
        editor.toast("A blueprint has no ground to generate land on; generate it in an area");
        return;
    };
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
    let label = format!("Generate land from {recipe} over {}", file_title(&bundle));
    let doing = match editor.settings.generating_took.get(&bundle) {
        Some(took) => format!(
            "Laying the ground, its liquids and its life · the last took {} s",
            took.ceil()
        ),
        None => "Laying the ground, its liquids and its life".to_owned(),
    };
    let began = Instant::now();
    let target = bundle.clone();
    editor.run_busy(
        "Generating the land",
        move |progress| -> std::io::Result<Shaped> {
            progress.doing(doing, None);
            landform::generate_named(&reader, &mut area).map_err(std::io::Error::other)?;
            let changed = area.ground_files_changed(&before, &target);
            let written = reader.write_only(&target, &area, move |file| changed.contains(file))?;
            let fields = reader.write_fields(&target, &area)?;
            Ok(Shaped {
                area,
                written,
                fields,
                told: None,
            })
        },
        move |editor, shaped| {
            if lay(editor, &bundle, &label, LAND_FOLDER, shaped) {
                let took = began.elapsed().as_secs_f32();
                editor.settings.generating_took.insert(bundle, took);
                editor.save_settings();
            }
        },
    );
}

/// Names the land of the view's area, the editor waiting on it: as `names` lays it out when it
/// names a file, else as the file the area names already does.
fn name(editor: &mut Editor, view_key: &str, names: Option<LandNamesId>) {
    let bundle = editor.views.area.view(view_key).bundle.clone();
    let (Some(reader), Some(nodes::SceneBundle::Area(before))) =
        (editor.reader(), nodes::bundle_of(editor, &bundle))
    else {
        editor.toast("A blueprint has no land to name; name it in an area");
        return;
    };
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
    let target = bundle.clone();
    editor.run_busy(
        "Naming the land",
        move |progress| -> std::io::Result<Shaped> {
            progress.doing("Drawing the regions it lays out", None);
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
        },
        move |editor, shaped| {
            lay(editor, &bundle, &label, NAMED_FOLDER, shaped);
        },
    );
}

/// The area as work on its land leaves it, with the files of its ground that changed, its
/// fields, and what the designer is told once it is laid.
struct Shaped {
    area: AreaDef,
    written: WrittenFiles,
    fields: (String, Vec<u8>),
    told: Option<String>,
}

/// Lays what work on the land of `bundle` made as the step `label`, its scene's `folder` in place
/// of what that folder held; whether it was laid.
fn lay(
    editor: &mut Editor,
    bundle: &str,
    label: &str,
    folder: &str,
    shaped: std::io::Result<Shaped>,
) -> bool {
    let shaped = match shaped {
        Ok(shaped) => shaped,
        Err(error) => {
            editor.toast(format!("{label}: {error}"));
            return false;
        }
    };
    let (Some(reader), Some(nodes::SceneBundle::Area(before))) =
        (editor.reader(), nodes::bundle_of(editor, bundle))
    else {
        return false;
    };
    let mut edit = ContentEdit::new(label.to_owned());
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
        edit.change_scene(&reader, bundle, shaped, SceneChanges::default());
    } else if let Err(why) = shaped.write_in(&mut edit, &reader, bundle, |scene, _| {
        let mut tree = nodes::SceneTree::new(scene);
        tree.remove(&stood);
        tree.append("", laid);
    }) {
        editor.toast(format!("{label}: {why}"));
        return false;
    }
    if !editor.apply(edit) {
        return false;
    }
    if let Some(told) = told {
        editor.toast(told);
    }
    true
}
