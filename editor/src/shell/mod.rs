pub mod dialogs;
pub mod history;
pub mod output;
pub mod report;
pub mod start;
pub mod unused_dialog;

use std::mem;
use std::path::Path;
use std::time::Duration;
use ui::egui;
use ui::egui_dock;
use ui::panel;
use ui::theme;

use engine::core::content::{ContentFile, LoadReport};
use engine::core::vfx::{VfxDef, VfxShaderDef};
use engine::systems::actor::preset::ModelPresetDef;
use engine::systems::actor::skeleton::SkeletonDef;
use engine::systems::actor::stance::StanceDef;
use engine::systems::class::ClassDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::item::ItemDef;
use engine::systems::npc::NpcDef;
use engine::systems::player::snapshot::CharacterSnapshot;
use ui::controls::{self, Pill};
use ui::egui::text::{LayoutJob, TextFormat};
use ui::egui::{Align, Context, Layout};
use ui::egui_dock::{DockArea, DockState, TabViewer};
use ui::face::{self, TextRole};
use ui::menu;
use ui::sheet::TabSize;
use ui::{float, ink, sheet};

use crate::app::{BottomTab, Editor, LeftTab};
use crate::icons::IconTone;
use crate::keymap::EditorKey;
use crate::modal::{CloseDialog, CloseThen, ModalDialog};
use crate::play;
use crate::project::{self, EditRefusal};
use crate::tabs::active_tab;
use crate::tabs::{DockRequest, EditorTab};
use crate::views::script::{self, keys::ScriptKeys};
use crate::views::{
    self, area, character, class, item, model, model_part, model_preset, npc, prop, recipe_book,
    skeleton, spreadsheet, stance, vfx, world,
};
use crate::widgets::VIEW_PADDING;
use crate::{content_tree, row_form, shown, widgets};

