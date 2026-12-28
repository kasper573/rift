use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Cursor, Seek};
use std::sync::{Arc, LazyLock, Mutex};

use imbl::OrdMap;

use super::asked::ContentAsk;
use super::asset::AssetKind;
use super::built::{BuiltOfRows, pieces_of};
use super::gltf::{self, GltfImage, GltfInfo};
use super::load::{FileHash, FileHashes, Loading};
use super::report::{ContentProblem, ErrorPlace};
use super::table::Content;
use crate::core::derived::{self, DerivedKey};
use crate::core::units::Seconds;

pub struct ImageSizes(pub HashMap<String, (u32, u32)>);

/// What the loader learnt of every model, by its path from the game folder. One whose file is the same
/// after an edit is the very one it was.
pub struct GltfInfos(pub HashMap<String, Arc<GltfInfo>>);

impl Content {
    /// What the loader learnt of the model at `path`.
    pub fn model(&self, path: &str) -> Option<&GltfInfo> {
        self.note(|| ContentAsk::Model(path.into()));
        Some(self.at_hand::<GltfInfos>()?.0.get(path)?)
    }
}

impl BuiltOfRows for ImageSizes {
    const KEEPS_MORE: bool = true;

    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(&self.0)
    }
}

impl BuiltOfRows for GltfInfos {
    const KEEPS_MORE: bool = true;

    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(&self.0)
    }
}

/// What decoding a media file found: an image's size, a model's measure, a sound's length, nothing
/// more for a font, or why it does not decode.
type MediaCheck = Result<Decoded, MediaProblem>;

#[derive(Clone)]
enum Decoded {
    Plain,
    Image((u32, u32)),
    Model(Arc<GltfInfo>),
    Sound {
        lasts: Seconds,
        /// How loud it is at its loudest, where it was decoded whole: 1 is full.
        peak: Option<f32>,
    },
}

#[derive(Clone)]
struct MediaProblem {
    rule: &'static str,
    found: String,
    expected: &'static str,
}

/// Every media file a thorough load checks is decoded whole, as the game decodes it, so a file
/// damaged anywhere fails the load rather than showing nothing in play. A load to play, and a
/// file this build already checked as it is, are trusted: only what the game needs of them is
/// read. A file the earlier load held to as much is taken as that load found it.
pub fn check_media(loading: &mut Loading) {
    let mut paths: Vec<String> = loading.media().to_vec();
    paths.extend(loading.media_parts());
    let folder = loading.folder();
    let content = loading.content();
    let hashes = &content.built::<FileHashes>().0;
    let thorough = loading.thorough();
    let before = loading.earlier().cloned();
    let stands = |path: &String, earlier: &Content| {
        let was = earlier.built::<FileHashes>().0.get(path);
        was.is_some() && was == hashes.get(path)
    };
    let read = loading.read_earlier().cloned();
    let (kept, anew): (Vec<String>, Vec<String>) = paths
        .into_iter()
        .partition(|path| read.as_ref().is_some_and(|earlier| stands(path, earlier)));
    let mut checked: Vec<(String, MediaCheck)> = match &read {
        Some(earlier) => kept
            .into_iter()
            .map(|path| {
                let found = match (
                    earlier.built::<ImageSizes>().0.get(&path),
                    earlier.built::<GltfInfos>().0.get(&path),
                ) {
                    (Some(size), _) => Decoded::Image(*size),
                    (_, Some(info)) => Decoded::Model(info.clone()),
                    _ => Decoded::Plain,
                };
                (path, Ok(found))
            })
            .collect(),
        None => Vec::new(),
    };
    checked.extend(loading.each(anew, |path| {
        let trusted = !thorough || folder.checked(&path).is_some();
        let read = || match folder.read(&path) {
            Ok(bytes) if trusted => measure(&path, &bytes),
            Ok(bytes) => decode(&path, &bytes),
            Err(error) => Err(unreadable_file(error)),
        };
        let check = match hashes.get(&path) {
            Some(hashed) if trusted => measured(&path, &hashed.hash, read),
            Some(hashed) => remembered(&hashed.hash, read),
            None => read(),
        };
        (path, check)
    }));
    let mut sizes = HashMap::new();
    let mut models = HashMap::new();
    for (path, result) in checked {
        let heard = match &result {
            Ok(Decoded::Sound { peak, .. }) => Some(*peak),
            Ok(Decoded::Plain) if AssetKind::of(&path) == Some(AssetKind::Audio) => Some(None),
            _ => None,
        };
        let peak = heard.and_then(|found| loudest(hashes.get(&path), found));
        if let Some(peak) = peak.filter(|peak| *peak > FULL) {
            loading.file_warning(
                path.clone(),
                ContentProblem::new(
                    "too loud",
                    format!("{:.1} dB above full at its loudest", 20.0 * peak.log10()),
                    "a clip no louder than full",
                ),
            );
        }
        match result {
            Ok(Decoded::Image(size)) => {
                sizes.insert(path, size);
            }
            Ok(Decoded::Model(info)) => {
                for problem in image_problems(&path, &info, hashes) {
                    loading.file_error(path.clone(), ErrorPlace::WholeFile, problem);
                }
                let stood = before.as_ref().filter(|earlier| stands(&path, earlier));
                let stood = stood.and_then(|earlier| earlier.built::<GltfInfos>().0.get(&path));
                models.insert(path, stood.cloned().unwrap_or(info));
            }
            Ok(Decoded::Plain | Decoded::Sound { .. }) => {}
            Err(problem) => loading.file_error(
                path,
                ErrorPlace::WholeFile,
                ContentProblem::new(problem.rule, problem.found, problem.expected),
            ),
        }
    }
    loading.built(ImageSizes(sizes));
    loading.built(GltfInfos(models));
}

