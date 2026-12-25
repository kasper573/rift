//! A weather's page: its row of spells, the chosen spell's values and what may follow it. How its
//! rain, snow and lightning look and sound is added by name.

use engine::core::math::Within;
use engine::core::units::{Celsius, Seconds};
use engine::systems::area::weather::{NextSpell, Spell, SpellBounds, SpellLength, WeatherDef};
use engine::{field, field_name, field_names};
use serde_json::{Map, Value};
use ui::egui::{self, Ui};
use ui::field::{Choice, FieldRow, FieldState};
use ui::glyph::Mark;
use ui::input::{NumberField, SliderField};
use ui::list_row::RowMarks;
use ui::{controls, face, field as control, list_row, sheet, tab_stop, theme};

use super::spells::{self, LASTS, SpellsView};
use crate::forms::{self, FormChange, FormCx, PageTerms, Standing};
use crate::shown::{self, ShownList, ShownListRow};

pub(super) fn terms() -> PageTerms {
    PageTerms {
        first: field_names!(WeatherDef, spells),
        tucked: field_names!(WeatherDef, rain, snow, lightning, turns, patches),
        begin_empty: field_names!(WeatherDef, patches),
        drawn: vec![(field_name!(WeatherDef, spells), all_spells)],
        ..PageTerms::default()
    }
}

/// The spell of the weather at `key` whose values its page shows, by its place.
pub(crate) fn chosen_spell(ctx: &egui::Context, key: &str) -> usize {
    SpellsView::of(ctx, key).chosen
}

/// The weather's spells: their row, the chosen one's values and what may follow it.
fn all_spells(ui: &mut Ui, cx: &mut FormCx, object: &mut Map<String, Value>) -> FormChange {
    let at = field!(WeatherDef, spells);
    let name = field_name!(WeatherDef, spells);
    let mut held = object.get(name).cloned().unwrap_or(Value::Null);
    let changed = forms::as_type::<Vec<Spell>>(ui, cx, &mut held, at, |ui, cx, spells| {
        show(ui, cx, spells, at)
    });
    if changed.is_some() {
        object.insert(name.to_owned(), held);
    }
    changed
}

fn show(ui: &mut Ui, cx: &mut FormCx, spells: &mut Vec<Spell>, at: &str) -> FormChange {
    let key = cx.row_key.clone().unwrap_or_default();
    let mut view = SpellsView::of(ui.ctx(), &key);
    heading(ui, cx, "Spells");
    forms::error_line(ui, cx, at);
    let mut changed = spells::row(ui, cx, spells, &mut view, at);
    let chosen = view.chosen.min(spells.len().saturating_sub(1));
    view.keep(ui.ctx(), &key);
    if spells.is_empty() {
        return changed;
    }
    let spell_at = format!("{at}/{chosen}");
    heading(ui, cx, &spells[chosen].name.clone());
    changed |= tab_stop::group(ui, "the spell's values", |ui| {
        values(ui, cx, &mut spells[chosen], &spell_at)
    });
    heading(ui, cx, "What follows");
    changed |= follows(ui, cx, spells, chosen, &spell_at);
    ui.add_space(6.0);
    changed
}

fn heading(ui: &mut Ui, cx: &mut FormCx, title: &str) {
    let top = ui.cursor().min;
    sheet::section(ui, title);
    cx.heading(title, top);
}

/// A row of one of the chosen spell's values at `path`, `said` for a probe, with `control` beside
/// its name: whether that changed the value. The rows stand two abreast, so each keeps to half
/// the page.
fn value_row(
    ui: &mut Ui,
    cx: &mut FormCx,
    (label, about): (&str, &str),
    path: &str,
    said: String,
    control: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    let refused = cx.wrong_at(path).map(str::to_owned);
    let mut changed = false;
    let row = ui.horizontal(|ui| {
        named(ui, label, about);
        changed = control(ui);
    });
    if let Some(reason) = &refused {
        control::refusal(ui, reason);
    }
    let stands = Standing::Set { off: false };
    let shown = control::FieldShown {
        rect: row.response.rect,
        beside: control::Beside::default(),
    };
    forms::report(ui, cx, (label, &stands, path), Some(said), &shown);
    changed
}

