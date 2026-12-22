//! The editor's window: a top bar, the line under it, the rail of sections, the list panel, and
//! the page in front under its tabs.

pub mod dialogs;
mod help;
pub mod history;
mod interface;
mod page;
mod play_log;
mod preferences;
mod problems;
pub mod start;
pub(crate) mod top_bar;

use std::path::Path;
use std::time::Duration;

use engine::systems::probe::EditorRegion;
use ui::egui::{self, Context, Id, Rect};
use ui::message_line::{self, LineAnswer, LineButton, MessageLine};
use ui::{controls, face, panel, rail, sheet, tab_strip, theme};

use crate::app::Editor;
use crate::icons::IconTone;
use crate::keymap::EditorKey;
use crate::lists;
use crate::modal::{CloseDialog, CloseThen, ModalDialog};
use crate::play;
use crate::shown::{self, ShownLine, ShownTab};
use crate::tabs::{EditorPage, TabsClosed, page_in_front};
use crate::user::PanelWidth;
use crate::views::{self, script::keys::ScriptKeys};

/// Tells of the region `ui` is about to draw in, which walking the regions reaches: what is drawn
/// next is what the keys go on to from there.
pub(crate) fn region(ui: &mut egui::Ui, region: EditorRegion, rect: Rect) {
    shown::region(ui.ctx(), region, rect);
    let response = ui.interact(
        rect,
        region_id(region),
        egui::Sense::focusable_noninteractive(),
    );
    if response.has_focus() {
        controls::focus_ring(ui.painter(), rect.shrink(2.0), 4.0);
    }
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
    line(editor, &mut root);
    if editor.project.is_some() {
        workspace(editor, &mut root);
        if !editor.busy.is_busy() {
            dropped_files(editor, ctx);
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
    ui::menu::walk(ctx);
    dialogs::show(editor, ctx);
    if let Some(text) = editor.copied.take() {
        ctx.copy_text(text);
    }
    if ctx.input(|i| i.viewport().close_requested()) && !editor.quit {
        if editor.busy.is_busy() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            return;
        }
        if editor.has_unsaved() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        request_close(editor, CloseThen::Quit);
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
/// edits with: its own undo and redo, and the script view's keys.
pub fn shortcuts(editor: &mut Editor, ctx: &Context) {
    let script_shown = editor.views.script.shown_rect.take();
    if !ctx.text_edit_focused() {
        let script_tab = matches!(page_in_front(editor), Some(EditorPage::Script(_)));
        let script_hovered = script_shown
            .zip(ctx.pointer_hover_pos())
            .is_some_and(|(rect, pos)| rect.contains(pos));
        if (script_tab || script_hovered) && editor.dialogs.is_empty() {
            editor.views.script.keys = ScriptKeys::take(ctx);
        }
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
            EditorKey::Save,
            EditorKey::Search,
            EditorKey::New,
            EditorKey::NextTab,
            EditorKey::CloseTab,
            EditorKey::Back,
            EditorKey::Forward,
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
            EditorKey::Save => editor.save(),
            EditorKey::Search if editor.project.is_some() => editor.search.reach(),
            EditorKey::New => lists::new_in_open_list(editor),
            EditorKey::NextTab => editor.next_tab(),
            EditorKey::CloseTab => editor.close_tabs(TabsClosed::One(editor.tabs.front())),
            EditorKey::Back => editor.go_back(),
            EditorKey::Forward => editor.go_forward(),
            EditorKey::KeySheet => editor.open_page(EditorPage::Help),
            EditorKey::Larger => resize_text(editor, 1),
            EditorKey::Smaller => resize_text(editor, -1),
            EditorKey::PlayFromStart => play::start(editor, None),
            EditorKey::StopPlay => play::stop(editor),
            EditorKey::PlayHere => views::play_here(editor),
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

pub(crate) fn request_close(editor: &mut Editor, then: CloseThen) {
    if editor.has_unsaved() {
        editor
            .dialogs
            .push(ModalDialog::Close(CloseDialog { then }));
    } else {
        finish_close(editor, then);
    }
}

pub(crate) fn finish_close(editor: &mut Editor, then: CloseThen) {
    match then {
        CloseThen::Quit => {
            editor.close_project();
            editor.quit = true;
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

/// The newest message, with what can be done about it: it takes its room only while there is one.
fn line(editor: &mut Editor, root: &mut egui::Ui) {
    let Some(message) = editor.messages.newest().cloned() else {
        return;
    };
    let actions = editor.message_actions();
    let buttons: Vec<LineButton> = actions
        .iter()
        .map(|action| LineButton {
            label: action.label(),
            key: action.key().map(EditorKey::cap),
        })
        .collect();
    let waiting = editor.messages.waiting();
    let shown = egui::Panel::top("line")
        .exact_size(message_line::HEIGHT)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            region(ui, EditorRegion::Line, ui.max_rect());
            message_line::show(
                ui,
                &MessageLine {
                    text: &message.text,
                    alarming: message.alarming,
                    buttons: &buttons,
                    waiting,
                },
            )
        });
    let labels = actions.iter().map(|action| action.label()).chain(["Close"]);
    shown::line(
        root.ctx(),
        ShownLine {
            text: message.text,
            alarming: message.alarming,
            buttons: labels
                .zip(&shown.inner.buttons)
                .map(|(label, rect)| (label, *rect))
                .collect(),
            waiting,
        },
    );
    match shown.inner.answer {
        Some(LineAnswer::Button(index)) => editor.answer_message(actions[index]),
        Some(LineAnswer::Close) => editor.close_message(),
        None => {}
    }
}

fn workspace(editor: &mut Editor, root: &mut egui::Ui) {
    let ctx = root.ctx().clone();
    let bar = egui::Panel::left("rail")
        .exact_size(rail::WIDTH)
        .resizable(false)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(root, |ui| {
            region(ui, EditorRegion::Rail, ui.max_rect());
            lists::rail(editor, ui)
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
    let shown = egui::Panel::left("list")
        .resizable(true)
        .default_size(editor.settings.list_panel_width.0)
        .size_range(PANEL_WIDTHS)
        .show_separator_line(false)
        .frame(egui::Frame::NONE)
        .show(root, |ui| list_content(editor, ui));
    let rect = shown.response.rect;
    panel::divide(root, rect, panel::Edge::Right);
    let width = PanelWidth(rect.width().round());
    let settled = root.input(|i| !i.pointer.any_down());
    if settled && editor.settings.list_panel_width != width {
        editor.settings.list_panel_width = width;
        editor.save_settings();
    }
}

fn list_over(editor: &mut Editor, ctx: &Context, page: Rect) {
    let width = editor.settings.list_panel_width.0.min(page.width() - 24.0);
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
            let unsaved = editor
                .project
                .as_ref()
                .zip(page.file())
                .is_some_and(|(project, file)| project.holds_unsaved(&file));
            tab_strip::StripTab {
                icon: icon.icon,
                icon_color: icon.color(IconTone::Normal),
                title: editor.page_title(page),
                pending: unsaved.then(|| "Not saved".to_owned()),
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

/// Files dropped onto the window go to the prop's page in front, as its model; anywhere else they
/// are imported beside what the open list holds.
fn dropped_files(editor: &mut Editor, ctx: &Context) {
    let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .map(|file| file.path().to_path_buf())
            .collect()
    });
    if dropped.is_empty() {
        return;
    }
    match page_in_front(editor) {
        Some(EditorPage::Prop { .. }) => editor.views.prop.drops = dropped,
        _ => {
            let folder = lists::current_folder(editor);
            crate::import::begin(editor, folder, dropped);
        }
    }
}
