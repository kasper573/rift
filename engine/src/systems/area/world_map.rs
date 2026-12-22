use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::SchemaMark;
use crate::core::content::locate::escape;
use crate::core::content::{
    ContentFile, ContentProblem, Fixture, Loading, Nearby, RowCheck, serial,
};
use crate::core::math::Pos;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum WorldMap {
    Game,
}

impl Fixture for WorldMap {
    type Row = WorldMapDef;
    const FOLDER: Option<&'static str> = None;
    const WHOLE_TABLE: bool = true;
}

pub const MIN_SIZE: u32 = 10;
pub const MAX_SIZE: u32 = 400;
pub const MAX_NOTE: usize = 280;

#[derive(JsonSchema, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorldMapDef {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = keyed_by_area)]
    pub cards: BTreeMap<super::AreaId, AreaCard>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<MapRegion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
}

impl ContentFile for WorldMapDef {
    const TABLE: &'static str = "world_map";

    fn fresh(_: &Nearby) -> Result<WorldMapDef, String> {
        Ok(WorldMapDef::default())
    }

    fn check(&self, cx: &mut RowCheck) {
        let mut placed: Vec<&super::AreaId> = Vec::new();
        for (index, region) in self.regions.iter().enumerate() {
            cx.text(format!("/regions/{index}/name"), &region.name, 1, 60);
            for (at, area) in region.cards.iter().enumerate() {
                if placed.contains(&area) {
                    cx.error(
                        format!("/regions/{index}/cards/{at}"),
                        "duplicate name",
                        format!("{area:?} in two regions"),
                        "a card in at most one region",
                    );
                }
                placed.push(area);
            }
        }
        for (index, note) in self.notes.iter().enumerate() {
            cx.text(format!("/notes/{index}/text"), &note.text, 1, MAX_NOTE);
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WorldMapTiles {}

impl crate::core::math::Unit for WorldMapTiles {
    type Scalar = f64;
}

#[derive(Serialize, Deserialize)]
struct TilesRow {
    x: f64,
    y: f64,
}

fn tiles<S: serde::Serializer>(at: &Pos<WorldMapTiles>, serializer: S) -> Result<S::Ok, S::Error> {
    TilesRow { x: at.x, y: at.y }.serialize(serializer)
}

fn tiles_from<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Pos<WorldMapTiles>, D::Error> {
    let TilesRow { x, y } = TilesRow::deserialize(deserializer)?;
    Ok(Pos::new(x, y))
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaCard {
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "tiles", deserialize_with = "tiles_from")]
    pub at: Pos<WorldMapTiles>,
    pub size: u32,
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub pinned: bool,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MapRegion {
    pub name: String,
    pub cards: Vec<super::AreaId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<RegionColor>,
}

#[derive(
    JsonSchema,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum RegionColor {
    Amber,
    Green,
    Blue,
    Red,
    Violet,
}

#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub text: String,
    pub x: f32,
    pub y: f32,
}

pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, def) in loading.rows::<WorldMapDef>(&content) {
        for (area, card) in &def.cards {
            if !(MIN_SIZE..=MAX_SIZE).contains(&card.size) {
                loading.row_error(
                    id,
                    &format!("/cards/{}/size", escape(area.path(&content))),
                    ContentProblem::new(
                        "out of range",
                        card.size,
                        format!("percent {MIN_SIZE} to {MAX_SIZE}"),
                    ),
                );
            }
        }
    }
}

/// A map's keys are areas, as their paths.
fn keyed_by_area(schema: &mut schemars::Schema) {
    let mut names = schemars::json_schema!({ "type": "string" });
    SchemaMark::Table.set(&mut names, super::AreaDef::TABLE);
    schema.insert("propertyNames".to_owned(), names.into());
}
