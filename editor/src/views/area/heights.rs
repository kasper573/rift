//! Starting an area's ground from a heightmap: a greyscale picture whose pixels are heights,
//! black the lowest and white the highest, read once and written as the finest tiles of the
//! ground.

use std::path::Path;
use std::sync::Arc;

use engine::core::content::{Bundle, ContentFile};
use engine::core::ground::{
    self, GroundHeight, GroundSize, Level, LiquidLevel, SAMPLES_PER_METER, TILE_PIXELS, TileKey,
};
use engine::core::math::{Pos, Rect, Size};
use engine::core::units::{GROUND_ORIGIN, Meters};
use engine::systems::area::{AreaDef, AreaModule};
use image::{DynamicImage, ImageFormat};
use ui::controls;
use ui::dialog;
use ui::egui;
use ui::form;
use ui::input::NumberField;
use ui::theme;

use super::{nodes, placement, shapes};
use crate::app::Editor;
use crate::modal::ModalDialog;
use crate::tabs::file_title;

/// The most heights a picture holds before its slopes show as steps.
const FEW_HEIGHTS: usize = 256;
/// The share of too steep ground past which a designer is told of it.
const STEEP_SHARE: f64 = 0.25;
/// How many points across and down the picture its slopes are asked at.
const STEEP_POINTS: usize = 96;
/// How far a level typed may lie from ground level.
const FARTHEST_LEVEL: f64 = 100_000.0;

pub fn ask(editor: &mut Editor, bundle: &str) {
    if let Some(picture) = picked() {
        editor
            .dialogs
            .push(ModalDialog::ImportHeights(ImportHeightsDialog {
                bundle: bundle.to_owned(),
                picture,
                settings: HeightSettings::default(),
                reviewed: None,
                error: None,
            }));
    }
}

pub struct ImportHeightsDialog {
    bundle: String,
    picture: Result<HeightPicture, HeightNote>,
    settings: HeightSettings,
    /// What the settings last looked at come to, kept while they stand: working it out reads
    /// the ground under the whole picture.
    reviewed: Option<(HeightSettings, Result<HeightReview, String>)>,
    error: Option<String>,
}

