//! A list of steps as an outline: rows read from top to bottom, the lists of a step set in under
//! it. Rows are added at the end of their list, carried by their grip or the keys into another
//! place or another list, copied and taken away; a routine a thing shares is one row.

use engine::core::content::{ContentFile, fields_file, locate, table_of};
use engine::core::script::{Ask, RoutineDef, RunnerKind, Scripts, Takes, VariableType};
use engine::systems::quest::QuestDef;
use engine::systems::shop::OpensShop;
use engine::systems::status::effects::Applies;
use serde_json::{Map, Value};
use ui::egui::{self, Id, Margin, Rect, RichText, Sense, Stroke, Ui, pos2};
use ui::field::FieldRoom;
use ui::glyph::{self, Icon, Mark};
use ui::list_row::{self, ListRow, RowAct, RowMarks};
use ui::{controls, ends, face, field, ink, words};

use super::boost::{self, BoostAmount};
use super::menu::Opens;
use super::row::{self, Look, Piece};
use super::{Held, Owner, goes_on, held, keyed, menu, ranks, shape_of, talk};
use crate::expression::Known;
use crate::forms::{self, FormChange, FormCx};
use crate::keymap::EditorKey;
use crate::landing::{ComesInSight, PagePlace};
use crate::picker;
use crate::project::Project;
use crate::reaches::{ItemVerb, QuestVerb, item_reach, quest_reach};
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownList, ShownListRow, ShownStep};

/// A change to the lists a page shows, made once they are drawn. Every place is a pointer into
/// the thing that does it.
pub(super) enum Act {
    Insert {
        list: String,
        at: usize,
        row: Value,
    },
    /// Writes a row that waited on the page, leaving the keys where they are.
    Land {
        list: String,
        at: usize,
        row: Value,
    },
    Remove {
        list: String,
        at: usize,
    },
    Copy {
        list: String,
        at: usize,
    },
    /// Carries the row at `from` to stand before what stands at `to` now.
    Move {
        from: (String, usize),
        to: (String, usize),
    },
    Put {
        at: String,
        value: Value,
    },
    Take {
        at: String,
    },
    /// Calls what the map at `within` holds as `from` by the name `to`, in its place.
    Rename {
        within: String,
        from: String,
        to: String,
    },
    /// Takes the topic `topic` out of the map at `within`, and out of every step that goes to it.
    TakeTopic {
        within: String,
        topic: String,
    },
}

/// What an act is to a row.
enum OfRow {
    /// It takes the row away.
    Itself,
    /// It is about what the row holds.
    Within(Act),
    Elsewhere(Act),
    /// It is about the row and something else, and so about nothing a row can do alone.
    Neither,
}

impl Act {
    /// What the act is to the row drawn at `row`.
    fn of_row(self, row: &str) -> OfRow {
        let under = |at: &str| {
            at.strip_prefix(row)
                .is_some_and(|rest| rest.starts_with('/'))
        };
        let is = |list: &str, at: usize| format!("{list}/{at}") == row;
        match self {
            Act::Remove { list, at } if is(&list, at) => OfRow::Itself,
            Act::Copy { list, at } if is(&list, at) => OfRow::Neither,
            Act::Move { from, to } if under(&from.0) && under(&to.0) => {
                OfRow::Within(Act::Move { from, to })
            }
            Act::Move { from, to }
                if under(&from.0) || under(&to.0) || is(&from.0, from.1) || is(&to.0, to.1) =>
            {
                OfRow::Neither
            }
            Act::Remove { ref list, .. }
            | Act::Copy { ref list, .. }
            | Act::Insert { ref list, .. }
            | Act::Land { ref list, .. }
                if under(list) =>
            {
                OfRow::Within(self)
            }
            Act::Put { ref at, .. } | Act::Take { ref at } if under(at) => OfRow::Within(self),
            act => OfRow::Elsewhere(act),
        }
    }
}

/// A row added that its file doesn't hold: one the game refused as it stands, or that waits for
/// something else to be written. It is drawn at the end of its list until the file takes it.
#[derive(Clone)]
pub(super) struct Draft {
    list: String,
    pub row: Value,
    /// Where in its list it goes, the end when nowhere else.
    at: Option<usize>,
    /// The row as the game last refused it: it is sent again once it differs.
    refused: Option<Value>,
    sent: Option<SentRow>,
}

/// A row on its way into the file.
#[derive(Clone, Copy)]
struct SentRow {
    /// How many rows its list held as it was sent.
    count: usize,
    /// How many edits the project had taken back as it was sent.
    taken_back: u64,
    /// Whether the file was seen to hold it.
    held: bool,
}

/// Where a row added stands with its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DraftStands {
    /// The file doesn't hold it, so its page does: `back` where it was sent and refused.
    OnThePage { back: bool },
    /// The file holds it, and the game has yet to load with it.
    InTheFile,
    /// The game loads with it.
    Kept,
}

impl Draft {
    pub fn new(list: &str, row: Value) -> Draft {
        Draft {
            list: list.to_owned(),
            row,
            at: None,
            refused: None,
            sent: None,
        }
    }

    /// Where the row stands now that its list holds `count` rows: one that was sent and isn't
    /// among them was refused, and stays on its page as it is until it is changed.
    pub fn stands(&mut self, project: &Project, count: usize) -> DraftStands {
        let Some(sent) = &mut self.sent else {
            return DraftStands::OnThePage { back: false };
        };
        let taken_back = sent.taken_back != project.taken_back();
        if count > sent.count {
            sent.held = true;
            return if project.awaits_load() {
                DraftStands::InTheFile
            } else {
                DraftStands::Kept
            };
        }
        if sent.held && !taken_back {
            return DraftStands::Kept;
        }
        self.sent = None;
        self.refused = Some(self.row.clone());
        DraftStands::OnThePage { back: true }
    }

    /// Whether the row is on its page, neither in the file nor on its way there.
    fn waits(&self) -> bool {
        self.sent.is_none()
    }

    /// The row to write into its list of `count` rows, where it isn't the one the game refused
    /// last.
    pub fn send(&mut self, project: &Project, count: usize) -> Option<Value> {
        if self.refused.as_ref() == Some(&self.row) {
            return None;
        }
        self.sent = Some(SentRow {
            count,
            taken_back: project.taken_back(),
            held: false,
        });
        Some(self.row.clone())
    }
}

fn drafts_id(key: &str, path: &str) -> Id {
    Id::new(("does drafts", key, path))
}

/// What the rows of a list are, and so how they are drawn and added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RowsLook {
    /// Steps: typed as a talk where `talk`.
    Steps { talk: bool },
    /// Rows that last.
    Lasting,
    /// The rows a step holds a list of, each with steps of its own: the answers of the step
    /// written with this word.
    Branches(String),
}

pub(super) struct ListLook {
    pub rows: RowsLook,
    pub known: Known,
    /// Whether it is a list of a step, which ends in its add row only while at hand.
    pub inside: bool,
}

impl ListLook {
    pub fn steps(talk: bool, known: Known) -> ListLook {
        ListLook {
            rows: RowsLook::Steps { talk },
            known,
            inside: false,
        }
    }

    /// The rows of an owner of `kind` that last.
    pub fn lasting(kind: Option<RunnerKind>) -> ListLook {
        ListLook {
            rows: RowsLook::Lasting,
            known: Known {
                owner: kind,
                ..Known::BOTH
            },
            inside: false,
        }
    }

    fn within(&self, rows: RowsLook) -> ListLook {
        ListLook {
            rows,
            known: self.known,
            inside: true,
        }
    }
}

/// A row as it was drawn.
struct Drawn {
    list: String,
    index: usize,
    rect: Rect,
    rows: RowsLook,
    /// The first list it holds, where a row set in under it goes.
    holds: Option<String>,
}

/// What the keys asked of the row at hand, done once every row is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keyed {
    Step(i32),
    Carry(i32),
    In,
    Out,
}

pub(super) struct Outline<'a> {
    /// The thing whose page the lists are on, which what is at hand is kept by.
    pub key: &'a str,
    /// Where in the file the thing that does this stands.
    pub path: &'a str,
    pub owner: &'a Owner,
    pub acts: Vec<Act>,
    /// The field of the thing that holds its topics, and the names of those its page shows.
    pub topics: Option<String>,
    pub topic_names: Vec<String>,
    /// The topics among them that the file doesn't hold yet: the game takes none without a step.
    pub waiting_topics: Vec<String>,
    /// The row at hand as the pass began: its list and its place in it.
    at_hand: Option<(String, usize)>,
    came_to_hand: Option<(String, usize)>,
    drawn: Vec<Drawn>,
    /// Every list drawn: how many rows it holds, where it ends, and what its rows are.
    ends: Vec<(String, usize, Option<Rect>, RowsLook)>,
    keyed: Option<Keyed>,
    /// The row the keys take away: they are about the next one after.
    removed_by_key: Option<(String, usize)>,
    /// The row a play of the page is at.
    running: Option<String>,
    told: Vec<ShownList>,
    drafts: Vec<Draft>,
    /// Whether a row says what it lacks.
    lacking: bool,
    /// The row to have at hand once the acts are made, where a row written took it along.
    lands: Option<(String, usize)>,
    /// The list whose box a line was typed in this pass: the box keeps the keyboard for the next
    /// line, whichever row this one became.
    pub typing: Option<String>,
}