pub fn show(editor: &mut Editor, ctx: &Context) {
    crate::busy::show(editor, ctx);
    editor.status.right.clear();
    shortcuts(editor, ctx);
    play::status(editor);
    let mut root = egui::Ui::new(
        ctx.clone(),
        "viewport".into(),
        egui::UiBuilder::new()
            .layer_id(egui::LayerId::background())
            .max_rect(ctx.viewport_rect()),
    );
    sheet::vellum(root.painter(), ctx.viewport_rect());
    top_bar(editor, &mut root);
    editor.place_tabs();
    if editor.project.is_some() {
        workspace(editor, &mut root);
        report::not_loaded(editor, ctx);
        if !editor.busy.is_busy() {
            dropped_files(editor, ctx);
        }
    } else if editor.start.opening.is_none() {
        start::show(editor, &mut root);
    }
    dialogs::show(editor, ctx);
    if let Some(text) = editor.copied.take() {
        ctx.copy_text(text);
    }
    toast(editor, ctx);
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

/// Acts on the editor's own keys pressed this frame. A field being typed into keeps the keys it
/// edits with: its own undo and redo, and the script view's keys.
pub fn shortcuts(editor: &mut Editor, ctx: &Context) {
    let script_shown = editor.views.script.shown_rect.take();
    if !ctx.text_edit_focused() {
        let script_tab = matches!(active_tab(editor), Some(EditorTab::Script(_)));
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
    let (save, search, quit, close) = ctx.input_mut(|i| {
        (
            EditorKey::Save.consume(i),
            EditorKey::Search.consume(i),
            EditorKey::Quit.consume(i),
            EditorKey::CloseTab.consume(i),
        )
    });
    if save {
        editor.save();
    }
    if search {
        content_tree::focus_search(editor);
    }
    if quit {
        request_close(editor, CloseThen::Quit);
    }
    if close
        && let Some(path) = editor.dock.focused_leaf()
        && let Ok(leaf) = editor.dock.leaf(path)
        && leaf.tabs().get(leaf.active.0).is_some()
    {
        editor
            .dock
            .remove_tab(egui_dock::TabPath::from((path, leaf.active)));
    }
    if ctx.input_mut(|i| EditorKey::FrameRate.consume(i)) {
        toggle_frame_rate(editor);
    }
    if ctx.input_mut(|i| EditorKey::KeySheet.consume(i))
        && !editor
            .dialogs
            .iter()
            .any(|dialog| matches!(dialog, ModalDialog::Keys))
    {
        editor.dialogs.push(ModalDialog::Keys);
    }
    let (play_from_start, stop, play_here, played) = ctx.input_mut(|i| {
        (
            EditorKey::PlayFromStart.consume(i),
            EditorKey::StopPlay.consume(i),
            EditorKey::PlayHere.consume(i),
            EditorKey::PlayedCharacter.consume(i),
        )
    });
    if play_from_start {
        play::start(editor, None);
    }
    if stop {
        play::stop(editor);
    }
    if play_here {
        views::play_here(editor);
    }
    if played {
        play::edit_test_characters(editor);
    }
    if editor.play.running.is_some() {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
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

fn top_bar(editor: &mut Editor, root: &mut egui::Ui) {
    let bar = egui::Panel::top("top")
        .exact_size(TOP_BAR_HEIGHT)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)))
        .show(root, |ui| {
            ui.horizontal_centered(|ui| {
                ui.menu_button(face::bold("File"), |ui| {
                    let has_project = editor.project.is_some();
                    if ui
                        .add_enabled(
                            has_project,
                            widgets::shortcut_button("Save", EditorKey::Save),
                        )
                        .clicked()
                    {
                        editor.save();
                        ui.close();
                    }
                    if menu::entry_if(ui, has_project, "Close project").clicked() {
                        request_close(editor, CloseThen::Close);
                        ui.close();
                    }
                    ui.separator();
                    if menu::entry_if(ui, has_project, "Find unused content…").clicked() {
                        unused_dialog::find_unused(editor);
                        ui.close();
                    }
                    if menu::entry(ui, "Video settings…").clicked() {
                        editor.dialogs.push(ModalDialog::Video);
                        ui.close();
                    }
                    if menu::entry(ui, "Game binaries…").clicked() {
                        editor.dialogs.push(ModalDialog::Binaries);
                        ui.close();
                    }
                    if ui
                        .add(widgets::shortcut_button("Keys", EditorKey::KeySheet))
                        .clicked()
                    {
                        editor.dialogs.push(ModalDialog::Keys);
                        ui.close();
                    }
                    let frame_rate = if editor.settings.frame_rate {
                        "Hide FPS"
                    } else {
                        "Show FPS"
                    };
                    if ui
                        .add(widgets::shortcut_button(frame_rate, EditorKey::FrameRate))
                        .clicked()
                    {
                        toggle_frame_rate(editor);
                        ui.close();
                    }
                    if ui
                        .add(widgets::shortcut_button("Quit", EditorKey::Quit))
                        .clicked()
                    {
                        request_close(editor, CloseThen::Quit);
                        ui.close();
                    }
                });
                if let Some(project) = &editor.project {
                    ui.label(face::secondary(pretty_path(&project.root)));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if editor.project.is_none() {
                        return;
                    }
                    play::top_bar(editor, ui);
                    if let Some(project) = &editor.project {
                        let unsaved = project.unsaved().len();
                        if let Some(reason) = &project.read_only {
                            controls::pill(ui, "read-only", Pill::Gold).on_hover_text(reason);
                        } else if project.loading() {
                            controls::pill(ui, "applying…", Pill::Ink);
                            ui.ctx().request_repaint_after(Duration::from_millis(50));
                        } else if let Some(report) = &project.report {
                            controls::pill(ui, "does not load", Pill::Rubric)
                                .on_hover_text(report_summary(report));
                        } else if unsaved > 0 {
                            controls::pill(ui, &format!("{unsaved} unsaved"), Pill::Ink);
                        } else {
                            controls::pill(ui, "saved", Pill::Verdigris);
                        }
                    }
                });
            });
        });
    panel::divide(root, bar.response.rect, panel::Edge::Bottom);
}

