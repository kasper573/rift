//! The editor's window: a top bar, the line under it, the main menu, the list panel, and
//! the page in front under its tabs.

pub mod dialogs;
mod help;
pub mod history;
mod page;
mod play_log;
mod preferences;
mod problems;
pub mod start;
pub(crate) mod top_bar;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use engine::systems::probe::EditorRegion;
use ui::egui::{self, Context, Id, LayerId, Rect};
use ui::link::{self, LinkPress};
use ui::message_line::{self, LineAnswer, LineButton, MessageLine};
use ui::{controls, face, main_menu, panel, sheet, tab_strip, theme};

use crate::app::{CLOSING, Editor};
use crate::icons::{self, IconTone};
use crate::keymap::EditorKey;
use crate::lists;
use crate::messages::{MessageAction, MessagePlace};
use crate::modal::CloseThen;
use crate::names::title_of_file;
use crate::play;
use crate::project::Project;
use crate::shown::{self, ShownLine, ShownPlaceLeft, ShownTab};
use crate::tabs::{EditorPage, TabsClosed};
use crate::try_this;
use crate::user::PanelWidth;
use crate::views::area::problems::select_node;
use crate::views::vfx::PlayedBeside;

/// Tells of the region `ui` is about to draw in, which walking the regions reaches: what is drawn
/// next is what the keys go on to from there.
pub(crate) fn region(ui: &mut egui::Ui, region: EditorRegion, rect: Rect) {
    shown::region(ui.ctx(), region, rect);
    let id = region_id(region);
    // Only walking the regions stops at a region itself: from control to control the keys pass it.
    let sense = if ui.memory(|memory| memory.has_focus(id)) {
        egui::Sense::focusable_noninteractive()
    } else {
        egui::Sense::hover()
    };
    if ui.interact(rect, id, sense).has_focus() {
        let ringed = RegionRinged {
            layer: ui.layer_id(),
            rect,
        };
        ui.data_mut(|data| data.insert_temp(Id::NULL, ringed));
    }
}

/// The region that walking them stopped at, where it is drawn.
#[derive(Clone, Copy)]
struct RegionRinged {
    layer: LayerId,
    rect: Rect,
}

/// Rings the region that walking them stopped at, once all it holds is drawn: what stands along its
/// edge would cover the ring.
fn ring_region(ctx: &Context) {
    let ringed = ctx.data_mut(|data| {
        let ringed = data.get_temp::<RegionRinged>(Id::NULL);
        data.remove::<RegionRinged>(Id::NULL);
        ringed
    });
    if let Some(RegionRinged { layer, rect }) = ringed {
        controls::focus_ring(&ctx.layer_painter(layer), rect, controls::RADIUS);
    }
}

/// Whether walking the regions stopped at `region`.
pub(crate) fn stopped_at(ctx: &Context, region: EditorRegion) -> bool {
    ctx.memory(|memory| memory.has_focus(region_id(region)))
}

/// Heads what shows the thing a page is about, in the room left beside its fields.
pub(crate) fn preview_heading(ui: &mut egui::Ui) {
    region(ui, EditorRegion::Preview, ui.available_rect_before_wrap());
    sheet::section(ui, "Preview");
}

fn region_id(region: EditorRegion) -> Id {
    Id::new(("window region", region))
}

