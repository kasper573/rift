//! The look card, wherever something says what somebody looks like: whether that is its own or a
//! shared look, its body, and what the body lets be changed, each choice pictured on the editor's
//! own stage.

use bevy::prelude::*;
use engine::core::content::{Content, ContentFile, ContentScope, FolderReader, rescoped, table_of};
use engine::systems::actor::look::{self, LookFraming};
use engine::systems::actor::look_def::LaidLook;
use engine::systems::actor::model_editor::{LookPictures, ModelEditor, ModelEditorCx};
use engine::systems::actor::portrait::ActorPortraits;
use engine::systems::actor::skeleton::TintName;
use engine::systems::actor::{
    ActorModel, Appearance, BodyDef, BodyId, BodySize, LookDef, LookId, LookRow,
};
use engine::systems::class::ClassDef;
use engine::systems::npc::NpcDef;
use serde_json::Value;
use ui::egui::{self, Pos2, Ui, Vec2};
use ui::field::{Beside, FieldRoom};
use ui::input::{self, NumberField};
use ui::{chip, controls, ends, face, form, panel, sheet, theme};

use super::{ViewMap, look_paste, spreadsheet};
use crate::app::Editor;
use crate::does::{self, run::PlayerPlace};
use crate::forms::{self, FormCx, Standing, name_of_thing};
use crate::names::in_words;
use crate::picker;
use crate::project::files::{ProjectFiles, content_holding};
use crate::project::{ContentEdit, Project};
use crate::row_form;
use crate::rules;
use crate::schema;

/// The model editors open, by the file each edits, and the pictures of their choices.
#[derive(Default)]
pub struct LookViews {
    editors: ViewMap<ModelEditor>,
    pictures: StagePictures,
    shown: Option<Shown>,
}

impl LookViews {
    /// The picture of `look`, once the stage has taken it.
    pub(crate) fn picture(
        &mut self,
        look: &Appearance,
        framing: LookFraming,
    ) -> Option<egui::TextureId> {
        self.pictures.picture(look, framing)
    }
}

/// Edits `look`, a look of the loaded `content`, in the model editor of the file at `key`, which
/// takes no room while the body leaves nothing to choose; says whether it changed.
fn edit(
    ui: &mut Ui,
    looks: &mut LookViews,
    content: &Content,
    key: &str,
    look: &mut Appearance,
    place: CardPlace,
) -> bool {
    let LookViews {
        editors, pictures, ..
    } = looks;
    if !leaves_a_choice(content, look) {
        return false;
    }
    let editor = editors.view_or_insert_with(key, || ModelEditor::new(look, None));
    let cx = ModelEditorCx {
        content,
        pictures,
        only: &[],
        randomize_key: None,
        randomize_pressed: false,
    };
    let tall = match place {
        // It fills the room it is given, and what stands above it may leave it none.
        CardPlace::Alone => ui.available_height().max(LEAST_EDITOR),
        CardPlace::OnPage(_) => LEAST_EDITOR,
    };
    let room = Vec2::new(ui.available_width(), tall);
    ui.allocate_ui(room, |ui| editor.show(ui, cx, look)).inner
}

const LEAST_EDITOR: f32 = 380.0;
/// How wide the box of a look or of a body is, where there is the room.
const CHOICE: f32 = 180.0;

/// Whether the body of `look` leaves anything of it to choose: something it offers more than one
/// choice of.
fn leaves_a_choice(content: &Content, look: &Appearance) -> bool {
    let offered = look::offered_for(content, look);
    let mut choices = offered
        .iter()
        .map(|option| look::choices(content, option, look));
    choices.any(|choices| choices.len() > 1)
}

/// A thing that stands in a look, which its page shows with its other fields.
pub trait Looking: ContentFile + Clone {
    fn look(&mut self) -> &mut LookDef;
}

impl Looking for NpcDef {
    fn look(&mut self) -> &mut LookDef {
        &mut self.look
    }
}

impl Looking for ClassDef {
    fn look(&mut self) -> &mut LookDef {
        &mut self.look
    }
}

