use std::path::PathBuf;

use engine::core::content::ContentFile;
use engine::core::math::Pos;
use engine::core::script::ScriptDef;
use engine::core::units::{Degrees, HourOfDay, Meters};
use engine::systems::actor::Action;
use engine::systems::actor::model::ModelDef;
use engine::systems::actor::skeleton::{BuildName, Clip, SkeletonDef};
use engine::systems::actor::stance::HandIndex;
use engine::systems::area::AreaDef;
use engine::systems::area::blueprint::BlueprintDef;
use engine::systems::area::prop::PropDef;
use engine::systems::class::ClassDef;
use engine::systems::item::ItemDef;
use serde::{Deserialize, Serialize};
use strum::VariantNames;

use crate::app::Editor;
use crate::clipboard::{Clipboard, SceneClip};
use crate::deletion;
use crate::lists::{self, EditorSection, LISTS};
use crate::messages::MessageAction;
use crate::modal::{ModalDialog, NewGameDialog};
use crate::naming;
use crate::play;
use crate::project::RowSelection;
use crate::shell;
use crate::tabs::{EditorPage, page_in_front};
use crate::thing_menu::{self, ThingAction};
use crate::user::TableFilter;
use crate::views::area::StagePart;
use crate::views::area::resize::ResizeDialog;
use crate::views::area::{self as area_view, blueprint};
use crate::views::character::CharacterSection;
use crate::views::class;
use crate::views::item::{self, ItemPage};
use crate::views::script::{ScriptPart, ScriptRow, session::PendingScriptAction};
use crate::views::skeleton::preview::PreviewPlays;
use crate::views::skeleton::{self, SkeletonPage};
use crate::{import, rows};

#[derive(Clone, Debug, Deserialize, Serialize, VariantNames)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum SceneStep {
    Area(String),
    Blueprint(String),
    Prop(String),
    /// Arms a kind in the open area view, or goes back to Select without one.
    Arm(#[serde(default)] Option<area_view::kinds::Armed>),
    Overlay(area_view::AreaOverlay),
    /// Shows the open area under the spell at `index` of its climate.
    Spell {
        index: usize,
    },
    /// Shows every area at this hour of the game's day, each time-driven thing as a player
    /// finds it then.
    Hour(HourOfDay),
    /// Looks at `at` on the open area or blueprint, its middle where none is given, from
    /// `distance` off, turned to `yaw` and tilted to `pitch` where given.
    Camera {
        #[serde(default)]
        at: Option<Pos<Meters>>,
        distance: Meters,
        #[serde(default)]
        yaw: Option<Degrees>,
        #[serde(default)]
        pitch: Option<Degrees>,
    },
    /// Holds the row `row` of the open area's scene tree hovered, "" the whole scene, as the
    /// pointer over it would.
    Hover {
        row: String,
    },
    Resize(String),
    Row {
        table: String,
        key: String,
    },
    Rows {
        table: String,
        keys: Vec<String>,
    },
    Part {
        table: String,
        key: String,
        nodes: Vec<String>,
    },
    Fold {
        table: String,
        modules: Vec<usize>,
    },
    Unfold {
        table: String,
        modules: Vec<usize>,
    },
    /// Opens the page of a new thing of this kind, its name still to be typed.
    New(String),
    /// Types this in the place of the name on the page in front.
    Name(String),
    /// Makes or renames the thing whose name was typed.
    NameDone,
    Rename {
        key: String,
        name: String,
    },
    /// Copies the thing at this path beside it, with the copy's name up for typing.
    Duplicate(String),
    /// Deletes the things at these paths.
    Delete(Vec<String>),
    /// Unfolds the places the line tells of, or folds them away again.
    ShowPlaces,
    /// Has what named the things the line tells were deleted name the one at this path.
    UseInstead(String),
    /// Opens the box that asks a new game's name, with this typed in it.
    NewGame {
        name: String,
        folder: PathBuf,
    },
    /// Makes a new game and opens it.
    MakeGame {
        name: String,
        folder: PathBuf,
    },
    Play,
    Clipboard {
        key: String,
        node: String,
    },
    Script(String),
    Node(Vec<String>),
    /// Links the output of `from` labelled `output` to `to`.
    Connect {
        from: String,
        output: String,
        to: String,
    },
    /// Shows this under the canvas of a script.
    ScriptPart(ScriptPart),
    /// Shows this under the stage of an area or a blueprint.
    StagePart(StagePart),
    /// Opens the body at this path.
    Model(String),
    Skeleton(SkeletonStep),
    /// Opens the item at `key` on `page`.
    Item {
        key: String,
        page: ItemPage,
    },
    Sheet(SheetStep),
    CharacterSection(CharacterSection),
    Tree {
        key: String,
        node: Option<String>,
    },
    /// Opens this page in the tab in front.
    Page(EditorPage),
    /// Opens this page in a tab of its own.
    Tab(EditorPage),
    /// Shows the list last open in this section.
    Section(EditorSection),
    /// Shows the list of this title.
    List(String),
    /// Types this into the filter of the open list.
    Filter(String),
    /// Whether the open list shows only what nothing in the game leads to.
    NotUsed(bool),
    /// Types this into the search over the whole game.
    Search(String),
    /// Opens this menu of the window's.
    Menu(WindowMenu),
    /// Reads `sources` to import into `folder`, opening the list of what they hold.
    Import {
        folder: String,
        sources: Vec<PathBuf>,
    },
    Game,
    Asset(String),
    /// Writes the window as a PNG at this path once the scene stands, then goes on with the rest.
    Screenshot(PathBuf),
    /// Selects these rows of the open area's or blueprint's scene.
    Select(Vec<String>),
    /// Moves these rows of the open area's or blueprint's scene `dx` and `dy` metres along the
    /// ground, as dragging them there does.
    Drag {
        rows: Vec<String>,
        dx: f64,
        dy: f64,
    },
    /// Holds the stage of the open area or blueprint hovered over this point of the ground, as the
    /// pointer resting there would.
    HoverViewport {
        x: f64,
        y: f64,
    },
    Undo,
    Redo,
}

