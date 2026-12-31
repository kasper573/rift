//! The prop view: the prop turning on a stage of the game's first terrain, the ground it takes up
//! shaped from above with handles or fitted to its model, and what the loader makes of its model.

pub(crate) mod cards;
pub(crate) mod doubt;
pub mod footprint;
pub mod turntable;

use std::sync::Arc;

use engine::core::content::Content;
use engine::core::content::ContentFile;
use engine::core::content::files::part_file;
use engine::core::content::gltf::{self, Triangle};
use engine::core::content::media;
use engine::core::math::Pos;
use engine::core::units::{Meters, Radians};
use engine::systems::area::Pictured;
use engine::systems::area::prop::{EffectPoint, Footprint, PropDef};
use engine::systems::player;
use ui::egui::{self, Ui};
use ui::{chip, field, space, words};

use super::area::camera::OrbitCamera;
use super::stage::{self, StageState, StageToggle};
use crate::app::Editor;
use crate::does::run;
use crate::import::model::{Face, Fit, Model};
use crate::import::taking::{not_a_prop, taken_in};
use crate::names::title_of_file;
use crate::project::{ContentEdit, FileStamp, files};
use crate::row_form;
use crate::shell;
use crate::views::ViewMap;

#[derive(Default)]
pub struct PropViews {
    pub views: ViewMap<PropView>,
}

pub struct PropView {
    pub stage: StageState,
    pub top: OrbitCamera,
    pub drag: Option<footprint::Drag>,
    /// The corners of the outline being drawn anew.
    pub drawing: Option<Vec<Pos<Meters>>>,
    /// Whether a click on a piece of the model has it give off light, or stops it.
    pub glowing: bool,
    /// The effect whose point is being dragged, by its place in the prop's list, and where the
    /// drag has it so far.
    effect_point: Option<(usize, EffectPoint)>,
    geometry: Option<Arc<Geometry>>,
}

/// What the editor read of a prop's model, kept until the model changes.
pub struct Geometry {
    /// The version of the model's file it was read from.
    pub stamp: FileStamp,
    pub triangles: Vec<Triangle>,
    /// How it is set right, and the names of its materials.
    pub fit: Fit,
    pub materials: Vec<String>,
    /// The files its model draws with.
    pub pictures: Vec<String>,
    model: Model,
}

pub fn show(editor: &mut Editor, ui: &mut Ui, key: &str) {
    row_form::page_after(editor, ui, PropDef::TABLE, key, |editor, ui| {
        ensure_view(editor, key);
        if let Some(Ok(row)) = editor.read::<PropDef>(key) {
            cards::show(editor, ui, key, &row);
        } else if without_model(editor, key).is_some() {
            cards::lacks_model(editor, ui, key);
        }
    });
    let Some(row) = super::read_beside::<PropDef>(editor, ui, key) else {
        return;
    };
    ensure_view(editor, key);
    egui::Frame::new()
        .inner_margin(crate::widgets::VIEW_PADDING)
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            shell::preview_heading(ui);
            run::player_at_foot(editor, ui, PropDef::TABLE, key);
            let height = ui.available_height();
            let turntable = egui::Vec2::new(ui.available_width(), (height * 0.55).max(120.0));
            run::seen(
                editor,
                ui,
                (PropDef::TABLE, key),
                turntable,
                |editor, ui| {
                    turntable::show(editor, ui, key, &row, turntable);
                },
            );
            stage::bar(
                ui,
                &mut editor.views.toggles,
                &[StageToggle::Turning, StageToggle::Person],
                |_| {},
            );
            space::group(ui);
            footprint::show(editor, ui, key, &row, ui.available_size());
        });
    editor.foot.left.push(footprint::describe(&row.footprint));
    editor.foot.left.push(
        "right drag turns · wheel zooms · drag the handles from above, and the point of an effect \
         on the model · drop a .glb to replace the \
         model"
            .to_owned(),
    );
}

