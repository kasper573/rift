//! A sheet of vfx to film: tiles that each name a vfx of the game, what fills its parameters and
//! what it plays on. The sheet is no content of the game: it says what to show of it.

use std::collections::BTreeMap;

use serde::Deserialize;

use super::{ParamValue, SiteKind, VfxDef, VfxPart, VfxPlay};
use crate::core::content::Content;
use crate::core::geometry::Shape;
use crate::core::units::Meters;

/// A sheet of vfx, as its file holds it: how many tiles each page lays out, how big each is
/// drawn, and every tile, in the order the pages show them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxSheet {
    /// How many tiles a page lays side by side.
    pub columns: u32,
    /// How many rows of them a page holds.
    pub rows: u32,
    pub tile: TileSize,
    pub tiles: Vec<VfxTile>,
}

/// How big a tile is drawn, in pixels, its label's bar included. A page of the tiles is a
/// multiple of 64 pixels wide and an even number of pixels high, as it is read back and filmed.
#[derive(Deserialize, Clone, Copy)]
#[serde(deny_unknown_fields)]
pub struct TileSize {
    pub width: u32,
    pub height: u32,
}

/// One vfx on what carries it, under the label its tile reads.
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct VfxTile {
    /// What the tile's bar reads, and what a name given to pick tiles by matches.
    pub label: String,
    /// The effect, by its path in the game folder.
    pub effect: String,
    /// What its carrier sets of what the effect lets whoever plays it set.
    #[serde(default)]
    pub params: BTreeMap<String, ParamValue>,
    pub on: VfxCarrier,
}

/// A body as a tile stands it: its model, by its path, and the items it holds in its hands, hand
/// by hand, as a shot's body holds them. It stands in its stance's idle.
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Stood {
    pub model: String,
    #[serde(default)]
    pub held: Vec<Option<String>>,
}

/// Who deals a tile's vfx, standing `away` in front of the body it is dealt to.
#[derive(Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct Dealer {
    pub model: String,
    #[serde(default)]
    pub held: Vec<Option<String>>,
    pub away: Meters,
}

/// What a tile's vfx plays on.
#[derive(Deserialize, Clone)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum VfxCarrier {
    /// A body of `model` holding `held`, the vfx on `part` of it: held on it, playing over and
    /// over, or dealt to it again each time it ends when `dealer` names who deals it.
    Body {
        model: String,
        #[serde(default)]
        held: Vec<Option<String>>,
        #[serde(default)]
        part: VfxPart,
        #[serde(default)]
        dealer: Option<Dealer>,
    },
    /// The model of a prop, by its path, standing alone.
    Prop { prop: String },
    /// A patch of ground of `shape`, laid about its point.
    Ground { shape: Shape },
    /// A path from a dealer to a body standing `away` from it, or to the ground there when no
    /// body is named: dealt again each time it ends.
    Path {
        dealer: Stood,
        #[serde(default)]
        to: Option<Stood>,
        away: Meters,
    },
}

impl VfxSheet {
    pub fn read(bytes: &[u8]) -> Result<VfxSheet, String> {
        serde_json::from_slice(bytes).map_err(|error| error.to_string())
    }

    /// The tiles whose labels match any of the patterns of `names`, every tile when none is
    /// given, or why none can be picked.
    pub fn picked(&self, names: &[String]) -> Result<Vec<VfxTile>, String> {
        let patterns = names
            .iter()
            .map(|name| {
                glob::Pattern::new(name).map_err(|error| format!("{name} is no pattern: {error}"))
            })
            .collect::<Result<Vec<glob::Pattern>, String>>()?;
        let picked: Vec<VfxTile> = self
            .tiles
            .iter()
            .filter(|tile| {
                patterns.is_empty() || patterns.iter().any(|pattern| pattern.matches(&tile.label))
            })
            .cloned()
            .collect();
        if picked.is_empty() {
            return Err(format!("no tile's label matches {names:?}"));
        }
        Ok(picked)
    }

    /// The vfx of the game that no tile shows, by their paths.
    pub fn unshown(&self, content: &Content) -> Vec<String> {
        content
            .table::<VfxDef>()
            .paths()
            .iter()
            .filter(|path| self.tiles.iter().all(|tile| tile.effect != **path))
            .cloned()
            .collect()
    }
}

impl VfxTile {
    /// The tile's vfx as its carrier plays it, or why it cannot: the game has no such vfx, or a
    /// layer of it cannot play on what the tile stands it on.
    pub fn play(&self, content: &Content) -> Result<VfxPlay, String> {
        let effect = content
            .by_path::<VfxDef>(&self.effect)
            .ok_or_else(|| format!("{}: no effect {}", self.label, self.effect))?;
        let site = self.on.site();
        let layers: Vec<String> = effect
            .get(content)
            .layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| !layer.plays_on(site))
            .map(|(index, layer)| format!("its {} layer {index}", layer.label()))
            .collect();
        if !layers.is_empty() {
            return Err(format!(
                "{}: {} cannot play on {}: {} can't",
                self.label,
                self.effect,
                site.label(),
                layers.join(", ")
            ));
        }
        let part = match &self.on {
            VfxCarrier::Body { part, .. } => part.clone(),
            VfxCarrier::Prop { .. } | VfxCarrier::Ground { .. } | VfxCarrier::Path { .. } => {
                VfxPart::Whole
            }
        };
        Ok(VfxPlay {
            effect,
            part,
            params: self.params.clone(),
        })
    }
}

impl VfxCarrier {
    /// The kind of site the carrier is to the vfx played on it.
    pub fn site(&self) -> SiteKind {
        match self {
            VfxCarrier::Body { dealer: None, .. } | VfxCarrier::Prop { .. } => SiteKind::Object,
            VfxCarrier::Body {
                dealer: Some(_), ..
            } => SiteKind::Actor,
            VfxCarrier::Ground { .. } => SiteKind::Area,
            VfxCarrier::Path { .. } => SiteKind::Path,
        }
    }
}
