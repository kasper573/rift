//! How the maps draw an area: as a survey map does. Each terrain is a smooth shape in the colour
//! its ground shows from above, the relief is shaded from the north-west and traced in contour
//! lines, each liquid is tinted by its depth within its shore line, and the props are drawn from
//! their own plans from above: every prop large enough to tell apart in the picture as its
//! outline, and the smaller ones gathered into stands wherever they grow close together. Every
//! shape is traced from the ground's grids and drawn with antialiasing at the picture's own scale,
//! so the pictures of every level are as sharp as their pixels allow.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use bevy::color::{ColorToPacked, LinearRgba, Oklcha, Srgba};
use bevy::math::Vec2;
use contour::ContourBuilder;
use geo::{
    Area as _, Centroid, Coord, LineString, MultiLineString, MultiPolygon, Polygon, Simplify,
};
use tiny_skia::{FillRule, Paint, Path, PathBuilder, Pixmap, Stroke, Transform};

use super::drawn::MapTileKey;
use super::pictures::{MAP_PICTURE_PIXELS, MapDetail, MapTile, Pixels};
use crate::core::content::{Content, ContentProblem, FileHashes};
use crate::core::ground::{
    ClumpField, GROUND_BLOCK_AGES, GroundGrid, GroundReads, GroundSize, GroundValue as Value,
    Heightfield, LaidGround, Level, LiquidMap, LiquidSurface, MadeTerrains, PaintMap,
    SAMPLES_PER_METER, TileKey, WarmthMap,
};
use crate::core::math::{Pos, Rect};
use crate::core::parts::PartSet;
use crate::core::render::world::gpu::impostor::{PLAN_PIXELS, PlanFromAbove};
use crate::core::spatial::SpatialIndex;
use crate::core::units::GROUND_ORIGIN;
use crate::core::units::{Degrees, Meters};
use crate::core::work::OffFrame;
use crate::systems::area::prop::{Footprint, PropDef, Strewn};
use crate::systems::area::stand::{GrownProp, NodePaints, Stands, StandsShown};
use crate::systems::area::terrain::TerrainDef;
use crate::systems::area::{
    Area, AreaModules, ModuleKey, PropId, PropSource, StoodObject, StrewClearing, StrewnProp,
};
use crate::systems::liquid::LiquidDef;

/// Every prop's plan from above, as far as the impostors have come.
pub type PropPlans = HashMap<PropId, Arc<PlanFromAbove>>;

/// Everything the maps draw of an area, ready to draw any of its squares from on any thread.
pub struct Survey {
    detail: MapDetail,
    size: GroundSize,
    ground: SurveyGround,
    terrain_fills: Vec<[u8; 3]>,
    liquid_looks: Vec<LiquidTint>,
    /// The plan each kind of prop the area stands that takes up ground is drawn from, each once;
    /// none for a prop whose plan never came.
    shapes: Vec<Option<PropShape>>,
    group_fills: Vec<[u8; 3]>,
    placed: Vec<Placed>,
    /// What each terrain's stand grows, by the terrain's place, its props by their place among
    /// `shapes`.
    stands: Vec<SurveyStand>,
    /// The area's parts, for the props its patches strew and its terrains grow where the pictures
    /// outline them.
    parts: PartSet<AreaModules>,
    /// The paint the stands grow by, node by node, as one picture lays it for the next.
    paints: Arc<NodePaints>,
    /// What each strewn patch strews, as the maps draw it, and the patches filed by their bounds.
    strews: Vec<SurveyStrewn>,
    strew_regions: SpatialIndex,
    /// Where each of `placed` reaches over the ground, filed by its place among them.
    reaches: SpatialIndex,
    /// The files of the area that every square of it is drawn from, and the style it is drawn in.
    whole: blake3::Hash,
    /// The files of each kind of prop among `shapes`.
    prop_files: Vec<blake3::Hash>,
    /// The place of each kind of prop among `shapes`.
    index: HashMap<PropId, u32>,
    /// How far each kind of prop among `shapes` reaches from where it stands, at its model's
    /// size.
    prop_reaches: Vec<f32>,
    /// The hash of each file the ground's tiles are read from, by its path.
    ground_files: HashMap<String, blake3::Hash>,
    /// Whether some kind's plan was still coming, and is drawn by its footprint.
    provisional: bool,
}

impl Survey {
    /// The survey of `area` of `content`, its maps drawn at `detail`, its props from `plans`, and
    /// the kinds whose plans are still `coming` by their footprints.
    pub fn new(
        content: &Content,
        area: &Area,
        detail: MapDetail,
        plans: &PropPlans,
        coming: &HashSet<PropId>,
    ) -> Survey {
        let objects = area.parts.every::<StoodObject>().into_iter();
        let placements: Vec<_> = area
            .placed_props()
            .chain(objects.map(|(_, object)| &object.placed))
            .filter(|placed| !placed.prop.get(content).footprint.is_none())
            .collect();
        let drawn = |prop: &PropId| !prop.get(content).footprint.is_none();
        let strewn: Vec<(ModuleKey, &Strewn)> = (area.parts.every::<PropSource>().into_iter())
            .filter_map(|(by, source)| Some((by.node, source.strewn()?)))
            .collect();
        let mut props: Vec<PropId> = placements
            .iter()
            .map(|placed| placed.prop)
            .chain(area.stands().kinds().filter(drawn))
            .chain(
                strewn
                    .iter()
                    .flat_map(|(_, strewn)| strewn.scatter.props.iter().copied())
                    .filter(drawn),
            )
            .collect();
        props.sort_unstable_by(|one, other| one.path(content).cmp(other.path(content)));
        props.dedup();
        let index: HashMap<PropId, u32> = props
            .iter()
            .enumerate()
            .map(|(at, prop)| (*prop, at as u32))
            .collect();
        let reaches_of: Vec<f32> = props.iter().map(|prop| reach_of(content, *prop)).collect();
        let mut shapes: Vec<Option<PropShape>> = props
            .iter()
            .map(|prop| {
                let footprint = &prop.get(content).footprint;
                match plans.get(prop) {
                    Some(plan) => PropShape::of(plan, footprint),
                    None if coming.contains(prop) => PropShape::of_footprint(footprint),
                    None => None,
                }
            })
            .collect();
        let group_fills = group(&mut shapes);
        let placed: Vec<Placed> = placements
            .iter()
            .map(|placed| {
                let prop = index[&placed.prop];
                Placed {
                    at: placed.at,
                    yaw: placed.yaw,
                    scale: placed.scale,
                    prop,
                    reach: reaches_of[prop as usize] * placed.scale,
                }
            })
            .collect();
        let stands = area
            .stands()
            .grown()
            .iter()
            .map(|grown| {
                let stand = &grown.stand;
                let (min, max) = (stand.size.min, stand.size.max);
                let per_square_meter = grown.grown_per_square_meter();
                SurveyStand {
                    slot: grown.slot,
                    props: stand
                        .props
                        .iter()
                        .zip(grown.shares())
                        .filter_map(|(kind, share)| {
                            Some((*index.get(&kind.prop)?, (per_square_meter * share) as f32))
                        })
                        .collect(),
                    mean_square: (min * min + min * max + max * max) / 3.0,
                    largest: max,
                    thick: grown.clumps().cloned(),
                }
            })
            .collect();
        let strews: Vec<SurveyStrewn> = strewn
            .iter()
            .map(|(by, strewn)| {
                let mix = &strewn.scatter;
                let (min, max) = (mix.size.min, mix.size.max);
                SurveyStrewn {
                    props: (mix.props.iter())
                        .filter_map(|prop| index.get(prop).copied())
                        .collect(),
                    per_prop: mix.per_square_meter / mix.props.len().max(1) as f32,
                    mean_square: (min * min + min * max + max * max) / 3.0,
                    largest: max,
                    region: strewn.bounds(),
                    strewn: (*strewn).clone(),
                    by: *by,
                }
            })
            .collect();
        let mut strew_regions = SpatialIndex::new(PROP_CELL);
        strew_regions.refile(strews.iter().map(|strewn| strewn.region));
        let mut reaches = SpatialIndex::new(PROP_CELL);
        reaches.refile(placed.iter().map(|placed| {
            let reach = f64::from(placed.reach);
            Rect::new(placed.at, euclid::Size2D::zero()).inflate(reach, reach)
        }));
        let hashes = &content.built::<FileHashes>().0;
        let hash_of = |path: &str| hashes.get(path).map_or("", |hash| hash.hash.as_str());
        let mut whole = blake3::Hasher::new();
        whole.update(&SURVEY_STYLE.to_le_bytes());
        whole.update(&detail.0.to_le_bytes());
        whole.update(&MAP_PICTURE_PIXELS.to_le_bytes());
        area.made_terrains.hash_into(&mut whole);
        for terrain in &area.terrains {
            whole.update(hash_of(terrain.path(content)).as_bytes());
        }
        for liquid in &area.liquids {
            whole.update(hash_of(liquid.path(content)).as_bytes());
        }
        let prop_files: Vec<blake3::Hash> = props
            .iter()
            .map(|prop| {
                let def = prop.get(content);
                let mut files = blake3::Hasher::new();
                files.update(hash_of(prop.path(content)).as_bytes());
                files.update(def.model_file().map_or("", hash_of).as_bytes());
                for material in def.materials.values() {
                    files.update(hash_of(material.path(content)).as_bytes());
                }
                files.finalize()
            })
            .collect();
        for files in &prop_files {
            whole.update(files.as_bytes());
        }
        let ground = SurveyGround {
            heights: area.heights.clone(),
            paint: area.paint.clone(),
            warmth: area.warmth.clone(),
            made: area.made_terrains.clone(),
            liquid: area.liquid.clone(),
            liquids: area.liquid_map.clone(),
        };
        let size = area.ground_size();
        let ground_files = ground
            .stored_paths()
            .into_iter()
            .filter_map(|path| {
                let hash = hashes.get(path)?;
                Some((path.to_owned(), blake3::Hash::from_hex(&hash.hash).ok()?))
            })
            .collect();
        Survey {
            detail,
            size,
            ground,
            terrain_fills: area
                .terrains
                .iter()
                .map(|terrain| terrain_fill(terrain.get(content)))
                .collect(),
            liquid_looks: area
                .liquids
                .iter()
                .map(|liquid| LiquidTint::of(liquid.get(content)))
                .collect(),
            shapes,
            group_fills,
            placed,
            stands,
            parts: area.parts.clone(),
            paints: NodePaints::new(&GROUND_BLOCK_AGES),
            strews,
            strew_regions,
            reaches,
            whole: whole.finalize(),
            prop_files,
            index,
            prop_reaches: reaches_of,
            ground_files,
            provisional: props.iter().any(|prop| coming.contains(prop)),
        }
    }