fn at_hand_id(key: &str, path: &str) -> Id {
    Id::new(("does at hand", key, path))
}

/// The value of a row a press asked for, kept until its field is drawn.
fn asked_id(key: &str) -> Id {
    Id::new(("does asked", key))
}

/// A row just added at a place of a list, which comes in sight with what it holds as it opens,
/// there being something in it to fill in.
#[derive(Clone)]
struct AddedRow {
    list: String,
    at: usize,
    sight: ComesInSight,
}

/// The [`AddedRow`] of the page of the thing at `key`.
fn added_id(key: &str) -> Id {
    Id::new(("does added", key))
}

/// Whether the field at `path` of the thing at `key` was asked for by a press on its value in a
/// row: told once, to the field that takes the keyboard for it.
pub(super) fn asked_for(ui: &Ui, key: &str, path: &str) -> bool {
    let id = asked_id(key);
    let asked: Option<String> = ui.data(|data| data.get_temp(id));
    if asked.as_deref() != Some(path) {
        return false;
    }
    ui.data_mut(|data| data.remove_temp::<String>(id));
    true
}

impl<'a> Outline<'a> {
    pub fn begin(ui: &Ui, key: &'a str, path: &'a str, owner: &'a Owner) -> Outline<'a> {
        Outline {
            key,
            path,
            owner,
            acts: Vec::new(),
            topics: None,
            topic_names: Vec::new(),
            waiting_topics: Vec::new(),
            at_hand: ui.data(|data| data.get_temp(at_hand_id(key, path))),
            came_to_hand: None,
            drawn: Vec::new(),
            ends: Vec::new(),
            keyed: None,
            removed_by_key: None,
            running: super::run::running_row(ui, key),
            told: Vec::new(),
            drafts: ui
                .data(|data| data.get_temp(drafts_id(key, path)))
                .unwrap_or_default(),
            lacking: false,
            lands: None,
            typing: None,
        }
    }

    /// How many rows the list at `list` holds, once it was drawn.
    pub fn rows_in(&self, list: &str) -> Option<usize> {
        self.ends
            .iter()
            .find(|(of, ..)| of == list)
            .map(|(_, count, ..)| *count)
    }

    pub(super) fn list_id(&self, list: &str) -> Id {
        Id::new(("does list", self.key, self.path, list))
    }

    /// Whether any row the file doesn't hold waits in what stands at `at`, or anywhere on the page
    /// where that is nowhere.
    pub fn waits_in(&self, at: &str) -> bool {
        let within = |list: &str| {
            let rest = list.strip_prefix(at);
            rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        self.drafts.iter().any(|draft| within(&draft.list))
    }

    /// Whether `row` goes to a topic the file doesn't hold yet: the game takes no step that names
    /// one, so the row waits for the topic's first step.
    fn awaits_topic(&self, row: &Value) -> bool {
        topics_of(row).any(|name| self.waiting_topics.iter().any(|topic| topic == name))
    }

    /// Has the row at hand and the box typed in stay with the row drawn at `from`, which its file
    /// holds at `to` once this pass is over.
    pub fn follow(&mut self, from: &str, to: &str) {
        let moved = |list: &str| {
            let within = list.strip_prefix(from)?;
            within.starts_with('/').then(|| format!("{to}{within}"))
        };
        if let Some((list, held)) = &self.at_hand
            && let Some(list) = moved(list)
        {
            self.lands = Some((list, *held));
        }
        if let Some(list) = self.typing.as_deref().and_then(moved) {
            self.typing = Some(list);
        }
        for draft in &mut self.drafts {
            if let Some(list) = moved(&draft.list) {
                draft.list = list;
            }
        }
    }

    /// Makes the acts asked for since `since` that are about what the row drawn at `at` holds in
    /// `row` itself, a row no file holds yet: whether one of them takes the row away.
    pub fn make_within(&mut self, ui: &Ui, at: &str, row: &mut Value, since: usize) -> bool {
        let mut gone = false;
        for act in self.acts.drain(since..).collect::<Vec<_>>() {
            match act.of_row(at) {
                OfRow::Itself => gone = true,
                OfRow::Within(act) => {
                    self.make(ui, (row, at), act);
                }
                OfRow::Elsewhere(act) => self.acts.push(act),
                OfRow::Neither => {}
            }
        }
        gone
    }

    /// The rows of the list at `at` that the file doesn't hold, each drawn after those it holds:
    /// one that has what it needs is written, and one taken away is forgotten. Returns how many
    /// stand.
    fn drafted(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        rows: &Value,
        (at, count): (&str, usize),
        look: &ListLook,
        told: &mut Vec<ShownListRow>,
    ) -> usize {
        let (mine, others): (Vec<Draft>, Vec<Draft>) = std::mem::take(&mut self.drafts)
            .into_iter()
            .partition(|draft| draft.list == at);
        self.drafts = others;
        let mut stand: Vec<Draft> = Vec::new();
        for mut draft in mine {
            let back = match draft.stands(cx.project, count) {
                DraftStands::OnThePage { back } => back,
                DraftStands::InTheFile => {
                    self.drafts.push(draft);
                    continue;
                }
                DraftStands::Kept => continue,
            };
            let index = count + stand.len();
            if back {
                self.hand_to(ui, at, index);
            }
            let before = self.acts.len();
            let place = (at, index, Before::default());
            let _ = self.row(ui, cx, rows, &mut draft.row, place, look, told);
            if self.make_within(ui, &format!("{at}/{index}"), &mut draft.row, before) {
                continue;
            }
            let awaits = self.awaits_topic(&draft.row);
            if awaits {
                ui.label(face::small_faint("Written once its topic holds a line"));
            }
            if !awaits && let Some(row) = draft.send(cx.project, count) {
                let lands = draft.at.unwrap_or(count).min(count);
                self.follow(&format!("{at}/{index}"), &format!("{at}/{lands}"));
                let held = self.at_hand.as_ref();
                let held = held.is_some_and(|(list, held)| list == at && *held == index);
                let (list, at) = (at.to_owned(), lands);
                self.acts.push(if held || self.lands.is_some() {
                    Act::Insert { list, at, row }
                } else {
                    Act::Land { list, at, row }
                });
            }
            stand.push(draft);
        }
        let standing = stand.len();
        self.drafts.extend(stand);
        standing
    }

    /// The rows of the list at `at`, each of a kind `rows` describes, and the row that adds one.
    pub fn list(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        rows: &Value,
        list: Option<&mut Value>,
        at: &str,
        look: &ListLook,
    ) -> FormChange {
        let mut changed = FormChange::default();
        let mut told = Vec::new();
        let mut count = 0;
        if let Some(Value::Array(held)) = list {
            count = held.len();
            let mut before = Before::default();
            for (index, row) in held.iter_mut().enumerate() {
                let own = Before::of(cx.root, rows, row);
                let place = (at, index, before);
                changed |= self.row(ui, cx, rows, row, place, look, &mut told);
                before = own;
            }
        }
        let waiting = self.drafted(ui, cx, rows, (at, count), look, &mut told);
        let at_hand = self
            .at_hand
            .as_ref()
            .is_some_and(|(of, index)| of == at || at.starts_with(&format!("{of}/{index}/")));
        let adds = !look.inside || count + waiting == 0 || at_hand;
        let end = adds.then(|| self.adder(ui, cx, rows, (at, count), look));
        forms::error_line(ui, cx, &format!("{}{at}", self.path));
        self.ends
            .push((at.to_owned(), count, end, look.rows.clone()));
        if shown::probed(ui.ctx()) {
            self.told.push(ShownList {
                pointer: format!("{}{at}", self.path),
                heading: String::new(),
                rows: told,
                add: end.filter(|rect| ui.clip_rect().intersects(*rect)),
            });
        }
        changed
    }

    /// The row that ends a list: what it adds, and the menu it adds from.
    fn adder(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        rows: &Value,
        (list, count): (&str, usize),
        look: &ListLook,
    ) -> Rect {
        let after = insert_at(ui, self.list_id(list))
            .unwrap_or(count)
            .min(count);
        let told = format!("{}{list}", self.path);
        let (rect, picked) = match &look.rows {
            RowsLook::Steps { talk: true } => talk::adder(ui, cx, self, rows, (list, after)),
            RowsLook::Steps { talk: false } => {
                let button = list_row::adder(ui, true, "Add step");
                let id = self.list_id(list).with("menu");
                let picked = menu::steps(
                    cx,
                    (&button, id, Opens::Press),
                    self.owner,
                    rows,
                    (&told, after),
                );
                (button.rect, picked)
            }
            RowsLook::Lasting => {
                let button = list_row::adder(ui, true, "Add row");
                let id = self.list_id(list).with("menu");
                (
                    button.rect,
                    menu::lasting(cx, (&button, id), self.owner, rows, &told),
                )
            }
            RowsLook::Branches(of) => {
                let said = menu::branch_adds(of);
                let button = list_row::adder(ui, true, said);
                let asked_id = self.list_id(list).with("one more");
                let asked = ui.data_mut(|data| data.remove_temp::<bool>(asked_id).is_some());
                let adds = button.clicked() || asked;
                (button.rect, adds.then(|| menu::fresh_branch(of)).flatten())
            }
        };
        let made = menu::take_made(cx, self.key, &told);
        let picked = picked.map(|row| (after, row)).or(made);
        if let Some((after, row)) = picked {
            let after = after.min(count);
            set_insert_at(ui, self.list_id(list), None);
            self.lacking |= lacks(cx, rows, &row, look);
            let mut draft = Draft::new(list, row);
            draft.at = Some(after);
            let sent = (!self.awaits_topic(&draft.row))
                .then(|| draft.send(cx.project, count))
                .flatten();
            let lands = match sent {
                Some(row) => {
                    self.acts.push(Act::Insert {
                        list: list.to_owned(),
                        at: after,
                        row,
                    });
                    after
                }
                None => {
                    let waiting = self.drafts.iter();
                    let waiting = waiting.filter(|draft| draft.list == list && draft.waits());
                    let at = count + waiting.count();
                    self.hand_to(ui, list, at);
                    at
                }
            };
            if self.typing.is_none() {
                let added = AddedRow {
                    list: list.to_owned(),
                    at: lands,
                    sight: ComesInSight::default(),
                };
                ui.data_mut(|data| data.insert_temp(added_id(self.key), added));
            }
            self.drafts.push(draft);
        }
        rect
    }

    /// A row: its sentence, what it holds under it while it is at hand, and the lists set in
    /// under it.
    #[expect(clippy::too_many_arguments)]
    fn row(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        rows: &Value,
        row: &mut Value,
        (list, index, before): (&str, usize, Before),
        look: &ListLook,
        told: &mut Vec<ShownListRow>,
    ) -> FormChange {
        let root = cx.root;
        let pointer = format!("{list}/{index}");
        let branch = match &look.rows {
            RowsLook::Branches(of) => Some(of.clone()),
            _ => None,
        };
        let word = match &branch {
            Some(of) => of.clone(),
            None => match keyed(row) {
                Some((word, _)) => word.clone(),
                None => return self.unread(ui, (list, index), "This row is not one step"),
            },
        };
        let (shape, body_at) = match &branch {
            Some(_) => (schema::resolve(root, rows), pointer.clone()),
            None => match shape_of(root, rows, &word) {
                Some(shape) => (shape, format!("{pointer}/{}", locate::escape(&word))),
                None => {
                    let said = format!("There is no step {word}");
                    return self.unread(ui, (list, index), &said);
                }
            },
        };
        let Some(body) = (match &branch {
            Some(_) => Some(&mut *row),
            None => row.get_mut(word.as_str()),
        }) else {
            return FormChange::default();
        };
        let said = match (&branch, &look.rows) {
            (Some(of), _) => menu::branch_said(of),
            (None, RowsLook::Lasting) => row::row_said(&word),
            (None, _) => row::step_said(&word),
        };
        let Some(said) = said else {
            let said = format!("{word} has no words yet");
            return self.unread(ui, (list, index), &said);
        };
        let held_shape = schema::non_null(root, shape);
        let branches = match schema::kind(root, held_shape) {
            SchemaKind::Array(items) if branch.is_none() && body.is_array() => {
                Some(schema::resolve(root, items))
            }
            _ => None,
        };
        let body_path = format!("{}{body_at}", self.path);
        if let Some(items) = branches
            && !menu::has_row_of_its_own(&word)
        {
            let within = look.within(RowsLook::Branches(word.clone()));
            let rows = ui.indent(self.list_id(&body_at), |ui| {
                self.list(ui, cx, items, Some(body), &body_at, &within)
            });
            cx.drawn(ui, &format!("{}{pointer}", self.path), rows.response.rect);
            return rows.inner;
        }
        let laid = row::lay(cx, said, shape, body, look.known);
        self.lacking |= laid.needs.is_some();
        let id = self.list_id(list);
        let here = (list.to_owned(), index);
        let marked = list_row::marked(ui, id) == Some(index);
        if marked && self.at_hand.as_ref() != Some(&here) {
            self.came_to_hand = Some(here.clone());
        }
        let open = marked && self.at_hand.as_ref() == Some(&here);
        let lists: Vec<(String, bool)> = schema::properties(held_shape)
            .into_iter()
            .filter_map(|(name, field)| match held(root, field) {
                Held::Steps(_) => Some((name.clone(), false)),
                Held::Else(_) => Some((name.clone(), true)),
                _ => None,
            })
            .collect();
        let holds_lists = branches.is_some()
            || lists
                .iter()
                .any(|(name, _)| body.get(name.as_str()).is_some_and(Value::is_array));
        let folds = format!("{}{}{pointer}", self.key, self.path);
        let folded = holds_lists && cx.state.folded.contains(&folds);
        let within = steps_within(body);
        let rows_under = branches.is_some();
        let refused = cx.wrong_under(&body_path, |part| {
            lists.iter().any(|(name, _)| locate::escape(name) == part)
                || rows_under && part.parse::<usize>().is_ok()
        });
        let fails = fails_of(root, held_shape, body);
        let name = laid.words();
        let result = self.result_of(cx, &word, body, &body_path);
        let beside = match (laid.beside_words(), result) {
            (beside, None) => beside,
            (beside, Some(result)) if beside.is_empty() => result,
            (beside, Some(result)) => format!("{beside} {result}"),
        };
        let beside = match (before.goes_on, beside.is_empty()) {
            (false, _) => beside,
            (true, true) => EITHER_WAY.to_owned(),
            (true, false) => format!("{beside} · {EITHER_WAY}"),
        };
        let follows = before.word.as_ref() == Some(&word);
        let keeps_for_all = self.owner.keeps_for_all() && keeps_for_good(&word, body);
        let running = self.running.as_deref() == Some(body_path.as_str())
            || self.running.as_deref() == Some(&format!("{}{pointer}", self.path));
        let mut aside = Vec::new();
        if !beside.is_empty() {
            aside.push(face::small_faint(&beside));
        }
        if keeps_for_all {
            aside.push(face::small_faint("one value for everyone in the area"));
        }
        if let Some(needs) = &laid.needs {
            aside.push(face::small(format!("needs {needs}")).color(ink::RUBRIC));
        }
        if folded {
            aside.push(face::small_faint(words::counted(within, "step")));
        }
        let narrow = cx.room != FieldRoom::Page;
        let mut done = RowDone::default();
        let shown = ListRow {
            list: id,
            index,
            name: &name,
            ordered: true,
            copies: true,
            kept: None,
        }
        .show(ui, |ui| {
            let words = |done: &mut RowDone, ui: &mut Ui| {
                icon(ui, said.icon);
                if holds_lists {
                    let mark = if folded {
                        Mark::CaretRight
                    } else {
                        Mark::CaretDown
                    };
                    let said = if folded { "Open" } else { "Fold" };
                    done.turned = glyph::button(ui, mark, FOLD, ink::INK3, said).clicked();
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    done.asked = sentence(ui, &laid.pieces);
                });
            };
            let rest = |done: &mut RowDone, ui: &mut Ui| {
                for said in &aside {
                    ui.label(said.clone());
                }
                if let Some(fails) = &fails {
                    done.fails = fails_menu(ui, id.with(index).with("fails"), fails);
                }
            };
            let alone = aside.is_empty() && fails.is_none();
            if !narrow
                || alone
                || on_one_line(ui, &laid.pieces, holds_lists, &aside, fails.as_ref())
            {
                ends::show(ui, &mut done, words, rest);
            } else {
                ui.horizontal_top(|ui| words(&mut done, ui));
                ui.horizontal_wrapped(|ui| rest(&mut done, ui));
            }
        });
        if running {
            let frame = Stroke::new(2.0, ink::RUBRIC);
            ui.painter().rect_stroke(
                shown.rect.expand(1.0),
                controls::RADIUS,
                frame,
                egui::StrokeKind::Outside,
            );
        }
        if let Some(refused) = refused.as_ref().filter(|_| !open) {
            field::refusal(ui, refused);
        }
        // A place names the row, or something its step holds.
        cx.drawn(ui, &format!("{}{pointer}", self.path), shown.rect);
        if branch.is_none() {
            cx.drawn(ui, &body_path, shown.rect);
        }
        let mut changed = FormChange::default();
        match shown.act {
            Some(RowAct::Copy) => self.acts.push(Act::Copy {
                list: list.to_owned(),
                at: index,
            }),
            Some(RowAct::Remove) => self.acts.push(Act::Remove {
                list: list.to_owned(),
                at: index,
            }),
            None => {}
        }
        if shown.keys || cx.row_answers(ui, id, index, Some(id.with(index))) {
            self.keys(ui, id, (list, index), &look.rows);
        }
        if done.turned {
            if folded {
                cx.state.folded.remove(&folds);
            } else {
                cx.state.folded.insert(folds.clone());
            }
        }
        if let Some(asked) = done.asked {
            list_row::focus(ui, id, index);
            let asked = format!("{body_path}{asked}");
            cx.state.landing.at(PagePlace {
                file: fields_file(self.key),
                pointer: asked.clone(),
            });
            ui.data_mut(|data| data.insert_temp(asked_id(self.key), asked));
        }
        match (done.fails, &fails) {
            (Some(Failing::Stops), Some(fails)) => self.acts.push(Act::Take {
                at: format!("{body_at}/{}", locate::escape(fails.field)),
            }),
            (Some(Failing::DoesFirst), Some(fails)) => self.acts.push(Act::Put {
                at: format!("{body_at}/{}", locate::escape(fails.field)),
                value: Value::Array(Vec::new()),
            }),
            (Some(Failing::GoesOn), Some(fails)) => self.acts.push(Act::Put {
                at: format!("{body_at}/{}", locate::escape(fails.field)),
                value: fails.go_on.clone(),
            }),
            _ => {}
        }
        let first_list = match (&branches, lists.first()) {
            (Some(_), _) => Some(body_at.clone()),
            (None, Some((name, _))) => Some(format!("{body_at}/{}", locate::escape(name))),
            (None, None) => None,
        };
        self.drawn.push(Drawn {
            list: list.to_owned(),
            index,
            rect: shown.rect,
            rows: look.rows.clone(),
            holds: first_list.filter(|_| !folded),
        });
        if shown::probed(ui.ctx()) {
            told.push(ShownListRow {
                pointer: format!("{}{pointer}", self.path),
                said: name.clone(),
                rect: shown.rect.intersect(ui.clip_rect()),
                open: holds_lists.then_some(!folded),
                marked,
                marks: shown.marks,
                step: Some(ShownStep {
                    depth: depth_of(list),
                    kind: branch.is_none().then(|| word.clone()),
                    beside: beside.clone(),
                    lacks: laid.needs.clone(),
                    refused: refused.clone(),
                    running,
                }),
            });
        }
        if open {
            let talk = matches!(look.rows, RowsLook::Steps { talk: true });
            let line = (talk && word == row::SAYS).then_some((list, index));
            let of = (word.as_str(), said, follows, line);
            let top = ui.cursor().min;
            let around = cx.known.replace(look.known);
            changed |= self.at_hand_fields(ui, cx, of, shape, body, &body_at, &lists);
            cx.known = around;
            let fields = Rect::from_min_max(top, pos2(ui.max_rect().right(), ui.cursor().top()));
            list_row::hold_within(ui, id, index, fields);
            self.bring_added(ui, (list, index), shown.rect.union(fields));
        }
        if folded {
            return changed;
        }
        if let Some(items) = branches {
            let within = look.within(RowsLook::Branches(word.clone()));
            let inner = ui.indent(self.list_id(&body_at), |ui| {
                self.list(ui, cx, items, Some(body), &body_at, &within)
            });
            changed |= inner.inner;
            return changed;
        }
        for (name, fails) in &lists {
            let field = schema::property(held_shape, name);
            let (Held::Steps(steps) | Held::Else(steps)) = held(root, field) else {
                continue;
            };
            let heading = match (fails, row::list_heading(&word, name)) {
                (true, _) => Some("if not"),
                (false, heading) => heading,
            };
            let held_list = body.get_mut(name.as_str()).filter(|held| held.is_array());
            if heading.is_some() && held_list.is_none() {
                continue;
            }
            let list_at = format!("{body_at}/{}", locate::escape(name));
            let talk = matches!(look.rows, RowsLook::Steps { talk: true })
                || matches!(look.rows, RowsLook::Branches(_)) && talk::is_typed(&word);
            let within = look.within(RowsLook::Steps { talk });
            let inner = ui.indent(self.list_id(&list_at), |ui| {
                let mut changed = FormChange::default();
                if let Some(heading) = heading {
                    let gone = list_heading(ui, heading, *fails);
                    if gone {
                        self.acts.push(Act::Take {
                            at: list_at.clone(),
                        });
                    }
                }
                changed |= self.list(ui, cx, steps, held_list, &list_at, &within);
                changed
            });
            changed |= inner.inner;
        }
        changed
    }

    /// Has the page come to the open row at `index` of `list`, drawn in `rect` with what it holds,
    /// where it was just added.
    fn bring_added(&self, ui: &Ui, (list, index): (&str, usize), rect: Rect) {
        let id = added_id(self.key);
        let added: Option<AddedRow> = ui.data(|data| data.get_temp(id));
        let Some(mut added) = added.filter(|added| added.list == list && added.at == index) else {
            return;
        };
        added.sight.drawn(ui, rect);
        ui.data_mut(|data| {
            if added.sight.arrived() {
                data.remove::<AddedRow>(id);
            } else {
                data.insert_temp(id, added);
            }
        });
    }

    /// What the row `body`, written with `word` at `path` of the page, comes to, as is said beside
    /// it: the amount of a blow, and what a boost makes of whoever the game is played as.
    fn result_of(&self, cx: &mut FormCx, word: &str, body: &Value, path: &str) -> Option<String> {
        if word == row::BOOSTS {
            return boost::yours(cx, self.owner, body, path);
        }
        let (comes_to, amount) = row::COMES_TO;
        let asked = body.get(amount).filter(|_| word == comes_to)?;
        let result = ranks::said_at_ranks(cx, &format!("{path}/{amount}"), asked)?;
        Some(format!("= {result}"))
    }

    /// What stands under the row at hand: its values, and what it could hold besides. Where it
    /// is a `line` of a talk, an answer to it too.
    #[expect(clippy::too_many_arguments)]
    fn at_hand_fields(
        &mut self,
        ui: &mut Ui,
        cx: &mut FormCx,
        (word, said, follows, line): (&str, &row::Said, bool, Option<(&str, usize)>),
        shape: &Value,
        body: &mut Value,
        body_at: &str,
        lists: &[(String, bool)],
    ) -> FormChange {
        let root = cx.root;
        let body_path = format!("{}{body_at}", self.path);
        let mut changed = FormChange::default();
        let frame = egui::Frame::new()
            .stroke(Stroke::new(1.0, ink::RUBRIC))
            .corner_radius(controls::RADIUS)
            .inner_margin(Margin::symmetric(12, 8));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !body.is_object() {
                return;
            }
            let own = talk::fields(ui, cx, self, (word, said), shape, body, body_at);
            let mut hidden: Vec<&str> = lists.iter().map(|(name, _)| name.as_str()).collect();
            hidden.extend(own.drawn.iter().map(String::as_str));
            changed |= own.changed;
            let fields = schema::non_null(root, shape);
            cx.boosts = (word == row::BOOSTS).then(|| BoostAmount::of(body, &body_path));
            if schema::properties(fields).len() > hidden.len() {
                changed |= forms::step_without(ui, cx, fields, body, &body_path, &hidden);
            }
            if let Some(boost) = cx.boosts.take().filter(|_| changed.is_some()) {
                boost.settle(cx, body);
            }
            let absent: Vec<&(String, bool)> = lists
                .iter()
                .filter(|(name, fails)| {
                    !fails
                        && !(follows && (word, name.as_str()) == row::IF_THEY_LEAVE)
                        && row::list_heading(word, name).is_some()
                        && !body.get(name.as_str()).is_some_and(Value::is_array)
                })
                .collect();
            if !absent.is_empty() || line.is_some() {
                ui.horizontal_wrapped(|ui| {
                    if let Some((list, index)) = line
                        && list_row::adder(ui, true, "Answer").clicked()
                    {
                        talk::begin_answer(ui, self, list, index);
                    }
                    for (name, _) in absent {
                        let heading = row::list_heading(word, name).unwrap_or_default();
                        if list_row::adder(ui, true, heading).clicked() {
                            self.acts.push(Act::Put {
                                at: format!("{body_at}/{}", locate::escape(name)),
                                value: Value::Array(Vec::new()),
                            });
                        }
                    }
                });
            }
        });
        ui.add_space(2.0);
        changed
    }

    /// A row that doesn't read as one the page knows: what is wrong with it, and its remove.
    fn unread(&mut self, ui: &mut Ui, (list, index): (&str, usize), said: &str) -> FormChange {
        let shown = ListRow {
            list: self.list_id(list),
            index,
            name: said,
            ordered: false,
            copies: false,
            kept: None,
        }
        .show(ui, |ui| field::refusal(ui, said));
        if shown.act == Some(RowAct::Remove) {
            self.acts.push(Act::Remove {
                list: list.to_owned(),
                at: index,
            });
        }
        FormChange::default()
    }

    /// What the keys do to the row at hand, which has them.
    fn keys(&mut self, ui: &Ui, id: Id, (list, index): (&str, usize), rows: &RowsLook) {
        let filter = egui::EventFilter {
            tab: true,
            vertical_arrows: true,
            ..egui::EventFilter::default()
        };
        ui.memory_mut(|memory| memory.set_focus_lock_filter(id.with(index), filter));
        if let Some([_, down]) = ui.input_mut(|input| EditorKey::Reorder.take_arrow(input)) {
            self.keyed = Some(Keyed::Carry(down));
            return;
        }
        if let Some([_, down]) = ui.input_mut(|input| EditorKey::Move.take_arrow(input)) {
            self.keyed = Some(Keyed::Step(down));
            return;
        }
        let pressed = |key: EditorKey| ui.input_mut(|input| key.consume(input));
        let tabbed = |shift: bool| {
            let held = if shift {
                egui::Modifiers::SHIFT
            } else {
                egui::Modifiers::NONE
            };
            ui.input_mut(|input| input.consume_key(held, egui::Key::Tab))
        };
        if pressed(EditorKey::Duplicate) {
            self.acts.push(Act::Copy {
                list: list.to_owned(),
                at: index,
            });
        } else if pressed(EditorKey::Delete) {
            self.removed_by_key = Some((list.to_owned(), index));
            self.acts.push(Act::Remove {
                list: list.to_owned(),
                at: index,
            });
        } else if pressed(EditorKey::Confirm) {
            set_insert_at(ui, id, Some(index + 1));
            match rows {
                RowsLook::Steps { talk: true } => talk::begin_typing(ui, id),
                RowsLook::Branches(_) => {
                    ui.data_mut(|data| data.insert_temp(id.with("one more"), true));
                }
                _ => egui::Popup::open_id(ui.ctx(), id.with("menu")),
            }
        } else if tabbed(true) {
            self.keyed = Some(Keyed::Out);
        } else if tabbed(false) {
            self.keyed = Some(Keyed::In);
        }
    }

    /// Ends the pass: does what the keys and the grip asked now that every row is drawn, makes
    /// the changes in `value`, the thing that does all this, and tells which row is at hand.
    pub fn end(mut self, ui: &mut Ui, cx: &mut FormCx, value: &mut Value) -> FormChange {
        if let (Some(keyed), Some(at_hand)) = (self.keyed.take(), self.at_hand.clone()) {
            self.do_keyed(ui, keyed, &at_hand);
        }
        self.carried(ui);
        for list in std::mem::take(&mut self.told) {
            shown::list(ui.ctx(), list);
        }
        if let Some(came) = self.came_to_hand.take() {
            if let Some((list, _)) = &self.at_hand
                && *list != came.0
            {
                list_row::mark(ui, self.list_id(list), None);
            }
            self.at_hand = Some(came);
            ui.ctx().request_repaint();
        }
        let mut changed = FormChange::default();
        let mut acts = self.acts.iter();
        let adds = acts.any(|act| matches!(act, Act::Insert { .. } | Act::Land { .. }));
        cx.state.adds_unfinished = adds && self.lacking;
        for act in std::mem::take(&mut self.acts) {
            if let Some(at) = self.make(ui, (value, ""), act) {
                changed |= FormChange::at(&format!("{}{at}", self.path));
            }
        }
        changed |= self.go_to_made(ui, cx.project, value);
        if changed.is_some() {
            cx.state.went_through();
        }
        if let Some((list, index)) = self.removed_by_key.take() {
            let left = value.pointer(&list).and_then(Value::as_array);
            match left.map_or(0, Vec::len) {
                0 => self.lands = self.around(&list),
                left => self.lands = Some((list, index.min(left - 1))),
            }
        }
        if let Some((list, index)) = self.lands.take() {
            self.hand_to(ui, &list, index);
        }
        if let Some(list) = self.typing.take() {
            if let Some((at_hand, _)) = self.at_hand.take() {
                list_row::mark(ui, self.list_id(&at_hand), None);
            }
            talk::begin_typing(ui, self.list_id(&list));
        }
        let drafts = std::mem::take(&mut self.drafts);
        ui.data_mut(|data| data.insert_temp(drafts_id(self.key, self.path), drafts));
        let id = at_hand_id(self.key, self.path);
        ui.data_mut(|data| match &self.at_hand {
            Some(at_hand) => {
                data.insert_temp(id, at_hand.clone());
            }
            None => {
                data.remove_temp::<(String, usize)>(id);
            }
        });
        changed
    }

    /// Writes each step that waited for its topic together with the first line of that topic: one
    /// act made both.
    fn go_to_made(&mut self, ui: &Ui, project: &Project, value: &mut Value) -> FormChange {
        let Some(topics) = self.topics.clone() else {
            return FormChange::default();
        };
        let mut changed = FormChange::default();
        let mut drafts = std::mem::take(&mut self.drafts);
        for draft in drafts.iter_mut().filter(|draft| draft.waits()) {
            let made = |topic: &str| value.pointer(&talk::topic_at(&topics, topic)).is_some();
            let within = draft.list.rsplit_once('/').map(|(within, _)| within);
            let stands = within.is_some_and(|within| value.pointer(within).is_some());
            if !stands || !topics_of(&draft.row).any(made) {
                continue;
            }
            let list = draft.list.clone();
            let count = self.rows_in(&list).unwrap_or_default();
            let at = draft.at.unwrap_or(count).min(count);
            if let Some(row) = draft.send(project, count)
                && let Some(at) = self.make(ui, (value, ""), Act::Land { list, at, row })
            {
                changed |= FormChange::at(&format!("{}{at}", self.path));
            }
        }
        drafts.append(&mut self.drafts);
        self.drafts = drafts;
        changed
    }

    fn hand_to(&mut self, ui: &Ui, list: &str, index: usize) {
        if let Some((old, _)) = &self.at_hand
            && old != list
        {
            list_row::mark(ui, self.list_id(old), None);
        }
        list_row::focus(ui, self.list_id(list), index);
        self.at_hand = Some((list.to_owned(), index));
        self.came_to_hand = None;
    }

    fn do_keyed(&mut self, ui: &Ui, keyed: Keyed, (list, index): &(String, usize)) {
        let Some(place) = self
            .drawn
            .iter()
            .position(|row| row.list == *list && row.index == *index)
        else {
            return;
        };
        let rows = self.drawn[place].rows.clone();
        let count = self
            .ends
            .iter()
            .find(|(of, ..)| of == list)
            .map_or(0, |(_, count, ..)| *count);
        let around = self
            .around(list)
            .filter(|_| matches!(rows, RowsLook::Steps { .. }));
        let from = (list.clone(), *index);
        match keyed {
            Keyed::Step(by) => {
                let to = place
                    .checked_add_signed(by as isize)
                    .and_then(|to| self.drawn.get(to));
                if let Some((list, index)) = to.map(|row| (row.list.clone(), row.index)) {
                    self.hand_to(ui, &list, index);
                }
            }
            Keyed::Carry(by) => {
                let to = index
                    .checked_add_signed(by as isize)
                    .filter(|to| *to < count);
                match (to, around) {
                    (Some(to), _) => {
                        let before = if by > 0 { to + 1 } else { to };
                        self.acts.push(Act::Move {
                            from,
                            to: (list.clone(), before),
                        });
                    }
                    (None, Some((outer, at))) => {
                        let before = if by > 0 { at + 1 } else { at };
                        self.acts.push(Act::Move {
                            from,
                            to: (outer, before),
                        });
                    }
                    (None, None) => {}
                }
            }
            Keyed::In => {
                let above = index.checked_sub(1).and_then(|above| {
                    self.drawn
                        .iter()
                        .find(|row| row.list == *list && row.index == above)
                });
                let into = above
                    .filter(|_| matches!(rows, RowsLook::Steps { .. }))
                    .and_then(|row| row.holds.clone())
                    .filter(|holds| self.holds_steps(holds));
                if let Some(into) = into {
                    let end = self
                        .ends
                        .iter()
                        .find(|(of, ..)| *of == into)
                        .map_or(0, |(_, count, ..)| *count);
                    self.acts.push(Act::Move {
                        from,
                        to: (into, end),
                    });
                }
            }
            Keyed::Out => {
                if let Some((outer, at)) = around {
                    self.acts.push(Act::Move {
                        from,
                        to: (outer, at + 1),
                    });
                }
            }
        }
    }

    fn holds_steps(&self, list: &str) -> bool {
        self.ends
            .iter()
            .any(|(of, _, _, rows)| of == list && matches!(rows, RowsLook::Steps { .. }))
    }

    /// The step the list `list` is set in under, by the list it stands in and its place there.
    fn around(&self, list: &str) -> Option<(String, usize)> {
        self.drawn
            .iter()
            .filter(|row| matches!(row.rows, RowsLook::Steps { .. }))
            .filter(|row| list.starts_with(&format!("{}/{}/", row.list, row.index)))
            .max_by_key(|row| row.list.len())
            .map(|row| (row.list.clone(), row.index))
    }

    /// Where the row carried by its grip would land, shown by a line, and the move once it is
    /// let go.
    fn carried(&mut self, ui: &Ui) {
        let Some((carried_list, index)) = controls::carried_row(ui.ctx()) else {
            return;
        };
        let Some(from) = self
            .drawn
            .iter()
            .find(|row| self.list_id(&row.list) == carried_list && row.index == index)
        else {
            return;
        };
        let Some(pointer) = ui.ctx().pointer_interact_pos() else {
            return;
        };
        let own = format!("{}/{}/", from.list, from.index);
        let fits = |list: &str, rows: &RowsLook| match (&from.rows, rows) {
            (RowsLook::Steps { .. }, RowsLook::Steps { .. }) => !list.starts_with(&own),
            _ => list == from.list,
        };
        let over_row = self
            .drawn
            .iter()
            .find(|row| row.rect.y_range().contains(pointer.y) && fits(&row.list, &row.rows))
            .map(|row| {
                let lower = pointer.y > row.rect.center().y;
                let into = row.holds.as_ref().filter(|holds| {
                    lower
                        && self.holds_steps(holds)
                        && fits(holds, &RowsLook::Steps { talk: false })
                });
                match into {
                    Some(into) => ((into.clone(), 0), row.rect.bottom(), row.rect.x_range()),
                    None if lower => (
                        (row.list.clone(), row.index + 1),
                        row.rect.bottom(),
                        row.rect.x_range(),
                    ),
                    None => (
                        (row.list.clone(), row.index),
                        row.rect.top(),
                        row.rect.x_range(),
                    ),
                }
            });
        let over_end = self
            .ends
            .iter()
            .filter_map(|(list, count, end, rows)| Some((list, count, (*end)?, rows)))
            .find(|(list, _, end, rows)| end.y_range().contains(pointer.y) && fits(list, rows))
            .map(|(list, count, end, _)| ((list.clone(), *count), end.top(), end.x_range()));
        let Some((to, line, across)) = over_row.or(over_end) else {
            return;
        };
        let from = (from.list.clone(), from.index);
        let stays = to.0 == from.0 && (to.1 == from.1 || to.1 == from.1 + 1);
        if stays {
            return;
        }
        ui.painter()
            .hline(across, line, Stroke::new(2.0, ink::RUBRIC));
        if ui.input(|input| input.pointer.any_released()) {
            self.acts.push(Act::Move { from, to });
        }
    }

    /// Makes `act` in `value`, which stands at `base`: the list it changed, when it did.
    fn make(&mut self, ui: &Ui, (value, base): (&mut Value, &str), act: Act) -> Option<String> {
        let within = |at: &str| at.strip_prefix(base).map(str::to_owned);
        let takes_keys = matches!(act, Act::Insert { .. });
        match act {
            Act::Insert { list, at, row } | Act::Land { list, at, row } => {
                let held = list_at(value, &within(&list)?)?;
                let at = at.min(held.len());
                held.insert(at, row);
                if takes_keys {
                    self.hand_to(ui, &list, at);
                }
                Some(list)
            }
            Act::Remove { list, at } => {
                let inside = within(&list)?;
                let held = list_at(value, &inside)?;
                if at >= held.len() {
                    return None;
                }
                held.remove(at);
                let left = held.len();
                list_row::mark(ui, self.list_id(&list), None);
                self.at_hand = None;
                if left == 0 {
                    emptied(value, &inside);
                }
                Some(list)
            }
            Act::Copy { list, at } => {
                let held = list_at(value, &within(&list)?)?;
                let copy = held.get(at)?.clone();
                held.insert(at + 1, copy);
                self.hand_to(ui, &list, at + 1);
                Some(list)
            }
            Act::Move { mut from, to } => {
                let into_at = within(&to.0)?;
                let carried = list_at(value, &within(&from.0)?)?.get(from.1)?.clone();
                let into = list_at(value, &into_at)?;
                let at = to.1.min(into.len());
                into.insert(at, carried);
                shift(&mut from, &to.0, at);
                let from_at = within(&from.0)?;
                let left = list_at(value, &from_at)?;
                left.remove(from.1);
                let mut lands = (to.0.clone(), at);
                unshift(&mut lands, &from.0, from.1);
                if left_empty(value, &from_at) {
                    emptied(value, &from_at);
                }
                self.hand_to(ui, &lands.0, lands.1);
                Some(to.0)
            }
            Act::Put { at, value: put } => {
                let inside = within(&at)?;
                let (holder, name) = inside.rsplit_once('/')?;
                let held = value.pointer_mut(holder)?.as_object_mut()?;
                held.insert(locate::unescape(name), put);
                Some(at)
            }
            Act::Take { at } => {
                let inside = within(&at)?;
                let (holder, name) = inside.rsplit_once('/')?;
                let held = value.pointer_mut(holder)?.as_object_mut()?;
                held.shift_remove(&locate::unescape(name))?;
                self.at_hand = None;
                Some(at)
            }
            Act::Rename {
                within: map,
                from,
                to,
            } => {
                let held = value.pointer_mut(&within(&map)?)?.as_object_mut()?;
                if !held.contains_key(&from) {
                    return None;
                }
                for (name, lines) in std::mem::take(held) {
                    held.insert(if name == from { to.clone() } else { name }, lines);
                }
                retopic(value, &from, Some(&to));
                Some(map)
            }
            Act::TakeTopic { within: map, topic } => {
                let held = value.pointer_mut(&within(&map)?)?.as_object_mut()?;
                held.shift_remove(&topic)?;
                retopic(value, &topic, None);
                self.at_hand = None;
                Some(map)
            }
        }
    }
}