pub(crate) fn dialog(
    editor: &mut Editor,
    ctx: &egui::Context,
    mut asked: ImportHeightsDialog,
) -> Option<ImportHeightsDialog> {
    if let Ok(picture) = &asked.picture
        && asked
            .reviewed
            .as_ref()
            .is_none_or(|(settings, _)| *settings != asked.settings)
    {
        let reviewed = review(editor, &asked.bundle, picture, &asked.settings);
        asked.reviewed = Some((asked.settings, reviewed));
    }
    let mut answer = None;
    let mut choose = false;
    dialog::card(ctx, "import heights", 480.0, |ui| {
        dialog::title(ui, "Import heights");
        let settings = &mut asked.settings;
        let reviewed = asked.reviewed.as_ref().map(|(_, reviewed)| reviewed);
        let review = reviewed.and_then(|reviewed| reviewed.as_ref().ok());
        form::kv(ui, "Picture", |ui| {
            ui.vertical(|ui| {
                if let Ok(picture) = &asked.picture {
                    ui.label(&picture.name);
                    ui.label(theme::muted(format!(
                        "{} × {}, {}-bit · {} heights",
                        picture.width,
                        picture.height,
                        picture.depth.bits(),
                        picture.heights
                    )));
                }
                choose = controls::button(ui, "Choose…").clicked();
            });
        });
        if let Err(refusal) = &asked.picture {
            ui.colored_label(theme::DANGER, refusal.says());
        } else {
            form::kv(ui, "Metres per pixel", |ui| {
                NumberField::new(&mut settings.metres_per_pixel.0)
                    .range(0.01..=1000.0)
                    .unit("m")
                    .width(120.0)
                    .show(ui);
            });
            if let Some(review) = review {
                let odd = review
                    .notes
                    .iter()
                    .find(|note| matches!(note, HeightNote::OddSize { .. }));
                let covers = odd.map_or_else(
                    || {
                        format!(
                            "covers {} × {} m",
                            metres(review.covers.width),
                            metres(review.covers.height)
                        )
                    },
                    HeightNote::says,
                );
                ui.label(theme::muted(&covers));
            }
            for (name, level) in [
                ("Black is", &mut settings.black),
                ("White is", &mut settings.white),
            ] {
                form::kv(ui, name, |ui| {
                    NumberField::new(&mut level.0)
                        .range(-FARTHEST_LEVEL..=FARTHEST_LEVEL)
                        .unit("m")
                        .width(120.0)
                        .show(ui);
                });
            }
            if let Some(review) = review {
                ui.label(theme::muted(format!(
                    "your picture uses {} to {} m",
                    metres(review.uses.0.0),
                    metres(review.uses.1.0)
                )));
                if !review.fills {
                    form::kv(ui, "Where", |ui| {
                        for (name, at) in [("x", &mut settings.at.x), ("y", &mut settings.at.y)] {
                            ui.label(name);
                            NumberField::new(at)
                                .range(-FARTHEST_LEVEL..=FARTHEST_LEVEL)
                                .unit("m")
                                .width(100.0)
                                .show(ui);
                        }
                    });
                    ui.label(theme::muted(format!(
                        "{} things move with the ground.",
                        review.things
                    )));
                }
                if review.over_water {
                    controls::toggle(ui, "Move water with the ground", &mut settings.move_water);
                }
                for note in &review.notes {
                    match note {
                        HeightNote::OddSize { .. } => {}
                        HeightNote::EightBit { .. } => {
                            ui.colored_label(theme::DANGER, note.says());
                            controls::toggle(ui, "Use it anyway", &mut settings.use_it_anyway);
                        }
                        note => {
                            ui.colored_label(theme::DANGER, note.says());
                        }
                    }
                }
            }
            if let Some(Err(error)) = reviewed {
                ui.colored_label(theme::DANGER, error);
            }
        }
        if let Some(error) = &asked.error {
            ui.colored_label(theme::DANGER, error);
        }
        ui.add_space(8.0);
        let goes_on = review
            .is_some_and(|review| !review.notes.iter().any(|note| note.stops(&asked.settings)));
        answer = dialog::AnswerRow::new("Import", crate::modal::CANCEL)
            .enabled(goes_on)
            .show(ui);
    });
    if choose && let Some(picture) = picked() {
        asked.picture = picture;
        asked.reviewed = None;
        asked.error = None;
    }
    match answer {
        Some(dialog::Answer::Cancel) => return None,
        None => return Some(asked),
        Some(dialog::Answer::Confirm) => {}
    }
    let Ok(picture) = &asked.picture else {
        return Some(asked);
    };
    match import(editor, &asked.bundle, picture, &asked.settings) {
        Ok(()) => None,
        Err(why) => {
            asked.error = Some(why);
            Some(asked)
        }
    }
}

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
    fn bits(self) -> u8 {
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
    /// How many different values it holds.
    heights: usize,
}

impl HeightPicture {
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
    pub covers: Size<Meters>,
    /// Whether the area is empty, and so takes the picture's size.
    pub fills: bool,
    /// The lowest and the highest the picture's own pixels come to.
    pub uses: (Meters, Meters),
    /// How many placed things stand where the ground changes.
    pub things: usize,
    pub over_water: bool,
    pub notes: Vec<HeightNote>,
}

pub fn review(
    editor: &Editor,
    bundle: &str,
    picture: &HeightPicture,
    settings: &HeightSettings,
) -> Result<HeightReview, String> {
    let area = read_area(editor, bundle)?;
    let laying = Laying::of(&area, picture, settings);
    let (darkest, lightest) = picture
        .values
        .iter()
        .fold((u16::MAX, 0), |(low, high), &value| {
            (low.min(value), high.max(value))
        });
    let level = |value: u16| laying.level(f64::from(value) / f64::from(u16::MAX));
    let mut notes = Vec::new();
    if settings.white.0 <= settings.black.0 {
        notes.push(HeightNote::WhiteNotAboveBlack);
    }
    match picture.depth {
        SampleDepth::Eight => notes.push(HeightNote::EightBit {
            heights: picture.heights,
        }),
        SampleDepth::Sixteen if picture.heights <= FEW_HEIGHTS => {
            notes.push(HeightNote::FewHeights {
                heights: picture.heights,
            })
        }
        SampleDepth::Sixteen => {}
    }
    let covers = laying.covers;
    if laying.fills
        && (covers.width != f64::from(laying.size.width)
            || covers.height != f64::from(laying.size.height))
    {
        notes.push(HeightNote::OddSize {
            covers,
            becomes: laying.size,
        });
    }
    let (mut things, mut over_water) = (0, false);
    match laying.ground() {
        Some((ground, block)) => {
            let share = laying.steep_share(ground, f64::from(area.steepest_walk.0));
            if share > STEEP_SHARE {
                notes.push(HeightNote::TooSteep { share });
            }
            things = things_within(editor, &area, ground);
            over_water = lies_over_liquid(&area.resized(laying.size), block);
        }
        None => notes.push(HeightNote::Outside),
    }
    Ok(HeightReview {
        covers,
        fills: laying.fills,
        uses: (level(darkest), level(lightest)),
        things,
        over_water,
        notes,
    })
}