fn toggle_frame_rate(editor: &mut Editor) {
    editor.settings.frame_rate = !editor.settings.frame_rate;
    editor.save_settings();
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

fn workspace(editor: &mut Editor, root: &mut egui::Ui) {
    status_bar(editor, root);
    let content = egui::Panel::left("content")
        .resizable(true)
        .default_size(270.0)
        .size_range(200.0..=520.0)
        .show_separator_line(false)
        .frame(egui::Frame::new())
        .show(root, |ui| {
            let tabs = views::left_tabs(editor);
            if !tabs.iter().any(|tab| tab.key == editor.left_tab) {
                editor.left_tab = LeftTab::Content;
            }
            sheet::tabs(
                ui,
                TabSize::Sub,
                &tabs,
                &mut editor.left_tab,
                ui.available_width(),
            );
            panel::rest(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| match editor.left_tab {
                        LeftTab::Content => content_tree::show(editor, ui),
                        LeftTab::Scene => {
                            ui.set_min_height(ui.available_height());
                            views::left_show(editor, ui);
                        }
                    });
            });
        });
    panel::divide(root, content.response.rect, panel::Edge::Right);
    shown::panel(root.ctx(), "content", content.response.rect);
    let bottom_tabs = views::bottom_tabs(editor);
    if !bottom_tabs.iter().any(|tab| tab.key == editor.bottom_tab) {
        editor.bottom_tab = bottom_tabs
            .first()
            .map(|tab| tab.key)
            .unwrap_or(BottomTab::History);
    }
    let bottom = egui::Panel::bottom("bottom")
        .resizable(true)
        .default_size(248.0)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin {
            top: 6,
            ..egui::Margin::ZERO
        }))
        .show(root, |ui| {
            sheet::tabs(
                ui,
                TabSize::Sub,
                &bottom_tabs,
                &mut editor.bottom_tab,
                ui.available_width(),
            );
            panel::rest(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_min_height(ui.available_height());
                        match editor.bottom_tab {
                            BottomTab::History => history::show(editor, ui),
                            BottomTab::Output => output::show(editor, ui),
                            other => views::bottom_show(editor, ui, other),
                        }
                    });
            });
        });
    panel::divide(root, bottom.response.rect, panel::Edge::Top);
    shown::panel(root.ctx(), "bottom", bottom.response.rect);
    let mut dock = mem::replace(&mut editor.dock, DockState::new(Vec::new()));
    egui::CentralPanel::default()
        .frame(egui::Frame::new())
        .show(root, |ui| {
            if dock.iter_all_tabs().next().is_none() {
                empty_centre(ui);
                return;
            }
            let style = dock_style(ui.style());
            let mut viewer = Viewer { editor };
            DockArea::new(&mut dock)
                .style(style)
                .show_leaf_close_all_buttons(false)
                .show_leaf_collapse_buttons(false)
                .show_inside(ui, &mut viewer);
        });
    editor.dock = dock;
    editor.serve_dock_requests();
}

fn empty_centre(ui: &mut egui::Ui) {
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() * 0.3);
        ui.label(theme::muted("Nothing is open").size(20.0));
        ui.add_space(8.0);
        ui.label(theme::muted(
            "Pick a row or a file on the left, or search them all",
        ));
        ui.add_space(8.0);
        controls::key_hint(ui, &EditorKey::Search.cap());
    });
}

const TOP_BAR_HEIGHT: f32 = 42.0;
pub(crate) const STATUS_HEIGHT: f32 = 24.0;

fn dock_style(egui_style: &egui::Style) -> egui_dock::Style {
    let mut style = egui_dock::Style::from_egui(egui_style);
    let top = egui::CornerRadius {
        nw: 4,
        ne: 4,
        sw: 0,
        se: 0,
    };
    let tab = |fill, outline, text| egui_dock::TabInteractionStyle {
        outline_color: outline,
        corner_radius: top,
        bg_fill: fill,
        text_color: text,
    };
    let lifted = tab(ink::LIGHT, ink::ink_wash(0.5), ink::RUBRIC);
    let lying = tab(ink::ink_wash(0.05), ink::ink_wash(0.35), ink::INK2);
    style.main_surface_border_stroke = egui::Stroke::NONE;
    style.tab_bar.fill_tab_bar = false;
    style.tab_bar.height = 30.0;
    style.tab_bar.bg_fill = egui::Color32::TRANSPARENT;
    style.tab_bar.hline_color = ink::ink_wash(0.35);
    style.tab_bar.corner_radius = egui::CornerRadius::ZERO;
    style.tab.active = lifted.clone();
    style.tab.focused = lifted.clone();
    style.tab.active_with_kb_focus = lifted.clone();
    style.tab.focused_with_kb_focus = lifted;
    style.tab.inactive = lying.clone();
    style.tab.inactive_with_kb_focus = lying;
    style.tab.hovered = tab(ink::gold_wash(0.2), ink::ink_wash(0.35), ink::INK);
    style.tab.hline_below_active_tab_name = false;
    style.tab.spacing = 4.0;
    style.tab.tab_body.bg_fill = egui::Color32::TRANSPARENT;
    style.tab.tab_body.inner_margin = egui::Margin::ZERO;
    style.tab.tab_body.stroke = egui::Stroke::NONE;
    style.separator.width = 1.0;
    style.separator.color_idle = ink::ink_wash(0.35);
    style.separator.color_hovered = ink::INK;
    style.separator.color_dragged = ink::INK;
    style.buttons.close_tab_color = ink::INK3;
    style.buttons.close_tab_active_color = ink::INK;
    style.buttons.close_tab_bg_fill = ink::ink_wash(0.08);
    style
}

