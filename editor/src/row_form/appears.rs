//! Where a thing appears, the last part of its page: what gives, sells, teaches, places or names
//! it as links to their pages, each group ending with what puts it in one more. A row just put
//! there stays open on the page, its numbers changed where they are.

use std::collections::HashMap;
use std::sync::{Arc, Weak};

use engine::core::content::{ContentFile, parent_of};
use engine::core::units::Seconds;
use engine::systems::item::ItemDef;
use engine::systems::skill::Rank;
use ui::draft::{Typed, typed};
use ui::egui::{self, Align, Label, Layout, Rect, Sense, Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::input::{InputField, NumberField};
use ui::link::{self, LinkPress};
use ui::{chip, controls, face, ink, sheet, theme, words};

use crate::app::Editor;
use crate::appears::{
    self, Appearance, AppearsAdd, AppearsChange, AppearsGroup, Holding, about_one_in, called,
    write_move, write_recipe,
};
use crate::does::status_step::GivenFor;
use crate::forms::{FormCx, PageHeading, name_in};
use crate::icons::{self, IconTone, KindIcon};
use crate::landing::PagePlace;
use crate::picker::{
    self, Dragged, PickSource, PickedKey, PickerCandidate, PickerCategory, PickerNew, misfit,
};
use crate::project::{ContentEdit, Project};
use crate::shown::{self, ShownAppearance, ShownAppears, ShownOpenAppearance};
use crate::tabs::shown_path;
use crate::usages::ContentUsages;
use crate::{lists, play, rules};

pub(crate) const TITLE: &str = "Where it appears";
const WORN: &str = "Worn by you";
const ROW: f32 = 26.0;
const ICON: f32 = 18.0;
const PICTURE: f32 = 64.0;
const NUMBER: f32 = 64.0;

/// What the pages say of where their things appear.
#[derive(Default)]
pub(crate) struct AppearsShown {
    known: Option<KnownAppears>,
    /// The rows put in other things from the page of each, which stay open there.
    put: HashMap<String, Vec<PutRow>>,
    /// The recipe book a recipe for a thing goes in, until what it is made from is picked.
    recipe: Option<(String, String)>,
}

#[derive(Clone, PartialEq)]
struct PutRow {
    add: AppearsAdd,
    other: String,
}

/// Where a thing appears, worked out once for the files and the usages as they stand.
struct KnownAppears {
    path: String,
    revision: u64,
    usages: Weak<ContentUsages>,
    played: Option<String>,
    groups: Option<Arc<Vec<AppearsGroup>>>,
    worn: Option<String>,
}

/// What was asked of a row or a group as it was drawn, done once the page is.
enum Asked {
    Open(String, Option<PagePlace>, LinkPress),
    Put(AppearsAdd, String),
    Recipe { book: String, from: String },
    NoRecipe,
    Set(PutRow, Holding),
    Move(PutRow, String),
    TakeOut(PutRow),
}

/// Draws the part for the thing at `key`, where its kind has one: its heading.
pub(crate) fn show(editor: &mut Editor, ui: &mut Ui, key: &str) -> Option<PageHeading> {
    let (groups, worn) = known(editor, key);
    let groups = groups?;
    let shown = ui.push_id(("appears", key), |ui| {
        ui.add_space(14.0);
        let top = ui.cursor().min;
        sheet::section(ui, TITLE);
        let heading = PageHeading {
            title: TITLE.to_owned(),
            rect: Rect::from_min_size(top, Vec2::new(ui.available_width(), ROW)),
        };
        if let Some(worn) = &worn {
            worn_by_you(ui, worn);
        }
        let mut asked = None;
        show_groups(editor, ui, key, &groups, &mut asked);
        if let Some(asked) = asked {
            act(editor, key, asked);
        }
        heading
    });
    Some(shown.inner)
}

fn known(editor: &mut Editor, key: &str) -> (Option<Arc<Vec<AppearsGroup>>>, Option<String>) {
    let played = play::current_character(editor);
    let Editor { project, form, .. } = editor;
    let Some(project) = project.as_ref() else {
        return (None, None);
    };
    let revision = project.files.revision();
    if let Some(known) = &form.appears.known
        && known.path == key
        && known.revision == revision
        && known.played == played
        && Weak::ptr_eq(&known.usages, &Arc::downgrade(&project.usages))
    {
        return (known.groups.clone(), known.worn.clone());
    }
    let groups = appears::of(project, key).map(Arc::new);
    let worn = project.content.as_ref().and_then(|content| {
        let character = play::picked(content, played.as_deref()).ok()?;
        appears::worn_by(content, &character, &project.loaded_as(key))
    });
    form.appears.known = Some(KnownAppears {
        path: key.to_owned(),
        revision,
        usages: Arc::downgrade(&project.usages),
        played,
        groups: groups.clone(),
        worn: worn.clone(),
    });
    (groups, worn)
}

fn worn_by_you(ui: &mut Ui, worn: &str) {
    ui.label(face::body(format!("{WORN}: {worn}")));
    shown::thing(ui.ctx(), |thing| {
        thing.appears.push(ShownAppears {
            title: WORN.to_owned(),
            none: Some(worn.to_owned()),
            rows: Vec::new(),
            adds: Vec::new(),
        });
    });
}

/// Every group with what stands under it, what puts the thing in one more after each: those that
/// nothing stands in follow each other on one line.
fn show_groups(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    groups: &[AppearsGroup],
    asked: &mut Option<Asked>,
) {
    let mut drawn: Vec<ShownAppears> = Vec::new();
    let mut waiting: Vec<&AppearsGroup> = Vec::new();
    for group in groups {
        let put = put_in(editor, key, group);
        let unmade = unmade_recipe(editor, key, group);
        let empty = group.places.is_empty();
        let mut rows = Vec::new();
        if !empty || unmade.is_some() {
            enders(editor, ui, key, (&mut waiting, &mut drawn), asked);
            rows = show_places(editor, ui, key, (group, put), asked);
            if let Some(book) = unmade {
                ask_material(editor, ui, key, &book, asked);
            }
        }
        waiting.push(group);
        drawn.push(ShownAppears {
            title: group.title.to_owned(),
            none: (empty && !group.none.is_empty()).then(|| group.none.to_owned()),
            rows,
            adds: Vec::new(),
        });
    }
    enders(editor, ui, key, (&mut waiting, &mut drawn), asked);
    shown::thing(ui.ctx(), |thing| thing.appears.extend(drawn));
}

/// Ends each group of `waiting`, the last of those `drawn`, on one line: with what it says while
/// nothing stands in it, and with what puts the thing in one more.
fn enders(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    (waiting, drawn): (&mut Vec<&AppearsGroup>, &mut [ShownAppears]),
    asked: &mut Option<Asked>,
) {
    let first = drawn.len() - waiting.len();
    let ends = waiting.drain(..).zip(&mut drawn[first..]);
    let mut ends = ends
        .filter(|(group, drawn)| drawn.none.is_some() || !group.adds.is_empty())
        .peekable();
    if ends.peek().is_none() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.set_min_height(controls::CONTROL_HEIGHT);
        for (group, drawn) in ends {
            if let Some(none) = &drawn.none {
                ui.label(face::small_faint(none));
            }
            for add in &group.adds {
                let button = adder(editor, ui, key, *add, asked);
                drawn.adds.push((add.says(), button));
            }
        }
    });
}

