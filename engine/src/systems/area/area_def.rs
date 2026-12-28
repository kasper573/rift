use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::sync::Arc;

use rayon::prelude::*;
use schemars::JsonSchema;
use schemars::generate::SchemaSettings;
use serde::{Deserialize, Serialize};

use super::laid_scene::ModuleKey;
use super::pictured::Picture;
use super::played::{BareGround, GroundStands};
use super::scene::{SCENE, SCENE_FILE};
use super::shaped::{Ground, PlayedGround};
use super::standing::Areas;
use super::standing::UPRIGHT;
use super::{
    AreaLight, MadeGround, Numbered, Overlook, PlacedModules, SceneNode, TerrainId, WeatherId,
    made_terrain, scene,
};
use crate::core::content::{
    AssetKind, Bundle, Content, ContentFile, ContentProblem, ErrorPlace, FileShape, FileWriter,
    GameText, NameForms, NamedContent, PartSpec, Parts, RowCheck, RowFact, SchemaMark, serial,
};
use crate::core::ground::{
    Air, FreezingLiquids, GroundGrid, GroundSize, GroundValue, Heightfield, LiquidMap,
    LiquidSurface, MIN_SIDE, PaintMap, RainMap, Relief, TileEncode, TileKey, WarmthMap,
    frozen_over,
};
use crate::core::math::{Pos, Size};
use crate::core::parts::{NodeEdits, SceneRank};
use crate::core::units::{Degrees, Meters};
use crate::core::work::OffFrame;
use crate::systems::area_instance::AreaInstanceRules;
use crate::systems::area_map::pictures::MapDetail;
use crate::systems::liquid::{LiquidDef, LiquidId};
use crate::systems::mount::MountsAllowed;
use crate::systems::region::AreaInside;

/// How many of a region's widths apart the ground is read at for the weather it runs.
pub(super) const REGION_READS: f64 = 4.0;

/// The ground's heights, its paint, the surface of its liquid and the map of which of its liquids
/// lies where, a tile of each level of each to a file named by the tile's level and place.
pub const HEIGHT: PartSpec = PartSpec::Keyed {
    folder: "height",
    exts: AssetKind::Image.extensions(),
};

pub const PAINT: PartSpec = PartSpec::Keyed {
    folder: "paint",
    exts: AssetKind::Image.extensions(),
};

pub const LIQUID: PartSpec = PartSpec::Keyed {
    folder: "liquid",
    exts: AssetKind::Image.extensions(),
};

pub const LIQUID_MAP: PartSpec = PartSpec::Keyed {
    folder: "liquid_map",
    exts: AssetKind::Image.extensions(),
};

/// The share of the downpour each stretch of the area gets, in tiles at whatever level their maker
/// likes: where the bundle has none, rain falls alike everywhere.
pub const RAIN: PartSpec = PartSpec::Keyed {
    folder: "rain",
    exts: AssetKind::Image.extensions(),
};

/// How warm the air lies at the sea's level over each stretch of the area, in tiles at whatever
/// level their maker likes: where the bundle has none, the area's own warmth holds everywhere.
pub const WARMTH: PartSpec = PartSpec::Keyed {
    folder: "warmth",
    exts: AssetKind::Image.extensions(),
};