    /// Whether some kind it draws is drawn by its footprint while its plan comes: its pictures
    /// stand in until the whole survey is made, and the derived store keeps none of them.
    pub fn provisional(&self) -> bool {
        self.provisional
    }

    /// The detail the area's maps are drawn in.
    pub fn detail(&self) -> MapDetail {
        self.detail
    }

    /// The props whose models reach into `rect`.
    fn near(&self, rect: Rect<Meters>) -> impl Iterator<Item = &Placed> {
        self.reaches
            .within(rect)
            .map(|index| &self.placed[index])
            .filter(move |placed| {
                let reach = f64::from(placed.reach);
                rect.inflate(reach, reach).contains(placed.at)
            })
    }

    /// The patches strewing over any of `rect`.
    fn strewn_over(&self, rect: Rect<Meters>) -> impl Iterator<Item = &SurveyStrewn> {
        self.strew_regions
            .within(rect)
            .map(|index| &self.strews[index])
            .filter(move |strewn| strewn.region.intersects(&rect))
    }

    /// The key of the picture of `tile`: what it shows of the area, and the style it is drawn in.
    pub fn key(&self, tile: MapTile) -> MapTileKey {
        let rect = tile.rect(self.detail);
        let reached = reached(rect);
        let mut hasher = blake3::Hasher::new();
        hasher.update(self.whole.as_bytes());
        hasher.update(&[tile.level]);
        hasher.update(&tile.column.to_le_bytes());
        hasher.update(&tile.row.to_le_bytes());
        let relief = self.ground.heights.relief();
        hasher.update(&relief.detail.to_le_bytes());
        hasher.update(&relief.roughness.to_le_bytes());
        for key in ground_drawn(self.size, rect) {
            hasher.update(self.ground.files_of(key, &self.ground_files).as_bytes());
        }
        for strewn in self.strewn_over(reached) {
            for &prop in &strewn.props {
                hasher.update(self.prop_files[prop as usize].as_bytes());
            }
            let patch = &strewn.strewn;
            for corner in &patch.outline {
                hasher.update(&corner.x.to_le_bytes());
                hasher.update(&corner.y.to_le_bytes());
            }
            let mix = &patch.scatter;
            for value in [mix.per_square_meter, mix.size.min, mix.size.max] {
                hasher.update(&value.to_le_bytes());
            }
            hasher.update(&mix.seed.to_le_bytes());
        }
        for placed in self.near(reached) {
            hasher.update(self.prop_files[placed.prop as usize].as_bytes());
            for value in [placed.at.x, placed.at.y] {
                hasher.update(&value.to_le_bytes());
            }
            for value in [placed.yaw.0, placed.scale] {
                hasher.update(&value.to_le_bytes());
            }
        }
        MapTileKey(hasher.finalize().to_hex().to_string())
    }

    /// The picture of `tile`, its pixels opaque; refused where a tile of the ground it shows
    /// doesn't read.
    pub fn draw(&self, tile: MapTile, off: &OffFrame) -> Result<Pixels, ContentProblem> {
        let rect = tile.rect(self.detail);
        let canvas = Canvas {
            origin: rect.origin,
            pixel: (rect.width() / f64::from(MAP_PICTURE_PIXELS)) as f32,
        };
        let grids = Grids::sample(&canvas, (&self.ground, off), level_drawn(self.size, rect))?;
        let mut picture =
            Pixmap::new(MAP_PICTURE_PIXELS, MAP_PICTURE_PIXELS).expect("a picture's pixels");
        self.fill_terrains(&mut picture, &grids);
        shade_relief(&mut picture, &canvas, &grids.heights);
        trace_contours(&mut picture, &canvas, &grids.heights);
        self.fill_liquids(&mut picture, &canvas, &grids);
        self.draw_props(&mut picture, &canvas, rect, (&grids, off));
        Ok(picture.take())
    }

    /// The fill of the terrain most of the picture shows, then each other terrain's shape smoothed
    /// over it, so the ground's pixels never show at any scale.
    fn fill_terrains(&self, picture: &mut Pixmap, grids: &Grids) {
        let fill_of = |terrain: u8| {
            self.terrain_fills
                .get(usize::from(terrain))
                .copied()
                .unwrap_or(PAPER)
        };
        let mut counts = [0usize; 256];
        for terrain in &grids.terrains {
            counts[usize::from(*terrain)] += 1;
        }
        let most = (0..counts.len())
            .max_by_key(|terrain| counts[*terrain])
            .unwrap_or_default();
        let [r, g, b] = fill_of(most as u8);
        picture.fill(tiny_skia::Color::from_rgba8(r, g, b, u8::MAX));
        for (terrain, count) in counts.iter().enumerate() {
            if *count == 0 || terrain == most {
                continue;
            }
            let painted = |at: usize| usize::from(grids.terrains[at]) == terrain;
            let Some(mut shape) = Field::around(painted, TERRAIN_SMOOTHING, |at| {
                f32::from(u8::from(painted(at)))
            }) else {
                continue;
            };
            shape.blur(TERRAIN_SMOOTHING);
            fill(picture, &shape.traced(0.5), fill_of(terrain as u8));
        }
    }

    /// Each liquid tinted by its depth, deeper in darker bands, within its shore line.
    fn fill_liquids(&self, picture: &mut Pixmap, canvas: &Canvas, grids: &Grids) {
        let mut present: Vec<u8> = grids
            .depths
            .iter()
            .zip(&grids.liquids)
            .filter(|(depth, _)| **depth > 0.0)
            .map(|(_, liquid)| *liquid)
            .collect();
        present.sort_unstable();
        present.dedup();
        for liquid in present {
            let Some(look) = self.liquid_looks.get(usize::from(liquid)) else {
                continue;
            };
            let of_it = |at: usize| grids.liquids[at] == liquid && grids.depths[at] > DRY.0 as f32;
            let Some(mut depths) = Field::around(of_it, LIQUID_SMOOTHING, |at| {
                if of_it(at) {
                    grids.depths[at]
                } else {
                    DRY.0 as f32
                }
            }) else {
                continue;
            };
            depths.blur(LIQUID_SMOOTHING);
            for (band, fill_color) in LIQUID_BANDS.iter().zip(look.bands) {
                fill(picture, &depths.traced(band.0 as f32), fill_color);
            }
            let shore = depths.lines(&[0.0]);
            let width = by_scale(canvas.pixel, SHORE_WIDTH);
            for line in shore {
                stroke(picture, &line, look.shore, u8::MAX, width);
            }
        }
    }

