use std::collections::BTreeMap;

use engine::core::vfx::Stage;
use engine::systems::attention::{AttentionMark, MARK_PICTURE_SIZE};
use engine::systems::input::map::{ActionReading, Controls, InputAction, InputBinding};
use engine::systems::interface::{CursorShape, InterfaceEffect, InterfaceIcon, InterfaceSound};
use engine::systems::notification::pop::{PopShader, TINT};
use engine::systems::skill::aim::{HOSTILE, MELEE};
use serde_json::{Value, json};
use strum::VariantArray;

use crate::art::png;
use crate::game::{Game, Map, path};

/// The area seen behind the character select of a game that declares one.
pub const CHARACTER_SELECT_AREA: &str = "character_select";
/// The picture of the circle under a character there.
const CIRCLE: &str = "interface/circle.png";

impl Game {
    /// Everything the interface of a whole game asks for, each in its plainest form, so a game of
    /// only the files a test declares loads as a whole one: a file the test declares after one of
    /// these replaces it.
    pub fn engine_rows(self) -> Game {
        let mark = png(MARK_PICTURE_SIZE.0, MARK_PICTURE_SIZE.1);
        let game = names::<AttentionMark>().fold(self, |game, slot| {
            game.asset(&picture("marks", slot), mark.clone())
        });
        let game = names::<CursorShape>().fold(game, |game, slot| {
            game.asset(&picture("cursors", slot), png(1, 1))
        });
        let game = names::<InterfaceIcon>().fold(game, |game, slot| {
            game.asset(&picture("icons", slot), png(1, 1))
        });
        let game = names::<InterfaceSound>().fold(game, Game::sfx);
        let game = names::<InterfaceEffect>().fold(game, Game::vfx);
        let game = game
            .edit("effect", InterfaceEffect::SkillArea.into(), |effect| {
                effect["params"] = json!({ HOSTILE: false, MELEE: false });
            })
            .edit("effect", InterfaceEffect::SkillTarget.into(), |effect| {
                effect["params"] = json!({ HOSTILE: false });
            });
        let game = names::<PopShader>().fold(game, Game::shader);
        let unbound: Vec<InputAction> = InputAction::VARIANTS
            .iter()
            .copied()
            .filter(|action| !game.bound.iter().any(|(bound, _)| bound == action))
            .collect();
        let game = unbound.into_iter().fold(game, |mut game, action| {
            game.bound.push((action, plain_binding(action)));
            game
        });
        game.asset(CIRCLE, png(4, 4))
            .area(CHARACTER_SELECT_AREA, &Map::open(8, 8), json!([]))
            .edit("area", CHARACTER_SELECT_AREA, |area| {
                area["overlook"] = overlook();
            })
    }

    /// The shader of a number or a word that pops up, which draws it as it is.
    pub(crate) fn pop(self, pop: PopShader) -> Game {
        let mut fields = json!({ "stage": Stage::TEXT });
        if matches!(pop, PopShader::DamagePop | PopShader::StatusPop) {
            fields["params"] = json!({ TINT: { "default": [255, 255, 255] } });
        }
        self.shader_with(pop.into(), fields, Stage::TEXT.spec().blank)
    }

    /// Binds each action only as `bound` says.
    pub fn bound(mut self, bound: &[(InputAction, InputBinding)]) -> Game {
        self.bound = bound.to_vec();
        self
    }

    /// The picture the interface shows beside what `slot` stands for.
    pub fn interface_icon(self, slot: InterfaceIcon) -> Game {
        self.asset(&picture("icons", slot.into()), png(1, 1))
    }

    /// A mark over a head, named as itself.
    pub fn mark(self, name: &str) -> Game {
        let (width, height) = MARK_PICTURE_SIZE;
        self.asset(&picture("marks", name), png(width, height))
    }
}

/// The mark [`Game::mark`] declares as `name`, as a shop or a recipe book holds one.
pub fn mark(name: &str) -> Value {
    json!({ "picture": picture("marks", name), "name": name })
}