pub fn show(editor: &mut Editor, ctx: &Context) {
    apply_preferences(editor, ctx);
    keep_fly_speed(editor);
    ui::letters::draw_ahead(ctx);
    crate::busy::show(editor, ctx);
    shortcuts(editor, ctx);
    let mut root = egui::Ui::new(
        ctx.clone(),
        "viewport".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    sheet::vellum(root.painter(), ctx.viewport_rect());
    top_bar::show(editor, &mut root);
    let under_bar = root.available_rect_before_wrap();
    if editor.project.is_some() {
        workspace(editor, &mut root);
        if !editor.busy.is_busy() {
            crate::drops::show(editor, ctx);
            crate::drops::take(editor, ctx);
        }
        editor.keep_open_pages();
    } else if !editor.tabs.is_empty() {
        pages(editor, &mut root);
    } else if editor.start.opening.is_none() {
        start::show(editor, &mut root);
    }
    if editor.dialogs.is_empty() && ctx.input_mut(|i| EditorKey::WalkRegions.consume(i)) {
        walk_regions(editor, ctx);
    }
    // Only now, as a page that asks for a button of the mouse to bind takes these too.
    let pressed = |button| {
        let is_it = move |event: &egui::Event| matches!(event, egui::Event::PointerButton { button: of, pressed: true, .. } if *of == button);
        ctx.input(|input| input.events.iter().any(is_it))
    };
    if editor.dialogs.is_empty() {
        if pressed(egui::PointerButton::Extra1) {
            editor.go_back();
        } else if pressed(egui::PointerButton::Extra2) {
            editor.go_forward();
        }
    }
    PlayedBeside::show(editor, ctx);
    line(editor, ctx, under_bar);
    ring_region(ctx);
    if editor.views.area.lays() {
        ctx.request_repaint();
    }
    ui::menu::walk(ctx);
    dialogs::show(editor, ctx);
    if let Some(text) = editor.copied.take() {
        ctx.copy_text(text);
    }
    if editor.project.as_ref().is_some_and(Project::following) {
        ctx.request_repaint();
    }
}

fn keep_fly_speed(editor: &mut Editor) {
    let speed = editor.views.camera.speed;
    if speed != editor.settings.fly_speed && !editor.views.camera.is_busy() {
        editor.settings.fly_speed = speed;
        editor.save_settings();
    }
}

/// Draws the window at the size of text the designer chose, and still where they want no motion.
fn apply_preferences(editor: &Editor, ctx: &Context) {
    let size = editor.settings.text_size.within().0;
    if ctx.zoom_factor() != size {
        ctx.set_zoom_factor(size);
    }
    let still = editor.settings.less_motion;
    let motion = if still {
        0.0
    } else {
        egui::Style::default().animation_time
    };
    if ctx.global_style().animation_time != motion {
        ctx.all_styles_mut(|style| style.animation_time = motion);
    }
    if ctx.options(|options| options.zoom_with_keyboard) {
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
    }
}

/// Acts on the editor's own keys pressed this frame. A field being typed into keeps the keys it
/// edits with: its own undo and redo.
pub fn shortcuts(editor: &mut Editor, ctx: &Context) {
    if !ctx.text_edit_focused() {
        let (undo, redo) =
            ctx.input_mut(|i| (EditorKey::Undo.consume(i), EditorKey::Redo.consume(i)));
        if redo {
            editor.redo();
        } else if undo {
            editor.undo();
        }
    }
    let pressed = ctx.input_mut(|i| {
        [
            EditorKey::Back,
            EditorKey::Forward,
            EditorKey::Search,
            EditorKey::New,
            EditorKey::NextTab,
            EditorKey::CloseTab,
            EditorKey::KeySheet,
            EditorKey::Larger,
            EditorKey::Smaller,
            EditorKey::StopPlay,
            EditorKey::PlayFromStart,
            EditorKey::PlayHere,
        ]
        .into_iter()
        .filter(|key| key.consume(i))
        .collect::<Vec<_>>()
    });
    if !editor.dialogs.is_empty() {
        return;
    }
    for key in pressed {
        match key {
            EditorKey::Search if editor.project.is_some() => editor.search.reach(),
            EditorKey::Back => editor.go_back(),
            EditorKey::Forward => editor.go_forward(),
            EditorKey::New => lists::new_by_key(editor),
            EditorKey::NextTab => editor.next_tab(),
            EditorKey::CloseTab => editor.close_tabs(TabsClosed::One(editor.tabs.front())),
            EditorKey::KeySheet => editor.open_page(EditorPage::Help),
            EditorKey::Larger => resize_text(editor, 1),
            EditorKey::Smaller => resize_text(editor, -1),
            EditorKey::PlayFromStart => play::start(editor, None),
            EditorKey::StopPlay => play::stop(editor),
            EditorKey::PlayHere => try_this::act(editor),
            _ => {}
        }
    }
    if editor.play.running.is_some() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
}

fn resize_text(editor: &mut Editor, steps: i32) {
    editor.settings.text_size = editor.settings.text_size.stepped(steps);
    editor.save_settings();
}

/// Moves the keys to the next region of the window this pass drew, after the one they are in.
fn walk_regions(editor: &Editor, ctx: &Context) {
    let regions = shown::pass(ctx).regions;
    let at = shown::keyboard_region(ctx);
    let next = match at.and_then(|at| regions.iter().position(|(region, _)| *region == at)) {
        Some(at) => (at + 1) % regions.len(),
        None => 0,
    };
    let Some((region, _)) = regions.get(next) else {
        return;
    };
    let tree = (*region == EditorRegion::List && !editor.lists.shows_scene())
        .then(|| lists::tree_id(lists::open_list(editor)))
        .filter(|id| ctx.read_response(*id).is_some());
    let reached = tree.unwrap_or_else(|| region_id(*region));
    ctx.memory_mut(|memory| memory.request_focus(reached));
}

/// Closes the open game and goes on to `then` once everything done to it is on disk. What can't
/// be written keeps it open, the line saying so, and so does an edit the game turns out not to load
/// with, which the line tells of.
pub(crate) fn request_close(editor: &mut Editor, then: CloseThen) {
    editor.views.area.end_strokes();
    if editor.has_asked() {
        editor.closes_once_done = Some(then);
        return;
    }
    let taken_back = editor.taken_back;
    editor.when_written(CLOSING, move |editor| {
        if editor.taken_back != taken_back && editor.project.is_some() {
            return;
        }
        let refusal = editor.project.as_ref().and_then(Project::unwritten);
        let Some(refusal) = refusal else {
            finish_close(editor, then);
            return;
        };
        editor.closing = Some(then);
        editor.tell_standing(
            format!(
                "Not closed, since {} can't be saved: {}",
                title_of_file(&refusal.file),
                refusal.reason
            ),
            vec![MessageAction::CloseAnyway],
        );
    });
}

/// Goes on closing the game where that waits for what was asked of it, once all of it is done.
pub(crate) fn close_once_done(editor: &mut Editor) {
    if !editor.has_asked()
        && let Some(then) = editor.closes_once_done.take()
    {
        request_close(editor, then);
    }
}

pub(crate) fn finish_close(editor: &mut Editor, then: CloseThen) {
    match then {
        CloseThen::Quit => {
            editor.close_project();
            editor.when_idle(CLOSING, |editor| editor.quit = true);
        }
        CloseThen::Close => editor.close_project(),
        CloseThen::Open(folder) => editor.open_folder(&folder),
    }
}

pub(crate) fn pretty_path(path: &Path) -> String {
    let text = path.display().to_string();
    match dirs::home_dir() {
        Some(home) if path.starts_with(&home) => format!(
            "~/{}",
            path.strip_prefix(&home)
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ),
        _ => text,
    }
}

/// The newest message, with what can be done about it, lying over the top of what the window shows
/// in `under`, so nothing moves as one comes and goes. The places it tells of unfold under it.
fn line(editor: &mut Editor, ctx: &Context, under: Rect) {
    let Some(message) = editor.messages.newest() else {
        return;
    };
    let actions = editor.message_actions();
    let buttons: Vec<LineButton> = actions
        .iter()
        .map(|action| LineButton {
            label: action.label(message),
            key: action.key().map(EditorKey::cap),
            leads: action.opens_a_page(),
            refused: action.refused(editor),
        })
        .collect();
    let waiting = editor.messages.waiting();
    let text = message.text.clone();
    let places = if message.unfolded {
        message.places.clone()
    } else {
        Arc::default()
    };
    let unfolded = match places.len() {
        0 => 0.0,
        count => count.min(PLACES_SHOWN) as f32 * PLACE_ROW + PLACES_FOOT,
    };
    let room = under.with_max_y(under.min.y + message_line::HEIGHT);
    let whole = room.with_max_y(room.max.y + unfolded);
    let shown = egui::Area::new(Id::new("line"))
        .order(egui::Order::Middle)
        .fixed_pos(whole.min)
        .constrain(false)
        .show(ctx, |ui| {
            ui.set_min_size(whole.size());
            ui.set_max_size(whole.size());
            let depth = sheet::shadow(sheet::Depth::Front);
            ui.painter().add(depth.as_shape(whole, 0.0));
            sheet::vellum(ui.painter(), whole);
            shown::cover(ctx, whole);
            region(ui, EditorRegion::Line, whole);
            let line = MessageLine {
                text: &text,
                buttons: &buttons,
                waiting,
            };
            let mut strip = ui.new_child(egui::UiBuilder::new().max_rect(room));
            let shown = message_line::show(&mut strip, &line);
            ui.add_space(message_line::HEIGHT);
            (shown, places_left(editor, ui, &places))
        });
    let (output, (places, opened)) = shown.inner;
    let labels: Vec<&str> = buttons.iter().map(|button| button.label).collect();
    shown::line(
        ctx,
        ShownLine {
            buttons: labels
                .into_iter()
                .chain(["Close"])
                .zip(&output.buttons)
                .map(|(label, rect)| (label, *rect))
                .collect(),
            text,
            waiting,
            places,
        },
    );
    let files = editor.project.as_ref().map(|project| &project.files);
    let page = opened.zip(files).and_then(|((place, press), files)| {
        Some((EditorPage::of_file(files, &place.file)?, place, press))
    });
    if let Some((page, place, press)) = page {
        editor.follow(press, |editor| editor.open_page(page));
        if let Some(node) = &place.node {
            select_node(editor, &place.file, node);
        }
    }
    match output.answer {
        Some(LineAnswer::Button(index, press)) => {
            editor.follow(press, |editor| editor.answer_message(actions[index]));
        }
        Some(LineAnswer::Close) => editor.close_message(),
        None => {}
    }
}

const PLACES_SHOWN: usize = 8;
const PLACE_ROW: f32 = 26.0;
const PLACES_FOOT: f32 = 8.0;
const PLACE_NAMES: f32 = 460.0;

/// The `places` a message tells of, each a link to its thing with what is wrong with it.
/// Gives where each stands, and the one pressed.
fn places_left(
    editor: &Editor,
    ui: &mut egui::Ui,
    places: &[MessagePlace],
) -> (Vec<ShownPlaceLeft>, Option<(MessagePlace, LinkPress)>) {
    let mut drawn = Vec::new();
    let mut opened = None;
    let Some(project) = editor.project.as_ref().filter(|_| !places.is_empty()) else {
        return (drawn, opened);
    };
    let index = project.files.index();
    egui::ScrollArea::vertical()
        .id_salt("places")
        .max_height(PLACES_SHOWN as f32 * PLACE_ROW)
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for place in places {
                let row = egui::vec2(ui.available_width(), PLACE_ROW);
                let left_to_right = egui::Layout::left_to_right(egui::Align::Center);
                ui.allocate_ui_with_layout(row, left_to_right, |ui| {
                    ui.add_space(12.0);
                    let (icon, _) =
                        ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
                    let kind = icons::of_file(&index, &place.file);
                    kind.paint(ui.painter(), icon, IconTone::Normal);
                    let names = egui::vec2(PLACE_NAMES, PLACE_ROW);
                    let link = ui.allocate_ui_with_layout(names, left_to_right, |ui| {
                        ui.set_min_width(PLACE_NAMES);
                        let link = egui::Label::new(face::bold(&place.name))
                            .truncate()
                            .sense(egui::Sense::click());
                        ui.add(link).on_hover_cursor(egui::CursorIcon::PointingHand)
                    });
                    if let Some(press) = link::pressed(&link.inner) {
                        opened = Some((place.clone(), press));
                    }
                    ui.label(face::secondary(&place.said));
                    drawn.push(ShownPlaceLeft {
                        file: place.file.clone(),
                        name: place.name.clone(),
                        said: place.said.clone(),
                        rect: link.inner.rect,
                    });
                });
            }
        });
    (drawn, opened)
}

