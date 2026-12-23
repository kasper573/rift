use std::collections::{BTreeMap, HashMap};
use ui::chip;
use ui::egui;
use ui::form;
use ui::menu;
use ui::theme;

use engine::core::script::Expr;
use engine::core::text::{TextFx, TextInk, TextMotion, TextVoice};
use engine::core::units::Millis;
use engine::systems::dialogue::text::ScriptText;
use engine::systems::messages::tags::TextRun;
use strum::VariantArray;
use ui::egui::text::{CCursor, CCursorRange, LayoutJob, TextFormat};
use ui::egui::{Color32, FontId, RichText, Stroke, Ui};
use ui::ink::{self, Ground};

use crate::forms::{self, FormChange, FormCx};
use crate::keymap::EditorKey;
use ui::input;
use ui::input::committed;

/// The name a value goes by in a text it is put into, and what follows it where one has it.
const VALUE: &str = "value";
const PAUSE: Millis = Millis(400.0);

/// What typing in a text did to it.
pub struct LineEdit {
    pub text: Option<ScriptText>,
    pub entered: bool,
    pub response: egui::Response,
}

pub fn line(ui: &mut Ui, stored: &ScriptText, id: egui::Id, font: FontId, hint: &str) -> LineEdit {
    let draft: Option<ScriptText> = ui.ctx().data(|d| d.get_temp(id));
    let mut dirty = draft.is_some();
    let mut now = draft.unwrap_or_else(|| stored.clone());
    let plain_before = plain(&now);
    let mut text = plain_before.clone();
    let selection_id = id.with("selection");
    let selection: Option<(usize, usize)> = ui.ctx().data(|d| d.get_temp(selection_id));
    if let Some((start, end)) = selection.filter(|(a, b)| a != b)
        && let Some(styled) = toolbar(ui, &now, (start, end))
    {
        now = styled;
        dirty = true;
    }
    let laid_out = now.clone();
    let font_for_layout = font.clone();
    let mut layouter = move |ui: &Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
        let typed = buffer.as_str();
        let job = if typed == plain(&laid_out) {
            layout_job(&laid_out, font_for_layout.clone(), theme::TEXT, wrap_width)
        } else {
            let mut job = LayoutJob::simple(
                typed.to_owned(),
                font_for_layout.clone(),
                theme::TEXT,
                wrap_width,
            );
            job.wrap.max_width = wrap_width;
            job
        };
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let output = egui::TextEdit::multiline(&mut text)
        .id(id)
        .frame(egui::Frame::NONE)
        .hint_text(hint)
        .desired_rows(1)
        .desired_width(f32::INFINITY)
        .layouter(&mut layouter)
        .show(ui);
    let response = output.response;
    let focused = response.has_focus();
    let range = output
        .state
        .cursor
        .char_range()
        .filter(|_| focused)
        .map(|range| {
            let sorted = range.sorted_cursors();
            (sorted[0].index, sorted[1].index)
        });
    ui.ctx().data_mut(|d| match range {
        Some(range) => {
            d.insert_temp(selection_id, range);
        }
        None => {
            d.remove_temp::<(usize, usize)>(selection_id);
        }
    });
    let enter = ui.input(|i| EditorKey::Confirm.pressed(i));
    let mut entered = false;
    if response.changed() {
        let typed = text.replace('\n', "");
        if typed != text && enter {
            entered = true;
        }
        if let Some(retyped) = retype(&now, &plain_before, &typed) {
            now = retyped;
            dirty = true;
        } else {
            ui.ctx().request_repaint();
        }
    }
    if entered {
        let mut state = output.state;
        state
            .cursor
            .set_char_range(Some(CCursorRange::one(CCursor::new(
                plain(&now).chars().count(),
            ))));
        state.store(ui.ctx(), response.id);
    }
    if dirty {
        ui.ctx().data_mut(|d| d.insert_temp(id, now.clone()));
    }
    let forget = |ui: &Ui| ui.ctx().data_mut(|d| d.remove::<ScriptText>(id));
    let escape = ui.input(|i| EditorKey::Cancel.pressed(i));
    if escape && focused {
        forget(ui);
        return LineEdit {
            text: None,
            entered: false,
            response: response.response,
        };
    }
    if entered || committed(ui, &response) {
        forget(ui);
        if dirty {
            return LineEdit {
                text: Some(now),
                entered,
                response: response.response,
            };
        }
    }
    LineEdit {
        text: None,
        entered,
        response: response.response,
    }
}

