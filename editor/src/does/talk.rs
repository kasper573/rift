//! A talk, typed: a line and Enter says it, `>` begins an answer, `#` goes to a topic and `/`
//! finds a step. A line is one text, its tags written in it as they are read.

use std::ops::Range;

use engine::core::content::{ContentFile, locate};
use engine::core::script::RoutineDef;
use engine::core::text::{TextFx, TextInk, TextMotion, TextVoice};
use engine::core::units::Millis;
use engine::systems::dialogue::text::ScriptText;
use engine::systems::input::map::InputAction;
use engine::systems::messages::tags::TextRun;
use serde_json::{Map, Value};
use strum::VariantArray;
use ui::controls::{self, KeyHint};
use ui::egui::{self, Id, Rect, TextEdit, Ui};
use ui::face::{self, Face};
use ui::going_on::{GoingOn, Way, WayListed, Ways, caret_in};
use ui::keys::KeyCap;
use ui::{ink, input, list_row, words};

use super::menu::{self, Opens};
use super::outline::{self, Act, Outline};
use super::row::{self, Said};
use crate::forms::{self, FormChange, FormCx};
use crate::landing::ComesInSight;
use crate::schema::{self, SchemaKind};
use crate::shown::{self, ShownTalkLine};

/// A stretch of a line.
#[derive(Clone, Debug, PartialEq)]
pub enum LinePart {
    Words {
        text: String,
        fx: Vec<TextFx>,
    },
    /// The key bound to an action, drawn as its cap.
    Key(InputAction),
    /// A value said as text, by its name.
    Named {
        name: String,
        fx: Vec<TextFx>,
    },
}

/// A line as it is said: words in their styles, key caps and values, in order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line(pub Vec<LinePart>);

const SLOW: &str = "slow";
const PAUSE: &str = "pause";
const KEY: &str = "key";

impl Line {
    /// The line a file writes as `source`.
    pub fn read(source: &str) -> Result<Line, String> {
        let parts = ScriptText::try_from(source)?
            .runs()
            .into_iter()
            .map(|run| match run {
                TextRun::Words { text, fx } => LinePart::Words { text, fx },
                TextRun::Key(action) => LinePart::Key(action),
                TextRun::Filled { source, fx } => LinePart::Named {
                    name: source.trim_matches(['{', '}']).to_owned(),
                    fx,
                },
            });
        Ok(Line(parts.collect()))
    }

    /// The line as it is typed: a tag that reads is a tag, `{name}` a value, and everything else
    /// the words it says, a lone `{` or `<` among them.
    pub fn typed(text: &str) -> Line {
        Line::of(&cells(text))
    }

    fn of(cells: &[Cell]) -> Line {
        let mut parts: Vec<LinePart> = Vec::new();
        for cell in cells {
            match &cell.is {
                CellIs::Letter(letter) => match parts.last_mut() {
                    Some(LinePart::Words { text, fx }) if *fx == cell.fx => text.push(*letter),
                    _ => parts.push(LinePart::Words {
                        text: letter.to_string(),
                        fx: cell.fx.clone(),
                    }),
                },
                CellIs::Named(name) => parts.push(LinePart::Named {
                    name: name.clone(),
                    fx: cell.fx.clone(),
                }),
                CellIs::Key(action) => parts.push(LinePart::Key(*action)),
                CellIs::Pause(seconds) => {
                    let pause = TextFx::PauseAfter(Millis(seconds * 1000.0));
                    match parts.last_mut() {
                        Some(LinePart::Words { fx, .. } | LinePart::Named { fx, .. })
                            if !fx.iter().any(|worn| same_sort(worn, &pause)) =>
                        {
                            fx.push(pause);
                        }
                        _ => parts.push(LinePart::Words {
                            text: String::new(),
                            fx: vec![pause],
                        }),
                    }
                }
            }
        }
        Line(parts)
    }

    /// The line as its box shows it, to be typed over.
    pub fn shown(&self) -> String {
        self.written(false)
    }

    /// The line as a file writes it.
    pub fn source(&self) -> String {
        self.written(true)
    }