/// A view for the prop at `key`, framed on its model, when none is open yet.
pub fn ensure_view(editor: &mut Editor, key: &str) {
    if editor.views.prop.views.contains(key) {
        return;
    }
    // The camera looks at the foot, so all of the model is seen from as far off as its farthest
    // corner asks for.
    let radius =
        model_bounds(editor, key).map_or(1.0, |(min, max)| min.abs().max(max.abs()).length());
    let stage = StageState::framing(f64::from(radius));
    let mut top = OrbitCamera {
        yaw: Radians(0.0),
        ..stage.camera
    };
    top.top_down();
    editor.views.prop.views.insert(
        key,
        PropView {
            stage,
            top,
            drag: None,
            drawing: None,
            glowing: false,
            effect_point: None,
            geometry: None,
        },
    );
}

/// Fits the outline of the prop at `key` round its model's base.
pub fn fit_to_mesh(editor: &mut Editor, key: &str) -> bool {
    let Some(Ok(row)) = editor.read::<PropDef>(key) else {
        return false;
    };
    let Some(geometry) = geometry(editor, key) else {
        {
            let named = editor.name_of(key);
            editor.warn(format!("{named} has no model to fit to"));
        }
        return false;
    };
    let Some(tall) = walker(editor) else {
        editor.warn("The game must load before an outline is fitted to its character's height");
        return false;
    };
    let Some(footprint) = Footprint::fitted(&geometry.triangles, tall) else {
        editor.warn(format!(
            "{}'s model has no ground to stand on",
            title_of_file(key)
        ));
        return false;
    };
    let mut prop = (*row).clone();
    prop.footprint = footprint;
    let named = editor.name_of(key);
    editor.write_content(&format!("Fit {named}'s outline to its model"), key, &prop)
}

/// Gives the prop at `key` the outline `footprint`, as one step.
pub fn shape(editor: &mut Editor, key: &str, footprint: Footprint) -> bool {
    let named = editor.name_of(key);
    editor.change(
        ContentEdit::new(format!("Shape {named}'s outline")),
        key,
        |prop: &mut PropDef| {
            prop.footprint = footprint;
            Ok(())
        },
    )
}

/// Has the effect at `index` of the prop at `key` play at `point` of its model, as one step.
pub fn play_at(editor: &mut Editor, key: &str, index: usize, point: EffectPoint) -> bool {
    let named = editor.name_of(key);
    editor.change(
        ContentEdit::new(format!("Move an effect of {named}")),
        key,
        |prop: &mut PropDef| {
            if let Some(effect) = prop.effects.get_mut(index) {
                effect.at = Some(point);
            }
            Ok(())
        },
    )
}

/// Gives the prop at `key` the model `bytes`, a glTF binary, set right as the one it had was. An
/// outline fitted to the old model is fitted to the new one in the same step.
pub fn replace_model(editor: &mut Editor, key: &str, bytes: Vec<u8>) -> bool {
    let read = Model::read(&bytes).and_then(|model| match not_a_prop(&model) {
        Some(why) => Err(why),
        None => Ok(model),
    });
    let mut model = match read {
        Ok(model) => model,
        Err(why) => {
            editor.warn(format!("It can't be the model: {why}"));
            return false;
        }
    };
    if let Some(geometry) = geometry(editor, key) {
        model.set_fit(geometry.fit);
    }
    let named = editor.name_of(key);
    let edit = ContentEdit::new(match without_model(editor, key) {
        Some(_) => format!("Give {named} its model"),
        None => format!("Replace {named}'s model"),
    });
    write_model(editor, key, model, edit)
}

/// Turns, sizes and lifts the model of the prop at `key` as `fit` says.
pub fn set_right(editor: &mut Editor, key: &str, fit: Fit) -> bool {
    let Some(geometry) = geometry(editor, key) else {
        return false;
    };
    let mut model = geometry.model.clone();
    model.set_fit(fit);
    let was = geometry.fit;
    let set: Vec<String> = [
        ("Turn", was.turn != fit.turn),
        ("Size", was.scale != fit.scale),
        ("Lift", was.lift != fit.lift),
    ]
    .into_iter()
    .filter(|(_, changed)| *changed)
    .map(|(field, _)| field.to_owned())
    .collect();
    let label = format!("{} · {}", editor.name_of(key), words::join_and(&set));
    write_model(editor, key, model, ContentEdit::new(label).merging())
}

