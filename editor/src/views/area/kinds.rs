//! The cards a designer holds and the tools they belong to. A card is a content file the stage
//! lays something of, the one card that shapes the ground, a ready-made card that lays a thing or
//! a place with one part filled in, or a group of an area laid again. Each belongs to one of
//! twelve tools, and the tool decides what a click and a drag do.

use std::collections::HashMap;

use engine::core::content::{Content, ContentFile, ContentId, FolderReader, table_of};
use engine::core::script::{OwnerRow, Scripts};
use engine::systems::area::group::{Flattened, GroupId};
use engine::systems::area::meant::SaysThing;
use engine::systems::area::object::StoodOn;
use engine::systems::area::prop::{PropDef, PropId, PropStance};
use engine::systems::area::scene::SceneNode;
use engine::systems::area::script::OBJECT_RUNNER;
use engine::systems::area::{
    self, AreaDef, AreaId, AreaModule, AreaPlace, GroupDef, LifeKind, TerrainDef, TerrainId,
};
use engine::systems::build::{BuildingDef, BuildingId, FloorDef, FloorId, WallDef, WallId};
use engine::systems::liquid::{LiquidDef, LiquidId};
use engine::systems::memory::Remembers;
use engine::systems::npc::NpcDef;
use engine::systems::way::{WayDef, WayId};
use serde::{Deserialize, Serialize};
use strum::{AsRefStr, IntoStaticStr, VariantArray};
use ui::egui::Color32;
use ui::glyph::{Icon, phosphor};

use super::AreaSnapshot;
use super::draw::{Amount, AmountStep, DrawShape, loaded};
use crate::icons::{KindFamily, KindIcon};
use crate::moves::file_name;
use crate::names::{in_words, title_of_file};

/// The card a designer holds, as the hotbar keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Armed {
    /// A content file, by its path.
    File(String),
    /// A prop that is harvested, by its path, as what lives: its card on the shelf of things
    /// lays a thing, this one a life that comes back.
    Harvest(String),
    /// The one card that shapes the ground.
    Shape,
    Ready(ReadyCard),
    /// A group of an area, laid again as plain things: by the area's path and the group's name,
    /// so the card follows the group while it keeps both.
    AreaGroup {
        area: String,
        name: String,
    },
    /// What was copied, picked up to be laid where a click puts it.
    #[serde(skip)]
    Copied,
}

impl Armed {
    /// The name a card, a hotbar slot and a label show it by: the name players read where its
    /// file states one, as `names` holds them by path.
    pub fn name(&self, names: &HashMap<String, String>) -> String {
        match self {
            Armed::File(path) | Armed::Harvest(path) => names
                .get(path)
                .cloned()
                .unwrap_or_else(|| title_of_file(path)),
            Armed::Shape => "Shape".to_owned(),
            Armed::Ready(card) => card.title().to_owned(),
            Armed::AreaGroup { name, .. } => name.clone(),
            Armed::Copied => "What was copied".to_owned(),
        }
    }

    /// What tells it from every other card.
    pub fn key(&self) -> String {
        match self {
            Armed::File(path) => path.clone(),
            Armed::Harvest(path) => format!("{path}#life"),
            Armed::Shape => "shape".to_owned(),
            Armed::Ready(card) => card.as_ref().to_owned(),
            Armed::AreaGroup { area, name } => format!("{area}#{name}"),
            Armed::Copied => "copied".to_owned(),
        }
    }

    /// Whether the hotbar keeps it: every card but what was copied, which is gone with the next
    /// copy.
    pub fn kept(&self) -> bool {
        !matches!(self, Armed::Copied)
    }