/// The rows of `group`: those `put` from this page open for change, each on a line of its own, and
/// the rest as links.
fn show_places(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    (group, put): (&AppearsGroup, Vec<PutRow>),
    asked: &mut Option<Asked>,
) -> Vec<ShownAppearance> {
    let mut listed: Vec<&Appearance> = group.places.iter().collect();
    let mut opened = Vec::new();
    for row in put {
        let at = listed
            .iter()
            .rposition(|place| place.by == Some(row.add) && place.path == row.other);
        opened.push((row, at.map(|at| listed.remove(at))));
    }
    let mut told = Vec::new();
    if group.pictures {
        ui.label(face::body(group.title));
        pictured(editor, ui, &listed, &mut told, asked);
    } else if !listed.is_empty() {
        links(ui, group.title, &listed, &mut told, asked);
    }
    for (row, place) in opened {
        told.extend(open_row(editor, ui, key, (group.title, &row, place), asked));
    }
    told
}

/// The places after their heading, one after the other: a line each where they say more than who
/// they are.
fn links(
    ui: &mut Ui,
    title: &str,
    places: &[&Appearance],
    told: &mut Vec<ShownAppearance>,
    asked: &mut Option<Asked>,
) {
    let says_more = |place: &&Appearance| !place.note.is_empty() || place.based.is_some();
    let lines: Vec<&[&Appearance]> = if places.iter().any(says_more) {
        places.chunks(1).collect()
    } else {
        vec![places]
    };
    ui.horizontal_top(|ui| {
        ui.horizontal(|ui| ui.label(face::body(title)));
        ui.vertical(|ui| {
            for line in lines {
                ui.horizontal_wrapped(|ui| {
                    for (index, place) in line.iter().enumerate() {
                        if index > 0 {
                            ui.label(face::small_faint("·"));
                        }
                        let link = link(ui, place);
                        if let Some(press) = link::pressed(&link) {
                            let (path, place) = (place.path.clone(), place.place.clone());
                            *asked = Some(Asked::Open(path, place, press));
                        }
                        told.push(tells(place, link.rect, ui));
                        if !place.note.is_empty() {
                            ui.label(face::small_faint(&place.note));
                        }
                    }
                });
                if let Some(based) = line.iter().find_map(|place| place.based.as_ref()) {
                    ui.add(Label::new(face::small_faint(based)).wrap());
                }
            }
        });
    });
}

