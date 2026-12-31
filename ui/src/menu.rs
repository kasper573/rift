//! Menus: a button that opens one, an entry that opens another beside it, one at the pointer.

use std::ops::Range;

use egui::containers::menu::menu_style;
use egui::containers::scroll_area::{ScrollAreaOutput, ScrollBarVisibility};
use egui::{
    Align, Context, FocusDirection, Id, InnerResponse, Key, LayerId, Layout, Order,
    PopupCloseBehavior, PopupKind, Pos2, Rect, Response, RichText, ScrollArea, TextStyle,
    TextWrapMode, Ui, UiBuilder, Vec2, WidgetInfo, WidgetText, WidgetType,
};

use crate::draft::{clear_draft, draft_of, set_draft};
use crate::find::Sought;
use crate::glyph::Mark;
use crate::{controls, face, ink, input, keys, theme};

/// A plain button that opens a menu, its caret on the right.
pub fn button<R>(
    ui: &mut Ui,
    text: impl Into<RichText>,
    contents: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<Option<R>> {
    MenuButton::new(text).show(ui, contents)
}

/// How tall the mark before a button's words is.
const MARK: f32 = 15.0;
const CARET: f32 = 11.0;

/// [`button`] for a place with little room, or for a menu that is more than a choice.
pub struct MenuButton {
    text: RichText,
    mark: Option<Mark>,
    is_mark_alone: bool,
    width: Option<f32>,
    card: Option<f32>,
}

impl MenuButton {
    pub fn new(text: impl Into<RichText>) -> Self {
        Self {
            text: text.into(),
            mark: None,
            is_mark_alone: false,
            width: None,
            card: None,
        }
    }

    /// With `mark` before its words.
    pub fn marked(mut self, mark: Mark) -> Self {
        self.mark = Some(mark);
        self
    }

    pub(crate) fn mark_alone(mut self, mark: Mark) -> Self {
        self.mark = Some(mark);
        self.is_mark_alone = true;
        self.width = Some(controls::CONTROL_HEIGHT);
        self
    }

    pub(crate) fn whole_width(ui: &Ui, text: &str, mark: Option<Mark>) -> f32 {
        let gap = ui.spacing().icon_spacing;
        let wide = |text: WidgetText| {
            let extend = Some(TextWrapMode::Extend);
            // Egui sets a button's words in the body's font, whatever its own style is.
            let galley = text.into_galley(ui, extend, f32::INFINITY, TextStyle::Body);
            galley.size().x
        };
        let marked = mark.map_or(0.0, |mark| wide(mark.text(MARK).into()) + gap);
        let caret = wide(Mark::CaretDown.text(CARET).into()) + 2.0 * gap;
        marked + wide(text.into()) + caret + 2.0 * ui.spacing().button_padding.x
    }

    /// Just this wide, its words cut short where they need more.
    pub fn width(mut self, width: f32) -> Self {
        self.width = Some(width);
        self
    }

    /// Opens a [`card`] this wide in place of a menu, for one that is worked in.
    pub fn card(mut self, width: f32) -> Self {
        self.card = Some(width);
        self
    }

    pub fn show<R>(
        self,
        ui: &mut Ui,
        contents: impl FnOnce(&mut Ui) -> R,
    ) -> InnerResponse<Option<R>> {
        let words = self.text.text().to_owned();
        let mut button = match self.mark {
            Some(mark) if self.is_mark_alone => egui::Button::new(mark.text(MARK)),
            Some(mark) => egui::Button::new((mark.text(MARK), self.text)),
            None => egui::Button::new(self.text),
        };
        if !self.is_mark_alone {
            button = button.right_text(Mark::CaretDown.text(CARET));
        }
        let mut padding = ui.spacing().button_padding;
        if self.is_mark_alone {
            padding.x = (controls::CONTROL_HEIGHT - MARK) / 2.0;
        } else if let Some(width) = self.width {
            button = button.truncate().min_size(Vec2::new(width, 0.0));
        }
        if let Some(card) = self.card {
            let widest = self.width.unwrap_or(f32::INFINITY);
            let response = ui
                .scope(|ui| {
                    ui.set_max_width(widest.min(ui.available_width()));
                    ui.spacing_mut().button_padding = padding;
                    ui.add(button)
                })
                .inner;
            let enabled = ui.is_enabled();
            response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, &words));
            let shown = self::card(&response, card).as_menu().show(contents);
            return InnerResponse::new(shown, response);
        }
        let menu = egui::containers::menu::MenuButton::from_button(button);
        let (response, inner) = match self.width {
            Some(width) => {
                ui.scope(|ui| {
                    ui.set_max_width(width);
                    ui.spacing_mut().button_padding = padding;
                    menu.ui(ui, contents)
                })
                .inner
            }
            None => menu.ui(ui, contents),
        };
        let enabled = ui.is_enabled();
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, &words));
        InnerResponse::new(inner.map(|inner| inner.inner), response)
    }
}

