//! *What it plays*: a table of what a body plays for each thing it does, always and in each stance,
//! and under it the cell that is open.

use std::collections::BTreeSet;

use engine::core::content::locate::escape;
use engine::core::content::{ContentFile, NamedContent};
use engine::systems::actor::body::{
    ATTACK, BodyDef, ClipTurns, DEATH, ENGINE_PLAYS, IDLE, Play, Plays, RESTING_PLAYS, RUN, TALK,
    WALK, is_kept_up,
};
use engine::systems::actor::skeleton::{ClipName, PlayName};
use engine::systems::actor::stance::{StanceId, StanceRow};
use serde_json::Value;
use ui::draft::{clear_draft, draft_of, set_draft};
use ui::egui::{self, EventFilter, Rect, Sense, Stroke, Ui, Vec2};
use ui::input;
use ui::list_row::{self, ListRow, RowAct};
use ui::{controls, face, form, menu, theme, words};

use super::motion::PlayedMotion;
use super::page::{back_to_inherited, heading, standing, told, with_page};
use super::{BodyClip, clips_of};
use crate::app::Editor;
use crate::forms;
use crate::forms::lists::{ListEdit, row_keys};
use crate::keymap::EditorKey;
use crate::names::title_of_file;
use crate::project::ContentEdit;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownPicker, ShownPickerRow};

/// The rows that always stand in the table.
const ALWAYS_SHOWN: [&str; 6] = [IDLE, WALK, RUN, ATTACK, DEATH, TALK];

const NAMES: f32 = 84.0;
const COLUMN: f32 = 196.0;
const LINE: f32 = 26.0;

/// A cell of the table: what is played, in the stance of a word or always.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlayCell {
    pub stance: Option<String>,
    pub name: PlayName,
}

impl PlayCell {
    /// Where in the body's file it stands.
    pub fn pointer(&self) -> String {
        let name = escape(self.name.as_str());
        match &self.stance {
            None => format!("/plays/{name}"),
            Some(stance) => format!("/stances/{}/{name}", escape(stance)),
        }
    }

    /// What it is called: *attack, holding a sword*.
    fn title(&self, columns: &[Column]) -> String {
        let column = columns.iter().find(|column| column.word == self.stance);
        match column.filter(|column| column.word.is_some()) {
            Some(column) => format!("{}, {}", self.name, column.title),
            None => self.name.to_string(),
        }
    }
}

struct Column {
    word: Option<String>,
    id: Option<StanceId>,
    title: String,
}

/// What a press in the table or the open cell does to the body.
enum PlayAct {
    Mark(PlayCell),
    /// Marks it and opens the list of clips it can play.
    Pick(PlayCell),
    Show(ClipName),
    Set(PlayCell, Option<Play>),
    /// The body says nothing here, so what lies under shows, or nothing does.
    TakeOff(PlayCell),
    AddStance(StanceId),
    TakeStance(StanceId),
    /// Nothing plays under the name any more, always or in any stance.
    TakeName(PlayName),
}

/// Has the body at `key` play `play` in `cell`, or nothing of its own.
pub fn set_play(editor: &mut Editor, key: &str, cell: &PlayCell, play: Option<Play>) -> bool {
    let stance = match &cell.stance {
        None => None,
        Some(word) => match editor
            .reader()
            .and_then(|reader| reader.id_of::<StanceRow>(word))
        {
            Some(stance) => Some(stance),
            None => return false,
        },
    };
    let label = format!(
        "Change what {} plays for {}",
        editor.name_of(key),
        cell.name
    );
    editor.change(ContentEdit::new(label), key, |body: &mut BodyDef| {
        let plays = match stance {
            None => &mut body.plays,
            Some(stance) => body.stances.entry(stance).or_default(),
        };
        match play {
            Some(play) => plays.0.insert(cell.name.clone(), play),
            None => plays.0.remove(&cell.name),
        };
        Ok(())
    })
}