/// A place in the world: a stretch of ground painted with terrains, with liquid lying on it, the
/// light it stands in, its weather and how its rain falls over it, and a scene of modules on it.
/// Its scene, the tiles of its heights, paint and liquid, and its rain map are parts of its bundle.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AreaDef {
    /// What the area is called.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// How wide and how deep the ground is.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub size: GroundSize,
    /// The weather the area turns through.
    pub weather: WeatherId,
    /// The light everywhere outdoors.
    pub light: AreaLight,
    /// How warm it is. Nothing freezes and no snow falls where nothing says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub air: Option<Air>,
    /// How steep a slope still walks.
    pub steepest_walk: Degrees,
    /// The kinds of mount that may be ridden here: a rider who comes on another arrives on foot.
    #[schemars(extend("default" = MountsAllowed::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub mounts: MountsAllowed,
    /// What it lies in, for the trail of names its places are read by: another area, or a place
    /// of it, or no other area at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<AreaInside>,
    /// How sharp the area's maps are drawn, in pixels to a metre: sharper maps take longer for a
    /// player's machine to draw, and more room to keep.
    pub map_detail: MapDetail,
    /// Where character select's camera looks from and an account's characters wait, on the area
    /// the game's interface names for it alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub overlook: Option<Overlook>,
    /// With it, the area is never shared: it is only ever entered as an instance, a copy of it
    /// that is one party's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private: Option<AreaInstanceRules>,
    /// The terrains by the numbers the paint names them by: number 0 is the ground where nothing
    /// is painted. The editor numbers a terrain as it is first painted.
    pub terrains: Numbered<TerrainId>,
    /// The liquids by the numbers the liquid map names them by. The editor numbers a liquid as it
    /// is first laid.
    #[serde(default, skip_serializing_if = "Numbered::is_empty")]
    pub liquids: Numbered<LiquidId>,
    /// How low and how high the ground, or the liquid over it, may lie.
    pub relief: ReliefLimits,
    /// Where its ground leaves out a prop its terrains' stands grow: the one nearest each.
    #[schemars(with = "Vec<serial::PosRow>")]
    #[serde(
        default,
        serialize_with = "serial::points",
        deserialize_with = "serial::points_from",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub left_out: Vec<Pos<Meters>>,
    /// How ground finer than any tile of it says is made: a smooth copy of the coarser without.
    #[schemars(extend("default" = MadeGround::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub made: MadeGround,
    #[serde(skip)]
    pub scene: Arc<Vec<SceneNode>>,
    #[serde(skip)]
    pub heights: Heightfield,
    #[serde(skip)]
    pub paint: PaintMap,
    #[serde(skip)]
    pub liquid: LiquidSurface,
    #[serde(skip)]
    pub liquid_map: LiquidMap,
    #[serde(skip)]
    pub rain: RainMap,
    #[serde(skip)]
    pub warmth: WarmthMap,
}

impl ContentFile for AreaDef {
    const TABLE: &'static str = "area";
    const SHAPE: FileShape = FileShape::Bundle;
    const SAVED: bool = true;
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        self.size.check("/size", MIN_SIDE, cx);
        self.relief.check("/relief", cx);
        self.light.check("/light", cx);
        if let Some(air) = &self.air {
            cx.range(
                "/air/lapse",
                air.lapse.0,
                0.0,
                20.0,
                "°C colder a kilometre up",
            );
        }
        cx.range(
            "/steepest_walk",
            self.steepest_walk.0,
            0.0,
            UPRIGHT.0,
            "degrees of slope",
        );
        if self.terrains.get(0).is_none() {
            cx.error(
                "/terrains",
                "no bare ground",
                "no terrain of number 0",
                "terrain 0, the ground where nothing is painted",
            );
        }
        self.terrains.check("/terrains", cx);
        self.liquids.check("/liquids", cx);
        let warm = self.air.is_some();
        made_terrain::check(&self.made, &self.terrains.in_order(), warm, cx);
        if let Some(rules) = &self.private {
            rules.check("/private", cx);
        }
        cx.at_least(
            "/map_detail",
            self.map_detail.0,
            f32::EPSILON,
            "pixels a meter",
        );
    }
}

/// The lowest and the highest an area's ground, or the liquid over it, lies.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct ReliefLimits {
    /// The lowest the ground, or any liquid on it, may lie.
    pub lowest: Meters,
    /// The highest the ground, or any liquid on it, may lie.
    pub highest: Meters,
}

impl ReliefLimits {
    /// Ground between them, made smooth where no tile says.
    pub(super) fn relief(&self) -> Relief {
        Relief {
            lowest: self.lowest,
            highest: self.highest,
            detail: 0,
            roughness: 0,
        }
    }

    pub(super) fn check(&self, pointer: &str, cx: &mut RowCheck) {
        let holds_zero = self.lowest.0 <= 0.0 && self.highest.0 >= 0.0;
        if !holds_zero || self.highest.0 <= self.lowest.0 {
            cx.error(
                pointer,
                "ground level outside the relief",
                format!("{} to {} m", self.lowest.0, self.highest.0),
                "Ground level, 0 m, must lie between the lowest and the highest.",
            );
        }
    }
}

impl NamedContent for AreaDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

impl Bundle for AreaDef {
    const PARTS: &'static [PartSpec] = &[SCENE, HEIGHT, PAINT, LIQUID, LIQUID_MAP, RAIN, WARMTH];
    const WRITTEN: &'static [PartSpec] = Self::PARTS;
    const STREAMED: &'static [PartSpec] = &[HEIGHT, PAINT, LIQUID, LIQUID_MAP, RAIN, WARMTH];