/// The name of one of a spell's values, before its control, saying what it is for when pointed
/// at, and the room the control has after it.
fn named(ui: &mut Ui, label: &str, about: &str) {
    ui.spacing_mut().item_spacing.x = 6.0;
    ui.spacing_mut().slider_width = SLIDER;
    let size = egui::vec2(NAMES, controls::CONTROL_HEIGHT);
    let (rect, name) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        label,
        ui::face::TextRole::Body.font_id(),
        ui::ink::INK,
    );
    name.on_hover_text(about);
}

const NAMES: f32 = 72.0;
const SLIDER: f32 = 88.0;

/// The values of the chosen spell, in two columns: the wind, the clouds and the rain on one side,
/// how long it lasts, how heavy the clouds are and the lightning on the other.
fn values(ui: &mut Ui, cx: &mut FormCx, spell: &mut Spell, at: &str) -> FormChange {
    let mut changed = None;
    let mut touched = |at: String, did: bool| {
        if did {
            changed.get_or_insert(at);
        }
    };
    ui.columns(2, |columns| {
        let [left, right] = columns else {
            return;
        };
        let path = format!("{at}{}", field!(Spell, wind));
        let said = format!(
            "{} ° · force {}",
            spell.wind.direction.0, spell.wind.strength
        );
        let about = "Where it blows toward, clockwise from north, and its force from 0 to 1.";
        let did = value_row(left, cx, ("Wind", about), &path, said, |ui| {
            let turned = NumberField::new((&path, "direction"), &mut spell.wind.direction.0)
                .range(0.0..=360.0)
                .unit("°")
                .width(BOX)
                .show(ui);
            ui.label(theme::muted("force"));
            let blown = NumberField::new((&path, "force"), &mut spell.wind.strength)
                .range(0.0..=1.0)
                .width(BOX)
                .show(ui);
            turned || blown
        });
        touched(path, did);

        let path = format!("{at}{}", field!(Spell, lasts));
        let did = lasts_row(right, cx, &mut spell.lasts, &path);
        touched(path, did);

        let sliders: [(&str, &str, &str, &mut f32); 2] = [
            (
                "Clouds",
                "How much of the sky they cover.",
                field!(Spell, clouds),
                &mut spell.clouds,
            ),
            (
                "Water",
                "How heavy the clouds are, from white to storm grey.",
                field!(Spell, water),
                &mut spell.water,
            ),
        ];
        for ((label, about, field, value), ui) in sliders.into_iter().zip([&mut *left, &mut *right])
        {
            let path = format!("{at}{field}");
            let said = value.to_string();
            let did = value_row(ui, cx, (label, about), &path, said, |ui| {
                SliderField::new(&path, value, 0.0..=1.0).show(ui)
            });
            touched(path, did);
        }

        let numbers: [(&str, &str, &str, &mut f32, f32); 2] = [
            (
                "Rain",
                "From none at 0 to a cloudburst at 1.",
                field!(Spell, rain),
                &mut spell.rain,
                1.0,
            ),
            (
                "Lightning",
                "Strikes a minute.",
                field!(Spell, lightning),
                &mut spell.lightning,
                60.0,
            ),
        ];
        for ((label, about, field, value, most), ui) in numbers.into_iter().zip([left, right]) {
            let path = format!("{at}{field}");
            let said = if *value == 0.0 {
                "none".to_owned()
            } else {
                value.to_string()
            };
            let did = value_row(ui, cx, (label, about), &path, said, |ui| {
                NumberField::new(&path, value)
                    .range(0.0..=most)
                    .width(BOX)
                    .show(ui)
            });
            touched(path, did);
        }
    });
    let path = format!("{at}{}", field!(Spell, only_where));
    let did = only_where(ui, cx, &mut spell.only_where, &path);
    touched(path, did);
    FormChange(changed)
}

const BOX: f32 = 56.0;