/// The rows put in other things from the page of the thing at `key` that stand still, of `group`.
fn put_in(editor: &mut Editor, key: &str, group: &AppearsGroup) -> Vec<PutRow> {
    let Editor { project, form, .. } = editor;
    let (Some(project), Some(put)) = (project.as_ref(), form.appears.put.get_mut(key)) else {
        return Vec::new();
    };
    put.retain(|row| row.add.holding(project, key, &row.other).is_some());
    let of_group = |row: &&PutRow| group.adds.contains(&row.add);
    put.iter().filter(of_group).cloned().collect()
}

fn tells(place: &Appearance, rect: Rect, ui: &Ui) -> ShownAppearance {
    ShownAppearance {
        path: place.path.clone(),
        name: place.name.clone(),
        note: place.note.clone(),
        rect: rect.intersect(ui.clip_rect()),
        open: None,
    }
}

fn icon_of(path: &str) -> KindIcon {
    icons::of_table(appears::table_at(path))
}

/// The name of `place`, which opens it.
fn link(ui: &mut Ui, place: &Appearance) -> egui::Response {
    let color = ui.visuals().hyperlink_color;
    ui.link(face::body(&place.name).color(color))
        .on_hover_text(shown_path(&place.path))
}

/// The things of a group known by their looks: each its picture over its name.
fn pictured(
    editor: &mut Editor,
    ui: &mut Ui,
    places: &[&Appearance],
    rows: &mut Vec<ShownAppearance>,
    asked: &mut Option<Asked>,
) {
    let size = Vec2::new(PICTURE + 24.0, PICTURE + ROW);
    let gap = ui.spacing().item_spacing.x;
    let across = ((ui.available_width() + gap) / (size.x + gap)) as usize;
    for line in places.chunks(across.max(1)) {
        ui.horizontal(|ui| {
            for place in line {
                let picture = editor.form.renders.of(ui.ctx(), &place.path);
                let response = controls::pressable(ui, |ui| {
                    ui.allocate_ui_with_layout(size, Layout::top_down(Align::Center), |ui| {
                        let (rect, _) =
                            ui.allocate_exact_size(Vec2::splat(PICTURE), Sense::hover());
                        match picture {
                            Some(picture) => {
                                let whole = crate::thumbs::FULL_UV;
                                ui.painter()
                                    .image(picture, rect, whole, egui::Color32::WHITE);
                            }
                            None => {
                                let within = rect.shrink((PICTURE - 28.0) / 2.0);
                                icon_of(&place.path).paint(ui.painter(), within, IconTone::Normal);
                            }
                        }
                        let name = face::small(&place.name);
                        ui.add(Label::new(name).truncate().selectable(false));
                    })
                })
                .response;
                rows.push(tells(place, response.rect, ui));
                let response = response.on_hover_text(shown_path(&place.path));
                if let Some(press) = link::pressed(&response) {
                    *asked = Some(Asked::Open(place.path.clone(), place.place.clone(), press));
                }
            }
        });
    }
}

