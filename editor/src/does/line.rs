//! A line someone says, typed as players will read it: its words in their styles, its keys, its
//! pauses and the values it names as marks among them.

use std::sync::LazyLock;

use engine::core::content::ThingRef;
use engine::core::text::{TextFx, TextVoice};
use engine::core::units::Millis;
use engine::systems::dialogue::text::LineTakes;
use engine::systems::input::map::InputAction;
use engine::systems::messages::tags::{self, TextRun};
use strum::VariantArray;
use ui::egui::{self, Area, Id, KeyboardShortcut, Margin, Order, Rect, Response, Ui, Vec2};
use ui::face::Face;
use ui::glyph::Mark;
use ui::going_on::{Way, WayListed};
use ui::styled_text::{
    FieldKey, MarkOffer, MarkOffers, StyleKind, StyledCell, StyledCellIs, StyledField,
    StyledFieldShown, StyledMarkShown, StyledWords, TextStyles,
};
use ui::{controls, draft, field, float, ink, input, menu, sheet, theme, words};

use crate::forms::{self, FormCx};
use crate::keymap::EditorKey;
use crate::mentions;
use crate::project::Project;
use crate::shown::{self, ShownTalkLine};

/// What stands in a line for something other than letters.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum LineMark {
    /// The key bound to an action.
    Key(InputAction),
    /// What is filled in as the line is said, as it is written between its braces: a name, and in a
    /// message how it is said.
    Filled(String),
    /// A thing of the game, by its own name.
    Thing(ThingRef),
    /// A pause of so many seconds.
    Pause(f32),
}

type LineWords = StyledWords<TextFx, LineMark>;

/// What a line can wear and hold.
#[derive(Clone, Copy)]
pub(crate) struct LineHolds {
    kinds: LineKinds,
    pub keys: bool,
    pub pauses: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineKinds {
    All,
    /// A motion, round the whole line.
    OneMotion,
    None,
}

impl LineHolds {
    /// Words alone, said as they stand.
    pub const PLAIN: LineHolds = LineHolds {
        kinds: LineKinds::None,
        keys: false,
        pauses: false,
    };

    /// What a field that `takes` so much holds.
    pub fn of(takes: Option<LineTakes>) -> LineHolds {
        LineHolds {
            kinds: match takes {
                None | Some(LineTakes::Styles) => LineKinds::All,
                Some(LineTakes::OneMotion) => LineKinds::OneMotion,
                Some(LineTakes::NoStyle) => LineKinds::None,
            },
            // A key wears no style, and what moves as one can't hold what doesn't.
            keys: takes != Some(LineTakes::OneMotion),
            pauses: takes.is_none(),
        }
    }
}

static KINDS: LazyLock<[StyleKind<TextFx>; 3]> = LazyLock::new(|| {
    let kind = |title, holds: fn(&TextFx) -> bool| StyleKind {
        title,
        styles: (tags::styles().into_iter())
            .filter(|(_, style)| holds(style))
            .map(|(name, style)| (style, words::capitalised(name)))
            .collect(),
    };
    [
        kind("Ink", |fx| matches!(fx, TextFx::Ink(_))),
        kind("Voice", |fx| matches!(fx, TextFx::Voice(_) | TextFx::Slow)),
        kind("Motion", |fx| matches!(fx, TextFx::Motion(_))),
    ]
});

/// What a line can wear and hold, as a box of the project's shows it.
struct LineStyles<'a> {
    holds: LineHolds,
    project: &'a Project,
}

impl TextStyles for LineStyles<'_> {
    type Style = TextFx;
    type Mark = LineMark;

    fn kinds(&self) -> &[StyleKind<TextFx>] {
        match self.holds.kinds {
            LineKinds::All => &KINDS[..],
            LineKinds::OneMotion => &KINDS[2..],
            LineKinds::None => &[],
        }
    }

    fn wears_as_one(&self) -> bool {
        self.holds.kinds == LineKinds::OneMotion
    }

    fn lettered(&self, worn: &[TextFx], plain: egui::TextFormat) -> egui::TextFormat {
        let size = plain.font_id.size;
        let mut format = plain;
        for worn in worn {
            match worn {
                TextFx::Ink(ink) => format.color = ink.prose().on(ink::Ground::Paper),
                TextFx::Voice(TextVoice::Whisper) => {
                    format.font_id = Face::BookItalic.id(size * 0.9);
                }
                TextFx::Voice(TextVoice::Shout) => format.font_id = Face::BookBold.id(size * 1.15),
                // What moves in the game stands still in a box: a line under it says it moves.
                TextFx::Motion(_) => format.underline = egui::Stroke::new(1.0, ink::INK3),
                TextFx::Slow => format.extra_letter_spacing = 2.0,
                TextFx::PauseAfter(_) => {}
            }
        }
        format
    }

    fn mark_says(&self, mark: &LineMark) -> String {
        match mark {
            LineMark::Key(action) => <&'static str>::from(*action).to_owned(),
            // How a message says what is filled in can run on over a paragraph.
            LineMark::Filled(source) => words::clip(source, MARK_SAYS),
            LineMark::Thing(thing) => mentions::read_as(self.project, thing),
            LineMark::Pause(seconds) => words::figure(*seconds),
        }
    }

    fn mark_wears(&self, mark: &LineMark) -> bool {
        matches!(mark, LineMark::Filled(_) | LineMark::Thing(_))
    }
}

