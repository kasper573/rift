//! A table of many things: a row each under a heading a column, the name of each row kept in sight
//! while the rest scrolls, with cells marked by a press, a drag or the arrows, columns sorted and
//! moved by their headings, and a handle at the corner of the marked cells that fills more of them.

use std::ops::RangeInclusive;

use egui::{
    Align2, Color32, CursorIcon, Id, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextureId,
    Ui, UiBuilder, Vec2, WidgetInfo, WidgetType,
};

use crate::face::TextRole;
use crate::{controls, ink, link, paint, theme};

/// How tall a row is.
pub const ROW: f32 = 30.0;
const HEADINGS: f32 = 30.0;
/// The room between a cell's edge and what it holds.
const INSET: f32 = 9.0;
const HANDLE: f32 = 7.0;
const SWATCH: Vec2 = Vec2::new(26.0, 16.0);
const PICTURE: f32 = 20.0;
/// How far a heading is dragged before it moves its column rather than sorting by it.
const HELD: f32 = 6.0;

pub struct GridColumn {
    pub id: String,
    pub title: String,
    pub about: Option<String>,
    pub width: f32,
    /// Whether its cells end at its right edge, as numbers do.
    pub ends: bool,
}

/// What a cell shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GridCell {
    pub text: String,
    /// Whether what it shows comes from something under the row's thing.
    pub inherited: bool,
    /// What it would hold once what is being typed is taken.
    pub becomes: Option<String>,
    /// Whether the corner is marked: what it becomes is not quite what was worked out.
    pub cornered: bool,
    /// Whether the row's thing can't have what the column holds.
    pub barred: bool,
    /// The colours it holds, each shown before its text.
    pub colors: Vec<Color32>,
    /// A square picture shown before its text: its texture, and the part of that it is.
    pub picture: Option<(TextureId, Rect)>,
}

/// The cells between two corners, a row and a column each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GridRange {
    pub from: [usize; 2],
    pub to: [usize; 2],
}

impl GridRange {
    pub fn one(at: [usize; 2]) -> GridRange {
        GridRange { from: at, to: at }
    }

    pub fn rows(self) -> RangeInclusive<usize> {
        self.from[0].min(self.to[0])..=self.from[0].max(self.to[0])
    }

    pub fn columns(self) -> RangeInclusive<usize> {
        self.from[1].min(self.to[1])..=self.from[1].max(self.to[1])
    }

    pub fn holds(self, row: usize, column: usize) -> bool {
        self.rows().contains(&row) && self.columns().contains(&column)
    }
}

/// What was done to a table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridAct {
    /// The heading of a column was pressed: of the names where there is none.
    Sort(Option<usize>),
    OpenHeading(usize),
    MoveColumn {
        from: usize,
        to: usize,
    },
    Mark(GridRange),
    Open([usize; 2]),
    /// The marked cells are to fill those down to a row, or up to it.
    Fill(usize),
    PressName {
        row: usize,
        toggled: bool,
        extended: bool,
        /// Whether it was pressed to open its page apart.
        apart: bool,
    },
}

pub struct Grid<'g> {
    pub id: Id,
    /// What stands over the names.
    pub names: &'g str,
    pub names_width: f32,
    pub columns: &'g [GridColumn],
    pub rows: usize,
    pub marked: Option<GridRange>,
    pub marked_names: &'g [usize],
    /// The column the rows are sorted by, of the names where that is none, and whether from the
    /// last.
    pub sorted: Option<(Option<usize>, bool)>,
    /// A row to bring in sight.
    pub sought_row: Option<usize>,
    /// A column to bring in sight.
    pub sought_column: Option<usize>,
}

/// Where a table drew what it shows.
#[derive(Default)]
pub struct GridShown {
    pub headings: Vec<(usize, Rect)>,
    pub names: Vec<(usize, Rect)>,
    pub cells: Vec<([usize; 2], Rect)>,
    pub handle: Option<Rect>,
    pub act: Option<GridAct>,
}

impl GridShown {
    pub fn cell(&self, at: [usize; 2]) -> Option<Rect> {
        let found = self.cells.iter().find(|(known, _)| *known == at);
        found.map(|(_, rect)| *rect)
    }
}

/// What a table shows in its rows.
pub trait GridRows {
    fn cell(&mut self, row: usize, column: usize) -> GridCell;

    /// Draws the name of `row` in `rect`, and gives what is said of it by name.
    fn name(&mut self, ui: &mut Ui, row: usize, rect: Rect) -> String;
}