    fn part_shapes(settings: &SchemaSettings) -> BTreeMap<&'static str, serde_json::Value> {
        BTreeMap::from([(SCENE_FILE, scene::shape(settings))])
    }

    fn read_parts(&mut self, parts: &mut Parts) {
        match parts.stood::<AreaDef>(scene::SCENE_FILE) {
            Some(stood) => self.scene = stood.scene.clone(),
            None => scene::read(&mut self.scene, parts),
        }
        let stood = parts.standing::<AreaDef>();
        let stood = stood.as_deref();
        self.heights = Heightfield::flat(self.size, self.relief());
        self.paint = PaintMap::plain(self.size);
        self.liquid = LiquidSurface::dry(self.size, self.relief());
        self.liquid_map = LiquidMap::plain(self.size);
        read_ground(
            parts,
            HEIGHT,
            &mut self.heights,
            stood.map(|stood| &stood.heights),
        );
        read_ground(
            parts,
            PAINT,
            &mut self.paint,
            stood.map(|stood| &stood.paint),
        );
        read_ground(
            parts,
            LIQUID,
            &mut self.liquid,
            stood.map(|stood| &stood.liquid),
        );
        self.rain = RainMap::everywhere(self.size);
        read_ground(
            parts,
            LIQUID_MAP,
            &mut self.liquid_map,
            stood.map(|stood| &stood.liquid_map),
        );
        read_ground(parts, RAIN, &mut self.rain, stood.map(|stood| &stood.rain));
        self.warmth = WarmthMap::climates(self.size);
        read_ground(
            parts,
            WARMTH,
            &mut self.warmth,
            stood.map(|stood| &stood.warmth),
        );
    }

    fn write_parts(&self, bundle: &str, writer: &mut FileWriter) -> io::Result<()> {
        scene::write(&self.scene, bundle, writer)?;
        let mut tiles = tile_files(&self.heights, bundle, HEIGHT);
        tiles.extend(tile_files(&self.paint, bundle, PAINT));
        tiles.extend(tile_files(&self.liquid, bundle, LIQUID));
        tiles.extend(tile_files(&self.liquid_map, bundle, LIQUID_MAP));
        tiles.extend(tile_files(&self.rain, bundle, RAIN));
        tiles.extend(tile_files(&self.warmth, bundle, WARMTH));
        tiles.retain(|(file, _)| writer.wants(file));
        let encoded: io::Result<Vec<Option<Arc<[u8]>>>> = (tiles.par_iter())
            .map(|(file, encode)| encode().map_err(|problem| unwritten(file, &problem)))
            .collect();
        for ((file, _), bytes) in tiles.iter().zip(encoded?) {
            if let Some(bytes) = bytes {
                writer.file(file, &bytes)?;
            }
        }
        Ok(())
    }
}

/// Whether an area is only ever entered as an instance.
#[derive(PartialEq)]
pub struct IsInstanced(pub bool);

impl RowFact for IsInstanced {
    type Row = AreaDef;

    fn of(area: &AreaDef) -> IsInstanced {
        IsInstanced(area.private.is_some())
    }
}

impl AreaDef {
    /// The files of the area at `bundle` its ground keeps that differ from `before`'s: each tile
    /// of its heights, paint, liquid, liquid map, rain or warmth whose values changed.
    pub fn ground_files_changed(
        &self,
        before: &AreaDef,
        bundle: &str,
    ) -> io::Result<Vec<GroundFile>> {
        let changed = [
            files_changed(&self.heights, &before.heights, bundle, HEIGHT),
            files_changed(&self.paint, &before.paint, bundle, PAINT),
            files_changed(&self.liquid, &before.liquid, bundle, LIQUID),
            files_changed(&self.liquid_map, &before.liquid_map, bundle, LIQUID_MAP),
            files_changed(&self.rain, &before.rain, bundle, RAIN),
            files_changed(&self.warmth, &before.warmth, bundle, WARMTH),
        ];
        let changed: Vec<Vec<GroundFile>> = changed.into_iter().collect::<io::Result<_>>()?;
        Ok(changed.into_iter().flatten().collect())
    }

    /// The area over ground of `size`, its heights, paint and liquid kept from the top-left corner.
    pub fn resized(&self, size: GroundSize) -> AreaDef {
        let mut area = self.clone();
        area.size = size;
        area.heights = self.heights.resized(size);
        area.paint = self.paint.resized(size);
        area.liquid = self.liquid.resized(size);
        area.liquid_map = self.liquid_map.resized(size);
        area.rain = self.rain.resized(size);
        area.warmth = self.warmth.resized(size);
        area
    }

    pub fn size(&self) -> Size<Meters> {
        self.size.meters()
    }

