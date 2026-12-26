//! A value that changes while a layer runs: folded to how many keys it has, and opened, a strip of
//! its keys over the run with a row for each. A value with one key is a plain one.

use engine::core::math::Rgb;
use engine::core::units::Seconds;
use engine::core::vfx::{ColorFill, LayerRun, LayerScale, VfxColor, VfxEase, VfxTrack};
use engine::field;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use ui::egui::{self, Ui};
use ui::field::{self as control, Choice};
use ui::glyph::Mark;
use ui::input::NumberField;
use ui::timeline::{Timeline, TimelineAct, TimelineHolds, TimelineRow};
use ui::{controls, face, words};

use super::colour::{FieldOffers, OVER_TIME, colour, field_menu};
use super::page::EffectView;
use crate::forms::{self, FieldOf, FormChange, FormCx};
use crate::schema;
use crate::shown;
use crate::views::own_row::OwnRow;

/// A field that holds such a value.
pub(super) struct CurveField<'a> {
    pub label: &'a str,
    pub about: Option<&'a str>,
    pub field: FieldOf<'a>,
    pub path: &'a str,
    pub run: LayerRun,
    /// Whether it is a bare list of its keys, always eased evenly.
    pub listed: bool,
    pub holds: CurveHolds,
    /// The colours the effect lets whoever plays it choose.
    pub named: &'a [(String, Rgb)],
}

