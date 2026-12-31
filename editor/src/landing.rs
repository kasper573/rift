//! Opening a page at a place of its file: the page comes scrolled to the field, the row or the
//! step there, which stays marked until the designer goes on.

use engine::core::content::locate::unescape;
use engine::core::content::{RULES_FILE, SETTINGS_FILE, fields_file, table_of};
use engine::field;
use engine::systems::GameSettings;
use engine::systems::registry;
use ui::controls;
use ui::egui::layers::ShapeIdx;
use ui::egui::{self, Align, InputState, Key, Painter, Pos2, Rangef, Rect, Shape, Ui, Vec2};
use ui::link::LinkPress;

use crate::app::Editor;
use crate::project::files::content_holding;
use crate::project::scene_file;
use crate::row_form;
use crate::rules;
use crate::scene_graph;
use crate::tabs::{EditorPage, page_in_front};
use crate::views::area::problems;
use crate::views::spreadsheet;
use crate::visited::Visit;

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
    nearest: Option<DrawnPart>,
    /// What was drawn nearest the place in the pass before.
    before: Option<DrawnPart>,
    turning: PageTurning,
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
    ring: DrawnRing,
    /// For how many passes it has stood where it does.
    still: u32,
}

/// The ring that marks a part, taken off once a part nearer the place is marked.
struct DrawnRing {
    painter: Painter,
    shape: ShapeIdx,
}

impl DrawnRing {
    fn round(ui: &Ui, rect: Rect) -> DrawnRing {
        let painter = ui.painter().clone();
        let shape = painter.add(controls::ring(rect, controls::RADIUS, controls::FOCUS));
        DrawnRing { painter, shape }
    }

    fn take_off(&self) {
        self.painter.set(self.shape, Shape::Noop);
    }
}

/// How long a part must stand where it does before the page has come to it: what is above it may
/// still be finding its height.
const STILL: u32 = 3;

/// How much of the page shows round a place it turned to because that was out of sight.
const AROUND: f32 = 24.0;

/// Turns a page to what is drawn on it. A page asked to turn is drawn once more where it stood, and
/// one asked again in that pass would turn as far a second time.
#[derive(Clone, Debug, Default)]
struct PageTurning {
    asked: Option<u64>,
}

impl PageTurning {
    fn to(&mut self, ui: &Ui, rect: Rect, align: Option<Align>) {
        let pass = ui.ctx().cumulative_pass_nr();
        if self.asked.is_none_or(|asked| asked + 1 != pass) {
            self.asked = Some(pass);
            ui.scroll_to_rect_animation(rect, align, egui::style::ScrollAnimation::none());
        }
        ui.ctx().request_repaint();
    }
}

/// Something new on a page, brought in sight once and followed until it stands still. What moves
/// it out of sight after that is its user's own doing.
#[derive(Clone, Debug, Default)]
pub(crate) struct ComesInSight {
    pass: Option<u64>,
    at: Pos2,
    still: u32,
    turning: PageTurning,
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
        self.still = if stood { self.still + 1 } else { 0 };
        self.pass = Some(pass);
        self.at = rect.min;
        self.turning.to(ui, rect, None);
    }
}

#[derive(Default)]
pub(crate) struct PageScroll {
    stands: f32,
    goal: Option<f32>,
    /// For how many frames the goal has been out of reach: a page is as long as what it has drawn so
    /// far.
    short: u32,
}

const LAID_OUT_WITHIN: u32 = 10;

impl PageScroll {
    pub fn stands(&self) -> f32 {
        self.goal.unwrap_or(self.stands)
    }

    pub fn to(&mut self, goal: f32) {
        *self = PageScroll {
            goal: Some(goal),
            ..PageScroll::default()
        };
    }

    pub fn goal(&self) -> Option<f32> {
        self.goal
    }