    /// The props reaching into `rect`: every one large enough to tell apart as its outline, the
    /// smaller ones gathered into stands under them where they grow close together.
    fn draw_props(
        &self,
        picture: &mut Pixmap,
        canvas: &Canvas,
        rect: Rect<Meters>,
        (grids, off): (&Grids, &OffFrame),
    ) {
        let mut outlined: Vec<(&Placed, &PropShape)> = Vec::new();
        let mut stands: Vec<Option<Vec<f32>>> = vec![None; self.group_fills.len()];
        let mut grown_outlined = false;
        let cells_of = grids.cells_of_terrains();
        for stand in &self.stands {
            let cells = cells_of.get(stand.slot).map_or(&[][..], Vec::as_slice);
            if cells.is_empty() {
                continue;
            }
            let mut shares: Vec<(usize, f32)> = Vec::new();
            for &(prop, per_prop) in &stand.props {
                let Some(shape) = &self.shapes[prop as usize] else {
                    continue;
                };
                // Of a kind whose largest are outlined, the rest still make up the stand: they
                // are gathered as a share of it like any kind, under the outlines drawn over it.
                grown_outlined |=
                    shape.diameter * stand.largest / canvas.pixel >= shape.outlined_from();
                let share = per_prop * shape.area * stand.mean_square;
                match shares.iter_mut().find(|(group, _)| *group == shape.group) {
                    Some((_, gathered)) => *gathered += share,
                    None => shares.push((shape.group, share)),
                }
            }
            let thick = stand.thick.as_ref().map(|field| {
                let pixel = Meters(f64::from(canvas.pixel));
                on_lattice(cells, |column, row| {
                    field.over(canvas.ground_at(column, row), pixel) as f32
                })
            });
            for (group, share) in shares {
                let cover = stands[group].get_or_insert_with(|| vec![0.0; GRID * GRID]);
                for &at in cells {
                    cover[at] += share * thick.as_ref().map_or(1.0, |thick| thick[at]);
                }
            }
        }
        let mut scattered: Vec<Placed> = Vec::new();
        for strewn in self.strewn_over(reached(rect)) {
            let outlines = |prop: u32| {
                self.shapes[prop as usize].as_ref().is_some_and(|shape| {
                    shape.diameter * strewn.largest / canvas.pixel >= shape.outlined_from()
                })
            };
            if strewn.props.iter().any(|&prop| outlines(prop)) {
                let props = self.parts.brought::<StrewnProp>(strewn.by).iter();
                scattered.extend(props.filter_map(|StrewnProp(placed)| {
                    let prop = *self.index.get(&placed.prop)?;
                    Some(Placed {
                        at: placed.at,
                        yaw: placed.yaw,
                        scale: placed.scale,
                        prop,
                        reach: self.prop_reaches[prop as usize] * placed.scale,
                    })
                }));
                continue;
            }
            let region = strewn.region;
            let (first, last) = (canvas.grid_at(region.min()), canvas.grid_at(region.max()));
            for &prop in &strewn.props {
                let Some(shape) = &self.shapes[prop as usize] else {
                    continue;
                };
                let share = strewn.per_prop * shape.area * strewn.mean_square;
                let cover = stands[shape.group].get_or_insert_with(|| vec![0.0; GRID * GRID]);
                for row in first.1..=last.1.min(GRID - 1) {
                    for column in first.0..=last.0.min(GRID - 1) {
                        if strewn.strewn.holds(canvas.ground_at(column, row)) {
                            cover[grid_index(column, row)] += share;
                        }
                    }
                }
            }
        }
        let grown: Vec<Placed> = if grown_outlined {
            let outlined = Outlined::of(self, canvas.pixel);
            (self.parts.setting::<Stands>())
                .props_shown_within(
                    (self.ground.laid(), &self.paints, off),
                    self.parts.field::<StrewClearing>(),
                    (self.size.bounds(), reached(rect)),
                    level_drawn(self.size, rect),
                    &outlined,
                )
                .into_iter()
                .filter_map(|grown| {
                    let placed = grown.placed;
                    let prop = *self.index.get(&placed.prop)?;
                    Some(Placed {
                        at: placed.at,
                        yaw: placed.yaw,
                        scale: placed.scale,
                        prop,
                        reach: self.prop_reaches[prop as usize] * placed.scale,
                    })
                })
                .collect()
        } else {
            Vec::new()
        };
        let reached_rect = reached(rect);
        let scattered = scattered.iter().filter(|placed| {
            let reach = f64::from(placed.reach);
            reached_rect.inflate(reach, reach).contains(placed.at)
        });
        for placed in self.near(reached_rect).chain(&grown).chain(scattered) {
            let Some(shape) = &self.shapes[placed.prop as usize] else {
                continue;
            };
            if shape.diameter * placed.scale / canvas.pixel >= shape.outlined_from() {
                outlined.push((placed, shape));
                continue;
            }
            let (column, row) = canvas.grid_at(placed.at);
            if column >= GRID || row >= GRID {
                continue;
            }
            let cover = stands[shape.group].get_or_insert_with(|| vec![0.0; GRID * GRID]);
            cover[grid_index(column, row)] +=
                shape.area * placed.scale * placed.scale / (canvas.pixel * canvas.pixel);
        }
        self.fill_stands(picture, canvas, &stands);
        outlined.sort_by(|(_, one), (_, other)| one.kept.total_cmp(&other.kept));
        let mut paint = Paint {
            anti_alias: true,
            ..Paint::default()
        };
        for (placed, shape) in outlined {
            let wide = placed.scale / canvas.pixel;
            let (sin, cos) = placed.yaw.radians().0.sin_cos();
            let at = canvas.picture_at(placed.at);
            let placing =
                Transform::from_row(cos * wide, sin * wide, -sin * wide, cos * wide, at.x, at.y);
            let diameter = shape.diameter * wide;
            let disc;
            let (path, transform, unit) = if diameter < SHAPED_PIXELS {
                let mut middle = tiny_skia::Point::from_xy(shape.middle.x, shape.middle.y);
                placing.map_point(&mut middle);
                disc = PathBuilder::from_circle(middle.x, middle.y, diameter / 2.0);
                let Some(disc) = &disc else {
                    continue;
                };
                (disc, Transform::identity(), 1.0)
            } else {
                (&shape.path, placing, wide)
            };
            let [r, g, b] = shape.fill;
            paint.set_color_rgba8(r, g, b, u8::MAX);
            picture.fill_path(path, &paint, FillRule::EvenOdd, transform, None);
            let [r, g, b] = INK;
            paint.set_color_rgba8(r, g, b, u8::MAX);
            let stroke = Stroke {
                width: (diameter * OUTLINE_SHARE).clamp(OUTLINE_THINNEST, OUTLINE_WIDEST) / unit,
                ..Stroke::default()
            };
            picture.stroke_path(path, &paint, &stroke, transform, None);
        }
    }

    /// The stands the props too small to outline make where they grow close enough together, the
    /// gaps between them closed, each part of a stand in the colour of the kind of prop most of
    /// it is, and edged.
    fn fill_stands(&self, picture: &mut Pixmap, canvas: &Canvas, stands: &[Option<Vec<f32>>]) {
        if stands.iter().all(Option::is_none) {
            return;
        }
        let shares: Vec<Option<Field>> = stands
            .iter()
            .map(|cover| {
                cover.as_ref().map(|cover| {
                    let mut share = Field::whole(|at| cover[at]);
                    share.blur(STAND_GATHERING);
                    share
                })
            })
            .collect();
        let total =
            |at: usize| -> f32 { shares.iter().flatten().map(|share| share.values[at]).sum() };
        let mut stood = Field::whole(|at| f32::from(u8::from(total(at) > STAND_COVER)));
        let closing = (STAND_CLOSING.0 as f32 / canvas.pixel).min(STAND_CLOSING_PIXELS);
        if closing >= 1.0 {
            for threshold in [CLOSING_EDGE, 1.0 - CLOSING_EDGE] {
                stood.blur(closing / CLOSING_SIGMAS);
                for stood in &mut stood.values {
                    *stood = f32::from(u8::from(*stood > threshold));
                }
            }
        }
        stood.blur(STAND_SMOOTHING);
        let most: Vec<usize> = (0..GRID * GRID)
            .map(|at| {
                shares
                    .iter()
                    .enumerate()
                    .filter_map(|(group, share)| Some((group, share.as_ref()?.values[at])))
                    .max_by(|(_, one), (_, other)| one.total_cmp(other))
                    .map_or(0, |(group, _)| group)
            })
            .collect();
        for (group, share) in shares.iter().enumerate() {
            if share.is_none() {
                continue;
            }
            let in_part = |at: usize| stood.values[at] >= 0.5 && most[at] == group;
            let Some(mut part) = Field::around(in_part, STAND_SMOOTHING, |at| {
                f32::from(u8::from(in_part(at)))
            }) else {
                continue;
            };
            part.blur(STAND_SMOOTHING);
            fill(picture, &part.traced(0.5), self.group_fills[group]);
        }
        for line in stood.lines(&[0.5]) {
            stroke(picture, &line, STAND_EDGE, u8::MAX, STAND_EDGE_WIDTH);
        }
    }
}

/// What a stand of the terrain at `slot` grows, as the maps draw it: its props by their place
/// among the survey's shapes, each with how many of it a square metre holds where the stand
/// grows thickest, the mean of the squares of the scales they grow at and the largest, and how
/// thick it grows where.
#[derive(Clone, Debug)]
struct SurveyStand {
    slot: usize,
    props: Vec<(u32, f32)>,
    mean_square: f32,
    largest: f32,
    thick: Option<ClumpField>,
}

/// What a patch strews, as the maps draw it: its props by their place among the survey's
/// shapes, how many of each a square metre of it holds, the mean of the squares of the scales it
/// strews them at, and the largest; the ground it reaches over, the patch itself, and the module it
/// is of, for the props it strews where the pictures outline them.
#[derive(Clone, Debug)]
struct SurveyStrewn {
    props: Vec<u32>,
    per_prop: f32,
    mean_square: f32,
    largest: f32,
    region: Rect<Meters>,
    strewn: Strewn,
    by: ModuleKey,
}

/// A prop's plan as the maps draw it: its outline in its own metres about its origin, at its
/// size, filled in its colour from above.
#[derive(Clone, Debug)]
struct PropShape {
    /// The outline, holes among its rings.
    path: Path,
    /// The middle of the plan.
    middle: Vec2,
    fill: [u8; 3],
    /// The ground the plan covers, in square metres.
    area: f32,
    /// The width of a disc as large as the plan.
    diameter: f32,
    /// How much of the ground under its plan the prop keeps anyone off: low for a tree over its
    /// trunk, high for a house or a rock. Those that keep less are drawn first, under the rest.
    kept: f32,
    /// The stand it gathers into.
    group: usize,
}

/// The values of a field smooth at the scale of [`THICK_LATTICE`] pixels at `cells` of a
/// picture's grids, read at the lattice's points around them and blended between, nothing
/// elsewhere: the stands blur what they gather from it by more than the lattice drops.
fn on_lattice(cells: &[usize], value: impl Fn(usize, usize) -> f32) -> Vec<f32> {
    let points = (GRID - 1).div_ceil(THICK_LATTICE) + 1;
    let point_at = |index: usize| (index * THICK_LATTICE).min(GRID - 1);
    let mut read: Vec<Option<f32>> = vec![None; points * points];
    let mut at_point = |column: usize, row: usize| {
        *read[row * points + column].get_or_insert_with(|| value(point_at(column), point_at(row)))
    };
    let mut values = vec![0.0; GRID * GRID];
    for &at in cells {
        let (column, row) = (at % GRID, at / GRID);
        let (left, top) = (
            (column / THICK_LATTICE).min(points - 2),
            (row / THICK_LATTICE).min(points - 2),
        );
        let share = |cell: usize, first: usize| {
            let (from, to) = (point_at(first), point_at(first + 1));
            (cell - from) as f32 / (to - from) as f32
        };
        let (across, down) = (share(column, left), share(row, top));
        let upper = at_point(left, top) * (1.0 - across) + at_point(left + 1, top) * across;
        let lower = at_point(left, top + 1) * (1.0 - across) + at_point(left + 1, top + 1) * across;
        values[at] = upper * (1.0 - down) + lower * down;
    }
    values
}

