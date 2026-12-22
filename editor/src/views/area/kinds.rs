//! The kinds a designer arms: every content file the stage lays something of, the brushes that
//! shape the ground, and the few modules that have settings but no file of their own. Each says
//! which shelf of the catalogue it sits on, what a click and a drag of it do, and what the
//! wheel sets.

use engine::core::content::{Content, ContentFile, FolderReader, name_of, table_of};
use engine::core::script::ScriptDef;
use engine::systems::area::blueprint::BlueprintId;
use engine::systems::area::landform::LandDef;
use engine::systems::area::prop::{PropDef, PropId, PropStance, StrewDef, StrewId, StrewOf};
use engine::systems::area::{
    AreaModule, BlueprintDef, ClimateDef, ClimateId, LightingDef, LightingId, SoundscapeDef,
    SoundscapeId, TerrainDef, TerrainId,
};
use engine::systems::build::{
    BuildingStyleDef, BuildingStyleId, ClimbDef, ClimbId, FloorDef, FloorId, RoofDef, RoofId,
    WallDef, WallId,
};
use engine::systems::liquid::{LiquidDef, LiquidId, LiquidLaid};
use engine::systems::npc::{NpcDef, NpcId};
use engine::systems::population::{Lives, LivesOn, PopulationDef, PopulationId};
use engine::systems::region::naming::{LandNamesDef, LandNamesId, NamedLand};
use engine::systems::way::{WayDef, WayId};
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, IntoStaticStr, VariantArray};
use ui::egui::Color32;

