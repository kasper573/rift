//! The pictures the pointer is drawn as: one for each of the engine's slots, and those the labours
//! of the game bring.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use strum::{IntoStaticStr, VariantArray};

use super::slots::{InterfaceSettings, Slots, of};
use crate::core::content::media::ImageSizes;
use crate::core::content::{
    BuiltOfRows, Content, ImageRef, Loading, RowCheck, SchemaMark, laid_as_value, pieces_of, serial,
};
use crate::systems::resource::work::WorkDef;

/// A picture the pointer is drawn as.
#[derive(JsonSchema, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub struct CursorPicture {
    /// The picture of the pointer, of any size.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub picture: ImageRef,
    /// The pixel of the picture that does the pointing, from the top left.
    #[schemars(extend("default" = [0, 0]))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    #[schemars(transform = SchemaMark::Unit.with("px"))]
    pub point: [u16; 2],
}

/// What a click where the pointer is would do, as the pointer shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum CursorShape {
    Default,
    Pointer,
    Grab,
    Grabbing,
    Resize,
    Walk,
    WalkHeld,
    Enter,
    Attack,
    PickUp,
    Talk,
    Use,
    Open,
    Read,
    Target,
}

/// One of the pictures the pointer is drawn as in this game: its place among [`Cursors`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(transparent)]
pub struct CursorId(u32);

/// Every picture the pointer is drawn as: the slots', then those only labours name.
pub struct Cursors(Vec<Option<CursorPicture>>);

impl BuiltOfRows for Cursors {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        pieces_of(self.0.iter().enumerate())
    }
}

impl Cursors {
    pub fn iter(&self) -> impl Iterator<Item = (CursorId, &CursorPicture)> {
        self.0
            .iter()
            .enumerate()
            .filter_map(|(place, cursor)| Some((CursorId(place as u32), cursor.as_ref()?)))
    }

    /// Which of them `picture` is.
    pub fn of(&self, picture: &CursorPicture) -> Option<CursorId> {
        self.iter()
            .find(|(_, cursor)| *cursor == picture)
            .map(|(id, _)| id)
    }
}

impl CursorId {
    pub fn get(self, content: &Content) -> &CursorPicture {
        content.built::<Cursors>().0[self.0 as usize]
            .as_ref()
            .expect("a cursor is only named where the game has it")
    }

    /// The slot it fills, where it fills one.
    pub fn shape(self) -> Option<CursorShape> {
        CursorShape::VARIANTS.get(self.0 as usize).copied()
    }

    /// What tells the picture from the game's others: its slot, or the picture of one only a
    /// labour names.
    pub fn told(self, content: &Content) -> &str {
        match self.shape() {
            Some(shape) => shape.into(),
            None => self.get(content).picture.as_str(),
        }
    }
}

impl CursorShape {
    pub fn id(self) -> CursorId {
        CursorId(self as u32)
    }
}

/// Lists every picture the pointer is drawn as.
pub fn list(loading: &mut Loading) {
    let content = loading.content();
    let slots = &of(&content).cursors;
    let mut cursors: Vec<Option<CursorPicture>> = CursorShape::VARIANTS
        .iter()
        .map(|&shape| slots.get(shape).cloned())
        .collect();
    let labours = content.table::<WorkDef>().rows();
    for own in labours.filter_map(|work| work.cursor.as_ref()) {
        if !cursors.contains(&Some(own.clone())) {
            cursors.push(Some(own.clone()));
        }
    }
    loading.built(Cursors(cursors));
}

pub(super) fn check_cursors(
    content: &Content,
    interface: &InterfaceSettings,
    check: &mut RowCheck,
) {
    for &shape in CursorShape::VARIANTS {
        if let Some(cursor) = interface.cursors.get(shape) {
            let name: &str = shape.into();
            cursor.check(content, &format!("/interface/cursors/{name}"), check);
        }
    }
}

impl CursorPicture {
    /// Refuses a point that isn't one of the picture's.
    pub fn check(&self, content: &Content, pointer: &str, check: &mut RowCheck) {
        let sizes = content.built::<ImageSizes>();
        let Some(&(width, height)) = sizes.0.get(self.picture.as_str()) else {
            return;
        };
        let [x, y] = self.point;
        if u32::from(x) >= width || u32::from(y) >= height {
            check.error(
                format!("{pointer}/point"),
                "point outside the picture",
                format!("the point ({x}, {y}) lies outside a picture of {width} × {height}"),
                "a pixel of the picture",
            );
        }
    }
}
