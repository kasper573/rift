//! The window of a look opened for change: the model editor over the player's look, which their
//! character tries on where it stands while the window is open, and Apply at its foot.

use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use ui::egui::{self, Pos2, Rect, UiBuilder, Vec2};
use ui::face::TextRole;
use ui::{controls, ink};

use super::Appearance;
use super::look::{self, LookRefusal};
use super::look_change::{ChangeLook, LookChangeView, LookTrial};
use super::model_editor::{ModelEditor, ModelEditorCx};
use super::portrait::ActorPortraits;
use crate::core::content::Content;
use crate::core::gui::{self, Band};
use crate::systems::dialogue::stage;
use crate::systems::dialogue::windows::{self, Opens};
use crate::systems::hud::WindowKey;
use crate::systems::messages;
use crate::systems::player::session;
use crate::systems::screen::ClientScreen;
use crate::systems::settings::Placed;
use crate::systems::window::{AnswerCount, WindowStep};

pub struct LookChangeWindowPlugin;

impl Plugin for LookChangeWindowPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Trying>()
            .add_systems(Update, try_on.run_if(in_state(ClientScreen::Area)))
            .add_systems(
                EguiPrimaryContextPass,
                draw.in_set(Band::Hud).run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(OnExit(ClientScreen::Area), forget);
    }
}

/// The look being tried on in the open window: its turn, the editor and the look made in it,
/// whether it shows bare, and the answer a look asked for waits on.
#[derive(Resource, Default)]
struct Trying(Option<Tried>);

struct Tried {
    step: WindowStep,
    editor: ModelEditor,
    look: Appearance,
    bare: bool,
    asked: Option<AnswerCount>,
}

/// Opens what is tried on as a window opens, and has the player's character wear it while the
/// window is open.
fn try_on(world: &mut World) {
    let view = session::me(world).and_then(|me| world.get::<LookChangeView>(me).cloned());
    let worn = session::me(world).and_then(|me| world.get::<Appearance>(me).cloned());
    let (Some(view), Some(worn)) = (view, worn) else {
        forget(world);
        return;
    };
    let content = world.resource::<Content>().clone();
    let mut trying = world.resource_mut::<Trying>();
    let fresh = trying
        .0
        .as_ref()
        .is_none_or(|tried| tried.step != view.step);
    if fresh {
        trying.0 = Some(Tried {
            step: view.step,
            editor: ModelEditor::new(&worn, view.first.as_ref()),
            look: worn,
            bare: false,
            asked: None,
        });
    }
    let tried = trying.0.as_mut().expect("tried on above");
    if tried.asked.is_some_and(|asked| asked != view.answered) {
        tried.asked = None;
    }
    let trial = LookTrial {
        framing: tried.editor.framing(&content, &tried.look, &view.opens),
        appearance: tried.look.clone(),
        bare: tried.bare,
    };
    let me = session::me(world).expect("a view is on the player's character");
    if world.get::<LookTrial>(me) != Some(&trial) {
        world.entity_mut(me).insert(trial);
    }
}

fn forget(world: &mut World) {
    world.resource_mut::<Trying>().0 = None;
    if let Some(me) = session::me(world)
        && world.get::<LookTrial>(me).is_some()
    {
        world.entity_mut(me).remove::<LookTrial>();
    }
}

fn draw(world: &mut World) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let view = session::me(world).and_then(|me| world.get::<LookChangeView>(me).cloned());
    let opens = Opens {
        key: WindowKey::LookChange,
        of: Placed::LookChange,
        size: SIZE,
        min: LEAST,
        at: Some(start(&gui)),
    };
    let title = |_: &LookChangeView| messages::of(&content).look.change_title().to_owned();
    windows::window(world, &gui, opens, view, title, |ui, world, view| {
        show(ui, world, view);
    });
}

/// Where the window starts: at the screen's right edge, leaving the room to its left to the
/// player's character, who wears the look tried on, and whom the camera frames there as a new
/// character's look is framed.
fn start(gui: &egui::Context) -> Pos2 {
    let screen = gui.content_rect();
    Pos2::new(
        (screen.right() - EDGE - SIZE.x).max(screen.left()),
        (screen.center().y - SIZE.y / 2.0).max(screen.top()),
    )
}

fn show(ui: &mut egui::Ui, world: &mut World, view: &LookChangeView) {
    let Some(mut tried) = world.resource_mut::<Trying>().0.take() else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).look;
    let worn = session::me(world).and_then(|me| world.get::<Appearance>(me).cloned());
    let room = ui.available_rect_before_wrap();
    let foot = Rect::from_min_max(Pos2::new(room.min.x, room.max.y - FOOT), room.max);
    let editor = Rect::from_min_max(room.min, Pos2::new(room.max.x, foot.min.y - GAP));
    let waiting = tried.asked.is_some();
    if let Some(mut portraits) = world.remove_resource::<ActorPortraits>() {
        ui.scope_builder(UiBuilder::new().max_rect(editor), |ui| {
            ui.add_enabled_ui(!waiting, |ui| {
                let cx = ModelEditorCx {
                    content: &content,
                    pictures: &mut portraits,
                    only: &view.opens,
                    randomize_key: None,
                    randomize_pressed: false,
                };
                tried.editor.show(ui, cx, &mut tried.look);
                tried.editor.show_note(ui, editor);
            });
        });
        world.insert_resource(portraits);
    }
    let changed = worn.as_ref().is_some_and(|worn| *worn != tried.look);
    let mut apply = false;
    let mut cancel = false;
    ui.scope_builder(UiBuilder::new().max_rect(foot), |ui| {
        ui.horizontal_centered(|ui| {
            let mut dressed = !tried.bare;
            controls::check(ui, &mut dressed, words.show_equipment());
            tried.bare = !dressed;
            if let Some(refused) = view.refused.as_ref().filter(|_| !waiting) {
                let said = refusal(&content, &tried.look, refused);
                ui.label(TextRole::Small.rich(said).color(ink::RUBRIC));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                apply = controls::button_if(ui, changed && !waiting, words.apply()).clicked();
                cancel = controls::button_if(ui, !waiting, words.cancel()).clicked();
                if waiting {
                    ui.spinner();
                }
            });
        });
    });
    if apply {
        tried.asked = Some(view.answered);
        world.write_message(ChangeLook {
            step: view.step,
            appearance: tried.look.clone(),
        });
    }
    world.resource_mut::<Trying>().0 = Some(tried);
    if cancel {
        stage::leave(world);
    }
}

/// What the window says of a look the server refused: the option it broke, when it names one.
fn refusal(content: &Content, tried: &Appearance, refused: &LookRefusal) -> String {
    let words = &messages::of(content).look;
    let option = refused.option.as_ref().and_then(|key| {
        look::offered_for(content, tried)
            .into_iter()
            .find(|option| option.key == *key)
    });
    match option {
        Some(option) => words.refused(option.label(words)),
        None => words.refused_look().to_owned(),
    }
}

const SIZE: Vec2 = Vec2::new(720.0, 560.0);
const LEAST: Vec2 = Vec2::new(560.0, 440.0);
const FOOT: f32 = 40.0;
const GAP: f32 = 8.0;
/// How far in from the screen's edge the window starts.
const EDGE: f32 = 16.0;
