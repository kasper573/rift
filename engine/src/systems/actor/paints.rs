//! Where the paints of a body lie on its pieces: which of them each piece shows, and what the
//! pictures that mark them must be.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use bevy::math::Vec2;
use image::{DynamicImage, GrayImage};

use super::body::{BodyDef, BodyId, PieceTexture};
use super::model::ActorModel;
use super::pieces::{PieceId, Pieces};
use super::skeleton::TintName;
use crate::core::content::media::ImageSizes;
use crate::core::content::{
    BuiltOfRows, Content, FileHashes, ImageRef, Loading, RowCheck, gltf, pieces_of,
};

/// The paints each piece shows: those whose masks paint under the middle of any of its triangles,
/// as its models lay them on the picture. Only pieces of bodies that loaded show any.
#[derive(Default)]
pub struct ShownTints(HashMap<PieceId, (PaintedPiece, BTreeSet<TintName>)>);

impl BuiltOfRows for ShownTints {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        let pieces = content.built::<Pieces>();
        let identity = |piece: &PieceId| pieces.get(*piece).map(|entry| &entry.identity);
        pieces_of(self.0.iter().map(|(piece, shown)| (identity(piece), shown)))
    }
}

impl ShownTints {
    /// The paints `piece` shows.
    pub fn of(content: &Content, piece: PieceId) -> &BTreeSet<TintName> {
        static NONE: BTreeSet<TintName> = BTreeSet::new();
        let shown = &content.built::<ShownTints>().0;
        shown.get(&piece).map_or(&NONE, |(_, tints)| tints)
    }
}

/// The files that say which paints a piece shows, on every body that can wear it.
#[derive(Clone, Debug, Default, PartialEq)]
struct PaintedPiece {
    models: BTreeSet<String>,
    masks: BTreeSet<(TintName, String)>,
}

/// Finds the paints each piece shows, reading its models and masks, and refuses a mask that is no
/// grey picture: anew only for those the earlier load can't say of.
pub fn find_shown(loading: &mut Loading) {
    if !loading.any_differ::<BodyDef>() {
        loading.keep_built::<ShownTints>();
        return;
    }
    let content = loading.content();
    let folder = loading.folder();
    let before = loading
        .earlier()
        .filter(|earlier| earlier.has_built::<ShownTints>())
        .cloned();
    let hashes = &content.built::<FileHashes>().0;
    let alike = |path: &str| {
        let was = |earlier: &Content| earlier.built::<FileHashes>().0.get(path) == hashes.get(path);
        hashes.contains_key(path) && before.as_ref().is_some_and(was)
    };
    let bodies = loading.standing::<BodyDef>(&content);
    let mut painted: BTreeMap<PieceId, PaintedPiece> = BTreeMap::new();
    let models = bodies
        .iter()
        .filter_map(|(id, _)| ActorModel::loaded(&content, *id));
    for (id, piece) in models.flat_map(ActorModel::wardrobe) {
        let Some((_, paints)) = &piece.painted else {
            continue;
        };
        let of = painted.entry(id).or_default();
        of.models.extend(piece.files.iter().cloned());
        let masks = paints.iter().map(|at| (at.paint.clone(), at.mask.clone()));
        of.masks.extend(masks);
    }
    let pieces = content.built::<Pieces>();
    let kept = |id: PieceId, piece: &PaintedPiece| {
        let earlier = before.as_ref()?;
        let identity = &pieces.get(id)?.identity;
        let was = earlier.built::<Pieces>().identified(identity)?;
        let (files, tints) = earlier.built::<ShownTints>().0.get(&was)?;
        let masks = piece.masks.iter().map(|(_, mask)| mask);
        let same = files == piece && piece.models.iter().chain(masks).all(|file| alike(file));
        same.then(|| tints.clone())
    };
    let mut shown: HashMap<PieceId, (PaintedPiece, BTreeSet<TintName>)> = HashMap::new();
    let mut anew = Vec::new();
    for (id, piece) in painted {
        match kept(id, &piece) {
            Some(tints) => {
                shown.insert(id, (piece, tints));
            }
            None => anew.push((id, piece)),
        }
    }
    let named: BTreeSet<&str> = bodies
        .iter()
        .flat_map(|(_, body)| masks_of(body))
        .map(|(_, mask, _)| mask.as_str())
        .filter(|mask| !alike(mask))
        .chain(
            anew.iter()
                .flat_map(|(_, piece)| piece.masks.iter().map(|(_, mask)| mask.as_str())),
        )
        .collect();
    let pictures: HashMap<&str, Option<GrayImage>> = loading
        .each(named.into_iter().collect(), |path| {
            let bytes = folder.read(path).ok()?;
            let picture = image::load_from_memory(&bytes).ok()?;
            Some((path, grey(picture)))
        })
        .into_iter()
        .flatten()
        .collect();
    let read = loading.each(anew.iter().collect(), |(id, piece)| {
        let models = piece.models.iter();
        let spots: Vec<Vec2> = models
            .filter_map(|model| folder.read(model).ok())
            .filter_map(|bytes| gltf::triangle_spots(&bytes).ok())
            .flatten()
            .collect();
        let paints = |mask: &str| {
            let picture = pictures.get(mask).and_then(Option::as_ref);
            picture.is_some_and(|picture| spots.iter().any(|spot| paints_at(picture, *spot)))
        };
        let tints = piece.masks.iter().filter(|(_, mask)| paints(mask));
        let tints = tints.map(|(tint, _)| tint.clone()).collect();
        (*id, (piece.clone(), tints))
    });
    shown.extend(read);
    for (id, body) in &bodies {
        check_masks(loading, &content, *id, body, &pictures);
    }
    loading.built(ShownTints(shown));
}