/// The thing at `key` as the game shows it, and under that the card of its look, beside its page.
pub(crate) fn beside<Row: Looking>(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    above: impl FnOnce(&mut Editor, &mut Ui, &Row),
) {
    shown_beside::<Row>(editor, ui, key, |editor, ui, row| {
        above(editor, ui, row);
        let top = ui.cursor().min;
        sheet::section_with(ui, "Look", |ui| {
            look_paste::buttons(editor, ui, Row::TABLE, key)
        });
        tell::<Row>(editor, ui, key, top);
        let mut row = row.clone();
        let edit = card(editor, ui, (Row::TABLE, key), row.look());
        make(editor, key, row, edit);
    });
    spreadsheet::ask_pasted(editor, ui, Row::TABLE);
}

/// The thing at `key` as the game shows it and plays what it does, beside its page, and `under`
/// beneath that.
pub(crate) fn shown_beside<Row: ContentFile>(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    under: impl FnOnce(&mut Editor, &mut Ui, &Row),
) {
    let Some(row) = super::read_beside::<Row>(editor, ui, key) else {
        return;
    };
    panel::scrolled(ui, |ui| {
        crate::shell::preview_heading(ui);
        row_form::preview::show(editor, ui, Row::TABLE, key);
        does::run::player(editor, ui, Row::TABLE, key, PlayerPlace::UnderPreview);
        ui.add_space(12.0);
        under(editor, ui, &row);
    });
}

/// The card of the look of the thing at `key` as the rows its page begins with: whose look it
/// is, with what copies and pastes it at the line's end, its body, and what the body lets be
/// changed. Its size is a row of the page's own. Gives the look once it is changed, for the
/// page to write: the thing may be one that doesn't read until it has a look.
pub(crate) fn on_page<Row: Looking>(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
) -> Option<LookDef> {
    let mut look = stated(editor.project.as_ref()?, key)?;
    let shares = matches!(editor.read::<Row>(key), Some(Ok(_)));
    let room = forms::room_for(ui.available_width());
    let place = CardPlace::OnPage(room);
    let stands = tell::<Row>(editor, ui, key, ui.cursor().min);
    let mut edit = LookEdit::None;
    ui.horizontal(|ui| {
        ends::show(
            ui,
            &mut (&mut *editor, &mut look, &mut edit),
            |(editor, look, edit), ui| {
                if let Some(project) = editor.project.as_ref() {
                    let reader = project.reader();
                    **edit = shared(ui, project, &reader, key, look, (place, shares));
                }
                if let Standing::Inherited { from, .. } = &stands {
                    ui.label(face::small_faint(from));
                }
            },
            |(editor, ..), ui| look_paste::buttons(editor, ui, Row::TABLE, key),
        );
    });
    let root = editor.shapes.shape_of(Row::TABLE);
    if let Some(about) = forms::about(root, schema::property(root, LOOK)) {
        ui.horizontal(|ui| {
            forms::label_column(ui, room);
            ui.label(face::small_faint(about));
        });
    }
    let fit = formed(editor, ui, (Row::TABLE, key), |ui, cx, looks| {
        fitted(ui, cx, looks, key, &mut look, place)
    });
    edit = fit.or(edit);
    spreadsheet::ask_pasted(editor, ui, Row::TABLE);
    match edit {
        LookEdit::None => None,
        LookEdit::Changed => Some(look),
        LookEdit::Share => {
            share(editor, key, look, |row: &mut Row, shared| {
                *row.look() = shared
            });
            None
        }
    }
}

/// The look the thing at `key` states, over what it is based on: one of nothing yet where it
/// states none, and none where what it states doesn't read.
pub(crate) fn stated(project: &Project, key: &str) -> Option<LookDef> {
    let laid = project.laid_json(key)?;
    match laid.get(LOOK).filter(|look| !look.is_null()) {
        Some(look) => project.reader().from_json(look).ok(),
        None => Some(LookDef::default()),
    }
}

/// The field a thing states its look in.
const LOOK: &str = "look";

/// Writes what an edit on the card of the look of the thing at `key` came to, `row` being the
/// thing with the edit made.
fn make<Row: Looking>(editor: &mut Editor, key: &str, mut row: Row, edit: LookEdit) {
    match edit {
        LookEdit::None => {}
        LookEdit::Changed => {
            let label = format!("Edit the look of {}", editor.name_of(key));
            editor.write_content_as(ContentEdit::new(label).merging(), key, &row);
        }
        LookEdit::Share => {
            let own = row.look().clone();
            share(editor, key, own, |row: &mut Row, shared| {
                *row.look() = shared
            });
        }
    }
}

