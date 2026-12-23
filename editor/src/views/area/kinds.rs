//! The kinds a designer arms: every content file the stage lays something of, the brushes that
//! shape the ground, and the few modules that have settings but no file of their own. Each says
//! which shelf of the catalogue it sits on, what a click and a drag of it do, and what the
//! wheel sets.

use engine::core::content::{Content, ContentFile, FolderReader, name_of, table_of};
use engine::core::script::ScriptDef;
use engine::systems::area::blueprint::BlueprintId;
use engine::systems::area::prop::{PropDef, PropId, PropStance};
use engine::systems::area::{
    AreaDef, AreaModule, BlueprintDef, LifeKind, TerrainDef, TerrainId, WeatherDef, WeatherId,
};
use engine::systems::build::{
    BuildingStyleDef, BuildingStyleId, ClimbDef, ClimbId, FloorDef, FloorId, RoofDef, RoofId,
    WallDef, WallId,
};
use engine::systems::liquid::{LiquidDef, LiquidId};
use engine::systems::npc::NpcDef;
use engine::systems::resource::ResourceDef;
use engine::systems::way::{WayDef, WayId};
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, IntoStaticStr, VariantArray};
use ui::egui::Color32;

use super::draw::{
    Amount, DrawCx, DrawShape, Drawing, Drawn, DrawnChange, Gesture, Refused, loaded,
};
use super::lay;
use crate::keymap::EditorKey;

/// What a designer arms, as the hotbar keeps it: a content file by its path, a brush that
/// shapes the ground, or a module that has no file.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Armed {
    File(String),
    Brush(GroundBrush),
    Plain(PlainKind),
}

impl Armed {
    /// The name a card, a hotbar slot and a tip show it by.
    pub fn name(&self) -> String {
        match self {
            Armed::File(path) => name_of(path).to_owned(),
            Armed::Brush(brush) => brush.as_ref().to_owned(),
            Armed::Plain(plain) => plain.title().to_owned(),
        }
    }

    /// What tells it from every other kind: the path of its file, or the name of its brush or
    /// of its module that has no file.
    pub fn key(&self) -> String {
        match self {
            Armed::File(path) => path.clone(),
            Armed::Brush(brush) => brush.as_ref().to_owned(),
            Armed::Plain(plain) => plain.as_ref().to_owned(),
        }
    }

    /// The kind `module` is of, as the game `reader` reads names it: none for one that names no
    /// kind to arm, like a life nobody is named in yet.
    pub fn of_module(module: &AreaModule, reader: &FolderReader) -> Option<Armed> {
        fn file<Row: ContentFile>(
            reader: &FolderReader,
            id: engine::core::content::ContentId<Row>,
        ) -> Option<Armed> {
            reader.path_of(id).map(|path| Armed::File(path.to_owned()))
        }
        match module {
            AreaModule::Prop(placed) => file(reader, placed.prop),
            AreaModule::Blueprint(placed) => file(reader, placed.blueprint),
            AreaModule::Life(life) => {
                life.shares()
                    .next()
                    .and_then(|(_, share)| match share.what {
                        LifeKind::Npc(npc) => file(reader, npc),
                        LifeKind::Resource(resource) => file(reader, resource),
                    })
            }
            AreaModule::Script(script) => file(reader, script.script),
            AreaModule::Place(place) => Some(Armed::Plain(match place.fog {
                Some(_) => PlainKind::Fog,
                None => PlainKind::Place,
            })),
            AreaModule::Building(building) => file(reader, building.style),
            AreaModule::Floor(floor) => file(reader, floor.floor),
            AreaModule::Roof(roof) => file(reader, roof.roof),
            AreaModule::Wall(run) => file(reader, run.wall),
            AreaModule::Way(way) => file(reader, way.way),
            AreaModule::Climb(climb) => file(reader, climb.climb),
            AreaModule::Object(_) => Some(Armed::Plain(PlainKind::Object)),
            AreaModule::Light(_) => Some(Armed::Plain(PlainKind::Light)),
        }
    }

    /// The shelf its card sits on, none for a file of a type the stage lays nothing of.
    pub fn shelf(&self) -> Option<Shelf> {
        match self {
            Armed::File(path) => Shelf::of_table(table_of(path)?),
            Armed::Brush(_) => Some(Shelf::Land),
            Armed::Plain(plain) => Some(plain.shelf()),
        }
    }
}

