//! One tile of a level of the ground, and the PNG its file holds it as.

use std::io::Cursor;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use super::values::{Channels, Value};
use super::{PaintNames, TILE_PIXELS};
use crate::core::content::ContentProblem;

/// One tile's values, `side` each way, with the file they came from while they are as it holds
/// them. They are kept in square patches: one whose values are all alike, as most of a coarse tile
/// over a few fine ones is, is kept as that value, and one an edit leaves as it was is shared by
/// the tile before and after it. So a tile costs what it says, and an edit of it what it changes.
#[derive(Clone, Debug)]
pub(super) struct Tile<T> {
    patches: Arc<[Patch<T>]>,
    /// How many of its values say nothing, kept as they change so whether the tile says all of
    /// itself is known at once.
    unsaid: usize,
    /// Which indices a tile of paint holds, once sought.
    names: OnceLock<PaintNames>,
    pub(super) encoded: Option<Arc<[u8]>>,
    /// Which values these are: no other tile, nor this one once a value changes, has the same,
    /// but for the tile itself let go of and read in again unchanged.
    pub(super) revision: u64,
    /// Whether any of its values were made from the level above, rather than said by a file or
    /// an edit: what an edit of the level above may change.
    pub(super) made: bool,
    /// What its own file or edit says, of a tile that says what finer tiles say over that: held
    /// with it, for an edit under it asks for it again. It shares the patches nothing finer says.
    pub(super) own: Option<Arc<Tile<T>>>,
}

#[derive(Clone, Debug)]
enum Patch<T> {
    Alike(T),
    /// Row by row, as many as the patch holds within the tile.
    Each(Arc<[T]>),
}

impl<T> Patch<T> {
    /// The bytes it holds beside the table of patches.
    fn bytes(&self) -> usize {
        match self {
            Patch::Alike(_) => 0,
            Patch::Each(values) => size_of_val(&values[..]),
        }
    }
}

/// How many values a patch is across and down, but for the last of a tile's side.
const PATCH: u32 = 64;

impl<T: Value> Tile<T> {
    /// Values along a tile's side: one more for samples, whose tiles share their seams.
    pub(super) const SIDE: u32 = TILE_PIXELS + T::SAMPLED as u32;
    const PATCHES: u32 = Self::SIDE.div_ceil(PATCH);

    pub(super) fn filled(value: T) -> Tile<T> {
        let patches = (0..Self::PATCHES * Self::PATCHES).map(|_| Patch::Alike(value));
        Tile::made_of(patches.collect())
    }

    /// The tile of `values`, row by row.
    pub(super) fn of(values: Vec<T>) -> Tile<T> {
        let patches = (0..Self::PATCHES * Self::PATCHES).map(|index| {
            let (columns, rows) = Self::span(index);
            let row = |y: u32| {
                let from = (y * Self::SIDE) as usize;
                &values[from + columns.start as usize..from + columns.end as usize]
            };
            let first = row(rows.start)[0];
            if rows
                .clone()
                .all(|y| row(y).iter().all(|&value| value == first))
            {
                return Patch::Alike(first);
            }
            Patch::Each(rows.flat_map(|y| row(y).iter().copied()).collect())
        });
        Tile::made_of(patches.collect())
    }

    fn made_of(patches: Arc<[Patch<T>]>) -> Tile<T> {
        let unsaid = (0..).zip(patches.iter()).map(|(index, patch)| match patch {
            Patch::Alike(value) if *value == T::UNSAID => {
                let (columns, rows) = Self::span(index);
                columns.len() * rows.len()
            }
            Patch::Alike(_) => 0,
            Patch::Each(values) => values.iter().filter(|value| **value == T::UNSAID).count(),
        });
        let tile = Tile {
            unsaid: unsaid.sum(),
            patches,
            names: OnceLock::new(),
            encoded: None,
            revision: next_revision(),
            made: false,
            own: None,
        };
        tile.names();
        tile
    }

    /// The columns and the rows of the tile the patch at `index` holds.
    fn span(index: u32) -> (Range<u32>, Range<u32>) {
        let along = |at: u32| at * PATCH..((at + 1) * PATCH).min(Self::SIDE);
        (along(index % Self::PATCHES), along(index / Self::PATCHES))
    }