/// Gives the body at `key` a column of what it plays differently in the stance of `word`.
pub fn add_stance(editor: &mut Editor, key: &str, word: &str) -> bool {
    let Some(stance) = editor
        .reader()
        .and_then(|reader| reader.id_of::<StanceRow>(word))
    else {
        return false;
    };
    let edit = ContentEdit::new(format!("Give {} a stance", editor.name_of(key)));
    editor.change(edit, key, |body: &mut BodyDef| {
        body.stances.entry(stance).or_default();
        Ok(())
    })
}

pub(super) fn show(editor: &mut Editor, ui: &mut Ui, key: &str, body: &BodyDef) {
    heading(editor, ui, "What it plays");
    let columns = columns_of(editor, body);
    let mut acts = Vec::new();
    top_line(editor, ui, body, &mut acts);
    let marked = editor.views.body.views.view(key).cell.clone();
    let (shown, folded) = rows_of(body);
    let unfolded = editor.views.body.views.view(key).unfolded;
    let mut rows = shown;
    if unfolded
        || marked
            .as_ref()
            .is_some_and(|cell| folded.contains(&cell.name))
    {
        rows.extend(folded.iter().cloned());
    }
    let table = PlayTable {
        body,
        columns: &columns,
        rows: &rows,
        marked: marked.as_ref(),
    };
    let landed = with_page(editor, ui, key, |ui, cx| {
        egui::ScrollArea::horizontal()
            .id_salt(("what it plays", key))
            .show(ui, |ui| table.show(ui, cx, &mut acts));
    });
    if landed.is_none() {
        return;
    }
    if let Some(cell) = &marked {
        let clips = {
            let Editor { project, views, .. } = &mut *editor;
            let files = project.as_ref().map(|project| &project.files);
            files.map_or_else(Vec::new, |files| clips_of(files, &mut views.gltfs, body))
        };
        open_cell(editor, ui, key, (&table, cell), &clips, &mut acts);
    }
    ui.horizontal_wrapped(|ui| {
        if let Some(name) = add_play(ui, body) {
            let cell = PlayCell { stance: None, name };
            acts.push(PlayAct::Pick(cell));
        }
        let moves = folded
            .iter()
            .filter(|name| !ENGINE_PLAYS.contains(&name.as_str()))
            .count();
        let words = format!(
            "hurt, sit, rest, sleep and {}",
            words::counted(moves, "move")
        );
        let fold = ui.selectable_label(unfolded, face::small(words));
        if fold.clicked() {
            editor.views.body.views.view_mut(key).unfolded = !unfolded;
        }
    });
    for act in acts {
        done(editor, key, body, act);
    }
}

fn done(editor: &mut Editor, key: &str, body: &BodyDef, act: PlayAct) {
    match act {
        PlayAct::Mark(cell) => {
            let view = editor.views.body.views.view_mut(key);
            view.show_play(PlayedMotion::named(&cell.name), cell.stance.clone());
            view.cell = Some(cell);
        }
        PlayAct::Pick(cell) => {
            done(editor, key, body, PlayAct::Mark(cell));
            editor.views.body.views.view_mut(key).picking = true;
        }
        PlayAct::Show(clip) => editor.views.body.views.view_mut(key).show_clip(clip),
        PlayAct::Set(cell, play) => {
            set_play(editor, key, &cell, play);
        }
        PlayAct::TakeOff(cell) => {
            let pointer = cell.pointer();
            let inherits = {
                let project = editor.project.as_ref();
                let laid = project.and_then(|project| editor.form.laid(project, key));
                laid.is_some_and(|laid| laid.lies_under(&pointer))
            };
            if inherits {
                back_to_inherited(editor, key, &pointer);
            } else {
                set_play(editor, key, &cell, None);
            }
        }
        PlayAct::AddStance(stance) => {
            let word = editor
                .reader()
                .and_then(|reader| reader.path_of(stance).map(str::to_owned));
            if let Some(word) = word {
                add_stance(editor, key, &word);
            }
        }
        PlayAct::TakeName(name) => {
            let edit = ContentEdit::new(format!("Take {name} off {}", editor.name_of(key)));
            editor.change(edit, key, |body: &mut BodyDef| {
                body.plays.0.remove(&name);
                for plays in body.stances.values_mut() {
                    plays.0.remove(&name);
                }
                Ok(())
            });
            editor.views.body.views.view_mut(key).cell = None;
        }
        PlayAct::TakeStance(stance) => {
            let edit = ContentEdit::new(format!("Take a stance off {}", editor.name_of(key)));
            let held = body.stances.contains_key(&stance);
            if held {
                editor.change(edit, key, |body: &mut BodyDef| {
                    body.stances.remove(&stance);
                    Ok(())
                });
                let view = editor.views.body.views.view_mut(key);
                view.cell = None;
                view.stance = None;
            }
        }
    }
}