/// The brushes that shape the ground: raise lifts under the ring and lowers with Ctrl held,
/// level pulls toward the height where the stroke began, and smooth evens out.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, VariantArray, AsRefStr,
)]
#[serde(rename_all = "snake_case")]
pub enum GroundBrush {
    Raise,
    Level,
    Smooth,
}

/// The modules that have settings but no reusable file, each a plain card on a shelf.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, VariantArray, AsRefStr,
)]
#[serde(rename_all = "snake_case")]
pub enum PlainKind {
    Place,
    Fog,
    Light,
    Object,
}

impl PlainKind {
    pub fn title(self) -> &'static str {
        match self {
            PlainKind::Place => "Place",
            PlainKind::Fog => "Fog bank",
            PlainKind::Light => "Bare light",
            PlainKind::Object => "Object",
        }
    }

    /// What it is, in the line its card says under its name.
    pub fn says(self) -> &'static str {
        match self {
            PlainKind::Place => "a name, safety, sounds, a scatter or scripts over a patch",
            PlainKind::Fog => "a bank of fog over a box",
            PlainKind::Light => "a point light no prop carries",
            PlainKind::Object => "a spot or a box with scripts: a warp, a sign",
        }
    }

    /// The content type whose icon stands for it on its card.
    pub fn icon_table(self) -> &'static str {
        match self {
            PlainKind::Place => AreaDef::TABLE,
            PlainKind::Fog => WeatherDef::TABLE,
            PlainKind::Light => PropDef::TABLE,
            PlainKind::Object => ScriptDef::TABLE,
        }
    }

    pub fn shelf(self) -> Shelf {
        match self {
            PlainKind::Fog | PlainKind::Light => Shelf::Air,
            PlainKind::Place | PlainKind::Object => Shelf::Places,
        }
    }
}

/// The shelves of the catalogue.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    VariantArray,
    AsRefStr,
    IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
pub enum Shelf {
    #[default]
    Land,
    Liquid,
    Ways,
    Build,
    Things,
    Life,
    Air,
    Places,
}

impl Shelf {
    /// The content types whose files are cards of the shelf, in the order it lists them.
    pub fn tables(self) -> &'static [&'static str] {
        match self {
            Shelf::Land => &[TerrainDef::TABLE],
            Shelf::Liquid => &[LiquidDef::TABLE],
            Shelf::Ways => &[WayDef::TABLE],
            Shelf::Build => &[
                BuildingStyleDef::TABLE,
                WallDef::TABLE,
                FloorDef::TABLE,
                RoofDef::TABLE,
                ClimbDef::TABLE,
            ],
            Shelf::Things => &[PropDef::TABLE, BlueprintDef::TABLE],
            Shelf::Life => &[NpcDef::TABLE, ResourceDef::TABLE],
            Shelf::Air => &[WeatherDef::TABLE],
            Shelf::Places => &[ScriptDef::TABLE],
        }
    }

    pub fn of_table(table: &str) -> Option<Shelf> {
        Shelf::VARIANTS
            .iter()
            .copied()
            .find(|shelf| shelf.tables().contains(&table))
    }

    /// What its kinds are, in the line an empty shelf says.
    pub fn says(self) -> &'static str {
        match self {
            Shelf::Land => "Brushes that shape the ground, and terrains to paint it.",
            Shelf::Liquid => "Liquids: a click fills a hollow, a drag draws a river.",
            Shelf::Ways => "Ways: roads, lanes and paths, drawn as lines.",
            Shelf::Build => "Building styles, walls, floors, roofs, climbs, doors and windows.",
            Shelf::Things => "Props and blueprints.",
            Shelf::Life => "Townsfolk, monsters and wildlife, and what is harvested.",
            Shelf::Air => "Weathers, fog and bare lights.",
            Shelf::Places => "Places, objects and area-wide scripts.",
        }
    }
}

/// An armed kind as the game at hand reads it: what lays a gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Prop(PropId),
    /// A prop whose kind says it is an opening: a door or a window, set in a wall.
    Opening(PropId),
    Blueprint(BlueprintId),
    Life(LifeKind),
    Brush(GroundBrush),
    Terrain(TerrainId),
    Liquid(LiquidId),
    Way(WayId),
    Wall(WallId),
    Floor(FloorId),
    Roof(RoofId),
    Style(BuildingStyleId),
    Climb(ClimbId),
    Weather(WeatherId),
    Script(engine::core::script::ScriptId),
    Plain(PlainKind),
}