    /// Which patch holds the value at `(column, row)`, and where in it.
    fn place(column: u32, row: u32) -> (usize, usize) {
        let across = PATCH.min(Self::SIDE - column / PATCH * PATCH);
        (
            (row / PATCH * Self::PATCHES + column / PATCH) as usize,
            (row % PATCH * across + column % PATCH) as usize,
        )
    }

    pub(super) fn at(&self, column: u32, row: u32) -> T {
        let (patch, at) = Self::place(column, row);
        match &self.patches[patch] {
            Patch::Alike(value) => *value,
            Patch::Each(values) => values[at],
        }
    }

    /// Its values, row by row.
    pub(super) fn values(&self) -> Vec<T> {
        let mut values = vec![T::UNSAID; (Self::SIDE * Self::SIDE) as usize];
        for (index, patch) in (0..).zip(self.patches.iter()) {
            let (columns, rows) = Self::span(index);
            for y in rows.clone() {
                let from = (y * Self::SIDE) as usize;
                let row = &mut values[from + columns.start as usize..from + columns.end as usize];
                match patch {
                    Patch::Alike(value) => row.fill(*value),
                    Patch::Each(values) => {
                        let at = (y - rows.start) as usize * columns.len();
                        row.copy_from_slice(&values[at..at + columns.len()]);
                    }
                }
            }
        }
        values
    }

    /// The first of its values `wanted` asks for.
    pub(super) fn find(&self, wanted: impl Fn(T) -> bool) -> Option<T> {
        (self.patches.iter()).find_map(|patch| match patch {
            Patch::Alike(value) => wanted(*value).then_some(*value),
            Patch::Each(values) => values.iter().copied().find(|value| wanted(*value)),
        })
    }

    /// Whether it holds the very values `other` does.
    pub(super) fn holds_as(&self, other: &Tile<T>) -> bool {
        self.apart_from(other).is_none()
    }

    /// The first and last column and the first and last row between which its values are other
    /// than `other`'s: none where they are the same.
    pub(super) fn apart_from(&self, other: &Tile<T>) -> Option<[u32; 4]> {
        if Arc::ptr_eq(&self.patches, &other.patches) {
            return None;
        }
        let patches = self.patches.iter().zip(other.patches.iter());
        let apart = (0..).zip(patches).filter_map(|(index, (mine, theirs))| {
            let alike = match (mine, theirs) {
                (Patch::Alike(mine), Patch::Alike(theirs)) => mine == theirs,
                (Patch::Each(mine), Patch::Each(theirs)) => Arc::ptr_eq(mine, theirs),
                _ => false,
            };
            if alike {
                return None;
            }
            let (columns, rows) = Self::span(index);
            let mut apart: Option<[u32; 4]> = None;
            for y in rows {
                let differs = |x: &u32| self.at(*x, y) != other.at(*x, y);
                let Some(first) = columns.clone().find(differs) else {
                    continue;
                };
                let last = columns.clone().rev().find(differs).unwrap_or(first);
                apart = around(apart, [first, last, y, y]);
            }
            apart
        });
        apart.fold(None, around)
    }

    /// Sets the value at `(column, row)`, as a value of its own.
    pub(super) fn set(&mut self, column: u32, row: u32, value: T) {
        self.set_many([(column, row, value)]);
    }

    /// Sets each value at its `(column, row)`, as values of its own: only the patches they lie in
    /// are copied, once for however many are set.
    pub(super) fn set_many(&mut self, values: impl IntoIterator<Item = (u32, u32, T)>) {
        let mut changed = false;
        for (column, row, value) in values {
            let was = self.at(column, row);
            if was == value {
                continue;
            }
            if was == T::UNSAID {
                self.unsaid -= 1;
            } else if value == T::UNSAID {
                self.unsaid += 1;
            }
            changed = true;
            let (index, at) = Self::place(column, row);
            let patch = &mut Arc::make_mut(&mut self.patches)[index];
            if let Patch::Alike(alike) = *patch {
                let (columns, rows) = Self::span(index as u32);
                *patch = Patch::Each(Arc::from(vec![alike; columns.len() * rows.len()]));
            }
            if let Patch::Each(values) = patch {
                Arc::make_mut(values)[at] = value;
            }
        }
        if changed {
            self.encoded = None;
            self.revision = next_revision();
            self.names = OnceLock::new();
        }
    }

