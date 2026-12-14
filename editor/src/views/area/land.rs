//! What a designer does to the land of an area from the stage: generates it from a recipe, as
//! `rift generate` does, and names it, as `rift regions` does, each as one step to undo.
//! Generating runs beside the stage, which stays the designer's: it tells the stage it is on, can
//! be stopped at any, keeps whatever was done meanwhile, and once laid counts what the new ground
//! makes wrong. Naming is quick, and the editor waits on it.

use std::ops::ControlFlow;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Instant;

use engine::core::content::WrittenFiles;
use engine::core::ground::TileKey;
use engine::core::math::{Offset, Pos, Rect, Size};
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::core::work::{WorkKind, WorkStep};
use engine::systems::area::AreaDef;
use engine::systems::area::landform::{
    self, AreaLand, LAND_FOLDER, LandDef, LandId, LandRefused, LandStage, NamedLand,
};
use engine::systems::area::scene::SceneNode;
use engine::systems::region::naming::{self, LandNamesId, NAMED_FOLDER};

use ui::egui::{self, Color32, Pos2, Stroke, Ui};
use ui::{chip, controls, paint, theme};

use super::{AreaFrame, nodes};
use crate::app::{BottomTab, Editor};
use crate::doc::SceneChanges;
use crate::keymap::EditorKey;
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

/// A land being generated beside the stage.
pub struct Generating {
    pub from: GeneratedFrom,
    /// The stage under way, by its place among [`LandStage::ALL`].
    stage: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    running: JoinHandle<Result<Option<Generated>, String>>,
}

/// What a land is generated from: over which area, as it stood when generating began, by which
/// recipe and seed, and since when.
pub struct GeneratedFrom {
    pub bundle: String,
    /// The recipe's name.
    pub recipe: String,
    pub seed: u32,
    began_on: Arc<AreaDef>,
    began: Instant,
}

impl Generating {
    /// The stage under way, and how many there are.
    pub fn stage(&self) -> (LandStage, usize) {
        let at = self
            .stage
            .load(Ordering::Relaxed)
            .min(LandStage::ALL.len() - 1);
        (LandStage::ALL[at], at)
    }

    /// Stops it before its next stage begins, the area left as it was.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn stopping(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// What the designer is told of the last time the land of an area was generated, until the next.
#[derive(Clone, Debug, PartialEq)]
pub enum LandNews {
    /// It could not be generated, why, and the file to open to mend it.
    Refused {
        bundle: String,
        refused: LandRefused,
    },
    /// It was laid: from what seed, how many files of the ground it wrote, and, once the game has
    /// read it, how many problems more the area has on the new ground than it had before.
    Laid {
        bundle: String,
        seed: u32,
        files: usize,
        problems_before: usize,
        generation: u64,
        made_wrong: Option<usize>,
    },
    /// It was stopped, and nothing changed.
    Stopped { bundle: String },
}

impl LandNews {
    pub fn bundle(&self) -> &str {
        match self {
            LandNews::Refused { bundle, .. }
            | LandNews::Laid { bundle, .. }
            | LandNews::Stopped { bundle } => bundle,
        }
    }
}

/// What a stage of generating a land is called while it is under way.
pub fn stage_said(stage: LandStage) -> &'static str {
    match stage {
        LandStage::Ground => "Raising the ground",
        LandStage::Wonders => "Raising its wonders",
        LandStage::Wear => "Wearing it by rain and frost",
        LandStage::Blend => "Blending it into the ground kept",
        LandStage::Liquids => "Laying its liquids",
        LandStage::Grounds => "Laying its terrains",
        LandStage::Lay => "Writing it into the area",
    }
}