/// `text` as it is typed: its words, with a token for each value and each cap of an input.
pub fn plain(text: &ScriptText) -> String {
    text.runs().iter().map(token).collect()
}

pub fn layout_job(text: &ScriptText, font: FontId, ink: Color32, wrap_width: f32) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = wrap_width;
    for run in text.runs() {
        let mut format = TextFormat::simple(font.clone(), ink);
        for fx in run.fx() {
            match fx {
                TextFx::Ink(ink) => format.color = ink.prose().on(Ground::Paper),
                TextFx::Voice(_) | TextFx::Motion(_) => format.background = ink::gold_wash(0.2),
                TextFx::Slow => format.underline = Stroke::new(1.0, format.color),
                TextFx::PauseAfter(_) => format.italics = true,
            }
        }
        if !matches!(run, TextRun::Words { .. }) {
            format.color = theme::CODE;
            format.background = theme::INPUT;
        }
        job.append(&token(&run), 0.0, format);
    }
    job
}

/// `text` as it reads once what is typed goes from `before` to `after`; none where that would leave
/// part of a token.
pub fn retype(text: &ScriptText, before: &str, after: &str) -> Option<ScriptText> {
    let old: Vec<char> = before.chars().collect();
    let new: Vec<char> = after.chars().collect();
    let prefix = old
        .iter()
        .zip(new.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let mut cells = Cells::of(text);
    let removed = prefix..old.len() - suffix;
    if cells.cuts_atom(removed.start) || cells.cuts_atom(removed.end) {
        return None;
    }
    let run = cells.run_at(removed.start);
    let inserted: Vec<GlyphCell> = new[prefix..new.len() - suffix]
        .iter()
        .map(|&c| GlyphCell::Char(c, run))
        .collect();
    cells.cells.splice(removed, inserted);
    cells.text()
}

fn toolbar(ui: &mut Ui, text: &ScriptText, range: (usize, usize)) -> Option<ScriptText> {
    let mut outcome = None;
    chip::holding(ui, theme::RAISED, theme::BORDER, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let mut styled = |kind: FxKind, to: Option<TextFx>| {
            outcome = Some(restyle(text, range, |fx| kind.set(fx, to)));
        };
        fx_menu(ui, FxKind::Ink, TextInk::VARIANTS, TextFx::Ink, &mut styled);
        fx_menu(
            ui,
            FxKind::Voice,
            TextVoice::VARIANTS,
            TextFx::Voice,
            &mut styled,
        );
        fx_menu(
            ui,
            FxKind::Motion,
            TextMotion::VARIANTS,
            TextFx::Motion,
            &mut styled,
        );
        if ui
            .add(egui::Button::new(RichText::new("slow").size(12.0)))
            .clicked()
        {
            outcome = Some(restyle(text, range, |fx| {
                FxKind::Slow.toggle(fx, TextFx::Slow)
            }));
        }
        if ui
            .add(egui::Button::new(RichText::new("pause").size(12.0)))
            .on_hover_text("Wait 0.4 seconds after it")
            .clicked()
        {
            outcome = Some(restyle(text, range, |fx| {
                FxKind::PauseAfter.toggle(fx, TextFx::PauseAfter(PAUSE))
            }));
        }
        if ui
            .add(egui::Button::new(RichText::new("value").size(12.0)))
            .on_hover_text("Say a value in its place")
            .clicked()
        {
            outcome = with_value(text, range);
        }
        ui.label(theme::faint(format!("{} chars", range.1 - range.0)).size(11.0));
    });
    outcome
}

