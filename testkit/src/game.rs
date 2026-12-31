use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Arc, LazyLock};

use engine::core::babble::LETTERS;
use engine::core::content::files::{may_be_left_out, with_fields};
use engine::core::content::{
    Content, ContentFile, ContentFolder, ContentId, ContentRegistry, FileHash, FileShape,
    FileVersion, FolderEntry, LoadReport, MemoryFolder, PartSpec, RULES_FILE, SETTINGS,
    SETTINGS_FILE, content_path, default_file, fields_file, fields_text, gltf, name_of, table_of,
    without_extension,
};
use engine::core::ground::{
    GroundGrid, GroundSize, GroundValue, Heightfield, LiquidSurface, MIN_SIDE, PaintMap, Relief,
    SAMPLES_PER_METER,
};
use engine::core::units::{Meters, MetersPerSec};
use engine::core::units::{Millis, Seconds};
use engine::core::vfx::Stage;
use engine::systems::actor::Action;
use engine::systems::actor::body::BODY_GLB;
use engine::systems::actor::model::name_of_action;
use engine::systems::area;
use engine::systems::area::prop::PROP_GLB;
use engine::systems::area::scene::SCENE;
use engine::systems::area::stages::RAIN;
use engine::systems::area::{AreaDef, AreaId};
use engine::systems::input::map::{InputAction, InputBinding};
use engine::systems::item;
use engine::systems::liquid::LIQUID;
use engine::systems::notification::pop::PopShader;
use serde_json::{Value, json};
use strum::VariantArray;

use crate::art::{glb, png, pose_glb, rig, skin_glb, wav, wav_of};
use crate::off;
use crate::script::{chain, told};
use crate::{defaults, interface};
use bevy_math::Quat;