/// What a click of an armed kind does: lays a shape at the point, adds a point to a shape laid
/// once Enter or a double click ends it, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Click {
    Lays(DrawShape),
    Points(DrawShape),
    Nothing,
}

/// What a drag of an armed kind does: aims the spot it puts down, draws a box, draws a line
/// from where it began to where it ended, draws a line along the whole stroke, or nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drag {
    Aims,
    Boxes,
    Draws,
    Strokes,
    Nothing,
}

impl Kind {
    /// The kind `armed` is in the game `reader` reads, none for a file that doesn't load or
    /// that the stage lays nothing of.
    pub fn of(armed: &Armed, reader: &FolderReader) -> Option<Kind> {
        let path = match armed {
            Armed::Brush(brush) => return Some(Kind::Brush(*brush)),
            Armed::Plain(plain) => return Some(Kind::Plain(*plain)),
            Armed::File(path) => path,
        };
        let table = table_of(path)?;
        fn id<Row: ContentFile>(
            reader: &FolderReader,
            path: &str,
        ) -> Option<engine::core::content::ContentId<Row>> {
            reader.id_of::<Row>(path)
        }
        Some(match table {
            PropDef::TABLE => {
                let prop = id::<PropDef>(reader, path)?;
                match reader.read::<PropDef>(path).ok()?.opening {
                    Some(_) => Kind::Opening(prop),
                    None => Kind::Prop(prop),
                }
            }
            BlueprintDef::TABLE => Kind::Blueprint(id(reader, path)?),
            NpcDef::TABLE => Kind::Life(LifeKind::Npc(id(reader, path)?)),
            ResourceDef::TABLE => Kind::Life(LifeKind::Resource(id(reader, path)?)),
            TerrainDef::TABLE => Kind::Terrain(id(reader, path)?),
            LiquidDef::TABLE => Kind::Liquid(id(reader, path)?),
            WayDef::TABLE => Kind::Way(id(reader, path)?),
            WallDef::TABLE => Kind::Wall(id(reader, path)?),
            FloorDef::TABLE => Kind::Floor(id(reader, path)?),
            RoofDef::TABLE => Kind::Roof(id(reader, path)?),
            BuildingStyleDef::TABLE => Kind::Style(id(reader, path)?),
            ClimbDef::TABLE => Kind::Climb(id(reader, path)?),
            WeatherDef::TABLE => Kind::Weather(id(reader, path)?),
            ScriptDef::TABLE => Kind::Script(id(reader, path)?),
            _ => return None,
        })
    }

    /// The name of the kind: its file's, its brush's or its card's.
    pub fn name(&self, reader: &FolderReader) -> String {
        let named = |path: Option<&str>| path.map_or("a kind", name_of).to_owned();
        match *self {
            Kind::Prop(id) | Kind::Opening(id) => named(reader.path_of(id)),
            Kind::Blueprint(id) => named(reader.path_of(id)),
            Kind::Life(LifeKind::Npc(id)) => named(reader.path_of(id)),
            Kind::Life(LifeKind::Resource(id)) => named(reader.path_of(id)),
            Kind::Terrain(id) => named(reader.path_of(id)),
            Kind::Liquid(id) => named(reader.path_of(id)),
            Kind::Way(id) => named(reader.path_of(id)),
            Kind::Wall(id) => named(reader.path_of(id)),
            Kind::Floor(id) => named(reader.path_of(id)),
            Kind::Roof(id) => named(reader.path_of(id)),
            Kind::Style(id) => named(reader.path_of(id)),
            Kind::Climb(id) => named(reader.path_of(id)),
            Kind::Weather(id) => named(reader.path_of(id)),
            Kind::Script(id) => named(reader.path_of(id)),
            Kind::Brush(brush) => brush.as_ref().to_owned(),
            Kind::Plain(plain) => plain.title().to_owned(),
        }
    }

    /// Whether what it lays is turned by the turn key before it is laid.
    pub fn turns(&self) -> bool {
        matches!(
            self,
            Kind::Prop(_)
                | Kind::Blueprint(_)
                | Kind::Life(_)
                | Kind::Style(_)
                | Kind::Plain(PlainKind::Object)
        )
    }

