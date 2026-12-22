use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use engine::core::audio::Hearing;
use engine::core::audio::playback::SFX_CLIP;
use engine::core::babble::BABBLE_LETTERS;
use engine::core::babble::{Semitones, Speech, SpeechGaps, VoiceShift};
use engine::core::content::{
    CONFIG_FILE, Content, ContentFile, ContentFolder, ContentId, ContentRegistry, FileHash,
    FileShape, FileVersion, FolderEntry, FolderReader, LoadReport, MemoryFolder, PartSpec,
    SETTINGS_FILE, content_path, name_of, table_of, version,
};
use engine::core::ground::Air;
use engine::core::ground::{
    GroundGrid, GroundSize, GroundValue, Heightfield, LiquidSurface, MIN_SIDE, PaintMap, Relief,
    SAMPLES_PER_METER,
};
use engine::core::math::Rgb;
use engine::core::math::Rgba;
use engine::core::render::{
    CameraFraming, ClearingLook, CloudLook, LightLook, Look, PictureGrade, SkyLook, SurfaceFinish,
    Zooms,
};
use engine::core::text::{
    CapLettering, CharactersPerSecond, Lettering, ShakeLettering, Swing, Typing, WhisperLettering,
};
use engine::core::units::{Degrees, Radians, RadiansPerSec};
use engine::core::units::{Meters, MetersPerSec, Stops};
use engine::core::units::{Millis, Seconds};
use engine::core::vfx::shader::SHADER_SOURCE;
use engine::core::vfx::{
    ColorFill, LayerPlace, LayerRun, LightLayer, Stage, VfxColor, VfxDef, VfxEase, VfxLayer,
    VfxTrack,
};
use engine::systems::actor::Action;
use engine::systems::area;
use engine::systems::area::landform;
use engine::systems::area::prop::PROP_GLB;
use engine::systems::area::scene::SCENE;
use engine::systems::area::{AreaDef, ClimateDef};
use engine::systems::item;
use engine::systems::liquid::LIQUID;
use engine::systems::region::naming;
use serde_json::{Value, json};
use strum::VariantArray;

use crate::art::{glb, library_glb, pixels_png, png, rig, rig_glb, skin_glb, wav, wav_of};
use crate::landscape::{Material, ground_picture};

/// A game folder held in memory, of only the files a test declares, loaded by the engine's own
/// loader against every type a game is made of. A file the test leaves out is simply absent, so a
/// test that leans on more than it declares fails loudly at load or where the engine reads it.
pub struct Game {
    files: BTreeMap<String, Arc<[u8]>>,
    settings: Option<Value>,
    whole: bool,
}

// Built once a process: hashing every shape for the content version takes a while.
static TABLES: LazyLock<ContentRegistry> = LazyLock::new(engine::systems::tables);
static SETTLED_TABLES: LazyLock<ContentRegistry> = LazyLock::new(engine::systems::settled_tables);

/// Looks up the files a test declared by the names it declared them under.
pub trait Declared {
    /// The file of `Row`'s type declared as `name`.
    fn declared<Row: ContentFile>(&self, name: &str) -> Option<ContentId<Row>>;
}

impl Declared for Content {
    fn declared<Row: ContentFile>(&self, name: &str) -> Option<ContentId<Row>> {
        self.by_path::<Row>(&path(Row::TABLE, name))
    }
}

/// How long every clip of a declared model plays.
pub const CLIP: Millis = Millis(300.0);

/// When a declared model's attack lands.
pub const APEX: Millis = Millis(100.0);

/// The ground a declared skeleton's walk and run cover, at scale 1.
pub const WALK_PACE: MetersPerSec = MetersPerSec(Meters(1.0));
pub const RUN_PACE: MetersPerSec = MetersPerSec(Meters(3.0));

/// The relief of every declared area's ground: the heights it spans, made smooth.
pub const HEIGHTS: Relief = Relief {
    lowest: Meters(-8.0),
    highest: Meters(16.0),
    detail: 0,
    roughness: 0,
};

/// The skeleton every declared model wears unless the test names another.
pub const BODY: &str = "body";

/// The glTF file a declared skeleton's rig is read from.
pub fn rig_file(skeleton: &str) -> String {
    format!("rigs/{skeleton}.glb")
}

/// The clip named `name` of the skeleton declared as `skeleton`: a file of its own, made on the
/// test rig.
pub fn clip_on(skeleton: &str, name: &str) -> String {
    format!("clips/{skeleton}/{name}.glb")
}

/// The clip named `name` of the plain skeleton [`BODY`].
pub fn clip(name: &str) -> String {
    clip_on(BODY, name)
}

/// The glTF file of the mesh of a part declared as `name`.
pub fn part_file(name: &str) -> String {
    format!("parts/{name}.glb")
}

/// The clips a declared skeleton carries: one per action, each `CLIP` long.
pub fn rig_clips() -> Vec<(&'static str, Seconds)> {
    Action::VARIANTS
        .iter()
        .map(|action| (action.as_ref(), CLIP.seconds()))
        .collect()
}

/// An area's ground as text, one string per row: `.` walkable, `#` blocked.
#[derive(Clone)]
pub struct Map(pub Vec<String>);

/// The prop every item a test declares is lying on the ground as.
const DROP: &str = "drop";

/// The rarity of every item a test declares without naming one.
const PLAIN: &str = "plain";

/// The equipment category every item a test declares can be of, without declaring its own.
pub const GEAR: &str = "gear";

/// The terrains and the footstep of every area a test declares.
pub const TURF: &str = "turf";
pub const ROCK: &str = "rock";
/// A liquid called `name` that looks and sounds as the pond does: waded without slowing anyone
/// however deep it stands, still, smooth, and floating what draws no more than it.
pub fn still_liquid(name: &str) -> Value {
    json!({
        "name": name,
        "look": {
            "clarity": 4.0,
            "depths": [22, 74, 112],
            "murk": 0.2,
            "shader": path("vfx_shader", POND),
        },
        "surface": path("surface", POND),
        "footing": { "type": "waded", "slowest": 1.0, "deepest": 100.0, "too_deep": 1.0e6 },
        "floats": true,
    })
}

/// The liquid [`Game::liquid`] lays.
pub const POND: &str = "pond";
const STEP: &str = "step";

/// A patch of a scene strewing `strew`, a strew file's path or a mix of its own, over the box
/// `x, y, w, h` from `seed`.
pub fn strewn_over(strew: Value, [x, y, w, h]: [f64; 4], seed: u64) -> Value {
    json!({
        "type": "strewn",
        "strew": strew,
        "outline": box_border([x, y, w, h]),
        "seed": seed,
    })
}

/// The border of a region of a scene over the box `x, y, w, h`.
pub fn box_border([x, y, w, h]: [f64; 4]) -> Value {
    json!([
        { "x": x, "y": y },
        { "x": x + w, "y": y },
        { "x": x + w, "y": y + h },
        { "x": x, "y": y + h },
    ])
}

