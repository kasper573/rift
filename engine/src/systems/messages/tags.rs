//! The tags words may stand between where they are said as a line: `<shout>`, `<item>` and the other
//! styles, `<pause>0.6</pause>` for a wait, `<key>interact</key>` for the cap of an input and
//! `<ref>town/smith.npc.json</ref>` for the name of a thing of the game.

use std::collections::HashMap;
use std::sync::LazyLock;

use formatjs_icu_messageformat::{Options, Part, TagFunction, Value};
use formatjs_icu_messageformat_parser::types::{LiteralElement, MessageFormatElement};
use formatjs_icu_messageformat_parser::{Parser, print_ast};
use strum::VariantArray;

use crate::core::content::text::{REF, name_in_scope};
use crate::core::content::{ThingRef, nearest};
use crate::core::text::{LineText, SpanText, TextFx, TextInk, TextMotion, TextVoice};
use crate::core::units::Millis;
use crate::systems::input::map::InputAction;

const SLOW: &str = "slow";
const PAUSE: &str = "pause";
const KEY: &str = "key";

/// What keeps a tag's name apart from an argument's, as the format looks both up in one table: no
/// argument's name can hold a colon.
const PREFIX: &str = "tag:";

/// Every style a tag gives, by the tag's name.
pub fn styles() -> Vec<(&'static str, TextFx)> {
    let inks = TextInk::VARIANTS.iter().copied();
    let voices = TextVoice::VARIANTS.iter().copied();
    let motions = TextMotion::VARIANTS.iter().copied();
    inks.map(|ink| (ink.into(), TextFx::Ink(ink)))
        .chain(voices.map(|voice| (voice.into(), TextFx::Voice(voice))))
        .chain(motions.map(|motion| (motion.into(), TextFx::Motion(motion))))
        .chain([(SLOW, TextFx::Slow)])
        .collect()
}

/// A piece of a text written with tags, as whoever writes it tells its pieces apart.
#[derive(Clone, Debug, PartialEq)]
pub enum TextRun {
    /// Words said alike.
    Words { text: String, fx: Vec<TextFx> },
    /// The cap of an input.
    Key(InputAction),
    /// The name of a thing of the game.
    Thing { thing: ThingRef, fx: Vec<TextFx> },
    /// What is filled in as the text is said, as it is written: `{name}`.
    Filled { source: String, fx: Vec<TextFx> },
}

impl TextRun {
    pub fn words(text: impl Into<String>) -> TextRun {
        TextRun::Words {
            text: text.into(),
            fx: Vec::new(),
        }
    }

    /// The styles the run is said in, none for the cap of an input.
    pub fn fx(&self) -> &[TextFx] {
        match self {
            TextRun::Words { fx, .. } | TextRun::Thing { fx, .. } | TextRun::Filled { fx, .. } => {
                fx
            }
            TextRun::Key(_) => &[],
        }
    }

    fn fx_mut(&mut self) -> Option<&mut Vec<TextFx>> {
        match self {
            TextRun::Words { fx, .. } | TextRun::Thing { fx, .. } | TextRun::Filled { fx, .. } => {
                Some(fx)
            }
            TextRun::Key(_) => None,
        }
    }
}

/// The runs `source` is written in, words said alike side by side being one.
pub fn runs(source: &str) -> Result<Vec<TextRun>, String> {
    let ast = Parser::new(source, Options::default_parser_options())
        .parse()
        .map_err(|error| super::unread(&error))?;
    rename(&mut ast.clone(), &mut Vec::new())?;
    let mut runs = Vec::new();
    gather(&ast, &mut Vec::new(), &mut runs);
    Ok(runs)
}