    fn written(&self, quoted: bool) -> String {
        let mut out = String::new();
        for part in &self.0 {
            let (inner, fx): (String, &[TextFx]) = match part {
                LinePart::Words { text, fx } if quoted => (quote(text), fx),
                LinePart::Words { text, fx } => (text.clone(), fx),
                LinePart::Key(action) => {
                    let action = <&'static str>::from(*action);
                    (format!("<{KEY}>{action}</{KEY}>"), &[])
                }
                LinePart::Named { name, fx } => (format!("{{{name}}}"), fx),
            };
            let mut pause = None;
            let mut tags = Vec::new();
            for worn in fx {
                match worn {
                    TextFx::Ink(ink) => tags.push(<&'static str>::from(*ink)),
                    TextFx::Voice(voice) => tags.push(<&'static str>::from(*voice)),
                    TextFx::Motion(motion) => tags.push(<&'static str>::from(*motion)),
                    TextFx::Slow => tags.push(SLOW),
                    TextFx::PauseAfter(Millis(millis)) => pause = Some(millis / 1000.0),
                }
            }
            for tag in &tags {
                out.push_str(&format!("<{tag}>"));
            }
            out.push_str(&inner);
            for tag in tags.iter().rev() {
                out.push_str(&format!("</{tag}>"));
            }
            if let Some(seconds) = pause {
                out.push_str(&format!("<{PAUSE}>{seconds}</{PAUSE}>"));
            }
        }
        out
    }
}

/// What words wear one of at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, VariantArray)]
enum Worn {
    Ink,
    Voice,
    Motion,
}

impl Worn {
    fn of(fx: &TextFx) -> Option<Worn> {
        match fx {
            TextFx::Ink(_) => Some(Worn::Ink),
            TextFx::Voice(_) | TextFx::Slow => Some(Worn::Voice),
            TextFx::Motion(_) => Some(Worn::Motion),
            TextFx::PauseAfter(_) => None,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Worn::Ink => "Ink",
            Worn::Voice => "Voice",
            Worn::Motion => "Motion",
        }
    }

    /// The styles to choose from, each with its tag.
    fn choices(self) -> Vec<(TextFx, &'static str)> {
        match self {
            Worn::Ink => (TextInk::VARIANTS.iter())
                .map(|ink| (TextFx::Ink(*ink), ink.into()))
                .collect(),
            Worn::Voice => (TextVoice::VARIANTS.iter())
                .map(|voice| (TextFx::Voice(*voice), voice.into()))
                .chain([(TextFx::Slow, SLOW)])
                .collect(),
            Worn::Motion => (TextMotion::VARIANTS.iter())
                .map(|motion| (TextFx::Motion(*motion), motion.into()))
                .collect(),
        }
    }

    /// Which of these the styles `fx` hold.
    fn among(self, fx: &[TextFx]) -> Option<TextFx> {
        fx.iter().copied().find(|fx| Worn::of(fx) == Some(self))
    }
}

/// The style the tag `name` gives the words in it.
fn style(name: &str) -> Option<TextFx> {
    let mut known = Worn::VARIANTS.iter().flat_map(|worn| worn.choices());
    known.find(|(_, tag)| *tag == name).map(|(fx, _)| fx)
}

/// What a line holds at one place of its box: a letter, or something typed in several that is one
/// thing, with the styles it wears and the characters it is typed in.
#[derive(Clone, Debug)]
struct Cell {
    is: CellIs,
    fx: Vec<TextFx>,
    at: Range<usize>,
}

#[derive(Clone, Debug)]
enum CellIs {
    Letter(char),
    Named(String),
    Key(InputAction),
    /// A pause of so many seconds.
    Pause(f32),
}

impl Cell {
    fn is_mark(&self) -> bool {
        !matches!(self.is, CellIs::Letter(_))
    }

    fn wears(&self) -> bool {
        matches!(self.is, CellIs::Letter(_) | CellIs::Named(_))
    }
}

/// What `text`, a line as its box shows it, holds, in its order.
fn cells(text: &str) -> Vec<Cell> {
    let mut cells = Vec::new();
    let mut from = 0;
    walk(text, &mut Vec::new(), &mut |stretch, typed, within| {
        let at = from..from + stretch.chars().count();
        from = at.end;
        let is = match typed {
            Typed::Tag => return,
            Typed::Words => {
                cells.extend(stretch.chars().zip(at).map(|(letter, at)| Cell {
                    is: CellIs::Letter(letter),
                    fx: within.to_vec(),
                    at: at..at + 1,
                }));
                return;
            }
            Typed::Named => CellIs::Named(stretch[1..stretch.len() - 1].to_owned()),
            Typed::Key(action) => CellIs::Key(action),
            Typed::Pause(seconds) => CellIs::Pause(seconds),
        };
        let fx = within.to_vec();
        cells.push(Cell { is, fx, at });
    });
    cells
}

fn same_sort(a: &TextFx, b: &TextFx) -> bool {
    std::mem::discriminant(a) == std::mem::discriminant(b)
}

/// What a stretch of a line is, as it is typed.
enum Typed {
    Words,
    /// The word that opens or closes a style.
    Tag,
    /// A value, by its name between braces.
    Named,
    Key(InputAction),
    /// A pause of so many seconds.
    Pause(f32),
}

/// Reads `text` as typed, telling `see` of every stretch of it in turn with what it is and the
/// styles the words `within` it wear.
fn walk<'t>(
    text: &'t str,
    within: &mut Vec<TextFx>,
    see: &mut dyn FnMut(&'t str, Typed, &[TextFx]),
) {
    let mut rest = text;
    while let Some(at) = rest.find(['<', '{']) {
        if at > 0 {
            see(&rest[..at], Typed::Words, within);
        }
        let from = &rest[at..];
        if let Some(after) = from.strip_prefix('{')
            && let Some(end) = after.find('}')
            && is_name(&after[..end])
        {
            see(&from[..end + 2], Typed::Named, within);
            rest = &after[end + 1..];
            continue;
        }
        let tag = from.strip_prefix('<').and_then(|after| {
            let (name, inside) = after.split_once('>')?;
            let close = format!("</{name}>");
            let end = inside.find(&close)?;
            Some((name, &inside[..end], &inside[end + close.len()..]))
        });
        let whole = |after: &str| &from[..from.len() - after.len()];
        match tag {
            Some((PAUSE, seconds, after))
                if seconds
                    .trim()
                    .parse::<f32>()
                    .is_ok_and(|s| s.is_finite() && s > 0.0) =>
            {
                let seconds: f32 = seconds.trim().parse().unwrap_or_default();
                see(whole(after), Typed::Pause(seconds), within);
                rest = after;
            }
            Some((KEY, action, after))
                if let Some(action) = InputAction::VARIANTS
                    .iter()
                    .find(|known| <&'static str>::from(**known) == action.trim()) =>
            {
                see(whole(after), Typed::Key(*action), within);
                rest = after;
            }
            Some((name, inside, after))
                if let Some(fx) = style(name)
                    && !within.iter().any(|worn| same_sort(worn, &fx)) =>
            {
                let opens = name.len() + 2;
                see(&from[..opens], Typed::Tag, within);
                within.push(fx);
                within.sort_by_key(sort_of);
                walk(inside, within, see);
                within.retain(|worn| !same_sort(worn, &fx));
                see(&whole(after)[opens + inside.len()..], Typed::Tag, within);
                rest = after;
            }
            _ => {
                see(&from[..1], Typed::Words, within);
                rest = &from[1..];
            }
        }
    }
    if !rest.is_empty() {
        see(rest, Typed::Words, within);
    }
}

/// The line `text` lettered for its box: its words as players see them, in their inks and
/// voices, and the tags that give them those out of sight until the box is `typed_in`.
fn lettered(text: &str, wrap: f32, typed_in: bool) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap;
    let size = face::TextRole::Body.size();
    let mark = egui::TextFormat::simple(Face::Mono.id(size * 0.75), ink::INK3);
    let hidden = egui::TextFormat::simple(Face::Mono.id(1.0), egui::Color32::TRANSPARENT);
    walk(text, &mut Vec::new(), &mut |stretch, typed, within| {
        let format = match typed {
            Typed::Words => worn(within, size),
            Typed::Named => egui::TextFormat {
                font_id: Face::Mono.id(size * 0.9),
                ..worn(within, size)
            },
            Typed::Tag if !typed_in => hidden.clone(),
            Typed::Tag => mark.clone(),
            // What stands between the tags is all of it that shows: the key, or how long the
            // pause is.
            Typed::Key(_) | Typed::Pause(_) => {
                let opens = stretch.find('>').map_or(0, |end| end + 1);
                let closes = stretch.rfind('<').unwrap_or(stretch.len());
                let shown = egui::TextFormat {
                    background: ink::gold_wash(0.35),
                    ..mark.clone()
                };
                job.append(&stretch[..opens], 0.0, hidden.clone());
                job.append(&stretch[opens..closes], 0.0, shown);
                job.append(&stretch[closes..], 0.0, hidden.clone());
                return;
            }
        };
        job.append(stretch, 0.0, format);
    });
    job
}

/// How words wearing the styles `fx` are lettered in a box, at the plain `size`.
fn worn(fx: &[TextFx], size: f32) -> egui::TextFormat {
    let mut format = egui::TextFormat::simple(Face::Book.id(size), ink::INK);
    for worn in fx {
        match worn {
            TextFx::Ink(ink) => format.color = ink.prose().on(ink::Ground::Paper),
            TextFx::Voice(TextVoice::Whisper) => format.font_id = Face::BookItalic.id(size * 0.9),
            TextFx::Voice(TextVoice::Shout) => format.font_id = Face::BookBold.id(size * 1.15),
            // What moves in the game stands still in a box: a line under it says it moves.
            TextFx::Motion(_) => format.underline = egui::Stroke::new(1.0, ink::INK3),
            TextFx::Slow => format.extra_letter_spacing = 2.0,
            TextFx::PauseAfter(_) => {}
        }
    }
    format
}

fn sort_of(fx: &TextFx) -> u8 {
    match fx {
        TextFx::Ink(_) => 0,
        TextFx::Voice(_) => 1,
        TextFx::Motion(_) => 2,
        TextFx::Slow => 3,
        TextFx::PauseAfter(_) => 4,
    }
}

fn is_name(name: &str) -> bool {
    let mut letters = name.chars();
    letters
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && letters.all(|letter| letter.is_alphanumeric() || letter == '_')
}

/// `text` as a file writes words that are said as they are: every stretch a reader would take
/// for a tag or a value stands between apostrophes, and an apostrophe that would begin such a
/// stretch is doubled.
fn quote(text: &str) -> String {
    let special = |c: char| matches!(c, '{' | '}' | '<' | '>');
    let mut out = String::new();
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        if special(letter) {
            out.push('\'');
            out.push(letter);
            while let Some(next) = letters.peek().copied() {
                if special(next) {
                    out.push(next);
                } else if next == '\'' {
                    out.push_str("''");
                } else {
                    break;
                }
                letters.next();
            }
            out.push('\'');
        } else if letter == '\'' && letters.peek().is_none_or(|next| special(*next)) {
            out.push_str("''");
        } else {
            out.push(letter);
        }
    }
    out
}

/// Whether the rows under a row of the step `of` are typed as a talk.
pub(super) fn is_typed(of: &str) -> bool {
    of == row::ANSWERS
}

fn typing_id(list: Id) -> Id {
    list.with("typed line")
}

/// Gives the box that ends the list `list` the keyboard, and has the page come to it: the line
/// typed before pushes it on.
pub(super) fn begin_typing(ui: &Ui, list: Id) {
    let id = typing_id(list);
    ui.memory_mut(|memory| memory.request_focus(id));
    ui.data_mut(|data| data.insert_temp(sight_id(id), ComesInSight::default()));
}

/// Where the [`ComesInSight`] of the box `id` is kept while the page comes to it.
fn sight_id(id: Id) -> Id {
    id.with("comes in sight")
}

/// Has the page come to the box `id`, drawn in `rect` with its hints, where it was just begun.
fn bring_begun(ui: &Ui, id: Id, rect: Rect) {
    let id = sight_id(id);
    let Some(mut sight) = ui.data(|data| data.get_temp::<ComesInSight>(id)) else {
        return;
    };
    sight.drawn(ui, rect);
    ui.data_mut(|data| {
        if sight.arrived() {
            data.remove::<ComesInSight>(id);
        } else {
            data.insert_temp(id, sight);
        }
    });
}

/// The first field of `shape` that holds words to say.
fn words_field<'a>(root: &'a Value, shape: &'a Value) -> Option<&'a String> {
    schema::properties(schema::non_null(root, shape))
        .into_iter()
        .find(|(_, field)| schema::is_words(schema::non_null(root, field)))
        .map(|(name, _)| name)
}

fn one_key(word: &str, body: Value) -> Value {
    let mut row = Map::new();
    row.insert(word.to_owned(), body);
    Value::Object(row)
}

/// The step `word` as a new row holds it, its words being `said`.
fn saying(root: &Value, rows: &Value, word: &str, said: &str) -> Option<Value> {
    let shape = super::shape_of(root, rows, word)?;
    let mut body: Value = serde_json::from_str(row::step_said(word)?.starts).ok()?;
    let field = words_field(root, shape)?;
    body.as_object_mut()?
        .insert(field.clone(), Value::String(Line::typed(said).source()));
    Some(one_key(word, body))
}

/// The box that ends a list typed as a talk: the row to add to it once a line is typed, and where
/// the box stands. What is typed for another list, an answer under the answers above, is added
/// there.
pub(super) fn adder(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    rows: &Value,
    (list, after): (&str, usize),
) -> (Rect, Option<Value>) {
    let root = cx.root;
    let list_id = Id::new(("does list", outline.key, outline.path, list));
    let id = typing_id(list_id);
    let draft_id = id.with("draft");
    let mut typed = ui::draft::draft_of(ui, draft_id).unwrap_or_default();
    let mut added = None;
    let top = ui.cursor().min;
    let shown = ui
        .horizontal(|ui| {
            ui.label(ui::glyph::Mark::Plus.text(13.0).color(ui::ink::INK3));
            let going_on = GoingOn::begin(ui, id);
            let edit = input::unframed(TextEdit::singleline(&mut typed))
                .id(id)
                .lock_focus(going_on.holds_keys())
                .hint_text(face::small_faint("Type a line"));
            let shown = ui.add(edit);
            let ways = ways_on(ui, id, &typed, &values_named(cx, &typed));
            going_on.end(ui, &shown, &mut typed, &ways);
            shown
        })
        .inner;
    let rect = shown.rect;
    let menu_id = list_id.with("menu");
    if shown.has_focus() && typed == "/" {
        typed.clear();
        egui::Popup::open_id(ui.ctx(), menu_id);
    }
    let told = format!("{}{list}", outline.path);
    let under = (&shown, menu_id, Opens::Asked);
    let picked = menu::steps(cx, under, outline.owner, rows, (&told, after));
    if picked.is_some() {
        added = picked;
    }
    let entered = shown.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
    if entered && !typed.trim().is_empty() {
        let line = typed.trim().to_owned();
        typed.clear();
        outline::set_insert_at(ui, list_id, None);
        outline.typing = Some(list.to_owned());
        if let Some(answer) = line.strip_prefix('>') {
            added = answered(root, rows, outline, (list, after), answer.trim());
        } else if let Some(topic) = line.strip_prefix('#') {
            added = going_to(root, rows, outline, topic.trim());
        } else {
            added = saying(root, rows, row::SAYS, &line);
        }
    }
    if shown.has_focus() {
        let caps = [">", "#", "{", "/"].map(KeyCap::text);
        let does = ["an answer", "go to a topic", "a name or a key", "a step"];
        let hints: Vec<KeyHint> = caps
            .iter()
            .zip(does)
            .map(|(keys, does)| KeyHint { keys, does })
            .collect();
        controls::hint_line(ui, &hints, None);
        let end = egui::pos2(rect.right(), ui.cursor().top());
        bring_begun(ui, id, Rect::from_min_max(top, end));
    }
    ui::draft::set_draft(ui, draft_id, &typed);
    (rect, added)
}

/// A value a line can say, and where it comes from.
type NamedValue = (String, &'static str);

/// The values a line of the page `cx` draws can say, once a brace in `typed` asks for one.
fn values_named(cx: &FormCx, typed: &str) -> Vec<NamedValue> {
    if !typed.contains('{') {
        return Vec::new();
    }
    let here = super::names_here(cx, "");
    let names = here.as_names(None);
    let kept = names.kept.into_iter().flatten();
    let kept = kept.map(|kept| (kept.name, "a value kept by a step"));
    let asked = names.inputs.into_iter();
    kept.chain(asked.map(|input| (input.name, "what was asked for")))
        .collect()
}

/// What a brace begun at the caret of the box `id`, which holds `typed`, can put into the line:
/// the values `named` where it is said, and the actions whose key a player is shown.
fn ways_on(ui: &Ui, id: Id, typed: &str, named: &[NamedValue]) -> Ways {
    let caret = caret_in(ui, id, typed);
    let before = &typed[..caret];
    let begun = before
        .rfind('{')
        .map(|at| (at, before[at + 1..].to_lowercase()));
    let Some((at, begun)) = begun.filter(|(_, begun)| begun.is_empty() || is_name(begun)) else {
        return Ways::default();
    };
    let values = named.iter().map(|(name, means)| Way {
        means: (*means).to_owned(),
        types: format!("{{{name}}}"),
        listed: WayListed::Words(name.clone()),
    });
    let keys = InputAction::VARIANTS.iter().map(|action| {
        let word = <&'static str>::from(*action);
        Way {
            listed: WayListed::Words(word.to_owned()),
            means: "the key a player has for it".to_owned(),
            types: format!("<{KEY}>{word}</{KEY}>"),
        }
    });
    let mut ways: Vec<Way> = Vec::new();
    for way in values.chain(keys) {
        let named = |other: &Way| other.types == way.types;
        if way.text().to_lowercase().starts_with(&begun) && !ways.iter().any(named) {
            ways.push(way);
        }
    }
    Ways {
        stretch: at..caret,
        heading: String::new(),
        ways,
    }
}

/// Has the next line typed in the list `list` be an answer to the one at `index`.
pub(super) fn begin_answer(ui: &Ui, outline: &mut Outline, list: &str, index: usize) {
    let list_id = outline.list_id(list);
    outline::set_insert_at(ui, list_id, Some(index + 1));
    let id = typing_id(list_id);
    ui::draft::set_draft(ui, id.with("draft"), BEGINS_ANSWER);
    input::caret_to_end(ui.ctx(), id, BEGINS_ANSWER);
    outline.typing = Some(list.to_owned());
}

/// What an answer is begun with as it is typed.
const BEGINS_ANSWER: &str = "> ";

/// An answer typed under the list: a row of the answers that end the list, or the first of new
/// ones.
fn answered(
    root: &Value,
    rows: &Value,
    outline: &mut Outline,
    (list, after): (&str, usize),
    label: &str,
) -> Option<Value> {
    let shape = super::shape_of(root, rows, row::ANSWERS)?;
    let SchemaKind::Array(items) = schema::kind(root, schema::non_null(root, shape)) else {
        return None;
    };
    let field = words_field(root, schema::resolve(root, items))?;
    let mut answer: Value = serde_json::from_str(row::branch_said(row::ANSWERS)?.starts).ok()?;
    answer
        .as_object_mut()?
        .insert(field.clone(), Value::String(Line::typed(label).source()));
    let answers = [after.checked_sub(1), Some(after)].into_iter().flatten();
    let answers = answers.map(|at| format!("{list}/{at}/{}", locate::escape(row::ANSWERS)));
    let mut there = answers.filter_map(|answers| Some((outline.rows_in(&answers)?, answers)));
    if let Some((count, answers)) = there.next() {
        outline.acts.push(Act::Insert {
            list: answers,
            at: count,
            row: answer,
        });
        return None;
    }
    Some(one_key(row::ANSWERS, Value::Array(vec![answer])))
}

/// The step that goes to the topic `topic`. Where the thing has none of the name the topic comes
/// to stand on the page, and its lines are typed next.
fn going_to(root: &Value, rows: &Value, outline: &mut Outline, topic: &str) -> Option<Value> {
    let shape = super::shape_of(root, rows, row::GOES_TO)?;
    let fields = schema::non_null(root, shape);
    let field = schema::required(fields)
        .first()
        .map(|name| (*name).to_owned())?;
    let mut body = Map::new();
    body.insert(field, Value::String(topic.to_owned()));
    if !outline.topic_names.iter().any(|name| name == topic) {
        begin_topic(outline, topic);
    }
    Some(one_key(row::GOES_TO, Value::Object(body)))
}

/// Has the topic `topic` stand on the page of a thing that keeps topics, with the keyboard in the
/// box its lines are typed in: its file holds it once it has a step.
fn begin_topic(outline: &mut Outline, topic: &str) {
    let Some(topics) = &outline.topics else {
        return;
    };
    outline.typing = Some(topic_at(topics, topic));
    outline.waiting_topics.push(topic.to_owned());
    outline.topic_names.push(topic.to_owned());
}

/// Where the topic `topic` stands in a thing that keeps its topics in the field `topics`.
pub(super) fn topic_at(topics: &str, topic: &str) -> String {
    format!("/{}/{}", locate::escape(topics), locate::escape(topic))
}

/// What of a row at hand was drawn here, and whether it changed.
#[derive(Default)]
pub(super) struct OwnFields {
    pub changed: FormChange,
    pub drawn: Vec<String>,
}

/// The values of the row at hand that are edited as a talk's: its words as one line with its
/// tags, the topic it goes to and the list of a routine it runs, each picked from those there are.
pub(super) fn fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    outline: &mut Outline,
    (word, _said): (&str, &Said),
    shape: &Value,
    body: &mut Value,
    body_at: &str,
) -> OwnFields {
    let root = cx.root;
    let mut own = OwnFields::default();
    let fields = schema::non_null(root, shape);
    for (name, field) in schema::properties(fields) {
        let at = format!("{}{body_at}/{}", outline.path, locate::escape(name));
        let held_shape = schema::non_null(root, field);
        let is_words = schema::is_words(held_shape);
        if word == row::RUNS.0 && name == row::RUNS.2 {
            own.drawn.push(name.clone());
            continue;
        }
        if word == row::RUNS.0 && name == row::RUNS.1 {
            own.drawn.push(name.clone());
            if let Some((routine, topic)) = run_of(ui, cx, &at, body)
                && let Some(held_by) = body.as_object_mut()
            {
                held_by.insert(row::RUNS.1.to_owned(), Value::String(routine));
                held_by.insert(row::RUNS.2.to_owned(), Value::String(topic));
                own.changed |= FormChange::at(&at);
            }
            continue;
        }
        let topic_of = (word == row::GOES_TO && schema::required(fields).contains(&name.as_str()))
            .then(|| outline.topic_names.clone());
        if !is_words && topic_of.is_none() {
            continue;
        }
        own.drawn.push(name.clone());
        let Some(held_by) = body.as_object_mut() else {
            continue;
        };
        ui.horizontal_top(|ui| {
            let mut label = forms::label_column(ui, cx.room);
            label.label(face::secondary(schema::title(name)));
            ui.vertical(|ui| {
                let edited = match &topic_of {
                    Some(topics) => topic(ui, &at, topics, held_by.get(name.as_str())),
                    None => {
                        let source = held_by.get(name.as_str()).and_then(Value::as_str);
                        line(ui, cx, outline.key, &at, source.unwrap_or_default())
                    }
                };
                if let Some(edited) = edited {
                    held_by.insert(name.clone(), Value::String(edited));
                    own.changed |= FormChange::at(&at);
                }
            });
        });
    }
    own
}

/// The list of a routine a step runs, picked among the routines that have topics, each topic
/// under its routine: the routine and the topic picked.
fn run_of(ui: &mut Ui, cx: &FormCx, at: &str, body: &Value) -> Option<(String, String)> {
    let (_, routine_field, topic_field) = row::RUNS;
    let held = |field: &str| body.get(field).and_then(Value::as_str).unwrap_or_default();
    let (routine, topic) = (held(routine_field), held(topic_field));
    let said = if routine.is_empty() {
        "Choose a routine's topic".to_owned()
    } else {
        format!(
            "{}: {topic}",
            forms::name_in(cx.project, RoutineDef::TABLE, routine)
        )
    };
    let mut picked = None;
    ui.horizontal(|ui| {
        let mut label = forms::label_column(ui, cx.room);
        label.label(face::secondary("Runs"));
        let button = controls::dropdown(ui, face::body(said));
        egui::Popup::from_toggle_button_response(&button)
            .id(Id::new(("run of", at)))
            .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
            .show(|ui| {
                let mut any = false;
                for path in cx.project.names_of(RoutineDef::TABLE) {
                    let Ok(read) = cx.project.read::<RoutineDef>(&path) else {
                        continue;
                    };
                    if read.topics.is_empty() {
                        continue;
                    }
                    any = true;
                    ui.label(face::bold(forms::name_in(
                        cx.project,
                        RoutineDef::TABLE,
                        &path,
                    )));
                    for named in read.topics.keys() {
                        let on = path == routine && named == topic;
                        if ui
                            .selectable_label(on, face::body(named.as_str()))
                            .clicked()
                            && !on
                        {
                            picked = Some((path.clone(), named.clone()));
                        }
                    }
                }
                if !any {
                    ui.label(face::small_faint("No routine of this game has a topic yet"));
                }
            });
    });
    picked
}

/// The topics `topics` to pick one of: the one picked.
fn topic(ui: &mut Ui, at: &str, topics: &[String], held: Option<&Value>) -> Option<String> {
    let now = held.and_then(Value::as_str).unwrap_or_default();
    let said = if now.is_empty() {
        "Choose a topic"
    } else {
        now
    };
    let button = controls::dropdown(ui, face::body(said));
    let mut picked = None;
    egui::Popup::from_toggle_button_response(&button)
        .id(Id::new(("topic", at)))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            if topics.is_empty() {
                ui.label(face::small_faint(
                    "There is no topic yet: # in a talk makes one",
                ));
            }
            for topic in topics {
                if ui
                    .selectable_label(topic == now, face::body(topic.as_str()))
                    .clicked()
                {
                    picked = Some(topic.clone()).filter(|topic| topic != now);
                }
            }
        });
    picked
}