fn fx_menu<T: Copy + Into<&'static str>>(
    ui: &mut Ui,
    kind: FxKind,
    options: &[T],
    wrap: fn(T) -> TextFx,
    styled: &mut impl FnMut(FxKind, Option<TextFx>),
) {
    let field = kind.name();
    menu::button(ui, RichText::new(field).size(12.0), |ui| {
        for &option in options {
            if menu::entry(ui, option.into()).clicked() {
                styled(kind, Some(wrap(option)));
                ui.close();
            }
        }
        if menu::entry(ui, format!("no {field}")).clicked() {
            styled(kind, None);
            ui.close();
        }
    });
}

/// `text` with the selection between `start` and `end` replaced by a new value.
pub fn with_value(text: &ScriptText, (start, end): (usize, usize)) -> Option<ScriptText> {
    let mut cells = Cells::of(text);
    if cells.cuts_atom(start) || cells.cuts_atom(end) {
        return None;
    }
    let name = std::iter::once(VALUE.to_owned())
        .chain((2..).map(|nth| format!("{VALUE}{nth}")))
        .find(|name| !text.named().contains_key(name))?;
    cells.cells.drain(start..end);
    let filled = TextRun::Filled {
        source: format!("{{{name}}}"),
        fx: Vec::new(),
    };
    cells.insert_atom(start, filled);
    cells.values.insert(name, Expr::Int(0));
    cells.text()
}

/// `text` with `apply` made to the styles of everything between `start` and `end`, a value said in
/// them with the words round it.
pub fn restyle(
    text: &ScriptText,
    (start, end): (usize, usize),
    apply: impl Fn(&mut Vec<TextFx>),
) -> ScriptText {
    let mut cells = Cells::of(text);
    let mut restyled: HashMap<usize, usize> = HashMap::new();
    let end = end.min(cells.cells.len());
    for cell in &mut cells.cells[start.min(end)..end] {
        match cell {
            GlyphCell::Char(_, run) => {
                *run = *restyled.entry(*run).or_insert_with(|| {
                    let mut style = cells.runs[*run].clone();
                    apply(&mut style);
                    cells.runs.push(style);
                    cells.runs.len() - 1
                });
            }
            GlyphCell::Atom(TextRun::Filled { fx, .. }) => apply(fx),
            GlyphCell::Atom(_) | GlyphCell::WithinAtom => {}
        }
    }
    cells.text().unwrap_or_else(|| text.clone())
}

/// A text as a form edits it: typed in place, with the expression of each value it names below it.
pub(crate) fn line_field(
    ui: &mut Ui,
    cx: &mut FormCx,
    text: &mut ScriptText,
    path: &str,
) -> FormChange {
    let id = ui.id().with(path).with("line");
    let mut changed = FormChange::default();
    input::boxed(ui, None, |ui| {
        let edit = line(ui, text, id, input::font(ui), "…");
        if let Some(typed) = edit.text {
            *text = typed;
            changed = FormChange::at(path);
        }
        edit.response
    });
    for (name, value) in text.named_mut() {
        form::kv(ui, name, |ui| {
            changed |= forms::of_type(ui, cx, value, &format!("{path}/values/{name}"));
        });
    }
    changed
}

/// Which of a span's effects an effect is, each held at most once.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FxKind {
    Ink,
    Voice,
    Motion,
    Slow,
    PauseAfter,
}

impl FxKind {
    fn of_fx(fx: &TextFx) -> FxKind {
        match fx {
            TextFx::Ink(_) => FxKind::Ink,
            TextFx::Voice(_) => FxKind::Voice,
            TextFx::Motion(_) => FxKind::Motion,
            TextFx::Slow => FxKind::Slow,
            TextFx::PauseAfter(_) => FxKind::PauseAfter,
        }
    }