/// Has the piece of the model of the prop at `key` that `face` is of give off light, or no more
/// where all of it does.
pub fn glow(editor: &mut Editor, key: &str, face: Face) -> bool {
    let Some(geometry) = geometry(editor, key) else {
        return false;
    };
    let mut model = geometry.model.clone();
    let piece = model.piece_of(face);
    let mut glowing = model.glowing();
    if piece.is_subset(&glowing) {
        glowing.retain(|face| !piece.contains(face));
    } else {
        glowing.extend(piece);
    }
    model.set_glowing(&glowing);
    let label = format!("Change what of {} glows", editor.name_of(key));
    write_model(editor, key, model, ContentEdit::new(label))
}

/// The file the model of the prop or the body at `key` lies in.
pub(crate) fn model_file(key: &str) -> String {
    part_file(key, ".glb")
}

/// The prop at `key` as its file has it, where it doesn't read for want of a model.
fn without_model(editor: &Editor, key: &str) -> Option<Arc<PropDef>> {
    let project = editor.project.as_ref()?;
    let lacks = project.read::<PropDef>(key).err()?;
    if project.files.contains(&model_file(key)) || !super::only_lacks(&lacks) {
        return None;
    }
    let prop = project.reader().row_from_json(&*project.laid_json(key)?);
    prop.ok().map(Arc::new)
}

/// Writes `model` as that of the prop at `key` in `edit`. The outline follows it while it is the
/// one fitted to the model there was, or there was no model.
fn write_model(editor: &mut Editor, key: &str, model: Model, mut edit: ContentEdit) -> bool {
    let whole = editor.read::<PropDef>(key).and_then(Result::ok);
    let Some(row) = whole.or_else(|| without_model(editor, key)) else {
        return false;
    };
    let path = model_file(key);
    let follows = walker(editor)
        .filter(|tall| row.model.is_none() || is_fitted(editor, key, &row.footprint, *tall));
    let Some(project) = editor.project.as_ref() else {
        return false;
    };
    let taken = match taken_in(&project.files, &path, model) {
        Ok(taken) => taken,
        Err(why) => {
            editor.warn(format!("It can't be the model: {why}"));
            return false;
        }
    };
    let triangles = gltf::triangles(&taken.glb).unwrap_or_default();
    let written = files::hash(&taken.glb);
    match follows.map(|tall| Footprint::fitted(&triangles, tall)) {
        Some(Some(footprint)) => {
            let mut prop = (*row).clone();
            prop.footprint = footprint;
            if let Err(reason) = edit.write_content(project, key, &prop) {
                editor.warn(reason);
                return false;
            }
        }
        Some(None) => editor.warn(format!(
            "{}'s new model has no ground to stand on: its outline is kept as it was",
            title_of_file(key)
        )),
        None => {}
    }
    taken.write(&mut edit, &path);
    if follows.is_none() && !row.footprint.is_none() {
        let was = geometry(editor, key).map(|geometry| geometry.triangles.clone());
        let shaped_anew = was.is_some_and(|was| was != triangles);
        if shaped_anew || doubt::is_open(editor, key, &row.footprint) == Some(true) {
            doubt::ask(editor, key, written, &row.footprint);
        }
    }
    editor.apply(edit)
}

/// Whether `footprint` is the outline fitted to the model the prop at `key` has now.
fn is_fitted(editor: &mut Editor, key: &str, footprint: &Footprint, tall: Meters) -> bool {
    let geometry = geometry(editor, key);
    let fitted = geometry.and_then(|geometry| Footprint::fitted(&geometry.triangles, tall));
    fitted.is_some_and(|fitted| fitted == *footprint)
}

