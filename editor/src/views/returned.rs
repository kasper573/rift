//! What a page says of its models that go to another program and come back: the button that opens
//! one there, what changed in one that came back, and that nobody here knows one.

use std::collections::BTreeSet;

use engine::core::content::files::without_extension;
use engine::core::content::gltf;
use engine::core::content::media::GltfInfos;
use engine::core::units::Millis;
use engine::systems::actor::body::{BodyDef, ClipMarks};
use engine::systems::actor::skeleton::ClipName;
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, Rect, Response, Ui};
use ui::glyph::{self, Mark};
use ui::{chip, controls, face, input, menu, panel, theme};

use crate::app::Editor;
use crate::forms::PageHeading;
use crate::import::elsewhere;
use crate::import::repair::{ModelPart, PartChoice};
use crate::import::returning;
use crate::project::files::content_holding;
use crate::rows;
use crate::shown::{self, ShownChange, ShownModelCard, ShownModelState, ShownModels};
use crate::tabs::file_title;
use crate::views::body;

pub(crate) const EDIT_ELSEWHERE: &str = "Edit in your 3D program";
const REPLACED_BY: &str = "The model as it was";

/// A model file of a thing, and what of the thing it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThingModel {
    pub path: String,
    pub is: String,
}

/// The button that opens a model of a thing in the 3D program of its user: the first of `models`,
/// or another from the list under its arrow.
pub(crate) fn edit_button(editor: &mut Editor, ui: &mut Ui, models: &[ThingModel]) {
    let Some(first) = models.first() else {
        return;
    };
    let mut picked = None;
    let (button, arrow) = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let button =
                controls::button(ui, EDIT_ELSEWHERE).on_hover_text(file_title(&first.path));
            let arrow = (models.len() > 1)
                .then(|| controls::tool(ui, Mark::CaretDown, "Pick which of its files", true));
            (button, arrow)
        })
        .inner;
    if button.clicked() {
        picked = Some(first.path.clone());
    }
    let mut rows = Vec::new();
    if let Some(arrow) = &arrow {
        egui::Popup::menu(arrow).show(|ui| {
            let searched = searched(ui, arrow.id, models.len());
            egui::ScrollArea::vertical()
                .max_height(LISTED)
                .show(ui, |ui| {
                    for model in models {
                        let words = file_words(model);
                        if !words.to_lowercase().contains(&searched) {
                            continue;
                        }
                        let entry = menu::entry(ui, words);
                        if ui.is_rect_visible(entry.rect) {
                            rows.push((model.path.clone(), entry.rect));
                        }
                        if entry.clicked() {
                            picked = Some(model.path.clone());
                            ui.close();
                        }
                    }
                });
        });
    }
    shown::edited_elsewhere(
        ui.ctx(),
        ShownModels {
            button: button.rect,
            arrow: arrow.map(|arrow| arrow.rect),
            files: models.iter().map(|model| model.path.clone()).collect(),
            rows,
        },
    );
    if let Some(path) = picked {
        elsewhere::edit(editor, &path);
    }
}

const LISTED: f32 = 420.0;
/// How many files are listed before they can be searched.
const AT_A_GLANCE: usize = 12;