    fn name(self) -> &'static str {
        match self {
            FxKind::Ink => "ink",
            FxKind::Voice => "voice",
            FxKind::Motion => "motion",
            FxKind::Slow => "slow",
            FxKind::PauseAfter => "pause",
        }
    }

    fn of(self, fx: &[TextFx]) -> Option<TextFx> {
        fx.iter().copied().find(|held| FxKind::of_fx(held) == self)
    }

    fn set(self, fx: &mut Vec<TextFx>, to: Option<TextFx>) {
        fx.retain(|held| FxKind::of_fx(held) != self);
        fx.extend(to);
    }

    fn toggle(self, fx: &mut Vec<TextFx>, on: TextFx) {
        let to = self.of(fx).is_none().then_some(on);
        self.set(fx, to);
    }
}

fn token(run: &TextRun) -> String {
    match run {
        TextRun::Words { text, .. } => text.clone(),
        TextRun::Filled { source, .. } => source.clone(),
        TextRun::Key(action) => format!("⟨{}⟩", <&str>::from(*action)),
    }
}

/// A text cut into the characters it is typed as: a character keeps the run of styles it was written
/// in, and a value or the cap of an input sits whole on the first cell of its token.
struct Cells {
    runs: Vec<Vec<TextFx>>,
    cells: Vec<GlyphCell>,
    values: BTreeMap<String, Expr>,
}

#[derive(Clone)]
enum GlyphCell {
    Char(char, usize),
    Atom(TextRun),
    WithinAtom,
}

impl Cells {
    fn of(text: &ScriptText) -> Cells {
        let mut cells = Cells {
            runs: Vec::new(),
            cells: Vec::new(),
            values: text.named().clone(),
        };
        for run in text.runs() {
            let TextRun::Words { text, fx } = run else {
                cells.insert_atom(cells.cells.len(), run);
                continue;
            };
            cells.runs.push(fx);
            let run = cells.runs.len() - 1;
            let chars = text.chars().map(|c| GlyphCell::Char(c, run));
            cells.cells.extend(chars);
        }
        cells
    }

    fn insert_atom(&mut self, at: usize, run: TextRun) {
        let width = token(&run).chars().count();
        let cells = std::iter::once(GlyphCell::Atom(run)).chain(std::iter::repeat_n(
            GlyphCell::WithinAtom,
            width.saturating_sub(1),
        ));
        self.cells.splice(at..at, cells);
    }

    /// Whether a cut at `at` would split a token.
    fn cuts_atom(&self, at: usize) -> bool {
        matches!(self.cells.get(at), Some(GlyphCell::WithinAtom))
    }

    /// The run what is typed at `at` joins: the one before it, else the one after, else plain words.
    fn run_at(&mut self, at: usize) -> usize {
        let neighbour = |index: Option<usize>| match index.and_then(|i| self.cells.get(i)) {
            Some(GlyphCell::Char(_, run)) => Some(*run),
            _ => None,
        };
        neighbour(at.checked_sub(1))
            .or(neighbour(Some(at)))
            .unwrap_or_else(|| {
                self.runs.push(Vec::new());
                self.runs.len() - 1
            })
    }

    fn text(self) -> Option<ScriptText> {
        let mut runs: Vec<TextRun> = Vec::new();
        for cell in &self.cells {
            match cell {
                GlyphCell::Char(c, of) => match runs.last_mut() {
                    Some(TextRun::Words { text, fx }) if *fx == self.runs[*of] => text.push(*c),
                    _ => runs.push(TextRun::Words {
                        text: c.to_string(),
                        fx: self.runs[*of].clone(),
                    }),
                },
                GlyphCell::Atom(run) => runs.push(run.clone()),
                GlyphCell::WithinAtom => {}
            }
        }
        ScriptText::of_runs(&runs, self.values).ok()
    }
}