/// How long the spell lasts at the least and the most, in minutes on screen and seconds in its
/// file; one that says nothing lasts for good.
fn lasts_row(ui: &mut Ui, cx: &mut FormCx, lasts: &mut Option<SpellLength>, path: &str) -> bool {
    let said = match lasts {
        Some(lasts) => format!(
            "{} to {} min",
            minutes(lasts.shortest),
            minutes(lasts.longest)
        ),
        None => "for good".to_owned(),
    };
    let refused = [format!("{path}/0"), format!("{path}/1"), path.to_owned()]
        .iter()
        .find_map(|at| cx.wrong_at(at).map(str::to_owned));
    let mut changed = false;
    let mut mark = None;
    let row = ui.horizontal(|ui| {
        named(
            ui,
            "Lasts",
            "How long it holds before another follows, at the least and the most.",
        );
        match lasts {
            Some(length) => {
                let (mut least, mut most) = (minutes(length.shortest), minutes(length.longest));
                changed |= NumberField::new((path, "least"), &mut least)
                    .range(0.0..=MOST_MINUTES)
                    .width(BOX)
                    .show(ui);
                ui.label(theme::muted("to"));
                changed |= NumberField::new((path, "most"), &mut most)
                    .range(0.0..=MOST_MINUTES)
                    .unit("min")
                    .width(BOX + 24.0)
                    .show(ui);
                if changed {
                    *length = SpellLength {
                        shortest: Seconds(least * 60.0),
                        longest: Seconds(most * 60.0),
                    };
                }
                let off = controls::remove(ui, "Lasts for good");
                mark = Some(off.rect);
                if off.clicked() {
                    *lasts = None;
                    changed = true;
                }
            }
            None => {
                if control::blank(ui, "for good", "Say how long it lasts").clicked() {
                    *lasts = Some(LASTS);
                    changed = true;
                }
            }
        }
    });
    if let Some(reason) = &refused {
        control::refusal(ui, reason);
    }
    let stands = match lasts {
        Some(_) => Standing::Set { off: true },
        None => Standing::Empty,
    };
    let shown = control::FieldShown {
        rect: row.response.rect,
        beside: control::Beside {
            mark,
            ..control::Beside::default()
        },
    };
    forms::report(ui, cx, ("Lasts", &stands, path), Some(said), &shown);
    changed
}

/// The longest a spell is told to last: a week.
const MOST_MINUTES: f32 = 10_080.0;

fn minutes(length: Seconds) -> f32 {
    (length.0 / 60.0 * 100.0).round() / 100.0
}

/// One bound of where a spell may come.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bound {
    Warmer,
    Colder,
    Wetter,
    Drier,
}

impl Bound {
    const ALL: [Bound; 4] = [Bound::Warmer, Bound::Colder, Bound::Wetter, Bound::Drier];

    fn title(self) -> &'static str {
        match self {
            Bound::Warmer => "Warmer than",
            Bound::Colder => "Colder than",
            Bound::Wetter => "Wetter than",
            Bound::Drier => "Drier than",
        }
    }

    fn about(self) -> &'static str {
        match self {
            Bound::Warmer | Bound::Colder => "The air at the ground, in °C.",
            Bound::Wetter | Bound::Drier => "The ground, from 0 dry to 1 soaked.",
        }
    }

    /// Where in the spell's bounds it is written.
    fn pointer(self) -> String {
        let (field, end) = match self {
            Bound::Warmer => (field!(SpellBounds, warmth), 0),
            Bound::Colder => (field!(SpellBounds, warmth), 1),
            Bound::Wetter => (field!(SpellBounds, wetness), 0),
            Bound::Drier => (field!(SpellBounds, wetness), 1),
        };
        format!("{field}/{end}")
    }

    fn of(self, bounds: &SpellBounds) -> Option<f32> {
        match self {
            Bound::Warmer => bounds.warmth?.from.map(|warmth| warmth.0),
            Bound::Colder => bounds.warmth?.to.map(|warmth| warmth.0),
            Bound::Wetter => bounds.wetness?.from,
            Bound::Drier => bounds.wetness?.to,
        }
    }

    fn set(self, bounds: &mut SpellBounds, value: Option<f32>) {
        let open = Within {
            from: None,
            to: None,
        };
        let warmth = bounds.warmth.get_or_insert(open);
        match self {
            Bound::Warmer => warmth.from = value.map(Celsius),
            Bound::Colder => warmth.to = value.map(Celsius),
            Bound::Wetter | Bound::Drier => {}
        }
        if warmth.from.is_none() && warmth.to.is_none() {
            bounds.warmth = None;
        }
        let open = Within {
            from: None,
            to: None,
        };
        let wetness = bounds.wetness.get_or_insert(open);
        match self {
            Bound::Wetter => wetness.from = value,
            Bound::Drier => wetness.to = value,
            Bound::Warmer | Bound::Colder => {}
        }
        if wetness.from.is_none() && wetness.to.is_none() {
            bounds.wetness = None;
        }
    }

    /// What a bound starts at when it is added, and between what it may lie.
    fn starts(self) -> (f32, std::ops::RangeInclusive<f32>) {
        match self {
            Bound::Warmer => (20.0, -100.0..=100.0),
            Bound::Colder => (0.0, -100.0..=100.0),
            Bound::Wetter => (0.5, 0.0..=1.0),
            Bound::Drier => (0.5, 0.0..=1.0),
        }
    }
}