/// The line written as `source`, typed as one text with its tags: what it is written as once it
/// was typed over, styled or paused.
pub(crate) fn line(
    ui: &mut Ui,
    cx: &mut FormCx,
    key: &str,
    at: &str,
    source: &str,
) -> Option<String> {
    let read = Line::read(source);
    let shown = match &read {
        Ok(line) => line.shown(),
        Err(_) => source.to_owned(),
    };
    let id = Id::new(("line", key, at));
    let box_id = id.with("box");
    let asked = outline::asked_for(ui, key, at);
    let now = |ui: &Ui| ui::draft::draft_of(ui, id).unwrap_or_else(|| shown.clone());
    let text = now(ui);
    let styled = styles(ui, box_id, &text);
    let named = values_named(cx, &text);
    let typed_in = ui.memory(|memory| memory.has_focus(box_id)) && !just_pressed(ui, box_id);
    let mut pauses = Vec::new();
    let mut layouter = |ui: &Ui, text: &dyn egui::TextBuffer, wrap: f32| {
        let job = lettered(text.as_str(), wrap, typed_in);
        ui.fonts_mut(|fonts| fonts.layout_job(job))
    };
    let typed = forms::boxed(ui, cx, id, &shown, at, |ui, draft| {
        if typed_in {
            take_mark(ui, box_id, draft);
        }
        let going_on = GoingOn::begin(ui, box_id);
        let shown = TextEdit::multiline(draft)
            .id(box_id)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .lock_focus(going_on.holds_keys())
            .layouter(&mut layouter)
            .show(ui);
        let at_letter = |at: usize| {
            let letter = shown.galley.pos_from_cursor(egui::text::CCursor::new(at));
            letter.translate(shown.galley_pos.to_vec2())
        };
        pauses = (cells(draft).iter())
            .filter(|cell| matches!(cell.is, CellIs::Pause(_)))
            .map(|cell| at_letter(cell.at.start).union(at_letter(cell.at.end)))
            .collect();
        let response = shown.response.response;
        if response.gained_focus() && ui.input(|input| input.pointer.any_down()) {
            ui.data_mut(|data| data.insert_temp(pressed_id(box_id), f64::INFINITY));
        }
        if asked {
            response.request_focus();
        }
        let ways = ways_on(ui, box_id, draft, &named);
        going_on.end(ui, &response, draft, &ways);
        if response.has_focus() {
            keep_marked(ui, box_id);
        }
        response
    });
    if let Err(wrong) = &read {
        ui::field::refusal(ui, wrong);
    }
    let text = now(ui);
    let paused = match styled {
        None => pause_at_hand(ui, cx, (id, at), &text),
        Some(_) => None,
    };
    if shown::probed(ui.ctx()) {
        shown::talk_line(
            ui.ctx(),
            ShownTalkLine {
                pointer: at.to_owned(),
                text,
                pauses,
            },
        );
    }
    let written = Line::typed(&styled.or(paused).or(typed)?).source();
    cx.state.accept(at);
    (written != source).then_some(written)
}