fn report_summary(report: &LoadReport) -> String {
    const SHOWN: usize = 8;
    let mut lines: Vec<String> = report
        .errors
        .iter()
        .take(SHOWN)
        .map(|error| {
            let place = project::problem_place(&error.file, error.at.pointer());
            format!("{place}: {}", error.problem)
        })
        .collect();
    if report.errors.len() > SHOWN {
        lines.push(format!("… and {} more", report.errors.len() - SHOWN));
    }
    lines.join("\n")
}

fn status_bar(editor: &mut Editor, root: &mut egui::Ui) {
    let mut left = mem::take(&mut editor.status.left);
    if let Some(project) = &editor.project
        && project.broken_on_disk()
    {
        left = vec![
            pretty_path(&project.root),
            "not loaded".to_owned(),
            "loads again by itself when a file changes".to_owned(),
        ];
    } else if let Some(report) = editor
        .project
        .as_ref()
        .and_then(|project| project.report.as_ref())
    {
        let first = EditRefusal::of(report);
        left = vec!["does not load".to_owned(), first.place(), first.sentence()];
    } else if left.is_empty() {
        let selection = &editor.selection;
        if selection.keys.len() == 1 && selection.parts.is_empty() {
            left.push(crate::tabs::shown_path(&selection.keys[0]).to_owned());
        }
    }
    let place = editor.status.place.take();
    let right = mem::take(&mut editor.status.right);
    let working = working_on(editor);
    if working.is_some() {
        root.ctx().request_repaint_after(WORK_RETOLD);
    }
    let status = egui::Panel::bottom("status")
        .exact_size(STATUS_HEIGHT)
        .show_separator_line(false)
        .frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(12, 0)))
        .show(root, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 14.0;
                for segment in &left {
                    ui.label(face::small_faint(segment));
                }
                if let Some(place) = &place {
                    place.trail_on(ui.label(face::small_faint(&place.label)));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    ui.label(face::small_faint(working.as_deref().unwrap_or("Idle")));
                    for segment in right.iter().rev() {
                        ui.label(face::small_faint(segment));
                    }
                });
            });
        });
    panel::divide(root, status.response.rect, panel::Edge::Top);
}

/// What the editor works on: the foremost work under way. A step the editor takes no input
/// during says itself over the interface once it lasts.
fn working_on(editor: &Editor) -> Option<String> {
    let working = editor.under_way.foremost()?;
    Some(match working.count {
        1 => working.kind.name.to_owned(),
        count => format!(
            "{} · {}",
            working.kind.name,
            ui::words::thousands(count as usize)
        ),
    })
}

/// How soon the status bar tells again what the editor works on, while it works: work under way
/// asks for no frames of its own.
const WORK_RETOLD: Duration = Duration::from_millis(100);

struct Viewer<'a> {
    editor: &'a mut Editor,
}