/// The path of the file of type `table` a test declares as `name`: the fixture of that name where
/// the engine has one, and otherwise `<name>.<table>.json`, or the bundle `<name>.<table>`, at the
/// top of the game folder.
pub fn path(table: &str, name: &str) -> String {
    let registry = engine::systems::registry();
    if let Some(fixture) = registry
        .fixture_paths()
        .find(|path| table_of(path) == Some(table) && name_of(path) == name)
    {
        return fixture.to_owned();
    }
    let shape = registry
        .shape_of(table)
        .unwrap_or_else(|| panic!("no content type `{table}`"));
    content_path("", name, table, shape)
}

/// Where every test game keeps the catalog of what it says.
const MESSAGES_FILE: &str = "fixtures/game.messages.json";

impl Game {
    pub fn new() -> Game {
        let mut game = Game {
            files: BTreeMap::new(),
            settings: None,
            whole: false,
        };
        game.put(SETTINGS_FILE, b"{}".to_vec());
        game
    }

    /// The file of type `table` named `name`, of `fields`: the file itself, or a bundle's config.
    pub fn row(mut self, table: &str, name: &str, fields: Value) -> Game {
        let file = fields_path(table, name);
        self.put(&file, json_bytes(&fields));
        self
    }

    /// A part of the bundle of type `table` named `name`, at `part` inside it.
    pub fn part(mut self, table: &str, name: &str, part: &str, bytes: impl Into<Vec<u8>>) -> Game {
        self.put(&format!("{}/{part}", path(table, name)), bytes.into());
        self
    }

    /// A script file of `nodes`, run by a `runs_on`, that a script module names by its path.
    pub fn script(self, name: &str, runs_on: &str, nodes: Value) -> Game {
        self.row(
            "script",
            name,
            json!({ "runs_on": runs_on, "nodes": nodes }),
        )
    }

    /// A media file at `path` in the folder, which content names by that path.
    pub fn asset(mut self, path: &str, bytes: Vec<u8>) -> Game {
        self.put(path, bytes);
        self
    }

    /// A file at `path` in the folder, as is.
    pub fn file(mut self, path: &str, bytes: impl Into<Vec<u8>>) -> Game {
        self.put(path, bytes.into());
        self
    }

    pub fn remove(mut self, path: &str) -> Game {
        self.files
            .remove(path)
            .unwrap_or_else(|| panic!("no file `{path}` declared"));
        self
    }

    /// The game's own settings, read from `fixtures/game.config.json`, at the content version this
    /// build reads unless they name one, and the catalog of what it says, `fixtures/game.messages.json`.
    pub fn settings(mut self, settings: Value) -> Game {
        self.settings = Some(settings);
        self.put(MESSAGES_FILE, include_bytes!("messages.json").to_vec());
        self
    }

    /// Changes the catalog of what the game says, declared with its settings.
    pub fn edit_messages(mut self, change: impl FnOnce(&mut Value)) -> Game {
        let bytes = self
            .files
            .get(MESSAGES_FILE)
            .expect("the catalog comes with the settings");
        let mut catalog: Value = serde_json::from_slice(bytes).expect("the catalog is json");
        change(&mut catalog);
        self.put(MESSAGES_FILE, json_bytes(&catalog));
        self
    }

    /// Changes the settings declared before.
    pub fn edit_settings(mut self, change: impl FnOnce(&mut Value)) -> Game {
        change(self.settings.as_mut().expect("settings declared"));
        self
    }

    /// A playable character (its class, the preset it starts in, and the player file) and settings
    /// that start every new character at `x`, `y` in `area`.
    pub fn hero(self, area: &str, x: f64, y: f64) -> Game {
        self.model_of_radius("hero", 0.35, 2.0, json!([]))
            .row(
                "model_preset",
                "hero",
                json!({ "model": path("model", "hero") }),
            )
            .row(
                "class",
                "hero",
                json!({
                    "name": "Hero",
                    "icon": "icons/hero.png",
                    "preset": path("model_preset", "hero"),
                    "levels": [{ "xp": 0, "skill_points": 1 }],
                }),
            )
            .asset("icons/hero.png", png(1, 1))
            .row(
                "character",
                "hero",
                json!({
                    "classes": [path("class", "hero")],
                    "stats": stats(30.0),
                }),
            )
            .settings(json!({
                "name": "Test",
                "initial_spawn": { "area": path("area", area), "x": x, "y": y },
                "character": path("character", "hero"),
                "sight": 24.0,
                "walk_destination_radius": 100.0,
                "walk_distance_cap": 200.0,
                "map_reaches": [16.0, 32.0, 64.0],
                "map_detail": 2.0,
                "corpses_linger": 5.0,
                "claims_last": 60.0,
                "resistance": { "cap": 0.75, "floor": -1.0, "told_from": 0.15 },
                "damage_notification_styles": {
                    "damage_to_enemies": [
                        { "from": 0.0, "size": 30.0, "color": [255, 255, 255] },
                        { "from": 25.0, "size": 40.0, "color": [255, 200, 60] },
                    ],
                    "damage_to_allies": [{ "from": 0.0, "size": 30.0, "color": [226, 60, 52] }],
                },
                "vital_bars": {
                    "own": {
                        "health": { "from": [46, 158, 91], "to": [46, 158, 91] },
                        "mana": { "from": [116, 159, 230], "to": [46, 92, 165] },
                        "lost": { "from": [239, 125, 117], "to": [232, 70, 58] },
                        "shield": [
                            { "at": 0.0, "color": [251, 252, 254] },
                            { "at": 1.0, "color": [221, 227, 234] },
                        ],
                    },
                    "enemies": {
                        "health": { "from": [194, 31, 58], "to": [194, 31, 58] },
                        "mana": { "from": [116, 159, 230], "to": [46, 92, 165] },
                        "lost": { "from": [239, 125, 117], "to": [232, 70, 58] },
                        "shield": [
                            { "at": 0.0, "color": [251, 252, 254] },
                            { "at": 1.0, "color": [221, 227, 234] },
                        ],
                    },
                    "allies": {
                        "health": { "from": [44, 111, 214], "to": [44, 111, 214] },
                        "mana": { "from": [116, 159, 230], "to": [46, 92, 165] },
                        "lost": { "from": [239, 125, 117], "to": [232, 70, 58] },
                        "shield": [
                            { "at": 0.0, "color": [251, 252, 254] },
                            { "at": 1.0, "color": [221, 227, 234] },
                        ],
                    },
                    "health_per_mark": 10.0,
                    "marks_per_bold": 5,
                },
                "armor": { "half_at": 50.0 },
                "slots": { "bag": 25, "hotbar": 40, "quest_log": 20 },
                "mail": {
                    "inbox": 20, "attachments": 6, "title_length": 60, "notice_title_length": 25, "text_length": 1000, "a_minute": 6
                },
                "drops": {
                    "last": 120.0,
                    "scatter": 1.0,
                    "pickup_reach": 1.0,
                    "click_reach": 0.5,
                    "outline": 2.0,
                    "outline_hover": 3.0,
                    "least_size": 0.3,
                    "fades_for": 10.0,
                    "names_reach": 12.0,
                    "names_shown": 24,
                    "effects_shown": 6,
                },
                "item_type_art_colors": {
                    "equipment": { "from": [128, 128, 128], "to": [96, 96, 96] },
                    "usable": { "from": [128, 128, 128], "to": [96, 96, 96] },
                    "resource": { "from": [128, 128, 128], "to": [96, 96, 96] },
                },
                "cards": {
                    "tilt": 4.0,
                    "settles_in": 0.25,
                    "eye": 1.5,
                    "lamp": {
                        "across": 0.7,
                        "down": 0.1,
                        "height": 0.6,
                        "color": [255, 255, 255],
                        "strength": 0.25,
                    },
                },
                "reading": { "glance": 2.0, "per_word": 0.3 },
                "notices": {
                    "pops_last": 1.0,
                    "intro_after": 0.3,
                    "feed_rows": 5,
                    "budget": { "burst": 10.0, "refill_per_second": 2.0 },
                },
                "typing": typing(),
                "lettering": lettering(),
                "speech": speech(),
                "hearing": hearing(),
                "relations": {
                    "characters": "ally",
                    "characters_and_friendly": "neutral",
                    "characters_and_hostile": "enemy",
                    "friendly": "ally",
                    "npcs_apart": "enemy",
                },
                "history": { "merges_within": 10.0, "kept": 500 },
                "unsaved_told_after": 3,
                "suggestions": 10,
                "search_letters": 2,
                "lingers_for": 0.0,
                "characters": { "name": { "min": 2, "max": 16 } },
                "requests": { "card_shows": 20.0, "new_accounts_accept": "everyone" },
                "chat": {
                    "lines": 5,
                    "within": 10.0,
                    "kept_lines": 200,
                    "name_colors": [[230, 120, 120], [120, 200, 230], [150, 220, 130]],
                },
                "look": look(),
                "dialogue_shots": {
                    "shoulder": { "back": 1.6, "aside": 0.7, "up": 0.95, "aim": 0.75 },
                    "participants": { "angle": 30.0, "pitch": 12.0, "cropped": 0.17, "margin": 0.08 },
                },
            }))
    }