/// Tells, under the area's land, of the land being generated over `bundle` or the news of the
/// last time it was: the stage it is on with a way to stop it, why it can't be with the file to
/// open, or what was laid and what the new ground makes wrong.
pub fn status(ui: &mut Ui, editor: &mut Editor, bundle: &str) {
    if let Some(generating) = editor
        .views
        .area
        .generating
        .as_ref()
        .filter(|generating| generating.from.bundle == bundle)
    {
        let (stage, at) = generating.stage();
        let steps = LandStage::ALL.len();
        ui.label(theme::strong(format!(
            "Generating {} from {}",
            file_title(bundle),
            generating.from.recipe
        )));
        ui.label(theme::muted(format!(
            "{} · step {} of {steps}",
            stage_said(stage),
            at + 1
        )));
        paint::progress_line(
            ui,
            egui::vec2(ui.available_width().min(260.0), 3.0),
            at as f32 / steps as f32,
            theme::ACCENT,
        );
        ui.horizontal(|ui| {
            let stopping = generating.stopping();
            if ui
                .add_enabled(!stopping, egui::Button::new("Stop"))
                .clicked()
            {
                generating.stop();
            }
            ui.label(theme::muted(if stopping {
                "Stopping before its next step"
            } else {
                "The stage stays yours meanwhile."
            }));
        });
        ui.ctx().request_repaint();
        return;
    }
    let Some(news) = editor
        .views
        .area
        .land_news
        .clone()
        .filter(|news| news.bundle() == bundle)
    else {
        return;
    };
    match news {
        LandNews::Refused { refused, .. } => {
            chip::colored(ui, "cannot be generated", theme::RAISED, theme::DANGER);
            ui.label(theme::muted(refused.why));
            if let Some(file) = refused.file
                && controls::button(ui, format!("Open {}", file_title(&file))).clicked()
            {
                editor.open_path(&file);
            }
        }
        LandNews::Stopped { .. } => {
            ui.label(theme::muted("Stopped before it was laid: nothing changed."));
        }
        LandNews::Laid {
            seed,
            files,
            made_wrong,
            ..
        } => {
            ui.label(theme::muted(format!(
                "Generated from seed {seed} · {} ground files written · {} undoes it in one step",
                ui::words::thousands(files),
                EditorKey::Undo.name()
            )));
            match made_wrong {
                None => {
                    ui.label(theme::muted("Counting what the new ground makes wrong…"));
                }
                Some(0) => {
                    ui.label(theme::muted(
                        "Everything drawn is kept, and nothing on the new ground is wrong.",
                    ));
                }
                Some(wrong) => {
                    ui.horizontal(|ui| {
                        chip::colored(
                            ui,
                            format!(
                                "{wrong} problem{} on the new ground",
                                ui::words::plural(wrong)
                            ),
                            theme::RAISED,
                            theme::DANGER,
                        );
                        if controls::button(ui, "Show them").clicked() {
                            editor.bottom_tab = BottomTab::Output;
                        }
                    });
                }
            }
        }
    }
}