/// *Always*, then each stance the body plays something differently in, by the name designers call it.
fn columns_of(editor: &Editor, body: &BodyDef) -> Vec<Column> {
    let always = Column {
        word: None,
        id: None,
        title: "Always".to_owned(),
    };
    let reader = editor.reader();
    let project = editor.project.as_ref();
    let stances = body.stances.keys().filter_map(|&id| {
        let word = reader.as_ref()?.path_of(id)?.to_owned();
        let row = project?.read_id::<StanceRow>(id);
        let title = row.map_or_else(|| word.clone(), |row| row.shown_name().to_owned());
        Some(Column {
            word: Some(word),
            id: Some(id),
            title,
        })
    });
    std::iter::once(always).chain(stances).collect()
}

/// The rows of the table that always stand there, and those behind the fold: the other plays the
/// engine asks for, then every move and gesture the body has.
fn rows_of(body: &BodyDef) -> (Vec<PlayName>, Vec<PlayName>) {
    let shown = ALWAYS_SHOWN.map(PlayName::new).to_vec();
    let other = ENGINE_PLAYS
        .iter()
        .filter(|name| !ALWAYS_SHOWN.contains(name));
    let mut folded: Vec<PlayName> = other.map(|name| PlayName::new(*name)).collect();
    let named: BTreeSet<&PlayName> = body.every_play().map(|(_, name, _)| name).collect();
    let moves = named
        .into_iter()
        .filter(|name| !ENGINE_PLAYS.contains(&name.as_str()));
    folded.extend(moves.cloned());
    (shown, folded)
}

fn play_at<'b>(body: &'b BodyDef, columns: &[Column], cell: &PlayCell) -> Option<&'b Play> {
    let column = columns.iter().find(|column| column.word == cell.stance)?;
    plays_of(body, column)?.0.get(&cell.name)
}

fn plays_of<'b>(body: &'b BodyDef, column: &Column) -> Option<&'b Plays> {
    match column.id {
        None => Some(&body.plays),
        Some(stance) => body.stances.get(&stance),
    }
}

/// What a cell that says nothing says it plays instead.
fn instead_of(body: &BodyDef, columns: &[Column], cell: &PlayCell) -> String {
    if cell.stance.is_some() {
        return match play_at(
            body,
            columns,
            &PlayCell {
                stance: None,
                name: cell.name.clone(),
            },
        ) {
            Some(_) => "the same".to_owned(),
            None => "as always".to_owned(),
        };
    }
    match cell.name.as_str() {
        IDLE => "a clip is needed".to_owned(),
        RUN if body.plays.0.contains_key(&PlayName::new(WALK)) => "the same as walk".to_owned(),
        name if RESTING_PLAYS.contains(&name) => "stands idle".to_owned(),
        name if !ENGINE_PLAYS.contains(&name) => {
            "its attack for a move, idle for a gesture".to_owned()
        }
        _ => "the same as idle".to_owned(),
    }
}