/// What is typed to find one of `count` files by, in the menu that `arrow` opens.
fn searched(ui: &mut Ui, arrow: egui::Id, count: usize) -> String {
    if count <= AT_A_GLANCE {
        return String::new();
    }
    let id = arrow.with("search");
    if menu::opened_afresh(ui, id) {
        clear_draft(ui, id);
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let field = ui.add(egui::TextEdit::singleline(&mut typed).hint_text("Filter…"));
    if field.changed() {
        set_draft(ui, id, &typed);
    }
    input::default_focus(ui, &field);
    typed.trim().to_lowercase()
}

fn file_words(model: &ThingModel) -> String {
    let name = file_title(without_extension(&model.path).unwrap_or(&model.path));
    format!("{} · {name}", model.is)
}

/// What the menu of a thing does with its models.
pub(crate) enum ModelAct {
    Replace(String),
    ShowChanges(Vec<String>),
}

/// The entries of a thing's menu about its `models`: the first replaced by another file, and the
/// lists of what changed that were put away.
pub(crate) fn entries(editor: &Editor, ui: &mut Ui, models: &[ThingModel]) -> Option<ModelAct> {
    let mut act = None;
    if let Some(first) = models.first()
        && menu::entry(ui, "Replace…").clicked()
    {
        act = Some(ModelAct::Replace(first.path.clone()));
        ui.close();
    }
    let paths = models.iter().map(|model| model.path.clone());
    let away: Vec<String> = paths.filter(|path| is_put_away(editor, path)).collect();
    if !away.is_empty() && menu::entry(ui, "What changed").clicked() {
        act = Some(ModelAct::ShowChanges(away));
        ui.close();
    }
    act
}

pub(crate) fn act(editor: &mut Editor, act: ModelAct) {
    match act {
        ModelAct::Replace(model) => {
            if let Some(from) = picked_model("The new model")
                && let Err(reason) = body::files::replace(editor, &model, &from)
            {
                editor.warn(format!("It can't be the model: {reason}"));
            }
        }
        ModelAct::ShowChanges(models) => {
            for model in models {
                editor.views.returned.put_away(&model, false);
            }
        }
    }
}

/// Whether what changed in the model at `path` is known and its list put away.
pub(crate) fn is_put_away(editor: &Editor, path: &str) -> bool {
    let files = editor.project.as_ref().map(|project| &project.files);
    let returned = files.and_then(|files| editor.views.returned.of(files, path));
    returned.is_some_and(|returned| returned.put_away)
}

/// Whether another program saved the model at `path` and it isn't taken in yet.
pub(crate) fn is_unsigned(editor: &Editor, path: &str) -> bool {
    let Some(project) = editor.project.as_ref() else {
        return false;
    };
    let loaded = (project.content.as_ref())
        .filter(|_| project.stands_as_loaded(path))
        .and_then(|content| content.built::<GltfInfos>().0.get(path));
    match loaded {
        Some(info) => !info.signed,
        None => (project.files.get(path)).is_some_and(|bytes| !gltf::is_signed(&bytes)),
    }
}

/// What is to be looked at of the file `model` after another program saved it: what changed, that
/// it can't be taken in, or that nobody here knows it. `whose` is the body it is a file of, whose
/// marks its clips may have. Whether it isn't taken in yet.
pub(crate) fn cards(
    editor: &mut Editor,
    ui: &mut Ui,
    model: &str,
    whose: Option<&BodyDef>,
) -> bool {
    let unsigned = is_unsigned(editor, model);
    let files = editor.project.as_ref().map(|project| project.files.clone());
    let Some(files) = files else {
        return false;
    };
    let known = &editor.views.returned;
    if known.of(&files, model).is_some() {
        what_changed(editor, ui, model, whose);
    } else if unsigned {
        match known.refusal(&files, model).map(str::to_owned) {
            Some(reason) => refused(editor, ui, model, &reason),
            None => nobody_knows(editor, ui, model),
        }
    }
    unsigned
}

/// What is to be looked at of each model that the thing at `key` names, as [`cards`] tells it.
pub(crate) fn cards_of_named(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(project) = &editor.project else {
        return;
    };
    let unfinished = project.unfinished.iter().map(|error| error.file.as_str());
    let known = unfinished.chain(editor.views.returned.paths());
    let named = |path: &&str| {
        let usages = project.usages.of_media(path).iter();
        let things = usages.map(|usage| content_holding(&usage.file).unwrap_or(&usage.file));
        things.into_iter().any(|thing| thing == key)
    };
    let models: BTreeSet<String> = known.filter(named).map(str::to_owned).collect();
    for model in models {
        cards(editor, ui, &model, None);
    }
}

/// A card of a page, which the page's legend leads to.
pub(crate) fn card(
    editor: &mut Editor,
    ui: &mut Ui,
    title: &str,
    body: impl FnOnce(&mut Editor, &mut Ui),
) -> Rect {
    let shown = panel::tile_across(ui, false, |ui| body(editor, ui));
    editor.form.headings.push(PageHeading {
        title: title.to_owned(),
        rect: shown.response.rect,
    });
    ui.add_space(8.0);
    shown.response.rect
}

/// The model another program saved, which no version kept on this computer can be compared with.
fn nobody_knows(editor: &mut Editor, ui: &mut Ui, model: &str) {
    let title = "Another program saved this model";
    let mut done = Ok(());
    let mut buttons = Vec::new();
    let rect = card(editor, ui, title, |editor, ui| {
        panel::subtitled(ui, title, file_title(model));
        let why = "The game folder is new on this computer, so there is no earlier copy here to \
                   compare it with.";
        ui.add(egui::Label::new(why).wrap());
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            let choose = ui.vertical(|ui| {
                let button = controls::marked_primary(ui, Mark::FolderOpen, "Choose the old file…");
                ui.label(face::small_faint(
                    "Compares the two and lists what changed.",
                ));
                button
            });
            let take = ui.vertical(|ui| {
                let button = controls::marked(ui, Mark::Check, "Take it as it is");
                ui.label(face::small_faint("Keeps this model exactly."));
                button
            });
            if choose.inner.clicked()
                && let Some(old) = picked_model(REPLACED_BY)
            {
                done = returning::compare_with(editor, model, &old);
            }
            if take.inner.clicked() {
                done = returning::take_as_it_is(editor, model);
            }
            buttons = vec![choose.inner.rect, take.inner.rect];
        });
    });
    tell(ui, model, rect, ShownModelState::Unknown, buttons);
    if let Err(reason) = done {
        editor.warn(reason);
    }
}