/// Outlines on the stage what generating `recipe` over the frame's area keeps as it is: the
/// ground sculpted finer than the recipe raises it, with how much of it and of what was drawn
/// is kept.
pub fn kept_overlay(painter: &egui::Painter, frame: &AreaFrame, recipe: LandId, ink: Color32) {
    let (Some(path), nodes::SceneBundle::Area(area)) =
        (frame.reader.path_of(recipe), frame.doc.bundle())
    else {
        return;
    };
    let Some(recipe) = (frame.content.by_path::<LandDef>(path)).map(|id| id.get(&frame.content))
    else {
        return;
    };
    let kept: Vec<Rect<Meters>> = landform::kept_tiles(area, recipe)
        .into_iter()
        .map(|key| {
            let side = TileKey::side(key.level).0;
            let corner = GROUND_ORIGIN
                + Offset::new(f64::from(key.column) * side, f64::from(key.row) * side);
            Rect::new(corner, Size::new(side, side))
        })
        .collect();
    let held = |at: Pos<Meters>| kept.iter().any(|tile| tile.contains(at));
    let stroke = Stroke::new(2.0, ink);
    let mut top: Option<Pos2> = None;
    for tile in &kept {
        let corners = [
            tile.min(),
            Pos::new(tile.max_x(), tile.min_y()),
            tile.max(),
            Pos::new(tile.min_x(), tile.max_y()),
        ];
        for (from, to) in corners.iter().zip(corners.iter().cycle().skip(1)) {
            let middle = from.lerp(*to, 0.5);
            let out = (middle - tile.center()).normalize() * 0.25;
            if held(middle + out) {
                continue;
            }
            let line = frame.canvas.polyline(&[*from, *to]);
            ui::paint::dashed_line(painter, &line, stroke, 8.0, 5.0);
            top = line
                .into_iter()
                .chain(top)
                .min_by(|a, b| a.y.total_cmp(&b.y));
        }
    }
    let drawn = nodes::modules(frame.nodes())
        .iter()
        .filter(|module| !module.pointer.starts_with(&land_folder(frame)))
        .count();
    let said = format!(
        "Kept as it is: {} node{} and {} tile{} you sculpted",
        ui::words::thousands(drawn),
        ui::words::plural(drawn),
        kept.len(),
        ui::words::plural(kept.len())
    );
    let at = top.unwrap_or(frame.canvas.screen.left_top() + egui::vec2(12.0, 64.0));
    frame.labels.chip(at + egui::vec2(0.0, -6.0), said, ink);
}

/// The pointer of the folder of the scene generating lays what lives on the land in, or one no
/// node's pointer begins with where there is none.
fn land_folder(frame: &AreaFrame) -> String {
    frame
        .nodes()
        .iter()
        .position(|node| matches!(node, SceneNode::Folder(folder) if folder.label == LAND_FOLDER))
        .map_or_else(|| "//".to_owned(), |index| format!("/{index}/"))
}

/// Lays the land being generated once it is, and counts what the new ground makes wrong once the
/// game has read it.
pub fn poll(editor: &mut Editor) {
    if editor
        .views
        .area
        .generating
        .as_ref()
        .is_some_and(|generating| generating.running.is_finished())
        && let Some(generating) = editor.views.area.generating.take()
    {
        let Generating { from, running, .. } = generating;
        let done = running
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        let bundle = from.bundle.clone();
        match done {
            Ok(Some(generated)) => lay_generated(editor, from, generated),
            Ok(None) => editor.views.area.land_news = Some(LandNews::Stopped { bundle }),
            Err(why) => editor.toast(format!(
                "Generating the land of {}: {why}",
                file_title(&bundle)
            )),
        }
    }
    let Some(LandNews::Laid {
        bundle,
        problems_before,
        generation,
        made_wrong: None,
        ..
    }) = &mut editor.views.area.land_news
    else {
        return;
    };
    let Some(project) = editor.project.as_ref() else {
        return;
    };
    if project.generation == *generation || !nodes::read_yet(project, bundle) {
        return;
    }
    let bundle = bundle.clone();
    let before = *problems_before;
    let now = super::problems::in_bundle(editor, &bundle).len();
    if let Some(LandNews::Laid { made_wrong, .. }) = &mut editor.views.area.land_news {
        *made_wrong = Some(now.saturating_sub(before));
    }
}

