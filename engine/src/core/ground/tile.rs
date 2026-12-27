//! One tile of a level of the ground, and the PNG its file holds it as.

use std::any::{Any, TypeId};
use std::collections::{BTreeMap, HashMap};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use super::values::{Channels, Value};
use super::{PaintNames, TILE_PIXELS};
use crate::core::content::ContentProblem;

/// One tile's values row by row, `side` each way, with the file they came from while they are as
/// it holds them. A tile whose values are all the same, as most of a large ground's liquid is,
/// shares them with every other such tile of the same value.
#[derive(Clone, Debug)]
pub(super) struct Tile<T> {
    pub(super) values: Arc<[T]>,
    /// Whether `values` are the ones every tile all of that value shares.
    uniform: bool,
    /// How many of `values` say nothing, kept as they change so whether the tile says all of
    /// itself is known at once.
    unsaid: usize,
    /// Which indices a tile of paint holds, once sought.
    pub(super) names: OnceLock<PaintNames>,
    pub(super) encoded: Option<Arc<[u8]>>,
    /// Which values these are: no other tile, nor this one once a value changes, has the same,
    /// but for the tile itself let go of and read in again unchanged.
    pub(super) revision: u64,
    /// Whether any of its values were made from the level above, rather than said by a file or
    /// an edit: what an edit of the level above may change.
    pub(super) made: bool,
    /// What tells its values from any others in every program that holds them, once sought.
    hash: OnceLock<[u8; 32]>,
}

impl<T: Value> Tile<T> {
    /// Values along a tile's side: one more for samples, whose tiles share their seams.
    pub(super) const SIDE: u32 = TILE_PIXELS + T::SAMPLED as u32;

    pub(super) fn filled(value: T) -> Tile<T> {
        let values = shared_all(value);
        Tile {
            names: T::names(&[value]).map_or_else(OnceLock::new, OnceLock::from),
            unsaid: if value == T::UNSAID { values.len() } else { 0 },
            values,
            uniform: true,
            encoded: None,
            revision: next_revision(),
            made: false,
            hash: OnceLock::new(),
        }
    }

    pub(super) fn of(values: Vec<T>) -> Tile<T> {
        let first = values.first().copied();
        let uniform = first.filter(|&first| values.iter().all(|&value| value == first));
        Tile {
            names: T::names(&values).map_or_else(OnceLock::new, OnceLock::from),
            unsaid: values.iter().filter(|value| **value == T::UNSAID).count(),
            values: uniform.map_or_else(|| Arc::from(values), shared_all),
            uniform: uniform.is_some(),
            encoded: None,
            revision: next_revision(),
            made: false,
            hash: OnceLock::new(),
        }
    }

    pub(super) fn at(&self, column: u32, row: u32) -> T {
        self.values[(row * Self::SIDE + column) as usize]
    }

    /// Sets the value at `(column, row)`, as a value of its own.
    pub(super) fn set(&mut self, column: u32, row: u32, value: T) {
        self.set_many([(column, row, value)]);
    }

    /// Sets each value at its `(column, row)`, as values of its own: the values copied once, for
    /// however many are set.
    pub(super) fn set_many(&mut self, values: impl IntoIterator<Item = (u32, u32, T)>) {
        let mut changed = false;
        for (column, row, value) in values {
            let at = (row * Self::SIDE + column) as usize;
            let was = self.values[at];
            if was == value {
                continue;
            }
            if was == T::UNSAID {
                self.unsaid -= 1;
            } else if value == T::UNSAID {
                self.unsaid += 1;
            }
            if !changed && (self.uniform || Arc::get_mut(&mut self.values).is_none()) {
                self.values = Arc::from(&self.values[..]);
                self.uniform = false;
            }
            changed = true;
            Arc::get_mut(&mut self.values).expect("values of the tile's own")[at] = value;
        }
        if changed {
            self.encoded = None;
            self.revision = next_revision();
            self.names = OnceLock::new();
            self.hash = OnceLock::new();
        }
    }

    /// What tells its values from any others, alike in every program that holds the same.
    pub(super) fn hash(&self) -> [u8; 32] {
        *self
            .hash
            .get_or_init(|| *blake3::hash(&T::encode(&self.values)).as_bytes())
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
        let values = self
            .values
            .iter()
            .map(|&said| if said == T::UNSAID { value } else { said })
            .collect();
        Tile {
            made: self.made,
            ..Tile::of(values)
        }
    }

    /// The bytes the tile holds of its own: none for values it shares.
    pub(super) fn bytes(&self) -> u64 {
        if self.uniform {
            return 0;
        }
        (self.values.len() * size_of::<T>()) as u64
    }

    pub(super) fn names(&self) -> PaintNames {
        *self
            .names
            .get_or_init(|| T::names(&self.values).unwrap_or_default())
    }

    /// The tile a file holds, refused unless it is a tile of `T`.
    pub(super) fn decode(bytes: &[u8]) -> Result<Tile<T>, ContentProblem> {
        let side = Self::SIDE;
        let (_, pixels) = read_png(bytes, T::CHANNELS, Some((side, side)))?;
        let mut tile = Tile::of(T::decode(pixels));
        tile.encoded = Some(Arc::from(bytes));
        Ok(tile)
    }

    /// The tile's PNG: the file it came from while it is as it holds it, else encoded now.
    /// The tile as a picture kept on this machine alone, made fast rather than small.
    pub(super) fn kept_png(&self) -> Vec<u8> {
        encode_png(
            &T::encode(&self.values),
            Self::SIDE,
            Self::SIDE,
            T::CHANNELS,
            png::Compression::Fastest,
        )
    }

    pub(super) fn png(&self) -> Arc<[u8]> {
        match &self.encoded {
            Some(bytes) => bytes.clone(),
            None => Arc::from(encode_png(
                &T::encode(&self.values),
                Self::SIDE,
                Self::SIDE,
                T::CHANNELS,
                png::Compression::Balanced,
            )),
        }
    }
}

/// A tile's values, all `value`, as every tile all of it shares them while any does.
fn shared_all<T: Value>(value: T) -> Arc<[T]> {
    static SHARED: OnceLock<Mutex<HashMap<TypeId, Box<dyn Any + Send>>>> = OnceLock::new();
    let mut shared = SHARED
        .get_or_init(Mutex::default)
        .lock()
        .expect("the shared tile values");
    let of_type = shared
        .entry(TypeId::of::<T>())
        .or_insert_with(|| Box::new(BTreeMap::<T, Weak<[T]>>::new()))
        .downcast_mut::<BTreeMap<T, Weak<[T]>>>()
        .expect("shared values filed by their type");
    if let Some(values) = of_type.get(&value).and_then(Weak::upgrade) {
        return values;
    }
    of_type.retain(|_, values| values.strong_count() > 0);
    let side = Tile::<T>::SIDE as usize;
    let values: Arc<[T]> = Arc::from(vec![value; side * side]);
    of_type.insert(value, Arc::downgrade(&values));
    values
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