/// Takes away what holds the list at `list` of `value` once its last row went, where it is nothing
/// without one: the step that holds answers.
fn emptied(value: &mut Value, list: &str) {
    let Some((row, word)) = list.rsplit_once('/') else {
        return;
    };
    if menu::has_row_of_its_own(&locate::unescape(word)) || menu::branch_said(word).is_none() {
        return;
    }
    let Some((outer, index)) = row.rsplit_once('/') else {
        return;
    };
    if let (Ok(index), Some(held)) = (index.parse::<usize>(), list_at(value, outer))
        && index < held.len()
    {
        held.remove(index);
    }
}

/// How many lists of steps the list at `list` stands within: none for one right under a heading.
fn depth_of(list: &str) -> usize {
    let places = list.split('/').filter(|part| part.parse::<usize>().is_ok());
    places.count().saturating_sub(1)
}

/// The topics the step `row` goes to.
pub(super) fn topics_of(row: &Value) -> impl Iterator<Item = &str> {
    let goes_to = keyed(row).filter(|(word, _)| word.as_str() == row::GOES_TO);
    let held = goes_to.and_then(|(_, body)| body.as_object());
    let named = held.into_iter().flat_map(|held| held.values());
    named.filter_map(Value::as_str)
}

/// Has every step that goes to the topic `from` go to `to`, or nowhere yet.
pub(super) fn retopic(value: &mut Value, from: &str, to: Option<&str>) {
    match value {
        Value::Array(each) => each.iter_mut().for_each(|one| retopic(one, from, to)),
        Value::Object(fields) => {
            let goes = fields.len() == 1;
            for (name, held) in fields.iter_mut() {
                match held {
                    Value::Object(body) if goes && name == row::GOES_TO => {
                        body.retain(|_, named| {
                            if named.as_str() != Some(from) {
                                return true;
                            }
                            if let Some(to) = to {
                                *named = Value::String(to.to_owned());
                            }
                            to.is_some()
                        });
                    }
                    held => retopic(held, from, to),
                }
            }
        }
        _ => {}
    }
}