    /// A sword that, held, lets its wearer strike: a basic attack on one enemy, landing the wearer's
    /// damage at the height of its swing; it puts its wearer in the sword stance and takes the main
    /// hand. The strike is named to its wearer in the colour of the default card style.
    pub fn sword(self) -> Game {
        self.default_card_style().row(
            "skill",
            "strike",
            json!({
                "name": "Strike",
                "icon": "icons/strike.png",
                "target": { "type": "single", "affects": "enemy" },
                "basic_attack": true,
                "levels": [{ "cost": 1, "stats": { "power": 1.0 } }],
                "modules": [{ "type": "script", "script": path("script", "strike") }],
            }),
        )
        .script(
            "strike",
            "skill",
            json!({
                "used": { "type": "on", "event": "used", "next": "swing" },
                "swing": { "type": "animate", "action": "attack", "wait": "apex", "next": "hit" },
                "hit": {
                    "type": "damage",
                    "who": { "type": "skill_targets" },
                    "by": { "type": "stat", "stat": "damage" },
                },
            }),
        )
        .asset("icons/strike.png", png(1, 1))
        .stance("sword", 1, "main")
        .equipment(
            "sword",
            json!({ "kind": {
                "type": "equipment",
                "category": path("equipment_category", GEAR),
                "wear": "held",
                "stance": path("stance", "sword"),
                "grants": [path("skill", "strike")],
            } }),
        )
    }

    /// A stance of `hands` hands whose clips were made for `hand` (`main`, `off` or `either`),
    /// pairing with nothing.
    pub fn stance(self, name: &str, hands: u8, hand: &str) -> Game {
        self.row(
            "stance",
            name,
            json!({ "name": name, "hands": hands, "hand": hand }),
        )
    }

    /// A skeleton of the test rig, with a right and a left hand, carrying a clip named after every
    /// action, each [`CLIP`] long, which its base set plays; its attack lands at [`APEX`].
    pub fn skeleton(self, name: &str) -> Game {
        self.skeleton_of(name, &rig_clips(), json!({}))
    }

    /// A skeleton of the test rig carrying `clips`, each a file of its own at [`clip_on`], of
    /// `fields` over the plain skeleton's: a right and a left hand, a base set playing each
    /// action's clip of its name, the attack landing at [`APEX`], its walk and run covering
    /// [`WALK_PACE`] and [`RUN_PACE`].
    pub fn skeleton_of(self, name: &str, clips: &[(&str, Seconds)], fields: Value) -> Game {
        let base: serde_json::Map<String, Value> = Action::VARIANTS
            .iter()
            .map(|action| {
                (
                    action.as_ref().to_owned(),
                    json!(clip_on(name, action.as_ref())),
                )
            })
            .collect();
        let paced = |gait: &str, pace: MetersPerSec| json!({ "clip": clip_on(name, gait), "pace": pace.0.0 });
        let mut row = json!({
            "name": name,
            "rig": { "files": [rig_file(name)] },
            "hands": [
                { "name": "right", "joint": "hand.r" },
                { "name": "left", "joint": "hand.l" },
            ],
            "base": { "clips": base },
            "cues": [{ "clip": clip_on(name, "attack"), "cues": [{ "at": APEX.0, "apex": true }] }],
            "paces": [
                paced("walk", WALK_PACE),
                paced("run", RUN_PACE),
            ],
            "easing": {
                "turn": 0.12, "crossfade": 0.1, "rest": 0.4, "shift": 0.6, "clasp": 0.15,
                "curve": "eased",
            },
            "loop_start": "at_start",
        });
        for (field, value) in fields.as_object().expect("a skeleton's fields") {
            row[field] = value.clone();
        }
        let tree = rig();
        let mut game = self
            .row("skeleton", name, row)
            .asset(&rig_file(name), rig_glb(&tree));
        for &(clip, length) in clips {
            game = game.asset(&clip_on(name, clip), library_glb(&tree, &[(clip, length)]));
        }
        game
    }

    /// Gives the skeleton declared as `skeleton` the equipment slots `slots`, in their draw order.
    pub fn slots(self, skeleton: &str, slots: &[&str]) -> Game {
        self.edit("skeleton", skeleton, |row| row["slots"] = json!(slots))
    }

    /// A memory of whether something happened, labelled with its name and forgotten as `resets`
    /// says (`never`, `daily` or `leaving_area`).
    pub fn memory(self, name: &str, resets: &str) -> Game {
        self.row(
            "memory",
            name,
            json!({ "label": name, "type": "boolean", "resets": resets }),
        )
    }

    /// A resource item that stacks up to `max` in a bag slot.
    pub fn resource(self, name: &str, max: u32) -> Game {
        self.item(
            name,
            json!({ "kind": { "type": "resource" }, "modules": [{ "type": "stack", "max": max }] }),
        )
    }