/// The triangles of the model of the prop at `key`, read again when the model changes.
pub fn geometry(editor: &mut Editor, key: &str) -> Option<Arc<Geometry>> {
    let project = editor.project.as_ref()?;
    let row = project.read::<PropDef>(key).ok()?;
    let path = row.model.as_ref()?.path();
    let stamp = project.files.stamp_of(&path)?;
    ensure_view(editor, key);
    if let Some(known) = &editor.views.prop.views.view(key).geometry
        && known.stamp == stamp
    {
        return Some(known.clone());
    }
    let files = &editor.project.as_ref()?.files;
    let bytes = files.get(&path)?;
    let triangles = gltf::triangles(&bytes).ok()?;
    let model = Model::read(&bytes).ok()?;
    let mut pictures: Vec<String> = Vec::new();
    for (_, picture) in media::images_named(&path, &bytes) {
        if !pictures.contains(&picture) {
            pictures.push(picture);
        }
    }
    let geometry = Arc::new(Geometry {
        stamp,
        pictures,
        triangles,
        fit: model.fit().unwrap_or_default(),
        materials: model.materials(),
        model,
    });
    editor.views.prop.views.view_mut(key).geometry = Some(geometry.clone());
    Some(geometry)
}

/// How tall the game's player stands, once the game has loaded: what of a model a footprint is
/// fitted round.
pub(crate) fn walker(editor: &Editor) -> Option<Meters> {
    let content = editor.project.as_ref()?.content.as_ref()?;
    Some(player::stature(content))
}

/// The box the model of the prop at `key` fits in, as the loader measured it.
pub(crate) fn model_bounds(
    editor: &Editor,
    key: &str,
) -> Option<(bevy::math::Vec3, bevy::math::Vec3)> {
    let project = editor.project.as_ref()?;
    let content = project.content.as_ref()?;
    let row = project.read::<PropDef>(key).ok()?;
    let info = content.model(&row.model.as_ref()?.path())?;
    Some((info.bounds.min, info.bounds.max))
}

/// The picture of the prop at `key` on its stage, made again when the project's content moves.
pub(super) fn picture(editor: &mut Editor, key: &str) -> Option<stage::StageStands> {
    let pictured = pictured(editor.loaded().as_ref()?, key)?;
    ensure_view(editor, key);
    let stage = &mut editor.views.prop.views.view_mut(key).stage;
    Some(stage.picture(editor.project.as_ref()?, pictured))
}

/// The prop at `key` as its stage pictures it.
pub(super) fn pictured(content: &Content, key: &str) -> Option<Pictured> {
    content.by_path::<PropDef>(key).map(Pictured::Prop)
}

/// What stops whoever walks into a prop.
#[derive(Clone, Copy, PartialEq, Eq)]
enum OutlineKind {
    Fitted,
    Drawn,
    None,
}

impl OutlineKind {
    fn title(self) -> &'static str {
        match self {
            OutlineKind::Fitted => "Fitted to the model",
            OutlineKind::Drawn => "Drawn",
            OutlineKind::None => "None",
        }
    }
}

/// Something asked of the outline of a prop.
enum OutlineAct {
    Fit,
    /// Begins to lay its corners by hand, or ends it.
    Draw,
    None,
}

fn outline_act(ui: &mut Ui, row: &PropDef, drawing: bool, fitted: bool) -> Option<OutlineAct> {
    let stands = match () {
        () if drawing => OutlineKind::Drawn,
        () if row.footprint.is_none() => OutlineKind::None,
        () if fitted => OutlineKind::Fitted,
        () => OutlineKind::Drawn,
    };
    let kinds = [OutlineKind::Fitted, OutlineKind::Drawn, OutlineKind::None];
    let kinds = if row.model.is_some() {
        &kinds[..]
    } else {
        &kinds[1..]
    };
    let mut to = stands;
    if field::kind_of(ui, "Outline", kinds, OutlineKind::title, &mut to).1 {
        return Some(match to {
            OutlineKind::Fitted => OutlineAct::Fit,
            OutlineKind::Drawn => OutlineAct::Draw,
            OutlineKind::None => OutlineAct::None,
        });
    }
    if stands != OutlineKind::Drawn {
        return None;
    }
    let draw =
        chip::mode(ui, "Draw", drawing).on_hover_text("Click to lay its corners, Esc to end");
    draw.clicked().then_some(OutlineAct::Draw)
}