/// What the default settings fill each slot of the interface with: what the game declares by the
/// slot's name.
pub(crate) fn interface(files: &BTreeMap<String, std::sync::Arc<[u8]>>) -> Value {
    let has = |file: &String| files.contains_key(file);
    let pictures = |folder: &'static str, slots: Vec<&'static str>| {
        let declared = slots.into_iter().map(|slot| (slot, picture(folder, slot)));
        declared.filter(|(_, file)| has(file)).collect::<Vec<_>>()
    };
    let things = |table: &'static str, ext: &'static str, slots: Vec<&'static str>| -> Value {
        slots
            .into_iter()
            .map(|slot| (slot.to_owned(), path(table, slot)))
            .filter(|(_, path)| has(&format!("{path}{ext}")))
            .map(|(slot, path)| (slot, Value::String(path)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    let named = |pictures: Vec<(&'static str, String)>| -> BTreeMap<&'static str, String> {
        pictures.into_iter().collect()
    };
    let cursors: BTreeMap<&str, Value> = pictures("cursors", names::<CursorShape>().collect())
        .into_iter()
        .map(|(slot, file)| (slot, json!({ "picture": file })))
        .collect();
    let grey = json!({ "from": [128, 128, 128], "to": [96, 96, 96] });
    let mut interface = json!({
        "cursors": cursors,
        "icons": named(pictures("icons", names::<InterfaceIcon>().collect())),
        "marks": named(pictures("marks", names::<AttentionMark>().collect())),
        "sounds": things("sound", ".wav", names::<InterfaceSound>().collect()),
        "effects": things("effect", "", names::<InterfaceEffect>().collect()),
        "pops": things("shader", ".wgsl", names::<PopShader>().collect()),
        "chat_colours": { "area": [255, 255, 255], "party": [255, 255, 255] },
        "card_colours": {
            "equipment": grey, "usable": grey, "resource": grey,
            "active_skill": grey, "passive_skill": grey, "quest": grey,
        },
    });
    let select = path("area", CHARACTER_SELECT_AREA);
    if files
        .keys()
        .any(|file| file.starts_with(&format!("{select}/")))
    {
        interface["character_select_area"] = json!(select);
    }
    if files.contains_key(CIRCLE) {
        interface["character_circle"] = json!({
            "size": 1.5, "breath": 3.0, "ease": 0.3, "grow": 0.5, "unchosen_size": 0.9,
            "layers": [{ "picture": CIRCLE, "free": 0.2, "pointed": 0.6 }],
        });
    }
    interface
}

/// The settings' group that binds each action as `bound` says.
pub(crate) fn controls(bound: &[(InputAction, InputBinding)]) -> Value {
    let mut controls = Controls::default();
    for &(action, _) in bound {
        let bindings = bound.iter().filter(|(to, _)| *to == action);
        controls.bind(action, bindings.map(|(_, binding)| *binding).collect());
    }
    serde_json::to_value(controls).expect("the controls")
}

fn names<Slot>() -> impl Iterator<Item = &'static str>
where
    Slot: VariantArray + Copy + Into<&'static str> + 'static,
{
    Slot::VARIANTS.iter().map(|&slot| slot.into())
}

fn picture(folder: &str, slot: &str) -> String {
    format!("interface/{folder}/{slot}.png")
}

/// The first input `action` takes, of those told apart by nothing.
fn plain_binding(action: InputAction) -> InputBinding {
    let input = match action.readings() {
        [ActionReading::Click | ActionReading::Drag, ..] => "mouse_left",
        [ActionReading::Wheel, ..] => "wheel_up",
        _ => "KeyA",
    };
    let word: &str = action.into();
    let bound = json!({ word: [{ "input": input }] });
    let bound: Controls = serde_json::from_value(bound).expect("an input the action reads");
    bound.bindings(action)[0]
}

/// Three slots in a row, looked on from the south.
fn overlook() -> Value {
    let slot = |x: f32| json!({ "at": { "x": x, "y": 4.0 } });
    json!({
        "eye": { "x": 4.0, "y": 7.5 }, "eye_height": 2.0,
        "target": { "x": 4.0, "y": 4.0 }, "target_height": 1.0,
        "fov": 40.0,
        "slots": [slot(2.0), slot(4.0), slot(6.0)],
    })
}