    /// An item of `fields`, named after its file, with an icon and a quiet sound for every way it
    /// changes hands.
    pub fn item(self, name: &str, fields: Value) -> Game {
        let icon = format!("icons/{name}.png");
        let card = format!("cards/{name}_card.png");
        let sfx = path("sfx", "item");
        let mut row = json!({
            "name": name,
            "rarity": path("item_rarity", PLAIN),
            "look": path("prop", DROP),
            "icon": icon,
            "card": card,
            "sfx": { "pickup": sfx, "trade": sfx, "drop": sfx },
        });
        for (field, value) in fields.as_object().expect("an item's fields") {
            row[field] = value.clone();
        }
        self.sfx("item")
            .prop(DROP, json!({ "type": "none" }))
            .rarity(PLAIN, 1, json!({}))
            .row("item", name, row)
            .asset(&icon, png(item::ICON_SIZE.0, item::ICON_SIZE.1))
            .asset(&card, png(item::CARD_SIZE.0, item::CARD_SIZE.1))
    }

    /// An equipment item of `fields`, as [`Game::item`] makes one, with the equipment category
    /// [`GEAR`] its kind names declared.
    pub fn equipment(self, name: &str, fields: Value) -> Game {
        self.equipment_category(GEAR).item(name, fields)
    }

    /// An equipment category, named after its file.
    pub fn equipment_category(self, name: &str) -> Game {
        self.row("equipment_category", name, json!({ "name": name }))
    }

    /// An item rarity of `rank` and `fields`, named after its file, in one grey.
    pub fn rarity(self, name: &str, rank: u32, fields: Value) -> Game {
        let mut row = json!({
            "name": name,
            "rank": rank,
            "gradient": { "from": [128, 128, 128], "to": [128, 128, 128] },
            "dropped": { "named": { "type": "on_key" } },
        });
        for (field, value) in fields.as_object().expect("a rarity's fields") {
            row[field] = value.clone();
        }
        self.row("item_rarity", name, row)
    }

    /// A card style of `fields`, named after its file, on a grey ground.
    pub fn card_style(self, name: &str, fields: Value) -> Game {
        let mut row = json!({ "ground": { "from": [128, 128, 128], "to": [96, 96, 96] } });
        for (field, value) in fields.as_object().expect("a card style's fields") {
            row[field] = value.clone();
        }
        self.row("card_style", name, row)
    }

    /// A quest of `fields`, named after its file, with a picture for its art. It is named to its
    /// players in the colour of the default card style.
    pub fn quest(self, name: &str, fields: Value) -> Game {
        let art = format!("quests/{name}.png");
        let mut row = json!({ "art": art });
        for (field, value) in fields.as_object().expect("a quest's fields") {
            row[field] = value.clone();
        }
        self.default_card_style()
            .row("quest", name, row)
            .asset(&art, png(1, 1))
    }

    /// The card style a quest or a skill with none of its own is drawn in, and named in the
    /// colour of: a plain one, unless the test declared its own.
    pub fn default_card_style(self) -> Game {
        if self
            .files
            .contains_key(&fields_path("card_style", "default"))
        {
            self
        } else {
            self.card_style("default", json!({}))
        }
    }

    /// An icon of the interface, named after its file: a blank picture.
    pub fn interface_icon(self, name: &str) -> Game {
        let image = format!("icons/interface/{name}.png");
        self.row("interface_icon", name, json!({ "image": image }))
            .asset(&image, png(1, 1))
    }

    /// Changes the fields of a file declared before.
    pub fn edit(mut self, table: &str, name: &str, change: impl FnOnce(&mut Value)) -> Game {
        let file = fields_path(table, name);
        let bytes = self
            .files
            .get(&file)
            .unwrap_or_else(|| panic!("no {table} `{name}` declared"));
        let mut row: Value = serde_json::from_slice(bytes).expect("a declared file is json");
        change(&mut row);
        self.put(&file, json_bytes(&row));
        self
    }

    /// A character of `health`, drawn with a model of its own of the same name, that does only what
    /// its `modules` make it do.
    pub fn npc(self, name: &str, health: f32, modules: Value) -> Game {
        self.model(name, 1.5, json!([])).row(
            "npc",
            name,
            json!({
                "name": name,
                "appearance": { "model": path("model", name) },
                "stats": stats(health),
                "modules": modules,
                "leash": 8.0,
                "attitude": "friendly",
            }),
        )
    }

    /// A sound of a moment's silence.
    pub fn sfx(self, name: &str) -> Game {
        self.row("sfx", name, json!({ "volume": 1.0, "pitch": 1.0 }))
            .part("sfx", name, &SFX_CLIP.named("", "wav"), wav())
    }

    /// A babbling voice of silent letters, a character's `voice` module names it by its path.
    pub fn babble(self, name: &str) -> Game {
        let game = self
            .row("babble_bank", name, json!({ "volume": 0.22 }))
            .row(
                "babble",
                name,
                json!({
                    "babble_bank": path("babble_bank", name),
                    "pitch": 1.0,
                    "range": 1.5,
                    "pace": 12.0,
                }),
            );
        ('a'..='z').fold(game, |game, letter| {
            let letter = BABBLE_LETTERS.named(&letter.to_string(), "wav");
            game.part("babble_bank", name, &letter, wav())
        })
    }

    /// A cursor of a plain image, pointing with its corner.
    pub fn cursor(self, name: &str) -> Game {
        let image = format!("icons/cursors/{name}.png");
        self.row(
            "cursor",
            name,
            json!({ "image": image, "hotspot": { "x": 0, "y": 0 } }),
        )
        .asset(&image, png(1, 1))
    }

    /// An attention mark of a plain icon.
    pub fn mark(self, name: &str) -> Game {
        let icon = format!("icons/marks/{name}.png");
        let (width, height) = engine::systems::attention::MARK_ICON_SIZE;
        self.row("attention", name, json!({ "name": name, "icon": icon }))
            .asset(&icon, png(width, height))
    }

    /// An effect shader that draws nothing, of no parameters.
    pub fn shader(self, name: &str) -> Game {
        self.shader_on(name, Stage::EFFECT)
    }

    /// A visual effect shader that draws nothing, of no parameters, on `stage`; a cover or a prop
    /// that holds still.
    pub fn shader_on(self, name: &str, stage: Stage) -> Game {
        self.shader_of(name, stage, stage.spec().blank)
    }

    /// A visual effect shader of no parameters on `stage`, written as `source`.
    pub fn shader_of(self, name: &str, stage: Stage, source: &str) -> Game {
        self.row(
            "vfx_shader",
            name,
            json!({ "name": name, "stage": stage, "params": [] }),
        )
        .part(
            "vfx_shader",
            name,
            &SHADER_SOURCE.named("", "wgsl"),
            source.as_bytes().to_vec(),
        )
    }