/// The names over the table's end: what gives the body another stance.
fn top_line(editor: &Editor, ui: &mut Ui, body: &BodyDef, acts: &mut Vec<PlayAct>) {
    ui.horizontal(|ui| {
        let adder = list_row::adder(ui, true, "Stance");
        let (Some(project), Some(reader)) = (editor.project.as_ref(), editor.reader()) else {
            return;
        };
        egui::Popup::menu(&adder).show(|ui| {
            let mut any = false;
            for word in reader.scope().paths_named(StanceRow::TABLE) {
                let Some(id) = reader.id_of::<StanceRow>(word) else {
                    continue;
                };
                if body.stances.contains_key(&id) {
                    continue;
                }
                any = true;
                let name = project
                    .read_id::<StanceRow>(id)
                    .map_or_else(|| word.to_owned(), |row| row.shown_name().to_owned());
                if menu::entry(ui, name).clicked() {
                    acts.push(PlayAct::AddStance(id));
                }
            }
            if !any {
                form::hint(ui, "It has every stance of the rules.");
            }
        });
    });
}

struct PlayTable<'a> {
    body: &'a BodyDef,
    columns: &'a [Column],
    rows: &'a [PlayName],
    marked: Option<&'a PlayCell>,
}

impl PlayTable<'_> {
    fn play(&self, cell: &PlayCell) -> Option<&Play> {
        play_at(self.body, self.columns, cell)
    }

    fn cell(&self, row: usize, column: usize) -> PlayCell {
        PlayCell {
            stance: self.columns[column].word.clone(),
            name: self.rows[row].clone(),
        }
    }

    fn show(&self, ui: &mut Ui, cx: &mut forms::FormCx, acts: &mut Vec<PlayAct>) {
        let size = Vec2::new(
            NAMES + COLUMN * self.columns.len() as f32,
            LINE * (self.rows.len() + 1) as f32,
        );
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let edge = Stroke::new(1.0, theme::BORDER);
        let painter = ui.painter_at(rect.expand(1.0));
        painter.rect(
            rect,
            controls::RADIUS,
            theme::INPUT,
            edge,
            egui::StrokeKind::Inside,
        );
        for row in 1..=self.rows.len() {
            painter.hline(rect.x_range(), rect.min.y + LINE * row as f32, edge);
        }
        for column in 0..self.columns.len() {
            painter.vline(
                rect.min.x + NAMES + COLUMN * column as f32,
                rect.y_range(),
                edge,
            );
        }
        let place = |row: usize, column: usize| {
            let x = rect.min.x + NAMES + COLUMN * column as f32;
            let at = egui::pos2(x, rect.min.y + LINE * row as f32);
            Rect::from_min_size(at, Vec2::new(COLUMN, LINE))
        };
        for (index, column) in self.columns.iter().enumerate() {
            let head = place(0, index);
            written(ui, head, egui::RichText::new(&column.title).strong());
            let what = format!("the stance {}", column.title);
            if let Some(stance) = column.id
                && crossed(ui, head, &what)
            {
                acts.push(PlayAct::TakeStance(stance));
            }
        }
        for (index, name) in self.rows.iter().enumerate() {
            let at = egui::pos2(rect.min.x, rect.min.y + LINE * (index + 1) as f32);
            let head = Rect::from_min_size(at, Vec2::new(NAMES, LINE));
            written(ui, head, egui::RichText::new(name.as_str()));
            let own = !ENGINE_PLAYS.contains(&name.as_str());
            if own && crossed(ui, head, name.as_str()) {
                acts.push(PlayAct::TakeName(name.clone()));
            }
            for column in 0..self.columns.len() {
                self.show_cell(ui, cx, (index, column), place(index + 1, column), acts);
            }
        }
    }

    fn show_cell(
        &self,
        ui: &mut Ui,
        cx: &mut forms::FormCx,
        (row, column): (usize, usize),
        rect: Rect,
        acts: &mut Vec<PlayAct>,
    ) {
        let cell = self.cell(row, column);
        let within = ui.id();
        let id = |cell: &PlayCell| within.with(("plays", cell.pointer()));
        let response = ui.interact(rect, id(&cell), Sense::click());
        let said = match self.play(&cell) {
            Some(play) => match play.clips() {
                [] => "no clip yet".to_owned(),
                [one] => one.to_string(),
                [first, ..] => format!("{first} · {}", play.clips().len()),
            },
            None => instead_of(self.body, self.columns, &cell),
        };
        response.widget_info(|| {
            let told = format!("{}: {said}", cell.title(self.columns));
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), told)
        });
        if self.marked == Some(&cell) || response.hovered() {
            let lit = ui::ink::wash(theme::ACCENT, if response.hovered() { 0.10 } else { 0.18 });
            ui.painter().rect_filled(rect.shrink(1.0), 0.0, lit);
        }
        let pointer = cell.pointer();
        let has = self.play(&cell).is_some();
        let stands = standing(cx, &pointer, has);
        let words = egui::RichText::new(&said);
        let from_under = matches!(stands, forms::Standing::Inherited { .. });
        let words = if !has || from_under {
            words.color(theme::MUTED)
        } else {
            words
        };
        written(ui, rect, words);
        told(ui, cx, (cell.name.as_str(), &pointer), &stands, said, rect);
        if response.clicked() {
            response.request_focus();
            acts.push(PlayAct::Mark(cell.clone()));
        }
        if response.double_clicked() {
            acts.push(PlayAct::Pick(cell.clone()));
        }
        if !response.has_focus() {
            return;
        }
        let arrows = EventFilter {
            horizontal_arrows: true,
            vertical_arrows: true,
            ..EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, arrows));
        controls::focus_ring(ui.painter(), rect, 0.0);
        let pressed = |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        let next = [
            (egui::Key::ArrowUp, (-1, 0)),
            (egui::Key::ArrowDown, (1, 0)),
            (egui::Key::ArrowLeft, (0, -1)),
            (egui::Key::ArrowRight, (0, 1)),
        ];
        let next = next.into_iter().find(|(key, _)| pressed(*key));
        if let Some((_, (down, right))) = next
            && let Some(row) = row
                .checked_add_signed(down)
                .filter(|row| *row < self.rows.len())
            && let Some(column) = column
                .checked_add_signed(right)
                .filter(|column| *column < self.columns.len())
        {
            let cell = self.cell(row, column);
            ui.memory_mut(|memory| memory.request_focus(id(&cell)));
            acts.push(PlayAct::Mark(cell));
        } else if pressed(egui::Key::Enter) {
            acts.push(PlayAct::Pick(cell));
        } else if pressed(egui::Key::Delete) {
            acts.push(PlayAct::TakeOff(cell));
        }
    }
}