    /// What comes with the kind without asking, a line each, as its file says.
    pub fn brings(&self, content: &Content, reader: &FolderReader) -> Vec<String> {
        fn named<Row: ContentFile>(
            reader: &FolderReader,
            id: engine::core::content::ContentId<Row>,
        ) -> String {
            reader
                .path_of(id)
                .map_or("a file that no longer loads", name_of)
                .to_owned()
        }
        let mut brings = Vec::new();
        match *self {
            Kind::Prop(prop) | Kind::Opening(prop) => {
                let Some(def) = loaded(content, reader, prop) else {
                    return brings;
                };
                if def.light.is_some() {
                    brings.push("A light, lit when its kind says".to_owned());
                }
                if def.sound.is_some() {
                    brings.push("A sound heard around it".to_owned());
                }
                if def.shelter {
                    brings.push("Shelter from rain and snow under it".to_owned());
                }
                if def.stands == PropStance::Afloat {
                    brings.push("It floats: it stands only where liquid lies".to_owned());
                }
            }
            Kind::Way(way) => {
                let Some(def) = loaded(content, reader, way) else {
                    return brings;
                };
                brings.push(format!("{} laid under it", named(reader, def.terrain)));
                brings.push("The ground eased to its steepest slope".to_owned());
                if !def.edges.is_empty() {
                    brings.push(format!(
                        "{} thing{} set along its sides",
                        def.edges.len(),
                        ui::words::plural(def.edges.len())
                    ));
                }
                if let Some(steps) = def.steps {
                    brings.push(format!("{} where it is too steep", named(reader, steps)));
                }
                if let Some(deck) = def.deck {
                    brings.push(format!("{} where it crosses liquid", named(reader, deck)));
                }
            }
            Kind::Floor(floor) => {
                let Some(def) = loaded(content, reader, floor) else {
                    return brings;
                };
                brings.push("The ground under it levelled or cut to its height".to_owned());
                if let Some(wall) = def.edge.as_ref().and_then(|edge| edge.wall) {
                    brings.push(format!(
                        "{} along its edge where the ground beside lies lower",
                        named(reader, wall)
                    ));
                }
            }
            Kind::Wall(wall) => {
                let Some(def) = loaded(content, reader, wall) else {
                    return brings;
                };
                brings.push("It follows the ground and steps down a slope".to_owned());
                if let Some(gate) = def.gate {
                    brings.push(format!("{} where a way crosses it", named(reader, gate)));
                }
            }
            Kind::Style(style) => {
                let Some(def) = loaded(content, reader, style) else {
                    return brings;
                };
                brings.push(format!(
                    "{}, {} and {}",
                    def.walls
                        .first()
                        .map_or_else(|| "walls".to_owned(), |wall| named(reader, *wall)),
                    named(reader, def.floor),
                    named(reader, def.roof)
                ));
                brings.push(format!(
                    "{} in the side facing the nearest way",
                    named(reader, def.door)
                ));
                if def.windows.is_some() {
                    brings.push("Windows spaced along its walls".to_owned());
                }
                if let Some(flight) = def.flight {
                    brings.push(format!("{} between its storeys", named(reader, flight)));
                }
                brings.push("Its own light and hush indoors".to_owned());
            }
            Kind::Liquid(liquid) => {
                let Some(def) = loaded(content, reader, liquid) else {
                    return brings;
                };
                brings.push("Its shore follows the ground".to_owned());
                if def.flow.is_some() {
                    brings.push("It runs down a path and carries what floats".to_owned());
                }
                if def.sounds.is_some() {
                    brings.push("Its sound along its shore".to_owned());
                }
                if def.freezes.is_some() {
                    brings.push("It freezes where the air is cold enough".to_owned());
                }
            }
            Kind::Terrain(terrain) => {
                if let Some(def) = loaded(content, reader, terrain) {
                    brings.push("Its footing and its sound".to_owned());
                    if !(def.stands.is_empty() && def.litter.is_none()) {
                        brings.push("What grows and lies on it".to_owned());
                    }
                }
            }
            Kind::Life(_) => {
                brings.push("Keeps out of safe places, and of houses it wasn't laid in".to_owned());
            }
            Kind::Blueprint(_)
            | Kind::Brush(_)
            | Kind::Roof(_)
            | Kind::Climb(_)
            | Kind::Weather(_)
            | Kind::Script(_)
            | Kind::Plain(_) => {}
        }
        brings
    }

    /// Whether it works by strokes of a ring over the ground in place of gestures that lay
    /// modules: a brush, or a terrain painted.
    pub fn strokes(&self) -> bool {
        matches!(self, Kind::Brush(_) | Kind::Terrain(_))
    }