/// *Only where it is…*: the land the spell keeps to, a row for each bound it has and what adds
/// another.
fn only_where(
    ui: &mut Ui,
    cx: &mut FormCx,
    only_where: &mut Option<SpellBounds>,
    path: &str,
) -> bool {
    let mut bounds = only_where.unwrap_or(SpellBounds {
        warmth: None,
        wetness: None,
    });
    let mut changed = false;
    for bound in Bound::ALL {
        let Some(mut value) = bound.of(&bounds) else {
            continue;
        };
        let at = format!("{path}{}", bound.pointer());
        let refused = cx.wrong_at(&at).map(str::to_owned);
        let mut typed = false;
        let shown = FieldRow {
            label: bound.title(),
            about: Some(bound.about()),
            state: FieldState::Set { off: true },
            refused: refused.as_deref(),
            width: Some(BOX + 24.0),
            room: cx.room,
        }
        .show(ui, |ui| {
            let (_, range) = bound.starts();
            typed = NumberField::new(&at, &mut value).range(range).show(ui);
        });
        let stands = Standing::Set { off: true };
        let told = (bound.title(), &stands, at.as_str());
        forms::report(ui, cx, told, Some(value.to_string()), &shown);
        if shown.beside.act.is_some() {
            bound.set(&mut bounds, None);
            changed = true;
        } else if typed {
            bound.set(&mut bounds, Some(value));
            changed = true;
        }
    }
    let unset: Vec<Bound> = (Bound::ALL.into_iter())
        .filter(|bound| bound.of(&bounds).is_none())
        .collect();
    if !unset.is_empty() {
        let button = list_row::adder(ui, true, "Only where it is…");
        let mut picked = None;
        egui::Popup::menu(&button).show(|ui| {
            for bound in &unset {
                if ui::menu::line(ui, bound.title(), bound.about(), None, false).clicked() {
                    picked = Some(*bound);
                    ui.close();
                }
            }
        });
        if let Some(bound) = picked {
            bound.set(&mut bounds, Some(bound.starts().0));
            changed = true;
        }
    }
    if changed {
        let none = bounds.warmth.is_none() && bounds.wetness.is_none();
        *only_where = (!none).then_some(bounds);
    }
    changed
}