use super::draw::{
    Amount, DrawCx, DrawShape, Drawing, Drawn, DrawnChange, Gesture, Refused, loaded,
};
use super::land::LandAction;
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
    /// kind to arm, like ground kept dry.
    pub fn of_module(module: &AreaModule, reader: &FolderReader) -> Option<Armed> {
        fn file<Row: ContentFile>(
            reader: &FolderReader,
            id: engine::core::content::ContentId<Row>,
        ) -> Option<Armed> {
            reader.path_of(id).map(|path| Armed::File(path.to_owned()))
        }
        match module {
            AreaModule::Prop(placed) => file(reader, placed.prop),
            AreaModule::Strewn(strewn) => match &strewn.strew {
                StrewOf::File(strew) => file(reader, *strew),
                StrewOf::Mix(_) => None,
            },
            AreaModule::Blueprint(placed) => file(reader, placed.blueprint),
            AreaModule::Resident(resident) => file(reader, resident.npc),
            AreaModule::Population(
                Lives::Lair { population, .. }
                | Lives::Patch { population, .. }
                | Lives::Everywhere { population, .. },
            ) => file(reader, *population),
            AreaModule::Script(script) => file(reader, script.script),
            AreaModule::Region(region) => match region.soundscape {
                Some(soundscape) => file(reader, soundscape),
                None => Some(Armed::Plain(PlainKind::Region)),
            },
            AreaModule::Building(building) => file(reader, building.style),
            AreaModule::Liquid(
                LiquidLaid::Body { liquid, .. } | LiquidLaid::Path { liquid, .. },
            ) => file(reader, *liquid),
            AreaModule::Liquid(LiquidLaid::Dry { .. }) => None,
            AreaModule::Floor(floor) => file(reader, floor.floor),
            AreaModule::Roof(roof) => file(reader, roof.roof),
            AreaModule::Wall(run) => file(reader, run.wall),
            AreaModule::Way(way) => file(reader, way.way),
            AreaModule::Climb(climb) => file(reader, climb.climb),
            AreaModule::Object(_) => Some(Armed::Plain(PlainKind::Object)),
            AreaModule::Light(_) => Some(Armed::Plain(PlainKind::Light)),
            AreaModule::Fog(_) => Some(Armed::Plain(PlainKind::Fog)),
            AreaModule::Spawner(_) => Some(Armed::Plain(PlainKind::Spawner)),
            AreaModule::CharacterPlace(_) => Some(Armed::Plain(PlainKind::CharacterPlace)),
            AreaModule::Overlook(_) => Some(Armed::Plain(PlainKind::Overlook)),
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
    Region,
    Fog,
    Light,
    Spawner,
    CharacterPlace,
    Overlook,
    Object,
}

impl PlainKind {
    pub fn title(self) -> &'static str {
        match self {
            PlainKind::Region => "Region",
            PlainKind::Fog => "Fog bank",
            PlainKind::Light => "Bare light",
            PlainKind::Spawner => "Spawner",
            PlainKind::CharacterPlace => "Character place",
            PlainKind::Overlook => "Overlook",
            PlainKind::Object => "Object",
        }
    }

    /// What it is, in the line its card says under its name.
    pub fn says(self) -> &'static str {
        match self {
            PlainKind::Region => "a name, safety and a sound over a patch",
            PlainKind::Fog => "a bank of fog over a box",
            PlainKind::Light => "a point light no prop carries",
            PlainKind::Spawner => "populations woken wave after wave",
            PlainKind::CharacterPlace => "where a character stands to be chosen",
            PlainKind::Overlook => "the view character select looks from",
            PlainKind::Object => "a spot or a box with scripts: a warp, a sign",
        }
    }

    /// The content type whose icon stands for it on its card.
    pub fn icon_table(self) -> &'static str {
        match self {
            PlainKind::Region => SoundscapeDef::TABLE,
            PlainKind::Fog => ClimateDef::TABLE,
            PlainKind::Light => LightingDef::TABLE,
            PlainKind::Spawner => PopulationDef::TABLE,
            PlainKind::CharacterPlace => NpcDef::TABLE,
            PlainKind::Overlook | PlainKind::Object => ScriptDef::TABLE,
        }
    }

    pub fn shelf(self) -> Shelf {
        match self {
            PlainKind::Fog | PlainKind::Light => Shelf::Air,
            PlainKind::Spawner => Shelf::Life,
            PlainKind::Region
            | PlainKind::CharacterPlace
            | PlainKind::Overlook
            | PlainKind::Object => Shelf::Places,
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
            Shelf::Land => &[TerrainDef::TABLE, LandDef::TABLE],
            Shelf::Liquid => &[LiquidDef::TABLE],
            Shelf::Ways => &[WayDef::TABLE],
            Shelf::Build => &[
                BuildingStyleDef::TABLE,
                WallDef::TABLE,
                FloorDef::TABLE,
                RoofDef::TABLE,
                ClimbDef::TABLE,
            ],
            Shelf::Things => &[PropDef::TABLE, StrewDef::TABLE, BlueprintDef::TABLE],
            Shelf::Life => &[PopulationDef::TABLE, NpcDef::TABLE],
            Shelf::Air => &[ClimateDef::TABLE, LightingDef::TABLE, SoundscapeDef::TABLE],
            Shelf::Places => &[LandNamesDef::TABLE, ScriptDef::TABLE],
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
            Shelf::Land => {
                "Brushes that shape the ground, terrains to paint it, and land recipes to generate it from."
            }
            Shelf::Liquid => "Liquids: a click fills a hollow, a drag draws a path.",
            Shelf::Ways => "Ways: roads, lanes and paths, drawn as lines.",
            Shelf::Build => "Building styles, walls, floors, roofs, climbs, doors and windows.",
            Shelf::Things => "Props, strews of them, and blueprints.",
            Shelf::Life => "Populations of monsters, wildlife and resources, and townsfolk.",
            Shelf::Air => "Climates, lightings, soundscapes, fog and bare lights.",
            Shelf::Places => {
                "Regions, the names of the land, places of character select, objects and \
                 area-wide scripts."
            }
        }
    }
}

/// How many regions `regions` and the regions within them are.
fn regions_in(regions: &[NamedLand]) -> usize {
    regions
        .iter()
        .map(|region| 1 + regions_in(&region.regions))
        .sum()
}