    /// A visual effect of one light, dimming out over a second.
    pub fn vfx(self, name: &str) -> Game {
        let light = LightLayer {
            color: VfxColor {
                color: ColorFill::Value(Rgba::WHITE),
                brightness: 1.0,
                alpha: 1.0,
            },
            intensity: VfxTrack {
                keys: vec![(0.0, 1.0), (1.0, 0.0)],
                ease: VfxEase::Linear,
            },
            radius: Meters(4.0),
            flicker: 0.0,
            shadows_from: None,
            aura: None,
            place: LayerPlace::default(),
            run: LayerRun {
                delay: Seconds(0.0),
                duration: Seconds(1.0),
            },
        };
        let vfx = VfxDef {
            name: name.to_owned(),
            params: Vec::new(),
            layers: vec![VfxLayer::Light(light)],
            socket: None,
            on_actors_inside: None,
        };
        self.row("vfx", name, serde_json::to_value(vfx).expect("a vfx row"))
    }

    /// A model nobody would notice on the plain skeleton [`BODY`], declared with it unless the test
    /// declared it before, half a metre around and `height` tall.
    pub fn model(self, name: &str, height: f32, modules: Value) -> Game {
        self.model_of_radius(name, 0.5, height, modules)
    }

    fn model_of_radius(self, name: &str, radius: f32, height: f32, modules: Value) -> Game {
        let game = if self.files.contains_key(&fields_path("skeleton", BODY)) {
            self
        } else {
            self.skeleton(BODY)
        };
        game.model_shaped(name, BODY, radius, height, modules)
    }

    /// A model nobody would notice on the skeleton declared as `skeleton`, half a metre around and
    /// `height` tall, of one part of its own name.
    pub fn model_on(self, name: &str, skeleton: &str, height: f32, modules: Value) -> Game {
        self.model_shaped(name, skeleton, 0.5, height, modules)
    }

    fn model_shaped(
        self,
        name: &str,
        skeleton: &str,
        radius: f32,
        height: f32,
        modules: Value,
    ) -> Game {
        self.model_part(name, skeleton).row(
            "model",
            name,
            json!({
                "skeleton": path("skeleton", skeleton),
                "hitbox": { "radius": radius, "height": height },
                "parts": [path("model_part", name)],
                "modules": modules,
            }),
        )
    }

    /// A part nobody would notice on the skeleton declared as `skeleton`, one mesh for every build.
    pub fn model_part(self, name: &str, skeleton: &str) -> Game {
        self.row(
            "model_part",
            name,
            json!({ "skeleton": path("skeleton", skeleton), "meshes": [part_file(name)] }),
        )
        .asset(&part_file(name), skin_glb(&rig(), &[]))
    }

    /// A prop of a model nobody would notice, taking up `footprint` of the ground.
    pub fn prop(self, name: &str, footprint: Value) -> Game {
        self.prop_of(name, glb(&[]), json!({ "footprint": footprint }))
    }

    /// A prop of the model `model`, its row `fields`.
    pub fn prop_of(self, name: &str, model: Vec<u8>, fields: Value) -> Game {
        self.row("prop", name, fields)
            .part("prop", name, &PROP_GLB.named("", "glb"), model)
    }

    /// A blueprint `width` × `height` metres, of `variables`, whose scene holds `nodes`.
    pub fn blueprint(
        self,
        name: &str,
        (width, height): (u32, u32),
        variables: Value,
        nodes: Value,
    ) -> Game {
        let mut fields = json!({
            "size": { "width": width, "height": height },
        });
        if variables
            .as_object()
            .is_some_and(|variables| !variables.is_empty())
        {
            fields["variables"] = variables;
        }
        self.row("blueprint", name, fields).part(
            "blueprint",
            name,
            &SCENE.named("", "json"),
            json_bytes(&nodes),
        )
    }

    /// Changes the scene of the area or blueprint named `name`, declared before.
    pub fn edit_scene(mut self, table: &str, name: &str, change: impl FnOnce(&mut Value)) -> Game {
        let file = format!("{}/{}", path(table, name), SCENE.named("", "json"));
        let bytes = self
            .files
            .get(&file)
            .unwrap_or_else(|| panic!("no {table} `{name}` declared"));
        let mut scene: Value = serde_json::from_slice(bytes).expect("a declared scene is json");
        change(&mut scene);
        self.put(&file, json_bytes(&scene));
        self
    }

    /// An area of `map`'s ground: flat turf, painted rock where the map is blocked and beyond a map
    /// smaller than the smallest terrain, lit by day, with `modules` in its scene.
    pub fn area(self, name: &str, map: &Map, modules: Value) -> Game {
        let (width, height) = map.size();
        let size = GroundSize {
            width: (width as u32).max(MIN_SIDE),
            height: (height as u32).max(MIN_SIDE),
        };
        let blocked = |x: usize, y: usize| {
            map.0
                .get(y)
                .and_then(|row| row.as_bytes().get(x))
                .is_none_or(|cell| *cell == b'#')
        };
        let game = self.area_row(name, size, modules);
        let padded = size.width as usize > width || size.height as usize > height;
        if !padded && !map.0.iter().any(|row| row.contains('#')) {
            return game;
        }
        let paint = PaintMap::from_fn(size, |column, row| {
            let (x, y) = (
                (column / SAMPLES_PER_METER) as usize,
                (row / SAMPLES_PER_METER) as usize,
            );
            u8::from(blocked(x, y))
        });
        game.tiles(name, area::PAINT, &paint)
    }

    /// Declares an area `size` across with `map` in its top-left corner and open ground past it,
    /// its paint written only where the map blocks: an area as wide as a continent costs a test
    /// what its map does.
    pub fn area_of_size(self, name: &str, size: GroundSize, map: &Map, modules: Value) -> Game {
        let game = self.area_row(name, size, modules);
        let mut paint = PaintMap::plain(size);
        for (y, row) in map.0.iter().enumerate() {
            for (x, cell) in row.bytes().enumerate() {
                if cell != b'#' {
                    continue;
                }
                for dy in 0..SAMPLES_PER_METER {
                    for dx in 0..SAMPLES_PER_METER {
                        paint.set(
                            x as u32 * SAMPLES_PER_METER + dx,
                            y as u32 * SAMPLES_PER_METER + dy,
                            1,
                        );
                    }
                }
            }
        }
        if !paint.is_said() {
            return game;
        }
        game.tiles(name, area::PAINT, &paint)
    }

    /// The area `name`'s fields and scene, its ground plain turf.
    fn area_row(self, name: &str, size: GroundSize, modules: Value) -> Game {
        let game = self
            .terrains()
            .row(
                "lighting",
                name,
                json!({
                    "name": name,
                    "sun": { "elevation": 52.0, "azimuth": 215.0, "color": [255, 236, 190] },
                    "ambient": [98, 122, 160],
                    "grade": { "color": [255, 255, 255], "strength": 0.0 },
                    "moist_scatter": 12.0,
                }),
            )
            .climate(name, json!(ClimateDef::default()))
            .row(
                "area",
                name,
                json!({
                    "name": name,
                    "size": { "width": size.width, "height": size.height },
                    "relief": HEIGHTS,
                    "max_slope": 38.0,
                    "terrains": [path("terrain", TURF), path("terrain", ROCK)],
                    "lighting": path("lighting", name),
                    "climate": path("climate", name),
                }),
            );
        game.part("area", name, &SCENE.named("", "json"), json_bytes(&modules))
    }