/// A button in a menu that opens `content` beside it, marked with the interface's own chevron.
pub fn submenu<R>(
    ui: &mut Ui,
    text: impl Into<WidgetText>,
    content: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    let button = egui::Button::new(text.into()).right_text("   ");
    let (response, inner) =
        egui::containers::menu::SubMenuButton::from_button(button).ui(ui, content);
    let at = response.rect.right_center() - Vec2::new(10.0, 0.0);
    Mark::CaretRight.paint(
        ui.painter(),
        Rect::from_center_size(at, Vec2::splat(9.0)),
        theme::MUTED,
    );
    inner.map(|inner| inner.inner)
}

/// A menu at the pointer, laid out as a right-click menu is, but opened whenever `open` says.
pub fn at_pointer<R>(response: &Response, open: bool, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let command = if open {
        Some(egui::SetOpenCommand::Bool(true))
    } else if response.clicked() {
        Some(egui::SetOpenCommand::Bool(false))
    } else {
        None
    };
    egui::Popup::menu(response)
        .open_memory(command)
        .at_pointer_fixed()
        .show(add)
        .map(|shown| shown.inner)
}

/// The menu a right click anywhere in `rect` opens at the pointer.
pub fn of_area<R>(ui: &Ui, id: Id, rect: Rect, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let area = ui.interact(rect, id, egui::Sense::hover());
    let asked = area.contains_pointer() && ui.input(|input| input.pointer.secondary_clicked());
    at_pointer(&area, asked, add)
}

/// The list of an open menu or card, which scrolls once its rows come to more than `most`.
pub fn list(most: f32) -> MenuList {
    // A menu is laid out at the height it had last, which a list that keeps to its room never
    // grows past.
    let area = ScrollArea::vertical()
        .max_height(most)
        .min_scrolled_height(most);
    MenuList {
        id_salt: Id::new("menu list"),
        area,
    }
}

/// A list as tall as what it holds, up to the most it may be.
pub struct MenuList {
    id_salt: Id,
    area: ScrollArea,
}

impl MenuList {
    pub fn id_salt(mut self, id_salt: impl egui::AsIdSalt) -> Self {
        self.id_salt = Id::new(id_salt);
        self
    }

    /// Keeps the list as wide as its room, however narrow its rows are.
    pub fn across(mut self) -> Self {
        self.area = self.area.auto_shrink([false, true]);
        self
    }

    pub fn show<R>(self, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> ScrollAreaOutput<R> {
        self.drawn(ui, |ui, area| area.show(ui, add))
    }

    /// Shows only the rows in sight of `count`, each `height` tall.
    pub fn show_rows<R>(
        self,
        ui: &mut Ui,
        height: f32,
        count: usize,
        add: impl FnOnce(&mut Ui, Range<usize>) -> R,
    ) -> ScrollAreaOutput<R> {
        self.drawn(ui, |ui, area| area.show_rows(ui, height, count, add))
    }

    fn drawn<R>(
        self,
        ui: &mut Ui,
        draw: impl FnOnce(&mut Ui, ScrollArea) -> ScrollAreaOutput<R>,
    ) -> ScrollAreaOutput<R> {
        let room = ui.available_rect_before_wrap();
        let mut within = ui.new_child(UiBuilder::new().id_salt(self.id_salt).max_rect(room));
        let shown = draw(&mut within, self.area);
        let mut taken = within.min_rect();
        // Egui rounds what scrolls to whole pixels, so beside its scroll bar it may come out a
        // fraction wider than its room. The menu is as wide next as what it holds is now, and would
        // grow by that fraction with every pass.
        let pixel = 1.0 / ui.pixels_per_point();
        if taken.width() <= room.width() + pixel {
            taken.set_width(taken.width().min(room.width()));
        }
        ui.advance_cursor_after_rect(taken);
        shown
    }
}

/// Draws with `add` what is typed in on an open menu or card. Egui has the nearest scroll area
/// around a box follow its caret, which is the page the menu floats over unless one stands between.
pub fn typed_in<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ScrollArea::neither()
        .id_salt("typed in")
        .scroll_bar_visibility(ScrollBarVisibility::AlwaysHidden)
        .show(ui, add)
        .inner
}