fn left_empty(value: &mut Value, list: &str) -> bool {
    list_at(value, list).is_some_and(|held| held.is_empty())
}

/// The list at `at` of `value`, made empty where the thing or the step that holds it has none
/// yet.
fn list_at<'v>(value: &'v mut Value, at: &str) -> Option<&'v mut Vec<Value>> {
    if value.pointer(at).is_none() {
        let (within, name) = at.rsplit_once('/')?;
        let held = fields_at(value, within)?;
        held.insert(locate::unescape(name), Value::Array(Vec::new()));
    }
    value.pointer_mut(at)?.as_array_mut()
}

/// The fields at `at` of `value`, made empty where what holds them has none yet: the topics of a
/// thing that had none.
fn fields_at<'v>(value: &'v mut Value, at: &str) -> Option<&'v mut Map<String, Value>> {
    if value.pointer(at).is_none() {
        let (within, name) = at.rsplit_once('/')?;
        let held = value.pointer_mut(within)?.as_object_mut()?;
        held.insert(locate::unescape(name), Value::Object(Map::new()));
    }
    value.pointer_mut(at)?.as_object_mut()
}

/// Moves the place `row` names one on where a row put into `list` at `at` pushed it.
fn shift(row: &mut (String, usize), list: &str, at: usize) {
    if row.0 == list {
        if row.1 >= at {
            row.1 += 1;
        }
        return;
    }
    let Some(rest) = row
        .0
        .strip_prefix(list)
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return;
    };
    let (index, after) = rest.split_once('/').unwrap_or((rest, ""));
    if let Ok(index) = index.parse::<usize>()
        && index >= at
    {
        row.0 = format!("{list}/{}/{after}", index + 1);
    }
}