/// A row put in another thing from this page: which thing, its numbers, and what takes it out.
fn open_row(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    (title, row, place): (&str, &PutRow, Option<&Appearance>),
    asked: &mut Option<Asked>,
) -> Option<ShownAppearance> {
    let project = editor.project.as_ref()?;
    let holding = row.add.holding(project, key, &row.other)?;
    let name = called(project, &row.other);
    let mut now = holding;
    let mut moved = None;
    let told = ui.push_id((row.add, &row.other), |ui| {
        ui.horizontal(|ui| {
            ui.set_min_height(controls::CONTROL_HEIGHT);
            ui.label(face::body(title));
            let (sign, _) = ui.allocate_exact_size(Vec2::splat(ICON), Sense::hover());
            icon_of(&row.other).paint(ui.painter(), sign, IconTone::Normal);
            let picked = chip::picker(ui, &name, theme::INPUT, theme::TEXT)
                .on_hover_text(shown_path(&row.other));
            let source = AddSource::of(row.add, key);
            moved = pick(editor, ui, &picked, &source, picked.clicked());
            let open = glyph::button(ui, Mark::Arrow, 18.0, theme::MUTED, &format!("Open {name}"));
            if let Some(press) = link::pressed(&open) {
                *asked = Some(Asked::Open(row.other.clone(), None, press));
            }
            let mut note: Vec<String> = Vec::new();
            let count = now.count.as_mut().map(|count| {
                let rect = number(ui, |ui| {
                    NumberField::new("count", count)
                        .range(1..=u32::MAX)
                        .width(NUMBER)
                        .show(ui)
                });
                ui.label(face::small_faint(OF_IT));
                note.push(format!("{count} {OF_IT}"));
                (*count, rect)
            });
            let chance = now.chance.as_mut().map(|chance| {
                let rect = number(ui, |ui| {
                    let field = NumberField::new("chance", &mut chance.0).range(0.01..=100.0);
                    field.unit("%").width(NUMBER).show(ui)
                });
                let about = match about_one_in(*chance) {
                    Some(about) => about,
                    None if chance.is_whole() => "every time".to_owned(),
                    None => "of the times".to_owned(),
                };
                ui.label(face::small_faint(&about));
                note.push(about);
                (chance.0, rect)
            });
            if let Some(rank) = &mut now.rank {
                ui.label(face::small_faint(AT_RANK));
                let mut at = u32::from(rank.0);
                NumberField::new("rank", &mut at)
                    .range(1..=99)
                    .width(NUMBER)
                    .show(ui);
                *rank = Rank(u8::try_from(at).unwrap_or(rank.0));
                note.push(format!("{AT_RANK} {}", rank.0));
            }
            let lasts = now.lasts.as_mut().and_then(|lasts| {
                let mut seconds = match lasts {
                    GivenFor::Unsaid => None,
                    GivenFor::For(seconds) => Some(seconds.0),
                    GivenFor::Otherwise => return None,
                };
                ui.label(face::small_faint(FOR));
                let rect = number(ui, |ui| {
                    let current = seconds.map(|seconds| seconds.to_string());
                    let current = current.unwrap_or_default();
                    let typed = typed(ui, ui.id().with(FOR), &current, |ui, draft| {
                        InputField::new(draft).unit("s").width(NUMBER).show(ui)
                    });
                    let Typed::Committed(typed) = typed else {
                        return false;
                    };
                    let taken = typed.trim().parse().ok();
                    let taken = taken.filter(|taken: &f32| taken.is_finite() && *taken >= 0.0);
                    seconds = taken.or(seconds);
                    taken.is_some()
                });
                *lasts = seconds.map_or(GivenFor::Unsaid, |lasts| GivenFor::For(Seconds(lasts)));
                note.push(match seconds {
                    Some(seconds) => format!("{FOR} {seconds} s"),
                    None => {
                        ui.label(face::small(NEEDS_A_TIME).color(ink::RUBRIC));
                        NEEDS_A_TIME.to_owned()
                    }
                });
                Some((seconds, rect))
            });
            let rest = place.and_then(|place| place.rest.as_ref());
            if let Some(rest) = rest {
                ui.label(face::small_faint(rest));
                note.push(rest.clone());
            }
            let remove = controls::remove(ui, &format!("Take it out of {name}"));
            if remove.clicked() {
                *asked = Some(Asked::TakeOut(row.clone()));
            }
            ShownAppearance {
                path: row.other.clone(),
                name: name.clone(),
                note: note.join(" · "),
                rect: open.rect,
                open: Some(ShownOpenAppearance {
                    pick: picked.rect,
                    count,
                    chance,
                    lasts,
                    remove: remove.rect,
                }),
            }
        })
        .inner
    });
    if let Some(based) = place.and_then(|place| place.based.as_ref()) {
        ui.add(Label::new(face::small_faint(based)).wrap());
    }
    if now != holding {
        *asked = Some(Asked::Set(row.clone(), now));
    }
    if let Some(to) = moved {
        *asked = Some(Asked::Move(row.clone(), to));
    }
    Some(told.inner)
}