/// The box that what an open menu lists is searched by: at the side of the menu that stays put as
/// the list grows shorter.
pub fn search_box(ui: &mut Ui, typed: &mut String, hint: &str) -> Response {
    let slot = ui.layer_id().id.with(KEPT_SIDE);
    let kept = ui.data(|data| data.get_temp::<KeptSide>(slot));
    let Some((mut kept, foot)) = kept.and_then(|kept| Some((kept, kept.foot?))) else {
        return typed_in(ui, |ui| input::search(ui, typed, hint, None));
    };
    let room = ui.available_rect_before_wrap();
    let room = Rect::from_x_y_ranges(room.x_range(), foot - controls::CONTROL_HEIGHT..=foot);
    let there = UiBuilder::new()
        .id_salt("search box")
        .max_rect(room)
        .layout(Layout::bottom_up(Align::Min));
    let mut there = ui.new_child(there);
    let response = typed_in(&mut there, |ui| input::search(ui, typed, hint, None));
    kept.at_foot = there.min_rect().height() + ui.spacing().item_spacing.y;
    ui.data_mut(|data| data.insert_temp(slot, kept));
    response
}

/// A popup that stays at the side of its opener it opened at, however short what it holds grows as
/// its user types: only its far edge moves.
pub trait SteadyPopup {
    fn show_steady<R>(self, add: impl FnOnce(&mut Ui) -> R) -> Option<InnerResponse<R>>;
}

impl SteadyPopup for egui::Popup<'_> {
    fn show_steady<R>(self, add: impl FnOnce(&mut Ui) -> R) -> Option<InnerResponse<R>> {
        let (gui, id) = (self.ctx().clone(), self.get_id());
        let slot = id.with(KEPT_SIDE);
        let opens = gui.read_response(id).is_none();
        if opens {
            gui.data_mut(|data| data.remove::<KeptSide>(slot));
            return self.show(add);
        }
        // Nothing is typed yet as it opens, so it is as tall then as it gets.
        let kept = gui.data(|data| data.get_temp::<KeptSide>(slot));
        let mut kept = kept.unwrap_or_else(|| KeptSide {
            align: self.get_best_align(),
            foot: None,
            at_foot: 0.0,
            height: 0.0,
            width: 0.0,
        });
        let over = kept.align.child.y() == Align::Max;
        let popup = self.align(kept.align).align_alternatives(&[]);
        let place = popup.get_popup_rect();
        popup.show(|ui| {
            // The margin under what it holds is the one over it.
            let foot = place.map(|place| place.bottom() - (ui.min_rect().top() - place.top()));
            kept.foot = foot.filter(|_| over);
            ui.data_mut(|data| data.insert_temp(slot, kept));
            ui.set_min_width(kept.width);
            let made = add(ui);
            let drawn = ui.data(|data| data.get_temp::<KeptSide>(slot));
            let mut drawn = drawn.unwrap_or(kept);
            if over {
                ui.add_space(drawn.at_foot);
            }
            let height = ui.min_rect().height();
            if over && (height - drawn.height).abs() > 0.5 {
                ui.ctx()
                    .request_discard("a popup over its opener is as tall as it holds");
            }
            drawn.height = height;
            drawn.width = ui.min_rect().width();
            ui.data_mut(|data| data.insert_temp(slot, drawn));
            made
        })
    }
}

/// Which side of its opener a popup is at for as long as it is open.
#[derive(Clone, Copy)]
struct KeptSide {
    align: egui::RectAlign,
    /// Where what stands at its foot ends, for one over its opener.
    foot: Option<f32>,
    /// How tall what stands there is.
    at_foot: f32,
    height: f32,
    /// How wide it is, which it keeps however narrow what it holds grows.
    width: f32,
}

const KEPT_SIDE: &str = "the side it is kept at";

/// An entry of an open menu, which picking closes.
pub fn entry(ui: &mut Ui, text: impl Into<WidgetText>) -> Response {
    ui.button(text)
}

/// Tells why the entry `response` can't be picked, when there is a `reason`: to assistive tech, and
/// under the pointer.
pub fn refused(response: Response, reason: Option<&str>) -> Response {
    let Some(reason) = reason else {
        return response;
    };
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_description(reason));
    response.on_disabled_hover_text(reason)
}

/// A line of a list that says at its right end what it goes into.
pub fn line_into(ui: &mut Ui, title: &str, into: &str, lit: bool) -> Response {
    let line = controls::lit_line(lit, face::body(title))
        .right_text(face::small_faint(into))
        .min_size(Vec2::new(ui.available_width(), 0.0));
    let response = ui.add(line);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
    response
}