    /// The ground an area built of this one is played on over the scene of `picture`, an area of
    /// `content`, as `changed` leaves it: what the editor shows of a ground it shapes before it is
    /// written. It costs what the two grounds and the two scenes hold otherwise.
    pub fn played_ground(
        &self,
        content: &Content,
        changed: ModulesChanged,
        picture: &Picture,
        off: &OffFrame,
    ) -> PlayedGround {
        let come = (0..).zip(changed.come.into_iter().flatten());
        let edits = NodeEdits {
            gone: changed.gone.to_vec(),
            // What comes is laid over all that stands.
            stand: come
                .map(|(nth, placed)| {
                    let key = ModuleKey::in_hand(nth);
                    (key, SceneRank(u64::MAX, nth), placed.laid.clone())
                })
                .collect(),
        };
        let content = content.without_built::<Areas>();
        let before = Some(&picture.area.shapes);
        let bare = self.bare(&content);
        let shapes = GroundStands::after(before, (&content, bare), edits, off);
        shapes.played().into()
    }

    /// The ground as [`AreaDef::played_ground`] gives it while its ground is being shaped: `last`,
    /// the ground as last played over that of `was`, with all its scene lays on it left as it
    /// stands, so it costs what the two say otherwise, however much lies there. None where the
    /// terrains the scene lays would be numbered otherwise.
    pub fn ground_reshaped(
        &self,
        content: &Content,
        last: &PlayedGround,
        was: (&Heightfield, &PaintMap),
    ) -> Option<PlayedGround> {
        let own = self.terrains.in_order();
        let terrains = if last.terrains.starts_with(&own) {
            last.terrains.clone()
        } else if own.starts_with(&last.terrains) {
            own
        } else {
            return None;
        };
        let (liquids, liquid_map) = self.lying_liquids(content);
        Some(PlayedGround {
            terrains,
            heights: last.heights.laid_over(was.0, &self.heights)?,
            paint: last.paint.laid_over(was.1, &self.paint)?,
            liquid: self.liquid.clone(),
            liquid_map,
            liquids,
        })
    }

    /// How its ground's heights stand, made ones among them.
    pub fn relief(&self) -> Relief {
        Relief {
            detail: self.made.detail,
            roughness: self.made.roughness,
            ..self.relief.relief()
        }
    }

    /// The area's ground before anything is laid on it.
    pub(super) fn bare(&self, content: &Content) -> BareGround {
        let terrains = self.terrains.in_order();
        let (liquids, freezing) = self.freezing(content);
        let ground = Ground {
            size: self.size,
            steepest_walk: self.steepest_walk,
            made_terrains: made_terrain::rules(&self.made.rules, &terrains, self.air),
            terrains,
            liquids,
            heights: self.heights.clone(),
            paint: self.paint.clone(),
            liquid: self.liquid.clone(),
            liquid_map: self.liquid_map.clone(),
            rain: self.rain.clone(),
            warmth: self.warmth.clone(),
            light: self.light.clone(),
            weather: self.weather.get(content).that_comes(),
            air: self.air,
            left_out: self.left_out.clone(),
        };
        BareGround::of(content, ground, freezing)
    }

    /// The liquids that lie on the area, a liquid only freezing makes after its own, and which of them
    /// the air over it freezes.
    fn freezing(&self, content: &Content) -> (Vec<LiquidId>, Option<FreezingLiquids>) {
        let mut liquids = self.liquids.in_order();
        let Some(air) = self.air else {
            return (liquids, None);
        };
        let mut listed = |liquid: LiquidId| {
            let at = liquids.iter().position(|listed| *listed == liquid);
            let at = at.unwrap_or_else(|| {
                liquids.push(liquid);
                liquids.len() - 1
            });
            // An index past what a map can name is refused where the liquids are counted.
            u8::try_from(at).unwrap_or(u8::MAX)
        };
        let freezes = (self.liquids.in_order().iter())
            .map(|liquid| {
                let freezes = content.table::<LiquidDef>().get(*liquid)?.freezes?;
                Some((freezes.below, listed(freezes.into)))
            })
            .collect();
        (liquids, Some(FreezingLiquids { freezes, air }))
    }

    /// The liquids that lie on the area and which lies where, as it is played: each lying as the
    /// liquid it freezes into where the air over it is cold enough.
    fn lying_liquids(&self, content: &Content) -> (Vec<LiquidId>, LiquidMap) {
        let (liquids, freezing) = self.freezing(content);
        let map = match freezing {
            Some(freezing) => frozen_over(&self.liquid_map, &self.liquid, &self.warmth, freezing),
            None => self.liquid_map.clone(),
        };
        (liquids, map)
    }
}