const OF_IT: &str = "of it";
const AT_RANK: &str = "at rank";
const FOR: &str = "for";
const NEEDS_A_TIME: &str = "needs a time";

fn number(ui: &mut Ui, field: impl FnOnce(&mut Ui) -> bool) -> Rect {
    ui.scope(field).response.rect
}

/// The button that puts the thing at `key` in one more thing, and the list it asks which with.
fn adder(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    add: AppearsAdd,
    asked: &mut Option<Asked>,
) -> Rect {
    let button = controls::marked(ui, Mark::Plus, add.says());
    let picked = pick(
        editor,
        ui,
        &button,
        &AddSource::of(add, key),
        button.clicked(),
    );
    if let Some(other) = picked {
        *asked = Some(Asked::Put(add, other));
    }
    button.rect.intersect(ui.clip_rect())
}

/// Asks which thing `source` offers at `opener`: the one picked, when one just was.
fn pick(
    editor: &mut Editor,
    ui: &mut Ui,
    opener: &egui::Response,
    source: &AddSource,
    ask: bool,
) -> Option<String> {
    let Editor {
        project,
        form,
        shapes,
        ..
    } = editor;
    let project = project.as_ref()?;
    let mut actions = Vec::new();
    let mut cx = FormCx::schemaless(project, shapes, form, &mut actions);
    let picked = picker::asked_of(ui, &mut cx, opener, source, source.id(), ask)?;
    Some(thing_at(&picked.category, &picked.key))
}

/// The path the thing of `table` that files name by `key` goes by here.
fn thing_at(table: &str, key: &str) -> String {
    if rules::lists(table) {
        rules::path_of(table, key)
    } else {
        key.to_owned()
    }
}

/// The book picked for a recipe of the thing at `key`, which is made once what it takes is picked.
fn unmade_recipe(editor: &Editor, key: &str, group: &AppearsGroup) -> Option<String> {
    let (thing, book) = editor.form.appears.recipe.as_ref()?;
    (thing == key && group.adds.contains(&AppearsAdd::Recipe)).then(|| book.clone())
}

fn ask_material(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    book: &str,
    asked: &mut Option<Asked>,
) {
    let name = editor.name_of(book);
    ui.horizontal(|ui| {
        ui.label(face::body(format!("In {name}, made from")));
        let chosen = chip::picker(ui, "Choose an item", theme::INPUT, theme::MUTED);
        let source = AddSource::material(key);
        if let Some(from) = pick(editor, ui, &chosen, &source, chosen.clicked()) {
            *asked = Some(Asked::Recipe {
                book: book.to_owned(),
                from,
            });
        }
        if controls::remove(ui, "Add no recipe").clicked() {
            *asked = Some(Asked::NoRecipe);
        }
    });
}

fn act(editor: &mut Editor, key: &str, asked: Asked) {
    match asked {
        Asked::Open(path, place, press) => {
            editor.follow(press, |editor| match (place, rules::row_of(&path)) {
                (Some(place), _) => editor.open_at(&place, false),
                (None, Some((table, word))) => editor.open_row(table, word),
                (None, None) => editor.open_path(&path),
            })
        }
        Asked::Put(AppearsAdd::Recipe, book) => {
            editor.form.appears.recipe = Some((key.to_owned(), book));
        }
        Asked::Put(add @ AppearsAdd::Talk(_), other) => {
            let row = PutRow { add, other };
            if changed(editor, key, &row, AppearsChange::Put(Holding::default())) {
                let name = editor.name_of(&row.other);
                editor.tell_undoable(format!(
                    "Written into the talk of {name}: its lines are still to be written"
                ));
            }
        }
        Asked::Put(add, other) => {
            let fresh = AppearsChange::Put(Holding::default());
            let row = PutRow { add, other };
            if changed(editor, key, &row, fresh) {
                keep(editor, key, row);
            }
        }
        Asked::Recipe { book, from } => {
            let row = PutRow {
                add: AppearsAdd::Recipe,
                other: book,
            };
            let written = written(editor, key, &row, |project, edit| {
                write_recipe(project, edit, (key, &row.other), &from)
            });
            if written {
                editor.form.appears.recipe = None;
                keep(editor, key, row);
            }
        }
        Asked::NoRecipe => editor.form.appears.recipe = None,
        Asked::Set(row, holding) => {
            changed(editor, key, &row, AppearsChange::Set(holding));
        }
        Asked::Move(row, to) => {
            let moved = PutRow {
                add: row.add,
                other: to,
            };
            let written = written(editor, key, &moved, |project, edit| {
                write_move(project, edit, (row.add, key), (&row.other, &moved.other))
            });
            if written {
                let put = editor.form.appears.put.entry(key.to_owned()).or_default();
                put.retain(|known| *known != row);
                keep(editor, key, moved);
            }
        }
        Asked::TakeOut(row) => {
            changed(editor, key, &row, AppearsChange::TakeOut);
        }
    }
}