    /// What the level above holds of what it says, each value at its column and row among those
    /// over this tile.
    pub(super) fn over(&self) -> impl Iterator<Item = (u32, u32, T)> + '_ {
        (0..)
            .zip(self.patches.iter())
            .filter(|(_, patch)| !matches!(patch, Patch::Alike(value) if *value == T::UNSAID))
            .flat_map(|(index, _)| {
                let (columns, rows) = Self::span(index);
                let half = |span: Range<u32>| span.start / 2..span.end.div_ceil(2);
                let columns = half(columns);
                half(rows).flat_map(move |row| columns.clone().map(move |column| (column, row)))
            })
            .filter_map(|(column, row)| {
                let (x, y) = (column * 2, row * 2);
                let over = if T::SAMPLED {
                    self.at(x, y)
                } else {
                    T::over([
                        self.at(x, y),
                        self.at(x + 1, y),
                        self.at(x, y + 1),
                        self.at(x + 1, y + 1),
                    ])
                };
                (over != T::UNSAID).then_some((column, row, over))
            })
    }

    /// The tile with what `finer` says over it, wherever that says anything.
    pub(super) fn under(&self, finer: &Tile<T>) -> Tile<T> {
        let mut tile = self.clone();
        for (index, over) in finer.patches.iter().enumerate() {
            match over {
                Patch::Alike(value) if *value == T::UNSAID => {}
                Patch::Each(values) if values.contains(&T::UNSAID) => {
                    let (columns, rows) = Self::span(index as u32);
                    let places =
                        rows.flat_map(|row| columns.clone().map(move |column| (column, row)));
                    let said = places.zip(values.iter());
                    tile.set_many(
                        said.filter(|(_, value)| **value != T::UNSAID)
                            .map(|((column, row), value)| (column, row, *value)),
                    );
                }
                whole => Arc::make_mut(&mut tile.patches)[index] = whole.clone(),
            }
        }
        Tile::made_of(tile.patches)
    }

    /// What tells its values from any others in this program.
    pub(super) fn told(&self) -> [u8; 32] {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"revision");
        hasher.update(&self.revision.to_le_bytes());
        *hasher.finalize().as_bytes()
    }

    /// Whether every value says what lies there, none left for the level above to make.
    pub(super) fn is_said(&self) -> bool {
        self.unsaid == 0
    }

    /// The tile with `value` wherever it said nothing.
    pub(super) fn said_as(self, value: T) -> Tile<T> {
        if self.unsaid == 0 {
            return self;
        }
        Tile {
            made: self.made,
            ..Tile::filled(value).under(&self)
        }
    }

    /// The bytes the tile holds: a patch it shares counted as its own, as the tile it shares it
    /// with may be let go of before it.
    pub(super) fn bytes(&self) -> u64 {
        let patches = self.patches.iter().map(Patch::bytes);
        let shares = |(own, mine): &(&Patch<T>, &Patch<T>)| match (own, mine) {
            (Patch::Each(own), Patch::Each(mine)) => Arc::ptr_eq(own, mine),
            _ => false,
        };
        let own = self.own.iter().flat_map(|own| {
            let own = own.patches.iter().zip(self.patches.iter());
            own.filter(|patches| !shares(patches))
                .map(|(own, _)| own.bytes())
        });
        let tables = size_of_val(&self.patches[..]) * (1 + usize::from(self.own.is_some()));
        (tables + patches.chain(own).sum::<usize>()) as u64
    }

    pub(super) fn names(&self) -> PaintNames {
        *self.names.get_or_init(|| {
            let named = self.patches.iter().map(|patch| match patch {
                Patch::Alike(value) => T::names(&[*value]),
                Patch::Each(values) => T::names(values),
            });
            (named.map(Option::unwrap_or_default)).fold(PaintNames::default(), PaintNames::with)
        })
    }

    /// The tile a file holds, refused unless it is a tile of `T`.
    pub(super) fn decode(bytes: &[u8]) -> Result<Tile<T>, ContentProblem> {
        let side = Self::SIDE;
        let (_, pixels) = read_png(bytes, T::CHANNELS, Some((side, side)))?;
        let mut tile = Tile::of(T::decode(pixels));
        tile.encoded = Some(Arc::from(bytes));
        Ok(tile)
    }

    /// The tile as a picture kept on this machine alone, made fast rather than small.
    pub(super) fn kept_png(&self) -> Vec<u8> {
        self.encode(png::Compression::Fastest)
    }

    /// The tile's PNG: the file it came from while it is as it holds it, else encoded now.
    pub(super) fn png(&self) -> Arc<[u8]> {
        match &self.encoded {
            Some(bytes) => bytes.clone(),
            None => Arc::from(self.encode(png::Compression::Balanced)),
        }
    }

    fn encode(&self, compression: png::Compression) -> Vec<u8> {
        let (side, values) = (Self::SIDE, T::encode(&self.values()));
        encode_png(&values, side, side, T::CHANNELS, compression)
    }
}