/// Whether the press that gave the box `id` the keys may go on: until a second one would no longer
/// be of the same click, what is shown under the pointer must stay where it was pressed.
fn just_pressed(ui: &Ui, id: Id) -> bool {
    let pressed = pressed_id(id);
    let Some(until) = ui.data(|data| data.get_temp::<f64>(pressed)) else {
        return false;
    };
    let now = ui.input(|input| input.time);
    if ui.input(|input| input.pointer.any_released()) {
        let again = ui
            .ctx()
            .options(|options| options.input_options.max_double_click_delay);
        ui.data_mut(|data| data.insert_temp(pressed, now + again));
        ui.ctx().request_repaint_after_secs(again as f32);
        return true;
    }
    if now <= until {
        return true;
    }
    ui.data_mut(|data| data.remove::<f64>(pressed));
    false
}

fn pressed_id(id: Id) -> Id {
    id.with("pressed")
}

/// The characters marked in the box `id`, or where its caret stands, as it had the keys last: a
/// text box forgets what is marked in it once the keys leave for the boxes that style it.
fn marked_in(ui: &Ui, id: Id) -> Option<Range<usize>> {
    ui.data(|data| data.get_temp(id.with("marked")))
}

fn keep_marked(ui: &Ui, id: Id) {
    let state = TextEdit::load_state(ui.ctx(), id);
    if let Some(range) = state.and_then(|state| state.cursor.char_range()) {
        let (a, b) = (range.primary.index.0, range.secondary.index.0);
        ui.data_mut(|data| data.insert_temp(id.with("marked"), a.min(b)..a.max(b)));
    }
}