/// Writes the ground of `picture` into the area at `bundle` as one step: its heights, its size
/// where it was empty, the limits they need, and its liquid where that moves with the ground.
pub fn import(
    editor: &mut Editor,
    bundle: &str,
    picture: &HeightPicture,
    settings: &HeightSettings,
) -> Result<(), String> {
    let review = review(editor, bundle, picture, settings)?;
    if let Some(note) = review.notes.iter().find(|note| note.stops(settings)) {
        return Err(note.says());
    }
    let before = read_area(editor, bundle)?;
    let laying = Laying::of(&before, picture, settings);
    let (_, block) = laying.ground().ok_or_else(|| HeightNote::Outside.says())?;
    let mut area = if laying.size == before.size {
        (*before).clone()
    } else {
        before.resized(laying.size)
    };
    area.relief.lowest.0 = area.relief.lowest.0.min(settings.black.0);
    area.relief.highest.0 = area.relief.highest.0.max(settings.white.0);
    let moved =
        (settings.move_water && review.over_water).then(|| block.moved_liquid(&area, &laying));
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
    let label = format!("Import heights into {}", editor.name_of(bundle));
    write_ground(editor, &label, bundle, &area)
}

/// Writes `area`, whose ground was laid anew, as one step labelled `label`, or says why it was
/// refused.
pub(super) fn write_ground(
    editor: &mut Editor,
    label: &str,
    bundle: &str,
    area: &AreaDef,
) -> Result<(), String> {
    if editor.write_content(label, bundle, area) {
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

    /// The share of `ground` steeper than `steepest` degrees, asked over a metre each way.
    fn steep_share(&self, ground: Rect<Meters>, steepest: f64) -> f64 {
        let step_x = ground.size.width / STEEP_POINTS as f64;
        let step_y = ground.size.height / STEEP_POINTS as f64;
        let mut steep = 0;
        for row in 0..STEEP_POINTS {
            for column in 0..STEEP_POINTS {
                let at: Pos<Meters> = Pos::new(
                    ground.min_x() + (column as f64 + 0.5) * step_x,
                    ground.min_y() + (row as f64 + 0.5) * step_y,
                );
                let high = |dx: f64, dy: f64| self.height_at(Pos::new(at.x + dx, at.y + dy)).0;
                let fall =
                    (high(0.5, 0.0) - high(-0.5, 0.0)).hypot(high(0.0, 0.5) - high(0.0, -0.5));
                if fall.atan().to_degrees() > steepest {
                    steep += 1;
                }
            }
        }
        f64::from(steep) / (STEEP_POINTS * STEEP_POINTS) as f64
    }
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
    fn moved_liquid(self, area: &AreaDef, laying: &Laying) -> Vec<Option<Meters>> {
        let first = self.signed_first();
        let liquid = area.liquid.block(first, self.columns, self.rows);
        let ground = area.heights.block(first, self.columns, self.rows);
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

fn lies_over_liquid(area: &AreaDef, block: SampleBlock) -> bool {
    if !area.liquid.is_said() {
        return false;
    }
    let first = block.signed_first();
    let liquid = area.liquid.block(first, block.columns, block.rows);
    let ground = area.heights.block(first, block.columns, block.rows);
    liquid.into_iter().zip(ground).any(|(liquid, ground)| {
        liquid
            .height()
            .is_some_and(|level| level.0 > ground.meters().0)
    })
}

fn things_within(editor: &Editor, area: &AreaDef, ground: Rect<Meters>) -> usize {
    let (Some(content), Some(reader)) = (editor.loaded(), editor.reader()) else {
        return 0;
    };
    nodes::modules(&area.scene)
        .iter()
        .filter_map(|module| match &module.module {
            AreaModule::Group(copy) => placement::copy_covers(&content, &reader, copy),
            module => shapes::bounds(module, None),
        })
        .filter(|bounds| ground.contains(bounds.center()))
        .count()
}

fn read_area(editor: &Editor, bundle: &str) -> Result<Arc<AreaDef>, String> {
    editor
        .read::<AreaDef>(bundle)
        .and_then(Result::ok)
        .ok_or_else(|| format!("{} is no area that reads", file_title(bundle)))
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
fn picked() -> Option<Result<HeightPicture, HeightNote>> {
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

fn metres(value: f64) -> String {
    format!("{}", (value * 10.0).round() / 10.0)
}