/// Writes `words` on one line within `rect`, cut where they are longer.
fn written(ui: &mut Ui, rect: Rect, words: egui::RichText) {
    let room = rect.shrink2(Vec2::new(8.0, 2.0));
    let mut within = ui.new_child(egui::UiBuilder::new().max_rect(room));
    within.horizontal_centered(|ui| {
        ui.add(egui::Label::new(words).truncate().selectable(false));
    });
}

/// The cross at the end of a head, in sight while the pointer is on it.
fn crossed(ui: &mut Ui, head: Rect, what: &str) -> bool {
    let place = Rect::from_center_size(
        egui::pos2(head.max.x - 11.0, head.center().y),
        Vec2::splat(16.0),
    );
    let mut within = ui.new_child(egui::UiBuilder::new().max_rect(place));
    if !ui.rect_contains_pointer(head) {
        within.set_opacity(0.0);
    }
    controls::remove(&mut within, &format!("Take off {what}")).clicked()
}

/// The cell that is open: its clips in their order, and what more it says of them.
fn open_cell(
    editor: &mut Editor,
    ui: &mut Ui,
    key: &str,
    (table, cell): (&PlayTable, &PlayCell),
    clips: &[BodyClip],
    acts: &mut Vec<PlayAct>,
) {
    let play = table.play(cell);
    let held: Vec<ClipName> = play.map_or_else(Vec::new, |play| play.clips().to_vec());
    let view = editor.views.body.views.view(key);
    let on_strip = view.clip.clone().or_else(|| held.first().cloned());
    let mut picking = view.picking;
    let turns = play.and_then(Play::turns);
    ui.add_space(4.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(cell.title(table.columns)).strong());
            let order = if turns.is_some_and(|turns| turns.in_turn) {
                ", in turn"
            } else {
                ""
            };
            let said = match held.len() {
                0 => instead_of(table.body, table.columns, cell),
                count => format!("{}{order}", words::counted(count, "clip")),
            };
            ui.label(face::small_faint(said));
            if play.is_some() && controls::remove(ui, "Take it off").clicked() {
                acts.push(PlayAct::TakeOff(cell.clone()));
            }
        });
        let list = ui.id().with(("clips of", cell.pointer()));
        let mut rows = Vec::new();
        let mut left = held.clone();
        let mut moved = None;
        for (index, clip) in held.iter().enumerate() {
            let name = format!("{clip}");
            let row = ListRow {
                list,
                index,
                name: &name,
                ordered: held.len() > 1,
                copies: false,
                kept: None,
            };
            let shown = row.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let lit = on_strip.as_ref() == Some(clip);
                    if ui.selectable_label(lit, clip.as_str()).clicked() {
                        acts.push(PlayAct::Show(clip.clone()));
                    }
                    if lit {
                        ui.label(face::small_faint("on the timeline"));
                    }
                    if !clips.iter().any(|known| known.name == *clip) {
                        ui.label(face::small("None of its files holds this").color(theme::DANGER));
                    }
                });
            });
            let keyed = shown.keys.then(|| row_keys(ui, list, index, held.len()));
            match keyed.flatten() {
                Some(ListEdit::Move(from, to)) => moved = Some((from, to)),
                Some(ListEdit::Remove(_)) => left.retain(|kept| kept != clip),
                Some(ListEdit::Below(_)) => picking = true,
                Some(ListEdit::Copy(_)) | None => {}
            }
            if shown.act == Some(RowAct::Remove) {
                left.retain(|kept| kept != clip);
            }
            rows.push((index, shown.rect));
        }
        if let Some((from, to)) = moved.or_else(|| controls::dropped_row(ui, list, &rows)) {
            let clip = left.remove(from);
            left.insert(to, clip);
            list_row::focus(ui, list, to);
        }
        let adder = list_row::adder(ui, true, "Clip");
        if adder.clicked() {
            picking = !picking;
        }
        let picked = egui::Popup::from_response(&adder)
            .open(picking)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .width(PICKER)
            .show(|ui| clip_picker(ui, table.body, clips, (&held, &cell.pointer())));
        if let Some(popup) = picked {
            if let Some(clip) = popup.inner {
                left.push(clip.clone());
                acts.push(PlayAct::Show(clip));
                picking = false;
            } else if popup.response.should_close()
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                picking = false;
            }
        }
        if left != held {
            let play = (!left.is_empty()).then(|| with_clips(play, left));
            acts.push(PlayAct::Set(cell.clone(), play));
        }
    });
    editor.views.body.views.view_mut(key).picking = picking;
    if let Some(play) = play
        && let Some(changed) = more(editor, ui, key, cell, play)
    {
        acts.push(PlayAct::Set(cell.clone(), Some(changed)));
    }
}