fn mark_in(ui: &Ui, id: Id, marked: Range<usize>) {
    let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
    let ends = [marked.start, marked.end].map(egui::text::CCursor::new);
    let range = egui::text::CCursorRange::two(ends[0], ends[1]);
    state.cursor.set_char_range(Some(range));
    state.store(ui.ctx(), id);
    ui.data_mut(|data| data.insert_temp(id.with("marked"), marked));
}

/// The style of each sort that the words marked in the box `id` wear, all of `text` where none are
/// marked, each to be changed or taken off, and what puts a pause at the caret: the line once one
/// of them did.
fn styles(ui: &mut Ui, id: Id, text: &str) -> Option<String> {
    let mut held = cells(text);
    let marked = marked_in(ui, id).filter(|marked| !marked.is_empty());
    let is_marked = |cell: &Cell| {
        let within =
            |marked: &Range<usize>| cell.at.start < marked.end && marked.start < cell.at.end;
        cell.wears() && marked.as_ref().is_none_or(within)
    };
    let places: Vec<usize> = (0..held.len()).filter(|at| is_marked(&held[*at])).collect();
    let mut picked = None;
    let mut pauses = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for sort in Worn::VARIANTS.iter().copied() {
            let mut worn = places.iter().map(|at| sort.among(&held[*at].fx));
            let first = worn.next().flatten();
            let all = first.filter(|_| worn.all(|other| other == first));
            if let Some(to) = style_box(ui, id, sort, all) {
                picked = Some((sort, to));
            }
        }
        pauses = controls::button(ui, "Pause").clicked();
    });
    if let Some((sort, to)) = picked {
        for at in &places {
            let fx = &mut held[*at].fx;
            fx.retain(|worn| Worn::of(worn) != Some(sort));
            fx.extend(to);
            fx.sort_by_key(sort_of);
        }
        let text = Line::of(&held).shown();
        if let (Some(_), Some(first), Some(last)) = (marked, places.first(), places.last()) {
            let now = cells(&text);
            mark_in(ui, id, now[*first].at.start..now[*last].at.end);
        }
        return Some(text);
    }
    if pauses {
        let caret = marked_in(ui, id).map_or(usize::MAX, |marked| marked.end);
        let at = held.iter().position(|cell| caret < cell.at.end);
        let at = at.unwrap_or(held.len());
        held.insert(
            at,
            Cell {
                is: CellIs::Pause(PAUSES_FOR),
                fx: Vec::new(),
                at: 0..0,
            },
        );
        let text = Line::of(&held).shown();
        to_mark(ui, id, &text, at);
        ui.data_mut(|data| data.insert_temp(pause_asked_id(id), true));
        return Some(text);
    }
    None
}