#[derive(Clone, Copy, PartialEq)]
enum GridDrag {
    Cells([usize; 2]),
    Fill,
    Column(usize, f32),
}

impl Grid<'_> {
    pub fn show(self, ui: &mut Ui, rows: &mut dyn GridRows) -> GridShown {
        let mut shown = GridShown::default();
        let whole = self.names_width + self.columns.iter().map(|c| c.width).sum::<f32>();
        let room = ui.available_rect_before_wrap();
        let tall = HEADINGS + ROW * self.rows as f32 + 2.0;
        let bar = if whole > room.width() { 12.0 } else { 0.0 };
        let size = Vec2::new(
            room.width().min(whole.max(room.width())),
            (tall + bar).min(room.height()),
        );
        let outer = Rect::from_min_size(room.min, size);
        ui.painter()
            .rect_filled(outer, controls::RADIUS, ink::ink_wash(0.03));
        let mut within = ui.new_child(UiBuilder::new().max_rect(outer));
        within.shrink_clip_rect(outer);
        self.body(&mut within, outer, &mut shown, rows);
        ui.painter().rect_stroke(
            outer,
            controls::RADIUS,
            Stroke::new(1.0, theme::BORDER),
            StrokeKind::Inside,
        );
        ui.allocate_rect(outer, Sense::hover());
        shown
    }

    fn body(&self, ui: &mut Ui, outer: Rect, shown: &mut GridShown, rows: &mut dyn GridRows) {
        let top = Rect::from_min_size(outer.min, Vec2::new(outer.width(), HEADINGS));
        let under = Rect::from_min_max(top.left_bottom(), outer.max);
        let mut inner = ui.new_child(UiBuilder::new().max_rect(under));
        inner.spacing_mut().item_spacing = Vec2::ZERO;
        let area = ScrollArea::both()
            .id_salt(self.id)
            .auto_shrink([false, false]);
        let area = self.bring(ui, area, under);
        let output = area.show_viewport(&mut inner, |ui, view| {
            let whole = self.names_width + self.columns.iter().map(|c| c.width).sum::<f32>();
            let least = under.width();
            ui.set_width(whole.max(least));
            ui.set_height(ROW * self.rows as f32);
            let origin = ui.min_rect().min;
            let first = (view.min.y / ROW).floor().max(0.0) as usize;
            let last = ((view.max.y / ROW).ceil() as usize).min(self.rows);
            let names_right = under.left() + self.names_width;
            let mut cells = ui.new_child(UiBuilder::new().max_rect(ui.max_rect()));
            cells.shrink_clip_rect(Rect::from_min_max(
                Pos2::new(names_right, under.top()),
                under.max,
            ));
            for row in first..last {
                self.cells_of(&mut cells, origin, row, shown, rows);
            }
            self.marks(&mut cells, origin, shown);
            for row in first..last {
                let at = Pos2::new(under.left(), origin.y + ROW * row as f32);
                let rect = Rect::from_min_size(at, Vec2::new(self.names_width, ROW));
                self.name(ui, row, rect, shown, rows);
            }
        });
        let scrolled = output.state.offset.x;
        self.headings(ui, top, scrolled, shown);
        ui.painter().vline(
            outer.left() + self.names_width,
            outer.y_range(),
            Stroke::new(1.0, theme::BORDER),
        );
        self.drags(ui, shown);
    }

    fn left_of(&self, column: usize) -> f32 {
        let before = self.columns[..column].iter().map(|c| c.width);
        self.names_width + before.sum::<f32>()
    }

    fn bring(&self, ui: &Ui, mut area: ScrollArea, under: Rect) -> ScrollArea {
        let id = ui.id().with(self.id).with("offset");
        let offset: Vec2 = ui.data(|data| data.get_temp(id)).unwrap_or_default();
        if let Some(row) = self.sought_row {
            let top = ROW * row as f32;
            let least = (top + ROW * 2.0 - under.height()).max(0.0);
            area = area.vertical_scroll_offset(offset.y.clamp(least.min(top), top));
        }
        let column = self.sought_column;
        if let Some((column, shown)) = column.and_then(|at| Some((at, self.columns.get(at)?))) {
            let left = self.left_of(column) - self.names_width;
            let least = (left + shown.width + self.names_width - under.width()).max(0.0);
            area = area.horizontal_scroll_offset(offset.x.clamp(least.min(left), left));
        }
        area
    }

    fn cells_of(
        &self,
        ui: &mut Ui,
        origin: Pos2,
        row: usize,
        shown: &mut GridShown,
        rows: &mut dyn GridRows,
    ) {
        let top = origin.y + ROW * row as f32;
        let mut left = origin.x + self.names_width;
        for (index, column) in self.columns.iter().enumerate() {
            let rect = Rect::from_min_size(Pos2::new(left, top), Vec2::new(column.width, ROW));
            left += column.width;
            if !ui.clip_rect().intersects(rect) {
                continue;
            }
            let cell = rows.cell(row, index);
            let marked = self.marked.is_some_and(|marked| marked.holds(row, index));
            let painter = ui.painter_at(rect);
            if cell.barred {
                paint::hatched(&painter, rect, ink::ink_wash(0.12), 1.0);
            }
            if marked {
                painter.rect_filled(rect, 0.0, ink::gold_wash(0.34));
            }
            self.text(ui, &cell, rect, column.ends);
            painter.vline(
                rect.right(),
                rect.y_range(),
                Stroke::new(1.0, ink::ink_wash(0.08)),
            );
            let id = self.id.with(("cell", row, &column.id));
            let response = ui.interact(rect, id, Sense::click_and_drag());
            response
                .widget_info(|| WidgetInfo::selected(WidgetType::Button, true, marked, &cell.text));
            shown.cells.push(([row, index], rect));
            let at = [row, index];
            if response.double_clicked() {
                shown.act = Some(GridAct::Open(at));
            } else if response.clicked() || response.drag_started() {
                let extended = ui.input(|input| input.modifiers.shift);
                let range = match self.marked.filter(|_| extended) {
                    Some(marked) => GridRange { to: at, ..marked },
                    None => GridRange::one(at),
                };
                shown.act = Some(GridAct::Mark(range));
                if response.drag_started() {
                    self.drag(ui, Some(GridDrag::Cells(range.from)));
                }
            }
        }
        let line = Rect::from_min_size(
            Pos2::new(origin.x, top),
            Vec2::new(ui.max_rect().width(), ROW),
        );
        ui.painter().hline(
            line.x_range(),
            line.bottom(),
            Stroke::new(1.0, ink::ink_wash(0.1)),
        );
    }

    fn text(&self, ui: &Ui, cell: &GridCell, rect: Rect, ends: bool) {
        let painter = ui.painter_at(rect);
        let (align, x) = if ends {
            (Align2::RIGHT_CENTER, rect.right() - INSET)
        } else {
            (Align2::LEFT_CENTER, rect.left() + INSET)
        };
        for (index, color) in cell.colors.iter().enumerate() {
            let at = x + SWATCH.x / 2.0 + index as f32 * (SWATCH.x + 3.0);
            let swatch = Rect::from_center_size(Pos2::new(at, rect.center().y), SWATCH);
            painter.rect_filled(swatch, 3.0, *color);
        }
        let mut before = cell.colors.len() as f32 * (SWATCH.x + 3.0);
        if let Some((texture, part)) = cell.picture {
            let middle = Pos2::new(x + before + PICTURE / 2.0, rect.center().y);
            let place = Rect::from_center_size(middle, Vec2::splat(PICTURE));
            painter.image(texture, place, part, Color32::WHITE);
            before += PICTURE + 6.0;
        }
        let text = match &cell.becomes {
            Some(becomes) if cell.text.is_empty() => becomes.clone(),
            Some(becomes) => format!("{} → {becomes}", cell.text),
            None => cell.text.clone(),
        };
        let color = if cell.inherited && cell.becomes.is_none() {
            theme::FAINT
        } else {
            ink::INK
        };
        paint::text_within(
            &painter,
            Pos2::new(x + before, rect.center().y),
            align,
            &text,
            TextRole::Body.font_id(),
            color,
            rect.width() - 2.0 * INSET - before,
        );
        if cell.cornered {
            let corner = rect.right_top();
            painter.add(egui::Shape::convex_polygon(
                vec![
                    corner,
                    corner - Vec2::new(HANDLE, 0.0),
                    corner + Vec2::new(0.0, HANDLE),
                ],
                ink::RUBRIC,
                Stroke::NONE,
            ));
        }
    }

    /// Outlines the marked cells and puts the handle that fills more at their corner.
    fn marks(&self, ui: &mut Ui, origin: Pos2, shown: &mut GridShown) {
        let Some(marked) = self.marked else {
            return;
        };
        let (rows, columns) = (marked.rows(), marked.columns());
        if *rows.end() >= self.rows || *columns.end() >= self.columns.len() {
            return;
        }
        let min = Pos2::new(
            origin.x + self.left_of(*columns.start()),
            origin.y + ROW * *rows.start() as f32,
        );
        let max = Pos2::new(
            origin.x + self.left_of(*columns.end()) + self.columns[*columns.end()].width,
            origin.y + ROW * (*rows.end() + 1) as f32,
        );
        let rect = Rect::from_min_max(min, max);
        ui.painter()
            .rect_stroke(rect, 1.0, Stroke::new(1.5, ink::AZURE), StrokeKind::Inside);
        let corner = Rect::from_center_size(rect.max - Vec2::splat(1.0), Vec2::splat(HANDLE));
        ui.painter().rect_filled(corner, 0.0, ink::AZURE);
        let response = ui.interact(corner.expand(2.0), self.id.with("fill"), Sense::drag());
        response.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, true, "Fill more cells with these")
        });
        shown.handle = Some(corner).filter(|corner| ui.clip_rect().contains_rect(*corner));
        if response.drag_started() {
            self.drag(ui, Some(GridDrag::Fill));
        }
        response.on_hover_cursor(CursorIcon::Crosshair);
    }

    fn name(
        &self,
        ui: &mut Ui,
        row: usize,
        rect: Rect,
        shown: &mut GridShown,
        rows: &mut dyn GridRows,
    ) {
        let id = self.id.with(("name", row));
        let response = ui.interact(rect, id, Sense::click());
        let marked = self.marked_names.contains(&row);
        let painter = ui.painter_at(rect);
        let of_cells = self
            .marked
            .is_some_and(|marked| marked.rows().contains(&row));
        if marked {
            painter.rect_filled(rect, 0.0, ink::gold_wash(0.34));
        } else if response.hovered() || of_cells {
            painter.rect_filled(rect, 0.0, ink::ink_wash(0.07));
        }
        painter.hline(
            rect.x_range(),
            rect.bottom(),
            Stroke::new(1.0, ink::ink_wash(0.1)),
        );
        let inside = Rect::from_min_max(
            rect.min + Vec2::new(INSET, 0.0),
            rect.max - Vec2::new(4.0, 0.0),
        );
        let mut within = ui.new_child(UiBuilder::new().max_rect(inside));
        within.shrink_clip_rect(rect);
        let said = rows.name(&mut within, row, inside);
        response.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, marked, &said));
        shown.names.push((row, rect));
        if let Some(press) = link::pressed(&response) {
            let held = ui.input(|input| input.modifiers);
            shown.act = Some(GridAct::PressName {
                row,
                toggled: held.command,
                extended: held.shift,
                apart: press.apart,
            });
        }
    }

    fn headings(&self, ui: &mut Ui, top: Rect, scrolled: f32, shown: &mut GridShown) {
        ui.painter().rect_filled(top, 0.0, ink::ink_wash(0.05));
        ui.painter()
            .hline(top.x_range(), top.bottom(), Stroke::new(1.0, theme::BORDER));
        let mut over = ui.new_child(UiBuilder::new().max_rect(top));
        let names_right = top.left() + self.names_width;
        over.shrink_clip_rect(Rect::from_min_max(
            Pos2::new(names_right, top.top()),
            top.max,
        ));
        let mut left = names_right - scrolled;
        for (index, column) in self.columns.iter().enumerate() {
            let size = Vec2::new(column.width, HEADINGS);
            let rect = Rect::from_min_size(Pos2::new(left, top.top()), size);
            left += column.width;
            if !over.clip_rect().intersects(rect) {
                continue;
            }
            let id = self.id.with(("heading", &column.id));
            let response = over.interact(rect, id, Sense::click_and_drag());
            response.widget_info(|| {
                WidgetInfo::labeled(WidgetType::Button, true, column.title.as_str())
            });
            if response.hovered() {
                over.painter().rect_filled(rect, 0.0, ink::ink_wash(0.06));
            }
            self.heading(&over, rect, &column.title, column.ends, Some(index));
            shown.headings.push((index, rect.intersect(top)));
            if response.drag_started()
                && let Some(at) = response.interact_pointer_pos()
            {
                self.drag(&over, Some(GridDrag::Column(index, at.x)));
            }
            if response.double_clicked() {
                shown.act = Some(GridAct::OpenHeading(index));
            } else if response.clicked() {
                shown.act = Some(GridAct::Sort(Some(index)));
            }
            if let Some(about) = &column.about {
                response.on_hover_text(about);
            }
        }
        let rect = Rect::from_min_size(top.min, Vec2::new(self.names_width, HEADINGS));
        let response = ui.interact(rect, self.id.with("names"), Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, self.names));
        self.heading(ui, rect, self.names, false, None);
        if response.clicked() {
            shown.act = Some(GridAct::Sort(None));
        }
    }

    fn heading(&self, ui: &Ui, rect: Rect, title: &str, ends: bool, column: Option<usize>) {
        let sorted = self.sorted.filter(|(by, _)| *by == column);
        let title = match sorted {
            Some((_, true)) => format!("{title} ↓"),
            Some((_, false)) => format!("{title} ↑"),
            None => title.to_owned(),
        };
        let (align, x) = if ends {
            (Align2::RIGHT_CENTER, rect.right() - INSET)
        } else {
            (Align2::LEFT_CENTER, rect.left() + INSET)
        };
        paint::text_within(
            &ui.painter_at(rect),
            Pos2::new(x, rect.center().y),
            align,
            &title,
            TextRole::Button.font_id(),
            ink::INK2,
            rect.width() - 2.0 * INSET,
        );
    }

    fn drag(&self, ui: &Ui, drag: Option<GridDrag>) {
        let id = self.id.with("drag");
        ui.data_mut(|data| match drag {
            Some(drag) => {
                data.insert_temp(id, drag);
            }
            None => data.remove::<GridDrag>(id),
        });
    }

    /// Follows what is dragged: cells marked on, a column taken elsewhere, or cells to fill.
    fn drags(&self, ui: &Ui, shown: &mut GridShown) {
        let id = self.id.with("drag");
        let Some(drag) = ui.data(|data| data.get_temp::<GridDrag>(id)) else {
            return;
        };
        let (at, down) = ui.input(|input| (input.pointer.latest_pos(), input.pointer.any_down()));
        let Some(at) = at else {
            return;
        };
        let over = shown.cells.iter().find(|(_, rect)| rect.contains(at));
        match drag {
            GridDrag::Cells(from) => {
                if let Some((to, _)) = over
                    && down
                {
                    shown.act = Some(GridAct::Mark(GridRange { from, to: *to }));
                }
            }
            GridDrag::Fill => {
                let row = shown
                    .names
                    .iter()
                    .find(|(_, rect)| rect.y_range().contains(at.y))
                    .map(|(row, _)| *row);
                if let (Some(row), Some(marked)) = (row, self.marked) {
                    self.fill_edge(ui, shown, marked, row);
                    if !down && !marked.rows().contains(&row) {
                        shown.act = Some(GridAct::Fill(row));
                    }
                }
            }
            GridDrag::Column(from, began) => {
                let target = shown
                    .headings
                    .iter()
                    .find(|(_, rect)| rect.x_range().contains(at.x));
                if let Some((to, rect)) = target.filter(|_| (at.x - began).abs() > HELD) {
                    let x = if *to > from {
                        rect.right()
                    } else {
                        rect.left()
                    };
                    ui.painter()
                        .vline(x, rect.y_range(), Stroke::new(3.0, ink::GOLD));
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    if !down && *to != from {
                        shown.act = Some(GridAct::MoveColumn { from, to: *to });
                    }
                }
            }
        }
        if down {
            ui.ctx().request_repaint();
        } else {
            self.drag(ui, None);
        }
    }

    fn fill_edge(&self, ui: &Ui, shown: &GridShown, marked: GridRange, row: usize) {
        let columns = marked.columns();
        let within = |[at, column]: [usize; 2]| {
            columns.contains(&column) && (at == row || marked.rows().contains(&at))
        };
        let around = shown
            .cells
            .iter()
            .filter(|(at, _)| within(*at))
            .map(|(_, rect)| *rect)
            .reduce(Rect::union);
        if let Some(around) = around {
            paint::dashed_rect(ui.painter(), around, Stroke::new(1.5, ink::AZURE), 4.0, 3.0);
        }
    }
}

/// Which cell the arrows lead to from the one last marked, `extended` where they mark more.
pub fn stepped(
    marked: GridRange,
    [across, down]: [i32; 2],
    extended: bool,
    [rows, columns]: [usize; 2],
) -> GridRange {
    let step = |at: usize, by: i32, count: usize| {
        at.saturating_add_signed(by as isize)
            .min(count.saturating_sub(1))
    };
    let from = if extended { marked.to } else { marked.from };
    let to = [step(from[0], down, rows), step(from[1], across, columns)];
    if extended {
        GridRange { to, ..marked }
    } else {
        GridRange::one(to)
    }
}