impl TabViewer for Viewer<'_> {
    type Tab = EditorTab;

    fn id(&mut self, tab: &mut EditorTab) -> egui::Id {
        egui::Id::new(tab.clone())
    }

    fn title(&mut self, tab: &mut EditorTab) -> egui::WidgetText {
        let title = tab.title();
        let project = self.editor.project.as_ref();
        let unsaved = project
            .zip(tab.row())
            .is_some_and(|(project, (_, key))| project.holds_unsaved(&key));
        let mut job = LayoutJob::default();
        let italics = self.editor.preview.as_ref() == Some(tab);
        let format = TextFormat {
            italics,
            ..TextRole::Tab.format(egui::Color32::PLACEHOLDER)
        };
        let kind = tab.icon();
        job.append(
            kind.icon.glyph,
            0.0,
            TextFormat::simple(
                egui::FontId::new(TextRole::Tab.size(), kind.icon.weight.family()),
                kind.color(IconTone::Normal),
            ),
        );
        job.append(&title, 6.0, format);
        if unsaved {
            job.append(" \u{2022}", 0.0, TextRole::Tab.format(ink::OCHRE));
        }
        job.into()
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: &mut EditorTab) {
        match tab {
            EditorTab::World => world::show(self.editor, ui),
            EditorTab::Area { key } | EditorTab::Blueprint { key } => {
                area::show(self.editor, ui, key)
            }
            EditorTab::Script(owner) => script::show(self.editor, ui, owner),
            EditorTab::Model { key } => model::show(self.editor, ui, key),
            EditorTab::ModelPart { key } => model_part::show(self.editor, ui, key),
            EditorTab::Prop { key } => prop::show(self.editor, ui, key),
            EditorTab::Row { table, key } if table == ClassDef::TABLE => {
                class::show(self.editor, ui, key)
            }
            EditorTab::Row { table, key } if table == ItemDef::TABLE => {
                item::show(self.editor, ui, key)
            }
            EditorTab::Row { table, key } if table == NpcDef::TABLE => {
                npc::show(self.editor, ui, key)
            }
            EditorTab::Row { table, key } if table == ModelPresetDef::TABLE => {
                model_preset::show(self.editor, ui, key)
            }
            EditorTab::Row { table, key } if table == SkeletonDef::TABLE => {
                skeleton::show(self.editor, ui, key)
            }
            EditorTab::Row { table, key } if table == StanceDef::TABLE => {
                stance::show(self.editor, ui, key)
            }
            EditorTab::Row { table, key } if table == RecipeBookDef::TABLE => {
                recipe_book::show(self.editor, ui, key)
            }
            EditorTab::Spreadsheet { table } => spreadsheet::show(self.editor, ui, table),
            EditorTab::Row { .. }
            | EditorTab::Rows { .. }
            | EditorTab::Game
            | EditorTab::Asset { .. } => {
                egui::Frame::new()
                    .inner_margin(VIEW_PADDING)
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        match tab {
                            EditorTab::Row { table, key } if table == CharacterSnapshot::TABLE => {
                                character::show(self.editor, ui, key)
                            }
                            EditorTab::Row { table, key } if table == VfxDef::TABLE => {
                                vfx::show_vfx(self.editor, ui, key)
                            }
                            EditorTab::Row { table, key } if table == VfxShaderDef::TABLE => {
                                vfx::show_shader(self.editor, ui, key)
                            }
                            EditorTab::Row { table, key } => {
                                row_form::show_row_tab(self.editor, ui, table, key)
                            }
                            EditorTab::Rows { table, keys } => {
                                row_form::show_rows_tab(self.editor, ui, table, keys)
                            }
                            EditorTab::Game => row_form::settings::show_game(self.editor, ui),
                            EditorTab::Asset { path } => {
                                row_form::usages::show_asset(self.editor, ui, path)
                            }
                            _ => {}
                        }
                    });
            }
        }
    }

    fn on_tab_button(&mut self, tab: &mut EditorTab, response: &egui::Response) {
        response
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tab.title()));
        if response.double_clicked() && self.editor.preview.as_ref() == Some(tab) {
            self.editor.preview = None;
        }
    }

    fn context_menu(&mut self, ui: &mut egui::Ui, tab: &mut EditorTab, _: egui_dock::NodePath) {
        if menu::entry(ui, "Close all").clicked() {
            self.editor.dock_requests.push(DockRequest::CloseAll);
            ui.close();
        }
        if menu::entry(ui, "Close other tabs").clicked() {
            self.editor
                .dock_requests
                .push(DockRequest::CloseOthers(tab.clone()));
            ui.close();
        }
        if menu::entry(ui, "Close tabs to the right").clicked() {
            self.editor
                .dock_requests
                .push(DockRequest::CloseToTheRight(tab.clone()));
            ui.close();
        }
    }

    fn scroll_bars(&self, tab: &EditorTab) -> [bool; 2] {
        match tab {
            EditorTab::Area { .. }
            | EditorTab::Blueprint { .. }
            | EditorTab::World
            | EditorTab::Script(_)
            | EditorTab::Model { .. }
            | EditorTab::ModelPart { .. }
            | EditorTab::Prop { .. }
            | EditorTab::Spreadsheet { .. } => [false, false],
            EditorTab::Row { table, .. }
                if table == ItemDef::TABLE
                    || table == SkeletonDef::TABLE
                    || table == StanceDef::TABLE
                    || table == RecipeBookDef::TABLE =>
            {
                [false, false]
            }
            EditorTab::Row { table, key } if table == ClassDef::TABLE => [
                false,
                self.editor.views.class.page(key) == class::ClassPage::Levels,
            ],
            _ => [false, true],
        }
    }
}

fn toast(editor: &mut Editor, ctx: &Context) {
    let Some((text, since)) = &editor.toast else {
        return;
    };
    if since.elapsed().as_secs_f32() > 6.0 {
        editor.toast = None;
        return;
    }
    float::toast(ctx, text, since);
}

/// Files dropped onto the window go to the prop's tab in front, as its model; anywhere else they
/// are imported into the folder chosen in the content tree.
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
    match active_tab(editor) {
        Some(EditorTab::Prop { .. }) => editor.views.prop.drops = dropped,
        _ => {
            let folder = content_tree::current_folder(editor);
            crate::import::begin(editor, folder, dropped);
        }
    }
}