const MARK_SAYS: usize = 28;

/// The words a file writes as `source`.
fn read(source: &str) -> Result<LineWords, String> {
    let mut words = LineWords::default();
    for run in tags::runs(source)? {
        let is_pause = |fx: &&TextFx| matches!(fx, TextFx::PauseAfter(_));
        let worn: Vec<TextFx> = run
            .fx()
            .iter()
            .filter(|fx| !is_pause(fx))
            .copied()
            .collect();
        let pause = run.fx().iter().find(is_pause).copied();
        match run {
            TextRun::Words { text, .. } => words.push_words(&text, &worn),
            TextRun::Key(action) => words.push_mark(LineMark::Key(action), &worn),
            TextRun::Thing { thing, .. } => words.push_mark(LineMark::Thing(thing), &worn),
            TextRun::Filled { source, .. } => {
                let within = source.strip_prefix('{').and_then(|at| at.strip_suffix('}'));
                let within = within.unwrap_or(&source).to_owned();
                words.push_mark(LineMark::Filled(within), &worn);
            }
        }
        if let Some(TextFx::PauseAfter(Millis(millis))) = pause {
            words.push_mark(LineMark::Pause(millis / 1000.0), &[]);
        }
    }
    Ok(words)
}

/// How a file writes `words`.
fn source_of(words: &LineWords) -> String {
    let mut runs: Vec<TextRun> = Vec::new();
    for cell in &words.0 {
        let fx = cell.worn.clone();
        match &cell.is {
            StyledCellIs::Letter(letter) => match runs.last_mut() {
                Some(TextRun::Words { text, fx: worn }) if *worn == fx => text.push(*letter),
                _ => runs.push(TextRun::Words {
                    text: letter.to_string(),
                    fx,
                }),
            },
            StyledCellIs::Mark(LineMark::Key(action)) => runs.push(TextRun::Key(*action)),
            StyledCellIs::Mark(LineMark::Filled(source)) => runs.push(TextRun::Filled {
                source: format!("{{{source}}}"),
                fx,
            }),
            StyledCellIs::Mark(LineMark::Thing(thing)) => runs.push(TextRun::Thing {
                thing: thing.clone(),
                fx,
            }),
            StyledCellIs::Mark(LineMark::Pause(seconds)) => runs.push(TextRun::Words {
                text: String::new(),
                fx: vec![TextFx::PauseAfter(Millis(seconds * 1000.0))],
            }),
        }
    }
    tags::written(&runs)
}

/// The box a line is typed in, at `at` of the page.
pub(crate) struct LineBox<'a> {
    pub at: &'a str,
    pub look: LineLook,
    pub holds: LineHolds,
    pub names: LineNames<'a>,
    /// The keys that are the caller's while it is typed in.
    pub keys: &'a [FieldKey],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LineLook {
    /// A box of its own, as every field has.
    Field,
    /// The same, for what is said out loud.
    Said,
    /// Words on a row that has other things after them.
    OnRow,
}

/// What can be filled in as a line is said.
#[derive(Clone, Copy)]
pub(crate) enum LineNames<'a> {
    /// The values that can be read by a name where it stands.
    Here,
    /// These, each with how it is written, which can be written otherwise.
    Given(&'a [(&'static str, String)]),
}

pub(crate) struct LineShown {
    /// What the line is written as now, once that is to be kept.
    pub written: Option<String>,
    /// What it is written as while it is typed.
    pub typed: String,
    /// The key of the caller's that was pressed.
    pub pressed: Option<KeyboardShortcut>,
    pub response: Response,
    /// Whether words are marked that a style can be given.
    pub marked: bool,
    /// Whether what can go on with what was typed is listed, which has the keys.
    pub offering: bool,
}

