use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use engine::core::audio::playback::SFX_CLIP;
use engine::core::babble::BABBLE_LETTERS;
use engine::core::content::{
    CONFIG_FILE, Content, ContentFile, ContentFolder, ContentId, ContentRegistry, FileHash,
    FileShape, FileVersion, FolderEntry, LoadReport, MemoryFolder, PartSpec, RULES_FILE, SETTINGS,
    SETTINGS_FILE, content_path, default_file, name_of, table_of, version,
};
use engine::core::ground::{
    GroundGrid, GroundSize, GroundValue, Heightfield, LiquidSurface, MIN_SIDE, PaintMap, Relief,
    SAMPLES_PER_METER,
};
use engine::core::math::Rgba;
use engine::core::units::{Meters, MetersPerSec};
use engine::core::units::{Millis, Seconds};
use engine::core::vfx::shader::SHADER_SOURCE;
use engine::core::vfx::{
    ColorFill, LayerPlace, LayerRun, LightLayer, Stage, VfxColor, VfxDef, VfxEase, VfxLayer,
    VfxTrack,
};
use engine::systems::actor::Action;
use engine::systems::area;
use engine::systems::area::prop::PROP_GLB;
use engine::systems::area::scene::SCENE;
use engine::systems::area::stages::RAIN;
use engine::systems::item;
use engine::systems::liquid::LIQUID;
use serde_json::{Value, json};
use strum::VariantArray;

use crate::art::{glb, library_glb, png, rig, rig_glb, skin_glb, wav, wav_of};
use crate::defaults;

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

/// The area seen behind the character select of a game whose settings name none.
pub const CHARACTER_SELECT_AREA: &str = "character_select";

/// The files of that area: three slots in a row, looked on from the south.
static CHARACTER_SELECT: LazyLock<BTreeMap<String, Arc<[u8]>>> = LazyLock::new(|| {
    let slot = |x: f32| json!({ "at": { "x": x, "y": 4.0 } });
    let mut files = Game::new()
        .area(CHARACTER_SELECT_AREA, &Map::open(8, 8), json!([]))
        .edit("area", CHARACTER_SELECT_AREA, |area| {
            area["overlook"] = json!({
                "eye": { "x": 4.0, "y": 7.5 }, "eye_height": 2.0,
                "target": { "x": 4.0, "y": 4.0 }, "target_height": 1.0,
                "fov": 40.0,
                "slots": [slot(2.0), slot(4.0), slot(6.0)],
            });
        })
        .files;
    files.remove(SETTINGS_FILE);
    files
});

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

/// The rarity and the sounds of every item a test declares without naming its own.
const PLAIN: &str = "plain";
const QUIET: &str = "quiet";

/// The category every item held in the hand is of, unless the test names another, and the stance of
/// everything held.
pub const GEAR: &str = "gear";

/// The kinds of status of [`Game::status`]: one that does good and one that does harm.
const BUFF: &str = "buff";
const DEBUFF: &str = "debuff";

/// The terrains and the footstep of every area a test declares.
pub const TURF: &str = "turf";
pub const ROCK: &str = "rock";
/// A liquid that looks and sounds as the pond does: waded without slowing anyone however deep it
/// stands, still, smooth, and floating what draws no more than it.
pub fn still_liquid() -> Value {
    json!({
        "color": [22, 74, 112],
        "clarity": 4.0,
        "murk": 0.2,
        "drawn_by": { "shader": path("vfx_shader", POND) },
        "footstep": path("sfx", POND),
        "wading": { "slowest": 1.0, "deepest": 100.0, "too_deep": 1.0e6 },
    })
}

/// The liquid [`Game::liquid`] lays.
pub const POND: &str = "pond";
/// The sound of a step on both terrains of every area a test declares.
pub const STEP: &str = "step";

/// A place of a scene that strews `scatter` over the box `x, y, w, h` from `seed`.
pub fn strewn_over(mut scatter: Value, region: [f64; 4], seed: u64) -> Value {
    scatter["seed"] = json!(seed);
    json!({ "type": "place", "outlines": [box_border(region)], "scatter": scatter })
}

/// The outline of a place of a scene over the box `x, y, w, h`.
pub fn box_border([x, y, w, h]: [f64; 4]) -> Value {
    json!([
        { "x": x, "y": y },
        { "x": x + w, "y": y },
        { "x": x + w, "y": y + h },
        { "x": x, "y": y + h },
    ])
}

/// What names the content of type `table` a test declares as `name`: a row of the rules its word,
/// and a file its path. That is the fixture of that name where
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
    match shape {
        FileShape::Row => name.to_owned(),
        FileShape::Json | FileShape::Bundle => content_path("", name, table, shape),
    }
}