/// An entry of an open menu with what it is `about` in small under its `title`.
pub fn line(ui: &mut Ui, title: &str, about: &str, lit: bool) -> Response {
    let mut said = egui::text::LayoutJob::default();
    said.append(title, 0.0, face::TextRole::Body.format(ink::INK));
    if !about.is_empty() {
        let small = face::TextRole::Small.format(ink::INK3);
        said.append(&format!("\n{about}"), 0.0, small);
    }
    said.wrap.max_width = ui.available_width() - 16.0;
    let line = controls::lit_line(lit, said)
        .wrap()
        .min_size(Vec2::new(ui.available_width(), 0.0));
    let response = ui.add(line);
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, title));
    response
}

/// An entry of an open menu that may be picked only while `enabled`.
pub fn entry_if(ui: &mut Ui, enabled: bool, text: impl Into<WidgetText>) -> Response {
    ui.add_enabled(enabled, egui::Button::new(text))
}

/// A menu standing at `position` on `layer`, laid out as a right-click menu is, for as long as
/// `open` holds: it clears once the pointer presses outside the menu, and an entry that closes
/// the menu clears it too.
pub fn at<R>(
    gui: &Context,
    id: Id,
    layer: LayerId,
    position: Pos2,
    open: &mut bool,
    add: impl FnOnce(&mut Ui) -> R,
) -> Option<R> {
    egui::Popup::new(id, gui.clone(), position, layer)
        .kind(PopupKind::Menu)
        .layout(Layout::top_down_justified(Align::Min))
        .style(menu_style)
        .gap(0.0)
        .open_bool(open)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(add)
        .map(|shown| shown.inner)
}

/// A card under the button `opener`, `width` wide, for work that takes more than one pick: a
/// press on the button opens and closes it.
pub fn card(opener: &Response, width: f32) -> Card<'_> {
    Card {
        opener,
        width,
        as_menu: false,
    }
}

pub struct Card<'r> {
    opener: &'r Response,
    width: f32,
    as_menu: bool,
}

impl Card<'_> {
    /// Lays the card out as a menu is: its entries as wide as the card, close under the button.
    pub fn as_menu(mut self) -> Self {
        self.as_menu = true;
        self
    }

    /// Draws the card while it is open. A list opened from inside it belongs to it: the card
    /// stays while one is open and when a row of it is picked. It goes with a press outside it,
    /// with Escape once no list of it is open, and when what it holds closes it.
    pub fn show<R>(self, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
        let Card {
            opener,
            width,
            as_menu,
        } = self;
        let gui = &opener.ctx;
        let id = egui::Popup::default_response_id(opener);
        let pass = gui.cumulative_pass_nr();
        let slot = Id::new(OPEN_CARD);
        let held = gui.data(|data| data.get_temp::<OpenCard>(slot));
        let was_open = held.is_some_and(|card| card.id == id && card.shown + 1 >= pass);
        if was_open == opener.clicked() {
            if was_open {
                gui.data_mut(|data| data.remove::<OpenCard>(slot));
            }
            return None;
        }
        // Egui keeps one popup open, and whatever else would open takes a press outside the
        // card, which closes it: a popup open over the card is a list of the card's.
        let listed = egui::Popup::is_any_open(gui);
        gui.data_mut(|data| data.insert_temp(slot, OpenCard { id, shown: pass }));
        let mut popup = egui::Popup::from_response(opener)
            .id(id)
            .open(true)
            .close_behavior(PopupCloseBehavior::IgnoreClicks)
            .width(width);
        if as_menu {
            popup = popup
                .kind(PopupKind::Menu)
                .layout(Layout::top_down_justified(Align::Min))
                .style(menu_style)
                .gap(0.0);
        }
        let shown = popup.show_steady(add)?;
        let escape = gui.input(|input| input.key_pressed(Key::Escape));
        let outside = was_open && !listed && shown.response.clicked_elsewhere();
        let asked = !escape && shown.response.should_close();
        if outside || asked || (escape && !listed) {
            gui.data_mut(|data| data.remove::<OpenCard>(slot));
        }
        Some(shown.inner)
    }
}

/// The card that is open, and the pass it was last drawn in: one that is no longer drawn is not
/// open when its place comes back.
#[derive(Clone, Copy)]
struct OpenCard {
    id: Id,
    shown: u64,
}

const OPEN_CARD: &str = "the open card";