/// The line written as `source` in a box of its own at `at`, which `takes` no more than that says:
/// what it is written as once it changed.
pub(crate) fn line(
    ui: &mut Ui,
    cx: &mut FormCx,
    at: &str,
    source: &str,
    takes: Option<LineTakes>,
) -> Option<String> {
    let line = LineBox {
        at,
        look: LineLook::Field,
        holds: LineHolds::of(takes),
        names: LineNames::Here,
        keys: &[],
    };
    line.show(ui, cx, source).written
}

/// The box of the line at `at` of the page `cx` draws, by which the keyboard is given to it.
pub(crate) fn box_id(cx: &FormCx, at: &str) -> Id {
    line_id(cx, at).with("box")
}

/// The line at `at` with `filled`, as it is written between braces, put in where the caret was last.
pub(crate) fn filled_in(
    ui: &Ui,
    cx: &FormCx,
    (at, source): (&str, &str),
    filled: &str,
) -> Option<String> {
    let mut words = read(source).ok()?;
    let caret = input::caret(ui.ctx(), box_id(cx, at)).unwrap_or(usize::MAX);
    let mark = StyledCell {
        is: StyledCellIs::Mark(LineMark::Filled(filled.to_owned())),
        worn: Vec::new(),
    };
    words.0.insert(caret.min(words.0.len()), mark);
    Some(source_of(&words))
}

/// The words of the line written as `source`, as they read where no style shows.
pub(crate) fn plainly(project: &Project, source: &str) -> String {
    let Ok(words) = read(source) else {
        return source.to_owned();
    };
    let styles = LineStyles {
        holds: LineHolds::PLAIN,
        project,
    };
    let cells = words.0.iter();
    let said = cells.map(|cell| match &cell.is {
        StyledCellIs::Letter(letter) => letter.to_string(),
        StyledCellIs::Mark(LineMark::Pause(_)) => String::new(),
        StyledCellIs::Mark(mark) => styles.mark_says(mark),
    });
    said.collect()
}

fn line_id(cx: &FormCx, at: &str) -> Id {
    Id::new(("line", &cx.row_key, at))
}