impl CurveField<'_> {
    /// Whether whoever plays the effect can be let choose `value`, that of a key.
    fn lets_choose(&self, value: &Value) -> bool {
        self.holds == CurveHolds::Colours
            && serde_json::from_value::<VfxColor>(value.clone())
                .is_ok_and(|colour| colour.named().is_none())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum CurveHolds {
    Colours,
    Scale,
    Numbers,
}

/// The keys of a value as its file holds them, whatever it is a value of.
struct Keys {
    keys: Vec<(f32, Value)>,
    ease: VfxEase,
    listed: bool,
}

impl Keys {
    fn read(held: &Value, listed: bool) -> Option<Keys> {
        let (keys, ease) = if listed {
            (serde_json::from_value(held.clone()).ok()?, VfxEase::Linear)
        } else {
            let track: VfxTrack<Value> = serde_json::from_value(held.clone()).ok()?;
            (track.keys, track.ease)
        };
        Some(Keys { keys, ease, listed })
    }

    /// Has a value that is the same all through change from the layer's start to its end.
    fn begin_changing(&mut self) {
        if let [(from, value)] = self.keys.as_mut_slice() {
            *from = 0.0;
            let last = value.clone();
            self.keys.push((1.0, last));
        }
    }

    fn write(&self) -> Value {
        let written = if self.listed {
            serde_json::to_value(&self.keys)
        } else {
            serde_json::to_value(self.track(|value| value.clone()))
        };
        written.unwrap_or_default()
    }

    fn track<T>(&self, read: impl Fn(&Value) -> T) -> VfxTrack<T> {
        VfxTrack {
            keys: self
                .keys
                .iter()
                .map(|(at, value)| (*at, read(value)))
                .collect(),
            ease: self.ease,
        }
    }

    /// Puts the key at `index` at another moment, and every key in the order of time.
    fn moved(&mut self, index: usize, at: f32) {
        self.keys[index].0 = tidy(at.clamp(0.0, 1.0));
        self.keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    }

    /// Puts a key at `at`, with the value there now.
    fn added(&mut self, at: f32, holds: CurveHolds) {
        let at = tidy(at.clamp(0.0, 1.0));
        let value = self.at(at, holds);
        let after = self.keys.iter().position(|(key, _)| *key > at);
        self.keys
            .insert(after.unwrap_or(self.keys.len()), (at, value));
    }

    fn at(&self, at: f32, holds: CurveHolds) -> Value {
        let written = match holds {
            CurveHolds::Colours => {
                let read = self.track(|value| read_or(value, VfxColor::plain(Rgb::WHITE)));
                let named = read
                    .keys
                    .iter()
                    .find(|(_, colour)| colour.named().is_some());
                if let Some((_, colour)) = named {
                    return serde_json::to_value(colour).unwrap_or_default();
                }
                let [r, g, b, alpha, brightness] = read.at(at, channels);
                serde_json::to_value(VfxColor {
                    color: ColorFill::Value(Rgb([r, g, b].map(|channel| channel.round() as u8))),
                    brightness: tidy(brightness),
                    alpha: tidy(alpha),
                })
            }
            CurveHolds::Scale => {
                let read = self.track(|value| read_or(value, LayerScale::even(1.0)));
                serde_json::to_value(LayerScale(read.at(at, |scale| scale.0).map(tidy)))
            }
            CurveHolds::Numbers if self.keys.iter().all(|(_, value)| value.is_number()) => {
                let read = self.track(|value| read_or(value, 0.0_f32));
                serde_json::to_value(tidy(read.at(at, |number| *number)))
            }
            CurveHolds::Numbers => {
                let read = self.track(|value| read_or(value, [0.0_f32; 3]));
                serde_json::to_value(read.at(at, |numbers| *numbers).map(tidy))
            }
        };
        written.unwrap_or_default()
    }
}

pub(super) fn show(
    ui: &mut Ui,
    cx: &mut FormCx,
    curve: &CurveField,
    object: &mut Map<String, Value>,
    view: &mut EffectView,
) -> FormChange {
    let name = curve.field.name;
    let held = object.get(name).filter(|held| !held.is_null());
    let keys = held.and_then(|held| Keys::read(held, curve.listed));
    let held_schema = schema::non_null(cx.root, curve.field.schema);
    let open =
        keys.as_ref().is_some_and(|keys| keys.keys.len() > 1) && view.curves.contains(curve.path);
    let row = OwnRow {
        label: curve.label,
        about: curve.about,
        field: FieldOf {
            name,
            schema: curve.field.schema,
            required: curve.field.required,
        },
        path: curve.path,
        width: None,
        back: None,
    };
    let Some(mut keys) = keys else {
        let words = schema::blank_words(cx.root, curve.field.schema).unwrap_or("none");
        let start = schema::template(cx.root, curve.field.schema, cx.nearby());
        let shown = ui.scope(|ui| {
            row.show(ui, cx, object, |ui, _, value| {
                let said = format!("Set {}", curve.label.to_lowercase());
                if !control::blank(ui, words, &said).clicked() {
                    return FormChange::default();
                }
                *value = start.clone();
                FormChange::at(curve.path)
            })
        });
        let offers = FieldOffers {
            keys: true,
            ..FieldOffers::default()
        };
        if field_menu(ui, cx, shown.response.rect, curve.path, offers)
            && let Some(mut keys) = Keys::read(&start, curve.listed)
        {
            keys.begin_changing();
            view.curves.insert(curve.path.to_owned());
            object.insert(name.to_owned(), keys.write());
            return FormChange::at(curve.path);
        }
        return shown.inner;
    };
    let mut over_time = false;
    let shown = ui.scope(|ui| {
        row.show(ui, cx, object, |ui, cx, value| {
            let mut changed = FormChange::default();
            if let [(_, only)] = keys.keys.as_mut_slice() {
                changed |= key_value(ui, cx, curve, held_schema, value, (0, only));
                over_time = controls::faded(ui, OVER_TIME).clicked();
            } else {
                let mark = if open { Mark::CaretUp } else { Mark::CaretDown };
                let said = format!("{} keys", keys.keys.len());
                if controls::marked(ui, mark, said).clicked() && !view.curves.remove(curve.path) {
                    view.curves.insert(curve.path.to_owned());
                }
            }
            if changed.is_some() {
                *value = keys.write();
            }
            changed
        })
    });
    let mut changed = shown.inner;
    let one = keys.keys.len() == 1;
    let key = key_path(curve, 0);
    let offers = FieldOffers {
        choice: one && curve.lets_choose(&keys.keys[0].1),
        keys: one,
    };
    over_time |= field_menu(ui, cx, shown.response.rect, &key, offers);
    if over_time {
        keys.begin_changing();
        view.curves.insert(curve.path.to_owned());
        object.insert(name.to_owned(), keys.write());
        changed = FormChange::at(curve.path);
    }
    if !open || changed.is_some() {
        return changed;
    }
    let value = object.get(name).cloned().unwrap_or_default();
    changed |= opened(ui, cx, curve, (held_schema, &value), &mut keys, view);
    if changed.is_some() {
        object.insert(name.to_owned(), keys.write());
    }
    changed
}

/// The strip of the keys over the run, a row for each, and how the value goes between them.
fn opened(
    ui: &mut Ui,
    cx: &mut FormCx,
    curve: &CurveField,
    (held_schema, value): (&Value, &Value),
    keys: &mut Keys,
    view: &mut EffectView,
) -> FormChange {
    let mut changed = FormChange::default();
    let lasts = curve.run.duration.0.max(0.01);
    let playhead = (view.playhead.0 - curve.run.delay.0).clamp(0.0, lasts);
    ui.label(face::small_faint("Changes while the layer lasts"));
    let marks: Vec<(f32, String)> = keys
        .keys
        .iter()
        .map(|(at, value)| (at * lasts, said(value, curve.holds)))
        .collect();
    let rows = [TimelineRow {
        name: curve.label,
        mark: Mark::Clock,
        open: false,
        seen: None,
        holds: TimelineHolds::Keys(&marks),
    }];
    let strip = Timeline {
        id: ui.id().with(("keys", curve.path)),
        lasts,
        playhead,
        rows: &rows,
    }
    .show(ui);
    shown::timeline(
        ui.ctx(),
        curve.path,
        (lasts, playhead),
        (&rows, &strip),
        |_| curve.path.to_owned(),
    );
    match strip.act {
        Some(TimelineAct::Seek(at)) => view.seek(Seconds(curve.run.delay.0 + at)),
        Some(TimelineAct::Key { key, at, .. }) => {
            keys.moved(key, at / lasts);
            changed = FormChange::at(curve.path);
        }
        _ => {}
    }
    let mut remove = None;
    let mut moved = None;
    for index in 0..keys.keys.len() {
        let (at, held) = &mut keys.keys[index];
        let choice = curve.lets_choose(held);
        let row = ui.horizontal_top(|ui| {
            let mut share = tidy(*at * 100.0);
            let field = NumberField::new((curve.path, index), &mut share)
                .range(0.0..=100.0)
                .unit("%");
            if field.width(MOMENT).show(ui) {
                moved = Some((index, share / 100.0));
            }
            let moment = format!("{} s", tidy(*at * lasts));
            ui.add_sized(
                [SECONDS, controls::CONTROL_HEIGHT],
                egui::Label::new(face::small_faint(moment)),
            );
            changed |= key_value(ui, cx, curve, held_schema, value, (index, held));
            controls::on_box_line(ui, |ui| {
                if controls::remove(ui, "Remove the key").clicked() {
                    remove = Some(index);
                }
            });
        });
        let offers = FieldOffers {
            choice,
            ..FieldOffers::default()
        };
        let key = key_path(curve, index);
        field_menu(ui, cx, row.response.rect, &key, offers);
    }
    if let Some((index, at)) = moved {
        keys.moved(index, at);
        changed = FormChange::at(curve.path);
    }
    if let Some(index) = remove {
        keys.keys.remove(index);
        changed = FormChange::at(curve.path);
    }
    ui.horizontal(|ui| {
        if controls::marked(ui, Mark::Plus, "Key").clicked() {
            keys.added(playhead / lasts, curve.holds);
            changed = FormChange::at(curve.path);
        }
        if curve.listed {
            return;
        }
        ui.label(face::small("Between keys"));
        let eases = schema::at_pointer(
            cx.root,
            held_schema,
            &with_ease(value, keys.ease),
            field!(VfxTrack<f32>, ease),
        );
        let words = eases.map_or(Vec::new(), |eases| schema::words_of(cx.root, eases));
        let titles: Vec<String> = words
            .iter()
            .map(|(word, about)| match about {
                Some(about) => about.trim_end_matches('.').to_lowercase(),
                None => schema::title(word),
            })
            .collect();
        let choices: Vec<Choice> = titles
            .iter()
            .map(|title| Choice { title, about: None })
            .collect();
        let read = |word: &str| read_or(&Value::String(word.to_owned()), VfxEase::default());
        let picked = words.iter().position(|(word, _)| read(word) == keys.ease);
        let shown = picked.map_or("", |picked| choices[picked].title);
        let (_, pressed) = control::dropdown(
            ui,
            "between keys",
            egui::RichText::new(shown),
            BETWEEN,
            &choices,
            picked,
        );
        if let Some(pressed) = pressed {
            keys.ease = read(&words[pressed].0);
            changed = FormChange::at(curve.path);
        }
    });
    ui.add_space(6.0);
    changed
}

/// Where the value holds that of its key at `index`.
fn key_within(curve: &CurveField, index: usize) -> String {
    if curve.listed {
        format!("/{index}/1")
    } else {
        format!("{}/{index}/1", field!(VfxTrack<f32>, keys))
    }
}

fn key_path(curve: &CurveField, index: usize) -> String {
    format!("{}{}", curve.path, key_within(curve, index))
}

/// The box of one key's value.
fn key_value(
    ui: &mut Ui,
    cx: &mut FormCx,
    curve: &CurveField,
    held_schema: &Value,
    value: &Value,
    (index, held): (usize, &mut Value),
) -> FormChange {
    let within = key_within(curve, index);
    let path = key_path(curve, index);
    if curve.holds == CurveHolds::Colours {
        return forms::as_type(ui, cx, held, &path, |ui, cx, held| {
            colour(ui, cx, held, curve.named, &path)
        });
    }
    let pair = within.rsplit_once('/').map_or("", |(pair, _)| pair);
    let cell = schema::at_pointer(cx.root, held_schema, value, pair)
        .and_then(|pair| schema::cells(cx.root, pair)?.into_iter().nth(1));
    let Some(cell) = cell else {
        return FormChange::default();
    };
    ui.scope(|ui| {
        ui.set_max_width(VALUE);
        forms::value(ui, cx, cell, held, &path)
    })
    .inner
}

const MOMENT: f32 = 74.0;
const SECONDS: f32 = 58.0;
const VALUE: f32 = 260.0;
const BETWEEN: f32 = 200.0;

fn with_ease(value: &Value, ease: VfxEase) -> Value {
    let mut value = value.clone();
    if let (Some(fields), Ok(ease)) = (value.as_object_mut(), serde_json::to_value(ease)) {
        let name = field!(VfxTrack<f32>, ease).trim_start_matches('/');
        fields.insert(name.to_owned(), ease);
    }
    value
}

fn channels(colour: &VfxColor) -> [f32; 5] {
    let [r, g, b] = match colour.color {
        ColorFill::Value(rgb) => rgb.0.map(f32::from),
        ColorFill::Param(_) => [255.0; 3],
    };
    [r, g, b, colour.alpha, colour.brightness]
}

fn read_or<T: DeserializeOwned>(value: &Value, or: T) -> T {
    serde_json::from_value(value.clone()).unwrap_or(or)
}

/// What a key says beside its mark.
fn said(value: &Value, holds: CurveHolds) -> String {
    if holds == CurveHolds::Colours {
        let colour = read_or(value, VfxColor::plain(Rgb::WHITE));
        return match colour.color {
            _ if colour.alpha == 0.0 => "see-through".to_owned(),
            ColorFill::Param(name) => name,
            ColorFill::Value(Rgb([r, g, b])) => format!("#{r:02x}{g:02x}{b:02x}"),
        };
    }
    let figure = |number: &Value| number.as_f64().map(words::figure);
    match value {
        Value::Array(numbers) => {
            let numbers: Vec<String> = numbers.iter().filter_map(figure).collect();
            numbers.join(", ")
        }
        number => figure(number).unwrap_or_default(),
    }
}

fn tidy(value: f32) -> f32 {
    (value * 1000.0).round() / 1000.0
}