/// The model another program saved that can't be taken in, for the `reason` told.
fn refused(editor: &mut Editor, ui: &mut Ui, model: &str, reason: &str) {
    let title = "This model can't be taken in";
    let mut done = Ok(());
    let mut buttons = Vec::new();
    let rect = card(editor, ui, title, |editor, ui| {
        panel::subtitled(ui, title, file_title(model));
        ui.add(egui::Label::new(reason).wrap());
        ui.add_space(4.0);
        let back = controls::marked_primary(ui, Mark::Undo, "Put back the last good one");
        if back.clicked() {
            done = returning::put_back(editor, model);
        }
        buttons = vec![back.rect];
    });
    let state = ShownModelState::Refused(reason.to_owned());
    tell(ui, model, rect, state, buttons);
    if let Err(reason) = done {
        editor.warn(reason);
    }
}

struct ChangeLine {
    part: ModelPart,
    says: String,
    detail: String,
    chosen: PartChoice,
    choices: Vec<PartChoice>,
}

fn what_changed(editor: &mut Editor, ui: &mut Ui, model: &str, whose: Option<&BodyDef>) {
    let files = editor.project.as_ref().map(|project| &project.files);
    let Some(returned) = files.and_then(|files| editor.views.returned.of(files, model)) else {
        return;
    };
    if returned.put_away {
        return;
    }
    let repaired = &returned.repaired;
    let line = |part: &ModelPart, says: &str, detail: &str| {
        let chosen = repaired.choice(part);
        let marks = match part {
            ModelPart::Clip(name) => whose
                .and_then(|body| body.marks.get(&ClipName::new(name.as_str())))
                .zip(repaired.lengths(name))
                .and_then(|(marks, (was, now))| match chosen {
                    PartChoice::New => marks_fit(marks, now),
                    _ => marks_fit(marks, was),
                }),
            _ => None,
        };
        let said = [detail.to_owned(), marks.unwrap_or_default()];
        let said: Vec<String> = said.into_iter().filter(|part| !part.is_empty()).collect();
        ChangeLine {
            part: part.clone(),
            says: says.to_owned(),
            detail: said.join(". "),
            chosen,
            choices: repaired.choices(part),
        }
    };
    let lines: Vec<ChangeLine> = (repaired.changes.iter())
        .map(|change| line(&change.part, &change.says, &change.detail))
        .collect();
    let unchanged = repaired.unchanged();
    let mut put_away = None;
    let mut chosen = None;
    let mut told = Vec::new();
    let rect = card(editor, ui, "What changed", |_, ui| {
        panel::subtitled_with(ui, "What changed", file_title(model), |ui| {
            put_away = Some(controls::remove(ui, "Put the list away"));
        });
        if lines.is_empty() {
            ui.label(theme::muted("Nothing that shows"));
        }
        for line in &lines {
            let (picked, choices) = change_line(ui, line);
            chosen = chosen.take().or(picked);
            told.push(ShownChange {
                says: line.says.clone(),
                detail: line.detail.clone(),
                chosen: line.chosen,
                choices,
            });
        }
        if let Some(unchanged) = &unchanged {
            ui.add_space(2.0);
            ui.label(face::small_faint(format!("Unchanged: {unchanged}.")));
        }
    });
    let put_away = put_away.map(|button: Response| (button.rect, button.clicked()));
    let buttons = put_away.iter().map(|(rect, _)| *rect).collect();
    tell(ui, model, rect, ShownModelState::Changed(told), buttons);
    if put_away.is_some_and(|(_, clicked)| clicked) {
        editor.views.returned.put_away(model, true);
    }
    if let Some((part, choice)) = chosen
        && let Err(reason) = returning::choose(editor, model, &part, choice)
    {
        editor.warn(reason);
    }
}