/// The columns and rows round both `spans`.
fn around(all: Option<[u32; 4]>, more: [u32; 4]) -> Option<[u32; 4]> {
    let [left, right, top, bottom] = more;
    Some(all.map_or(more, |all| {
        [
            all[0].min(left),
            all[1].max(right),
            all[2].min(top),
            all[3].max(bottom),
        ]
    }))
}

pub(super) fn next_revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The PNG `bytes` hold, as its columns and rows and its raw pixel bytes: refused unless it is
/// of `channels`, and of `size` where one is asked for.
pub(super) fn read_png(
    bytes: &[u8],
    channels: Channels,
    size: Option<(u32, u32)>,
) -> Result<((u32, u32), Vec<u8>), ContentProblem> {
    let unreadable = |found: String| ContentProblem::new("unreadable image", found, "a PNG");
    let mut reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .map_err(|error| unreadable(error.to_string()))?;
    let info = reader.info();
    let found = (info.width, info.height);
    if let Some((columns, rows)) = size.filter(|&size| size != found) {
        return Err(ContentProblem::new(
            "wrong size",
            format!("{} × {} px", found.0, found.1),
            format!("{columns} × {rows} px, a tile of the ground"),
        ));
    }
    let (color, depth, expected) = png_format(channels);
    if (info.color_type, info.bit_depth) != (color, depth) {
        return Err(ContentProblem::new(
            "wrong format",
            format!("{:?} {:?}", info.color_type, info.bit_depth),
            expected,
        ));
    }
    let buffer = reader
        .output_buffer_size()
        .ok_or_else(|| unreadable("an image too large to decode".to_owned()))?;
    let mut pixels = vec![0; buffer];
    let frame = reader
        .next_frame(&mut pixels)
        .map_err(|error| unreadable(error.to_string()))?;
    pixels.truncate(frame.buffer_size());
    pixels.shrink_to_fit();
    Ok((found, pixels))
}

/// Raw pixel `bytes` of `channels` as a `columns` × `rows` PNG, compressed as `compression` asks.
pub(super) fn encode_png(
    bytes: &[u8],
    columns: u32,
    rows: u32,
    channels: Channels,
    compression: png::Compression,
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = png::Encoder::new(&mut out, columns, rows);
    let (color, depth, _) = png_format(channels);
    encoder.set_color(color);
    encoder.set_depth(depth);
    encoder.set_compression(compression);
    let mut writer = encoder
        .write_header()
        .expect("a png header writes to memory");
    writer
        .write_image_data(bytes)
        .expect("png pixels write to memory");
    writer.finish().expect("a png finishes in memory");
    out
}

/// The PNG colour and bit depth `channels` are kept at, and how a reader would name them.
fn png_format(channels: Channels) -> (png::ColorType, png::BitDepth, &'static str) {
    match channels {
        Channels::Wide => (
            png::ColorType::GrayscaleAlpha,
            png::BitDepth::Sixteen,
            "16-bit greyscale with alpha, a 32-bit value",
        ),
        Channels::Grey8 => (
            png::ColorType::Grayscale,
            png::BitDepth::Eight,
            "8-bit greyscale",
        ),
    }
}
