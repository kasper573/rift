//! Opening a page at a place of its file: the page comes scrolled to the field, the row or the
//! step there, which stays marked until the designer goes on.

use engine::core::content::locate::unescape;
use engine::core::content::{RULES_FILE, SETTINGS_FILE, fields_file, table_of};
use engine::field;
use engine::systems::GameSettings;
use engine::systems::registry;
use ui::egui::{self, Align, Pos2, Rect, StrokeKind, Ui, Vec2};
use ui::ink;

use crate::app::Editor;
use crate::project::files::content_holding;
use crate::project::scene_file;
use crate::row_form;
use crate::rules;
use crate::scene_graph;
use crate::tabs::{EditorPage, page_in_front};
use crate::views::area::problems;
use crate::views::spreadsheet;

/// A place in a file of the game: a pointer into its JSON, empty for the file as a whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PagePlace {
    pub file: String,
    pub pointer: String,
}

/// The place the page in front was opened at. Whatever draws a part of the file tells of it with
/// [`PageLanding::drawn`], and what is drawn nearest the place is brought in sight and marked.
#[derive(Default)]
pub struct PageLanding {
    place: Option<PagePlace>,
    /// The heading of the page it was opened under, where the place is the file as a whole.
    heading: Option<&'static str>,
    nearest: Option<DrawnPart>,
    /// What was drawn nearest the place in the pass before.
    before: Option<DrawnPart>,
    /// Whether the page turns to the place only where it is out of sight.
    only_out_of_sight: bool,
    /// Whether the page has shown or selected anything at the place.
    found: bool,
    arrived: bool,
}

/// What was drawn nearest a place, in one pass of the interface.
struct DrawnPart {
    pass: u64,
    depth: usize,
    rect: Rect,
    /// For how many passes it has stood where it does.
    still: u32,
}

/// How long a part must stand where it does before the page has come to it: what is above it may
/// still be finding its height.
const STILL: u32 = 3;

/// How much of the page shows round a place it turned to because that was out of sight.
const AROUND: f32 = 24.0;

/// Something new on a page, brought in sight once and followed until it stands still. What moves
/// it out of sight after that is its user's own doing.
#[derive(Clone, Debug, Default)]
pub(crate) struct ComesInSight {
    pass: Option<u64>,
    at: Pos2,
    still: u32,
}

impl ComesInSight {
    pub fn was_drawn(&self) -> bool {
        self.pass.is_some()
    }

    /// Whether the page has come to it.
    pub fn arrived(&self) -> bool {
        self.still >= STILL
    }

    /// Tells that it was drawn in `rect`: of several in one pass, the first is where it is.
    pub fn drawn(&mut self, ui: &Ui, rect: Rect) {
        let pass = ui.ctx().cumulative_pass_nr();
        if self.arrived() || self.pass == Some(pass) {
            return;
        }
        let stood = self.pass.is_some() && self.at.distance(rect.min) < 1.0;
        *self = ComesInSight {
            pass: Some(pass),
            at: rect.min,
            still: if stood { self.still + 1 } else { 0 },
        };
        ui.scroll_to_rect_animation(rect, None, egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }
}

impl PageLanding {
    pub(crate) fn at(&mut self, place: PagePlace) {
        *self = PageLanding {
            place: Some(place),
            ..PageLanding::default()
        };
    }

    /// Has the page come to `place` if that is out of sight, and stay as it is if not.
    pub(crate) fn in_sight(&mut self, place: PagePlace) {
        self.at(place);
        self.only_out_of_sight = true;
    }

    /// Has the page come to its heading `title`, once it is opened at a file as a whole.
    pub(crate) fn under(&mut self, title: &'static str) {
        self.heading = Some(title);
    }

    pub(crate) fn leave(&mut self) {
        *self = PageLanding::default();
    }

    /// The place the page was opened at, whether or not the page has come to it.
    pub fn place(&self) -> Option<&PagePlace> {
        self.place.as_ref()
    }

    /// The place the page came to, and where the window shows what is marked there: nowhere for a
    /// thing in the world, which its page selects instead. None as long as the page has nothing to
    /// show for the place it was opened at.
    pub fn marked(&self) -> Option<(&PagePlace, Option<Rect>)> {
        let place = self.place.as_ref().filter(|_| self.found)?;
        Some((place, self.nearest.as_ref().map(|part| part.rect)))
    }

    /// Tells that the part of `file` at `path` was drawn in `rect`: within a list or an object,
    /// each part before the whole.
    pub fn drawn(&mut self, ui: &Ui, file: &str, path: &str, rect: Rect) {
        let Some(place) = &self.place else {
            return;
        };
        if fields_file(file) != place.file || !leads_to(path, &unescape(&place.pointer)) {
            return;
        }
        self.come_to(ui, path.len(), rect);
    }

    /// Tells that the heading `title` of the page of `file` was drawn in `rect`.
    pub(crate) fn headed(&mut self, ui: &Ui, file: &str, title: &str, rect: Rect) {
        let of_page = |place: &PagePlace| fields_file(file) == place.file;
        if self.heading == Some(title) && self.place.as_ref().is_some_and(of_page) {
            self.come_to(ui, 0, rect);
        }
    }