/// How long a pause is until its length is typed, in seconds.
const PAUSES_FOR: f32 = 0.5;

fn pause_asked_id(id: Id) -> Id {
    id.with("pause asked")
}

/// Puts the caret of the box `id` into the mark at `place` of what `text` holds.
fn to_mark(ui: &Ui, id: Id, text: &str, place: usize) {
    if let Some(mark) = cells(text).get(place) {
        let within = mark.at.start + 1;
        mark_in(ui, id, within..within);
    }
}

/// The box of the styles of one sort, showing `worn`: what is worn once one was picked, none where
/// that was the one worn already.
fn style_box(ui: &mut Ui, id: Id, sort: Worn, worn: Option<TextFx>) -> Option<Option<TextFx>> {
    let choices = sort.choices();
    let named = |tag: &str| words::capitalised(tag);
    let shown = choices.iter().find(|(fx, _)| Some(*fx) == worn);
    let shown = match shown {
        Some((_, tag)) => face::body(named(tag)),
        None => face::small_faint("none"),
    };
    ui.label(face::small_faint(sort.title()));
    let mut picked = None;
    controls::combo(id.with(sort.title()))
        .named(sort.title())
        .width(STYLE)
        .truncate()
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (fx, tag) in &choices {
                let on = Some(*fx) == worn;
                let color = match fx {
                    TextFx::Ink(of) => of.prose().on(ink::Ground::Paper),
                    _ => ink::INK,
                };
                let title = face::body(named(tag)).color(color);
                if ui.selectable_label(on, title).clicked() {
                    picked = Some((!on).then_some(*fx));
                }
            }
        });
    picked
}