/// Moves the place `row` names one back where a row taken out of `list` at `at` stood before it.
fn unshift(row: &mut (String, usize), list: &str, at: usize) {
    if row.0 == list {
        if row.1 > at {
            row.1 -= 1;
        }
        return;
    }
    let Some(rest) = row
        .0
        .strip_prefix(list)
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return;
    };
    let (index, after) = rest.split_once('/').unwrap_or((rest, ""));
    if let Ok(index) = index.parse::<usize>()
        && index > at
    {
        row.0 = format!("{list}/{}/{after}", index - 1);
    }
}

/// Where the row a list's menu adds goes, when a row asked for one right after itself.
fn insert_at(ui: &Ui, list: Id) -> Option<usize> {
    ui.data(|data| data.get_temp(list.with("insert at")))
}

pub(super) fn set_insert_at(ui: &Ui, list: Id, at: Option<usize>) {
    let id = list.with("insert at");
    ui.data_mut(|data| match at {
        Some(at) => {
            data.insert_temp(id, at);
        }
        None => {
            data.remove_temp::<usize>(id);
        }
    });
}

/// Whether the step `row`, one of the kinds `rows` describes, says that it lacks something.
fn lacks(cx: &FormCx, rows: &Value, row: &Value, look: &ListLook) -> bool {
    let laid = keyed(row).and_then(|(word, body)| {
        let (said, shape) = (row::step_said(word)?, shape_of(cx.root, rows, word)?);
        Some(row::lay(cx, said, shape, body, look.known))
    });
    laid.is_some_and(|laid| laid.needs.is_some())
}