/// Which grown props a picture whose pixels span `pixel` metres outlines: those large enough to
/// tell apart, so only the sites that could grow one are worked out.
struct Outlined {
    pixel: f32,
    /// Of each stand the area grows, the shape of the prop it outlines first, from the largest
    /// it grows: its width and the width it outlines from.
    largest: Vec<Option<(f32, f32)>>,
    /// Of each stand, the share a site must draw under to grow its largest kind large enough to
    /// outline: none where no site does.
    below: Vec<Option<f64>>,
    /// Of each prop the survey knows, the width it outlines from and its own.
    shapes: HashMap<PropId, (f32, f32)>,
}

impl Outlined {
    fn of(survey: &Survey, pixel: f32) -> Outlined {
        let shapes: HashMap<PropId, (f32, f32)> = survey
            .index
            .iter()
            .filter_map(|(&prop, &index)| {
                let shape = survey.shapes[index as usize].as_ref()?;
                Some((prop, (shape.diameter, shape.outlined_from())))
            })
            .collect();
        let grown = survey.parts.setting::<Stands>().grown();
        let largest: Vec<Option<(f32, f32)>> = grown
            .iter()
            .map(|stand| {
                (stand.stand.props.iter())
                    .filter_map(|kind| shapes.get(&kind.prop).copied())
                    .min_by(|(wide, from), (other, other_from)| {
                        (from / wide).total_cmp(&(other_from / other))
                    })
            })
            .collect();
        let below = grown
            .iter()
            .zip(&largest)
            .map(|(stand, largest)| {
                let largest = (*largest)?;
                let outlines = |share: f64| outlines(pixel, largest, stand.grows_to(share));
                if !outlines(0.0) {
                    return None;
                }
                let (mut low, mut high) = (0.0, 1.0);
                if outlines(high) {
                    return Some(high);
                }
                for _ in 0..OUTLINED_SHARE_STEPS {
                    let share = (low + high) / 2.0;
                    if outlines(share) {
                        low = share;
                    } else {
                        high = share;
                    }
                }
                Some(high)
            })
            .collect();
        Outlined {
            pixel,
            largest,
            below,
            shapes,
        }
    }
}

/// Whether a prop `wide` across that outlines once it shows `from` pixels wide does, grown to
/// `scale` in a picture whose pixels span `pixel` metres.
fn outlines(pixel: f32, (wide, from): (f32, f32), scale: f32) -> bool {
    wide * scale / pixel >= from
}

impl StandsShown for Outlined {
    fn below(&self, stand: usize) -> Option<f64> {
        self.below[stand]
    }

    fn could_show(&self, stand: usize, _: f64, scale: f32) -> bool {
        self.largest[stand].is_some_and(|largest| outlines(self.pixel, largest, scale))
    }

    fn shows(&self, _: usize, prop: &GrownProp) -> bool {
        self.shapes
            .get(&prop.placed.prop)
            .is_some_and(|&shape| outlines(self.pixel, shape, prop.placed.scale))
    }
}

impl PropShape {
    /// How wide the prop must show, in pixels, to be drawn as its outline rather than gathered
    /// into a stand: a canopy only once it shows large, as a map shows woods until it is drawn
    /// large enough to show their trees.
    fn outlined_from(&self) -> f32 {
        if self.kept < CANOPY_KEPT {
            CANOPY_OUTLINE_PIXELS
        } else {
            OUTLINE_PIXELS
        }
    }

    /// The shape of a kind whose plan from above hasn't come: the ground it keeps anyone off.
    fn of_footprint(footprint: &Footprint) -> Option<PropShape> {
        let polygons: Vec<Polygon<f64>> = footprint
            .outlines(Pos::origin(), Default::default(), 1.0)
            .into_iter()
            .map(|corners| {
                Polygon::new(
                    corners
                        .iter()
                        .map(|corner| Coord {
                            x: corner.x,
                            y: corner.y,
                        })
                        .collect(),
                    Vec::new(),
                )
            })
            .collect();
        let area = polygons.iter().map(geo::Area::unsigned_area).sum::<f64>() as f32;
        if area <= 0.0 {
            return None;
        }
        let mut path = PathBuilder::new();
        for polygon in &polygons {
            let mut corners = polygon
                .exterior()
                .0
                .iter()
                .map(|at| (at.x as f32, at.y as f32));
            let Some((x, y)) = corners.next() else {
                continue;
            };
            path.move_to(x, y);
            for (x, y) in corners {
                path.line_to(x, y);
            }
            path.close();
        }
        let path = path.finish()?;
        let middle = MultiPolygon(polygons).centroid()?;
        Some(PropShape {
            path,
            middle: Vec2::new(middle.x() as f32, middle.y() as f32),
            fill: FOOTPRINT_FILL,
            area,
            diameter: 2.0 * (area / std::f32::consts::PI).sqrt(),
            kept: 1.0,
            group: 0,
        })
    }

    fn of(plan: &PlanFromAbove, footprint: &Footprint) -> Option<PropShape> {
        let side = PLAN_PIXELS as usize;
        let padded = side + 2;
        let mut cover = vec![0.0; padded * padded];
        for row in 0..side {
            for column in 0..side {
                cover[(row + 1) * padded + column + 1] = plan.cover[row * side + column];
            }
        }
        blur_grid(&mut cover, padded, padded, PLAN_SMOOTHING);
        let reach = plan.reach.0;
        let to_model = |at: Coord<f64>| Coord {
            x: f64::from(plan.middle.x) + (at.x - 1.0) / side as f64 * 2.0 * reach - reach,
            y: f64::from(plan.middle.y) + (at.y - 1.0) / side as f64 * 2.0 * reach - reach,
        };
        let least = (2.0 * reach).powi(2) * LEAST_PLAN_PART;
        let traced = ContourBuilder::new(padded, padded, true)
            .contours(
                &cover
                    .iter()
                    .map(|&value| f64::from(value))
                    .collect::<Vec<_>>(),
                &[0.5],
            )
            .ok()?;
        let polygons: Vec<Polygon<f64>> = traced
            .into_iter()
            .flat_map(|contour| contour.into_inner().0.0)
            .map(|polygon| {
                let (exterior, interiors) = polygon.into_inner();
                let model = |ring: LineString<f64>| ring.0.into_iter().map(to_model).collect();
                Polygon::new(
                    LineString(model(exterior)),
                    interiors
                        .into_iter()
                        .map(|ring| LineString(model(ring)))
                        .collect(),
                )
                .simplify(reach * PLAN_SIMPLIFYING)
            })
            .filter(|polygon| polygon.unsigned_area() >= least)
            .collect();
        let area = polygons.iter().map(geo::Area::unsigned_area).sum::<f64>() as f32;
        if area <= 0.0 {
            return None;
        }
        let mut path = PathBuilder::new();
        for polygon in &polygons {
            for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
                let mut corners = ring.0.iter().map(|at| (at.x as f32, at.y as f32));
                let Some((x, y)) = corners.next() else {
                    continue;
                };
                path.move_to(x, y);
                for (x, y) in corners {
                    path.line_to(x, y);
                }
                path.close();
            }
        }
        let path = path.finish()?;
        let middle = MultiPolygon(polygons).centroid()?;
        let kept: f32 = footprint
            .outlines(Pos::origin(), Default::default(), 1.0)
            .into_iter()
            .map(|corners| {
                Polygon::new(
                    corners
                        .iter()
                        .map(|corner| Coord {
                            x: corner.x,
                            y: corner.y,
                        })
                        .collect(),
                    Vec::new(),
                )
                .unsigned_area() as f32
            })
            .sum();
        Some(PropShape {
            path,
            middle: Vec2::new(middle.x() as f32, middle.y() as f32),
            fill: srgb_of(plan.color),
            area,
            diameter: 2.0 * (area / std::f32::consts::PI).sqrt(),
            kept: kept / area,
            group: 0,
        })
    }
}

/// A prop as the survey stands it.
struct Placed {
    at: Pos<Meters>,
    yaw: Degrees,
    scale: f32,
    prop: u32,
    /// How far from where it stands its model reaches over the ground.
    reach: f32,
}

/// Where a picture lies over the ground: the corner of its first pixel, and how far a pixel
/// spans. The grids it is drawn from reach `MARGIN` pixels further each way, for what a shape
/// past the picture's edge smooths into it.
struct Canvas {
    origin: Pos<Meters>,
    pixel: f32,
}

impl Canvas {
    /// The middle of the grids' cell `(column, row)` on the ground.
    fn ground_at(&self, column: usize, row: usize) -> Pos<Meters> {
        let pixel = f64::from(self.pixel);
        Pos::new(
            self.origin.x + (column as f64 - MARGIN as f64 + 0.5) * pixel,
            self.origin.y + (row as f64 - MARGIN as f64 + 0.5) * pixel,
        )
    }

    /// The grids' cell `at` lies in, which may lie past them.
    fn grid_at(&self, at: Pos<Meters>) -> (usize, usize) {
        let along = |at: f64, origin: f64| {
            ((at - origin) / f64::from(self.pixel) + MARGIN as f64)
                .floor()
                .max(0.0) as usize
        };
        (along(at.x, self.origin.x), along(at.y, self.origin.y))
    }