/// A game folder held in memory, of only the files a test declares, loaded by the engine's own
/// loader against every type a game is made of. A file the test leaves out is simply absent, so a
/// test that leans on more than it declares fails loudly at load or where the engine reads it.
pub struct Game {
    files: BTreeMap<String, Arc<[u8]>>,
    settings: Option<Value>,
    pub(crate) bound: Vec<(InputAction, InputBinding)>,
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

/// How long every clip of a declared body plays.
pub const CLIP: Millis = Millis(300.0);

/// When a declared body's attack lands.
pub const APEX: Millis = Millis(100.0);

/// The ground a declared body's walk and run cover, at size 1.
pub const WALK_PACE: MetersPerSec = MetersPerSec(Meters(1.0));
pub const RUN_PACE: MetersPerSec = MetersPerSec(Meters(3.0));

/// The relief of every declared area's ground: the heights it spans, made smooth.
pub const HEIGHTS: Relief = Relief {
    lowest: Meters(-8.0),
    highest: Meters(16.0),
    detail: 0,
    roughness: 0,
};

/// The glTF file of the body's piece declared as `name`.
pub fn piece_file(name: &str) -> String {
    format!("pieces/{name}.glb")
}

/// The clips a declared body carries: one per action, named as a body plays it, each `CLIP` long.
pub fn body_clips() -> Vec<(&'static str, Seconds)> {
    Action::VARIANTS
        .iter()
        .map(|action| (name_of_action(*action), CLIP.seconds()))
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
        "drawn_by": { "shader": path("shader", POND) },
        "footstep": path("sound", POND),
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

/// The folder of the letters [`Game::letters`] declares as `name`.
pub fn letters(name: &str) -> String {
    format!("letters/{name}")
}

/// The outline of a prop `width` × `depth` metres about its middle.
pub fn box_footprint(width: f64, depth: f64) -> Value {
    json!([box_border([-width / 2.0, -depth / 2.0, width, depth])])
}

/// The outline of a round prop `radius` metres about its middle.
pub fn round_footprint(radius: f64) -> Value {
    let corners = (0..24).map(|corner| {
        let angle = f64::from(corner) / 24.0 * std::f64::consts::TAU;
        json!({ "x": radius * angle.cos(), "y": radius * angle.sin() })
    });
    json!([corners.collect::<Vec<_>>()])
}

/// The area a test declares as `name`.
pub fn area_id(content: &Content, name: &str) -> AreaId {
    let id = content.by_path::<AreaDef>(&path("area", name));
    id.unwrap_or_else(|| panic!("no area `{name}`"))
}

/// What names the content of type `table` a test declares as `name`: a row of a list its word,
/// and a file its path, `<name>.<table>.json`, or `<name>.<table>` where its files' extensions are
/// left out or it is a bundle, at the top of the game folder.
pub fn path(table: &str, name: &str) -> String {
    let registry = engine::systems::registry();
    let shape = registry
        .shape_of(table)
        .unwrap_or_else(|| panic!("no content type `{table}`"));
    match shape {
        FileShape::Row | FileShape::RowOf(_) => name.to_owned(),
        _ => content_path("", name, table, shape),
    }
}

/// Where every test game keeps the catalog of what it says.
const MESSAGES_FILE: &str = "game.messages.json";

impl Game {
    pub fn new() -> Game {
        let mut game = Game {
            files: BTreeMap::new(),
            settings: None,
            bound: Vec::new(),
            whole: false,
        };
        game.put(SETTINGS_FILE, b"{}".to_vec());
        game
    }

    /// The file of type `table` named `name`, of `fields`: the file itself, or a bundle's config. Of
    /// a type the rules or the files of another list, the row of the word `name`, after those
    /// declared before: in the rules, or in the one list of the other type every such row is in.
    pub fn row(mut self, table: &str, name: &str, fields: Value) -> Game {
        let row = || {
            let mut row = json!({ "word": name });
            for (field, value) in fields.as_object().expect("a row's fields") {
                row[field] = value.clone();
            }
            row
        };
        match engine::systems::registry().shape_of(table) {
            Some(FileShape::Row) => {
                return self.edit_rules(|rules| match rules.row(table, name) {
                    Some(declared) => *declared = row(),
                    None => rules.list(table).push(row()),
                });
            }
            Some(FileShape::RowOf(lists)) => return self.listed(lists, (table, name), row()),
            _ => {}
        }
        let file = fields_path(table, name);
        self.put(&file, json_bytes(&fields));
        self
    }

    /// The row `row` of `table` that goes by `word`, in the list every row a test declares by
    /// itself is in: a file of the type `lists`.
    fn listed(self, lists: &str, (table, word): (&str, &str), row: Value) -> Game {
        let file = path(lists, table);
        self.edit_list(&file, table, |rows| {
            match rows.iter_mut().find(|row| row["word"] == word) {
                Some(declared) => *declared = row,
                None => rows.push(row),
            }
        })
    }

    /// Changes the rows of `table` in the list `file`, the one declared or one of none.
    fn edit_list(mut self, file: &str, table: &str, change: impl FnOnce(&mut Vec<Value>)) -> Game {
        let held = self.files.get(file);
        let mut list = held.map_or_else(
            || json!({ "name": table, table: [] }),
            |bytes| serde_json::from_slice(bytes).expect("the list is json"),
        );
        change(list[table].as_array_mut().expect("a list of rows"));
        self.put(file, json_bytes(&list));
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
        let file = engine::core::content::part_file(&path(table, name), part);
        self.put(&file, bytes.into());
        self
    }

    /// A routine of `fields`: behaviour several things share, which each names by its path.
    pub fn routine(self, name: &str, fields: Value) -> Game {
        self.row("routine", name, fields)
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

    /// A playable class, the body it starts in, which is the one the test declared as `hero` before
    /// where it did, and settings that start every new character of it at `x`, `y` in `area`.
    pub fn hero(self, area: &str, x: f64, y: f64) -> Game {
        let declared = self.files.contains_key(&fields_path("body", "hero"));
        let game = if declared {
            self
        } else {
            self.body_of("hero", &body_clips(), json!({}))
        };
        let hitbox = json!({ "radius": 0.35, "height": 2.0 });
        game.edit("body", "hero", |hero| hero["hitbox"] = hitbox)
            .row(
                "class",
                "hero",
                json!({
                    "name": "Hero",
                    "icon": "icons/hero.png",
                    "look": { "body": path("body", "hero") },
                    "xp": [0],
                    "skill_points": [1],
                }),
            )
            .asset("icons/hero.png", png(1, 1))
            .settings(json!({
                "name": "Test",
                "start": { "area": path("area", area), "x": x, "y": y },
                "player": { "classes": [path("class", "hero")], "stats": character_stats(30.0) },
            }))
    }

    /// A sword that, held, lets its wearer strike: a basic attack on one enemy, landing the wearer's
    /// damage at the height of its swing; it puts its wearer in the sword stance and takes the main
    /// hand.
    pub fn sword(self) -> Game {
        self.row(
            "skill",
            "strike",
            json!({
                "name": "Strike",
                "icon": "icons/strike.png",
                "target": "enemy",
                "points": [1],
                "power": 1.0,
                "basic_attack": true,
                "script": chain(json!({ "when_used": {} }), json!([
                    { "animate": { "move": "attack" } },
                    { "damage": {
                        "type": "none",
                        "amount": { "type": "stat", "stat": "damage" },
                        "who": told("target"),
                    } },
                ])),
            }),
        )
        .asset("icons/strike.png", png(1, 1))
        .stance("sword", "main_hand")
        .equipment(
            "sword",
            json!({ "stance": path("stances", "sword"), "skills": [path("skill", "strike")] }),
        )
    }

    /// A stance of what is held in `held_in`, as a stance of the rules says it, made of no others.
    pub fn stance(self, name: &str, held_in: &str) -> Game {
        self.row("stances", name, json!({ "name": name, "held_in": held_in }))
    }

    /// A stance a body is in when neighbouring hands show the two stances `parts`.
    pub fn stance_of(self, name: &str, parts: [&str; 2]) -> Game {
        self.row("stances", name, json!({ "name": name, "made_of": parts }))
    }

    /// A body nobody would notice, half a metre around and `height` tall, of the test rig, with a
    /// right and a left hand, carrying a clip named after every action, each [`CLIP`] long, which it
    /// plays for it; its attack lands at [`APEX`], and its walk and run cover [`WALK_PACE`] and
    /// [`RUN_PACE`].
    pub fn body(self, name: &str, height: f32) -> Game {
        let hitbox = json!({ "radius": 0.5, "height": height });
        self.body_of(name, &body_clips(), json!({ "hitbox": hitbox }))
    }

    /// A body as [`Game::body`] makes one two metres tall, carrying `clips` in place of a clip for
    /// every action, of `fields` over the plain body's.
    pub fn body_of(self, name: &str, clips: &[(&str, Seconds)], fields: Value) -> Game {
        let plays: serde_json::Map<String, Value> = Action::VARIANTS
            .iter()
            .map(|&action| name_of_action(action))
            .map(|action| (action.to_owned(), json!(action)))
            .collect();
        let mut row = json!({
            "hitbox": { "radius": 0.5, "height": 2.0 },
            "hands": [
                { "name": "right", "at": { "joint": "hand.r" } },
                { "name": "left", "at": { "joint": "hand.l" } },
            ],
            "plays": plays,
            "marks": {
                "attack": { "hit": APEX.0 },
                "walk": { "pace": WALK_PACE.0.0 },
                "run": { "pace": RUN_PACE.0.0 },
            },
        });
        for (field, value) in fields.as_object().expect("a body's fields") {
            row[field] = value.clone();
        }
        self.body_file(name, skin_glb(&rig(), clips), row)
    }

    /// Has the body declared as `body` play each of `plays` for the name it stands by, beside what
    /// it plays.
    pub fn plays(self, body: &str, plays: Value) -> Game {
        self.edit("body", body, |body| lay(&mut body["plays"], plays))
    }

    /// Has the body declared as `body` ridden as `ridden` says.
    pub fn ridden(self, body: &str, ridden: Value) -> Game {
        self.edit("body", body, |body| body["ridden"] = ridden)
    }

    /// Marks the clips `marks` names of the body declared as `body`, beside those marked.
    pub fn marks(self, body: &str, marks: Value) -> Game {
        self.edit("body", body, |body| lay(&mut body["marks"], marks))
    }

    /// Gives the body declared as `body` a clip called `name` that holds each joint `turns` names at
    /// its turn, in a file of its own made on the same rig.
    pub fn pose(self, body: &str, name: &str, turns: &[(&str, Quat)]) -> Game {
        let (rig, file) = (rig(), format!("poses/{name}.glb"));
        let joints: serde_json::Map<String, Value> = (rig.nodes.iter())
            .map(|joint| (joint.name.clone(), json!(joint.name)))
            .collect();
        let made = json!({ "clips": [file], "joints": joints });
        self.edit("body", body, |body| match &mut body["retarget"] {
            Value::Array(made_elsewhere) => made_elsewhere.push(made),
            none => *none = json!([made]),
        })
        .asset(&file, pose_glb(&rig, name, turns))
    }

    /// A body of the model `model`, signed as one taken in, its row `fields`.
    pub fn body_file(self, name: &str, model: Vec<u8>, fields: Value) -> Game {
        let signed = gltf::sign(&model).unwrap_or(model);
        self.row("body", name, fields)
            .part("body", name, &BODY_GLB.named("", "glb"), signed)
    }

    /// Gives the body declared as `body` the equipment slots `slots`, in their draw order.
    pub fn slots(self, body: &str, slots: &[&str]) -> Game {
        self.edit("body", body, |row| row["slots"] = json!(slots))
    }

    /// Gives the body declared as `body` pieces nobody would notice for `region`: a group named
    /// after it, of `pieces`, each a model at [`piece_file`].
    pub fn pieces(self, body: &str, region: &str, pieces: &[&str]) -> Game {
        let files = |piece: &&str| {
            let files = json!({ "files": [piece_file(piece)] });
            ((*piece).to_owned(), files)
        };
        let made: serde_json::Map<String, Value> = pieces.iter().map(files).collect();
        let game = self.edit("body", body, |row| {
            row["wardrobe"][region] = json!({ "covers": [region], "pieces": made });
        });
        pieces.iter().fold(game, |game, piece| {
            game.asset(&piece_file(piece), skin_glb(&rig(), &[]))
        })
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
            "art": card,
            "sounds": QUIET,
        });
        for (field, value) in fields.as_object().expect("an item's fields") {
            row[field] = value.clone();
        }
        self.sounds()
            .prop(DROP, json!([]))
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
            .stance(GEAR, "main_hand")
            .row(
                "categories",
                &work,
                json!({
                    "name": work,
                    "held": "tool",
                    "stance": path("stances", GEAR),
                    "work": work,
                    "sounds": QUIET,
                }),
            )
            .item(name, fields)
    }

    /// A category of what is held in the hand, named after its word.
    pub fn equipment_category(self, name: &str) -> Game {
        self.sounds().stance(GEAR, "main_hand").row(
            "categories",
            name,
            json!({
                "name": name,
                "held": "hand",
                "stance": path("stances", GEAR),
                "sounds": QUIET,
            }),
        )
    }

    /// The set of quiet sounds every declared item and category is of.
    fn sounds(self) -> Game {
        let sfx = path("sound", "item");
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

    /// A card style of the finish `finish`, named after its word.
    pub fn card_style(self, name: &str, finish: Value) -> Game {
        self.row("card_styles", name, json!({ "name": name, "card": finish }))
    }

    /// A quest of `fields`, named after its file, with a picture for its art.
    pub fn quest(self, name: &str, fields: Value) -> Game {
        let art = format!("quests/{name}.png");
        let mut row = json!({ "art": art });
        for (field, value) in fields.as_object().expect("a quest's fields") {
            row[field] = value.clone();
        }
        self.row("quest", name, row).asset(&art, png(1, 1))
    }

    /// Changes the fields of a file or a row declared before.
    pub fn edit(mut self, table: &str, name: &str, change: impl FnOnce(&mut Value)) -> Game {
        match engine::systems::registry().shape_of(table) {
            Some(FileShape::Row) => {
                return self.edit_rules(|rules| {
                    let row = rules.row(table, name);
                    change(row.unwrap_or_else(|| undeclared(table, name)));
                });
            }
            Some(FileShape::RowOf(lists)) => {
                let file = path(lists, table);
                return self.edit_list(&file, table, |rows| {
                    let row = rows.iter_mut().find(|row| row["word"] == name);
                    change(row.unwrap_or_else(|| undeclared(table, name)));
                });
            }
            _ => {}
        }
        let file = fields_path(table, name);
        let bytes = match self.files.get(&file) {
            Some(bytes) => std::str::from_utf8(bytes).expect("a declared file is text"),
            None if may_be_left_out(&file) => "{}",
            None => panic!("no {table} `{name}` declared"),
        };
        let fields = fields_text(&file, bytes);
        let mut row: Value = serde_json::from_str(&fields).expect("a declared file is json");
        change(&mut row);
        let held = with_fields(&file, bytes, &json_bytes(&row));
        match held {
            Some(held) => self.put(&file, held),
            None => {
                self.files.remove(&file);
            }
        }
        self
    }

    /// The file of type `table` declared as `from` moved to where one declared as `to` is, as an
    /// editor moves it: everything naming it follows, and it states the path it was made at. A row's
    /// word gives way the same.
    pub fn rename(mut self, table: &str, from: &str, to: &str) -> Game {
        let (from, to) = (path(table, from), path(table, to));
        let quoted = |path: &str| format!("\"{path}\"");
        let repointed = |json: &str| json.replace(&quoted(&from), &quoted(&to));
        let (inside, beside) = (format!("{from}/"), format!("{from}."));
        self.files = std::mem::take(&mut self.files)
            .into_iter()
            .map(|(file, bytes)| {
                let bytes = match std::str::from_utf8(&bytes) {
                    Ok(json) if file.ends_with(".json") => repointed(json).into_bytes().into(),
                    _ => bytes,
                };
                let part = [&inside, &beside]
                    .into_iter()
                    .find(|start| file.starts_with(*start))
                    .map(|start| file[start.len() - 1..].to_owned());
                match part {
                    Some(part) => (format!("{to}{part}"), bytes),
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

    /// A creature of `health`, drawn with a body of its own of the same name, that is and does
    /// only what `fields` say beside that.
    pub fn npc(self, name: &str, health: f32, fields: Value) -> Game {
        let mut row = json!({
            "name": name,
            "look": { "body": path("body", name) },
            "stats": stats(health),
            "leash": 8.0,
        });
        for (field, value) in fields.as_object().expect("a creature's fields") {
            row[field] = value.clone();
        }
        self.body(name, 1.5).row("npc", name, row)
    }

    /// A sound of a moment's silence.
    pub fn sfx(self, name: &str) -> Game {
        self.clip(name, wav())
    }

    /// A sound of the clip `clip`.
    pub fn clip(self, name: &str, clip: Vec<u8>) -> Game {
        self.asset(&format!("{}.wav", path("sound", name)), clip)
    }

    /// A folder of silent letters, which a character's `voice` names by [`letters`].
    pub fn letters(self, name: &str) -> Game {
        LETTERS.chars().fold(self, |game, letter| {
            game.asset(&format!("{}/{letter}.wav", letters(name)), wav())
        })
    }

    /// A shader that draws nothing: the one that fills a slot of the pops where it goes by the
    /// slot's name, and else an effect's of no parameters.
    pub fn shader(self, name: &str) -> Game {
        let mut pops = PopShader::VARIANTS.iter().copied();
        match pops.find(|&pop| <&str>::from(pop) == name) {
            Some(pop) => self.pop(pop),
            None => self.shader_on(name, Stage::EFFECT),
        }
    }

    /// A visual effect shader that draws nothing, of no parameters, on `stage`; a cover or a prop
    /// that holds still.
    pub fn shader_on(self, name: &str, stage: Stage) -> Game {
        self.shader_of(name, stage, stage.spec().blank)
    }

    /// A visual effect shader of no parameters on `stage`, written as `source`.
    pub fn shader_of(self, name: &str, stage: Stage, source: &str) -> Game {
        self.shader_with(name, json!({ "stage": stage }), source)
    }

    /// A shader whose opening comment states `fields`, written as `source`.
    pub fn shader_with(self, name: &str, fields: Value, source: &str) -> Game {
        let file = format!("{}.wgsl", path("shader", name));
        let held = with_fields(&file, source, &json_bytes(&fields)).expect("a shader has code");
        self.asset(&file, held)
    }

    /// A visual effect of one light, dimming out over a second.
    pub fn vfx(self, name: &str) -> Game {
        let light = json!({
            "type": "light",
            "color": [255, 255, 255],
            "intensity": { "keys": [[0.0, 1.0], [1.0, 0.0]] },
            "radius": 4.0,
        });
        self.row("effect", name, json!({ "lasts": 1.0, "layers": [light] }))
    }

    /// A prop of a model nobody would notice, taking up `footprint` of the ground.
    pub fn prop(self, name: &str, footprint: Value) -> Game {
        self.prop_of(name, glb(&[]), json!({ "footprint": footprint }))
    }

    /// A prop of the model `model`, signed as one taken in, its row `fields`.
    pub fn prop_of(self, name: &str, model: Vec<u8>, fields: Value) -> Game {
        let signed = gltf::sign(&model).unwrap_or(model);
        self.row("prop", name, fields)
            .part("prop", name, &PROP_GLB.named("", "glb"), signed)
    }

    /// A saved group of the nodes `children`.
    pub fn group(self, name: &str, children: Value) -> Game {
        self.row("group", name, json!({ "children": children }))
    }

    /// Changes the scene of the area named `name`, declared before.
    pub fn edit_scene(mut self, name: &str, change: impl FnOnce(&mut Value)) -> Game {
        let file = engine::systems::area::scene::scene_file(&path("area", name));
        let bytes = self
            .files
            .get(&file)
            .unwrap_or_else(|| panic!("no area `{name}` declared"));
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
                    "drawn_by": { "shader": path("shader", "falling") },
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
            .filter_map(|key| Some((key, grid.encode_tile(key).expect("it reads")?)))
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
        self.clip(STEP, wav_of(&[0, 64, 0, -64, 0, 64, 0, -64]))
            .row(
                "terrain",
                TURF,
                json!({
                    "color": [106, 143, 59, 255],
                    "footstep": path("sound", STEP),
                }),
            )
            .row(
                "terrain",
                ROCK,
                json!({
                    "color": [96, 96, 104, 255],
                    "footstep": path("sound", STEP),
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
            "the test game did not load",
            engine::core::content::LoadPurpose::Play,
            off(),
        )
        .unwrap_or_else(|report| panic!("{report}"))
    }

    /// The game loaded to play once more after `earlier` loaded, taking in what that load read and
    /// worked out of all that still reads the same.
    pub fn load_to_play_after(self, earlier: &Content) -> Content {
        engine::core::content::load_again(
            self.registry(),
            Arc::new(self.folder()),
            "the test game did not load",
            engine::core::content::LoadPurpose::Play,
            Some(earlier.clone()),
            off(),
        )
        .unwrap_or_else(|report| panic!("{report}"))
    }

    /// The rules of the flaws the game loads with, held to every rule: what is wrong with the
    /// world its files make, which it loads with all the same.
    pub fn flaws(self) -> Vec<&'static str> {
        let content = engine::core::content::load(
            self.registry(),
            Arc::new(self.folder()),
            "the test game did not load",
            engine::core::content::LoadPurpose::Check,
            off(),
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
            "the test game did not load",
            engine::core::content::LoadPurpose::Check,
            off(),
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
            "the earlier test game did not load",
            engine::core::content::LoadPurpose::Check,
            off(),
        )
        .unwrap_or_else(|report| panic!("{report}"));
        engine::core::content::load_again(
            self.registry(),
            Arc::new(AsWas {
                now: self.folder(),
                was: earlier.folder(),
            }),
            "the test game did not load",
            engine::core::content::LoadPurpose::Check,
            Some(passed),
            off(),
        )
        .and_then(Content::held)
    }

    /// What the game is held to: a whole game's every kind and the settings, or, unless it is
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
            None => self
                .default_of(table)
                .unwrap_or_else(|| panic!("a {table} has no default file")),
        };
        change(&mut fields);
        self.default_file(table, fields)
    }

    /// The folder of every file declared, of the settings file holding the settings, and of a small
    /// default file for each type a file is declared of that has one.
    pub fn folder(&self) -> MemoryFolder {
        let mut files = self.files.clone();
        let held = files.clone();
        let mut declared: BTreeSet<&str> = held.keys().filter_map(|file| holding(file)).collect();
        if self.settings.is_some() {
            declared.insert(SETTINGS);
        }
        for table in declared {
            let file = default_file(table);
            if !files.contains_key(&file)
                && let Some(fields) = self.default_of(table)
            {
                files.insert(file, json_bytes(&fields).into());
            }
        }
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

    /// The small default file of the type `table`, for the files declared so far.
    fn default_of(&self, table: &str) -> Option<Value> {
        let mut fields = defaults::of(table, &self.files)?;
        if table == SETTINGS {
            fields["interface"] = interface::interface(&self.files);
            fields["controls"] = interface::controls(&self.bound);
        }
        Some(fields)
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

fn undeclared(table: &str, name: &str) -> ! {
    panic!("no row `{name}` of {table} declared")
}

/// Whether the content of the type `table` is rows of a list.
fn is_listed(table: &str) -> bool {
    let shape = engine::systems::registry().shape_of(table);
    shape.is_some_and(FileShape::is_row)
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
        .chain([without_extension(file).unwrap_or(file)])
        .find_map(table_of)
}

/// Puts each entry of the map `over` into the map `under`, which may not be there yet.
fn lay(under: &mut Value, over: Value) {
    let Value::Object(entries) = over else {
        panic!("not a map: {over}");
    };
    for (key, value) in entries {
        under[key] = value;
    }
}

/// The file holding the fields of the file of type `table` named `name`.
fn fields_path(table: &str, name: &str) -> String {
    fields_file(&path(table, name))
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
    let mut stats = character_stats(health);
    stats["health"] = json!(health);
    stats
}

/// What every character of a test's game has before its class adds to it: a fighter's [`stats`],
/// as a character starts with all the health it has.
pub fn character_stats(max_health: f32) -> Value {
    json!({
        "max_health": max_health,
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