impl LineBox<'_> {
    pub fn show(self, ui: &mut Ui, cx: &mut FormCx, source: &str) -> LineShown {
        let at = self.at;
        let (id, box_id) = (line_id(cx, at), box_id(cx, at));
        let hint = cx.said_while_empty().unwrap_or_default();
        let has_keys = ui.memory(|memory| memory.has_focus(box_id));
        let named = if has_keys { self.named(cx) } else { Vec::new() };
        let project = cx.project;
        let offers = |before: &str| {
            let offered = offered(project, before, self.holds, &named);
            let fills = match offered.offers.first() {
                Some(offer) => matches!(offer.mark, LineMark::Filled(_)),
                None => true,
            };
            match self.names {
                LineNames::Given(_) if before.ends_with('}') && fills => written_out(before),
                _ => offered,
            }
        };
        let styles = LineStyles {
            holds: self.holds,
            project,
        };
        let mut told: Option<(StyledFieldShown, LineWords)> = None;
        let mut wrong = None;
        let mut now = String::new();
        let typed = forms::boxed(ui, cx, id, source, at, |ui, draft| {
            // What doesn't read shows as it is written, to be mended by hand.
            let held = read(draft).unwrap_or_else(|reason| {
                wrong = Some(reason);
                let mut words = LineWords::default();
                words.push_words(draft, &[]);
                words
            });
            let mut words = held.clone();
            let field = StyledField {
                id: box_id,
                styles: &styles,
                hint: &hint,
                quoted: self.look == LineLook::Said,
                hugs: self.look == LineLook::OnRow,
                keys: self.keys,
                offers: &offers,
            };
            let mut shown = None;
            let show = |ui: &mut Ui| {
                let made = field.show(ui, &mut words);
                let response = made.response.clone();
                shown = Some(made);
                response
            };
            let response = match self.look {
                LineLook::OnRow => show(ui),
                LineLook::Field | LineLook::Said => input::boxed(ui, None, show),
            };
            if words != held {
                *draft = source_of(&words);
            }
            now.clone_from(draft);
            told = shown.map(|shown| (shown, words));
            response
        });
        if let Some(wrong) = &wrong {
            field::refusal(ui, wrong);
        }
        let (shown, words) = told.expect("a box is drawn by what draws it");
        self.tell(ui, source, &shown, &words);
        let marked = self.mark_at_hand(ui, cx, id, &shown, &words);
        let styled = shown.styled.then(|| source_of(&words));
        let written = marked.or(styled).or(typed);
        if let Some(written) = &written {
            cx.state.accept(at);
            if shown.response.has_focus() {
                draft::set_draft(ui, id, written);
            }
            now.clone_from(written);
        }
        LineShown {
            written: written.filter(|written| written != source),
            typed: now,
            pressed: shown.pressed,
            marked: shown.marked,
            offering: shown.offering,
            response: shown.response,
        }
    }

    /// What can be filled in, each by its name and as it is written.
    fn named(&self, cx: &FormCx) -> Vec<(String, String)> {
        match self.names {
            LineNames::Here => {
                let values = super::names_here(cx, self.at).values;
                let values = values.into_iter().flatten();
                values
                    .map(|value| (value.name.clone(), value.name))
                    .collect()
            }
            LineNames::Given(given) => {
                let given = given.iter();
                given
                    .map(|(name, written)| ((*name).to_owned(), written.clone()))
                    .collect()
            }
        }
    }

    fn tell(&self, ui: &Ui, source: &str, shown: &StyledFieldShown, words: &LineWords) {
        if !shown::probed(ui.ctx()) {
            return;
        }
        let is_pause = |mark: &&StyledMarkShown| {
            let cell = words.0.get(mark.place).map(|cell| &cell.is);
            matches!(cell, Some(StyledCellIs::Mark(LineMark::Pause(_))))
        };
        let pauses = shown.marks.iter().filter(is_pause).map(|mark| mark.rect);
        let text = if shown.response.has_focus() {
            source_of(words)
        } else {
            source.to_owned()
        };
        shown::talk_line(
            ui.ctx(),
            ShownTalkLine {
                pointer: self.at.to_owned(),
                text,
                pauses: pauses.collect(),
            },
        );
    }

    /// Whether what `mark` says is changed beside it.
    fn opens(&self, mark: &LineMark) -> bool {
        match mark {
            LineMark::Pause(_) | LineMark::Thing(_) => true,
            LineMark::Filled(_) => matches!(self.names, LineNames::Given(_)),
            LineMark::Key(_) => false,
        }
    }

    /// What the mark that was pressed in the line says, typed over beside it, and what takes the
    /// mark off: how the line is written once one of them did.
    fn mark_at_hand(
        &self,
        ui: &mut Ui,
        cx: &mut FormCx,
        id: Id,
        shown: &StyledFieldShown,
        words: &LineWords,
    ) -> Option<String> {
        let open_id = id.with("mark open");
        let mut open: Option<MarkOpen> = ui.data(|data| data.get_temp(open_id));
        if shown.response.clicked()
            && let Some(place) = shown.picked
            && let Some(mark) = shown.marks.iter().find(|mark| mark.place == place)
        {
            open = Some(MarkOpen {
                place,
                rect: mark.rect,
                fresh: true,
            });
        } else if shown.response.has_focus() && !shown.response.gained_focus() {
            open = None;
        }
        let held = open.and_then(|open| match &words.0.get(open.place)?.is {
            StyledCellIs::Mark(mark) if self.opens(mark) => Some((open, mark.clone())),
            _ => None,
        });
        let Some((mut open, mark)) = held else {
            ui.data_mut(|data| data.remove::<MarkOpen>(open_id));
            return None;
        };
        let (unit, wide, says) = match &mark {
            LineMark::Pause(seconds) => ("s", LENGTH, words::figure(*seconds)),
            LineMark::Filled(source) => ("", SOURCE, source.clone()),
            LineMark::Thing(thing) => {
                return self.form_at_hand(ui, cx, (open_id, open), shown, (words, thing));
            }
            LineMark::Key(_) => return None,
        };
        let path = format!("{}/mark", self.at);
        let on_screen = float::on_screen(ui.ctx(), ui.layer_id(), open.rect);
        let area = Area::new(id.with("mark"))
            .order(Order::Foreground)
            .fixed_pos(on_screen.left_bottom() + Vec2::new(0.0, 4.0))
            .fade_in(false);
        let mut gone = false;
        let mut typed = None;
        let drawn = area.show(ui.ctx(), |ui| {
            sheet::note(ui, Margin::same(9), |ui| {
                ui.horizontal(|ui| {
                    if matches!(mark, LineMark::Pause(_)) {
                        ui.label(Mark::Pause.text(13.0).color(theme::MUTED));
                    }
                    ui.scope(|ui| {
                        ui.set_max_width(wide);
                        typed = forms::boxed(
                            ui,
                            cx,
                            id.with("mark says"),
                            &says,
                            &path,
                            |ui, draft| {
                                let field = input::InputField::new(draft);
                                let field = if unit.is_empty() {
                                    field
                                } else {
                                    field.unit(unit)
                                };
                                let response = field.show(ui);
                                if std::mem::take(&mut open.fresh) {
                                    response.request_focus();
                                }
                                response
                            },
                        );
                    });
                    gone = controls::remove(ui, "Remove it").clicked();
                });
                forms::error_line(ui, cx, &path);
            });
        });
        let leaves =
            ui.input(|input| EditorKey::Confirm.pressed(input) || EditorKey::Cancel.pressed(input));
        let elsewhere = drawn.response.clicked_elsewhere() && !shown.response.clicked();
        let mut now = words.clone();
        let mut closes = gone || leaves || elsewhere;
        let mut written = None;
        if gone {
            now.0.remove(open.place);
            written = Some(source_of(&now));
        } else if let Some(typed) = typed {
            match mark_of(&mark, &typed) {
                Ok(mark) => {
                    now.0[open.place].is = StyledCellIs::Mark(mark);
                    written = Some(source_of(&now));
                }
                Err(reason) => {
                    cx.state.refuse(&path, typed, reason);
                    closes = false;
                }
            }
        }
        if written.is_some() || closes {
            cx.state.accept(&path);
        }
        ui.data_mut(|data| {
            if closes {
                data.remove::<MarkOpen>(open_id);
            } else {
                data.insert_temp(open_id, open);
            }
        });
        written
    }

    /// The forms of the name of the `thing` that was pressed in the line, listed under it by how
    /// each reads: how the line is written once another was picked.
    fn form_at_hand(
        &self,
        ui: &mut Ui,
        cx: &FormCx,
        (open_id, mut open): (Id, MarkOpen),
        shown: &StyledFieldShown,
        (words, thing): (&LineWords, &ThingRef),
    ) -> Option<String> {
        let forms = mentions::forms(cx.project, thing);
        if forms.len() < 2 {
            ui.data_mut(|data| data.remove::<MarkOpen>(open_id));
            return None;
        }
        let on_screen = float::on_screen(ui.ctx(), ui.layer_id(), open.rect);
        let mut picked = None;
        let area = Area::new(open_id.with("forms"))
            .order(Order::Foreground)
            .fixed_pos(on_screen.left_bottom() + Vec2::new(0.0, 4.0))
            .fade_in(false);
        let drawn = area.show(ui.ctx(), |ui| {
            sheet::note(ui, Margin::same(5), |ui| {
                ui.set_width(FORMS);
                for form in forms {
                    let is_it = form.thing == *thing;
                    let about = Some(&*form.label).filter(|label| *label != form.reads);
                    let row = menu::line(ui, &form.reads, about.unwrap_or_default(), is_it);
                    if is_it && std::mem::take(&mut open.fresh) {
                        row.request_focus();
                    }
                    if row.clicked() {
                        picked = Some(form.thing);
                    }
                }
            });
        });
        let leaves = ui.input(|input| EditorKey::Cancel.pressed(input));
        let elsewhere = drawn.response.clicked_elsewhere() && !shown.response.clicked();
        if picked.is_some() || leaves {
            shown.response.request_focus();
        }
        ui.data_mut(|data| {
            if picked.is_some() || leaves || elsewhere {
                data.remove::<MarkOpen>(open_id);
            } else {
                data.insert_temp(open_id, open);
            }
        });
        let mut now = words.clone();
        now.0[open.place].is = StyledCellIs::Mark(LineMark::Thing(picked?));
        Some(source_of(&now))
    }
}