    /// The card that lays `module` again, as the game `reader` reads names it: none for one that
    /// names nothing to hold, like a life nobody is named in yet.
    pub fn of_module(module: &AreaModule, reader: &FolderReader) -> Option<Armed> {
        fn file<Row: ContentFile>(reader: &FolderReader, id: ContentId<Row>) -> Option<Armed> {
            reader.path_of(id).map(|path| Armed::File(path.to_owned()))
        }
        match module {
            AreaModule::Thing(thing) => match thing.prop {
                Some(prop) => file(reader, prop),
                None => Some(Armed::Ready(ReadyCard::Spot)),
            },
            AreaModule::Group(placed) => file(reader, placed.based_on),
            AreaModule::Life(life) => {
                life.shares()
                    .next()
                    .and_then(|(_, share)| match share.what {
                        LifeKind::Npc(npc) => file(reader, npc),
                        LifeKind::Prop(prop) => reader
                            .path_of(prop)
                            .map(|path| Armed::Harvest(path.to_owned())),
                    })
            }
            AreaModule::Place(place) => Some(Armed::Ready(ReadyCard::of(place))),
            AreaModule::Building(building) => file(reader, building.building),
            AreaModule::Floor(floor) => file(reader, floor.floor),
            AreaModule::Wall(run) => file(reader, run.wall),
            AreaModule::Way(way) => file(reader, way.way),
        }
    }
}

/// The ready-made cards: each lays a thing or a place with one part filled in.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, VariantArray, AsRefStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ReadyCard {
    Spot,
    PlaceName,
    SafeGround,
    Sound,
    Fog,
    Trigger,
    Door,
    Scatter,
}

impl ReadyCard {
    /// The card that lays such a place.
    pub fn of(place: &AreaPlace) -> Self {
        if place.scatter.is_some() {
            ReadyCard::Scatter
        } else if place.fog.is_some() {
            ReadyCard::Fog
        } else if !place.sounds.is_empty() {
            ReadyCard::Sound
        } else if !place.behaviour().is_empty() {
            ReadyCard::Trigger
        } else if place.safe {
            ReadyCard::SafeGround
        } else {
            ReadyCard::PlaceName
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ReadyCard::Spot => "Spot to click",
            ReadyCard::PlaceName => "Place name",
            ReadyCard::SafeGround => "Safe ground",
            ReadyCard::Sound => "Sound",
            ReadyCard::Fog => "Fog",
            ReadyCard::Trigger => "Trigger",
            ReadyCard::Door => "Door to another area",
            ReadyCard::Scatter => "Scatter",
        }
    }