    /// Declares the climate of the area `name`, a file of its own named as the area is: `fields`
    /// in place of the still air an area is declared in.
    pub fn climate(self, name: &str, mut fields: Value) -> Game {
        fields["name"] = json!(name);
        self.row("climate", name, fields)
    }

    /// Declares the population `name` of `fields`: what spawns, and where and how thickly it lives
    /// where a test says.
    pub fn population(self, name: &str, mut fields: Value) -> Game {
        fields["name"] = json!(name);
        self.row("population", name, fields)
    }

    /// Declares an area `size` across whose climate's air is `air`, and the land `name` over it, of
    /// `design`, as [`Self::land`] declares it, and generates the land over the area as
    /// `rift generate` does.
    pub fn landscape(self, name: &str, size: GroundSize, air: Air, design: Value) -> Game {
        let relief = Relief {
            lowest: Meters(LANDSCAPE_LOWEST),
            highest: Meters(LANDSCAPE_HIGHEST),
            detail: LANDSCAPE_DETAIL,
            roughness: 0,
        };
        let climate = ClimateDef {
            air: Some(air),
            ..ClimateDef::default()
        };
        self.area_row(name, size, json!([]))
            .climate(name, json!(climate))
            .edit("area", name, |row| {
                row["relief"] = json!(relief);
                let listed = row["terrains"]
                    .as_array_mut()
                    .expect("an area lists its terrains");
                for material in [Material::Gravel, Material::Sand] {
                    listed.push(json!(path("terrain", &landscape_terrain(material))));
                }
                row["made_terrains"] = landscape_beds();
            })
            .land(name, design)
            .generated(name)
    }

    /// Declares the land recipe `name`, of `design`, and has the area `name` name it: the fields
    /// of a land file with the seed the area generates it from, 1 without, and, where the design
    /// gives none, the rules of where each of its grounds lies. Each of the grounds is a terrain of its own under a picture of its own, and the pond
    /// is its every liquid.
    pub fn land(self, name: &str, design: Value) -> Game {
        let game = Material::VARIANTS
            .iter()
            .fold(self.pond(), |game, &material| {
                let terrain = landscape_terrain(material);
                let (pixels, tile) = ground_picture(material, LANDSCAPE_PICTURE);
                let picture = format!("pictures/{terrain}.png");
                game.asset(&picture, pixels_png(LANDSCAPE_PICTURE, &pixels))
                    .row(
                        "terrain",
                        &terrain,
                        json!({
                            "name": terrain,
                            "color": [255, 255, 255, 255],
                            "picture": { "image": picture, "tile": tile },
                            "surface": path("surface", TURF),
                            "walk": "walkable",
                        }),
                    )
            });
        let mut land = design;
        let seed = land
            .as_object_mut()
            .and_then(|land| land.remove("seed"))
            .unwrap_or(json!(1));
        if land.get("grounds").is_none() {
            land["grounds"] = landscape_grounds();
        }
        game.row("land", name, land).edit("area", name, |area| {
            area["land"] = json!({ "recipe": path("land", name), "seed": seed });
        })
    }

    /// Declares the land names `name`, of `fields`, and has the area `name` name them.
    pub fn land_names(self, name: &str, fields: Value) -> Game {
        self.row("land_names", name, fields)
            .edit("area", name, |area| {
                area["names"] = json!(path("land_names", name));
            })
    }

    /// Names the land of the area `name` as the file it names lays it out, as `rift regions`
    /// does.
    pub fn named(mut self, name: &str) -> Game {
        let reader = FolderReader::new(self.registry(), Arc::new(self.folder()));
        let area_path = path("area", name);
        let mut area: AreaDef = reader
            .read(&area_path)
            .unwrap_or_else(|errors| panic!("{area_path} does not read: {errors:?}"));
        naming::name_named(&reader, &mut area).unwrap_or_else(|why| panic!("{area_path}: {why}"));
        let written = reader
            .write(&area_path, &area)
            .unwrap_or_else(|error| panic!("{area_path} does not write: {error}"));
        for (file, bytes) in written.files {
            self.put(&file, bytes);
        }
        self
    }

    /// Generates over the area `name` the land it names, as `rift generate` does.
    pub fn generated(mut self, name: &str) -> Game {
        let reader = FolderReader::new(self.registry(), Arc::new(self.folder()));
        let area_path = path("area", name);
        let mut area: AreaDef = reader
            .read(&area_path)
            .unwrap_or_else(|errors| panic!("{area_path} does not read: {errors:?}"));
        landform::generate_named(&reader, &mut area)
            .unwrap_or_else(|refused| panic!("{area_path}: {}", refused.why));
        let written = reader
            .write(&area_path, &area)
            .unwrap_or_else(|error| panic!("{area_path} does not write: {error}"));
        for (file, bytes) in written.files {
            self.put(&file, bytes);
        }
        for file in written.removed {
            self.files.remove(&file);
        }
        self
    }

    /// Raises the ground of the area `area` to `heights`, which span the heights every declared
    /// area's ground does.
    pub fn ground(self, area: &str, heights: &Heightfield) -> Game {
        self.tiles(area, area::HEIGHT, heights)
    }

    /// Lays `liquid` on the area `area`, as the one liquid the area names: the pond.
    pub fn liquid(self, area: &str, liquid: &LiquidSurface) -> Game {
        let game = self.pond().edit("area", area, |row| {
            row["liquids"] = json!([path("liquid", POND)]);
        });
        game.tiles(area, area::LIQUID, liquid)
    }

    /// Writes every tile `grid` says anything of into the area `area`'s bundle, as the part of
    /// `spec` named after it.
    pub fn tiles<T: GroundValue>(self, area: &str, spec: PartSpec, grid: &GroundGrid<T>) -> Game {
        grid.sources()
            .into_iter()
            .filter_map(|key| Some((key, grid.encode_tile(key)?)))
            .fold(self, |game, (key, bytes)| {
                game.part(
                    "area",
                    area,
                    &spec.named(&key.name(), "png"),
                    bytes.to_vec(),
                )
            })
    }

    /// The pond: a liquid drawn by a shader that draws nothing, which sounds like nothing else to
    /// wade, slows nobody however deep it stands, and floats what draws no more than it.
    pub fn pond(self) -> Game {
        self.shader_on(POND, LIQUID)
            .sfx(POND)
            .row(
                "surface",
                POND,
                json!({ "name": "Pond", "footstep": path("sfx", POND) }),
            )
            .row("liquid", POND, still_liquid("Pond"))
    }