/// `play` with `clips` in place of its own, and nothing more said of any that left.
fn with_clips(play: Option<&Play>, clips: Vec<ClipName>) -> Play {
    let mut turns = play.and_then(Play::turns).cloned().unwrap_or_default();
    turns.clips_only.retain(|clip, _| clips.contains(clip));
    turns
        .joins
        .retain(|join| clips.contains(&join.from) && clips.contains(&join.to));
    turns.clips = clips;
    plainest(turns)
}

/// `turns` as the one clip they are, where they say no more.
fn plainest(turns: ClipTurns) -> Play {
    match turns.clips.as_slice() {
        [clip]
            if (ClipTurns {
                clips: vec![clip.clone()],
                ..ClipTurns::default()
            }) == turns =>
        {
            Play::Clip(clip.clone())
        }
        _ => Play::Turns(Box::new(turns)),
    }
}

/// What else the open cell says of its clips: how they take turns, what of the body they move, and
/// the ways in and out of what is held.
fn more(editor: &mut Editor, ui: &mut Ui, key: &str, cell: &PlayCell, play: &Play) -> Option<Play> {
    let turns = play.turns().cloned().unwrap_or_else(|| ClipTurns {
        clips: play.clips().to_vec(),
        ..ClipTurns::default()
    });
    let mut value = serde_json::to_value(&turns).ok()?;
    let mut hidden = vec!["clips"];
    if turns.clips.len() < 2 {
        hidden.extend(["in_turn", "clips_only"]);
    }
    if !is_kept_up(cell.name.as_str()) {
        hidden.extend(["times", "joins"]);
    }
    if !RESTING_PLAYS.contains(&cell.name.as_str()) {
        hidden.extend(["begins", "ends"]);
    }
    let pointer = cell.pointer();
    let changed = with_page(editor, ui, key, |ui, cx| {
        let Some(schema) = turns_schema(cx.root) else {
            return false;
        };
        forms::object_without(ui, cx, schema, &mut value, &pointer, &hidden).is_some()
    });
    if changed != Some(true) {
        return None;
    }
    match serde_json::from_value::<ClipTurns>(value) {
        Ok(turns) => Some(plainest(turns)),
        Err(error) => {
            editor.warn(format!("{}: {error}", cell.name));
            None
        }
    }
}