fn workspace(editor: &mut Editor, root: &mut egui::Ui) {
    let ctx = root.ctx().clone();
    let bar = egui::Panel::left("main menu")
        .exact_size(main_menu::WIDTH)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            region(ui, EditorRegion::Menu, ui.max_rect());
            lists::main_menu(editor, ui)
        });
    shown::sections(&ctx, bar.inner);
    panel::divide(root, bar.response.rect, panel::Edge::Right);
    let over_page = lists::narrow(&ctx);
    if lists::is_shown(editor, &ctx) && !over_page {
        list_panel(editor, root);
    }
    let page = root.available_rect_before_wrap();
    pages(editor, root);
    if lists::is_shown(editor, &ctx) && over_page {
        list_over(editor, &ctx, page);
    }
}

fn pages(editor: &mut Editor, root: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            tabs(editor, ui);
            page::show(editor, ui);
        });
}

const PANEL_WIDTHS: std::ops::RangeInclusive<f32> = 200.0..=640.0;

fn list_panel(editor: &mut Editor, root: &mut egui::Ui) {
    let shown = panel::resizable(
        root,
        Id::new("list"),
        panel::Edge::Left,
        panel_width(editor).0,
        PANEL_WIDTHS,
        |ui| list_content(editor, ui),
    );
    let rect = shown.response.rect;
    panel::divide(root, rect, panel::Edge::Right);
    let width = PanelWidth(rect.width().round());
    let settled = root.input(|i| !i.pointer.any_down());
    if settled && panel_width(editor) != width {
        editor.remember(|game| game.panel_width = width);
    }
}