/// Tells a probe of the look, which its page draws apart from its fields, and gives how it
/// stands.
pub(crate) fn tell<Row: ContentFile>(
    editor: &mut Editor,
    ui: &Ui,
    key: &str,
    top: Pos2,
) -> Standing {
    let look = LOOK;
    let path = "/look";
    let shapes = editor.shapes;
    let root = shapes.shape_of(Row::TABLE);
    let Editor { project, form, .. } = &mut *editor;
    let Some(project) = project.as_ref() else {
        return Standing::Empty;
    };
    let laid = project.laid_json(key);
    let held = laid.as_ref().and_then(|laid| laid.get(look));
    let held = held.unwrap_or(&Value::Null);
    let mut actions = Vec::new();
    let mut cx = FormCx::new(project, root, shapes, form, &mut actions)
        .editing(Row::TABLE, Some(key))
        .page_of(key, ui.available_width());
    let stands = forms::standing_of(&cx, look, held, path).unwrap_or(Standing::Set { off: false });
    let value = forms::worded(&cx, schema::property(root, look), held);
    let told = ("Look", &stands, path);
    forms::tell_field(ui, &mut cx, told, value, top, Beside::default());
    stands
}

/// Where a look's card stands, which says how it is laid and what it holds.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CardPlace {
    /// By itself: it holds the look's size, and its choices fill the room there is.
    Alone,
    /// As rows of a page with that room for its fields, which has the size on a row of its own.
    OnPage(FieldRoom),
}

/// What an edit on a look's card came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum LookEdit {
    #[default]
    None,
    Changed,
    /// The look is to become one of the shared looks, and what has it to be based on that.
    Share,
}

impl LookEdit {
    fn if_changed(changed: bool) -> LookEdit {
        if changed {
            LookEdit::Changed
        } else {
            LookEdit::None
        }
    }

    fn or(self, other: LookEdit) -> LookEdit {
        if self == LookEdit::None { other } else { self }
    }
}

/// Edits the look the file at `key` of `table` states: whether it is its own or a shared one, its
/// body, its size, and all its body lets be changed in the model editor.
pub(crate) fn card(
    editor: &mut Editor,
    ui: &mut Ui,
    (table, key): (&str, &str),
    look: &mut LookDef,
) -> LookEdit {
    formed(editor, ui, (table, key), |ui, cx, looks| {
        let alone = (CardPlace::Alone, true);
        let edit = shared(ui, cx.project, &cx.project.reader(), key, look, alone);
        fitted(ui, cx, looks, key, look, CardPlace::Alone).or(edit)
    })
}

/// Edits a look several share, which is based on none itself, on the card of the row at `key`.
pub(crate) fn shared_card(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    look: &mut LookDef,
) -> LookEdit {
    formed(editor, ui, (LookRow::TABLE, key), |ui, cx, looks| {
        fitted(ui, cx, looks, key, look, CardPlace::Alone)
    })
}

/// Has `draw` draw a look as part of the form of the thing of `table` at `key`.
fn formed(
    editor: &mut Editor,
    ui: &mut Ui,
    (table, key): (&str, &str),
    draw: impl FnOnce(&mut Ui, &mut FormCx, &mut LookViews) -> LookEdit,
) -> LookEdit {
    let shapes = editor.shapes;
    let Editor {
        project,
        form,
        views,
        ..
    } = &mut *editor;
    let Some(project) = project.as_ref() else {
        return LookEdit::None;
    };
    let mut actions = Vec::new();
    let mut cx = FormCx::new(project, shapes.shape_of(table), shapes, form, &mut actions)
        .editing(table, Some(key));
    if !rules::lists(table) {
        cx = cx.page_of(key, ui.available_width());
    }
    let edit = draw(ui, &mut cx, &mut views.look);
    for action in actions {
        row_form::act(editor, action, table, key);
    }
    edit
}