/// Reads what the game needs of every media file that differs from what the content held, trusting
/// each to be whole until a load has checked it.
pub fn measure_again(loading: &mut Loading) {
    let content = loading.content();
    let hashes = &content.built::<FileHashes>().0;
    let was = |path: &str| {
        let earlier = loading.earlier()?;
        earlier.built::<FileHashes>().0.get(path)
    };
    let differing: Vec<String> = (loading.media().iter())
        .filter(|path| AssetKind::of(path).is_some() && was(path) != hashes.get(*path))
        .cloned()
        .collect();
    if differing.is_empty() {
        return;
    }
    let folder = loading.folder();
    let measured = loading.each(differing, |path| {
        let read = || match folder.read(&path) {
            Ok(bytes) => measure(&path, &bytes),
            Err(error) => Err(unreadable_file(error)),
        };
        let found = match hashes.get(&path) {
            Some(held) => measured(&path, &held.hash, read),
            None => read(),
        };
        (path, found)
    });
    let mut sizes = content.built::<ImageSizes>().0.clone();
    let mut models = content.built::<GltfInfos>().0.clone();
    for (path, found) in measured {
        sizes.remove(&path);
        models.remove(&path);
        match found {
            Ok(Decoded::Image(size)) => {
                sizes.insert(path, size);
            }
            Ok(Decoded::Model(info)) => {
                models.insert(path, info);
            }
            Ok(Decoded::Plain | Decoded::Sound { .. }) => {}
            Err(problem) => loading.file_error(
                path,
                ErrorPlace::WholeFile,
                ContentProblem::new(problem.rule, problem.found, problem.expected),
            ),
        }
    }
    loading.built(ImageSizes(sizes));
    loading.built(GltfInfos(models));
}

/// The loudest a clip may be without its waves being cut, with room for how a sample rounds.
const FULL: f32 = 1.001;

/// How loud the clip that hashes to `hashed` is at its loudest: as `found` where the load decoded
/// it whole, else as this build found it when it last decoded a clip holding the same. A load
/// that trusts a clip reads only how long it is, and tells of one too loud all the same.
fn loudest(hashed: Option<&FileHash>, found: Option<f32>) -> Option<f32> {
    static PEAKS: LazyLock<Mutex<HashMap<String, Option<f32>>>> = LazyLock::new(Mutex::default);
    let (Some(FileHash { hash, .. }), Ok(mut peaks)) = (hashed, PEAKS.lock()) else {
        return found;
    };
    let key = || DerivedKey::of("loud clip", [hash.as_bytes()]);
    let store = derived::store();
    let known = peaks.get(hash).copied();
    let peak = match (found, known) {
        (None, Some(known)) => known,
        (None, None) => store.and_then(|store| serde_json::from_slice(&store.read(&key())?).ok()),
        (Some(peak), _) => {
            if peak > FULL
                && known != Some(Some(peak))
                && let (Some(store), Ok(bytes)) = (store, serde_json::to_vec(&peak))
            {
                store.write(&key(), &bytes);
            }
            Some(peak)
        }
    };
    peaks.insert(hash.clone(), peak);
    peak
}

