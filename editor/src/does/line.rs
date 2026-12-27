//! A line someone says, typed as one text, its tags written in it as they are read.

use std::ops::Range;

use engine::core::content::ThingRef;
use engine::core::content::text::REF;
use engine::core::text::{TextFx, TextInk, TextMotion, TextVoice};
use engine::core::units::Millis;
use engine::systems::dialogue::text::ScriptText;
use engine::systems::input::map::InputAction;
use engine::systems::messages::tags::TextRun;
use strum::VariantArray;
use ui::egui::{self, Id, TextEdit, Ui};
use ui::face::{self, Face};
use ui::glyph::Mark;
use ui::going_on::{GoingOn, Way, WayListed, Ways, caret_in};
use ui::{controls, ink, input, list_row, theme, words};

use crate::forms::{self, FormCx};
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
    /// A thing of the game, by its own name.
    Thing {
        thing: ThingRef,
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
                TextRun::Thing { thing, fx } => LinePart::Thing { thing, fx },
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
                CellIs::Thing(thing) => parts.push(LinePart::Thing {
                    thing: thing.clone(),
                    fx: cell.fx.clone(),
                }),
                CellIs::Key(action) => parts.push(LinePart::Key(*action)),
                CellIs::Pause(seconds) => {
                    let pause = TextFx::PauseAfter(Millis(seconds * 1000.0));
                    match parts.last_mut() {
                        Some(
                            LinePart::Words { fx, .. }
                            | LinePart::Named { fx, .. }
                            | LinePart::Thing { fx, .. },
                        ) if !fx.iter().any(|worn| same_sort(worn, &pause)) => {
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
                LinePart::Thing { thing, fx } => (thing.written(), fx),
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
    Thing(ThingRef),
    Key(InputAction),
    /// A pause of so many seconds.
    Pause(f32),
}

impl Cell {
    fn is_mark(&self) -> bool {
        !matches!(self.is, CellIs::Letter(_))
    }

    fn wears(&self) -> bool {
        matches!(
            self.is,
            CellIs::Letter(_) | CellIs::Named(_) | CellIs::Thing(_)
        )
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
            Typed::Thing(thing) => CellIs::Thing(thing),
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
    /// A thing of the game, by a reference to it.
    Thing(ThingRef),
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
            Some((REF, named, after)) if let Ok(thing) = ThingRef::read(named) => {
                see(whole(after), Typed::Thing(thing), within);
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
            // What stands between the tags is all of it that shows: the thing, the key, or how long
            // the pause is.
            Typed::Thing(_) | Typed::Key(_) | Typed::Pause(_) => {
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

/// The values a line at `at` of the page `cx` draws can say, once a brace in `typed` asks for one.
fn values_named(cx: &mut FormCx, at: &str, typed: &str) -> Vec<String> {
    if !typed.contains('{') {
        return Vec::new();
    }
    let values = super::names_here(cx, at).values.into_iter().flatten();
    values.map(|value| value.name).collect()
}

/// What a brace begun at the caret of the box `id`, which holds `typed`, can put into the line:
/// the values `named` where it is said, and the actions whose key a player is shown.
fn ways_on(ui: &Ui, id: Id, typed: &str, named: &[String]) -> Ways {
    let caret = caret_in(ui, id, typed);
    let before = &typed[..caret];
    let begun = before
        .rfind('{')
        .map(|at| (at, before[at + 1..].to_lowercase()));
    let Some((at, begun)) = begun.filter(|(_, begun)| begun.is_empty() || is_name(begun)) else {
        return Ways::default();
    };
    let values = named.iter().map(|name| Way {
        means: String::new(),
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
    let now = |ui: &Ui| ui::draft::draft_of(ui, id).unwrap_or_else(|| shown.clone());
    let text = now(ui);
    let styled = tools(ui, cx, (id, at), &text);
    let named = values_named(cx, at, &text);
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
        let edit = TextEdit::multiline(draft)
            .id(box_id)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .lock_focus(going_on.holds_keys())
            .layouter(&mut layouter);
        let shown = input::ringed(ui, |ui| edit.show(ui), |shown| &shown.response.response);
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
    forms::error_line(ui, cx, &pause_path(at));
    if shown::probed(ui.ctx()) {
        shown::talk_line(
            ui.ctx(),
            ShownTalkLine {
                pointer: at.to_owned(),
                text: now(ui),
                pauses,
            },
        );
    }
    let written = Line::typed(&styled.or(typed)?).source();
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

/// What stands over the box of the line `id` at `path`: how the words marked in it look and sound,
/// and at the other end the pause where its caret stands. The line once one of them changed it.
fn tools(ui: &mut Ui, cx: &mut FormCx, (id, path): (Id, &str), text: &str) -> Option<String> {
    let box_id = id.with("box");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let styled = styles(ui, box_id, text);
        if ui.available_size_before_wrap().x < PAUSE_ROOM {
            ui.end_row();
        }
        let left = ui.available_size_before_wrap().x;
        ui.add_space((left - PAUSE_ROOM).max(0.0));
        let room = egui::vec2(PAUSE_ROOM, controls::CONTROL_HEIGHT);
        let at_end = egui::Layout::right_to_left(egui::Align::Center);
        let paused = ui.allocate_ui_with_layout(room, at_end, |ui| {
            ui.set_min_width(PAUSE_ROOM);
            match pause_at(ui, box_id, text) {
                Some(place) => pause_at_hand(ui, cx, (id, path), text, place),
                None => pause_adder(ui, box_id, text),
            }
        });
        styled.or(paused.inner)
    })
    .inner
}

/// The room of the pause at the caret, whether one stands there or may be put there.
const PAUSE_ROOM: f32 = 116.0;

/// The style of each sort that the words marked in the box `id` wear, all of `text` where none are
/// marked, each to be changed or taken off: the line once one of them was.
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
    for sort in Worn::VARIANTS.iter().copied() {
        let mut worn = places.iter().map(|at| sort.among(&held[*at].fx));
        let first = worn.next().flatten();
        let all = first.filter(|_| worn.all(|other| other == first));
        if let Some(to) = style_box(ui, id, sort, all) {
            picked = Some((sort, to));
        }
    }
    let (sort, to) = picked?;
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
    Some(text)
}

/// What puts a pause where the caret of the box `id` stands, or at the end of `text` before it has
/// stood in it: the line once it did.
fn pause_adder(ui: &mut Ui, id: Id, text: &str) -> Option<String> {
    let adder = list_row::adder(ui, true, "Pause").on_hover_text("Pause where the caret stands");
    if !adder.clicked() {
        return None;
    }
    let mut held = cells(text);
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
    Some(text)
}

/// How wide the box of a pause's length is.
const LENGTH: f32 = 60.0;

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

/// The box of the styles of one sort, showing `worn`, or the sort where none is: what is worn once
/// one was picked, none where that was the one worn already.
fn style_box(ui: &mut Ui, id: Id, sort: Worn, worn: Option<TextFx>) -> Option<Option<TextFx>> {
    let choices = sort.choices();
    let named = |tag: &str| words::capitalised(tag);
    let styled = |(fx, tag): &(TextFx, &str)| {
        let color = match fx {
            TextFx::Ink(of) => of.prose().on(ink::Ground::Paper),
            _ => ink::INK,
        };
        face::body(named(tag)).color(color)
    };
    let shown = choices.iter().find(|(fx, _)| Some(*fx) == worn);
    let shown = shown.map_or_else(|| theme::muted(sort.title()), styled);
    let names = choices.iter().map(|(_, tag)| named(tag));
    let mut picked = None;
    controls::combo(id.with(sort.title()))
        .named(sort.title())
        .width(0.0)
        .fitting(names.chain([sort.title().to_owned()]))
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for choice @ (fx, _) in &choices {
                let on = Some(*fx) == worn;
                let title = styled(choice);
                if ui.selectable_label(on, title).clicked() {
                    picked = Some((!on).then_some(*fx));
                }
            }
        })
        .response
        .on_hover_text(sort.title());
    picked
}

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

/// Which of what `text` holds is the pause that the caret of the box `id` stands in.
fn pause_at(ui: &Ui, id: Id, text: &str) -> Option<usize> {
    let caret = marked_in(ui, id).filter(Range::is_empty)?.start;
    let within = |mark: &Cell| mark.at.start < caret && caret < mark.at.end;
    let is_pause = |cell: &Cell| matches!(cell.is, CellIs::Pause(_)) && within(cell);
    cells(text).iter().position(is_pause)
}

fn pause_path(path: &str) -> String {
    format!("{path}/pause")
}

/// The length of the pause at `place` of `text`, typed over, and what takes the pause off: the
/// line once one of them did.
fn pause_at_hand(
    ui: &mut Ui,
    cx: &mut FormCx,
    (id, path): (Id, &str),
    text: &str,
    place: usize,
) -> Option<String> {
    let box_id = id.with("box");
    let mut held = cells(text);
    let CellIs::Pause(seconds) = held[place].is else {
        return None;
    };
    let path = pause_path(path);
    let asked = ui
        .data_mut(|data| data.remove_temp::<bool>(pause_asked_id(box_id)))
        .is_some();
    // What takes the whole line off stands right past the end of this row.
    ui.add_space(12.0);
    let gone = controls::remove(ui, "Remove the pause").clicked();
    let length = words::figure(seconds);
    let typed = forms::boxed(ui, cx, id.with("pause"), &length, &path, |ui, draft| {
        let field = input::InputField::new(draft).unit("s").width(LENGTH);
        let response = field.show(ui);
        if asked {
            response.request_focus();
        }
        response
    });
    ui.label(Mark::Pause.text(13.0).color(theme::MUTED))
        .on_hover_text("How long it pauses here");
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