    /// What a click does, with Shift held when `whole`.
    pub fn click(&self, whole: bool) -> Click {
        match self {
            Kind::Life(_) if whole => Click::Points(DrawShape::Patch),
            Kind::Prop(_) | Kind::Opening(_) | Kind::Blueprint(_) | Kind::Life(_) => {
                Click::Lays(DrawShape::Spot)
            }
            Kind::Brush(_) | Kind::Terrain(_) => Click::Nothing,
            Kind::Climb(_) => Click::Lays(DrawShape::Spot),
            Kind::Liquid(_) | Kind::Floor(_) => Click::Lays(DrawShape::Patch),
            Kind::Roof(_) => Click::Lays(DrawShape::Spot),
            Kind::Way(_) | Kind::Wall(_) => Click::Points(DrawShape::Line),
            Kind::Style(_) => Click::Points(DrawShape::Patch),
            Kind::Weather(_) | Kind::Script(_) => Click::Lays(DrawShape::Spot),
            Kind::Plain(PlainKind::Place) => Click::Points(DrawShape::Patch),
            Kind::Plain(PlainKind::Fog) => Click::Nothing,
            Kind::Plain(_) => Click::Lays(DrawShape::Spot),
        }
    }

    /// What a drag does, with Shift held when `whole`.
    pub fn drag(&self, whole: bool) -> Drag {
        match self {
            Kind::Life(_) if whole => Drag::Boxes,
            Kind::Prop(_) | Kind::Opening(_) | Kind::Blueprint(_) | Kind::Life(_) => Drag::Aims,
            Kind::Liquid(_) | Kind::Way(_) => Drag::Strokes,
            Kind::Wall(_) if whole => Drag::Boxes,
            Kind::Wall(_) | Kind::Climb(_) => Drag::Draws,
            Kind::Floor(_) | Kind::Roof(_) | Kind::Style(_) => Drag::Boxes,
            Kind::Plain(PlainKind::Place | PlainKind::Fog) => Drag::Boxes,
            Kind::Plain(PlainKind::Object) => Drag::Aims,
            Kind::Brush(_)
            | Kind::Terrain(_)
            | Kind::Weather(_)
            | Kind::Script(_)
            | Kind::Plain(PlainKind::Light) => Drag::Nothing,
        }
    }

    /// The colour its ghost is drawn in.
    pub fn ink(&self) -> Color32 {
        match self {
            Kind::Liquid(_) => Color32::from_rgb(120, 190, 255),
            Kind::Life(_) => Color32::from_rgb(255, 150, 120),
            Kind::Plain(PlainKind::Place) => Color32::from_rgb(0, 220, 240),
            _ => Color32::from_rgb(255, 230, 120),
        }
    }