/// Generates the land of the view's area beside the stage: of the recipe `land` when it names
/// one, else of the recipe the area names already. One that can't be generated is refused before
/// anything is done.
fn generate(editor: &mut Editor, view_key: &str, land: Option<LandId>) {
    let bundle = editor.views.area.view(view_key).bundle.clone();
    if let Some(generating) = &editor.views.area.generating {
        editor.toast(format!(
            "The land of {} is being generated already: stop it or wait for it",
            file_title(&generating.from.bundle)
        ));
        return;
    }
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
    let Some(named_land) = area.land else {
        editor
            .toast("The area names no land recipe: arm one on the Land shelf and click the stage");
        return;
    };
    let named = match NamedLand::of(&reader, &area) {
        Ok(named) => named,
        Err(refused) => {
            editor.views.area.land_news = Some(LandNews::Refused { bundle, refused });
            return;
        }
    };
    let recipe = reader
        .path_of(named_land.recipe)
        .map_or("a recipe", file_title)
        .to_owned();
    let (stage, stop) = (
        Arc::new(AtomicUsize::new(0)),
        Arc::new(AtomicBool::new(false)),
    );
    let (stage_told, stop_asked, target) = (stage.clone(), stop.clone(), bundle.clone());
    let began_on = before.clone();
    let running = editor.work.thread(&GENERATING, move || {
        crate::project::background().install(|| {
            let flow = named.generate(&mut area, &mut |at| {
                let place = LandStage::ALL.iter().position(|stage| *stage == at);
                stage_told.store(place.unwrap_or_default(), Ordering::Relaxed);
                if stop_asked.load(Ordering::Relaxed) {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            if flow.is_break() {
                return Ok(None);
            }
            let changed = area.ground_files_changed(&before, &target);
            let written = reader
                .write_only(&target, &area, move |file| changed.contains(file))
                .map_err(|error| error.to_string())?;
            Ok(Some(Generated { area, written }))
        })
    });
    editor.views.area.land_news = None;
    editor.views.area.generating = Some(Generating {
        from: GeneratedFrom {
            bundle,
            recipe,
            seed: named_land.seed,
            began_on,
            began: Instant::now(),
        },
        stage,
        stop,
        running,
    });
}

/// The land generated over an area as it stood when generating began, and the files of its
/// ground that changed.
struct Generated {
    area: AreaDef,
    written: WrittenFiles,
}

/// Lays what generating made over the area as it stands now: its ground and the terrains and
/// liquids it names, and what lives on the land, everything else done meanwhile kept. Refused
/// where the terrains or liquids the area names changed meanwhile, which the new ground's paint
/// would misname.
fn lay_generated(editor: &mut Editor, from: GeneratedFrom, generated: Generated) {
    let GeneratedFrom {
        bundle,
        recipe,
        seed,
        began_on,
        began,
    } = from;
    let (Some(reader), Some(nodes::SceneBundle::Area(now))) =
        (editor.reader(), nodes::bundle_of(editor, &bundle))
    else {
        return;
    };
    if now.terrains != began_on.terrains || now.liquids != began_on.liquids {
        editor.toast(format!(
            "The terrains or liquids of {} changed while its land was generated: generate it again",
            file_title(&bundle)
        ));
        return;
    }
    let Generated {
        area: made,
        written,
    } = generated;
    let mut area = (*now).clone();
    area.land = made.land;
    area.terrains = made.terrains;
    area.liquids = made.liquids;
    area.heights = made.heights;
    area.paint = made.paint;
    area.liquid = made.liquid;
    area.liquid_map = made.liquid_map;
    area.rain = made.rain;
    area.warmth = made.warmth;
    area.scene = made.scene;
    let fields = match reader.write_fields(&bundle, &area) {
        Ok(fields) => fields,
        Err(error) => {
            editor.toast(format!(
                "Generating the land of {}: {error}",
                file_title(&bundle)
            ));
            return;
        }
    };
    let files = written.files.len();
    let label = format!("Generate land from {recipe} over {}", file_title(&bundle));
    let problems_before = super::problems::in_bundle(editor, &bundle).len();
    let shaped = Shaped {
        area,
        written,
        fields,
        told: None,
    };
    if lay(editor, &bundle, &label, LAND_FOLDER, Ok(shaped)) {
        let took = began.elapsed().as_secs_f32();
        editor.settings.generating_took.insert(bundle.clone(), took);
        editor.save_settings();
        let generation = editor
            .project
            .as_ref()
            .map_or(0, |project| project.generation);
        editor.views.area.land_news = Some(LandNews::Laid {
            bundle,
            seed,
            files,
            problems_before,
            generation,
            made_wrong: None,
        });
    }
}

static GENERATING: WorkKind = WorkKind::new("Generating a land", WorkStep::Preparing);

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