/// A menu of the window round the page, which a scene opens as a press on its button does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMenu {
    /// The game's, at the name of the game.
    Game,
    /// The steps undo and redo go through.
    Steps,
    /// The other lists of the section.
    Lists,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SkeletonStep {
    Open(String),
    Page(SkeletonPage),
    /// Plays this clip on the preview, none standing the rig at rest.
    Clip(Option<Clip>),
    /// Plays this action on the preview, as the model's sets name its clip.
    Action(Action),
    /// Shows the rig as the model at this path.
    Model(String),
    /// Puts the item at this path in the hand at this place in the list.
    Held {
        hand: usize,
        item: String,
    },
    /// Shows the sets page's cells of this build, none for the first.
    Build(Option<BuildName>),
    /// Chooses the hand at this place in the list on the hands page.
    Hand(usize),
    /// Chooses the layer at this place in the list on the layers page.
    Layer(usize),
    /// Opens the picker of the sets page's cell for this row in the stance at this path, base when
    /// none.
    Cell {
        row: skeleton::sets::SetRow,
        #[serde(default)]
        stance: Option<String>,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SheetStep {
    Open(String),
    Columns(Vec<String>),
    Sort {
        column: String,
        #[serde(default)]
        order: SortOrder,
    },
    Filter(Vec<TableFilter>),
    Cell {
        key: String,
        column: String,
        #[serde(default)]
        editing: bool,
    },
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SortOrder {
    Asc,
    #[default]
    Desc,
}

pub fn open(editor: &mut Editor, steps: &[SceneStep]) {
    for (at, step) in steps.iter().enumerate() {
        if editor.busy.is_busy() {
            let rest = steps[at..].to_vec();
            editor.when_idle("Setting the scene", move |editor| open(editor, &rest));
            return;
        }
        if let SceneStep::Screenshot(path) = step {
            editor.shot = Some(PendingShot {
                path: path.clone(),
                rest: steps[at + 1..].to_vec(),
            });
            return;
        }
        open_one(editor, step);
    }
}

/// A picture of the window the scene waits on, and the steps it goes on with once it is taken.
#[derive(Clone, Debug)]
pub struct PendingShot {
    pub path: PathBuf,
    pub rest: Vec<SceneStep>,
}

fn scene_in_front(editor: &Editor) -> Option<(&'static str, String)> {
    let key = bundle_in_front(editor)?;
    let table = if editor.read::<AreaDef>(&key).is_some() {
        AreaDef::TABLE
    } else {
        BlueprintDef::TABLE
    };
    Some((table, key))
}

fn bundle_in_front(editor: &Editor) -> Option<String> {
    let page = page_in_front(editor)?;
    page.scene().map(str::to_owned)
}

fn open_one(editor: &mut Editor, step: &SceneStep) {
    match step {
        SceneStep::Area(key) => {
            editor.select(RowSelection::row(AreaDef::TABLE, key));
            editor.open_page(EditorPage::Area { key: key.clone() });
        }
        SceneStep::Blueprint(key) => {
            editor.select(RowSelection::row(BlueprintDef::TABLE, key));
            editor.open_page(EditorPage::Blueprint { key: key.clone() });
        }
        SceneStep::Prop(key) => {
            editor.select(RowSelection::row(PropDef::TABLE, key));
            editor.open_page(EditorPage::Prop { key: key.clone() });
        }
        SceneStep::Arm(armed) => {
            if let Some(bundle) = bundle_in_front(editor) {
                let view = editor.views.area.ensure_view(&bundle);
                match armed {
                    Some(armed) => view.drawing.arm(armed.clone()),
                    None => view.select_mode(),
                }
            }
        }
        SceneStep::Overlay(overlay) => {
            if let Some(bundle) = bundle_in_front(editor) {
                editor.views.area.ensure_view(&bundle).toggle(*overlay);
            }
        }
        SceneStep::Spell { index } => {
            if let Some(bundle) = bundle_in_front(editor) {
                editor.views.area.ensure_view(&bundle).shown_spell = Some(*index);
            }
        }
        SceneStep::Hour(hour) => editor.views.area.day.show_at(*hour),
        SceneStep::Camera {
            at,
            distance,
            yaw,
            pitch,
        } => {
            if let Some(bundle) = bundle_in_front(editor) {
                editor
                    .views
                    .area
                    .ensure_view(&bundle)
                    .look_from(area_view::CameraLook {
                        at: *at,
                        distance: *distance,
                        yaw: *yaw,
                        pitch: *pitch,
                    });
            }
        }
        SceneStep::Hover { row } => {
            if let Some(bundle) = bundle_in_front(editor) {
                editor.views.area.ensure_view(&bundle).held_hover = Some(row.clone());
            }
        }
        SceneStep::Part { table, key, nodes } => {
            editor.select(RowSelection {
                table: table.clone(),
                keys: vec![key.clone()],
                parts: nodes.clone(),
            });
            editor.open_page(EditorPage::for_row(table, key));
        }
        SceneStep::Resize(key) => {
            editor.open_page(EditorPage::Area { key: key.clone() });
            if let Some(Ok(area)) = editor.read::<AreaDef>(key) {
                editor
                    .dialogs
                    .push(ModalDialog::Resize(ResizeDialog::for_bundle(
                        key, area.size,
                    )));
            }
        }
        SceneStep::Row { table, key } => {
            editor.open_row(table, key);
        }
        SceneStep::Rows { table, keys } => {
            editor.select(RowSelection::rows(table, keys.clone()));
            editor.open_page(EditorPage::Rows {
                table: table.clone(),
                keys: keys.clone(),
            });
        }
        SceneStep::Fold { table, modules } => fold(editor, table, modules, true),
        SceneStep::Unfold { table, modules } => fold(editor, table, modules, false),
        SceneStep::New(table) => naming::begin_new(editor, table),
        SceneStep::Name(name) => {
            if let Some(naming) = &mut editor.naming {
                naming.name = name.clone();
            }
        }
        SceneStep::NameDone => naming::settle(editor),
        SceneStep::Rename { key, name } => {
            if let Err(error) = rows::rename(editor, key, name) {
                editor.warn(error);
            }
        }
        SceneStep::Duplicate(key) => thing_menu::act(editor, key, ThingAction::Duplicate),
        SceneStep::Delete(keys) => deletion::delete(editor, keys.clone()),
        SceneStep::ShowPlaces => editor.answer_message(MessageAction::ShowPlaces),
        SceneStep::UseInstead(key) => {
            let message = editor.messages.newest();
            let deletion = message.and_then(|message| message.deletion.clone());
            if let Some(deletion) = deletion {
                editor.close_message();
                deletion::use_another(editor, &deletion, key);
            }
        }
        SceneStep::NewGame { name, folder } => {
            let dialog = NewGameDialog::starting(name, folder);
            editor.dialogs.push(ModalDialog::NewGame(dialog));
        }
        SceneStep::MakeGame { name, folder } => {
            shell::dialogs::create_game(editor, NewGameDialog::starting(name, folder));
        }
        SceneStep::Play => play::start(editor, None),
        SceneStep::Clipboard { key, node } => {
            let (Some(reader), Some(mut copied)) = (
                editor.reader(),
                area_view::nodes::bundle_of(editor, key)
                    .and_then(|read| area_view::nodes::node(read.nodes(), node).cloned()),
            ) else {
                return;
            };
            let origin =
                blueprint::selection_origin(std::slice::from_ref(&copied)).unwrap_or_default();
            blueprint::shift_tree(&mut copied, -origin.x, -origin.y);
            let Some(nodes) = area_view::nodes::CopiedNodes::of(&reader, &[copied]) else {
                return;
            };
            editor.clipboard = Some(Clipboard::Scene(SceneClip {
                from: key.clone(),
                nodes,
                count: 1,
                origin,
            }));
        }
        SceneStep::Script(key) => {
            editor.select(RowSelection::row(ScriptDef::TABLE, key));
            editor.open_page(EditorPage::Script(ScriptRow::new(key.clone())));
        }
        SceneStep::Node(names) => {
            if let Some(script) = script_in_front(editor) {
                let parts = names.iter().map(|name| format!("node:{name}")).collect();
                editor.select(RowSelection::parts(ScriptDef::TABLE, &script.key, parts));
            }
        }
        SceneStep::Connect { from, output, to } => set_pending(
            editor,
            PendingScriptAction::Connect {
                from: from.clone(),
                output: output.clone(),
                to: to.clone(),
            },
        ),
        SceneStep::ScriptPart(part) => editor.views.script.part = *part,
        SceneStep::StagePart(part) => editor.views.area.under = *part,
        SceneStep::Model(key) => editor.open_row(ModelDef::TABLE, key),
        SceneStep::Skeleton(step) => skeleton_step(editor, step),
        SceneStep::Item { key, page } => {
            editor.open_row(ItemDef::TABLE, key);
            item::ensure_view(editor, key);
            editor.views.item.view_mut(key).page = *page;
        }
        SceneStep::Sheet(step) => sheet_step(editor, step),
        SceneStep::CharacterSection(section) => editor.views.character.section = *section,
        SceneStep::Tree { key, node } => {
            editor.open_page(EditorPage::for_row(ClassDef::TABLE, key));
            editor.views.class.pages.insert(key, class::ClassPage::Tree);
            class::select_node(editor, key, node.as_deref());
        }
        SceneStep::Game => {
            editor.select(RowSelection::game());
            editor.open_page(EditorPage::Game);
        }
        SceneStep::Asset(path) => {
            editor.select(RowSelection::row("asset", path));
            editor.open_page(EditorPage::Asset { path: path.clone() });
        }
        SceneStep::Page(page) => editor.open_page(page.clone()),
        SceneStep::Tab(page) => editor.open_page_apart(page.clone()),
        SceneStep::Section(section) => lists::show_section(editor, *section),
        SceneStep::List(title) => match LISTS.iter().find(|list| list.title == title) {
            Some(list) => lists::show_list(editor, list),
            None => editor.warn(format!("No list is called {title}")),
        },
        SceneStep::Filter(text) => editor.lists.filter = text.clone(),
        SceneStep::NotUsed(only) => editor.lists.only_unused = *only,
        SceneStep::Search(text) => editor.search.open_for(text),
        SceneStep::Menu(menu) => editor.opens = Some(*menu),
        SceneStep::Import { folder, sources } => {
            import::begin(editor, folder.clone(), sources.clone())
        }
        SceneStep::Screenshot(_) => {}
        SceneStep::Select(rows) => {
            if let Some((table, key)) = scene_in_front(editor) {
                editor.select(RowSelection {
                    table: table.to_owned(),
                    keys: vec![key],
                    parts: rows.clone(),
                });
            }
        }
        SceneStep::Drag { rows, dx, dy } => {
            if let Some(bundle) = bundle_in_front(editor) {
                area_view::nodes::change_scene(editor, &bundle, |scene| {
                    for row in rows {
                        scene.module_mut(row)?.module.shift(*dx, *dy);
                    }
                    Some(format!("{} things moved", rows.len()))
                });
            }
        }
        SceneStep::HoverViewport { x, y } => {
            if let Some(bundle) = bundle_in_front(editor) {
                editor.views.area.ensure_view(&bundle).held_ground =
                    Some(engine::core::math::Pos::new(*x, *y));
            }
        }
        SceneStep::Undo => editor.undo(),
        SceneStep::Redo => editor.redo(),
    }
}

fn fold(editor: &mut Editor, table: &str, modules: &[usize], folded: bool) {
    let Some(EditorPage::Row { table: front, key }) = page_in_front(editor) else {
        return;
    };
    if front != table {
        return;
    }
    let key = key.clone();
    for index in modules {
        let path = format!("{key}/modules/{index}");
        if folded {
            editor.form.unfolded.remove(&path);
            editor.form.folded.insert(path);
        } else {
            editor.form.folded.remove(&path);
            editor.form.unfolded.insert(path);
        }
    }
}

fn set_pending(editor: &mut Editor, action: PendingScriptAction) {
    if let Some(script) = script_in_front(editor) {
        editor.views.script.set_pending(&script, action);
    }
}

fn script_in_front(editor: &Editor) -> Option<ScriptRow> {
    match page_in_front(editor)? {
        EditorPage::Script(script) => Some(script),
        _ => None,
    }
}

fn sheet_step(editor: &mut Editor, step: &SheetStep) {
    if let SheetStep::Open(table) = step {
        editor.open_page(EditorPage::Spreadsheet {
            table: table.clone(),
        });
        return;
    }
    let Some(EditorPage::Spreadsheet { table }) = page_in_front(editor) else {
        return;
    };
    if let SheetStep::Cell {
        key,
        column,
        editing,
    } = step
    {
        let state = editor.views.spreadsheet.view_or_default(&table);
        state.selected = Some((key.clone(), column.clone()));
        state.editing = editing.then(|| column.clone());
        editor.select(RowSelection {
            table: table.clone(),
            keys: vec![key.clone()],
            parts: vec![crate::views::spreadsheet::sheet_part(column)],
        });
        return;
    }
    editor.remember(|game| {
        let view = game.tables.entry(table).or_default();
        match step {
            SheetStep::Columns(columns) => view.columns = columns.clone(),
            SheetStep::Sort { column, order } => {
                view.sorted_by = Some(column.clone());
                view.descending = matches!(order, SortOrder::Desc);
            }
            SheetStep::Filter(filters) => view.filters = filters.clone(),
            SheetStep::Open(_) | SheetStep::Cell { .. } => {}
        }
    });
}

fn skeleton_step(editor: &mut Editor, step: &SkeletonStep) {
    if let SkeletonStep::Open(key) = step {
        editor.open_row(SkeletonDef::TABLE, key);
        skeleton::ensure_view(editor, key);
        return;
    }
    let key = match page_in_front(editor) {
        Some(EditorPage::Row { table, key }) if table == SkeletonDef::TABLE => key,
        _ if editor.selection.table == SkeletonDef::TABLE && !editor.selection.keys.is_empty() => {
            editor.selection.keys[0].clone()
        }
        _ => return,
    };
    skeleton::ensure_view(editor, &key);
    let view = editor.views.skeleton.views.view_mut(&key);
    match step {
        SkeletonStep::Open(_) => {}
        SkeletonStep::Page(page) => view.page = *page,
        SkeletonStep::Clip(clip) => {
            view.preview.plays = PreviewPlays::Clip;
            view.preview.clip = clip.clone();
        }
        SkeletonStep::Action(action) => {
            view.preview.plays = PreviewPlays::Action;
            view.preview.action = *action;
        }
        SkeletonStep::Model(model) => view.preview.model = Some(model.clone()),
        SkeletonStep::Held { hand, item } => {
            view.preview
                .held
                .insert(HandIndex(*hand as u8), item.clone());
        }
        SkeletonStep::Build(build) => view.sets.build = build.clone(),
        SkeletonStep::Hand(hand) => view.hand = *hand,
        SkeletonStep::Layer(layer) => view.layers.layer = *layer,
        SkeletonStep::Cell { row, stance } => {
            view.page = SkeletonPage::Sets;
            view.sets.open = Some((row.clone(), stance.clone()));
        }
    }
}