/// A mark of a line whose words are typed over, by its place in the line.
#[derive(Clone, Copy)]
struct MarkOpen {
    place: usize,
    rect: Rect,
    fresh: bool,
}

const LENGTH: f32 = 60.0;
const SOURCE: f32 = 360.0;
const FORMS: f32 = 200.0;

/// How long a pause is until its length is typed, in seconds.
const PAUSES_FOR: f32 = 0.5;

/// What a brace begun before the caret can put into a line that `holds` so much: what is `named`
/// there to be filled in, the keys a player has, a pause, and the things of the game, of which none
/// is offered by a name that something is filled in by.
fn offered(
    project: &Project,
    before: &str,
    holds: LineHolds,
    named: &[(String, String)],
) -> MarkOffers<LineMark> {
    let Some(begins) = before.rfind('{') else {
        return MarkOffers::default();
    };
    let begun = before[begins + 1..].to_lowercase();
    let (begun, whole) = match begun.strip_suffix('}') {
        Some(begun) => (begun, true),
        None => (&*begun, false),
    };
    if begun.contains('}') {
        return MarkOffers::default();
    }
    let offer = |says: String, means: &str, mark: LineMark| MarkOffer {
        way: Way {
            types: format!("{{{says}}}"),
            listed: WayListed::Words(says),
            means: means.to_owned(),
        },
        mark,
    };
    let mut kinds = Vec::new();
    let mut offers = Vec::new();
    if !named.is_empty() {
        kinds.push("a name".to_owned());
        let named = named.iter();
        offers.extend(
            named.map(|(name, written)| {
                offer(name.clone(), "name", LineMark::Filled(written.clone()))
            }),
        );
    }
    if holds.keys {
        kinds.push("a key".to_owned());
        offers.extend(InputAction::VARIANTS.iter().map(|action| {
            let word = <&'static str>::from(*action);
            offer(word.to_owned(), "key", LineMark::Key(*action))
        }));
    }
    if holds.pauses {
        kinds.push("a pause".to_owned());
        let lasts = format!("{} s", words::figure(PAUSES_FOR));
        offers.push(offer(
            "pause".to_owned(),
            &lasts,
            LineMark::Pause(PAUSES_FOR),
        ));
    }
    offers.retain(|offer: &MarkOffer<LineMark>| {
        let says = offer.way.text().to_lowercase();
        if whole {
            says == begun
        } else {
            says.starts_with(begun)
        }
    });
    if let Some(seconds) = seconds_typed(begun).filter(|_| holds.pauses) {
        offers.push(offer(begun.to_owned(), "s", LineMark::Pause(seconds)));
    }
    kinds.push("a thing".to_owned());
    let is_named = |label: &str| {
        let mut named = named.iter();
        named.any(|(name, _)| name.eq_ignore_ascii_case(label))
    };
    let things = mentions::ways(project, begun).into_iter();
    offers.extend(things.filter_map(|way| {
        let label = way.text();
        let is_it = !whole || label.to_lowercase() == begun.trim();
        let thing = (is_it && !is_named(&label)).then(|| mentions::labelled(project, &label))??;
        Some(MarkOffer {
            way,
            mark: LineMark::Thing(thing),
        })
    }));
    if whole {
        for offer in &mut offers {
            offer.way.types = before[begins..].to_owned();
        }
    }
    MarkOffers {
        begins,
        heading: words::join_or(&kinds),
        offers,
    }
}