/// The text that reads as `runs`.
pub fn written(runs: &[TextRun]) -> String {
    let mut source = String::new();
    let mut open: Vec<&'static str> = Vec::new();
    for run in runs {
        let mut wanted: Vec<TextFx> = run
            .fx()
            .iter()
            .copied()
            .filter(|fx| !is_pause(fx))
            .collect();
        wanted.sort_by_key(rank);
        let wanted: Vec<&'static str> = wanted.iter().map(name_of).collect();
        let kept = open.iter().zip(&wanted).take_while(|(a, b)| a == b).count();
        close(&mut source, &mut open, kept);
        for name in &wanted[kept..] {
            source.push_str(&format!("<{name}>"));
            open.push(name);
        }
        match run {
            TextRun::Words { text, .. } => source.push_str(&quoted(text)),
            TextRun::Key(action) => {
                source.push_str(&format!("<{KEY}>{}</{KEY}>", <&'static str>::from(*action)));
            }
            TextRun::Thing { thing, .. } => source.push_str(&thing.written()),
            TextRun::Filled { source: filled, .. } => source.push_str(filled),
        }
        if let Some(TextFx::PauseAfter(millis)) = run.fx().iter().find(|fx| is_pause(fx)) {
            close(&mut source, &mut open, 0);
            source.push_str(&format!("<{PAUSE}>{}</{PAUSE}>", millis.0 / 1000.0));
        }
    }
    close(&mut source, &mut open, 0);
    source
}

/// Whether `ast` holds a tag, as [`renamed`] leaves it.
pub(super) fn any(ast: &[MessageFormatElement]) -> bool {
    holds(ast, &|_| true)
}

/// Whether `ast` holds a pause, as [`renamed`] leaves it.
pub(super) fn pauses(ast: &[MessageFormatElement]) -> bool {
    holds(ast, &|tag| tag == format!("{PREFIX}{PAUSE}"))
}

/// Whether `source` may name a thing of the game.
pub(super) fn may_name(source: &str) -> bool {
    source.contains(REF)
}

/// Puts what players read in the place of every thing `ast` names, met in the scope being read in,
/// and gives each with what that is.
pub(super) fn called(ast: &mut [MessageFormatElement]) -> Result<Vec<(ThingRef, String)>, String> {
    let mut named = Vec::new();
    for element in ast {
        match element {
            MessageFormatElement::Tag(tag) if tag.value == REF => {
                let thing = named_by(&tag.children)?;
                let read = name_in_scope(&thing);
                *element = MessageFormatElement::Literal(LiteralElement::new(read.clone()));
                named.push((thing, read));
            }
            MessageFormatElement::Tag(tag) => named.extend(called(&mut tag.children)?),
            MessageFormatElement::Select(select) => {
                for option in select.options.values_mut() {
                    named.extend(called(&mut option.value)?);
                }
            }
            MessageFormatElement::Plural(plural) => {
                for option in plural.options.values_mut() {
                    named.extend(called(&mut option.value)?);
                }
            }
            _ => {}
        }
    }
    Ok(named)
}

/// `ast` with each tag under the name its function goes by, or what is wrong with one.
pub(super) fn renamed(ast: &mut [MessageFormatElement]) -> Result<(), String> {
    rename(ast, &mut Vec::new())
}

/// Puts the function of every tag beside the arguments a line is said with.
pub(super) fn functions(values: &mut HashMap<String, Value<LineText>>) {
    static FUNCTIONS: LazyLock<Vec<(String, TagFunction<LineText>)>> = LazyLock::new(|| {
        let styles = styles().into_iter().map(|(name, fx)| {
            let function = Value::tag(move |parts| Ok(vec![Part::Object(styled(parts, fx))]));
            (name, function)
        });
        let marks = [
            (PAUSE, Value::tag(|parts| Ok(marked(&parts, paused)))),
            (KEY, Value::tag(|parts| Ok(marked(&parts, capped)))),
        ];
        styles
            .chain(marks)
            .filter_map(|(name, function)| match function {
                Value::Tag(function) => Some((format!("{PREFIX}{name}"), function)),
                _ => None,
            })
            .collect()
    });
    let functions = FUNCTIONS.iter().cloned();
    values.extend(functions.map(|(name, function)| (name, Value::Tag(function))));
}

/// The line `parts` make: a pause belongs to the words before it, and words said alike side by side
/// are one span.
pub(super) fn line(parts: Vec<Part<LineText>>) -> LineText {
    let mut spans: Vec<SpanText> = Vec::new();
    for span in spans_of(parts) {
        let SpanText::Text { text, fx } = span else {
            spans.push(span);
            continue;
        };
        let pause = fx.iter().copied().find(is_pause);
        match (spans.last_mut(), pause) {
            (Some(SpanText::Text { fx: before, .. }), Some(pause))
                if text.is_empty() && !before.iter().any(is_pause) =>
            {
                before.push(pause);
            }
            (
                Some(SpanText::Text {
                    text: before,
                    fx: alike,
                }),
                None,
            ) if *alike == fx => before.push_str(&text),
            _ => spans.push(SpanText::Text { text, fx }),
        }
    }
    LineText(spans)
}

fn gather(ast: &[MessageFormatElement], within: &mut Vec<TextFx>, runs: &mut Vec<TextRun>) {
    for element in ast {
        let mut fx = within.clone();
        fx.sort_by_key(rank);
        let run = match element {
            MessageFormatElement::Literal(literal) => {
                if let Some(TextRun::Words { text, fx: worn }) = runs.last_mut()
                    && *worn == fx
                {
                    text.push_str(&literal.value);
                    continue;
                }
                TextRun::Words {
                    text: literal.value.clone(),
                    fx,
                }
            }
            MessageFormatElement::Tag(tag) => match tag.value.as_str() {
                PAUSE => {
                    let Some(SpanText::Text { fx: pause, .. }) = held(&tag.children, paused) else {
                        continue;
                    };
                    match runs.last_mut().and_then(TextRun::fx_mut) {
                        Some(before) if !before.iter().any(is_pause) => {
                            before.extend(pause);
                            continue;
                        }
                        _ => TextRun::Words {
                            text: String::new(),
                            fx: pause,
                        },
                    }
                }
                KEY => match literal(&tag.children).and_then(action_named) {
                    Some(action) => TextRun::Key(action),
                    None => continue,
                },
                REF => match named_by(&tag.children) {
                    Ok(thing) => TextRun::Thing { thing, fx },
                    Err(_) => continue,
                },
                name => {
                    within.extend(style(name));
                    gather(&tag.children, within, runs);
                    within.pop();
                    continue;
                }
            },
            filled => TextRun::Filled {
                source: print_ast(std::slice::from_ref(filled)),
                fx,
            },
        };
        runs.push(run);
    }
}

fn close(source: &mut String, open: &mut Vec<&'static str>, kept: usize) {
    for name in open.drain(kept..).rev() {
        source.push_str(&format!("</{name}>"));
    }
}

/// `text` written so that it reads as itself: what would open an argument or a tag stands between
/// apostrophes, and an apostrophe that would open or end such a stretch is doubled.
fn quoted(text: &str) -> String {
    let reads_as_syntax = |c: char| matches!(c, '{' | '}' | '<' | '>');
    let mut written = String::new();
    let mut within = false;
    let mut letters = text.chars().peekable();
    while let Some(letter) = letters.next() {
        if reads_as_syntax(letter) && !within {
            written.push('\'');
            within = true;
        } else if within && letter != '\'' && !reads_as_syntax(letter) {
            written.push('\'');
            within = false;
        }
        written.push(letter);
        let opens = letters
            .peek()
            .is_none_or(|&next| next == '\'' || reads_as_syntax(next));
        if letter == '\'' && (within || opens) {
            written.push('\'');
        }
    }
    if within {
        written.push('\'');
    }
    written
}

fn holds(ast: &[MessageFormatElement], wanted: &dyn Fn(&str) -> bool) -> bool {
    ast.iter().any(|element| match element {
        MessageFormatElement::Tag(tag) => wanted(&tag.value) || holds(&tag.children, wanted),
        MessageFormatElement::Select(select) => select
            .options
            .values()
            .any(|option| holds(&option.value, wanted)),
        MessageFormatElement::Plural(plural) => plural
            .options
            .values()
            .any(|option| holds(&option.value, wanted)),
        _ => false,
    })
}

/// Renames the tags of `ast`, which stands between tags that give `within`.
fn rename(ast: &mut [MessageFormatElement], within: &mut Vec<TextFx>) -> Result<(), String> {
    for element in ast {
        match element {
            MessageFormatElement::Tag(tag) => {
                match tag.value.as_str() {
                    PAUSE => held(&tag.children, paused)
                        .map(|_| ())
                        .ok_or("a pause holds its seconds, a number above 0")?,
                    KEY => {
                        let named = literal(&tag.children).unwrap_or_default();
                        held(&tag.children, capped).map(|_| ()).ok_or_else(|| {
                            format!("no action named {named}{}", like_action(named))
                        })?;
                    }
                    REF => {
                        named_by(&tag.children)?;
                    }
                    name => {
                        let fx = style(name).ok_or_else(|| unknown(name))?;
                        if let Some(rival) = within.iter().find(|held| rank(held) == rank(&fx)) {
                            let rival = name_of(rival);
                            return Err(format!(
                                "words both {rival} and {name}: one of the two may stand round them"
                            ));
                        }
                        within.push(fx);
                        rename(&mut tag.children, within)?;
                        within.pop();
                    }
                }
                tag.value = format!("{PREFIX}{}", tag.value);
            }
            MessageFormatElement::Select(select) => {
                for option in select.options.values_mut() {
                    rename(&mut option.value, within)?;
                }
            }
            MessageFormatElement::Plural(plural) => {
                for option in plural.options.values_mut() {
                    rename(&mut option.value, within)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn style(name: &str) -> Option<TextFx> {
    let mut styles = styles().into_iter();
    styles.find(|(known, _)| *known == name).map(|(_, fx)| fx)
}

fn name_of(fx: &TextFx) -> &'static str {
    let mut styles = styles().into_iter();
    styles
        .find(|(_, known)| known == fx)
        .map_or(PAUSE, |(name, _)| name)
}

fn unknown(name: &str) -> String {
    let known: Vec<String> = styles()
        .into_iter()
        .map(|(name, _)| name.to_owned())
        .chain([PAUSE, KEY, REF].map(str::to_owned))
        .collect();
    format!("no style named {name}: one of {}", known.join(", "))
}

fn like_action(name: &str) -> String {
    let known: Vec<String> = InputAction::VARIANTS
        .iter()
        .map(|action| <&'static str>::from(*action).to_owned())
        .collect();
    nearest(&known, name).map_or_else(String::new, |near| format!(", did you mean {near}?"))
}

/// Where a kind of style stands among the styles of one span, whichever way their tags nest.
fn rank(fx: &TextFx) -> u8 {
    match fx {
        TextFx::Ink(_) => 0,
        TextFx::Voice(_) => 1,
        TextFx::Motion(_) => 2,
        TextFx::Slow => 3,
        TextFx::PauseAfter(_) => 4,
    }
}

fn is_pause(fx: &TextFx) -> bool {
    matches!(fx, TextFx::PauseAfter(_))
}

fn spans_of(parts: Vec<Part<LineText>>) -> impl Iterator<Item = SpanText> {
    parts.into_iter().flat_map(|part| match part {
        Part::Literal(text) => LineText::plain(text).0,
        Part::Object(line) => line.0,
    })
}

fn styled(parts: Vec<Part<LineText>>, fx: TextFx) -> LineText {
    LineText(spans_of(parts).map(|span| in_style(span, fx)).collect())
}

fn in_style(span: SpanText, given: TextFx) -> SpanText {
    match span {
        SpanText::Text { text, mut fx } => {
            let at = fx.partition_point(|held| rank(held) <= rank(&given));
            fx.insert(at, given);
            SpanText::Text { text, fx }
        }
        SpanText::Typed(spans) => SpanText::Typed(
            spans
                .into_iter()
                .map(|span| in_style(span, given))
                .collect(),
        ),
        SpanText::Part(_) => span,
    }
}

/// What a tag that marks a place gives for the words it holds.
fn marked(parts: &[Part<LineText>], mark: fn(&str) -> Option<SpanText>) -> Vec<Part<LineText>> {
    let words: String = parts.iter().filter_map(Part::as_literal).collect();
    let span = mark(&words).into_iter();
    span.map(|span| Part::Object(span.into())).collect()
}

fn held(children: &[MessageFormatElement], mark: fn(&str) -> Option<SpanText>) -> Option<SpanText> {
    literal(children).and_then(mark)
}

/// The thing a reference that holds `children` names.
fn named_by(children: &[MessageFormatElement]) -> Result<ThingRef, String> {
    ThingRef::read(literal(children).unwrap_or_default())
}

fn literal(children: &[MessageFormatElement]) -> Option<&str> {
    match children {
        [MessageFormatElement::Literal(literal)] => Some(&literal.value),
        _ => None,
    }
}

/// A pause of `seconds`, on no words until the line it stands in gives it those before it.
fn paused(seconds: &str) -> Option<SpanText> {
    let seconds: f32 = seconds.trim().parse().ok()?;
    let millis = (seconds * 1000.0).round();
    (millis.is_finite() && millis >= 1.0).then(|| SpanText::Text {
        text: String::new(),
        fx: vec![TextFx::PauseAfter(Millis(millis))],
    })
}

fn capped(action: &str) -> Option<SpanText> {
    action_named(action).map(SpanText::from)
}

fn action_named(name: &str) -> Option<InputAction> {
    let mut actions = InputAction::VARIANTS.iter().copied();
    actions.find(|known| <&'static str>::from(*known) == name.trim())
}