    /// Where on the picture `at` lies, in its pixels.
    fn picture_at(&self, at: Pos<Meters>) -> Vec2 {
        let pixel = f64::from(self.pixel);
        Vec2::new(
            ((at.x - self.origin.x) / pixel) as f32,
            ((at.y - self.origin.y) / pixel) as f32,
        )
    }
}

/// Values over a window of the picture's grids, traced into the shapes and lines they make: the
/// window's first cell, how many cells it is across and down, and its values row by row.
struct Field {
    column: usize,
    row: usize,
    columns: usize,
    rows: usize,
    values: Vec<f32>,
}

impl Field {
    /// `value` of every cell of the grids.
    fn whole(value: impl Fn(usize) -> f32) -> Field {
        Field::over(0, GRID, value)
    }

    /// `value` of every cell of the square of the grids `side` cells along each way from cell
    /// `(first, first)`.
    fn over(first: usize, side: usize, value: impl Fn(usize) -> f32) -> Field {
        Field::window(first, first, side, side, value)
    }

    /// `value` of every cell of the grids as far as a blur `sigma` cells wide reaches from those
    /// `inside` holds for, and a cell past it; none where it holds for none.
    fn around(
        inside: impl Fn(usize) -> bool,
        sigma: f32,
        value: impl Fn(usize) -> f32,
    ) -> Option<Field> {
        let (mut low, mut high) = ((GRID, GRID), (0, 0));
        for row in 0..GRID {
            for column in 0..GRID {
                if inside(grid_index(column, row)) {
                    low = (low.0.min(column), low.1.min(row));
                    high = (high.0.max(column), high.1.max(row));
                }
            }
        }
        if low.0 > high.0 {
            return None;
        }
        let reach = blur_reach(sigma) + 1;
        let (column, row) = (low.0.saturating_sub(reach), low.1.saturating_sub(reach));
        let (last_column, last_row) = (
            (high.0 + reach).min(GRID - 1),
            (high.1 + reach).min(GRID - 1),
        );
        Some(Field::window(
            column,
            row,
            last_column - column + 1,
            last_row - row + 1,
            value,
        ))
    }

    fn window(
        column: usize,
        row: usize,
        columns: usize,
        rows: usize,
        value: impl Fn(usize) -> f32,
    ) -> Field {
        Field {
            column,
            row,
            columns,
            rows,
            values: (row..row + rows)
                .flat_map(|row| (column..column + columns).map(move |column| (column, row)))
                .map(|(column, row)| value(grid_index(column, row)))
                .collect(),
        }
    }

    fn blur(&mut self, sigma: f32) {
        blur_grid(&mut self.values, self.columns, self.rows, sigma);
    }

    /// The shapes where the values are at least `threshold`, in the grids' cells.
    fn traced(&self, threshold: f32) -> MultiPolygon<f64> {
        self.builder()
            .contours(&self.wide(), &[f64::from(threshold)])
            .ok()
            .and_then(|contours| contours.into_iter().next())
            .map_or_else(
                || MultiPolygon(Vec::new()),
                |contour| contour.into_inner().0,
            )
    }

    /// The lines along which the values cross each of `thresholds`, in the grids' cells.
    fn lines(&self, thresholds: &[f32]) -> Vec<MultiLineString<f64>> {
        let thresholds: Vec<f64> = thresholds.iter().map(|value| f64::from(*value)).collect();
        self.builder()
            .lines(&self.wide(), &thresholds)
            .map(|lines| lines.into_iter().map(|line| line.into_inner().0).collect())
            .unwrap_or_default()
    }

    /// The lines along which the values cross each of `thresholds`, which rise, in the grids'
    /// cells: each line in the pieces the blocks it runs through cut it into, a piece ending on
    /// the point the next begins on, which a line drawn thinner than a pixel shows nothing of. A
    /// trace reads every cell it is given once for each threshold, and of many thresholds few
    /// cross any one block: so each block is traced on its own, at the thresholds its values
    /// lie on both sides of.
    fn lines_in_pieces(&self, thresholds: &[f32]) -> Vec<MultiLineString<f64>> {
        let mut lines = vec![Vec::new(); thresholds.len()];
        for row in (0..self.rows.saturating_sub(1)).step_by(TRACED_BLOCK) {
            for column in (0..self.columns.saturating_sub(1)).step_by(TRACED_BLOCK) {
                let across = (TRACED_BLOCK + 1).min(self.columns - column);
                let down = (TRACED_BLOCK + 1).min(self.rows - row);
                let values: Vec<f64> = (row..row + down)
                    .flat_map(|row| {
                        let from = row * self.columns + column;
                        self.values[from..from + across].iter().copied()
                    })
                    .map(f64::from)
                    .collect();
                let (low, high) = values
                    .iter()
                    .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), value| {
                        (low.min(*value), high.max(*value))
                    });
                // A threshold is crossed between a value under it and one at or over it.
                let first = thresholds.partition_point(|threshold| f64::from(*threshold) <= low);
                let past = thresholds.partition_point(|threshold| f64::from(*threshold) <= high);
                let builder = ContourBuilder::new(across, down, true);
                let on_edge = |point: &Coord<f64>| {
                    point.x == 0.0
                        || point.y == 0.0
                        || point.x == across as f64
                        || point.y == down as f64
                };
                let origin = Coord {
                    x: (self.column + column) as f64,
                    y: (self.row + row) as f64,
                };
                for at in first..past {
                    let Ok(traced) = builder.lines(&values, &[f64::from(thresholds[at])]) else {
                        continue;
                    };
                    let rings = traced.into_iter().flat_map(|line| line.into_inner().0.0);
                    lines[at].extend(
                        rings
                            .flat_map(|ring| pieces_off(ring.0, on_edge))
                            .map(|piece| piece.into_iter().map(|point| point + origin).collect()),
                    );
                }
            }
        }
        lines.into_iter().map(MultiLineString).collect()
    }

    fn builder(&self) -> ContourBuilder {
        ContourBuilder::new(self.columns, self.rows, true)
            .x_origin(self.column as f64)
            .y_origin(self.row as f64)
    }

    fn wide(&self) -> Vec<f64> {
        self.values.iter().map(|value| f64::from(*value)).collect()
    }
}

/// The stretches of `ring`, which ends on the point it begins on, between the points `cut` holds
/// for: the ring whole where it holds for none.
fn pieces_off(ring: Vec<Coord<f64>>, cut: impl Fn(&Coord<f64>) -> bool) -> Vec<Vec<Coord<f64>>> {
    let Some(first) = ring.iter().position(&cut) else {
        return vec![ring];
    };
    let round = &ring[..ring.len() - 1];
    let mut pieces = Vec::new();
    let mut piece = Vec::new();
    for point in round[first..].iter().chain(&round[..first]) {
        if !cut(point) {
            piece.push(*point);
            continue;
        }
        let ended = std::mem::take(&mut piece);
        if ended.len() > 1 {
            pieces.push(ended);
        }
    }
    if piece.len() > 1 {
        pieces.push(piece);
    }
    pieces
}

/// How many cells a side the blocks a field's lines are traced in are.
const TRACED_BLOCK: usize = 32;

/// The grids of an area's ground the survey draws from.
struct SurveyGround {
    heights: Heightfield,
    paint: PaintMap,
    warmth: WarmthMap,
    made: MadeTerrains,
    liquid: LiquidSurface,
    liquids: LiquidMap,
}

impl SurveyGround {
    fn laid(&self) -> LaidGround<'_> {
        LaidGround {
            paint: &self.paint,
            heights: &self.heights,
            warmth: &self.warmth,
            liquid: &self.liquid,
            made: &self.made,
        }
    }

    /// The paths of the files every grid's tiles are read from.
    fn stored_paths(&self) -> Vec<&str> {
        let mut paths = stored_paths_of(&self.heights);
        paths.extend(stored_paths_of(&self.paint));
        paths.extend(stored_paths_of(&self.warmth));
        paths.extend(stored_paths_of(&self.liquid));
        paths.extend(stored_paths_of(&self.liquids));
        paths
    }

    /// The files of the tile at `key` of every grid: the hash `hashes` holds of the file a tile
    /// still holds its values as, else of the file it would be written as, so the files and the
    /// same values made in memory hash alike.
    fn files_of(&self, key: TileKey, hashes: &HashMap<String, blake3::Hash>) -> blake3::Hash {
        let mut files = blake3::Hasher::new();
        for hash in [
            file_of(&self.heights, key, hashes),
            file_of(&self.paint, key, hashes),
            file_of(&self.warmth, key, hashes),
            file_of(&self.liquid, key, hashes),
            file_of(&self.liquids, key, hashes),
        ] {
            files.update(hash.as_bytes());
        }
        files.finalize()
    }
}

/// The ground under every cell of a picture's grids: its height, its terrain, how deep the liquid
/// stands over it (how far under the liquid's level it lies where it is dry beside the liquid,
/// `DRY` further off) and which liquid lies there.
struct Grids {
    heights: Vec<f32>,
    terrains: Vec<u8>,
    depths: Vec<f32>,
    liquids: Vec<u8>,
}

impl Grids {
    /// The cells of each terrain, by its slot, in order.
    fn cells_of_terrains(&self) -> Vec<Vec<usize>> {
        let mut cells: Vec<Vec<usize>> = Vec::new();
        for (at, &slot) in self.terrains.iter().enumerate() {
            let slot = usize::from(slot);
            if cells.len() <= slot {
                cells.resize_with(slot + 1, Vec::new);
            }
            cells[slot].push(at);
        }
        cells
    }