/// The body of `look` and all it lets be changed.
fn fitted(
    ui: &mut Ui,
    cx: &mut FormCx,
    looks: &mut LookViews,
    key: &str,
    look: &mut LookDef,
    place: CardPlace,
) -> LookEdit {
    let project = cx.project;
    let reader = project.reader();
    let mut edit = LookEdit::None;
    let over = look
        .based_on
        .and_then(|id| Some((id, project.read_id(id)?)));
    let laid_over = over
        .as_ref()
        .and_then(|(id, row)| Some((*id, row.look.over(None)?)));
    ui.horizontal_wrapped(|ui| {
        edit = body(ui, cx, &reader, place, look, laid_over.as_ref()).or(edit);
        if place == CardPlace::Alone {
            sized(ui, look, laid_over.as_ref(), &mut edit);
        }
    });
    if laid_over.is_some() {
        edit = LookEdit::if_changed(own_parts(ui, look)).or(edit);
    }
    ui.add_space(6.0);
    // On a page the thing is seen beside it, which says there what it waits for.
    let waits = |ui: &mut Ui, why: &str| {
        if place == CardPlace::Alone {
            form::hint(ui, why);
        }
    };
    let Some(content) = &project.content else {
        waits(ui, "The look shows once the game loads.");
        return edit;
    };
    let loaded = ContentScope::of(content);
    let Some(laid) = look.over(over.as_ref().map(|(_, row)| &row.look)) else {
        waits(ui, "Choose a body to see it here.");
        return edit;
    };
    let shown = LookDef {
        based_on: None,
        body: Some(laid.body),
        wears: Some(laid.wears),
        colours: laid.colours,
        size: laid.size,
    };
    let shown = match rescoped(&shown, reader.scope(), &loaded) {
        Ok(shown) if of_a_body(content, &shown) => shown,
        Ok(_) => {
            waits(ui, "The look shows once its body loads.");
            return edit;
        }
        Err(error) => {
            waits(ui, &format!("The look shows once it reads: {error}"));
            return edit;
        }
    };
    let mut worn = shown.resolve(content);
    if !self::edit(ui, looks, content, key, &mut worn, place) {
        return edit;
    }
    let own = LookDef::of_appearance(content, &worn);
    let Ok(own) = rescoped(&own, &loaded, reader.scope()) else {
        return edit;
    };
    *look = match &laid_over {
        Some((id, over)) => own.differing(*id, over),
        None => own,
    };
    LookEdit::Changed
}

/// Whether the look is its own or a shared one, chosen from those there are, and what makes it a
/// shared one, which can be pressed where it `shares`.
fn shared(
    ui: &mut Ui,
    project: &Project,
    reader: &FolderReader,
    key: &str,
    look: &mut LookDef,
    (place, shares): (CardPlace, bool),
) -> LookEdit {
    let mut edit = LookEdit::None;
    let before = look.based_on;
    let row_of = |id: LookId| project.read_id::<LookRow>(id);
    let named = |id: LookId| row_of(id).map_or_else(String::new, |row| row.name.clone());
    let mut line = |ui: &mut Ui| {
        let shown = look.based_on.map_or("its own".to_owned(), named);
        controls::combo(("shared look", key))
            .named("Look")
            .selected_text(shown)
            .width(CHOICE.min(ui.available_width()))
            .show_ui(ui, |ui| {
                if ui.selectable_label(before.is_none(), "its own").clicked() {
                    // It stays as it looks, now saying all of it itself.
                    let over = look.based_on.and_then(row_of);
                    if let Some(laid) = look.over(over.as_ref().map(|row| &row.look)) {
                        *look = LookDef {
                            based_on: None,
                            body: Some(laid.body),
                            wears: (!laid.wears.is_empty()).then_some(laid.wears),
                            colours: laid.colours,
                            size: laid.size,
                        };
                    }
                    look.based_on = None;
                }
                for word in reader.scope().paths_named(LookRow::TABLE) {
                    let Some(id) = reader.id_of::<LookRow>(word) else {
                        continue;
                    };
                    if ui.selectable_label(before == Some(id), named(id)).clicked() {
                        *look = LookDef {
                            based_on: Some(id),
                            ..LookDef::default()
                        };
                    }
                }
            });
        if before.is_none() && look.body.is_some() {
            if !shares {
                ui.disable();
            }
            let button = controls::button(ui, "Make this a shared look…");
            let waits = "It can be shared once nothing on this page is missing";
            if button.on_disabled_hover_text(waits).clicked() {
                edit = LookEdit::Share;
            }
        }
    };
    match place {
        CardPlace::Alone => {
            ui.horizontal_wrapped(|ui| {
                ui.label("Look");
                line(ui);
            });
        }
        CardPlace::OnPage(room) => {
            ui.horizontal_top(|ui| {
                forms::label_column(ui, room).label(face::secondary("Look"));
                ui.vertical(|ui| ui.horizontal_wrapped(line));
            });
        }
    }
    if look.based_on != before {
        edit = LookEdit::Changed;
    }
    edit
}