    /// The two terrains every declared area is painted with: turf to walk on and rock that
    /// blocks, each sounding like a step, a tick of a clip unlike any other declared sound.
    pub fn terrains(self) -> Game {
        self.sfx(STEP)
            .part(
                "sfx",
                STEP,
                &SFX_CLIP.named("", "wav"),
                wav_of(&[0, 64, 0, -64, 0, 64, 0, -64]),
            )
            .row(
                "surface",
                TURF,
                json!({ "name": "Turf", "footstep": path("sfx", STEP) }),
            )
            .row(
                "terrain",
                TURF,
                json!({
                    "name": "Turf",
                    "color": [106, 143, 59, 255],
                    "surface": path("surface", TURF),
                    "walk": "walkable",
                }),
            )
            .row(
                "terrain",
                ROCK,
                json!({
                    "name": "Rock",
                    "color": [96, 96, 104, 255],
                    "surface": path("surface", TURF),
                    "walk": "blocks",
                }),
            )
    }

    pub fn load(self) -> Content {
        self.try_load().unwrap_or_else(|report| panic!("{report}"))
    }

    /// The game loaded as a server or a client loads it to play: trusting it was checked, holding
    /// of its ground only what play comes to.
    pub fn load_to_play(self) -> Content {
        engine::core::content::load(
            self.registry(),
            Arc::new(self.folder()),
            version::build(),
            "the test game did not load",
            engine::core::content::LoadPurpose::Play,
        )
        .unwrap_or_else(|report| panic!("{report}"))
    }

    /// The rules of the flaws the game loads with, held to every rule: what is wrong with the
    /// world its files make, which it loads with all the same.
    pub fn flaws(self) -> Vec<&'static str> {
        let content = engine::core::content::load(
            self.registry(),
            Arc::new(self.folder()),
            version::build(),
            "the test game did not load",
            engine::core::content::LoadPurpose::Check,
        )
        .unwrap_or_else(|report| panic!("{report}"));
        content
            .flaws()
            .iter()
            .map(|flaw| flaw.problem.rule)
            .collect()
    }

    /// Holds the game to everything a whole game must provide besides what it declares: every file
    /// the engine itself requires, and every quest and shop within a character's reach.
    pub fn whole(mut self) -> Game {
        self.whole = true;
        self
    }

    pub fn try_load(self) -> Result<Content, LoadReport> {
        engine::core::content::load(
            self.registry(),
            Arc::new(self.folder()),
            version::build(),
            "the test game did not load",
            engine::core::content::LoadPurpose::Check,
        )
        .and_then(Content::held)
    }

    /// The game loaded again after `earlier` passed a thorough load, as an editor loads a folder
    /// after an edit: its folder vouches for every file that holds what it held, and for every
    /// bundle holding the parts it held, so what the earlier load worked out of them is taken in.
    pub fn try_load_after(self, earlier: &Game) -> Result<Content, LoadReport> {
        let passed = engine::core::content::load(
            earlier.registry(),
            Arc::new(earlier.folder()),
            version::build(),
            "the earlier test game did not load",
            engine::core::content::LoadPurpose::Check,
        )
        .unwrap_or_else(|report| panic!("{report}"));
        engine::core::content::load_again(
            self.registry(),
            Arc::new(AsWas {
                now: self.folder(),
                was: earlier.folder(),
            }),
            version::build(),
            "the test game did not load",
            engine::core::content::LoadPurpose::Check,
            Some(passed),
        )
        .and_then(Content::held)
    }

    /// What the game is held to: a whole game's every type, settings and fixture, or, unless it is
    /// whole, only the types of the files declared, with the settings if there are any.
    pub fn registry(&self) -> &'static ContentRegistry {
        match (self.whole, &self.settings) {
            (true, _) => engine::systems::registry(),
            (false, Some(_)) => &SETTLED_TABLES,
            (false, None) => &TABLES,
        }
    }

    /// Writes the folder's files under `dir`, as a game folder on disk.
    pub fn write_to(&self, dir: &Path) {
        for (path, bytes) in self.folder().files {
            let file = dir.join(path);
            std::fs::create_dir_all(file.parent().expect("a parent folder")).expect("folders");
            std::fs::write(file, bytes).expect("a written file");
        }
    }

    /// The folder of every file declared, and of the settings file holding the settings.
    pub fn folder(&self) -> MemoryFolder {
        let mut files = self.files.clone();
        if let Some(settings) = &self.settings {
            let mut settings = settings.clone();
            if settings.get("content_version").is_none() {
                settings["content_version"] = json!(self.registry().version().0);
            }
            files.insert(SETTINGS_FILE.to_owned(), json_bytes(&settings).into());
        }
        MemoryFolder {
            name: "test game".to_owned(),
            files,
        }
    }

    fn put(&mut self, path: &str, bytes: Vec<u8>) {
        self.files.insert(path.to_owned(), bytes.into());
    }
}

/// A folder that vouches for what it holds as `was` held it.
struct AsWas {
    now: MemoryFolder,
    was: MemoryFolder,
}

impl AsWas {
    fn parts<'f>(folder: &'f MemoryFolder, bundle: &str) -> Vec<&'f String> {
        let inside = format!("{bundle}/");
        folder
            .files
            .keys()
            .filter(|file| file.starts_with(&inside))
            .collect()
    }
}

impl ContentFolder for AsWas {
    fn name(&self) -> String {
        self.now.name()
    }

    fn entries(&self, dir: &str) -> Vec<FolderEntry> {
        self.now.entries(dir)
    }

    fn read(&self, file: &str) -> std::io::Result<Vec<u8>> {
        self.now.read(file)
    }

    fn checked(&self, file: &str) -> Option<FileHash> {
        let now = self.now.files.get(file)?;
        (self.was.files.get(file) == Some(now)).then(|| FileHash::of(now))
    }

    fn checked_parts(&self, bundle: &str, _parts: &FileHash) -> bool {
        AsWas::parts(&self.now, bundle) == AsWas::parts(&self.was, bundle)
    }

    fn version(&self, file: &str) -> Option<FileVersion> {
        self.now.version(file)
    }
}

/// The file holding the fields of the file of type `table` named `name`.
fn fields_path(table: &str, name: &str) -> String {
    let file = path(table, name);
    match engine::systems::registry().shape_of(table) {
        Some(FileShape::Bundle) => format!("{file}/{CONFIG_FILE}"),
        _ => file,
    }
}

impl Default for Game {
    fn default() -> Game {
        Game::new()
    }
}

impl Map {
    /// Open ground, `width` × `height`.
    pub fn open(width: usize, height: usize) -> Map {
        Map(vec![".".repeat(width); height])
    }

    pub fn of(rows: &[&str]) -> Map {
        Map(rows.iter().map(|row| (*row).to_owned()).collect())
    }

    fn size(&self) -> (usize, usize) {
        (self.0.first().map_or(0, String::len), self.0.len())
    }
}