/// Every mask a body names is a grey picture the size of the one it lies on.
fn check_masks(
    loading: &mut Loading,
    content: &Content,
    id: BodyId,
    body: &BodyDef,
    pictures: &HashMap<&str, Option<GrayImage>>,
) {
    let sizes = &content.built::<ImageSizes>().0;
    let mut check = RowCheck::default();
    for (at, mask, lies_on) in masks_of(body) {
        let texture = lies_on.and_then(|texture| sizes.get(texture.as_str()));
        let sized = sizes.get(mask.as_str());
        let coloured = matches!(pictures.get(mask.as_str()), Some(None));
        let fits = texture.is_none() || sized.is_none() || texture == sized;
        if fits && !coloured {
            continue;
        }
        let found = match sized.filter(|_| !coloured) {
            Some((width, height)) => format!("a picture of {width} × {height}"),
            None => "a picture in colour".to_owned(),
        };
        let expected = match texture.or(sized) {
            Some((width, height)) => format!(
                "a grey picture of {width} × {height}, like the texture it lies on, white where \
                 it is painted"
            ),
            None => "a grey picture, white where it is painted".to_owned(),
        };
        check.error(at, "no mask", found, expected);
    }
    loading.row_errors(id, check);
}

/// Every mask `body` names, with where it does and the picture it lies on.
fn masks_of(body: &BodyDef) -> Vec<(String, &ImageRef, Option<&ImageRef>)> {
    let paints = body.paints.iter().filter_map(|(paint, of)| {
        let at = format!("/paints/{paint}/mask");
        Some((at, of.mask.as_ref()?, body.texture.as_ref()))
    });
    let pieces = body.pieces().flat_map(|(group, key, piece)| {
        let lies_on = match &piece.texture {
            Some(PieceTexture::Picture(picture)) => Some(picture),
            _ => None,
        };
        piece.masks.iter().map(move |(paint, mask)| {
            let at = format!("/wardrobe/{group}/pieces/{key}/masks/{paint}");
            (at, mask, lies_on)
        })
    });
    paints.chain(pieces).collect()
}

/// `picture` where it holds no colour.
fn grey(picture: DynamicImage) -> Option<GrayImage> {
    if !picture.color().has_color() {
        return Some(picture.into_luma8());
    }
    let coloured = picture.to_rgb8();
    let mut grey = GrayImage::new(coloured.width(), coloured.height());
    for (pixel, seen) in grey.pixels_mut().zip(coloured.pixels()) {
        let [red, green, blue] = seen.0;
        if red != green || green != blue {
            return None;
        }
        pixel.0 = [red];
    }
    Some(grey)
}

/// Whether `mask` paints at `spot` on it, as the texture coordinates of a mesh name it: past
/// halfway.
fn paints_at(mask: &GrayImage, spot: Vec2) -> bool {
    let (width, height) = mask.dimensions();
    let across = |at: f32, size: u32| ((at.rem_euclid(1.0) * size as f32) as u32).min(size - 1);
    mask.get_pixel(across(spot.x, width), across(spot.y, height))
        .0[0]
        >= 128
}