/// The type of what says more of its clips than their names, in the schema of a body.
fn turns_schema(root: &Value) -> Option<&Value> {
    let plays = schema::non_null(root, schema::property(root, "plays"));
    let SchemaKind::Map(play) = schema::kind(root, plays) else {
        return None;
    };
    let SchemaKind::Choice(among) = schema::kind(root, schema::resolve(root, play)) else {
        return None;
    };
    let mut shapes = among.into_iter().map(|shape| schema::resolve(root, shape));
    shapes.find(|shape| matches!(schema::kind(root, shape), SchemaKind::Object))
}

const PICKER: f32 = 340.0;

/// The clips of the body's files to choose from for the play at `pointer`, found by typing: those nothing plays first, under
/// the file that holds them, then the others the same.
fn clip_picker(
    ui: &mut Ui,
    body: &BodyDef,
    clips: &[BodyClip],
    (held, pointer): (&[ClipName], &str),
) -> Option<ClipName> {
    let id = ui.id().with("clip picker");
    if menu::opened_afresh(ui, id) {
        clear_draft(ui, id);
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let search = menu::search_box(ui, &mut typed, "Find a clip");
    if search.changed() {
        set_draft(ui, id, &typed);
    }
    input::default_focus(ui, &search);
    let mut told = ShownPicker {
        pointer: pointer.to_owned(),
        rect: ui.max_rect(),
        search: search.rect,
        typed: typed.clone(),
        new: None,
        groups: Vec::new(),
        rows: Vec::new(),
    };
    let typed = typed.trim().to_lowercase();
    let confirmed = ui.input(|input| EditorKey::Confirm.pressed(input));
    let played: BTreeSet<&ClipName> = body.clips().into_iter().map(|(_, clip)| clip).collect();
    let mut picked = None;
    let mut first = None;
    egui::ScrollArea::vertical()
        .max_height(340.0)
        .show(ui, |ui| {
            for (used, heading) in [(false, "Nothing plays these"), (true, "Played already")] {
                let found = clips.iter().filter(|clip| {
                    played.contains(&clip.name) == used
                        && !held.contains(&clip.name)
                        && (typed.is_empty() || clip.name.as_str().to_lowercase().contains(&typed))
                });
                let found: Vec<&BodyClip> = found.collect();
                if found.is_empty() {
                    continue;
                }
                ui.label(egui::RichText::new(heading).strong());
                told.groups.push((heading.to_owned(), found.len()));
                let mut file = None;
                for clip in found {
                    if file != Some(&clip.file) {
                        file = Some(&clip.file);
                        ui.label(face::small_faint(file_apart(clips, clip)));
                    }
                    let lit = first.is_none() && !typed.is_empty();
                    first.get_or_insert_with(|| clip.name.clone());
                    let row = ui.selectable_label(lit, clip.name.as_str());
                    if row.clicked() {
                        picked = Some(clip.name.clone());
                    }
                    let in_sight = row.rect.intersect(ui.clip_rect());
                    if in_sight.is_positive() {
                        let name = clip.name.as_str().to_lowercase();
                        let alike = (clips.iter())
                            .filter(|other| other.name.as_str().to_lowercase() == name);
                        told.rows.push(ShownPickerRow {
                            group: Some(heading.to_owned()),
                            name: clip.name.to_string(),
                            apart: (alike.count() > 1).then(|| file_apart(clips, clip)),
                            file: Some(clip.file.as_str().to_owned()),
                            lit,
                            rect: in_sight,
                        });
                    }
                }
            }
            if first.is_none() {
                form::hint(ui, "None of its files holds a clip of that name.");
            }
        });
    told.rect = ui.min_rect();
    shown::picker(ui.ctx(), told);
    if confirmed {
        picked = picked.or(first);
    }
    if picked.is_some() {
        clear_draft(ui, id);
    }
    picked
}

/// What the file of `clip` is called over its clips: its name, numbered among the files of `clips`
/// that share it.
fn file_apart(clips: &[BodyClip], clip: &BodyClip) -> String {
    let title = title_of_file(clip.file.as_str());
    let files = clips.iter().map(|other| other.file.as_str());
    let alike: BTreeSet<&str> = files.filter(|file| title_of_file(file) == title).collect();
    let number = alike
        .iter()
        .take_while(|file| **file < clip.file.as_str())
        .count()
        + 1;
    if alike.len() > 1 {
        format!("{title} · {number}")
    } else {
        title
    }
}

/// The button that gives the body a move or a gesture: the names something asks a body for, or one
/// typed.
fn add_play(ui: &mut Ui, body: &BodyDef) -> Option<PlayName> {
    let adder = list_row::adder(ui, true, "Move or gesture");
    let id = adder.id.with("name");
    let popup = egui::Popup::menu(&adder)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(240.0)
        .show(|ui| {
            if menu::opened_afresh(ui, id) {
                clear_draft(ui, id);
            }
            let mut typed = draft_of(ui, id).unwrap_or_default();
            let field = menu::typed_in(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut typed).hint_text("Its name"))
            });
            if field.changed() {
                set_draft(ui, id, &typed);
            }
            input::default_focus(ui, &field);
            let name = typed.trim().to_lowercase().replace(' ', "_");
            let taken = body.plays.0.contains_key(&PlayName::new(name.as_str()));
            if taken {
                form::hint(ui, "It plays that already.");
            }
            let ready = !name.is_empty() && !taken;
            let confirmed = ui.input(|input| EditorKey::Confirm.pressed(input));
            if (controls::button_if(ui, ready, "Choose its clip").clicked() || confirmed) && ready {
                clear_draft(ui, id);
                ui.close();
                return Some(PlayName::new(name));
            }
            None
        });
    popup.and_then(|popup| popup.inner)
}