/// What a row told while it was drawn.
#[derive(Default)]
struct RowDone {
    /// The value pressed, by where it stands under the row.
    asked: Option<String>,
    turned: bool,
    fails: Option<Failing>,
}

/// How wide the icon of a step is, and the mark that folds it.
const ICON: f32 = 22.0;
const FOLD: f32 = 12.0;

fn icon(ui: &mut Ui, glyph: &'static str) {
    let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(ICON), Sense::hover());
    if ui.is_rect_visible(rect) {
        ui.painter()
            .rect_filled(rect, 4.0, ink::wash(ink::HONEY2, 0.55));
        Icon::regular(glyph).paint(ui.painter(), rect.shrink(4.0), ink::INK2);
    }
}

/// Whether the sentence of `pieces` and what stands `aside` of it fit on one line of `ui`.
fn on_one_line(
    ui: &Ui,
    pieces: &[Piece],
    folds: bool,
    aside: &[RichText],
    fails: Option<&Fails>,
) -> bool {
    let gap = ui.spacing().item_spacing.x;
    let wide = |said: RichText| {
        let said = egui::WidgetText::from(said);
        let extends = Some(egui::TextWrapMode::Extend);
        let laid = said.into_galley(ui, extends, f32::INFINITY, egui::TextStyle::Body);
        laid.size().x
    };
    let sentence: f32 = pieces.iter().map(|piece| wide(worded(piece))).sum();
    let aside = aside.iter().cloned().chain(fails.map(fails_said));
    let aside: f32 = aside.map(|said| gap + wide(said)).sum();
    let marks = ICON + gap + if folds { FOLD + gap } else { 0.0 };
    marks + sentence + aside <= ui.available_width()
}