/// Whether a menu, a list to choose from or a card is open.
pub fn any_open(gui: &Context) -> bool {
    let pass = gui.cumulative_pass_nr();
    let card = gui.data(|data| data.get_temp::<OpenCard>(Id::new(OPEN_CARD)));
    egui::Popup::is_any_open(gui) || card.is_some_and(|card| card.shown + 1 >= pass)
}

/// Closes every menu, list to choose from and card.
pub fn close_all(gui: &Context) {
    egui::Popup::close_all(gui);
    gui.data_mut(|data| data.remove::<OpenCard>(Id::new(OPEN_CARD)));
}

/// An open menu's "Move up" and "Move down" entries for the entry at `index` of `count`: the two
/// indices to swap, once one is picked.
pub fn move_entries(ui: &mut Ui, index: usize, count: usize) -> Option<(usize, usize)> {
    let mut swap = None;
    if index > 0 && ui.button("Move up").clicked() {
        swap = Some((index, index - 1));
    }
    if index + 1 < count && ui.button("Move down").clicked() {
        swap = Some((index, index + 1));
    }
    if swap.is_some() {
        ui.close();
    }
    swap
}

/// Whether what `id` names shows this pass without having shown the pass before, so each opening
/// can start afresh however the last one closed.
pub fn opened_afresh(ui: &Ui, id: egui::Id) -> bool {
    let pass = ui.ctx().cumulative_pass_nr();
    let shown_id = id.with("shown");
    let last = ui.ctx().data(|d| d.get_temp::<u64>(shown_id));
    ui.ctx().data_mut(|d| d.insert_temp(shown_id, pass));
    last.is_none_or(|last| last + 1 < pass)
}

/// How many entries a menu lists before they can be searched.
const AT_A_GLANCE: usize = 12;

/// What the entries of a menu are searched for.
#[derive(Clone, Debug, Default)]
pub struct MenuSearch {
    typed: String,
    /// Whether the first entry found is asked for.
    pub entered: bool,
}

impl MenuSearch {
    /// The places of the `entries` found, the nearest first: all while nothing is typed.
    pub fn found<N: AsRef<str>>(&self, entries: impl IntoIterator<Item = N>) -> Vec<usize> {
        Sought::of(&self.typed).best_first(entries)
    }
}

/// The box that one of `count` entries of the menu `id` is found by: none is drawn where all of
/// them are seen at a glance.
pub fn search(ui: &mut Ui, id: Id, count: usize) -> MenuSearch {
    if count <= AT_A_GLANCE {
        return MenuSearch::default();
    }
    let id = id.with("search");
    if opened_afresh(ui, id) {
        clear_draft(ui, id);
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let field = search_box(ui, &mut typed, "Filter…");
    if field.changed() {
        set_draft(ui, id, &typed);
    }
    let entered = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
    input::default_focus(ui, &field);
    MenuSearch {
        entered: entered && !typed.trim().is_empty(),
        typed,
    }
}

/// The menu, or the list to choose from, that was opened last of those open.
pub fn topmost(gui: &Context) -> Option<LayerId> {
    let layers: Vec<LayerId> = gui.memory(|memory| memory.layer_ids().collect());
    layers
        .into_iter()
        .rev()
        .find(|layer| layer.order == Order::Foreground && egui::Popup::is_id_open(gui, layer.id))
}

/// Moves the keys up and down the entries of the open menu, into it where they are elsewhere, as
/// the arrows were pressed this pass. To be called once the menus are drawn.
pub fn walk(gui: &Context) {
    let steps = gui.input(|input| {
        input.num_presses(Key::ArrowDown) as isize - input.num_presses(Key::ArrowUp) as isize
    });
    if steps == 0 || !egui::Popup::is_any_open(gui) || gui.text_edit_focused() {
        return;
    }
    let Some(menu) = topmost(gui) else {
        return;
    };
    let at = keys::focused(gui).map(|focused| focused.id);
    let entries: Vec<Id> = gui.viewport(|viewport| {
        let drawn = viewport.this_pass.widgets.get_layer(menu);
        drawn
            .filter(|widget| widget.enabled && widget.sense.is_focusable())
            .map(|widget| widget.id)
            .filter(|id| *id != menu.id)
            .collect()
    });
    let to = match entries.iter().position(|id| Some(*id) == at) {
        Some(from) => from.saturating_add_signed(steps),
        None => 0,
    };
    let Some(to) = entries.get(to.min(entries.len().saturating_sub(1))) else {
        return;
    };
    gui.memory_mut(|memory| {
        // egui looks for what is nearest in every layer, and would go on to what lies under.
        memory.move_focus(FocusDirection::None);
        memory.request_focus(*to);
    });
}
