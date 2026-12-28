//! Holding what reads a field to the places it asked for it at.

use std::sync::{Arc, Mutex, PoisonError};

use crate::core::math::{Pos, Rect};
use crate::core::units::Meters;

/// The places a part has asked for a field at so far. The part is made again for what changes there
/// alone, so what it reads elsewhere would go stale unseen: a field held to them
/// ([`super::ReadByPlace::held_to`]) fails on such a read. By default nobody's, which hold nothing.
#[derive(Clone, Default)]
pub struct PlacesAsked(Option<Arc<Asked>>);

#[derive(Clone, Default)]
struct Asked {
    places: Arc<Mutex<Vec<Rect<Meters>>>>,
    beside: f64,
    nearest_in: Option<Rect<Meters>>,
}

impl PlacesAsked {
    /// The same places, for a field that tells of a change as far as `by` round it.
    pub fn widened(&self, by: Meters) -> PlacesAsked {
        self.but(|asked| asked.beside += by.0)
    }

    /// The same places, for a field that reads outside `bounds` as at the nearest of its edges wherever
    /// it holds nothing there.
    pub fn nearest_in(&self, bounds: Rect<Meters>) -> PlacesAsked {
        self.but(|asked| asked.nearest_in = Some(bounds))
    }

    /// Whether all of `read` was asked for.
    pub fn hold(&self, read: Rect<Meters>) -> bool {
        self.any(|asked| {
            asked.min_x() <= read.min_x()
                && asked.min_y() <= read.min_y()
                && asked.max_x() >= read.max_x()
                && asked.max_y() >= read.max_y()
        })
    }

    /// Whether any of `read` was asked for.
    pub fn meet(&self, read: Rect<Meters>) -> bool {
        self.any(|asked| super::meet(asked, read))
    }

    /// Whether they are nobody's, so that a field may be read as a whole.
    pub fn are_nobodys(&self) -> bool {
        self.0.is_none()
    }

    pub(super) fn of_a_part() -> PlacesAsked {
        PlacesAsked(Some(Arc::default()))
    }

    pub(super) fn ask(&self, within: Rect<Meters>) {
        if let Some(Asked { places, .. }) = self.0.as_deref() {
            let mut asked = places.lock().unwrap_or_else(PoisonError::into_inner);
            if asked.last() != Some(&within) {
                asked.push(within);
            }
        }
    }

    fn any(&self, meets: impl Fn(Rect<Meters>) -> bool) -> bool {
        let Some(held) = self.0.as_deref() else {
            return true;
        };
        let mut asked = held.places.lock().unwrap_or_else(PoisonError::into_inner);
        let found = asked
            .iter()
            .rposition(|&place| meets(held.read_from(place)));
        // The next read most likely lies by this one.
        if let (Some(found), Some(last)) = (found, asked.len().checked_sub(1)) {
            asked.swap(found, last);
        }
        found.is_some()
    }

    fn but(&self, change: impl FnOnce(&mut Asked)) -> PlacesAsked {
        let mut asked = self.0.clone();
        if let Some(asked) = &mut asked {
            change(Arc::make_mut(asked));
        }
        PlacesAsked(asked)
    }
}

impl Asked {
    /// The ground a field tells whoever asked for `place` of.
    fn read_from(&self, place: Rect<Meters>) -> Rect<Meters> {
        let read = self.nearest_in.map_or(place, |bounds| {
            let (low, high) = (bounds.min(), bounds.max());
            let nearest = |at: Pos<Meters>| at.clamp(low, high);
            let at_edges = Rect::from_points([nearest(place.min()), nearest(place.max())]);
            place.union(&at_edges)
        });
        read.inflate(self.beside, self.beside)
    }
}