    /// The grids of `canvas`, read from the values of `level` of `ground`.
    fn sample(
        canvas: &Canvas,
        (ground, off): (&SurveyGround, &OffFrame),
        level: u8,
    ) -> Result<Grids, ContentProblem> {
        let first = canvas.ground_at(0, 0);
        let last = canvas.ground_at(GRID - 1, GRID - 1);
        let heights = Block::of(ground.heights.whole(off), level, first, last, true);
        let surface = Block::of(ground.liquid.whole(off), level, first, last, true);
        let paint = Block::read(level, first, last, false, |first, columns, rows| {
            ground
                .laid()
                .whole(off)
                .block_at(level, first, columns, rows)
        });
        let liquids = Block::of(ground.liquids.whole(off), level, first, last, false);
        let cells = GRID * GRID;
        let mut grids = Grids {
            heights: Vec::with_capacity(cells),
            terrains: Vec::with_capacity(cells),
            depths: Vec::with_capacity(cells),
            liquids: Vec::with_capacity(cells),
        };
        let mut levels: Vec<Option<f32>> = Vec::with_capacity(cells);
        for row in 0..GRID {
            for column in 0..GRID {
                let at = canvas.ground_at(column, row);
                let height = heights.between(at, |value| value.millimeters() as f64);
                grids.heights.push((height / 1000.0) as f32);
                let nearest = heights.nearest(at);
                let liquid = surface.nearest(at);
                let wet = liquid
                    .height()
                    .is_some_and(|level| level > nearest.meters());
                levels.push(wet.then(|| {
                    (surface.between(at, |value| value.millimeters() as f64) / 1000.0) as f32
                }));
                grids.terrains.push(paint.nearest(at));
                grids.liquids.push(liquids.nearest(at));
            }
        }
        for _ in 0..LEVEL_RUNS_ON {
            let reached = levels.clone();
            for (at, level) in levels.iter_mut().enumerate() {
                if level.is_some() {
                    continue;
                }
                *level = around(at)
                    .filter_map(|there| reached[there])
                    .reduce(f32::max);
            }
        }
        grids.depths = levels
            .iter()
            .zip(&grids.heights)
            .map(|(level, height)| {
                level.map_or(DRY.0 as f32, |level| (level - height).max(DRY.0 as f32))
            })
            .collect();
        Ok(grids)
    }
}

/// The values of one level of a grid over the ground a picture is drawn from.
struct Block<T> {
    /// Where the first value lies, as samples lie, or the corner of the first pixel.
    first: Pos<Meters>,
    spacing: f64,
    columns: u32,
    values: Vec<T>,
}

impl<T: Value> Block<T> {
    /// The values of `level` of `ground` from `from` to `to`, as samples where `sampled` says so,
    /// else as pixels.
    fn of(
        ground: GroundReads<'_, T>,
        level: u8,
        from: Pos<Meters>,
        to: Pos<Meters>,
        sampled: bool,
    ) -> Block<T> {
        Block::read(level, from, to, sampled, |first, columns, rows| {
            ground.block_kept(level, first, columns, rows)
        })
    }

    /// The values `read` gives of `level` from `from` to `to`, as samples where `sampled` says
    /// so, else as pixels: `read` is handed the first value, and how many columns and rows.
    fn read(
        level: u8,
        from: Pos<Meters>,
        to: Pos<Meters>,
        sampled: bool,
        read: impl FnOnce((i64, i64), u32, u32) -> Vec<T>,
    ) -> Block<T> {
        let spacing = TileKey::spacing(level).0;
        let index = |at: f64, origin: f64| ((at - origin) / spacing).floor() as i64;
        let first = (
            index(from.x, GROUND_ORIGIN.x),
            index(from.y, GROUND_ORIGIN.y),
        );
        let last = (
            index(to.x, GROUND_ORIGIN.x) + 2,
            index(to.y, GROUND_ORIGIN.y) + 2,
        );
        let (columns, rows) = ((last.0 - first.0 + 1) as u32, (last.1 - first.1 + 1) as u32);
        let middle = if sampled { 0.0 } else { 0.5 };
        Block {
            first: Pos::new(
                GROUND_ORIGIN.x + (first.0 as f64 + middle) * spacing,
                GROUND_ORIGIN.y + (first.1 as f64 + middle) * spacing,
            ),
            spacing,
            columns,
            values: read(first, columns, rows),
        }
    }

    fn at(&self, column: i64, row: i64) -> T {
        let rows = self.values.len() as i64 / i64::from(self.columns);
        let column = column.clamp(0, i64::from(self.columns) - 1);
        let row = row.clamp(0, rows - 1);
        self.values[(row * i64::from(self.columns) + column) as usize]
    }

    /// The value nearest `at`.
    fn nearest(&self, at: Pos<Meters>) -> T {
        self.at(
            ((at.x - self.first.x) / self.spacing).round() as i64,
            ((at.y - self.first.y) / self.spacing).round() as i64,
        )
    }

    /// The value at `at` between the four around it, each as `amount` has it.
    fn between(&self, at: Pos<Meters>, amount: impl Fn(T) -> f64) -> f64 {
        let x = (at.x - self.first.x) / self.spacing;
        let y = (at.y - self.first.y) / self.spacing;
        let (column, row) = (x.floor(), y.floor());
        let (u, v) = (x - column, y - row);
        let (column, row) = (column as i64, row as i64);
        let value = |column: i64, row: i64| amount(self.at(column, row));
        let upper = value(column, row) * (1.0 - u) + value(column + 1, row) * u;
        let lower = value(column, row + 1) * (1.0 - u) + value(column + 1, row + 1) * u;
        upper * (1.0 - v) + lower * v
    }
}

/// How a liquid is tinted on the maps: a band for each of `LIQUID_BANDS` deeper, and its shore line.
#[derive(Clone, Copy, Debug)]
struct LiquidTint {
    bands: [[u8; 3]; 4],
    shore: [u8; 3],
}

impl LiquidTint {
    /// The tints of a liquid with its own hue, as light as a map shows shallows and growing
    /// darker and richer with the depth.
    fn of(def: &LiquidDef) -> LiquidTint {
        let [r, g, b] = def.color.0;
        let depths = Oklcha::from(Srgba::rgb_u8(r, g, b));
        let tint = |(lightness, chroma): (f32, f32)| {
            srgb_of(LinearRgba::from(Oklcha::new(
                lightness,
                depths.chroma * chroma,
                depths.hue,
                1.0,
            )))
        };
        LiquidTint {
            bands: LIQUID_TINTS.map(tint),
            shore: tint(SHORE_TINT),
        }
    }
}

/// The fill of `def`'s ground: its colour lightened toward the paper.
fn terrain_fill(def: &TerrainDef) -> [u8; 3] {
    let [r, g, b, _] = def.color.0.to_be_bytes();
    mixed([r, g, b], PAPER, TERRAIN_PAPER)
}

/// How far `prop`'s model reaches over the ground from where it stands, at its size, past it as
/// far as its shaders draw.
fn reach_of(content: &Content, prop: PropId) -> f32 {
    let def: &PropDef = prop.get(content);
    let overhang = def
        .materials
        .values()
        .map(|material| material.get(content).reach(content).0 as f32)
        .fold(0.0, f32::max);
    let model = def.info(content).map(|info| {
        let (low, high) = (info.bounds.min, info.bounds.max);
        [low.x, high.x]
            .into_iter()
            .flat_map(|x| [low.z, high.z].map(|z| Vec2::new(x, z).length()))
            .fold(0.0, f32::max)
    });
    let footprint = def.footprint.reach().map(|reach| reach.0 as f32);
    model.or(footprint).unwrap_or(0.0) + overhang
}

/// Sorts the props into the kinds their stands are coloured by, by their colours from above, and
/// the fill of each kind: as many kinds as `STAND_GROUPS` at the most, each the mean colour of
/// its props, each weighed by the ground one of it covers. How many of each the area stands
/// counts for nothing, so standing one more changes no square but those it stands in.
fn group(shapes: &mut [Option<PropShape>]) -> Vec<[u8; 3]> {
    let colors: Vec<(bevy::math::Vec3, f32, usize)> = shapes
        .iter()
        .enumerate()
        .filter_map(|(index, shape)| {
            let shape = shape.as_ref()?;
            let [r, g, b] = shape.fill;
            Some((
                bevy::math::Vec3::new(f32::from(r), f32::from(g), f32::from(b)),
                shape.area,
                index,
            ))
        })
        .collect();
    let Some(heaviest) = colors
        .iter()
        .max_by(|(_, one, _), (_, other, _)| one.total_cmp(other))
    else {
        return vec![PAPER];
    };
    let mut middles = vec![heaviest.0];
    while middles.len() < STAND_GROUPS.min(colors.len()) {
        let farthest = colors
            .iter()
            .map(|(color, _, _)| {
                let near = middles
                    .iter()
                    .map(|middle| middle.distance(*color))
                    .fold(f32::INFINITY, f32::min);
                (*color, near)
            })
            .max_by(|(_, one), (_, other)| one.total_cmp(other))
            .expect("a colour");
        if farthest.1 <= 0.0 {
            break;
        }
        middles.push(farthest.0);
    }
    let nearest = |middles: &[bevy::math::Vec3], color: bevy::math::Vec3| {
        middles
            .iter()
            .enumerate()
            .min_by(|(_, one), (_, other)| one.distance(color).total_cmp(&other.distance(color)))
            .map_or(0, |(group, _)| group)
    };
    for _ in 0..GROUPING_ROUNDS {
        let mut sums = vec![(bevy::math::Vec3::ZERO, 0.0); middles.len()];
        for (color, weight, _) in &colors {
            let group = nearest(&middles, *color);
            sums[group].0 += *color * weight.max(f32::EPSILON);
            sums[group].1 += weight.max(f32::EPSILON);
        }
        for (middle, (sum, weight)) in middles.iter_mut().zip(sums) {
            if weight > 0.0 {
                *middle = sum / weight;
            }
        }
    }
    for (color, _, index) in &colors {
        if let Some(shape) = &mut shapes[*index] {
            shape.group = nearest(&middles, *color);
        }
    }
    middles
        .iter()
        .map(|middle| {
            let color = [middle.x, middle.y, middle.z].map(|channel| channel.round() as u8);
            mixed(color, PAPER, STAND_PAPER)
        })
        .collect()
}