/// What is filled in as `before` ends in writing it, in whichever way that is said.
fn written_out(before: &str) -> MarkOffers<LineMark> {
    let mut begins = before.match_indices('{').map(|(at, _)| at);
    let written = begins.find_map(|at| Some((at, filled(&before[at..]).ok()?)));
    let Some((begins, mark)) = written else {
        return MarkOffers::default();
    };
    let way = Way {
        types: before[begins..].to_owned(),
        listed: WayListed::Words(before[begins..].to_owned()),
        means: String::new(),
    };
    MarkOffers {
        begins,
        heading: String::new(),
        offers: vec![MarkOffer { way, mark }],
    }
}

/// The mark that `written`, all of it, is: one thing filled in, between its braces.
fn filled(written: &str) -> Result<LineMark, String> {
    let words = read(written)?;
    match &words.0[..] {
        [one] if let StyledCellIs::Mark(mark @ LineMark::Filled(_)) = &one.is => Ok(mark.clone()),
        _ => Err("must be one thing filled in".to_owned()),
    }
}

/// The mark that stands in the place of `held` once `typed` is typed over what it says.
fn mark_of(held: &LineMark, typed: &str) -> Result<LineMark, String> {
    if matches!(held, LineMark::Pause(_)) {
        let seconds = seconds_typed(typed).map(LineMark::Pause);
        return seconds.ok_or_else(|| "must be seconds, more than none".to_owned());
    }
    filled(&format!("{{{typed}}}"))
}

fn seconds_typed(typed: &str) -> Option<f32> {
    let seconds: f32 = typed.trim().parse().ok()?;
    (seconds.is_finite() && seconds >= 0.001).then_some(seconds)
}