    /// Brings what was drawn in `rect`, `depth` deep in the file, in sight and marks it, unless
    /// something deeper was drawn in this pass.
    fn come_to(&mut self, ui: &Ui, depth: usize, rect: Rect) {
        let pass = ui.ctx().cumulative_pass_nr();
        self.found = true;
        match &self.nearest {
            Some(nearest) if nearest.pass == pass => {
                if nearest.depth >= depth {
                    return;
                }
            }
            _ => self.before = self.nearest.take(),
        }
        let stood = (self.before.as_ref())
            .filter(|before| before.depth == depth && before.rect.min.distance(rect.min) < 1.0);
        let still = stood.map_or(0, |before| before.still + 1);
        self.nearest = Some(DrawnPart {
            pass,
            depth,
            rect,
            still,
        });
        mark(ui, rect);
        if self.arrived {
            return;
        }
        self.arrived = still >= STILL;
        let (shown, align) = if self.only_out_of_sight {
            (rect.expand(AROUND), None)
        } else {
            (rect, Some(Align::Center))
        };
        ui.scroll_to_rect_animation(shown, align, egui::style::ScrollAnimation::none());
        ui.ctx().request_repaint();
    }

    /// Tells that the page selected what is at the place, as it does a thing in the world.
    fn selected(&mut self) {
        self.found = true;
    }

    /// Lets go of the place once the designer goes on: a press anywhere after the page came to it.
    /// A turn of the wheel leaves it marked, and the page where the wheel takes it.
    pub fn end_with(&mut self, ctx: &egui::Context) {
        self.arrived |= ctx.input(|i| i.smooth_scroll_delta != Vec2::ZERO);
        if self.place.is_some() && ctx.input(|i| i.pointer.any_pressed()) {
            self.leave();
        }
    }
}

/// Whether what is at `path` holds what is at `pointer`, or is it.
fn leads_to(path: &str, pointer: &str) -> bool {
    !path.is_empty()
        && pointer
            .strip_prefix(path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

fn mark(ui: &Ui, rect: Rect) {
    let around = rect.expand2(Vec2::new(4.0, 2.0));
    ui.painter()
        .rect_stroke(around, 0.0, (1.5, ink::GOLD), StrokeKind::Inside);
    let bar = Rect::from_min_size(around.min, Vec2::new(3.0, around.height()));
    ui.painter().rect_filled(bar, 0.0, ink::RUBRIC);
}

impl Editor {
    /// Opens the page of the file `place` is in under its heading `title`.
    pub fn open_under(&mut self, place: &PagePlace, title: &'static str) {
        self.open_at(place, false);
        self.form.landing.under(title);
    }

    /// Opens the page `place` is on, there, `apart` in a tab of its own.
    pub fn open_at(&mut self, place: &PagePlace, apart: bool) {
        let Some(page) = page_of(place) else {
            return;
        };
        if apart {
            self.open_page_apart(page.clone());
        } else {
            self.open_page(page.clone());
        }
        self.form.landing.at(place.clone());
        let thing = content_holding(&place.file).unwrap_or(&place.file);
        let node = scene_graph::node_pointer(&place.pointer);
        if place.file == scene_file(thing) && !node.is_empty() {
            problems::select_node(self, thing, &node);
            self.form.landing.selected();
            return;
        }
        row_form::unfold_to(self, thing, &place.pointer);
        match &page {
            EditorPage::Spreadsheet { table } => {
                let of_row = self
                    .project
                    .as_ref()
                    .filter(|_| rules::lists(table))
                    .and_then(|project| rules::split(project, &place.pointer));
                let (key, within) = match &of_row {
                    Some((path, within)) => (path.as_str(), *within),
                    None => (thing, place.pointer.as_str()),
                };
                let column = spreadsheet::column_at(self, table, within);
                spreadsheet::select_cell(self, table, Some(key), column);
            }
            EditorPage::Row { key, .. } => {
                row_form::unfold_to(self, key, &place.pointer);
            }
            _ => {}
        }
    }
}

impl Editor {
    /// Has the page in front show the first of `places` it is about.
    pub(crate) fn show_in_front(&mut self, places: Vec<PagePlace>) {
        self.form.landing.leave();
        let Some(front) = page_in_front(self) else {
            return;
        };
        let shown = places.into_iter().find(|place| {
            let thing = content_holding(&place.file).unwrap_or(&place.file);
            front.shows(thing) || page_of(place).as_ref() == Some(&front)
        });
        let Some(place) = shown else {
            return;
        };
        let thing = content_holding(&place.file).unwrap_or(&place.file);
        let around = place.pointer.rsplit_once('/').map(|(around, _)| around);
        if let Some(around) = around.filter(|around| !around.is_empty()) {
            row_form::unfold_to(self, thing, around);
        }
        self.form.landing.in_sight(place);
    }
}

fn page_of(place: &PagePlace) -> Option<EditorPage> {
    if place.file == SETTINGS_FILE {
        return Some(
            if leads_to(field!(GameSettings, interface), &place.pointer) {
                EditorPage::Interface
            } else if leads_to(field!(GameSettings, controls), &place.pointer) {
                EditorPage::Controls
            } else {
                EditorPage::Game
            },
        );
    }
    if place.file == RULES_FILE {
        let table = place.pointer.split('/').nth(1)?;
        return Some(EditorPage::Spreadsheet {
            table: Some(table)
                .filter(|table| rules::lists(table))
                .unwrap_or(rules::TABLES[0])
                .to_owned(),
        });
    }
    if let Some(table) = registry().default_of(&place.file) {
        return Some(EditorPage::Row {
            table: table.to_owned(),
            key: place.file.clone(),
        });
    }
    let thing = content_holding(&place.file)?;
    Some(EditorPage::for_row(table_of(thing)?, thing))
}