/// Shades `picture` by the slope of `heights` under the light from the north-west, as a survey
/// map's relief is: darker on the slopes facing away, lighter on those facing it, flat ground as
/// it is. The relief is drawn steeper the more ground a pixel spans, so hills still read when a
/// map is zoomed out.
fn shade_relief(picture: &mut Pixmap, canvas: &Canvas, heights: &[f32]) {
    let sharpest = 1.0 / SAMPLES_PER_METER as f32;
    let zoomed_out = ((canvas.pixel / sharpest).log2() / RELIEF_LEVELS).clamp(0.0, 1.0);
    let steepened = RELIEF_STEEPENED.0 + (RELIEF_STEEPENED.1 - RELIEF_STEEPENED.0) * zoomed_out;
    let (azimuth, altitude) = (LIGHT_AZIMUTH.to_radians(), LIGHT_ALTITUDE.to_radians());
    let data = picture.data_mut();
    for row in 0..MAP_PICTURE_PIXELS as usize {
        for column in 0..MAP_PICTURE_PIXELS as usize {
            let (x, y) = (column + MARGIN, row + MARGIN);
            let east = (heights[grid_index(x + 1, y)] - heights[grid_index(x - 1, y)])
                / (2.0 * canvas.pixel)
                * steepened;
            let south = (heights[grid_index(x, y + 1)] - heights[grid_index(x, y - 1)])
                / (2.0 * canvas.pixel)
                * steepened;
            let slope = east.hypot(south).atan();
            let aspect = (-east).atan2(south);
            let lit = (altitude.sin() * slope.cos()
                + altitude.cos() * slope.sin() * (azimuth - aspect).cos())
            .clamp(0.0, 1.0);
            let dark = ((RELIEF_DARK_FROM - lit) * RELIEF_DARK_RISE).clamp(0.0, 1.0) * RELIEF_DARK;
            let light =
                ((lit - RELIEF_LIGHT_FROM) * RELIEF_LIGHT_RISE).clamp(0.0, 1.0) * RELIEF_LIGHT;
            let (tone, share) = if dark > light {
                (SHADE, dark)
            } else {
                (LIGHT, light)
            };
            let at = (row * MAP_PICTURE_PIXELS as usize + column) * 4;
            for (channel, tone) in data[at..at + 3].iter_mut().zip(tone) {
                *channel =
                    (f32::from(*channel) * (1.0 - share) + f32::from(tone) * share).round() as u8;
            }
        }
    }
}

/// The contour lines of `heights`, as far apart as the picture's scale reads them, every fifth
/// one bolder.
fn trace_contours(picture: &mut Pixmap, canvas: &Canvas, heights: &[f32]) {
    let interval = CONTOUR_INTERVALS
        .iter()
        .copied()
        .find(|interval| *interval >= canvas.pixel * CONTOUR_PIXELS)
        .unwrap_or(CONTOUR_INTERVALS[CONTOUR_INTERVALS.len() - 1]);
    let heights = Field::over(
        MARGIN - CONTOUR_MARGIN,
        MAP_PICTURE_PIXELS as usize + 2 * CONTOUR_MARGIN,
        |at| heights[at],
    );
    let (low, high) = heights
        .values
        .iter()
        .fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), height| {
            (low.min(*height), high.max(*height))
        });
    let steps: Vec<i64> =
        ((low / interval).ceil() as i64..=(high / interval).floor() as i64).collect();
    let thresholds: Vec<f32> = steps.iter().map(|step| *step as f32 * interval).collect();
    for (step, line) in steps.iter().zip(heights.lines_in_pieces(&thresholds)) {
        let (width, alpha) = if step.rem_euclid(CONTOUR_MAJOR) == 0 {
            CONTOUR_MAJOR_LINE
        } else {
            CONTOUR_MINOR_LINE
        };
        stroke(picture, &line, CONTOUR, alpha, width);
    }
}

fn fill(picture: &mut Pixmap, shapes: &MultiPolygon<f64>, color: [u8; 3]) {
    let mut path = PathBuilder::new();
    for polygon in &shapes.0 {
        for ring in std::iter::once(polygon.exterior()).chain(polygon.interiors()) {
            ring_onto(&mut path, &ring.0, true);
        }
    }
    let Some(path) = path.finish() else {
        return;
    };
    let [r, g, b] = color;
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(r, g, b, u8::MAX);
    picture.fill_path(
        &path,
        &paint,
        FillRule::EvenOdd,
        Transform::identity(),
        None,
    );
}