/// What a model's images must be: PNG files that the game holds, never kept inside it,
/// so each is read at its own pace and only when the model is drawn.
fn image_problems(
    model: &str,
    info: &GltfInfo,
    held: &OrdMap<String, FileHash>,
) -> Vec<ContentProblem> {
    let mut problems = Vec::new();
    let embedded = info
        .images
        .iter()
        .filter(|image| **image == GltfImage::Embedded)
        .count();
    if embedded > 0 {
        problems.push(ContentProblem::new(
            "embedded image",
            format!(
                "{embedded} {} kept inside the model",
                if embedded == 1 { "image" } else { "images" }
            ),
            "the model's images as PNG files of the game, each named by its path from the model's folder",
        ));
    }
    for image in &info.images {
        let GltfImage::File(uri) = image else {
            continue;
        };
        let held = AssetKind::of(uri) == Some(AssetKind::Image)
            && path_from(model, uri).is_some_and(|path| held.contains_key(&path));
        if !held {
            problems.push(ContentProblem::new(
                "missing image",
                format!("the model names {uri}"),
                "a PNG file of the game, by its path from the model's folder",
            ));
        }
    }
    problems
}

/// The file of the game that `uri`, a path from the folder of the file at `from`, names: none where
/// it leads out of the game's folder.
pub fn path_from(from: &str, uri: &str) -> Option<String> {
    let mut path: Vec<&str> = from.split('/').collect();
    path.pop();
    for part in uri.split('/') {
        match part {
            "" => return None,
            "." => {}
            ".." => {
                path.pop()?;
            }
            part => path.push(part),
        }
    }
    Some(path.join("/"))
}

/// The files of the game the model at `path`, whose bytes hash to `hash`, draws with.
pub(super) fn pictures_of(
    path: &str,
    hash: &str,
    read: impl FnOnce() -> std::io::Result<Vec<u8>>,
) -> Vec<String> {
    let model = measured(path, hash, || match read() {
        Ok(bytes) => measure(path, &bytes),
        Err(error) => Err(unreadable_file(error)),
    });
    match model {
        Ok(Decoded::Model(info)) => drawn_with(path, &info).collect(),
        _ => Vec::new(),
    }
}

/// The path of every picture file the model at `model`, which `info` tells of, draws with.
pub(super) fn drawn_with(model: &str, info: &GltfInfo) -> impl Iterator<Item = String> {
    info.images.iter().filter_map(move |image| match image {
        GltfImage::Embedded => None,
        GltfImage::File(uri) => path_from(model, uri),
    })
}

/// How the file at `from` names the file at `to`: its path from the folder of the first.
pub fn uri_from(from: &str, to: &str) -> String {
    let from: Vec<&str> = from.split('/').collect();
    let to: Vec<&str> = to.split('/').collect();
    let folder = &from[..from.len() - 1];
    let shared = (folder.iter().zip(&to[..to.len() - 1]))
        .take_while(|(from, to)| from == to)
        .count();
    let up = folder[shared..].iter().map(|_| "..");
    let parts: Vec<&str> = up.chain(to[shared..].iter().copied()).collect();
    parts.join("/")
}

/// The files of the game the model at `model`, a glTF binary, draws with, each with its place among
/// the model's images: none for one that names no file of the game.
pub fn images_named(model: &str, bytes: &[u8]) -> Vec<(usize, String)> {
    let images = gltf::image_uris(bytes).into_iter().enumerate();
    images
        .filter_map(|(index, uri)| Some((index, path_from(model, &uri?)?)))
        .collect()
}

/// Decoding the same bytes again finds the same, so each is decoded once per process however often
/// a game is loaded, as the editor does on every edit.
fn remembered(hash: &str, decode: impl FnOnce() -> MediaCheck) -> MediaCheck {
    static DECODED: Remembered = LazyLock::new(Mutex::default);
    known_or(&DECODED, hash, decode)
}

/// Measuring the same bytes again finds the same, so a file a load trusts is read once per
/// process, by the load that first comes to it, and never again while it holds the same. A model's
/// measure is all a check decodes of it, so the one is the other.
fn measured(path: &str, hash: &str, measure: impl FnOnce() -> MediaCheck) -> MediaCheck {
    static MEASURED: Remembered = LazyLock::new(Mutex::default);
    match AssetKind::of(path) {
        Some(AssetKind::Model) => remembered(hash, measure),
        _ => known_or(&MEASURED, hash, measure),
    }
}

type Remembered = LazyLock<Mutex<HashMap<String, MediaCheck>>>;

fn known_or(known: &Remembered, hash: &str, find: impl FnOnce() -> MediaCheck) -> MediaCheck {
    if let Some(found) = known.lock().ok().and_then(|known| known.get(hash).cloned()) {
        return found;
    }
    let found = find();
    if let Ok(mut known) = known.lock() {
        known.insert(hash.to_owned(), found.clone());
    }
    found
}

/// The size in pixels of the image at `path` of `bytes`, hashed `hash` when known, when it
/// decodes.
pub(super) fn image_size(path: &str, hash: Option<&str>, bytes: &[u8]) -> Option<(u32, u32)> {
    match decoded(path, hash, bytes)? {
        Decoded::Image(size) => Some(size),
        _ => None,
    }
}