/// An armed kind as the game at hand reads it: what lays a gesture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Prop(PropId),
    /// A prop whose kind says it is an opening: a door or a window, set in a wall.
    Opening(PropId),
    Blueprint(BlueprintId),
    Resident(NpcId),
    Strew(StrewId),
    Brush(GroundBrush),
    Terrain(TerrainId),
    Land(engine::systems::area::landform::LandId),
    Names(LandNamesId),
    Liquid(LiquidId),
    Way(WayId),
    Wall(WallId),
    Floor(FloorId),
    Roof(RoofId),
    Style(BuildingStyleId),
    Climb(ClimbId),
    Population(PopulationId),
    Soundscape(SoundscapeId),
    Climate(ClimateId),
    Lighting(LightingId),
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
            NpcDef::TABLE => Kind::Resident(id(reader, path)?),
            StrewDef::TABLE => Kind::Strew(id(reader, path)?),
            TerrainDef::TABLE => Kind::Terrain(id(reader, path)?),
            LandDef::TABLE => Kind::Land(id(reader, path)?),
            LandNamesDef::TABLE => Kind::Names(id(reader, path)?),
            LiquidDef::TABLE => Kind::Liquid(id(reader, path)?),
            WayDef::TABLE => Kind::Way(id(reader, path)?),
            WallDef::TABLE => Kind::Wall(id(reader, path)?),
            FloorDef::TABLE => Kind::Floor(id(reader, path)?),
            RoofDef::TABLE => Kind::Roof(id(reader, path)?),
            BuildingStyleDef::TABLE => Kind::Style(id(reader, path)?),
            ClimbDef::TABLE => Kind::Climb(id(reader, path)?),
            PopulationDef::TABLE => Kind::Population(id(reader, path)?),
            SoundscapeDef::TABLE => Kind::Soundscape(id(reader, path)?),
            ClimateDef::TABLE => Kind::Climate(id(reader, path)?),
            LightingDef::TABLE => Kind::Lighting(id(reader, path)?),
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
            Kind::Resident(id) => named(reader.path_of(id)),
            Kind::Strew(id) => named(reader.path_of(id)),
            Kind::Terrain(id) => named(reader.path_of(id)),
            Kind::Land(id) => named(reader.path_of(id)),
            Kind::Names(id) => named(reader.path_of(id)),
            Kind::Liquid(id) => named(reader.path_of(id)),
            Kind::Way(id) => named(reader.path_of(id)),
            Kind::Wall(id) => named(reader.path_of(id)),
            Kind::Floor(id) => named(reader.path_of(id)),
            Kind::Roof(id) => named(reader.path_of(id)),
            Kind::Style(id) => named(reader.path_of(id)),
            Kind::Climb(id) => named(reader.path_of(id)),
            Kind::Population(id) => named(reader.path_of(id)),
            Kind::Soundscape(id) => named(reader.path_of(id)),
            Kind::Climate(id) => named(reader.path_of(id)),
            Kind::Lighting(id) => named(reader.path_of(id)),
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
                | Kind::Resident(_)
                | Kind::Style(_)
                | Kind::Plain(PlainKind::CharacterPlace | PlainKind::Overlook | PlainKind::Object)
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
            Kind::Population(population) => {
                let Some(def) = loaded(content, reader, population) else {
                    return brings;
                };
                match &def.lives_on {
                    Some(LivesOn::Terrains(terrains)) => brings.push(format!(
                        "Lives on {}",
                        ui::words::join_and(
                            &terrains
                                .iter()
                                .map(|terrain| named(reader, *terrain))
                                .collect::<Vec<_>>()
                        )
                    )),
                    Some(LivesOn::Liquids(liquids)) => brings.push(format!(
                        "Lives afloat on {}",
                        ui::words::join_and(
                            &liquids
                                .iter()
                                .map(|liquid| named(reader, *liquid))
                                .collect::<Vec<_>>()
                        )
                    )),
                    None => {}
                }
                brings
                    .push("Keeps out of safe regions, and of houses it wasn't laid in".to_owned());
            }
            Kind::Land(land) => {
                let Some(def) = loaded(content, reader, land) else {
                    return brings;
                };
                brings.push("The ground, its terrains and its liquids".to_owned());
                if !def.populations.is_empty() {
                    brings.push(format!(
                        "{} population{} over the whole area",
                        def.populations.len(),
                        ui::words::plural(def.populations.len())
                    ));
                }
            }
            Kind::Terrain(terrain) => {
                if let Some(def) = loaded(content, reader, terrain) {
                    brings.push(format!("The footing and the sound of {}", def.name));
                    brings.push("What it grows, strewn by its file".to_owned());
                }
            }
            Kind::Soundscape(_) => {
                brings.push("A drag lays a region that carries it".to_owned());
            }
            Kind::Names(names) => {
                if let Some(def) = loaded(content, reader, names) {
                    let count = regions_in(&def.regions);
                    brings.push(format!(
                        "{count} region{} drawn from the land as it lies",
                        ui::words::plural(count)
                    ));
                    brings.push(
                        "Borders that settle in seas, along rivers and over ridges".to_owned(),
                    );
                }
            }
            Kind::Blueprint(_)
            | Kind::Resident(_)
            | Kind::Strew(_)
            | Kind::Brush(_)
            | Kind::Roof(_)
            | Kind::Climb(_)
            | Kind::Climate(_)
            | Kind::Lighting(_)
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
            Kind::Prop(_) | Kind::Opening(_) | Kind::Blueprint(_) | Kind::Resident(_) => {
                Click::Lays(DrawShape::Spot)
            }
            Kind::Strew(_) if whole => Click::Lays(DrawShape::Patch),
            Kind::Strew(_) | Kind::Brush(_) | Kind::Terrain(_) => Click::Nothing,
            Kind::Climb(_) => Click::Lays(DrawShape::Spot),
            Kind::Liquid(_) | Kind::Floor(_) => Click::Lays(DrawShape::Patch),
            Kind::Roof(_) => Click::Lays(DrawShape::Spot),
            Kind::Way(_) | Kind::Wall(_) => Click::Points(DrawShape::Line),
            Kind::Style(_) => Click::Points(DrawShape::Patch),
            Kind::Population(_) if whole => Click::Lays(DrawShape::Patch),
            Kind::Population(_) => Click::Lays(DrawShape::Spot),
            Kind::Soundscape(_) if whole => Click::Lays(DrawShape::Patch),
            Kind::Soundscape(_) => Click::Points(DrawShape::Patch),
            Kind::Climate(_)
            | Kind::Lighting(_)
            | Kind::Script(_)
            | Kind::Land(_)
            | Kind::Names(_) => Click::Lays(DrawShape::Spot),
            Kind::Plain(PlainKind::Region | PlainKind::Fog) => Click::Points(DrawShape::Patch),
            Kind::Plain(PlainKind::Spawner) => Click::Nothing,
            Kind::Plain(_) => Click::Lays(DrawShape::Spot),
        }
    }

    /// What a drag does, with Shift held when `whole`.
    pub fn drag(&self, whole: bool) -> Drag {
        match self {
            Kind::Prop(_) | Kind::Opening(_) | Kind::Blueprint(_) | Kind::Resident(_) => Drag::Aims,
            Kind::Strew(_) => Drag::Strokes,
            Kind::Liquid(_) | Kind::Way(_) => Drag::Strokes,
            Kind::Wall(_) if whole => Drag::Boxes,
            Kind::Wall(_) | Kind::Climb(_) => Drag::Draws,
            Kind::Floor(_)
            | Kind::Roof(_)
            | Kind::Style(_)
            | Kind::Population(_)
            | Kind::Soundscape(_) => Drag::Boxes,
            Kind::Plain(PlainKind::Region | PlainKind::Fog | PlainKind::Spawner) => Drag::Boxes,
            Kind::Plain(PlainKind::CharacterPlace | PlainKind::Overlook | PlainKind::Object) => {
                Drag::Aims
            }
            Kind::Brush(_)
            | Kind::Terrain(_)
            | Kind::Land(_)
            | Kind::Names(_)
            | Kind::Climate(_)
            | Kind::Lighting(_)
            | Kind::Script(_)
            | Kind::Plain(PlainKind::Light) => Drag::Nothing,
        }
    }

    /// What a gesture of it does that is no change drawn on the stage: generating the land a
    /// recipe makes, naming the land as a file of names lays it out.
    pub fn action(&self, gesture: &Gesture) -> Option<LandAction> {
        match self {
            Kind::Land(land) if !gesture.take_away => Some(LandAction::Generate(*land)),
            Kind::Names(names) if !gesture.take_away => Some(LandAction::Name(*names)),
            _ => None,
        }
    }

    /// The colour its ghost is drawn in.
    pub fn ink(&self) -> Color32 {
        match self {
            Kind::Liquid(_) => Color32::from_rgb(120, 190, 255),
            Kind::Population(_) | Kind::Resident(_) | Kind::Plain(PlainKind::Spawner) => {
                Color32::from_rgb(255, 150, 120)
            }
            Kind::Soundscape(_) | Kind::Plain(PlainKind::Region) => Color32::from_rgb(0, 220, 240),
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
                (Click::Lays(DrawShape::Patch), Kind::Population(_)) => {
                    Some("click lays it wherever it can live")
                }
                (Click::Lays(DrawShape::Patch), Kind::Soundscape(_)) => {
                    Some("click gives it to the region here")
                }
                (Click::Lays(DrawShape::Patch), _) => Some("click fills what encloses the pointer"),
                (Click::Lays(_), Kind::Climate(_) | Kind::Lighting(_)) => {
                    Some("click sets it for the area")
                }
                (Click::Lays(_), Kind::Land(_)) => Some("click generates the land"),
                (Click::Lays(_), Kind::Names(_)) => Some("click draws the regions it names"),
                (Click::Lays(_), Kind::Script(_)) => Some("click runs it area-wide"),
                (Click::Lays(_), Kind::Population(_)) => Some("click lays a lair"),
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
                (Drag::Boxes, _) => Some("drag a box"),
                (Drag::Draws, Kind::Climb(_)) => Some("drag from its foot to its top"),
                (Drag::Draws, _) => Some("drag a run"),
                (Drag::Strokes, Kind::Strew(_)) => Some("drag strews along the stroke"),
                (Drag::Strokes, _) => Some("drag draws it"),
            };
            [click, drag]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let amount = self.amount().map(|amount| {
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
            | Kind::Resident(_)
            | Kind::Climate(_)
            | Kind::Lighting(_)
            | Kind::Script(_)
            | Kind::Land(_)
            | Kind::Names(_) => &[Spot],
            Kind::Strew(_) | Kind::Liquid(_) => &[Patch, Line],
            Kind::Brush(_) | Kind::Terrain(_) | Kind::Way(_) | Kind::Climb(_) => &[Line],
            Kind::Wall(_) => &[Line, Patch],
            Kind::Floor(_) | Kind::Roof(_) | Kind::Style(_) | Kind::Soundscape(_) => &[Patch],
            Kind::Population(_) => &[Spot, Patch],
            Kind::Plain(PlainKind::Region | PlainKind::Fog | PlainKind::Spawner) => &[Patch],
            Kind::Plain(_) => &[Spot],
        }
    }

    fn lay(&self, gesture: &Gesture, cx: &DrawCx) -> Result<Vec<DrawnChange>, Refused> {
        match *self {
            Kind::Prop(prop) => lay::prop(prop, gesture, cx),
            Kind::Opening(prop) => lay::opening(prop, gesture, cx),
            Kind::Blueprint(blueprint) => lay::blueprint(blueprint, gesture, cx),
            Kind::Resident(npc) => lay::resident(npc, gesture, cx),
            Kind::Strew(strew) => lay::strew(strew, gesture, cx),
            Kind::Liquid(liquid) => lay::liquid(liquid, gesture, cx),
            Kind::Way(way) => lay::way(way, gesture, cx),
            Kind::Wall(wall) => lay::wall(wall, gesture, cx),
            Kind::Floor(floor) => lay::floor(floor, gesture, cx),
            Kind::Roof(roof) => lay::roof(roof, gesture, cx),
            Kind::Style(style) => lay::building(style, gesture, cx),
            Kind::Climb(climb) => lay::climb(climb, gesture, cx),
            Kind::Population(population) => lay::population(population, gesture, cx),
            Kind::Soundscape(soundscape) => lay::soundscape(soundscape, gesture, cx),
            Kind::Climate(climate) => Ok(vec![DrawnChange::Climate(climate)]),
            Kind::Lighting(lighting) => Ok(vec![DrawnChange::Lighting(lighting)]),
            Kind::Script(script) => lay::script(script, cx),
            Kind::Plain(plain) => lay::plain(plain, gesture, cx),
            Kind::Brush(_) | Kind::Terrain(_) | Kind::Land(_) | Kind::Names(_) => Ok(Vec::new()),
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
            Kind::Strew(_) => amount("× its density", 1.0, 0.25, 0.25, 4.0),
            Kind::Brush(_) => amount("strength", 0.5, 0.1, 0.1, 1.0),
            Kind::Liquid(_) => amount("m over the ground", 1.0, 0.25, 0.25, 64.0),
            Kind::Way(_) => amount("m wider", 0.0, 0.5, -8.0, 16.0),
            Kind::Floor(_) | Kind::Roof(_) => amount("m over the ground", 0.0, 0.25, -16.0, 64.0),
            Kind::Style(_) => amount("storeys", 2.0, 1.0, 1.0, 8.0),
            Kind::Population(_) => amount("to live", 4.0, 1.0, 1.0, 64.0),
            _ => None,
        }
    }
}