const STYLE: f32 = 96.0;

/// Takes the mark beside the caret of the box `id` out of `draft` whole, where the key that
/// takes a character off would break it.
fn take_mark(ui: &Ui, id: Id, draft: &mut String) {
    let Some(caret) = marked_in(ui, id).filter(Range::is_empty).map(|at| at.start) else {
        return;
    };
    let held = cells(draft);
    let mut marks = held.iter().filter(|cell| cell.is_mark());
    let taken = marks.find(|mark| {
        let after = (mark.at.start..mark.at.end).contains(&caret);
        let before = (mark.at.start + 1..=mark.at.end).contains(&caret);
        let pressed = |key| ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, key));
        after && pressed(egui::Key::Delete) || before && pressed(egui::Key::Backspace)
    });
    let Some(mark) = taken.map(|mark| mark.at.clone()) else {
        return;
    };
    let kept = draft.chars().enumerate();
    let kept = kept.filter(|(at, _)| !mark.contains(at)).map(|(_, c)| c);
    *draft = kept.collect();
    mark_in(ui, id, mark.start..mark.start);
}

/// The length of the pause the caret stands in, typed over, and what takes the pause off: the
/// line once one of them did.
fn pause_at_hand(
    ui: &mut Ui,
    cx: &mut FormCx,
    (id, path): (Id, &str),
    text: &str,
) -> Option<String> {
    let box_id = id.with("box");
    let caret = marked_in(ui, box_id).filter(Range::is_empty)?.start;
    let mut held = cells(text);
    let within = |mark: &Cell| mark.at.start < caret && caret < mark.at.end;
    let place = held.iter().position(within)?;
    let CellIs::Pause(seconds) = held[place].is else {
        return None;
    };
    let path = format!("{path}/pause");
    let asked = ui
        .data_mut(|data| data.remove_temp::<bool>(pause_asked_id(box_id)))
        .is_some();
    let mut gone = false;
    let mut typed = None;
    ui.horizontal(|ui| {
        ui.label(face::small_faint("Pause"));
        ui.scope(|ui| {
            ui.set_max_width(STYLE);
            let length = words::figure(seconds);
            typed = forms::boxed(ui, cx, id.with("pause"), &length, &path, |ui, draft| {
                let response = input::InputField::new(draft).unit("s").show(ui);
                if asked {
                    response.request_focus();
                }
                response
            });
        });
        gone = controls::remove(ui, "Remove the pause").clicked();
    });
    forms::error_line(ui, cx, &path);
    if gone {
        let at = held.remove(place).at.start;
        mark_in(ui, box_id, at..at);
        return Some(Line::of(&held).shown());
    }
    let typed = typed?;
    match typed.trim().parse::<f32>() {
        Ok(seconds) if seconds.is_finite() && seconds > 0.0 => {
            cx.state.accept(&path);
            held[place].is = CellIs::Pause(seconds);
            let text = Line::of(&held).shown();
            to_mark(ui, box_id, &text, place);
            Some(text)
        }
        _ => {
            let reason = "must be seconds, more than none".to_owned();
            cx.state.refuse(&path, typed, reason);
            None
        }
    }
}

