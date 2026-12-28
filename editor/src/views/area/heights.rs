//! Starting an area's ground from a heightmap: a greyscale picture whose pixels are heights,
//! black the lowest and white the highest, read once and written as the finest tiles of the
//! ground.

use std::path::Path;
use std::sync::Arc;

use engine::core::content::{Bundle, Content, ContentFile, FolderReader};
use engine::core::ground::{
    self, GroundHeight, GroundSize, Level, LiquidLevel, SAMPLES_PER_METER, TILE_PIXELS, TileKey,
};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{CellPos, Degrees, GROUND_ORIGIN, GridSize, GroundCell, Meters};
use engine::core::work::OffFrame;
use engine::systems::area::{self, AreaDef, AreaModule, AreaReads};
use image::{DynamicImage, ImageFormat};
use rayon::prelude::*;

use super::{nodes, placement, shapes};
use crate::app::Editor;
use crate::doc::SceneChanges;
use crate::names::title_of_file;
use crate::project::ContentEdit;

/// The most heights a picture holds before its slopes show as steps.
const FEW_HEIGHTS: usize = 256;
/// The share of too steep ground past which a designer is told of it.
const STEEP_SHARE: f64 = 0.25;
/// The most cells across and down the picture its slopes are asked at.
const STEEP_CELLS: f64 = 1024.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MetresPerPixel(pub f64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeightSettings {
    pub metres_per_pixel: MetresPerPixel,
    /// The height black stands for.
    pub black: Meters,
    /// The height white stands for.
    pub white: Meters,
    /// Where the first pixel lies. An empty area takes the picture's size instead.
    pub at: Pos<Meters>,
    pub use_it_anyway: bool,
    pub move_water: bool,
}

impl Default for HeightSettings {
    fn default() -> HeightSettings {
        HeightSettings {
            metres_per_pixel: MetresPerPixel(0.5),
            black: Meters(0.0),
            white: Meters(50.0),
            at: GROUND_ORIGIN,
            use_it_anyway: false,
            move_water: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleDepth {
    Eight,
    Sixteen,
}

impl SampleDepth {
    pub fn bits(self) -> u8 {
        match self {
            SampleDepth::Eight => 8,
            SampleDepth::Sixteen => 16,
        }
    }
}

/// A heightmap's raw samples, its gamma and colour profile ignored.
#[derive(Clone, Debug)]
pub struct HeightPicture {
    name: String,
    width: u32,
    height: u32,
    depth: SampleDepth,
    /// Row by row from the top left, black 0 and white [`u16::MAX`] at either depth.
    values: Arc<[u16]>,
    /// How many different values it holds, and the lowest and the highest of them.
    heights: usize,
    reaches: (u16, u16),
}

impl HeightPicture {
    pub fn name(&self) -> &str {
        &self.name
    }

    /// How many pixels it is across and down.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// How many different heights it holds.
    pub fn heights(&self) -> usize {
        self.heights
    }

    pub fn depth(&self) -> SampleDepth {
        self.depth
    }

    /// How light it is at a pixel, black 0.
    pub fn light_at(&self, column: u32, row: u32) -> u8 {
        (self.values[(row * self.width + column) as usize] >> 8) as u8
    }

    /// The picture `bytes` of the file at `file` hold, where it can be a heightmap.
    pub fn read(file: &Path, bytes: &[u8]) -> Result<HeightPicture, HeightNote> {
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let decoded =
            image::load_from_memory_with_format(bytes, ImageFormat::Png).map_err(|error| {
                HeightNote::Unreadable {
                    name: name.clone(),
                    why: error.to_string(),
                }
            })?;
        let (width, height) = (decoded.width(), decoded.height());
        let tile_of_heights = matches!(decoded, DynamicImage::ImageLumaA16(_))
            && (width, height) == (TILE_PIXELS + 1, TILE_PIXELS + 1);
        if tile_of_heights || is_part_of_ground(file) {
            return Err(HeightNote::OwnTile { name });
        }
        // Widening 8 bits by 257 takes black to black and white to white.
        let widened = |value: u8| u16::from(value) * 257;
        let (depth, values, solid): (_, Vec<u16>, _) = match decoded {
            DynamicImage::ImageLuma8(grey) => (
                SampleDepth::Eight,
                grey.pixels().map(|pixel| widened(pixel.0[0])).collect(),
                true,
            ),
            DynamicImage::ImageLumaA8(grey) => (
                SampleDepth::Eight,
                grey.pixels().map(|pixel| widened(pixel.0[0])).collect(),
                grey.pixels().all(|pixel| pixel.0[1] == u8::MAX),
            ),
            DynamicImage::ImageLuma16(grey) => (SampleDepth::Sixteen, grey.into_raw(), true),
            DynamicImage::ImageLumaA16(grey) => (
                SampleDepth::Sixteen,
                grey.pixels().map(|pixel| pixel.0[0]).collect(),
                grey.pixels().all(|pixel| pixel.0[1] == u16::MAX),
            ),
            _ => return Err(HeightNote::Colour { name }),
        };
        if !solid {
            return Err(HeightNote::SeeThrough { name });
        }
        let mut held = vec![false; usize::from(u16::MAX) + 1];
        for &value in &values {
            held[usize::from(value)] = true;
        }
        let lowest = held.iter().position(|&held| held).unwrap_or(0);
        let highest = held.iter().rposition(|&held| held).unwrap_or(0);
        let heights = held.into_iter().filter(|&held| held).count();
        if heights == 1 {
            return Err(HeightNote::Flat { name });
        }
        if width < 2 || height < 2 {
            return Err(HeightNote::Line { name });
        }
        Ok(HeightPicture {
            name,
            width,
            height,
            depth,
            values: values.into(),
            heights,
            reaches: (lowest as u16, highest as u16),
        })
    }

    /// The share of the way from black to white at `(u, v)` pixels from the first, the nearest
    /// pixel's past every edge: by Catmull-Rom where `smooth`, else straight between the four
    /// round it.
    fn share_at(&self, u: f64, v: f64, smooth: bool) -> f64 {
        let u = u.clamp(0.0, f64::from(self.width - 1));
        let v = v.clamp(0.0, f64::from(self.height - 1));
        let (column, row) = (u.floor(), v.floor());
        let (across, down) = (u - column, v - row);
        let pixel = |dx: i64, dy: i64| {
            let x = (column as i64 + dx).clamp(0, i64::from(self.width) - 1) as usize;
            let y = (row as i64 + dy).clamp(0, i64::from(self.height) - 1) as usize;
            f64::from(self.values[y * self.width as usize + x]) / f64::from(u16::MAX)
        };
        let along = |values: [f64; 4], t: f64| {
            let [before, from, to, after] = values;
            if smooth {
                from + 0.5
                    * t
                    * (to - before
                        + t * (2.0 * before - 5.0 * from + 4.0 * to - after
                            + t * (3.0 * (from - to) + after - before)))
            } else {
                from + (to - from) * t
            }
        };
        let rows = [-1, 0, 1, 2].map(|dy| along([-1, 0, 1, 2].map(|dx| pixel(dx, dy)), across));
        along(rows, down).clamp(0.0, 1.0)
    }
}

/// What is said of a picture or of the settings it is imported with.
#[derive(Clone, Debug, PartialEq)]
pub enum HeightNote {
    Unreadable {
        name: String,
        why: String,
    },
    Colour {
        name: String,
    },
    EightBit {
        heights: usize,
    },
    FewHeights {
        heights: usize,
    },
    SeeThrough {
        name: String,
    },
    Flat {
        name: String,
    },
    Line {
        name: String,
    },
    WhiteNotAboveBlack,
    OwnTile {
        name: String,
    },
    Outside,
    OddSize {
        covers: Size<Meters>,
        becomes: GroundSize,
    },
    TooSteep {
        share: f64,
    },
}

impl HeightNote {
    pub fn says(&self) -> String {
        match self {
            HeightNote::Unreadable { name, why } => {
                format!("{name} is not a PNG picture that opens: {why}")
            }
            HeightNote::Colour { name } => format!(
                "{name} is a colour picture. Saving in colour can bend the heights. Save it as \
                 greyscale, 16 bits."
            ),
            HeightNote::EightBit { heights } | HeightNote::FewHeights { heights } => {
                format!("Holds {heights} heights in all, so slopes become steps.")
            }
            HeightNote::SeeThrough { name } => {
                format!("{name} is see-through in parts. A height needs every pixel solid.")
            }
            HeightNote::Flat { name } => {
                format!("{name} is one flat grey. It holds no hills or hollows.")
            }
            HeightNote::Line { name } => {
                format!("{name} is a single line of pixels, which covers no ground.")
            }
            HeightNote::WhiteNotAboveBlack => {
                "White is not above black. Make White is higher than Black is.".to_owned()
            }
            HeightNote::OwnTile { name } => {
                format!("{name} is a ground tile of the engine's own, not a heightmap.")
            }
            HeightNote::Outside => "Nothing of the picture lies on the area.".to_owned(),
            HeightNote::OddSize { covers, becomes } => format!(
                "Covers {} × {} m; the area becomes {} × {} m",
                metres(covers.width),
                metres(covers.height),
                becomes.width,
                becomes.height
            ),
            HeightNote::TooSteep { share } => {
                format!("{:.0} % is too steep to walk on", share * 100.0)
            }
        }
    }

    /// Whether the import does not go on with `settings`.
    pub fn stops(&self, settings: &HeightSettings) -> bool {
        match self {
            HeightNote::EightBit { .. } => !settings.use_it_anyway,
            HeightNote::FewHeights { .. }
            | HeightNote::OddSize { .. }
            | HeightNote::TooSteep { .. } => false,
            HeightNote::Unreadable { .. }
            | HeightNote::Colour { .. }
            | HeightNote::SeeThrough { .. }
            | HeightNote::Flat { .. }
            | HeightNote::Line { .. }
            | HeightNote::WhiteNotAboveBlack
            | HeightNote::OwnTile { .. }
            | HeightNote::Outside => true,
        }
    }
}

/// What an import would do.
#[derive(Clone, Debug)]
pub struct HeightReview {
    pub extent: HeightExtent,
    /// How steep the steepest of the ground it lays is once everything that shapes ground has,
    /// and the share of it bodies can't climb.
    pub steepest: Degrees,
    pub too_steep: f64,
    /// How many placed things stand where the ground changes.
    pub things: usize,
    pub over_water: bool,
    pub notes: Vec<HeightNote>,
}

/// What is known of an import from its settings alone.
#[derive(Clone, Debug)]
pub struct HeightExtent {
    pub covers: Size<Meters>,
    /// Whether the area is empty, and so takes the picture's size.
    pub fills: bool,
    /// The lowest and the highest the picture's own pixels come to.
    pub uses: (Meters, Meters),
    pub notes: Vec<HeightNote>,
}

impl HeightExtent {
    pub fn of(area: &AreaDef, picture: &HeightPicture, settings: &HeightSettings) -> HeightExtent {
        let laying = Laying::of(area, picture, settings);
        let covers = laying.covers;
        let level = |value: u16| laying.level(f64::from(value) / f64::from(u16::MAX));
        let mut notes = Vec::new();
        if settings.white.0 <= settings.black.0 {
            notes.push(HeightNote::WhiteNotAboveBlack);
        }
        let heights = picture.heights;
        match picture.depth {
            SampleDepth::Eight => notes.push(HeightNote::EightBit { heights }),
            SampleDepth::Sixteen if heights <= FEW_HEIGHTS => {
                notes.push(HeightNote::FewHeights { heights })
            }
            SampleDepth::Sixteen => {}
        }
        if laying.fills
            && (covers.width != f64::from(laying.size.width)
                || covers.height != f64::from(laying.size.height))
        {
            notes.push(HeightNote::OddSize {
                covers,
                becomes: laying.size,
            });
        }
        if laying.ground().is_none() {
            notes.push(HeightNote::Outside);
        }
        HeightExtent {
            covers,
            fills: laying.fills,
            uses: (level(picture.reaches.0), level(picture.reaches.1)),
            notes,
        }
    }
}

impl HeightReview {
    /// What laying `picture` on `area`, as `reader` reads it, would do to the game of `content`:
    /// it would stand as `stood`, none where it can't be laid.
    pub fn of(
        area: &AreaDef,
        (content, reader): (&Content, &FolderReader),
        picture: &HeightPicture,
        settings: &HeightSettings,
        (stood, off): (Option<AreaReads<'_>>, &OffFrame),
    ) -> HeightReview {
        let extent = HeightExtent::of(area, picture, settings);
        let mut review = HeightReview {
            notes: extent.notes.clone(),
            extent,
            steepest: Degrees(0.0),
            too_steep: 0.0,
            things: 0,
            over_water: false,
        };
        let laying = Laying::of(area, picture, settings);
        if let Some((ground, block)) = laying.ground() {
            if let Some(stood) = stood {
                (review.steepest, review.too_steep) = steepness(stood, ground);
            }
            if review.too_steep > STEEP_SHARE {
                review.notes.push(HeightNote::TooSteep {
                    share: review.too_steep,
                });
            }
            review.things = things_within((content, reader), area, ground);
            review.over_water = lies_over_liquid(&area.resized(laying.size), block, off);
        }
        review
    }
}

pub fn review(
    editor: &Editor,
    bundle: &str,
    picture: &HeightPicture,
    settings: &HeightSettings,
    off: &OffFrame,
) -> Result<HeightReview, String> {
    let area = read_area(editor, bundle)?;
    let (Some(content), Some(reader)) = (editor.loaded(), editor.reader()) else {
        return Err("The folder does not load.".to_owned());
    };
    let stood = (content.by_path::<AreaDef>(bundle))
        .and_then(|id| laid(id.get(&content), picture, settings, off))
        .and_then(|laid| area::picture_of(&content, &laid, area::Kept::All, off));
    let stood = stood.as_ref().map(|picture| picture.area.whole(off));
    let of = (&content, reader.as_ref());
    Ok(HeightReview::of(&area, of, picture, settings, (stood, off)))
}

/// `area` with the ground of `picture` in it: its heights, its size where it was empty, the
/// limits they need, and its liquid where that moves with the ground. None where the picture
/// misses the area.
pub fn laid(
    area: &AreaDef,
    picture: &HeightPicture,
    settings: &HeightSettings,
    off: &OffFrame,
) -> Option<AreaDef> {
    let laying = Laying::of(area, picture, settings);
    let (_, block) = laying.ground()?;
    let mut area = if laying.size == area.size {
        area.clone()
    } else {
        area.resized(laying.size)
    };
    area.relief.lowest.0 = area.relief.lowest.0.min(settings.black.0);
    area.relief.highest.0 = area.relief.highest.0.max(settings.white.0);
    let moved = (settings.move_water && lies_over_liquid(&area, block, off))
        .then(|| block.moved_liquid(&area, &laying, off));
    area.heights
        .put_block(0, block.first, block.columns, block.rows, |column, row| {
            Some(GroundHeight::of(laying.height_of(column, row)))
        });
    if let Some(moved) = moved {
        for level in moved.iter().flatten() {
            area.relief.lowest.0 = area.relief.lowest.0.min(level.0);
            area.relief.highest.0 = area.relief.highest.0.max(level.0);
        }
        area.liquid
            .put_block(0, block.first, block.columns, block.rows, |column, row| {
                moved[block.index(column, row)].map(LiquidLevel::of)
            });
    }
    Some(area)
}

/// The ground of `area` that `picture` changes.
pub fn ground_of(
    area: &AreaDef,
    picture: &HeightPicture,
    settings: &HeightSettings,
) -> Option<Rect<Meters>> {
    Some(Laying::of(area, picture, settings).ground()?.0)
}

/// An area with the ground of a picture laid in it, ready to be written.
#[derive(Clone)]
pub struct LaidHeights {
    before: Arc<AreaDef>,
    area: AreaDef,
}

impl LaidHeights {
    /// `area` with the ground of `picture` in it, or why that can't be written.
    pub fn of(
        area: &Arc<AreaDef>,
        picture: &HeightPicture,
        settings: &HeightSettings,
        off: &OffFrame,
    ) -> Result<LaidHeights, String> {
        let extent = HeightExtent::of(area, picture, settings);
        if let Some(note) = extent.notes.iter().find(|note| note.stops(settings)) {
            return Err(note.says());
        }
        let laid = laid(area, picture, settings, off);
        Ok(LaidHeights {
            before: area.clone(),
            area: laid.ok_or_else(|| HeightNote::Outside.says())?,
        })
    }
}

/// Writes the ground `laid` in the area at `bundle` as one step.
pub fn import(editor: &mut Editor, bundle: &str, laid: LaidHeights) -> Result<(), String> {
    let LaidHeights { before, area } = laid;
    let label = format!("Import heights into {}", editor.name_of(bundle));
    write_ground(
        editor,
        &label,
        bundle,
        (&*before, area),
        SceneChanges::default(),
    )
}

/// Writes what `area` holds otherwise than `before`, the one at `bundle` as its files read, its scene as
/// `scene` changed it: one step labelled `label`, or why it was refused.
pub(super) fn write_ground(
    editor: &mut Editor,
    label: &str,
    bundle: &str,
    area: (&AreaDef, AreaDef),
    scene: SceneChanges,
) -> Result<(), String> {
    let mut edit = ContentEdit::new(label);
    let project = editor.project.as_ref().ok_or("No game is open.")?;
    let (before, area) = area;
    edit.write_area(project, bundle, (before, Arc::new(area)), scene)?;
    if editor.apply(edit) {
        Ok(())
    } else {
        Err(editor
            .last_refusal
            .as_ref()
            .map(|refusal| refusal.sentence())
            .unwrap_or_else(|| "The ground was refused.".to_owned()))
    }
}

/// Where a picture's pixels come to lie on an area.
struct Laying<'a> {
    picture: &'a HeightPicture,
    settings: &'a HeightSettings,
    fills: bool,
    /// The area's size once the picture is laid.
    size: GroundSize,
    at: Pos<Meters>,
    covers: Size<Meters>,
}

impl<'a> Laying<'a> {
    fn of(area: &AreaDef, picture: &'a HeightPicture, settings: &'a HeightSettings) -> Laying<'a> {
        let pitch = settings.metres_per_pixel.0;
        // To the millimetre, so a pitch such as 0.1 doesn't round a whole size up.
        let across = |pixels: u32| (f64::from(pixels - 1) * pitch * 1000.0).round() / 1000.0;
        let covers: Size<Meters> = Size::new(across(picture.width), across(picture.height));
        let fills = nodes::modules(&area.scene).is_empty() && !area.heights.is_said();
        let side = |covers: f64| (covers.ceil() as u32).clamp(ground::MIN_SIDE, ground::MAX_SIDE);
        let (size, at) = if fills {
            let size = GroundSize {
                width: side(covers.width),
                height: side(covers.height),
            };
            (size, GROUND_ORIGIN)
        } else {
            (area.size, settings.at)
        };
        Laying {
            picture,
            settings,
            fills,
            size,
            at,
            covers,
        }
    }

    fn level(&self, share: f64) -> Meters {
        let (black, white) = (self.settings.black.0, self.settings.white.0);
        Meters(black + share * (white - black))
    }

    fn height_at(&self, at: Pos<Meters>) -> Meters {
        let pitch = self.settings.metres_per_pixel.0;
        let smooth = pitch > 1.0 / f64::from(SAMPLES_PER_METER);
        self.level(self.picture.share_at(
            (at.x - self.at.x) / pitch,
            (at.y - self.at.y) / pitch,
            smooth,
        ))
    }

    fn height_of(&self, column: u32, row: u32) -> Meters {
        self.height_at(ground::Heightfield::sample_pos(column, row))
    }

    /// The ground that changes and the height samples on it: none where the picture misses the
    /// area. A picture that fills the area reaches all of it, its edges drawn out to the whole
    /// metre.
    fn ground(&self) -> Option<(Rect<Meters>, SampleBlock)> {
        let (columns, rows) = self.size.samples();
        if self.fills {
            let block = SampleBlock {
                first: (0, 0),
                columns,
                rows,
            };
            return Some((self.size.bounds(), block));
        }
        let ground = Rect::new(self.at, self.covers).intersection(&self.size.bounds())?;
        let per_metre = f64::from(SAMPLES_PER_METER);
        let along = |low: f64, high: f64, origin: f64, count: u32| {
            let first = ((low - origin) * per_metre).ceil().max(0.0) as u32;
            let last = (((high - origin) * per_metre).floor() as u32).min(count - 1);
            (first <= last).then(|| (first, last - first + 1))
        };
        let (left, columns) = along(ground.min_x(), ground.max_x(), GROUND_ORIGIN.x, columns)?;
        let (top, rows) = along(ground.min_y(), ground.max_y(), GROUND_ORIGIN.y, rows)?;
        let block = SampleBlock {
            first: (left, top),
            columns,
            rows,
        };
        Some((ground, block))
    }
}

/// How steep the steepest of `ground` of `area` is, and the share of it bodies can't climb.
fn steepness(on: AreaReads<'_>, ground: Rect<Meters>) -> (Degrees, f64) {
    let area = on.area();
    let cells = |low: f64, high: f64| {
        let (first, last) = ((low + 0.5).floor() as i32, (high + 0.5).floor() as i32);
        let step = ((f64::from(last - first) / STEEP_CELLS).ceil() as usize).max(1);
        (first..last.max(first + 1)).step_by(step)
    };
    let columns = cells(ground.min_x(), ground.max_x());
    let rows: Vec<i32> = cells(ground.min_y(), ground.max_y()).collect();
    let asked = rows.len() * columns.len();
    let (most, steep) = rows
        .into_par_iter()
        .map(|row| {
            columns
                .clone()
                .fold((0.0f32, 0usize), |(most, steep), column| {
                    let cell = CellPos::new(column, row);
                    let slope = (on.heights.steepest_in(cell, GridSize::new(1, 1)))[0];
                    let barred = slope > area.max_slope && on.too_steep_at(cell.center()).is_some();
                    (most.max(slope.0), steep + usize::from(barred))
                })
        })
        .reduce(|| (0.0, 0), |a, b| (a.0.max(b.0), a.1 + b.1));
    (Degrees(most), steep as f64 / asked as f64)
}

/// A block of the ground's finest samples.
#[derive(Clone, Copy)]
struct SampleBlock {
    first: (u32, u32),
    columns: u32,
    rows: u32,
}

impl SampleBlock {
    fn index(self, column: u32, row: u32) -> usize {
        ((row - self.first.1) * self.columns + column - self.first.0) as usize
    }

    fn signed_first(self) -> (i64, i64) {
        (i64::from(self.first.0), i64::from(self.first.1))
    }

    /// The level each sample of liquid comes to when it moves as the ground under it does: none
    /// where there is none.
    fn moved_liquid(self, area: &AreaDef, laying: &Laying, off: &OffFrame) -> Vec<Option<Meters>> {
        let first = self.signed_first();
        let liquid = area.liquid.whole(off).block(first, self.columns, self.rows);
        let ground = area
            .heights
            .whole(off)
            .block(first, self.columns, self.rows);
        let at = |index: usize| {
            let column = self.first.0 + index as u32 % self.columns;
            let row = self.first.1 + index as u32 / self.columns;
            laying.height_of(column, row)
        };
        liquid
            .into_iter()
            .zip(ground)
            .enumerate()
            .map(|(index, (liquid, ground))| {
                liquid
                    .height()
                    .map(|level| Meters(level.0 + at(index).0 - ground.meters().0))
            })
            .collect()
    }
}

fn lies_over_liquid(area: &AreaDef, block: SampleBlock, off: &OffFrame) -> bool {
    if !area.liquid.is_said() {
        return false;
    }
    let first = block.signed_first();
    let liquid = area
        .liquid
        .whole(off)
        .block(first, block.columns, block.rows);
    let ground = area
        .heights
        .whole(off)
        .block(first, block.columns, block.rows);
    liquid.into_iter().zip(ground).any(|(liquid, ground)| {
        liquid
            .height()
            .is_some_and(|level| level.0 > ground.meters().0)
    })
}

fn things_within(
    (content, reader): (&Content, &FolderReader),
    area: &AreaDef,
    ground: Rect<Meters>,
) -> usize {
    nodes::modules(&area.scene)
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Group(copy) => placement::copy_covers(content, reader, copy),
            module => shapes::bounds(module, None),
        })
        .filter(|bounds| ground.contains(bounds.center()))
        .count()
}

fn read_area(editor: &Editor, bundle: &str) -> Result<Arc<AreaDef>, String> {
    editor
        .read_so_far::<AreaDef>(bundle)
        .ok_or_else(|| format!("{} is no area that reads", title_of_file(bundle)))
}

/// Whether `file` is where an area keeps a tile of its ground.
fn is_part_of_ground(file: &Path) -> bool {
    let name = |path: Option<&Path>| {
        path.and_then(Path::file_name)
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let part = format!("{}/{}", name(file.parent()), name(Some(file)));
    let tile = file
        .file_stem()
        .and_then(|stem| TileKey::from_name(&stem.to_string_lossy()));
    let bundle = name(file.parent().and_then(Path::parent));
    tile.is_some()
        && bundle.ends_with(&format!(".{}", AreaDef::TABLE))
        && AreaDef::STREAMED.iter().any(|spec| spec.matches(&part))
}

/// The picture picked in the system's file dialog, as it reads: none where none was picked.
pub(super) fn picked() -> Option<Result<HeightPicture, HeightNote>> {
    let dialog = rfd::FileDialog::new()
        .set_title("Import heights")
        .add_filter("PNG pictures", &["png"]);
    let file = crate::rows::picked_files(dialog)?.into_iter().next()?;
    Some(match std::fs::read(&file) {
        Ok(bytes) => HeightPicture::read(&file, &bytes),
        Err(error) => Err(HeightNote::Unreadable {
            name: file.display().to_string(),
            why: error.to_string(),
        }),
    })
}

pub(super) fn metres(value: f64) -> String {
    ui::words::with_minus((value * 10.0).round() / 10.0)
}