    /// What it lays, in the line its card says when pointed at.
    pub fn says(self) -> &'static str {
        match self {
            ReadyCard::Spot => "A spot players use, with nothing to see there",
            ReadyCard::PlaceName => "A place with a name players read",
            ReadyCard::SafeGround => "A place the wild keep out of",
            ReadyCard::Sound => "A place where a sound is heard",
            ReadyCard::Fog => "A place where fog lies, as a box",
            ReadyCard::Trigger => "A place that does something when someone enters",
            ReadyCard::Door => "A door here and its other end in another area",
            ReadyCard::Scatter => "A place strewn with props",
        }
    }

    /// What stands for it on its card.
    pub fn icon(self) -> KindIcon {
        let (glyph, family) = match self {
            ReadyCard::Spot => (phosphor::CURSOR_CLICK, KindFamily::Story),
            ReadyCard::PlaceName => (phosphor::TAG, KindFamily::World),
            ReadyCard::SafeGround => (phosphor::SHIELD, KindFamily::World),
            ReadyCard::Sound => (phosphor::SPEAKER_HIGH, KindFamily::Sound),
            ReadyCard::Fog => (phosphor::CLOUD, KindFamily::World),
            ReadyCard::Trigger => (phosphor::LIGHTNING, KindFamily::Story),
            ReadyCard::Door => (phosphor::DOOR, KindFamily::World),
            ReadyCard::Scatter => (phosphor::PLANT, KindFamily::World),
        };
        KindIcon::plain(glyph).in_family(family)
    }

    pub fn shelf(self) -> Shelf {
        match self {
            ReadyCard::Spot => Shelf::Things,
            _ => Shelf::Places,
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
    Ground,
    Build,
    Things,
    Life,
    Places,
}

/// Whether an area is built of what `table` holds, which its cards put there.
pub(crate) fn is_built_of(table: &str) -> bool {
    let shelves = [Shelf::Build, Shelf::Things];
    shelves.iter().any(|shelf| shelf.tables().contains(&table))
}

impl Shelf {
    /// The content types whose files are cards of the shelf, in the order it lists them.
    pub fn tables(self) -> &'static [&'static str] {
        match self {
            Shelf::Ground => &[TerrainDef::TABLE, LiquidDef::TABLE],
            Shelf::Build => &[
                BuildingDef::TABLE,
                WallDef::TABLE,
                FloorDef::TABLE,
                WayDef::TABLE,
                PropDef::TABLE,
            ],
            Shelf::Things => &[PropDef::TABLE, GroupDef::TABLE],
            Shelf::Life => &[NpcDef::TABLE, PropDef::TABLE],
            Shelf::Places => &[],
        }
    }

    pub fn icon(self) -> Icon {
        Icon::regular(match self {
            Shelf::Ground => phosphor::MOUNTAINS,
            Shelf::Build => phosphor::HOUSE_SIMPLE,
            Shelf::Things => phosphor::TREE,
            Shelf::Life => phosphor::PAW_PRINT,
            Shelf::Places => phosphor::POLYGON,
        })
    }

    /// The content types a new file of which the shelf offers, where it stands empty.
    pub fn makes(self) -> &'static [&'static str] {
        match self {
            Shelf::Ground => &[TerrainDef::TABLE, LiquidDef::TABLE],
            Shelf::Build => &[
                BuildingDef::TABLE,
                WallDef::TABLE,
                FloorDef::TABLE,
                WayDef::TABLE,
            ],
            Shelf::Things => &[PropDef::TABLE],
            Shelf::Life => &[NpcDef::TABLE],
            Shelf::Places => &[],
        }
    }

    /// Whether the stage lays something of the files of `table`.
    pub fn holds(table: &str) -> bool {
        (Shelf::VARIANTS.iter()).any(|shelf| shelf.tables().contains(&table))
    }

    /// The shelf the prop `def` sits on: what goes into a wall with what is built, every other
    /// with the things. One that is harvested has a second card, with what lives.
    pub fn of_prop(def: &PropDef) -> Shelf {
        if def.opening.is_some() {
            Shelf::Build
        } else {
            Shelf::Things
        }
    }

    /// What belongs on it, in the line an empty shelf says.
    pub fn says(self) -> &'static str {
        match self {
            Shelf::Ground => "The card that shapes the ground, terrains to paint it and liquids.",
            Shelf::Build => "Buildings, walls, floors, ways, doors and windows.",
            Shelf::Things => "Props, spots to click and groups.",
            Shelf::Life => "Creatures and people, and what is harvested and grows again.",
            Shelf::Places => {
                "Places: a name, safe ground, sound, fog, a trigger, a door, a scatter."
            }
        }
    }

    /// The choices of the list at its right end, the first what it shows of itself.
    pub fn narrowings(self) -> &'static [Narrowing] {
        use Narrowing::*;
        match self {
            Shelf::Ground => &[All, Table(TerrainDef::TABLE), Table(LiquidDef::TABLE)],
            Shelf::Build => &[
                All,
                Table(BuildingDef::TABLE),
                Table(WallDef::TABLE),
                Table(FloorDef::TABLE),
                Table(WayDef::TABLE),
                Openings,
            ],
            Shelf::Things => &[All, InThisArea, GivesLight, Groups],
            Shelf::Life => &[All, InThisArea],
            Shelf::Places => &[],
        }
    }
}

/// What the list at a shelf's right end narrows it to.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Narrowing {
    #[default]
    All,
    /// The files of one content type.
    Table(&'static str),
    /// Doors and windows: props with an opening.
    Openings,
    /// What the area uses, most used first.
    InThisArea,
    /// Props that give light.
    GivesLight,
    /// Groups of areas and saved groups.
    Groups,
    /// The files of one folder.
    Folder(String),
}