/// The button that adds a topic to the thing, named apart from those it has.
pub(super) fn add_topic(ui: &mut Ui, outline: &mut Outline) {
    if !list_row::adder(ui, true, "Topic").clicked() {
        return;
    }
    let has = |name: &str| outline.topic_names.iter().any(|held| held == name);
    let name = (1..)
        .map(|count| match count {
            1 => "topic".to_owned(),
            count => format!("topic {count}"),
        })
        .find(|name| !has(name))
        .unwrap_or_default();
    begin_topic(outline, &name);
}

/// The name of the topic `topic`, typed over to call it something else: what it was typed as,
/// refused while another topic has the name.
pub(super) fn rename_topic(ui: &mut Ui, outline: &Outline, topic: &str) -> Option<String> {
    let id = Id::new(("topic name", outline.key, outline.path, topic));
    let mut renamed = None;
    ui.horizontal(|ui| {
        ui.label(face::secondary("Name"));
        ui.scope(|ui| {
            ui.set_max_width(220.0);
            renamed = ui::draft::drafted(ui, id, topic, |ui, draft| {
                input::InputField::new(draft).show(ui)
            });
        });
    });
    let renamed = renamed.map(|name| name.trim().to_owned())?;
    if renamed.is_empty() || outline.topic_names.contains(&renamed) {
        ui::field::refusal(ui, "Another topic has this name already");
        return None;
    }
    Some(renamed)
}