/// A piece of a row in the letters and the ink of what it is.
fn worded(piece: &Piece) -> RichText {
    match piece {
        Piece::Words { text, strong } if *strong => face::bold(text.as_str()),
        Piece::Words { text, .. } => face::body(text.as_str()),
        Piece::Value {
            said, look, strong, ..
        } => match look {
            Look::Formula => face::mono(said.as_str()).color(ink::OCHRE),
            Look::Thing => face::body(said.as_str()).color(ink::AZURE),
            Look::Unset if *strong => face::bold(said.as_str()),
            Look::Unset => face::body(said.as_str()).color(ink::INK3),
            Look::Needed => face::mono(said.as_str()).color(ink::RUBRIC),
            Look::Plain if *strong => face::bold(said.as_str()),
            Look::Plain => face::body(said.as_str()),
        },
    }
}

/// The words of a row, each value of it pressed to change it: the value pressed, by where it
/// stands under the row.
fn sentence(ui: &mut Ui, pieces: &[Piece]) -> Option<String> {
    let mut asked = None;
    for piece in pieces {
        match piece {
            Piece::Words { text, .. } => {
                if !text.is_empty() {
                    ui.add(egui::Label::new(worded(piece)).selectable(false));
                }
            }
            Piece::Value { at, .. } => {
                let value = egui::Label::new(worded(piece))
                    .selectable(false)
                    .sense(Sense::click());
                let pressed = ui.add(value);
                if pressed
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    asked = Some(at.clone());
                }
            }
        }
    }
    asked
}

fn keeps_for_good(word: &str, body: &Value) -> bool {
    let (step, field) = row::KEPT_FOR_GOOD;
    word == step && body.get(field).and_then(Value::as_bool) == Some(true)
}

/// How many steps a row holds in the lists under it.
fn steps_within(body: &Value) -> usize {
    match body {
        Value::Array(rows) => rows
            .iter()
            .map(|row| match keyed(row) {
                Some((_, held)) if !row.as_object().is_some_and(|row| row.len() != 1) => {
                    1 + steps_within(held)
                }
                _ => steps_within(row),
            })
            .sum(),
        Value::Object(fields) => fields
            .values()
            .filter(|held| held.is_array())
            .map(steps_within)
            .sum(),
        _ => 0,
    }
}

/// What a step does when it fails, as its row says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Failing {
    Stops,
    DoesFirst,
    GoesOn,
}

/// The field of a step that says what it does when it fails, with the word that has the list go
/// on, and what it says now.
struct Fails<'a> {
    field: &'a str,
    go_on: Value,
    now: Failing,
}

/// What the row above another is, as far as the other's own words tell of it.
#[derive(Default)]
struct Before {
    word: Option<String>,
    /// Whether the list goes on past it though it failed.
    goes_on: bool,
}

impl Before {
    /// What `row`, of a list whose kinds of row `rows` describes, is to the row after it.
    fn of(root: &Value, rows: &Value, row: &Value) -> Before {
        let Some((word, body)) = keyed(row) else {
            return Before::default();
        };
        let fails = shape_of(root, rows, word)
            .and_then(|shape| fails_of(root, schema::non_null(root, shape), body));
        Before {
            goes_on: fails.is_some_and(|fails| fails.now == Failing::GoesOn),
            word: Some(word.clone()),
        }
    }
}

/// What a row says under one the list goes on past whether it came off or not.
const EITHER_WAY: &str = "runs either way";

fn fails_of<'a>(root: &'a Value, shape: &'a Value, body: &Value) -> Option<Fails<'a>> {
    schema::properties(shape)
        .into_iter()
        .find_map(|(name, field)| {
            let Held::Else(_) = held(root, field) else {
                return None;
            };
            let go_on = goes_on(root, field)?;
            let now = match body.get(name.as_str()) {
                Some(Value::Array(_)) => Failing::DoesFirst,
                Some(held) if *held == go_on => Failing::GoesOn,
                _ => Failing::Stops,
            };
            Some(Fails {
                field: name.as_str(),
                go_on,
                now,
            })
        })
}

fn fails_said(fails: &Fails) -> RichText {
    let now = FAILINGS
        .iter()
        .find(|(failing, ..)| *failing == fails.now)
        .map_or("stop", |(_, said, _)| said.trim_end_matches('…'));
    face::small(format!("if not: {now}")).color(ink::INK2)
}

const FAILINGS: [(Failing, &str, &str); 3] = [
    (
        Failing::Stops,
        "stop",
        "The list ends here. New rows start with this.",
    ),
    (
        Failing::DoesFirst,
        "do this first…",
        "A list of its own runs, then the list ends.",
    ),
    (
        Failing::GoesOn,
        "go on anyway",
        "The next step runs, whether this one came off or not.",
    ),
];

/// The words *if not* of a row with what it does then, pressed for the menu that changes it.
fn fails_menu(ui: &mut Ui, id: Id, fails: &Fails) -> Option<Failing> {
    let button = ui.add(egui::Button::new(fails_said(fails)).frame(false));
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&button)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(forms::ADDS_WIDTH)
        .show(|ui| {
            for (failing, title, about) in FAILINGS {
                if ui::menu::line(ui, title, about, None, failing == fails.now).clicked() {
                    picked = Some(failing).filter(|picked| *picked != fails.now);
                    ui.close();
                }
            }
        });
    picked
}

/// What a list set in under a step is headed by, with the mark that takes it away where it has
/// one: whether that was pressed.
fn list_heading(ui: &mut Ui, heading: &str, fails: bool) -> bool {
    let mut gone = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(face::bold(heading));
        if fails {
            ui.label(face::small_faint("then the list stops"));
        } else {
            let said = format!("Remove {heading} with its steps");
            gone = glyph::button(ui, Mark::Cross, 12.0, ink::INK3, &said)
                .on_hover_text(said)
                .clicked();
        }
    });
    gone
}

/// How wide the box that names a routine is at most, so that what it asks for stands beside it.
const ROUTINE_WIDTH: f32 = 240.0;
/// How wide the box of an expression a routine asks for is at least, where it stands on a line with
/// others.
const LEAST_EXPRESSION: f32 = 240.0;

/// The fields of a row of the routines a thing shares, `field` being the shape of their list:
/// the one that names the routine, and the one this thing fills the routine's inputs in with
/// the shape of what fills one.
pub(super) fn routine_fields<'a>(
    root: &'a Value,
    field: &'a Value,
) -> Option<(&'a String, Option<(&'a str, &'a Value)>)> {
    let SchemaKind::Array(items) = schema::kind(root, schema::non_null(root, field)) else {
        return None;
    };
    let fields = schema::properties(schema::resolve(root, items));
    let (names, _) = fields
        .iter()
        .find(|(_, held)| schema::table_of(held) == Some(RoutineDef::TABLE))?;
    let with = fields.iter().find_map(|(with, held)| {
        match schema::kind(root, schema::non_null(root, held)) {
            SchemaKind::Map(filled) => Some((with.as_str(), filled)),
            _ => None,
        }
    });
    Some((names, with))
}

/// Has the row `used` share `routine` in place of the one it shares, `names` and `with` being its
/// fields: what it is filled in with stays where the new one asks for the same.
pub(super) fn share_instead(
    cx: &FormCx,
    used: &mut Value,
    (names, with): (&str, Option<(&str, &Value)>),
    routine: &str,
) {
    let Some(used) = used.as_object_mut() else {
        return;
    };
    let before = used.get(names).and_then(Value::as_str).unwrap_or_default();
    let before = cx.project.read::<RoutineDef>(before).ok();
    let now = cx.project.read::<RoutineDef>(routine).ok();
    if let Some((with, _)) = with
        && let Some(filled) = used.get_mut(with).and_then(Value::as_object_mut)
    {
        filled.retain(|input, _| {
            let takes = |ask: Option<&Ask>| ask.map(|ask| ask.takes);
            let was = takes(before.as_ref().and_then(|before| before.asks.get(input)));
            was.is_some() && was == takes(now.as_ref().and_then(|now| now.asks.get(input)))
        });
        if filled.is_empty() {
            used.shift_remove(with);
        }
    }
    used.insert(names.to_owned(), Value::String(routine.to_owned()));
}