/// What a scene in hand holds otherwise than the one that stands.
#[derive(Clone, Copy, Default)]
pub struct ModulesChanged<'a> {
    pub gone: &'a [ModuleKey],
    /// Those that come, each at the heights it stands at.
    pub come: Option<&'a PlacedModules>,
}

/// Reads one grid of the ground from the bundle into `ground`: every tile of every level,
/// refusing at its file one that isn't a tile of a ground of its size. A load to play leaves the
/// tiles stored, to read as they are first needed, and those of `stood`, the ground as content holds
/// it, left as they are where their files are. A check also decodes each tile the folder
/// doesn't vouch for, and each tile under one, holding each to the tile above it, keeping none of
/// them in memory.
fn read_ground<T: GroundValue>(
    parts: &mut Parts,
    spec: PartSpec,
    ground: &mut GroundGrid<T>,
    stood: Option<&GroundGrid<T>>,
) {
    let size = ground.size();
    let top = size.top();
    let mut files = HashMap::new();
    if let Some(stood) = stood {
        ground.store_as(stood, |path| parts.stands(path));
    }
    for (name, file) in parts.keyed(spec) {
        let key = TileKey::from_name(name).filter(|key| {
            let (across, down) = size.tiles_at(key.level);
            key.level <= top && key.column < across && key.row < down
        });
        let Some(key) = key else {
            let (across, down) = size.tiles();
            parts.error(
                file,
                ErrorPlace::WholeFile,
                ContentProblem::new(
                    "not a tile of the ground",
                    name,
                    format!(
                        "<level>_<column>_<row>, from 0_0_0 to 0_{}_{} at the finest level and {top}_0_0 at the coarsest over this ground",
                        across - 1,
                        down - 1
                    ),
                ),
            );
            continue;
        };
        if ground.stored_at(key) != Some(&parts.path(file)) {
            ground.store(key, parts.stored(file));
        }
        files.insert(key, file);
    }
    ground.take_in_written();
    if !parts.thorough() {
        return;
    }
    let changed: BTreeSet<TileKey> = files
        .iter()
        .filter(|&(_, file)| !parts.vouched(file))
        .map(|(&key, _)| key)
        .collect();
    let checked: Vec<TileKey> = files
        .keys()
        .copied()
        .filter(|key| changed.contains(key) || (key.level < top && changed.contains(&key.parent())))
        .collect();
    for (key, problem) in ground.check(&checked).refused {
        parts.error(files[&key], ErrorPlace::WholeFile, problem);
    }
}

/// A file of an area's ground: a tile of one of its grids.
pub struct GroundFile {
    /// Its path from the game folder.
    pub path: String,
    /// What makes the bytes it holds, none where the ground keeps no such file any more.
    pub encode: Option<TileEncode>,
}

/// The files of the bundle at `bundle` that keep the tiles of `now` that `before` held otherwise.
fn files_changed<T: GroundValue>(
    now: &GroundGrid<T>,
    before: &GroundGrid<T>,
    bundle: &str,
    spec: PartSpec,
) -> io::Result<Vec<GroundFile>> {
    let keys: BTreeSet<TileKey> = now.sources().into_iter().chain(before.sources()).collect();
    keys.into_iter()
        .filter(|&key| now.changed(before, key))
        .map(|key| {
            let path = format!("{bundle}/{}", spec.named(&key.name(), "png"));
            match now.tile_to_write(key) {
                Ok(encode) => Ok(GroundFile { path, encode }),
                Err(problem) => Err(unwritten(&path, &problem)),
            }
        })
        .collect()
}

/// Why nothing is written of ground one of whose tiles, the one `file` holds, doesn't read.
fn unwritten(file: &str, problem: &ContentProblem) -> io::Error {
    io::Error::other(format!("{file}: {problem}"))
}

/// Makes the file of a tile of the ground: none for a tile nothing says.
type MakesTile<'a> = Box<dyn Fn() -> Result<Option<Arc<[u8]>>, ContentProblem> + Send + Sync + 'a>;

/// The tiles `grid` keeps, each as its file of `spec` in `bundle` and what makes it.
fn tile_files<'a, T: GroundValue>(
    grid: &'a GroundGrid<T>,
    bundle: &str,
    spec: PartSpec,
) -> Vec<(String, MakesTile<'a>)> {
    grid.sources()
        .into_iter()
        .map(|key| {
            let file = format!("{bundle}/{}", spec.named(&key.name(), "png"));
            let encode: MakesTile<'a> = Box::new(move || grid.encode_tile(key));
            (file, encode)
        })
        .collect()
}