const BODY: f32 = 210.0;
/// The room the size takes with its name and its ×.
const SIZED: f32 = 150.0;
const BODY_AT: &str = "/look/body";

/// The body, chosen from every one there is. A look keeps the clothes and colours another body of
/// the same family has too.
fn body(
    ui: &mut Ui,
    cx: &mut FormCx,
    reader: &FolderReader,
    place: CardPlace,
    look: &mut LookDef,
    over: Option<&(LookId, LaidLook)>,
) -> LookEdit {
    let held = look.body.or(over.map(|(_, over)| over.body));
    let mut picked = held;
    match place {
        CardPlace::Alone => {
            ui.label("Body");
        }
        CardPlace::OnPage(room) => {
            forms::label_column(ui, room).label(face::secondary("Body"));
        }
    }
    let room = Vec2::new(BODY, input::ROW_HEIGHT);
    let drawn = ui.allocate_ui(room, |ui| {
        picker::known_content::<BodyDef>(ui, cx, &mut picked, BODY_AT);
    });
    let stands = match (look.body, over) {
        (None, Some(_)) => Standing::Inherited {
            from: "from the shared look".to_owned(),
            off: false,
        },
        (Some(_), _) => Standing::Set { off: false },
        (None, None) => Standing::Needed,
    };
    let path = picked.and_then(|body| reader.path_of(body));
    let called = path.map(|path| name_of_thing(cx.project, path));
    forms::tell_shown(
        ui,
        cx,
        ("Body", &stands, BODY_AT),
        called,
        drawn.response.rect,
    );
    if picked == held {
        return LookEdit::None;
    }
    let family = |id: Option<BodyId>| {
        let path = reader.path_of(id?)?;
        let base = reader.scope().files_named(BodyDef::TABLE)?.base_of(path);
        Some(base.unwrap_or(path).to_owned())
    };
    if family(picked) != family(held) {
        look.wears = None;
        look.colours = Default::default();
    }
    look.body = picked.filter(|picked| over.is_none_or(|(_, over)| over.body != *picked));
    LookEdit::Changed
}

/// How many times its body's own size the look stands.
fn sized(ui: &mut Ui, look: &mut LookDef, over: Option<&(LookId, LaidLook)>, edit: &mut LookEdit) {
    let beneath = over.and_then(|(_, over)| over.size);
    let place = &mut look.size;
    let mut typed = place.or(beneath).unwrap_or_default().0;
    if ui.available_size_before_wrap().x < SIZED {
        ui.end_row();
    }
    ui.label("Size");
    if NumberField::new("size", &mut typed)
        .range(0.1..=10.0)
        .unit("×")
        .show(ui)
    {
        let stated = BodySize(typed);
        *place = (stated != beneath.unwrap_or_default()).then_some(stated);
        *edit = LookEdit::Changed;
    }
    if place.is_some() && controls::remove(ui, "the size").clicked() {
        *place = None;
        *edit = LookEdit::Changed;
    } else if place.is_none() {
        ui.label(theme::faint(if beneath.is_some() {
            "the look's"
        } else {
            "the body's own"
        }));
    }
}

/// What the look says otherwise than the shared one it is based on, each with a way back.
fn own_parts(ui: &mut Ui, look: &mut LookDef) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        if look.body.is_some() && chip::closable(ui, "its own body").1 {
            look.body = None;
            changed = true;
        }
        if look.wears.is_some() && chip::closable(ui, "its own clothes").1 {
            look.wears = None;
            changed = true;
        }
        let paints: Vec<TintName> = look.colours.0.keys().cloned().collect();
        for paint in paints {
            if chip::closable(ui, &format!("its own {}", in_words(paint.as_str()))).1 {
                look.colours.0.remove(&paint);
                changed = true;
            }
        }
    });
    changed
}