/// *What follows*: the spells that may follow the chosen one, each with its share and what that
/// makes of a hundred, and what adds another. They have no order.
fn follows(
    ui: &mut Ui,
    cx: &mut FormCx,
    spells: &mut [Spell],
    chosen: usize,
    at: &str,
) -> FormChange {
    let next_at = format!("{at}{}", field!(Spell, next));
    forms::error_line(ui, cx, &next_at);
    let names: Vec<String> = spells.iter().map(|spell| spell.name.clone()).collect();
    let icons: Vec<_> = spells.iter().map(spells::icon_of).collect();
    let choices: Vec<Choice> = (names.iter())
        .map(|name| Choice {
            title: name,
            about: None,
        })
        .collect();
    let per_cents: Vec<f32> = (0..spells[chosen].next.len())
        .map(|index| spells::per_cent(&spells[chosen], index))
        .collect();
    let spell = &mut spells[chosen];
    let mut changed = None;
    let mut removed = None;
    let mut rows = Vec::new();
    if spell.next.is_empty() {
        ui.label(face::small_faint("Nothing follows it: it stays for good."));
    }
    tab_stop::group(ui, "what follows", |ui| {
        for (index, next) in spell.next.iter_mut().enumerate() {
            let row_at = format!("{next_at}/{index}");
            let named = names.iter().position(|name| *name == next.spell);
            let row = ui.horizontal(|ui| {
                let shown = match named {
                    Some(named) => {
                        let mut job = egui::text::LayoutJob::default();
                        let sign = icons[named].text(14.0);
                        sign.append_to(
                            &mut job,
                            ui.style(),
                            egui::FontSelection::Default,
                            egui::Align::Center,
                        );
                        face::body(format!("  {}", next.spell)).append_to(
                            &mut job,
                            ui.style(),
                            egui::FontSelection::Default,
                            egui::Align::Center,
                        );
                        egui::WidgetText::from(job)
                    }
                    None => egui::WidgetText::from(face::body(next.spell.as_str())),
                };
                let said = format!("Spell that follows, {}", next.spell);
                let picked = spell_dropdown(ui, &said, shown, &choices, named);
                if let Some(picked) = picked.filter(|picked| Some(*picked) != named) {
                    next.spell.clone_from(&names[picked]);
                    changed.get_or_insert(format!("{row_at}{}", field!(NextSpell, spell)));
                }
                ui.label(theme::muted("share"));
                let shared = NumberField::new((&row_at, "share"), &mut next.share)
                    .range(0.0..=1000.0)
                    .width(BOX)
                    .show(ui);
                if shared {
                    changed.get_or_insert(format!("{row_at}{}", field!(NextSpell, share)));
                }
                let (percent, _) =
                    ui.allocate_exact_size(egui::vec2(PER_CENT, 20.0), egui::Sense::hover());
                ui.painter().text(
                    percent.left_center(),
                    egui::Align2::LEFT_CENTER,
                    format!("{} %", per_cents[index].round()),
                    ui::face::TextRole::Body.font_id(),
                    ui::ink::INK2,
                );
                let (cross, _) =
                    ui.allocate_exact_size(egui::Vec2::splat(18.0), egui::Sense::hover());
                cross
            });
            let cross = row.inner;
            let remove = ui.interact(
                cross,
                ui.id().with(("unfollow", index)),
                egui::Sense::click(),
            );
            let said = format!("Remove {}", next.spell);
            remove.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
            let pointed = ui.rect_contains_pointer(row.response.rect) || remove.has_focus();
            if pointed {
                let color = if remove.hovered() {
                    ui::ink::RUBRIC
                } else {
                    ui::ink::INK3
                };
                Mark::Cross.paint(ui.painter(), cross.shrink(3.0), color);
            }
            if remove.clicked() {
                removed = Some(index);
            }
            for end in [field!(NextSpell, spell), field!(NextSpell, share)] {
                forms::error_line(ui, cx, &format!("{row_at}{end}"));
            }
            let stands = Standing::Set { off: true };
            let said = format!(
                "{} · share {} · {} %",
                next.spell,
                next.share,
                per_cents[index].round()
            );
            let shown = control::FieldShown {
                rect: row.response.rect,
                beside: control::Beside {
                    mark: Some(cross),
                    ..control::Beside::default()
                },
            };
            forms::report(
                ui,
                cx,
                ("Follows", &stands, &row_at),
                Some(said.clone()),
                &shown,
            );
            rows.push(ShownListRow {
                pointer: row_at,
                said,
                rect: row.response.rect,
                open: None,
                marked: false,
                marks: RowMarks {
                    remove: Some(cross),
                    ..RowMarks::default()
                },
                step: None,
            });
        }
    });
    if let Some(index) = removed {
        spell.next.remove(index);
        changed = Some(next_at.clone());
    }
    let unlisted = names
        .iter()
        .find(|name| spell.next.iter().all(|next| next.spell != **name))
        .or(names.first());
    let add = list_row::adder(ui, unlisted.is_some(), "Next spell");
    if add.clicked()
        && let Some(name) = unlisted
    {
        spell.next.push(NextSpell {
            spell: name.clone(),
            share: 1.0,
        });
        spell.lasts.get_or_insert(LASTS);
        changed = Some(next_at.clone());
    }
    if shown::probed(ui.ctx()) {
        shown::list(
            ui.ctx(),
            ShownList {
                pointer: next_at.clone(),
                heading: "What follows".to_owned(),
                rows,
                add: Some(add.rect),
            },
        );
    }
    FormChange(changed)
}

const PER_CENT: f32 = 44.0;

fn spell_dropdown(
    ui: &mut Ui,
    said: &str,
    shown: egui::WidgetText,
    choices: &[Choice],
    picked: Option<usize>,
) -> Option<usize> {
    let mut chosen = None;
    ui.scope(|ui| {
        ui.set_width(FOLLOWER);
        let button = controls::dropdown(ui, shown);
        button.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, true, said));
        egui::Popup::menu(&button).show(|ui| {
            for (index, choice) in choices.iter().enumerate() {
                let lit = picked == Some(index);
                if ui.selectable_label(lit, choice.title).clicked() {
                    chosen = Some(index);
                    ui.close();
                }
            }
        });
    });
    chosen
}

const FOLLOWER: f32 = 170.0;