/// Where every test game keeps the catalog of what it says.
const MESSAGES_FILE: &str = "game.messages.json";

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

    /// The file of type `table` named `name`, of `fields`: the file itself, or a bundle's config. Of
    /// a type the rules list, the row of the word `name`, after those declared before.
    pub fn row(mut self, table: &str, name: &str, fields: Value) -> Game {
        if is_listed(table) {
            return self.edit_rules(|rules| {
                let mut row = json!({ "word": name });
                for (field, value) in fields.as_object().expect("a row's fields") {
                    row[field] = value.clone();
                }
                match rules.row(table, name) {
                    Some(declared) => *declared = row,
                    None => rules.list(table).push(row),
                }
            });
        }
        let file = fields_path(table, name);
        self.put(&file, json_bytes(&fields));
        self
    }

    /// Changes the rules, those declared so far or none.
    fn edit_rules(mut self, change: impl FnOnce(&mut Rules)) -> Game {
        let mut rules = self
            .files
            .get(RULES_FILE)
            .map_or_else(Rules::default, |bytes| {
                Rules(serde_json::from_slice(bytes).expect("the rules are json"))
            });
        change(&mut rules);
        self.put(
            RULES_FILE,
            serde_json::to_vec_pretty(&rules.0).expect("json"),
        );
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

    /// The game's own settings, at the content version this build reads unless they name one, over
    /// default settings that state all a game can leave to them, and the catalog of what it says,
    /// which says nothing but what its default catalog does.
    pub fn settings(mut self, settings: Value) -> Game {
        self.settings = Some(settings);
        self.put(MESSAGES_FILE, b"{}".to_vec());
        self
    }

    /// Changes what the game says other than its default catalog, declared with its settings.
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

    /// A playable class, the preset it starts in, and settings that start every new character of it at
    /// `x`, `y` in `area`.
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
                    "look": { "preset": path("model_preset", "hero") },
                    "xp": [0],
                    "skill_points": [1],
                }),
            )
            .asset("icons/hero.png", png(1, 1))
            .settings(json!({
                "name": "Test",
                "start": { "area": path("area", area), "x": x, "y": y },
                "player": { "classes": [path("class", "hero")], "stats": stats(30.0) },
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
                "target": "enemy",
                "points": [1],
                "power": 1.0,
                "basic_attack": true,
                "scripts": [{ "script": path("script", "strike") }],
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
            json!({ "stance": path("stance", "sword"), "skills": [path("skill", "strike")] }),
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

    /// A memory of whether something happened, forgotten as `forgets` says (`never`, `daily` or
    /// `leaving_area`).
    pub fn memory(self, name: &str, forgets: &str) -> Game {
        self.row(
            "memories",
            name,
            json!({ "name": name, "forgets": forgets }),
        )
    }

    /// A status of `fields`, with the two kinds of status declared: `buff` and `debuff`.
    pub fn status(self, name: &str, fields: Value) -> Game {
        let kind = |harmful: bool| json!({ "name": "Kind", "harmful": harmful });
        self.row("status_types", BUFF, kind(false))
            .row("status_types", DEBUFF, kind(true))
            .row("status_effect", name, fields)
    }

    /// A resource item that stacks up to `max` in a bag slot.
    pub fn resource(self, name: &str, max: u32) -> Game {
        self.item(name, json!({ "category": "material", "stack": max }))
    }

    /// An item of `fields`, named after its file, with an icon, of the plain rarity and of the set of
    /// quiet sounds, all of its own rather than its category's.
    pub fn item(self, name: &str, fields: Value) -> Game {
        let icon = format!("icons/{name}.png");
        let card = format!("cards/{name}_card.png");
        let mut row = json!({
            "name": name,
            "rarity": PLAIN,
            "look": path("prop", DROP),
            "icon": icon,
            "card": card,
            "sounds": QUIET,
        });
        for (field, value) in fields.as_object().expect("an item's fields") {
            row[field] = value.clone();
        }
        self.sounds()
            .prop(DROP, json!({ "type": "none" }))
            .plain_rarity()
            .row("item", name, row)
            .asset(&icon, png(item::ICON_SIZE.0, item::ICON_SIZE.1))
            .asset(&card, png(item::CARD_SIZE.0, item::CARD_SIZE.1))
    }

    /// An item held in the hand of `fields`, as [`Game::item`] makes one: of the category [`GEAR`]
    /// unless they name another.
    pub fn equipment(self, name: &str, mut fields: Value) -> Game {
        if fields.get("category").is_none() {
            fields["category"] = json!(GEAR);
        }
        self.equipment_category(GEAR).item(name, fields)
    }

    /// An item of `fields` worn on the body, whose category goes by the slot it is worn in.
    pub fn worn(self, name: &str, fields: Value) -> Game {
        let slot = category_of(&fields);
        self.sounds()
            .row(
                "categories",
                &slot,
                json!({ "name": slot, "slot": slot, "sounds": QUIET }),
            )
            .item(name, fields)
    }

    /// An item of `fields` kept in the tool slot, whose category goes by the work it does.
    pub fn tool(self, name: &str, fields: Value) -> Game {
        let work = category_of(&fields);
        self.sounds()
            .stance(GEAR, 1, "main")
            .row(
                "categories",
                &work,
                json!({
                    "name": work,
                    "held": "tool",
                    "stance": path("stance", GEAR),
                    "work": work,
                    "sounds": QUIET,
                }),
            )
            .item(name, fields)
    }

    /// A category of what is held in the hand, named after its word.
    pub fn equipment_category(self, name: &str) -> Game {
        self.sounds().stance(GEAR, 1, "main").row(
            "categories",
            name,
            json!({
                "name": name,
                "held": "hand",
                "stance": path("stance", GEAR),
                "sounds": QUIET,
            }),
        )
    }

    /// The set of quiet sounds every declared item and category is of.
    fn sounds(self) -> Game {
        let sfx = path("sfx", "item");
        self.sfx("item").row(
            "sounds",
            QUIET,
            json!({ "pick_up": sfx, "trade": sfx, "drop": sfx }),
        )
    }

    /// The most common rarity, whichever others were declared before it.
    fn plain_rarity(self) -> Game {
        let declared = self.rarity(PLAIN, json!({}));
        declared.edit_rules(|rules| {
            rules
                .list("rarities")
                .sort_by_key(|row| row["word"] != json!(PLAIN));
        })
    }

    /// An item rarity of `fields`, rarer than those declared before, named after its word, in one
    /// grey.
    pub fn rarity(self, name: &str, fields: Value) -> Game {
        let mut row = json!({
            "name": name,
            "colours": { "from": [128, 128, 128], "to": [128, 128, 128] },
        });
        for (field, value) in fields.as_object().expect("a rarity's fields") {
            row[field] = value.clone();
        }
        self.row("rarities", name, row)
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

    /// Changes the fields of a file or a row declared before.
    pub fn edit(mut self, table: &str, name: &str, change: impl FnOnce(&mut Value)) -> Game {
        if is_listed(table) {
            return self.edit_rules(|rules| {
                let row = rules.row(table, name);
                change(row.unwrap_or_else(|| panic!("no row `{name}` of {table} declared")));
            });
        }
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

    /// The file of type `table` declared as `from` moved to where one declared as `to` is, as an
    /// editor moves it: everything naming it follows, and it states the path it was made at. A row's
    /// word gives way the same.
    pub fn rename(mut self, table: &str, from: &str, to: &str) -> Game {
        let (from, to) = (path(table, from), path(table, to));
        let quoted = |path: &str| format!("\"{path}\"");
        let repointed = |json: &str| json.replace(&quoted(&from), &quoted(&to));
        let inside = format!("{from}/");
        self.files = std::mem::take(&mut self.files)
            .into_iter()
            .map(|(file, bytes)| {
                let bytes = match std::str::from_utf8(&bytes) {
                    Ok(json) if file.ends_with(".json") => repointed(json).into_bytes().into(),
                    _ => bytes,
                };
                match file.strip_prefix(&inside) {
                    Some(part) => (format!("{to}/{part}"), bytes),
                    None if file == from => (to.clone(), bytes),
                    None => (file, bytes),
                }
            })
            .collect();
        self.settings = self.settings.map(|settings| {
            serde_json::from_str(&repointed(&settings.to_string())).expect("settings")
        });
        let made_at = from;
        let moved = if is_listed(table) { &to } else { name_of(&to) };
        self.edit(table, moved, |row| {
            if row.get("id").is_none() {
                row["id"] = json!(made_at);
            }
        })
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
        let game = self.terrains().weather(name, json!({})).row(
            "area",
            name,
            json!({
                "name": name,
                "size": { "width": size.width, "height": size.height },
                "relief": { "lowest": HEIGHTS.lowest, "highest": HEIGHTS.highest },
                "steepest_walk": 38.0,
                "terrains": { "0": path("terrain", TURF), "1": path("terrain", ROCK) },
                "light": {
                    "sun": { "elevation": 52.0, "azimuth": 215.0, "color": [255, 236, 190] },
                    "ambient": [98, 122, 160],
                    "moist_scatter": 12.0,
                },
                "weather": path("weather", name),
            }),
        );
        game.part("area", name, &SCENE.named("", "json"), json_bytes(&modules))
    }

    /// Declares the weather of the area `name`, a file of its own named as the area is: `fields`
    /// in place of the still air an area is declared in.
    pub fn weather(self, name: &str, fields: Value) -> Game {
        self.row("weather", name, fields)
    }

    /// Has it able to rain in the area `name`, in drops drawn by a shader that draws nothing.
    pub fn rain(self, name: &str) -> Game {
        self.shader_on("falling", RAIN)
            .edit("weather", name, |weather| {
                weather["rain"] = json!({
                    "drawn_by": { "shader": path("vfx_shader", "falling") },
                    "shells": [4.0], "slant": 0.0, "wets": 10.0, "dries": 10.0,
                });
            })
    }

    /// Declares how warm the area `name` is at height zero, and how much colder a kilometre up.
    pub fn air(self, name: &str, warmth: f32, lapse: f32) -> Game {
        self.edit("area", name, |area| {
            area["air"] = json!({ "warmth": warmth, "lapse": lapse });
        })
    }

    /// Raises the ground of the area `area` to `heights`, which span the heights every declared
    /// area's ground does.
    pub fn ground(self, area: &str, heights: &Heightfield) -> Game {
        self.tiles(area, area::HEIGHT, heights)
    }

    /// Lays `liquid` on the area `area`, as the one liquid the area names: the pond.
    pub fn liquid(self, area: &str, liquid: &LiquidSurface) -> Game {
        let game = self.pond().edit("area", area, |row| {
            row["liquids"] = json!({ "0": path("liquid", POND) });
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
            .row("liquid", POND, still_liquid())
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
                "terrain",
                TURF,
                json!({
                    "color": [106, 143, 59, 255],
                    "footstep": path("sfx", STEP),
                }),
            )
            .row(
                "terrain",
                ROCK,
                json!({
                    "color": [96, 96, 104, 255],
                    "footstep": path("sfx", STEP),
                    "blocks": true,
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

    /// The default file of the type `table`, of `fields`, in place of the small one every type a
    /// test declares a file of has.
    pub fn default_file(mut self, table: &str, fields: Value) -> Game {
        self.put(&default_file(table), json_bytes(&fields));
        self
    }

    /// Changes the default file of the type `table`: the one declared, or the small one the files
    /// declared so far come with.
    pub fn edit_default(self, table: &str, change: impl FnOnce(&mut Value)) -> Game {
        let file = default_file(table);
        let mut fields = match self.files.get(&file) {
            Some(bytes) => serde_json::from_slice(bytes).expect("a declared file is json"),
            None => defaults::of(table, &self.files)
                .unwrap_or_else(|| panic!("a {table} has no default file")),
        };
        change(&mut fields);
        self.default_file(table, fields)
    }

    /// The folder of every file declared, of the settings file holding the settings, and of a small
    /// default file for each type a file is declared of that has one.
    pub fn folder(&self) -> MemoryFolder {
        let mut files = self.files.clone();
        let selects = (self.settings.as_ref()).is_some_and(|own| own.get("interface").is_none());
        if selects {
            for (file, bytes) in CHARACTER_SELECT.iter() {
                files.entry(file.clone()).or_insert_with(|| bytes.clone());
            }
        }
        let held = files.clone();
        let mut declared: BTreeSet<&str> = held.keys().filter_map(|file| holding(file)).collect();
        if self.settings.is_some() {
            declared.insert(SETTINGS);
        }
        for table in declared {
            let file = default_file(table);
            if !files.contains_key(&file)
                && let Some(fields) =
                    defaults::of(table, &self.files).or_else(|| defaults::of(table, &held))
            {
                files.insert(file, json_bytes(&fields).into());
            }
        }
        if let Some(settings) = &self.settings {
            let mut settings = settings.clone();
            if selects {
                settings["interface"] =
                    json!({ "character_select_area": path("area", CHARACTER_SELECT_AREA) });
            }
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

/// The rules a test declares, each list by its table.
#[derive(Default)]
struct Rules(BTreeMap<String, Vec<Value>>);

impl Rules {
    fn list(&mut self, table: &str) -> &mut Vec<Value> {
        self.0.entry(table.to_owned()).or_default()
    }

    fn row(&mut self, table: &str, word: &str) -> Option<&mut Value> {
        let rows = self.0.get_mut(table)?.iter_mut();
        rows.into_iter().find(|row| row["word"] == word)
    }
}

fn category_of(fields: &Value) -> String {
    let category = fields["category"].as_str();
    category.expect("the category of an item").to_owned()
}

/// Whether the rules list the content of the type `table`.
fn is_listed(table: &str) -> bool {
    engine::systems::registry().shape_of(table) == Some(FileShape::Row)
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

/// The type of the content file that `file` is or is a part of.
fn holding(file: &str) -> Option<&str> {
    file.match_indices('/')
        .map(|(at, _)| &file[..at])
        .chain([file])
        .find_map(table_of)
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