/// Makes `look`, that of the thing at `key`, one of the shared looks, in the same step as `based`
/// has the thing look as that.
pub(crate) fn share<Row: ContentFile + Clone>(
    editor: &mut Editor,
    key: &str,
    look: LookDef,
    based: impl FnOnce(&mut Row, LookDef),
) -> bool {
    let Some(Ok(row)) = editor.read::<Row>(key) else {
        return false;
    };
    let named = editor.name_of(key);
    let mut edit = ContentEdit::new(format!("Make the look of {named} a shared look"));
    let Some(project) = &editor.project else {
        return false;
    };
    let shared = LookRow {
        name: named.clone(),
        look,
    };
    let written = rules::new_row_of(&mut edit, project, &named, shared).and_then(|word| {
        let reader = project.reader_after(&edit);
        let id = reader
            .id_of::<LookRow>(&word)
            .ok_or("the look doesn't read")?;
        let mut row = (*row).clone();
        let shared = LookDef {
            based_on: Some(id),
            ..LookDef::default()
        };
        based(&mut row, shared);
        edit.write_content_in(&reader, key, &row).map(|_| ())
    });
    match written {
        Ok(()) => editor.apply(edit),
        Err(error) => {
            editor.warn(format!("{}: {error}", edit.label));
            false
        }
    }
}

/// Asks the stage for the pictures the model editors wanted, and keeps the ones taken. When a file
/// a picture is drawn from changes, the pictures are taken again, and the editors' looks are read
/// in the game as it loaded.
pub fn sync(editor: &mut Editor, world: &mut World) {
    let Editor { project, views, .. } = editor;
    let Some((project, content)) = project
        .as_ref()
        .and_then(|project| Some((project, project.content.as_ref()?)))
    else {
        return;
    };
    let looks = &mut views.look;
    let now = Shown {
        generation: project.generation,
        files: project.files.clone(),
        content: content.clone(),
    };
    match looks.shown.take() {
        Some(shown) if shown.generation == now.generation => looks.shown = Some(shown),
        Some(shown)
            if !project
                .files
                .changed_since(&shown.files)
                .iter()
                .any(|file| pictured(file)) =>
        {
            looks.shown = Some(now);
        }
        before => {
            if let Some(before) = before {
                looks.editors.retain(|editor| {
                    let opened = LookDef::of_appearance(&before.content, editor.opened());
                    let opened = rescoped(&opened, &before.scope(), &now.scope());
                    let opened = opened.ok().filter(|look| of_a_body(content, look));
                    if let Some(opened) = &opened {
                        editor.reopen(&opened.resolve(content));
                    }
                    opened.is_some()
                });
            }
            looks.shown = Some(now);
            looks.pictures = StagePictures::default();
            ActorPortraits::forget(world);
        }
    }
    let Some(mut portraits) = world.get_resource_mut::<ActorPortraits>() else {
        return;
    };
    let pictures = &mut looks.pictures;
    for (look, framing) in std::mem::take(&mut pictures.wanted) {
        portraits.ask_framed(&look, framing);
        if let Some(texture) = portraits.framed(&look, framing) {
            pictures.taken.push(((look, framing), texture));
        }
    }
}

/// The game the editors' looks and pictures are of: its files, and what they loaded as.
struct Shown {
    generation: u64,
    files: ProjectFiles,
    content: Content,
}

impl Shown {
    fn scope(&self) -> ContentScope {
        ContentScope::of(&self.content)
    }
}

/// Whether a picture of a look may be drawn from `file`: a body, or media.
fn pictured(file: &str) -> bool {
    let table = content_holding(file).and_then(table_of);
    table.is_none_or(|table| table == BodyDef::TABLE)
}

/// Whether `look`, of the loaded `content`, is one of a body that loaded.
fn of_a_body(content: &Content, look: &LookDef) -> bool {
    let laid = look.laid(content);
    laid.is_some_and(|laid| ActorModel::loaded(content, laid.body).is_some())
}

/// The pictures the model editors asked for this frame, and those taken.
#[derive(Default)]
struct StagePictures {
    wanted: Vec<(Appearance, LookFraming)>,
    taken: Vec<((Appearance, LookFraming), egui::TextureId)>,
}

impl LookPictures for StagePictures {
    fn picture(&mut self, look: &Appearance, framing: LookFraming) -> Option<egui::TextureId> {
        let sitter = (look.clone(), framing);
        if let Some((_, texture)) = self.taken.iter().find(|(of, _)| *of == sitter) {
            return Some(*texture);
        }
        if !self.wanted.contains(&sitter) {
            self.wanted.push(sitter);
        }
        None
    }
}