fn keep(editor: &mut Editor, key: &str, row: PutRow) {
    let put = editor.form.appears.put.entry(key.to_owned()).or_default();
    if !put.contains(&row) {
        put.push(row);
    }
}

fn changed(editor: &mut Editor, key: &str, row: &PutRow, change: AppearsChange) -> bool {
    written(editor, key, row, |project, edit| {
        row.add.write(project, edit, (key, &row.other), change)
    })
}

/// Makes the step `write` writes about `row`, telling why where it can't be.
fn written(
    editor: &mut Editor,
    key: &str,
    row: &PutRow,
    write: impl FnOnce(&Project, &mut ContentEdit) -> Result<(), String>,
) -> bool {
    let Some(project) = &editor.project else {
        return false;
    };
    let mut edit = ContentEdit::new(row.add.puts(project, key, &row.other));
    match write(project, &mut edit) {
        Ok(()) => editor.apply(edit),
        Err(reason) => {
            editor.warn(reason);
            false
        }
    }
}

/// The things a thing can be put in, or the items a recipe for it can be made from.
struct AddSource<'k> {
    add: Option<AppearsAdd>,
    tables: &'static [&'static str],
    thing: &'k str,
}

impl<'k> AddSource<'k> {
    fn of(add: AppearsAdd, thing: &'k str) -> AddSource<'k> {
        AddSource {
            add: Some(add),
            tables: add.tables(),
            thing,
        }
    }

    fn material(thing: &'k str) -> AddSource<'k> {
        AddSource {
            add: None,
            tables: &[ItemDef::TABLE],
            thing,
        }
    }

    fn id(&self) -> &'static str {
        self.add.map_or("made from", AppearsAdd::id)
    }

    fn fits(&self, project: &Project, other: &str) -> bool {
        match self.add {
            Some(add) => add.fits(project, self.thing, other),
            None => other != self.thing,
        }
    }
}

impl PickSource for AddSource<'_> {
    fn kind(&self) -> &str {
        self.tables[0]
    }

    fn one(&self) -> String {
        match self.tables {
            [table] => lists::one_of_kind(table),
            _ => "thing".to_owned(),
        }
    }

    fn categories(&self) -> Vec<PickerCategory> {
        let several = self.tables.len() > 1;
        let tables = self.tables.iter().filter(|_| several);
        let category = |table: &&str| PickerCategory {
            id: (*table).to_owned(),
            label: words::capitalised(&words::several(&lists::one_of_kind(table))),
        };
        tables.map(category).collect()
    }

    fn candidates(&self, cx: &FormCx) -> Vec<PickerCandidate> {
        let mut found = Vec::new();
        for table in self.tables {
            let keys = cx.project.names_of(table).into_iter();
            for key in keys.filter(|key| self.fits(cx.project, &thing_at(table, key))) {
                found.push(PickerCandidate {
                    name: name_in(cx.project, table, &key),
                    folder: parent_of(&key).to_owned(),
                    note: None,
                    pick: PickedKey::new(*table, key),
                });
            }
        }
        found
    }

    fn news(&self, _cx: &FormCx, _typed: &str) -> Option<PickerNew> {
        None
    }

    fn accepts(&self, cx: &FormCx, dragged: &Dragged) -> Result<PickedKey, String> {
        let pick = match dragged {
            Dragged::Row { table, key } if self.tables.contains(&table.as_str()) => {
                PickedKey::new(table.as_str(), key.as_str())
            }
            other => return Err(format!("this takes no {}", other.label())),
        };
        if self.fits(cx.project, &thing_at(&pick.category, &pick.key)) {
            Ok(pick)
        } else {
            Err(misfit(&self.named(cx, &pick)))
        }
    }

    fn named(&self, cx: &FormCx, pick: &PickedKey) -> String {
        name_in(cx.project, &pick.category, &pick.key)
    }

    fn icon(&self, pick: &PickedKey) -> KindIcon {
        icons::of_table(&pick.category)
    }
}