/// How long the sound at `path` of `bytes`, hashed `hash` when known, plays, when it reads.
pub(super) fn sound_length(path: &str, hash: Option<&str>, bytes: &[u8]) -> Option<Seconds> {
    match decoded(path, hash, bytes)? {
        Decoded::Sound { lasts, .. } => Some(lasts),
        _ => None,
    }
}

/// What the model at `path` of `bytes`, hashed `hash` when known, holds, when it reads.
pub fn gltf_info(path: &str, hash: Option<&str>, bytes: &[u8]) -> Option<GltfInfo> {
    match decoded(path, hash, bytes)? {
        Decoded::Model(info) => Some(Arc::unwrap_or_clone(info)),
        _ => None,
    }
}

fn decoded(path: &str, hash: Option<&str>, bytes: &[u8]) -> Option<Decoded> {
    let hash = hash.map_or_else(|| FileHash::of(bytes).hash, str::to_owned);
    remembered(&hash, || decode(path, bytes)).ok()
}

/// Why the media file at `path` of `bytes` does not decode, when it does not.
pub(super) fn problem_of(path: &str, bytes: &[u8]) -> Option<ContentProblem> {
    remembered(&FileHash::of(bytes).hash, || decode(path, bytes))
        .err()
        .map(|problem| ContentProblem::new(problem.rule, problem.found, problem.expected))
}

fn decode(path: &str, bytes: &[u8]) -> MediaCheck {
    match AssetKind::of(path) {
        Some(AssetKind::Image) => decode_png(bytes)
            .map(Decoded::Image)
            .map_err(unreadable_image),
        Some(AssetKind::Audio) => super::sound::decode(bytes)
            .map(|sound| Decoded::Sound {
                lasts: Seconds(sound.duration().as_secs_f32()),
                peak: Some(super::sound::peak(&sound)),
            })
            .map_err(unreadable_sound),
        Some(AssetKind::Model) => gltf::inspect(bytes)
            .map(|info| Decoded::Model(Arc::new(info)))
            .map_err(|found| MediaProblem {
                rule: "unreadable model",
                found,
                expected: "a glTF binary that validates",
            }),
        None => Ok(Decoded::Plain),
    }
}

/// What a media file this build's loader already checked finds, read only as far as the game
/// needs of it: an image's size or a sound's length from its header, a model's measure, nothing of
/// a font.
fn measure(path: &str, bytes: &[u8]) -> MediaCheck {
    match AssetKind::of(path) {
        Some(AssetKind::Image) => png_size(bytes)
            .map(Decoded::Image)
            .map_err(unreadable_image),
        Some(AssetKind::Audio) => super::sound::length(bytes.to_vec())
            .map(|lasts| Decoded::Sound { lasts, peak: None })
            .map_err(unreadable_sound),
        Some(AssetKind::Model) => decode(path, bytes),
        None => Ok(Decoded::Plain),
    }
}

fn unreadable_file(error: std::io::Error) -> MediaProblem {
    MediaProblem {
        rule: "unreadable file",
        found: error.to_string(),
        expected: "a readable file",
    }
}

fn unreadable_sound(error: kira::sound::FromFileError) -> MediaProblem {
    MediaProblem {
        rule: "unreadable sound",
        found: error.to_string(),
        expected: "a WAV or FLAC file of one or two channels that decodes",
    }
}

fn unreadable_image(found: String) -> MediaProblem {
    MediaProblem {
        rule: "unreadable image",
        found,
        expected: "a PNG that decodes",
    }
}

/// How many bytes the file at `path`, of `size` bytes that `held` reads, takes once decoded as a
/// check reads it: an image's pixels, read off its header; any other file its own bytes.
pub fn decoded_size<R: BufRead + Seek>(
    path: &str,
    size: usize,
    held: impl FnOnce() -> Option<R>,
) -> usize {
    let pixels = || {
        let reader = png::Decoder::new(held()?).read_info().ok()?;
        reader.output_buffer_size()
    };
    match AssetKind::of(path) {
        Some(AssetKind::Image) => pixels().unwrap_or(size),
        _ => size,
    }
}

fn png_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    let reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .map_err(|error| error.to_string())?;
    let info = reader.info();
    Ok((info.width, info.height))
}

fn decode_png(bytes: &[u8]) -> Result<(u32, u32), String> {
    let mut reader = png::Decoder::new(Cursor::new(bytes))
        .read_info()
        .map_err(|error| error.to_string())?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| "an image too large to decode".to_owned())?;
    let mut pixels = vec![0; size];
    let frame = reader
        .next_frame(&mut pixels)
        .map_err(|error| error.to_string())?;
    Ok((frame.width, frame.height))
}