impl Narrowing {
    /// The choice as the list says it on `shelf`, whose folders read as `groups` calls them.
    pub fn said(&self, shelf: Shelf, groups: &HashMap<String, String>) -> String {
        match self {
            Narrowing::All => match shelf {
                Shelf::Ground => "All ground".to_owned(),
                Shelf::Build => "All".to_owned(),
                Shelf::Things => "All things".to_owned(),
                Shelf::Life => "All life".to_owned(),
                Shelf::Places => "All places".to_owned(),
            },
            Narrowing::Table(table) => match *table {
                TerrainDef::TABLE => "Terrains".to_owned(),
                LiquidDef::TABLE => "Liquids".to_owned(),
                BuildingDef::TABLE => "Buildings".to_owned(),
                WallDef::TABLE => "Walls".to_owned(),
                FloorDef::TABLE => "Floors".to_owned(),
                WayDef::TABLE => "Ways".to_owned(),
                other => ui::words::capitalised(other),
            },
            Narrowing::Openings => "Doors and windows".to_owned(),
            Narrowing::InThisArea => "In this area".to_owned(),
            Narrowing::GivesLight => "Gives light".to_owned(),
            Narrowing::Groups => "Groups".to_owned(),
            Narrowing::Folder(folder) => {
                (groups.get(folder).cloned()).unwrap_or_else(|| in_words(file_name(folder)))
            }
        }
    }
}

/// A card of the thing tool: a prop, a door or a window set in a wall, or a spot to click.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThingCard {
    Prop(PropId),
    /// A prop whose kind says it is an opening.
    Opening(PropId),
    Spot,
}

/// A card of the place tool: what part the place it lays has filled in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceCard {
    Name,
    Safe,
    Sound,
    Fog,
    Trigger,
}

impl PlaceCard {
    pub fn ready(self) -> ReadyCard {
        match self {
            PlaceCard::Name => ReadyCard::PlaceName,
            PlaceCard::Safe => ReadyCard::SafeGround,
            PlaceCard::Sound => ReadyCard::Sound,
            PlaceCard::Fog => ReadyCard::Fog,
            PlaceCard::Trigger => ReadyCard::Trigger,
        }
    }
}

/// A card of the group tool: a saved group, of which it lays a copy that follows its file; a
/// group of an area or what was copied, laid as plain things; or a door with its other end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GroupCard {
    /// `outlined` where the group holds one life or one place: a drag then draws that one's
    /// outline, which the copy says as its own.
    Saved {
        group: GroupId,
        outlined: bool,
    },
    Of {
        area: String,
        name: String,
    },
    Copied,
    Door,
}

/// The tool a card belongs to, with what of the game the card lays: what decides the gestures.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Thing(ThingCard),
    Life(LifeKind),
    Wall(WallId),
    Way(WayId),
    Floor(FloorId),
    Building(BuildingId),
    Place(PlaceCard),
    Scatter,
    Group(GroupCard),
    Terrain(TerrainId),
    Liquid(LiquidId),
    Shape,
}

/// What a drag of a card does: lays one turned to face where it ends, draws a box, draws a
/// straight run from where it began to where it ended, follows the pointer, or strokes a ring
/// over the ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drag {
    Faces,
    Boxes,
    Runs,
    Follows,
    Strokes,
}

impl Kind {
    /// The tool `armed` belongs to in the game `reader` reads, none for a file that doesn't load
    /// or that the stage lays nothing of.
    pub fn of(armed: &Armed, reader: &FolderReader) -> Option<Kind> {
        let path = match armed {
            Armed::Shape => return Some(Kind::Shape),
            Armed::Ready(card) => {
                return Some(match card {
                    ReadyCard::Spot => Kind::Thing(ThingCard::Spot),
                    ReadyCard::PlaceName => Kind::Place(PlaceCard::Name),
                    ReadyCard::SafeGround => Kind::Place(PlaceCard::Safe),
                    ReadyCard::Sound => Kind::Place(PlaceCard::Sound),
                    ReadyCard::Fog => Kind::Place(PlaceCard::Fog),
                    ReadyCard::Trigger => Kind::Place(PlaceCard::Trigger),
                    ReadyCard::Door => Kind::Group(GroupCard::Door),
                    ReadyCard::Scatter => Kind::Scatter,
                });
            }
            Armed::AreaGroup { area, name } => {
                return Some(Kind::Group(GroupCard::Of {
                    area: area.clone(),
                    name: name.clone(),
                }));
            }
            Armed::Copied => return Some(Kind::Group(GroupCard::Copied)),
            Armed::Harvest(path) => {
                return Some(Kind::Life(LifeKind::Prop(reader.id_of::<PropDef>(path)?)));
            }
            Armed::File(path) => path,
        };
        let table = table_of(path)?;
        fn id<Row: ContentFile>(reader: &FolderReader, path: &str) -> Option<ContentId<Row>> {
            reader.id_of::<Row>(path)
        }
        Some(match table {
            PropDef::TABLE => {
                let prop = id::<PropDef>(reader, path)?;
                let def = reader.read::<PropDef>(path).ok()?;
                if def.opening.is_some() {
                    Kind::Thing(ThingCard::Opening(prop))
                } else {
                    Kind::Thing(ThingCard::Prop(prop))
                }
            }
            GroupDef::TABLE => Kind::Group(GroupCard::Saved {
                group: id(reader, path)?,
                outlined: (reader.read::<GroupDef>(path).ok())
                    .is_some_and(|def| outlined_part(&def.children).is_some()),
            }),
            NpcDef::TABLE => Kind::Life(LifeKind::Npc(id(reader, path)?)),
            TerrainDef::TABLE => Kind::Terrain(id(reader, path)?),
            LiquidDef::TABLE => Kind::Liquid(id(reader, path)?),
            WayDef::TABLE => Kind::Way(id(reader, path)?),
            WallDef::TABLE => Kind::Wall(id(reader, path)?),
            FloorDef::TABLE => Kind::Floor(id(reader, path)?),
            BuildingDef::TABLE => Kind::Building(id(reader, path)?),
            _ => return None,
        })
    }

