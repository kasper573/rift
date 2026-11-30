use engine::core::card::CardStyleFixture;
use engine::core::content::fixture::FixtureLock;
use engine::core::content::{ContentFile, Fixture};
use engine::core::vfx::{ParamKind, ShaderParam, Stage, VfxShaderDef};
use engine::systems::area::AreaFixture;
use engine::systems::area::world_map::WorldMap;
use engine::systems::attention::AttentionMark;
use engine::systems::chat::ChatChannel;
use engine::systems::class::LevelVfx;
use engine::systems::combat::{DefeatVfx, VerdictVfx};
use engine::systems::input::map::{BoundAction, InputAction, InputBinding, InputDef, InputFixture};
use engine::systems::interface::{CursorShape, InterfaceIcon, InterfaceSound};
use engine::systems::notification::pop::PopShader;
use engine::systems::screen::characters::glyph::GlyphFixture;
use engine::systems::shield::{ShieldSound, ShieldVfx};
use engine::systems::skill::aim::AimVfx;
use engine::systems::stat::VitalVfx;
use serde_json::{Value, json};
use strum::VariantArray;

use crate::{Game, Map};

impl Game {
    /// Every row the engine itself requires, each in its plainest form that keeps what the engine
    /// reads from it, so a game of only the rows a test declares loads as a whole one. A row the
    /// test declares after replaces the plain one.
    pub fn engine_rows(self) -> Game {
        let game = self.inputs();
        let game = each::<AttentionMark>(game, |game, key, _| game.mark(key));
        let game = each::<InterfaceSound>(game, |game, key, _| game.sfx(key));
        let game = each::<CursorShape>(game, |game, key, _| game.cursor(key));
        let game = each::<InterfaceIcon>(game, |game, key, _| game.interface_icon(key));
        let game = each::<ChatChannel>(game, |game, key, _| {
            let channel = json!({ "name": key, "color": [255, 255, 255] });
            game.row("chat_channel", key, channel)
        });
        let game = each::<VitalVfx>(game, |game, key, _| game.vfx(key));
        let game = each::<DefeatVfx>(game, |game, key, _| game.vfx(key));
        let game = each::<VerdictVfx>(game, |game, key, _| game.vfx(key));
        let game = each::<ShieldVfx>(game, |game, key, _| game.vfx(key));
        let game = each::<ShieldSound>(game, |game, key, _| game.sfx(key));
        let game = each::<LevelVfx>(game, |game, key, _| game.vfx(key));
        let game = each::<PopShader>(game, shader_fixture);
        let game = each::<AimVfx>(game, vfx_fixture);
        let game = each::<WorldMap>(game, |game, key, _| game.row("world_map", key, json!({})));
        let game = each::<AreaFixture>(game, |game, key, _| {
            game.area(key, &Map::open(8, 8), character_select_scene())
        });
        let game = each::<GlyphFixture>(game, |game, key, _| {
            let picture = format!("fixtures/{key}_glyph.png");
            let shown = json!({ "free": 0.2, "pointed": 0.6, "chosen": 1.0 });
            let layer = json!({ "picture": picture, "color": [255, 255, 255], "glow": 1.0, "shown": shown });
            let glyph = json!({
                "size": 1.5, "layers": [layer], "breath": 3.0, "ease": 0.3, "grow": 0.5,
                "unchosen_size": 0.9,
            });
            game.asset(&picture, crate::art::png(4, 4))
                .row("glyph", key, glyph)
        });
        each::<CardStyleFixture>(game, |game, key, _| game.card_style(key, json!({})))
    }

    /// The input file with every action named and none bound: what a server needs to word the
    /// inputs a line of text names.
    pub fn inputs(self) -> Game {
        self.bound(&[])
    }

    /// The input file with every action named, and bound only as `bound` says.
    pub fn bound(self, bound: &[(InputAction, InputBinding)]) -> Game {
        let file = InputDef {
            actions: InputAction::VARIANTS
                .iter()
                .map(|&action| {
                    let label = <&str>::from(action).to_owned();
                    let bindings = bound
                        .iter()
                        .filter(|(to, _)| *to == action)
                        .map(|(_, binding)| *binding)
                        .collect();
                    (action, BoundAction { label, bindings })
                })
                .collect(),
        };
        let file = serde_json::to_value(file).expect("an input file");
        each::<InputFixture>(self, |game, key, _| {
            game.row(InputDef::TABLE, key, file.clone())
        })
    }
}

/// A fixture shader of the stage its locks keep, which declares the parameters they keep.
fn shader_fixture(game: Game, key: &str, locks: Vec<FixtureLock>) -> Game {
    let stage = locks
        .iter()
        .find_map(|lock| match lock {
            FixtureLock::Field { field, value } if field == engine::field!(VfxShaderDef, stage) => {
                Some(serde_json::from_value::<Stage>(value.clone()).expect("a stage"))
            }
            _ => None,
        })
        .unwrap_or(Stage::EFFECT);
    game.shader_on(key, stage)
        .edit("vfx_shader", key, |shader| {
            shader["params"] = Value::Array(locks.iter().filter_map(param).collect());
            for lock in &locks {
                if let FixtureLock::Field { field, value } = lock
                    && let Some(held) = shader.pointer_mut(field)
                {
                    *held = value.clone();
                }
            }
        })
}

/// A fixture vfx that declares the parameters its locks keep.
fn vfx_fixture(game: Game, key: &str, locks: Vec<FixtureLock>) -> Game {
    let params: Vec<Value> = locks
        .iter()
        .filter_map(|lock| match lock {
            FixtureLock::Entry { list, entry } if list == "/params" => Some(entry.clone()),
            _ => None,
        })
        .collect();
    game.vfx(key).edit("vfx", key, |vfx| {
        vfx["params"] = Value::Array(params.clone());
    })
}

/// A character select scene of three places in a row, looked on from the south.
fn character_select_scene() -> Value {
    let place = |x: f32| json!({ "type": "character_place", "at": { "x": x, "y": 4.0 } });
    json!([
        place(2.0),
        place(4.0),
        place(6.0),
        {
            "type": "overlook",
            "eye": { "x": 4.0, "y": 7.5 }, "eye_height": 2.0,
            "target": { "x": 4.0, "y": 4.0 }, "target_height": 1.0,
            "fov": 40.0,
        },
    ])
}

fn each<F: Fixture>(game: Game, add: impl Fn(Game, &str, Vec<FixtureLock>) -> Game) -> Game {
    F::VARIANTS.iter().fold(game, |game, fixture| {
        add(game, fixture.name(), fixture.locks())
    })
}

/// The shader parameter a lock keeps, holding its kind's blank value.
fn param(lock: &FixtureLock) -> Option<Value> {
    let FixtureLock::Entry { list, entry } = lock else {
        return None;
    };
    if list != "/params" {
        return None;
    }
    let name = entry["name"].as_str()?.to_owned();
    let kind: ParamKind = serde_json::from_value(entry["kind"].clone()).ok()?;
    let param = ShaderParam::of(&name, kind);
    serde_json::to_value(param).ok()
}