type ChosenPart = (ModelPart, PartChoice);

/// One difference with its choices: the one just made, and where each is pressed.
fn change_line(ui: &mut Ui, line: &ChangeLine) -> (Option<ChosenPart>, Vec<(PartChoice, Rect)>) {
    let mut chosen = None;
    let mut choices = Vec::new();
    ui.horizontal_top(|ui| {
        glyph::show(ui, mark_of(&line.part), 16.0, theme::MUTED);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(egui::Label::new(&line.says).wrap());
            if !line.detail.is_empty() {
                ui.label(face::small_faint(format!("{}.", line.detail)));
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for &choice in &line.choices {
                    let on = choice == line.chosen;
                    let button = chip::mode(ui, words_of(choice), on);
                    choices.push((choice, button.rect));
                    if button.clicked() && !on {
                        chosen = Some((line.part.clone(), choice));
                    }
                }
            });
        });
    });
    ui.add_space(4.0);
    (chosen, choices)
}

pub(crate) fn words_of(choice: PartChoice) -> &'static str {
    match choice {
        PartChoice::AsItWas => "Keep as it was",
        PartChoice::New => "Take the new one",
        PartChoice::NewAtItsOldLength => "Keep its old length",
    }
}

fn mark_of(part: &ModelPart) -> Mark {
    match part {
        ModelPart::Fit => Mark::Move,
        ModelPart::Shape(_) => Mark::Grid,
        ModelPart::Material(_) => Mark::Paint,
        ModelPart::Point(_) | ModelPart::Rests | ModelPart::Joint(_) => Mark::Pin,
        ModelPart::Clip(_) | ModelPart::Clips => Mark::Play,
        ModelPart::Glow => Mark::Fine,
    }
}

/// Whether what is marked on a clip lies within it, now that it runs `length`, in words.
fn marks_fit(marks: &ClipMarks, length: Millis) -> Option<String> {
    let steps = marks.steps.iter().map(|step| ("footstep", *step));
    let sounds = marks
        .sounds
        .iter()
        .filter_map(|sound| Some(("sound", sound.at?)));
    let hit = marks.hit.map(|hit| ("hit", hit));
    let moments: Vec<(&str, Millis)> = hit.into_iter().chain(steps).chain(sounds).collect();
    let past = moments.iter().filter(|(_, at)| *at > length);
    let past: Vec<String> = past
        .map(|(what, at)| format!("its {what} at {:.0} ms", at.0))
        .collect();
    if !past.is_empty() {
        let said = ui::words::capitalised(&ui::words::join_and(&past));
        let comes = if past.len() == 1 { "comes" } else { "come" };
        return Some(format!("{said} {comes} after its end"));
    }
    match moments.as_slice() {
        [] => None,
        [(what, at)] => Some(format!("Its {what} at {:.0} ms still fits", at.0)),
        many => Some(format!("Its {} marks still fit", many.len())),
    }
}

/// The glTF binary its user picks in the system's dialog.
pub(crate) fn picked_model(title: &str) -> Option<std::path::PathBuf> {
    let dialog = rfd::FileDialog::new()
        .set_title(title)
        .add_filter("glTF binary", &["glb"]);
    rows::picked_files(dialog)?.into_iter().next()
}

fn tell(ui: &Ui, model: &str, rect: Rect, state: ShownModelState, buttons: Vec<Rect>) {
    let card = ShownModelCard {
        model: model.to_owned(),
        rect,
        state,
        buttons,
    };
    shown::model_card(ui.ctx(), card);
}