/// What the `routine` a thing shares at `at` asks for, each under its label with the box this
/// thing fills it in, in the row `used` holds.
pub(super) fn asked(
    ui: &mut Ui,
    cx: &mut FormCx,
    (used, at): (&mut Value, &str),
    routine: &str,
    (with, filled): (&str, &Value),
) -> FormChange {
    let mut changed = FormChange::default();
    let Ok(asks) = cx.project.read::<RoutineDef>(routine) else {
        return changed;
    };
    for (input, ask) in &asks.asks {
        let label = egui::WidgetText::from(face::secondary(ask.label.as_str()));
        let label = label.into_galley(
            ui,
            Some(egui::TextWrapMode::Extend),
            f32::INFINITY,
            egui::TextStyle::Body,
        );
        let least = match ask.takes.table() {
            Some(_) => ROUTINE_WIDTH,
            None => LEAST_EXPRESSION,
        };
        let needs = label.size().x + ui.spacing().item_spacing.x + least;
        let begins_line = ui.cursor().left() <= ui.max_rect().left();
        if !begins_line && ui.available_size_before_wrap().x < needs {
            ui.end_row();
            ui.set_row_height(controls::CONTROL_HEIGHT);
        }
        ui.label(label);
        let input_at = format!("{at}/{}/{}", locate::escape(with), locate::escape(input));
        let mut held = used
            .get(with)
            .and_then(|with| with.get(input.as_str()))
            .cloned()
            .unwrap_or(Value::Null);
        let edited = ui
            .scope(|ui| {
                let width = ui.available_size_before_wrap().x;
                ui.set_max_width(match ask.takes.table() {
                    Some(_) => ROUTINE_WIDTH.min(width),
                    None => width,
                });
                ui.vertical(|ui| {
                    let edited = handed(ui, cx, &ask.takes, filled, &mut held, &input_at);
                    forms::error_line(ui, cx, &input_at);
                    edited
                })
                .inner
            })
            .inner;
        if edited.is_some()
            && let Some(used) = used.as_object_mut()
        {
            let filled = used
                .entry(with.to_owned())
                .or_insert_with(|| Value::Object(Map::new()));
            if let Some(filled) = filled.as_object_mut() {
                if held.is_null() {
                    filled.shift_remove(input.as_str());
                } else {
                    filled.insert(input.clone(), held);
                }
            }
            changed |= FormChange::at(&input_at);
        }
    }
    changed
}

/// The box of what an input that `takes` something is filled with, `filled` being the shape of
/// whatever may fill one.
pub(crate) fn handed(
    ui: &mut Ui,
    cx: &mut FormCx,
    takes: &Takes,
    filled: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    if let Some(table) = takes.table() {
        let mut key = value.as_str().unwrap_or_default().to_owned();
        if !picker::row(ui, cx, table, &mut key, path) {
            return FormChange::default();
        }
        *value = Some(key).filter(|key| !key.is_empty()).into();
        return FormChange::at(path);
    }
    let taken = Some(takes.ty().filled_with());
    match takes.ty() {
        VariableType::Place => {
            let around = std::mem::replace(&mut cx.decided, taken);
            let changed = super::field::any(ui, cx, filled, value, path);
            cx.decided = around;
            changed
        }
        _ => super::field::line(ui, cx, (None, taken), value, path),
    }
}

/// The routines a thing shares, each one row: which, with what this thing fills its inputs
/// with, the way to its page and how many use it. The row `apart` stands elsewhere on the page.
pub(super) fn routines(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    (name, field): (&str, &Value),
    value: &mut Value,
    apart: Option<usize>,
) -> FormChange {
    let Some((names, with)) = routine_fields(cx.root, field) else {
        return FormChange::default();
    };
    let list_at = format!("/{}", locate::escape(name));
    let mut changed = FormChange::default();
    let count = value
        .get(name)
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    let mut told = Vec::new();
    for index in (0..count).filter(|index| apart != Some(*index)) {
        let Some(used) = value.get_mut(name).and_then(|list| list.get_mut(index)) else {
            continue;
        };
        let at = format!("{}{list_at}/{index}", outline.path);
        let mut routine = used
            .get(names.as_str())
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let users = cx.usages.of_content(&routine).len();
        let mut gone = false;
        let mut marks = RowMarks::default();
        let drawn = ui.horizontal_wrapped(|ui| {
            let names_at = format!("{at}/{}", locate::escape(names));
            let picked = ui
                .scope(|ui| {
                    ui.set_max_width(ROUTINE_WIDTH.min(ui.available_width()));
                    picker::row(ui, cx, RoutineDef::TABLE, &mut routine, &names_at)
                })
                .inner;
            if picked {
                share_instead(cx, used, (names.as_str(), with), &routine);
                changed |= FormChange::at(&names_at);
            }
            if let Some(with) = with {
                changed |= asked(ui, cx, (&mut *used, &at), &routine, with);
            }
            ui.label(face::small_faint(format!("Used by {users}")));
            let remove = controls::remove(ui, "Take the routine off");
            marks.remove = Some(remove.rect);
            gone = remove.clicked();
        });
        cx.drawn(ui, &at, drawn.response.rect);
        told.push(ShownListRow {
            pointer: at.clone(),
            said: forms::name_of_thing(cx.project, &routine),
            rect: drawn.response.rect.intersect(ui.clip_rect()),
            open: None,
            marked: false,
            marks,
            step: None,
        });
        if gone {
            outline.acts.push(Act::Remove {
                list: list_at.clone(),
                at: index,
            });
        }
    }
    let mut added = String::new();
    let add_at = format!(
        "{}{list_at}/{count}/{}",
        outline.path,
        locate::escape(names)
    );
    ui.horizontal_wrapped(|ui| {
        ui.label(face::secondary("Shares a routine"));
        let naming = ui.scope(|ui| {
            ui.set_max_width(ROUTINE_WIDTH.min(ui.available_width()));
            picker::row(ui, cx, RoutineDef::TABLE, &mut added, &add_at)
        });
        let picked = naming.inner;
        if shown::probed(ui.ctx()) {
            outline.told.push(ShownList {
                pointer: format!("{}{list_at}", outline.path),
                heading: "Shares a routine".to_owned(),
                rows: std::mem::take(&mut told),
                add: Some(naming.response.rect.intersect(ui.clip_rect())),
            });
        }
        if picked && !added.is_empty() {
            let mut used = Map::new();
            used.insert((*names).clone(), Value::String(added.clone()));
            outline.acts.push(Act::Insert {
                list: list_at.clone(),
                at: count,
                row: Value::Object(used),
            });
        }
    });
    changed
}

/// One grey line of what the thing's steps may lead to, as the game worked it out.
pub(super) fn may_do(ui: &mut Ui, cx: &FormCx) {
    let (Some(content), Some(table), Some(key)) = (&cx.content, &cx.row_table, &cx.row_key) else {
        return;
    };
    let Some(owner) = crate::views::steps::run::owner_row(content, table, key, "") else {
        return;
    };
    let may = content.built::<Scripts>().may_do(owner.row);
    let named = |path: &str| forms::name_of_thing(cx.project, path);
    let mut said: Vec<String> = Vec::new();
    for reach in &may.reaches {
        let does = if let Some((verb, item)) = item_reach(reach) {
            let verb = match verb {
                ItemVerb::Takes => "takes",
                ItemVerb::Gives => "gives",
                ItemVerb::Drops => "drops",
            };
            format!("{verb} {}", named(item.path(content)))
        } else if let Some((verb, quest)) = quest_reach(reach) {
            let verb = match verb {
                QuestVerb::Offers | QuestVerb::Accepts => "gives",
                QuestVerb::TurnsIn => "takes back",
                QuestVerb::Fails => "fails",
                QuestVerb::Completes => "counts a task of",
                QuestVerb::Decides => "decides",
            };
            format!("{verb} {}", named(quest.path(content)))
        } else if let Some(OpensShop(shop)) = reach.downcast_ref() {
            format!("opens {}", named(shop.path(content)))
        } else if let Some(Applies(status)) = reach.downcast_ref() {
            format!("gives {}", named(status.path(content)))
        } else {
            continue;
        };
        if !said.contains(&does) {
            said.push(does);
        }
    }
    // The game leaves out a step that still lacks something, with all that stands under it.
    let laid = cx.project.laid_json(key);
    let mut steps = Vec::new();
    laid.iter()
        .for_each(|laid| super::kinds::steps_in(laid, &mut steps));
    for (word, body) in steps {
        let verb = match word {
            row::OFFERS => "gives",
            row::HANDS_IN => "takes back",
            _ => continue,
        };
        let held = body.as_object().into_iter().flat_map(Map::values);
        let mut held = held.filter_map(Value::as_str);
        let quest = held.find(|held| table_of(held) == Some(QuestDef::TABLE));
        let does = quest.map(|quest| format!("{verb} {}", named(quest)));
        said.extend(does.filter(|does| !said.contains(does)));
    }
    if !said.is_empty() {
        ui.label(face::small_faint(words::capitalised(&said.join(", "))));
    }
}