fn panel_width(editor: &Editor) -> PanelWidth {
    editor
        .remembered()
        .map_or_else(PanelWidth::default, |game| game.panel_width)
}

fn list_over(editor: &mut Editor, ctx: &Context, page: Rect) {
    let width = panel_width(editor).0.min(page.width() - 24.0);
    let room = Rect::from_min_size(page.min, egui::vec2(width, page.height()));
    let shown = egui::Area::new(Id::new("list over page"))
        .order(egui::Order::Middle)
        .fixed_pos(room.min)
        .show(ctx, |ui| {
            ui.set_min_size(room.size());
            ui.set_max_size(room.size());
            ui.painter()
                .add(sheet::shadow(sheet::Depth::Front).as_shape(room, 0.0));
            sheet::vellum(ui.painter(), room);
            list_content(editor, ui);
            panel::divide(ui, room, panel::Edge::Right);
        });
    shown::cover(ctx, room);
    let left = ctx.input(|i| {
        i.pointer.any_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|at| page.contains(at) && !shown.response.rect.contains(at))
    });
    if left || (!ctx.text_edit_focused() && ctx.input_mut(|i| EditorKey::Cancel.consume(i))) {
        lists::close_over_page(editor);
    }
}

fn list_content(editor: &mut Editor, ui: &mut egui::Ui) {
    region(ui, EditorRegion::List, ui.max_rect());
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            lists::show(editor, ui);
        });
}