    /// What the ghost says at the pointer: the kind, what a click and a drag of it do now, and
    /// the amount the wheel has set.
    pub fn tip(
        &self,
        reader: &FolderReader,
        drawing: &Drawing,
        whole: bool,
        take_away: bool,
    ) -> String {
        let name = self.name(reader);
        let does = if take_away {
            format!("{} · takes away", EditorKey::ToggleSelection.name())
        } else {
            let click = match (self.click(whole), self) {
                (Click::Nothing, _) => None,
                (Click::Points(DrawShape::Line), _) => Some("click the next point"),
                (Click::Points(_), _) => Some("click the next corner"),
                (Click::Lays(DrawShape::Patch), Kind::Liquid(_)) => Some("click fills the hollow"),
                (Click::Lays(DrawShape::Patch), _) => Some("click fills what encloses the pointer"),
                (Click::Lays(_), Kind::Weather(_)) => Some("click sets it for the area"),
                (Click::Lays(_), Kind::Script(_)) => Some("click runs it area-wide"),
                (Click::Lays(_), Kind::Climb(_)) => Some("click on a wall stands a ladder"),
                (Click::Lays(_), Kind::Roof(_)) => Some("click on a building has it wear this"),
                (Click::Lays(_), _) => Some("click puts one"),
            };
            let drag = match (self.drag(whole), self) {
                (Drag::Nothing, _) => None,
                (Drag::Aims, Kind::Opening(_)) => Some("drag slides it along the wall"),
                (Drag::Aims, _) => Some("drag aims it"),
                (Drag::Boxes, Kind::Style(_)) => Some("drag a box, a house"),
                (Drag::Boxes, Kind::Wall(_)) => Some("drag a room of it"),
                (Drag::Boxes, Kind::Life(_)) => Some("drag a box they live in"),
                (Drag::Boxes, _) => Some("drag a box"),
                (Drag::Draws, Kind::Climb(_)) => Some("drag from its foot to its top"),
                (Drag::Draws, _) => Some("drag a run"),
                (Drag::Strokes, _) => Some("drag draws it"),
            };
            [click, drag]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let counted = !matches!(self, Kind::Life(_)) || whole;
        let amount = self.amount().filter(|_| counted).map(|amount| {
            let value = amount.at(drawing.notches);
            let shown = if amount.step.fract() == 0.0 {
                format!("{value:.0}")
            } else {
                format!("{value:.2}")
            };
            match (self, drawing.height) {
                (Kind::Floor(_), Some(taken)) => {
                    format!(" · {shown} m over {} m", crate::forms::metres(taken.0))
                }
                _ => format!(" · {shown} {}", amount.word),
            }
        });
        let ends = if drawing.in_hand() && matches!(self.click(whole), Click::Points(_)) {
            format!(" · {} ends it", EditorKey::Confirm.name())
        } else {
            String::new()
        };
        format!("{name} · {does}{}{ends}", amount.unwrap_or_default())
    }
}

impl Drawn for Kind {
    fn shapes(&self) -> &'static [DrawShape] {
        use DrawShape::{Line, Patch, Spot};
        match self {
            Kind::Prop(_)
            | Kind::Opening(_)
            | Kind::Blueprint(_)
            | Kind::Weather(_)
            | Kind::Script(_) => &[Spot],
            Kind::Liquid(_) => &[Patch, Line],
            Kind::Brush(_) | Kind::Terrain(_) | Kind::Way(_) | Kind::Climb(_) => &[Line],
            Kind::Wall(_) => &[Line, Patch],
            Kind::Floor(_) | Kind::Roof(_) | Kind::Style(_) => &[Patch],
            Kind::Life(_) => &[Spot, Patch],
            Kind::Plain(PlainKind::Place | PlainKind::Fog) => &[Patch],
            Kind::Plain(_) => &[Spot],
        }
    }

    fn lay(&self, gesture: &Gesture, cx: &DrawCx) -> Result<Vec<DrawnChange>, Refused> {
        match *self {
            Kind::Prop(prop) => lay::prop(prop, gesture, cx),
            Kind::Opening(prop) => lay::opening(prop, gesture, cx),
            Kind::Blueprint(blueprint) => lay::blueprint(blueprint, gesture, cx),
            Kind::Life(what) => lay::life(what, gesture, cx),
            Kind::Liquid(liquid) => lay::liquid(liquid, gesture, cx),
            Kind::Way(way) => lay::way(way, gesture, cx),
            Kind::Wall(wall) => lay::wall(wall, gesture, cx),
            Kind::Floor(floor) => lay::floor(floor, gesture, cx),
            Kind::Roof(roof) => lay::roof(roof, gesture, cx),
            Kind::Style(style) => lay::building(style, gesture, cx),
            Kind::Climb(climb) => lay::climb(climb, gesture, cx),
            Kind::Weather(weather) => Ok(vec![DrawnChange::Weather(weather)]),
            Kind::Script(script) => lay::script(script, cx),
            Kind::Plain(plain) => lay::plain(plain, gesture, cx),
            Kind::Brush(_) | Kind::Terrain(_) => Ok(Vec::new()),
        }
    }

    fn amount(&self) -> Option<Amount> {
        let amount = |word, from, step, least, most| {
            Some(Amount {
                word,
                from,
                step,
                least,
                most,
            })
        };
        match self {
            Kind::Prop(_) => amount("× its size", 1.0, 0.1, 0.1, 10.0),
            Kind::Brush(_) => amount("strength", 0.5, 0.1, 0.1, 1.0),
            Kind::Liquid(_) => amount("m over the ground", 1.0, 0.25, 0.25, 64.0),
            Kind::Way(_) => amount("m wider", 0.0, 0.5, -8.0, 16.0),
            Kind::Floor(_) | Kind::Roof(_) => amount("m over the ground", 0.0, 0.25, -16.0, 64.0),
            Kind::Style(_) => amount("storeys", 2.0, 1.0, 1.0, 8.0),
            Kind::Life(_) => amount("to live", 4.0, 1.0, 1.0, 64.0),
            _ => None,
        }
    }
}