fn stroke(
    picture: &mut Pixmap,
    lines: &MultiLineString<f64>,
    color: [u8; 3],
    alpha: u8,
    width: f32,
) {
    let mut path = PathBuilder::new();
    for line in &lines.0 {
        ring_onto(&mut path, &line.0, false);
    }
    let Some(path): Option<Path> = path.finish() else {
        return;
    };
    let [r, g, b] = color;
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color_rgba8(r, g, b, alpha);
    let stroke = Stroke {
        width,
        ..Stroke::default()
    };
    picture.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

/// Adds `corners`, traced over the picture's grids, to `path` in the picture's pixels.
fn ring_onto(path: &mut PathBuilder, corners: &[Coord<f64>], closed: bool) {
    let mut corners = corners
        .iter()
        .map(|at| (at.x as f32 - MARGIN as f32, at.y as f32 - MARGIN as f32));
    let Some((x, y)) = corners.next() else {
        return;
    };
    path.move_to(x, y);
    for (x, y) in corners {
        path.line_to(x, y);
    }
    if closed {
        path.close();
    }
}

/// `values`, `columns` × `rows` cells, blurred as by a gaussian `sigma` cells wide, the cells
/// past the edges as those at them.
fn blur_grid(values: &mut [f32], columns: usize, rows: usize, sigma: f32) {
    let reach = blur_reach(sigma) as isize;
    let weights: Vec<f32> = (-reach..=reach)
        .map(|offset| (-(offset * offset) as f32 / (2.0 * sigma * sigma)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    let weights: Vec<f32> = weights.iter().map(|weight| weight / total).collect();
    let mut passed = vec![0.0; values.len()];
    for (line, blurred) in values
        .chunks_exact(columns)
        .zip(passed.chunks_exact_mut(columns))
    {
        for (index, &weight) in weights.iter().enumerate() {
            let shift = index as isize - reach;
            let length = columns as isize;
            let first = (-shift).clamp(0, length) as usize;
            let past = (length - shift).clamp(0, length) as usize;
            let (before, rest) = blurred.split_at_mut(first);
            let (within, after) = rest.split_at_mut(past - first);
            before.iter_mut().for_each(|cell| *cell += weight * line[0]);
            let from = (first as isize + shift) as usize;
            for (cell, value) in within.iter_mut().zip(&line[from..]) {
                *cell += weight * value;
            }
            after
                .iter_mut()
                .for_each(|cell| *cell += weight * line[columns - 1]);
        }
    }
    values.fill(0.0);
    for (row, blurred) in values.chunks_exact_mut(columns).enumerate() {
        for (index, &weight) in weights.iter().enumerate() {
            let along =
                (row as isize + index as isize - reach).clamp(0, rows as isize - 1) as usize;
            let line = &passed[along * columns..(along + 1) * columns];
            for (cell, value) in blurred.iter_mut().zip(line) {
                *cell += weight * value;
            }
        }
    }
}

/// How many cells a blur `sigma` cells wide reaches each way.
fn blur_reach(sigma: f32) -> usize {
    (3.0 * sigma).ceil() as usize
}

/// The cells beside the grids' cell `at`, each way and across.
fn around(at: usize) -> impl Iterator<Item = usize> {
    let (column, row) = ((at % GRID) as isize, (at / GRID) as isize);
    (-1..=1)
        .flat_map(move |down| (-1..=1).map(move |across| (column + across, row + down)))
        .filter(move |&(there_column, there_row)| {
            (there_column, there_row) != (column, row)
                && there_column >= 0
                && there_row >= 0
                && (there_column as usize) < GRID
                && (there_row as usize) < GRID
        })
        .map(|(column, row)| grid_index(column as usize, row as usize))
}

fn grid_index(column: usize, row: usize) -> usize {
    row * GRID + column
}

/// The ground a picture of `rect` is drawn from: as far past it as its grids reach.
fn reached(rect: Rect<Meters>) -> Rect<Meters> {
    let margin = MARGIN as f64 * rect.width() / f64::from(MAP_PICTURE_PIXELS);
    rect.inflate(margin, margin)
}

/// `widths`, the widest drawn on the sharpest pictures and the thinnest on the coarsest, as wide
/// as a picture of pixels spanning `pixel` draws it.
fn by_scale(pixel: f32, (sharpest, coarsest): (f32, f32)) -> f32 {
    let sharpest_pixel = 1.0 / SAMPLES_PER_METER as f32;
    let zoomed_out = ((pixel / sharpest_pixel).log2() / RELIEF_LEVELS).clamp(0.0, 1.0);
    sharpest + (coarsest - sharpest) * zoomed_out
}

/// The level of the ground a picture of `rect` is drawn from: the coarsest whose values lie no
/// farther apart than the picture's pixels.
fn level_drawn(size: GroundSize, rect: Rect<Meters>) -> u8 {
    let pixel = rect.width() / f64::from(MAP_PICTURE_PIXELS);
    (0..size.top())
        .take_while(|&level| TileKey::spacing(level + 1).0 <= pixel)
        .count() as u8
}

/// The tiles of the ground a picture of `rect` is drawn from: those of the level it is drawn
/// from that its grids reach, and every tile above them that they are made from.
fn ground_drawn(size: GroundSize, rect: Rect<Meters>) -> BTreeSet<TileKey> {
    let mut keys: BTreeSet<TileKey> = size
        .keys_within(level_drawn(size, rect), reached(rect))
        .collect();
    let mut level: Vec<TileKey> = keys.iter().copied().collect();
    while level.first().is_some_and(|key| key.level < size.top()) {
        level = level
            .iter()
            .map(|key| key.parent())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        keys.extend(level.iter().copied());
    }
    keys
}

/// The files of `grid`'s tiles.
fn stored_paths_of<T: Value>(grid: &GroundGrid<T>) -> Vec<&str> {
    grid.sources()
        .into_iter()
        .filter_map(|key| grid.stored_at(key))
        .collect()
}

/// The hash of the file `grid`'s tile at `key` is read from, `hashes` holding those of its files,
/// else of the file it would be written as; nothing's where nothing says anything of it.
fn file_of<T: Value>(
    grid: &GroundGrid<T>,
    key: TileKey,
    hashes: &HashMap<String, blake3::Hash>,
) -> blake3::Hash {
    if let Some(hash) = grid.stored_at(key).and_then(|path| hashes.get(path)) {
        return *hash;
    }
    let encoded = grid.encode_tile(key).ok().flatten();
    blake3::hash(encoded.as_deref().unwrap_or_default())
}

fn srgb_of(color: LinearRgba) -> [u8; 3] {
    let [r, g, b, _] = Srgba::from(color).to_u8_array();
    [r, g, b]
}

/// `color` taken `share` of the way to `toward`.
fn mixed(color: [u8; 3], toward: [u8; 3], share: f32) -> [u8; 3] {
    let mut out = color;
    for (channel, toward) in out.iter_mut().zip(toward) {
        *channel = (f32::from(*channel) * (1.0 - share) + f32::from(toward) * share).round() as u8;
    }
    out
}

/// The style the maps are drawn in, part of every picture's key: a change to how they are drawn
/// changes it, so every picture a player's machine kept is drawn again.
const SURVEY_STYLE: u32 = 2;
/// How many pixels the picture's grids reach past it each way: past everything that a pixel's
/// look is worked out from, so the pictures of neighbouring squares meet without a seam. A stand
/// reaches furthest: its gathering, its closing both ways and its smoothing.
const MARGIN: usize = 24;
/// How many cells the picture's grids are across, and down.
const GRID: usize = MAP_PICTURE_PIXELS as usize + 2 * MARGIN;
/// How far apart the cells the props are found by lie.
const PROP_CELL: Meters = Meters(32.0);

/// The colour of the paper the maps are drawn on, which their fills are lightened toward.
const PAPER: [u8; 3] = [246, 242, 228];
/// The colour outlines are drawn in.
const INK: [u8; 3] = [40, 35, 30];
/// The fill of a kind drawn by its footprint while its plan from above comes: halfway from the
/// paper to the ink, telling nothing of its colour.
const FOOTPRINT_FILL: [u8; 3] = [143, 138, 129];
/// How much of the way toward the paper a terrain's fill is lightened.
const TERRAIN_PAPER: f32 = 0.3;
/// How widely a terrain's shape is smoothed, in pixels.
const TERRAIN_SMOOTHING: f32 = 1.2;

/// The way the relief is lit from, clockwise from the north, and how high, in degrees.
const LIGHT_AZIMUTH: f32 = 315.0;
const LIGHT_ALTITUDE: f32 = 40.0;
/// How much steeper the relief is shaded than it stands, on the sharpest pictures and on those
/// `RELIEF_LEVELS` levels coarser and beyond.
const RELIEF_STEEPENED: (f32, f32) = (1.2, 2.5);
const RELIEF_LEVELS: f32 = 5.0;
/// The tone a slope facing away from the light is shaded toward, from how little light it takes,
/// how fast it darkens and how dark at the most; and the same for a slope facing the light.
const SHADE: [u8; 3] = [70, 80, 110];
const RELIEF_DARK_FROM: f32 = 0.75;
const RELIEF_DARK_RISE: f32 = 1.3;
const RELIEF_DARK: f32 = 0.55;
const LIGHT: [u8; 3] = [255, 245, 215];
const RELIEF_LIGHT_FROM: f32 = 0.85;
const RELIEF_LIGHT_RISE: f32 = 3.0;
const RELIEF_LIGHT: f32 = 0.3;

/// The colour contour lines are drawn in.
const CONTOUR: [u8; 3] = [153, 102, 61];
/// The heights apart contour lines may be drawn, in metres: the first at least as many pixels
/// apart on a slope of one in one as `CONTOUR_PIXELS`.
const CONTOUR_INTERVALS: [f32; 10] = [1.0, 2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0];
const CONTOUR_PIXELS: f32 = 4.0;
/// How many cells past the picture its contour lines are traced, for their ends to reach its edge.
const CONTOUR_MARGIN: usize = 2;
/// Every how many contour lines one is drawn bolder, and how wide and opaque each kind is.
const CONTOUR_MAJOR: i64 = 5;
const CONTOUR_MAJOR_LINE: (f32, u8) = (0.9, 225);
const CONTOUR_MINOR_LINE: (f32, u8) = (0.35, 140);

/// How far under the liquid's level dry ground beside the liquid is taken to lie at the most, and
/// how many cells past the liquid its level is carried over the ground, so the shore line runs
/// where the ground rises out of the liquid rather than between the cells.
const DRY: Meters = Meters(-5.0);
const LEVEL_RUNS_ON: usize = 2;
/// How widely a liquid's depths are smoothed, in pixels.
const LIQUID_SMOOTHING: f32 = 0.8;
/// The depths each band of a liquid's tint begins at.
const LIQUID_BANDS: [Meters; 4] = [Meters(0.0), Meters(2.0), Meters(5.0), Meters(10.0)];
/// Each band's lightness, and its share of the liquid's own chroma, in Oklch.
const LIQUID_TINTS: [(f32, f32); 4] = [(0.86, 0.6), (0.8, 0.75), (0.73, 0.9), (0.66, 1.0)];
const SHORE_TINT: (f32, f32) = (0.46, 1.2);
/// How wide the shore line is on the sharpest pictures and the coarsest.
const SHORE_WIDTH: (f32, f32) = (1.4, 0.9);

/// How wide a prop must show, in pixels, to be drawn as its outline rather than gathered into a
/// stand; and how wide a canopy must, a prop keeping anyone off less of the ground under its plan
/// than `CANOPY_KEPT`.
const OUTLINE_PIXELS: f32 = 1.5;
const CANOPY_OUTLINE_PIXELS: f32 = 6.0;
const CANOPY_KEPT: f32 = 0.25;
/// How wide a prop's outline is drawn, as a share of how wide the prop shows, at the least and
/// the most, in pixels.
const OUTLINE_SHARE: f32 = 1.0 / 12.0;
/// How wide a prop must show, in pixels, for its outline to be drawn in its own shape rather than
/// as a disc as large as its plan, which looks the same until then.
const SHAPED_PIXELS: f32 = 6.0;
const OUTLINE_THINNEST: f32 = 0.3;
const OUTLINE_WIDEST: f32 = 1.0;
/// How widely the plan from above is smoothed before its outline is traced, in its texels, how
/// far the outline may stray from it as a share of the plan's reach, and the least part of the
/// plan's square a piece of it must cover to be kept.
const PLAN_SMOOTHING: f32 = 0.8;
const PLAN_SIMPLIFYING: f64 = 0.02;
const LEAST_PLAN_PART: f64 = 0.002;

/// How many kinds of stand there are at the most, and how many rounds sort the props into them.
const STAND_GROUPS: usize = 5;
const GROUPING_ROUNDS: usize = 8;
/// How many times the share under which a stand's sites grow props large enough to outline is
/// halved in on.
const OUTLINED_SHARE_STEPS: usize = 24;
/// How many pixels apart a stand's thickness is read, blended between: well under the width its
/// cover is gathered over, so the stands drawn are the same.
const THICK_LATTICE: usize = 3;
/// How widely the ground props too small to outline cover is gathered, in pixels, how much of
/// it they must cover there to make a stand, and how widely a stand's edge is smoothed.
const STAND_GATHERING: f32 = 2.5;
const STAND_COVER: f32 = 0.18;
/// How wide a gap between stands is closed, in metres and at the most in pixels, and how a
/// closing is drawn: the stands grown by blurring them `CLOSING_SIGMAS` times less widely and
/// keeping what the blur reaches with more than `CLOSING_EDGE` of a stand, then shrunk back alike.
const STAND_CLOSING: Meters = Meters(24.0);
const STAND_CLOSING_PIXELS: f32 = 4.0;
const CLOSING_SIGMAS: f32 = 2.0;
const CLOSING_EDGE: f32 = 0.02;
const STAND_SMOOTHING: f32 = 1.0;
/// How much of the way toward the paper a stand's fill is lightened, and its edge.
const STAND_PAPER: f32 = 0.1;
const STAND_EDGE: [u8; 3] = [60, 70, 40];
const STAND_EDGE_WIDTH: f32 = 0.4;