fn tabs(editor: &mut Editor, ui: &mut egui::Ui) {
    let front = editor.tabs.front();
    let pages: Vec<EditorPage> = editor.tabs.pages().cloned().collect();
    if pages.is_empty() {
        return;
    }
    let strip: Vec<tab_strip::StripTab> = pages
        .iter()
        .map(|page| {
            let icon = page.icon();
            tab_strip::StripTab {
                icon: icon.icon,
                icon_color: icon.color(IconTone::Normal),
                title: editor.page_title(page),
            }
        })
        .collect();
    let drawn = tab_strip::show(ui, &strip, front);
    shown::tabs(
        ui.ctx(),
        strip
            .into_iter()
            .zip(&drawn.tabs)
            .zip(&pages)
            .enumerate()
            .map(|(index, ((tab, response), page))| ShownTab {
                title: tab.title,
                file: page.file(),
                front: index == front,
                rect: response.rect,
            })
            .collect(),
    );
    let mut closing = drawn.closed.map(TabsClosed::One);
    for (index, response) in drawn.tabs.iter().enumerate() {
        response.context_menu(|ui| {
            for (label, closed) in [
                ("Close", TabsClosed::One(index)),
                ("Close the others", TabsClosed::Others(index)),
                ("Close those to the right", TabsClosed::ToTheRight(index)),
                ("Close all", TabsClosed::All),
            ] {
                if ui::menu::entry(ui, label).clicked() {
                    closing = Some(closed);
                    ui.close();
                }
            }
        });
    }
    if let Some(closed) = closing {
        editor.close_tabs(closed);
    } else if let Some(picked) = drawn.picked {
        editor.show_tab(picked);
    }
}

fn empty_page(ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.3);
        ui.label(theme::muted("Nothing is open").size(20.0));
        ui.add_space(8.0);
        ui.label(theme::muted("Pick a thing in a list, or search for one"));
        ui.add_space(8.0);
        controls::key_hint(ui, &EditorKey::Search.cap());
        ui.add_space(4.0);
        ui.label(face::small_faint("search everything"));
    });
}