    pub fn drawn(&mut self, ui: &Ui, at: f32) {
        self.stands = at;
        self.short += 1;
        let reached = |goal: f32| (goal - at).abs() < 1.0;
        self.goal = (self.goal).filter(|goal| !reached(*goal) && self.short < LAID_OUT_WITHIN);
        if self.goal.is_some() {
            ui.ctx().request_repaint();
        }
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

    pub(crate) fn stand_as_left(&mut self) {
        self.arrived = true;
    }

    /// Whether the page has come to the place it was opened at.
    pub(crate) fn has_arrived(&self) -> bool {
        self.arrived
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

    /// Tells that the part of `file` at `path` was drawn in `rect`, its own edge or [`around`] what
    /// has none: within a list or an object, each part before the whole.
    pub fn drawn(&mut self, ui: &Ui, file: &str, path: &str, rect: Rect) {
        self.drawn_with(ui, file, path, (rect, rect));
    }

    /// Tells the same of a part that is marked round `marked` alone and takes up all of `whole`.
    pub(crate) fn drawn_with(
        &mut self,
        ui: &Ui,
        file: &str,
        path: &str,
        (marked, whole): (Rect, Rect),
    ) {
        let Some(place) = &self.place else {
            return;
        };
        if fields_file(file) != place.file || !leads_to(path, &unescape(&place.pointer)) {
            return;
        }
        self.come_to(ui, path.len(), marked, whole);
    }

    /// Brings what was drawn in `whole`, `depth` deep in the file, in sight and marks it round
    /// `rect`, unless something deeper was drawn in this pass.
    fn come_to(&mut self, ui: &Ui, depth: usize, rect: Rect, whole: Rect) {
        let pass = ui.ctx().cumulative_pass_nr();
        self.found = true;
        match &self.nearest {
            Some(nearest) if nearest.pass == pass => {
                if nearest.depth >= depth {
                    return;
                }
                nearest.ring.take_off();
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
            ring: DrawnRing::round(ui, rect),
            still,
        });
        if self.arrived {
            return;
        }
        self.arrived = still >= STILL;
        let (shown, align) = if self.only_out_of_sight {
            (from_its_top(ui, rect, whole), None)
        } else {
            (rect, Some(Align::Center))
        };
        self.turning.to(ui, shown, align);
    }

    /// Tells that the page selected what is at the place, as it does a thing in the world.
    fn selected(&mut self) {
        self.found = true;
    }

    /// Lets go of the place once the designer goes on: a press anywhere after the page came to it,
    /// or the keyboard moved to a control, which is marked as this was. A turn of the wheel leaves it
    /// marked, and the page where the wheel takes it.
    pub fn end_with(&mut self, ctx: &egui::Context) {
        self.arrived |= ctx.input(|i| i.smooth_scroll_delta != Vec2::ZERO);
        let goes_on =
            |input: &InputState| input.pointer.any_pressed() || input.key_pressed(Key::Tab);
        if self.place.is_some() && ctx.input(goes_on) {
            self.leave();
        }
    }
}

/// What the page shows of a part marked round `marked` that takes up all of `whole`: as much of it
/// from its top down as the page has room for.
fn from_its_top(ui: &Ui, marked: Rect, whole: Rect) -> Rect {
    let down = marked.union(whole).y_range().expand(AROUND);
    let room = ui.clip_rect().height();
    let down = Rangef::new(down.min, down.max.min(down.min + room));
    Rect::from_x_y_ranges(marked.x_range().expand(AROUND), down)
}

/// Whether what is at `path` holds what is at `pointer`, or is it.
fn leads_to(path: &str, pointer: &str) -> bool {
    !path.is_empty()
        && pointer
            .strip_prefix(path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Where a part drawn in `rect` that has no edge of its own is marked, clear of what it holds.
pub(crate) fn around(rect: Rect) -> Rect {
    rect.expand2(Vec2::new(4.0, 2.0))
}

impl Editor {
    /// Opens the page `place` is on, there, `apart` in a tab of its own.
    pub fn open_at(&mut self, place: &PagePlace, apart: bool) {
        let Some(page) = page_of(place) else {
            return;
        };
        let visit = if !apart && self.tabs.in_front() == Some(&page) {
            self.note_where_it_stands();
            Visit::Anew
        } else {
            Visit::InPlaceOfTheLast
        };
        self.follow(LinkPress { apart }, |editor| {
            editor.open_page(page.clone());
        });
        self.visit(Some(place.clone()), visit);
        self.unfold_page_to(place);
    }

    pub(crate) fn unfold_page_to(&mut self, place: &PagePlace) {
        let Some(page) = page_of(place) else {
            return;
        };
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
                    .and_then(|project| rules::split(project, &place.file, &place.pointer));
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
                .filter(|table| rules::TABLES.contains(table))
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
