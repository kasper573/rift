//! Where the designer has been, across all tabs, for going back there and forward again. It goes by
//! VS Code's rules: a step is a place rather than a page, going somewhere new drops what lay
//! forward, and what is gone or renamed is followed.

use crate::app::Editor;
use crate::landing::PagePlace;
use crate::project::EditViewpoint;
use crate::tabs::{EditorPage, TabId};

const MOST_KEPT: usize = 50;

#[derive(Clone, Debug)]
pub(crate) struct VisitedPlace {
    pub tab: TabId,
    pub page: EditorPage,
    pub place: Option<PagePlace>,
    pub left: EditViewpoint,
    pub scrolled: f32,
}

impl VisitedPlace {
    fn is(&self, other: &VisitedPlace) -> bool {
        self.page == other.page && self.place == other.place
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Visit {
    Anew,
    InPlaceOfTheLast,
    Again,
}

#[derive(Default)]
pub struct VisitedPlaces {
    places: Vec<VisitedPlace>,
    at: usize,
}

impl VisitedPlaces {
    pub fn can_go_back(&self) -> bool {
        self.at > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.at + 1 < self.places.len()
    }

    pub(crate) fn current(&mut self) -> Option<&mut VisitedPlace> {
        self.places.get_mut(self.at)
    }

    fn add(&mut self, place: VisitedPlace, visit: Visit) {
        match self.places.get_mut(self.at) {
            Some(last) if visit == Visit::InPlaceOfTheLast => *last = place,
            // The page itself is no other place than one on it.
            Some(last) if last.is(&place) || (last.page == place.page && place.place.is_none()) => {
                last.tab = place.tab;
            }
            None => self.places.push(place),
            Some(_) => {
                self.places.truncate(self.at + 1);
                self.places.push(place);
                let past = self.places.len().saturating_sub(MOST_KEPT);
                self.places.drain(..past);
                self.at = self.places.len() - 1;
            }
        }
    }

    pub(crate) fn drop_pages(&mut self, gone: impl Fn(&EditorPage) -> bool) {
        let before = self.places.iter().take(self.at + 1);
        let stay = before.filter(|place| !gone(&place.page)).count();
        self.places.retain(|place| !gone(&place.page));
        self.at = stay.saturating_sub(1);
        self.merge();
    }

    fn merge(&mut self) {
        let mut index = 1;
        while index < self.places.len() {
            if self.places[index].is(&self.places[index - 1]) {
                self.places.remove(index);
                if self.at >= index {
                    self.at -= 1;
                }
            } else {
                index += 1;
            }
        }
    }

    pub(crate) fn rename_pages(&mut self, renamed: impl Fn(&EditorPage) -> Option<EditorPage>) {
        for place in &mut self.places {
            if let Some(fresh) = renamed(&place.page) {
                place.place = None;
                place.left = EditViewpoint {
                    page: Some(fresh.clone()),
                    selection: fresh.selection(),
                    camera: None,
                };
                place.page = fresh;
            }
        }
        self.merge();
    }
}

impl Editor {
    pub(crate) fn note_where_it_stands(&mut self) {
        let left = self.viewpoint();
        let scrolled = self.form.scroll.stands();
        if let Some(current) = self.visited.current()
            && left.page.as_ref() == Some(&current.page)
        {
            current.left = left;
            current.scrolled = scrolled;
        }
    }

    pub(crate) fn visit(&mut self, place: Option<PagePlace>, visit: Visit) {
        let left = self.viewpoint();
        let Some((tab, page)) = self.tabs.front_tab().zip(left.page.clone()) else {
            return;
        };
        if visit == Visit::Again || page.makes_a_thing() {
            return;
        }
        let place = VisitedPlace {
            tab,
            page,
            place,
            left,
            scrolled: 0.0,
        };
        self.visited.add(place, visit);
    }

    pub fn go_back(&mut self) {
        if self.visited.can_go_back() {
            self.go_to(self.visited.at - 1);
        }
    }

    pub fn go_forward(&mut self) {
        if self.visited.can_go_forward() {
            self.go_to(self.visited.at + 1);
        }
    }

    fn go_to(&mut self, index: usize) {
        self.note_where_it_stands();
        let place = self.visited.places[index].clone();
        self.visited.at = index;
        self.show_page_in(place.tab, place.page);
        if let Some(at) = &place.place {
            self.unfold_page_to(at);
            self.form.landing.stand_as_left();
        }
        self.select(place.left.selection);
        self.views.restore_camera(place.left.camera);
        self.form.scroll.to(place.scrolled);
    }
}