    /// The path of the file the card stands for, none for a card that stands for none.
    pub fn path<'r>(&self, reader: &'r FolderReader) -> Option<&'r str> {
        match self {
            Kind::Thing(ThingCard::Prop(id) | ThingCard::Opening(id)) => reader.path_of(*id),
            Kind::Life(LifeKind::Npc(id)) => reader.path_of(*id),
            Kind::Life(LifeKind::Prop(id)) => reader.path_of(*id),
            Kind::Terrain(id) => reader.path_of(*id),
            Kind::Liquid(id) => reader.path_of(*id),
            Kind::Way(id) => reader.path_of(*id),
            Kind::Wall(id) => reader.path_of(*id),
            Kind::Floor(id) => reader.path_of(*id),
            Kind::Building(id) => reader.path_of(*id),
            Kind::Group(GroupCard::Saved { group, .. }) => reader.path_of(*group),
            Kind::Thing(ThingCard::Spot)
            | Kind::Place(_)
            | Kind::Scatter
            | Kind::Group(_)
            | Kind::Shape => None,
        }
    }

    /// Whether the card can be laid on the stage `snapshot` shows, whose game may still be
    /// loading: a saved group as soon as its file reads.
    pub fn is_known(&self, snapshot: &AreaSnapshot) -> bool {
        match self {
            Kind::Group(GroupCard::Saved { group, .. }) => {
                (snapshot.reader.path_of(*group)).is_some_and(|path| snapshot.has_group(path))
            }
            _ => self.loaded(&snapshot.content, &snapshot.reader),
        }
    }

    /// Whether the game has loaded the file the card stands for, as it has for a card that stands
    /// for none.
    pub fn loaded(&self, content: &Content, reader: &FolderReader) -> bool {
        fn held<Row: ContentFile>(
            content: &Content,
            reader: &FolderReader,
            id: ContentId<Row>,
        ) -> bool {
            loaded(content, reader, id).is_some()
        }
        match self {
            Kind::Thing(ThingCard::Prop(id) | ThingCard::Opening(id)) => held(content, reader, *id),
            Kind::Life(LifeKind::Npc(id)) => held(content, reader, *id),
            Kind::Life(LifeKind::Prop(id)) => held(content, reader, *id),
            Kind::Terrain(id) => held(content, reader, *id),
            Kind::Liquid(id) => held(content, reader, *id),
            Kind::Way(id) => held(content, reader, *id),
            Kind::Wall(id) => held(content, reader, *id),
            Kind::Floor(id) => held(content, reader, *id),
            Kind::Building(id) => held(content, reader, *id),
            Kind::Group(GroupCard::Saved { group, .. }) => held(content, reader, *group),
            Kind::Thing(ThingCard::Spot)
            | Kind::Place(_)
            | Kind::Scatter
            | Kind::Group(_)
            | Kind::Shape => true,
        }
    }

    /// The name of what the card lays, as a label says it.
    pub fn name(&self, reader: &FolderReader, names: &HashMap<String, String>) -> String {
        match self {
            Kind::Thing(ThingCard::Spot) => ReadyCard::Spot.title().to_owned(),
            Kind::Place(card) => card.ready().title().to_owned(),
            Kind::Scatter => ReadyCard::Scatter.title().to_owned(),
            Kind::Group(GroupCard::Of { name, .. }) => name.clone(),
            Kind::Group(GroupCard::Copied) => Armed::Copied.name(names),
            Kind::Group(GroupCard::Door) => ReadyCard::Door.title().to_owned(),
            Kind::Shape => Armed::Shape.name(names),
            _ => self.path(reader).map_or_else(
                || "a file that no longer loads".to_owned(),
                |path| Armed::File(path.to_owned()).name(names),
            ),
        }
    }

    /// Whether what it lays is turned by the turn key before it is laid.
    pub fn turns(&self) -> bool {
        matches!(
            self,
            Kind::Thing(ThingCard::Prop(_) | ThingCard::Spot)
                | Kind::Group(_)
                | Kind::Life(_)
                | Kind::Building(_)
        )
    }

    /// Whether what it lays makes a node of the scene, which goes into a group.
    pub fn makes_node(&self) -> bool {
        !matches!(
            self,
            Kind::Terrain(_) | Kind::Liquid(_) | Kind::Shape | Kind::Thing(ThingCard::Opening(_))
        )
    }

    /// Whether what it lays has an extent a click gives a size of its own.
    pub fn has_extent(&self) -> bool {
        matches!(
            self,
            Kind::Wall(_)
                | Kind::Way(_)
                | Kind::Floor(_)
                | Kind::Place(_)
                | Kind::Scatter
                | Kind::Building(_)
                | Kind::Group(GroupCard::Door)
        )
    }

    /// What comes with the card without asking, a line each, as its file says.
    pub fn brings(&self, content: &Content, reader: &FolderReader) -> Vec<String> {
        fn named<Row: ContentFile>(reader: &FolderReader, id: ContentId<Row>) -> String {
            reader
                .path_of(id)
                .map_or_else(|| "a file that no longer loads".to_owned(), title_of_file)
        }
        let mut brings = Vec::new();
        match *self {
            Kind::Thing(ThingCard::Prop(prop) | ThingCard::Opening(prop)) => {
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
                if let Some(terrain) = def.terrain {
                    brings.push(format!("{} laid under it", named(reader, terrain)));
                    brings.push("The ground eased to its steepest slope".to_owned());
                }
                if !def.along.is_empty() {
                    brings.push(format!(
                        "{} thing{} set along its sides",
                        def.along.len(),
                        ui::words::plural(def.along.len())
                    ));
                }
                if def.steps.is_some() && def.terrain.is_some() {
                    brings.push("Steps where it is too steep".to_owned());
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
                if let Some(wall) = def.edge {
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
            Kind::Building(building) => {
                let Some(def) = loaded(content, reader, building) else {
                    return brings;
                };
                brings.push(format!(
                    "{}, {} and a roof",
                    def.walls
                        .first()
                        .map_or_else(|| "walls".to_owned(), |wall| named(reader, *wall)),
                    named(reader, def.floor)
                ));
                brings.push(format!(
                    "{} in the side facing the nearest way",
                    named(reader, def.door)
                ));
                if def.windows.is_some() {
                    brings.push("Windows spaced along its walls".to_owned());
                }
                if def.stairs.is_some() {
                    brings.push("Stairs between its storeys".to_owned());
                }
                if def.indoors.is_some() {
                    brings.push("Its own light and hush indoors".to_owned());
                }
            }
            Kind::Liquid(liquid) => {
                let Some(def) = loaded(content, reader, liquid) else {
                    return brings;
                };
                brings.push("Its shore follows the ground".to_owned());
                if def.flow.is_some() {
                    brings.push("It runs down a river and carries what floats".to_owned());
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
            Kind::Group(GroupCard::Saved { group, .. }) => {
                brings.extend(shared_by_copies(content, reader, group).unwrap_or_default());
            }
            Kind::Group(GroupCard::Of { ref area, ref name }) => {
                brings.extend(shared_by_plain_copies(content, area, name).unwrap_or_default());
            }
            Kind::Thing(ThingCard::Spot)
            | Kind::Group(_)
            | Kind::Shape
            | Kind::Place(_)
            | Kind::Scatter => {}
        }
        brings
    }

    /// Whether it works by strokes of a ring over the ground in place of gestures that lay
    /// nodes: the card that shapes, or a terrain painted.
    pub fn strokes(&self) -> bool {
        matches!(self, Kind::Shape | Kind::Terrain(_))
    }

    /// The shape of what a click lays: one at a spot, a length, or a box.
    pub fn click(&self) -> DrawShape {
        match self {
            Kind::Thing(_) | Kind::Group(_) | Kind::Life(_) => DrawShape::Spot,
            Kind::Wall(_) | Kind::Way(_) => DrawShape::Line,
            Kind::Floor(_)
            | Kind::Place(_)
            | Kind::Scatter
            | Kind::Building(_)
            | Kind::Liquid(_) => DrawShape::Patch,
            Kind::Terrain(_) | Kind::Shape => DrawShape::Line,
        }
    }

    /// What a drag does. A way that is only its steps runs straight from its foot to its top, as
    /// `steps` says of the way in hand.
    pub fn drag(&self, steps: bool) -> Drag {
        match self {
            Kind::Group(GroupCard::Saved { outlined: true, .. }) => Drag::Boxes,
            Kind::Thing(_) | Kind::Group(_) => Drag::Faces,
            Kind::Life(_) | Kind::Floor(_) | Kind::Place(_) | Kind::Scatter | Kind::Building(_) => {
                Drag::Boxes
            }
            Kind::Wall(_) => Drag::Runs,
            Kind::Way(_) if steps => Drag::Runs,
            Kind::Way(_) | Kind::Liquid(_) => Drag::Follows,
            Kind::Terrain(_) | Kind::Shape => Drag::Strokes,
        }
    }

    /// The shape of what a drag lays.
    pub fn drag_shape(&self, steps: bool) -> DrawShape {
        match self.drag(steps) {
            Drag::Faces => DrawShape::Spot,
            Drag::Boxes => DrawShape::Patch,
            Drag::Runs | Drag::Follows | Drag::Strokes => DrawShape::Line,
        }
    }

    /// The colour its ghost is drawn in.
    pub fn ink(&self) -> Color32 {
        match self {
            Kind::Liquid(_) => Color32::from_rgb(120, 190, 255),
            Kind::Life(_) => Color32::from_rgb(255, 150, 120),
            Kind::Place(_) | Kind::Scatter => Color32::from_rgb(0, 220, 240),
            _ => Color32::from_rgb(255, 230, 120),
        }
    }

    /// What the less and more keys set while the card is held: what it counts, its value at
    /// first, how a press moves it, and the bounds it keeps to. None for a wall, a way, a place
    /// and a group, which count nothing. A brush's is its ring, which the view keeps from card to
    /// card.
    pub fn amount(&self, content: &Content, reader: &FolderReader) -> Option<Amount> {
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
            Kind::Thing(ThingCard::Prop(_) | ThingCard::Spot) => {
                amount("Size", 1.0, AmountStep::By(0.1), 0.1, 10.0)
            }
            Kind::Life(_) => amount("How many", 1.0, AmountStep::By(1.0), 1.0, f64::MAX),
            Kind::Floor(_) => amount("Height", 0.0, AmountStep::By(0.25), -16.0, 64.0),
            Kind::Building(building) => {
                let storeys =
                    loaded(content, reader, *building).map_or(2, |def| def.walls.len().max(2));
                amount("Storeys", storeys as f64, AmountStep::By(1.0), 1.0, 8.0)
            }
            Kind::Scatter => amount(
                "How thick",
                0.5,
                AmountStep::Times(1.25),
                f64::MIN_POSITIVE,
                f64::MAX,
            ),
            Kind::Liquid(_) => amount("How deep", 1.0, AmountStep::By(0.25), 0.25, 64.0),
            Kind::Terrain(_) | Kind::Shape => {
                amount("Ring", 8.0, AmountStep::Times(1.25), 1.0, f64::MAX)
            }
            Kind::Thing(ThingCard::Opening(_))
            | Kind::Wall(_)
            | Kind::Way(_)
            | Kind::Place(_)
            | Kind::Group(_) => None,
        }
    }
}

/// The one life or place among `nodes`, the things of a saved group, with where it is written
/// there: none where they hold several, or none.
pub fn outlined_part(nodes: &[SceneNode]) -> Option<(String, &AreaModule)> {
    let mut found = Vec::new();
    super::nodes::walk(nodes, &mut |pointer, node| {
        if let Some(part @ (AreaModule::Life(_) | AreaModule::Place(_))) = node.as_module() {
            found.push((pointer.to_owned(), part));
        }
    });
    let [part] = <[_; 1]>::try_from(found).ok()?;
    Some(part)
}

/// What a copy of the saved group `group` shares with the copy that stands already, a line each:
/// none while no copy stands, as then there is none to share with. A name its things call that the
/// group holds means the copy's own, so only a name from outside the group is shared.
fn shared_by_copies(
    content: &Content,
    reader: &FolderReader,
    group: GroupId,
) -> Option<Vec<String>> {
    let group = content.by_path::<GroupDef>(reader.path_of(group)?)?;
    let own = content.table::<GroupDef>().get(group)?.names();
    let of_group = |placed: &Flattened| placed.chain.first().is_some_and(|(of, _)| *of == group);
    content.ids::<AreaDef>().find_map(|area| {
        let placed = area::placed(content, area);
        let first = &placed.iter().find(|placed| of_group(placed))?.origin;
        let brought = |placed: &Flattened| of_group(placed) && placed.origin == *first;
        Some(shared(content, area, &brought, &|name| {
            !own.contains(&name)
        }))
    })
}

/// What the group `name` of the area at `area`, laid again as plain things, shares with the one
/// that stands: its things take new names, and what calls one by name goes on meaning the first.
fn shared_by_plain_copies(content: &Content, area: &str, name: &str) -> Option<Vec<String>> {
    let area = content.by_path::<AreaDef>(area)?;
    let scene = &content.table::<AreaDef>().get(area)?.scene;
    let mut found = None;
    super::nodes::walk(scene, &mut |pointer, node| {
        if found.is_none() && super::nodes::is_group(node) && node.name() == Some(name) {
            found = Some((format!("{pointer}/"), node));
        }
    });
    let (under, group) = found?;
    let mut own = Vec::new();
    super::nodes::walk(group.children(), &mut |_, node| own.extend(node.name()));
    let brought = |placed: &Flattened| placed.chain.is_empty() && placed.origin.starts_with(&under);
    Some(shared(content, area, &brought, &|name| own.contains(&name)))
}

/// What the steps of the things of `area` that `brought` takes keep or call that every copy
/// laid of them shares, a line each: a memory, and a thing called by a name `shared` takes.
fn shared(
    content: &Content,
    area: AreaId,
    brought: &dyn Fn(&Flattened) -> bool,
    shared: &dyn Fn(&str) -> bool,
) -> Vec<String> {
    if !content.has_built::<Scripts>() {
        return Vec::new();
    }
    let scripts = content.built::<Scripts>();
    let heard = scripts.hearing::<StoodOn>();
    let mut lines = Vec::new();
    for (index, _) in (area::placed(content, area).iter().enumerate()).filter(|(_, at)| brought(at))
    {
        let owner = OwnerRow {
            kind: OBJECT_RUNNER,
            row: area.raw(),
            object: Some(index as u32),
        };
        let may = scripts.may_do(owner);
        for Remembers(memory) in may.reaching::<Remembers>() {
            lines.push(format!(
                "Keeps {}, which every copy shares",
                title_of_file(memory.path(content))
            ));
        }
        let said = may
            .reaching::<SaysThing>()
            .map(|SaysThing(name)| name.as_str());
        let watched = (heard.iter())
            .filter(|heard| heard.row == owner)
            .map(|heard| heard.event.object.as_str());
        for name in said.chain(watched).filter(|name| shared(name)) {
            lines.push(format!(
                "Calls {name} by name: every copy means the first one"
            ));
        }
    }
    lines.sort();
    lines.dedup();
    lines
}