/// A fighter's stats at full `health`: six damage a hit at 1.2 hits a second from a metre and a half
/// away, walking four metres a second, working resources at their stated time and chances.
pub fn stats(health: f32) -> Value {
    json!({
        "health": health,
        "max_health": health,
        "damage": 6.0,
        "attack_speed": 1.2,
        "attack_delay": 200.0,
        "movement_speed": 4.0,
        "range": 1.5,
        "gathering_speed": 1.0,
        "gathering_efficiency": 0.0,
        "crafting_speed": 100.0,
    })
}

fn json_bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec_pretty(value).expect("json")
}

/// How every test game types its lines out.
pub fn typing() -> Typing {
    Typing {
        pace: CharactersPerSecond(45.0),
        slowest: CharactersPerSecond(15.0),
        fastest: CharactersPerSecond(120.0),
        slow_by: 2.5,
    }
}

/// How every test game sets its styled text.
fn lettering() -> Lettering {
    let swing = |rate: f32, step: f32, reach: f32| Swing {
        rate: RadiansPerSec(rate),
        step: Radians(step),
        reach,
    };
    Lettering {
        whisper: WhisperLettering {
            size: 0.9,
            opacity: 0.7,
        },
        shout_size: 1.3,
        caps: CapLettering {
            size: 0.85,
            room: 0.3,
        },
        halo: 1.5,
        wave: swing(5.0, 0.8, 2.5),
        shake: ShakeLettering {
            across: swing(53.0, 7.1, 1.2),
            down: swing(47.0, 3.3, 1.2),
        },
        pulse: swing(3.0, 0.4, 0.05),
    }
}

/// How every test game's babbling voices speak.
pub fn speech() -> Speech {
    let shift = |lift: f32, loudness: f32| VoiceShift {
        lift: Semitones(lift),
        loudness,
    };
    Speech {
        gaps: SpeechGaps {
            word: Seconds(0.05),
            clause: Seconds(0.12),
            sentence: Seconds(0.24),
        },
        question_rise: Semitones(4.0),
        statement_fall: Semitones(-1.5),
        exclaimed: shift(1.5, 1.2),
        shout: shift(1.0, 1.35),
        whisper: shift(-1.0, 0.6),
        pitches: 9,
    }
}

/// How every test game is heard.
fn hearing() -> Hearing {
    Hearing {
        wide: Meters(12.0),
        deep: Meters(9.0),
        repeats_after: Seconds(0.1),
        glide: Seconds(0.75),
    }
}

/// The look every test game has.
pub fn look() -> Look {
    Look {
        camera: CameraFraming {
            fov: Degrees(32.0),
            pitch: Degrees(55.0),
            lowest_pitch: Degrees(5.0),
            highest_pitch: Degrees(75.0),
            turn_step: Degrees(45.0),
            tilt_step: Degrees(10.0),
            zooms: Zooms {
                close: Meters(18.0),
                middle: Meters(28.0),
                wide: Meters(40.0),
            },
            turn_ease: Seconds(0.1),
            zoom_ease: Seconds(0.2),
            shot_ease: Seconds(0.2),
        },
        picture: PictureGrade {
            bloom: 0.3,
            saturation: 0.88,
            exposure: Stops(1.85),
            void: Rgb([15, 17, 20]),
        },
        sky: SkyLook {
            air_per_metre: 10.0,
            dust: 1.0,
            far_ground: Rgb([104, 112, 92]),
            moisture_of_cloud: 0.3,
            sky_share: 0.25,
            sky_light: 0.3,
            sun_size: Degrees(0.53),
            moon_size: Degrees(3.0),
            moonlight: Rgb([158, 184, 255]),
            moon_share: 0.06,
            adapting: 0.5,
            most_adapted: Stops(1.0),
            dusk_begins: Degrees(6.0),
            night_falls: Degrees(-10.0),
            night_ambient: 0.12,
            cloud_dimming: 0.45,
        },
        clouds: CloudLook {
            height: Meters(150.0),
            speed: MetersPerSec(Meters(2.5)),
            fair_shade: 0.35,
            storm_shade: 0.9,
            clear_sky: 0.8,
            full_cover: 0.2,
            softness: 0.16,
        },
        light: LightLook {
            sun_lux: 2600.0,
            ambient_nits: 800.0,
        },
        materials: SurfaceFinish {
            roughness: 0.8,
            reflectance: 0.5,
            metal_roughness: 0.45,
            metallic: 0.7,
        },
        clearing: ClearingLook {
            fades: Seconds(0.2),
            radius: Meters(2.2),
        },
        presence_fades: Seconds(0.0),
    }
}

/// The terrain of an area made from a landscape that lies where its ground is `material`.
fn landscape_terrain(material: Material) -> String {
    let name: &'static str = material.into();
    format!("ground_{name}")
}

/// Where each ground of a landscape lies, as land shaped by weather lays it: sand and gravel
/// under its liquids, bare rock on cliffs, glacier ice where it lies coldest and
/// gentle enough to hold it, snow where it lies cold and gentle enough, scree under the cliffs and
/// where it lies too cold for anything to grow, dirt where it lies dry or barely warm enough, and
/// grass everywhere else.
fn landscape_grounds() -> Value {
    let terrain = |material: Material| path("terrain", &landscape_terrain(material));
    json!([
        { "terrain": terrain(Material::Gravel), "under_liquid": true, "slope": { "from": 6.0 } },
        { "terrain": terrain(Material::Sand), "under_liquid": true },
        { "terrain": terrain(Material::Rock), "slope": { "from": 40.0 } },
        { "terrain": terrain(Material::Ice), "warmth": { "to": -10.0 }, "slope": { "to": 30.0 } },
        { "terrain": terrain(Material::Snow), "warmth": { "to": -2.0 }, "slope": { "to": 36.0 } },
        { "terrain": terrain(Material::Gravel), "slope": { "from": 30.0 } },
        { "terrain": terrain(Material::Gravel), "warmth": { "to": -1.0 } },
        { "terrain": terrain(Material::Dirt), "warmth": { "to": 3.0 } },
        { "terrain": terrain(Material::Dirt), "wetness": { "to": 0.12 } },
        { "terrain": terrain(Material::Grass) },
    ])
}

/// What a landscape's ground lies under at its liquids, at the ground's own scale finer than its
/// land's samples: gravel and sand under the liquid, and sand along it.
fn landscape_beds() -> Value {
    let terrain = |material: Material| path("terrain", &landscape_terrain(material));
    json!([
        { "terrain": terrain(Material::Gravel), "under_liquid": true, "slope": { "from": 6.0 } },
        { "terrain": terrain(Material::Sand), "under_liquid": true },
        { "terrain": terrain(Material::Sand), "shore": 20.0, "slope": { "to": 14.0 } },
    ])
}

/// How low and high a landscape's area lies, how rugged it is made below its land's samples, and
/// how many pixels across each of its terrains' pictures is.
const LANDSCAPE_LOWEST: f64 = -3000.0;
const LANDSCAPE_HIGHEST: f64 = 6000.0;
const LANDSCAPE_DETAIL: u16 = 300;
const LANDSCAPE_PICTURE: u32 = 512;
