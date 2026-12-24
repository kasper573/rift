//! The row of a weather's spells: each a numbered chip, the chosen one with arrows to the spells
//! that may follow it, each arrow with its share and how likely that makes it.

use engine::core::units::Seconds;
use engine::field;
use engine::systems::area::weather::{NextSpell, Spell, SpellLength};
use ui::egui::{self, Align2, Color32, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use ui::face::TextRole;
use ui::glyph::{self, Icon, Mark, phosphor};
use ui::input::InputField;
use ui::{controls, field, ink, theme};

use crate::forms::{FormChange, FormCx};
use crate::keymap::EditorKey;
use crate::shown::{self, ShownSpell, ShownSpellArrow, ShownSpells};

/// What the page of the weather at a path keeps of its row of spells between frames.
#[derive(Clone, Default)]
pub(crate) struct SpellsView {
    /// The spell whose arrows and values show, by its place.
    pub chosen: usize,
    naming: Option<SpellNaming>,
    /// The chip carried to another place, by the place it came from.
    carried: Option<usize>,
}

/// A name being typed for a spell.
#[derive(Clone)]
struct SpellNaming {
    /// The spell renamed, by its place, or none for one that is new.
    of: Option<usize>,
    typed: String,
    /// How many spells there were and what the one renamed was called when the name was given:
    /// the box closes once the weather shows it was taken.
    given: Option<(usize, String)>,
}

impl SpellsView {
    pub(crate) fn of(ctx: &egui::Context, key: &str) -> SpellsView {
        ctx.data(|data| data.get_temp(SpellsView::id(key)))
            .unwrap_or_default()
    }

    pub(crate) fn keep(self, ctx: &egui::Context, key: &str) {
        ctx.data_mut(|data| data.insert_temp(SpellsView::id(key), self));
    }

    fn id(key: &str) -> Id {
        Id::new(("spells of", key))
    }
}

/// How long a spell lasts that is given followers before it says so, as *+ Spell* gives every
/// new one: 5 to 15 minutes.
pub(super) const LASTS: SpellLength = SpellLength {
    shortest: Seconds(300.0),
    longest: Seconds(900.0),
};

/// What stands for a spell: the sign of the heaviest weather it brings.
pub(super) fn icon_of(spell: &Spell) -> Icon {
    let bounds = spell.only_where.and_then(|bounds| bounds.warmth);
    let cold = bounds.is_some_and(|warmth| warmth.to.is_some() && warmth.from.is_none());
    let warm = bounds.is_some_and(|warmth| warmth.from.is_some() && warmth.to.is_none());
    Icon::regular(if spell.lightning > 0.0 {
        phosphor::LIGHTNING
    } else if spell.rain > 0.0 && cold {
        phosphor::SNOWFLAKE
    } else if spell.rain > 0.0 {
        phosphor::CLOUD_RAIN
    } else if warm {
        phosphor::FIRE
    } else if spell.clouds >= 0.5 {
        phosphor::CLOUD
    } else if spell.clouds > 0.0 {
        phosphor::CLOUD_SUN
    } else {
        phosphor::SUN
    })
}

/// The share of the spells that may follow `spell` that the one at `index` among them takes, in
/// per cent.
pub(super) fn per_cent(spell: &Spell, index: usize) -> f32 {
    let total: f32 = spell.next.iter().map(|next| next.share.max(0.0)).sum();
    if total <= 0.0 {
        return 0.0;
    }
    spell.next[index].share.max(0.0) / total * 100.0
}

/// Draws the row of `spells`, which stand at `at` of the weather's file, and does what is done to
/// it there.
pub(super) fn row(
    ui: &mut Ui,
    cx: &mut FormCx,
    spells: &mut Vec<Spell>,
    view: &mut SpellsView,
    at: &str,
) -> FormChange {
    view.chosen = view.chosen.min(spells.len().saturating_sub(1));
    let key = cx.row_key.clone().unwrap_or_default();
    let row_id = Id::new(("spells row", &key));
    let laid = lay(ui, spells, view.chosen);
    let (rect, _) = ui.allocate_exact_size(laid.size, Sense::hover());
    let focus = ui.interact(rect, row_id, Sense::focusable_noninteractive());
    focus.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "The weather's spells")
    });
    let chips: Vec<Rect> = (laid.chips.iter())
        .map(|chip| chip.translate(rect.min.to_vec2()))
        .collect();
    let painter = ui.painter_at(rect.expand(2.0));
    let arrows = arrows(&painter, spells, view.chosen, &chips);
    let mut act = None;
    let mut removes = None;
    for (index, (spell, chip)) in spells.iter().zip(&chips).enumerate() {
        let chosen = index == view.chosen;
        let pressed = ui.interact(*chip, row_id.with(index), Sense::CLICK | Sense::DRAG);
        pressed.widget_info(|| {
            let said = format!("Spell {}, {}", index + 1, spell.name);
            egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, chosen, said)
        });
        if pressed.clicked() || pressed.drag_started() {
            view.chosen = index;
            ui.memory_mut(|memory| memory.request_focus(row_id));
        }
        if pressed.drag_started() {
            view.carried = Some(index);
        }
        if pressed.drag_stopped()
            && let Some(from) = view.carried.take()
            && let Some(pointer) = ui.ctx().pointer_interact_pos()
            && let Some(to) = chips.iter().position(|chip| chip.contains(pointer))
            && to != from
        {
            act = Some(SpellAct::Move(from, to));
        }
        let lit = pressed.hovered() || view.carried == Some(index);
        paint_chip(&painter, *chip, (index, spell), chosen, lit);
        if chosen && focus.has_focus() {
            controls::focus_ring(&painter, chip.expand(2.0), controls::RADIUS);
        }
        if chosen && spells.len() > 1 {
            let cross = cross_of(*chip);
            let said = format!("Remove {}", spell.name);
            let remove = ui.interact(cross, row_id.with(("remove", index)), Sense::CLICK);
            remove.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
            let color = if remove.hovered() {
                ink::RUBRIC
            } else {
                ink::INK3
            };
            Mark::Cross.paint(&painter, cross.shrink(3.0), color);
            removes = Some(cross);
            if remove.on_hover_text(said).clicked() {
                act = Some(SpellAct::Remove(index));
            }
        }
    }
    if focus.has_focus() {
        act = act.or(keys(ui, row_id, spells, view));
    }
    let mut add = Rect::NOTHING;
    ui.horizontal(|ui| {
        let button = controls::marked(ui, Mark::Plus, "Spell");
        add = button.rect;
        if button.clicked() {
            view.naming = Some(SpellNaming {
                of: None,
                typed: String::new(),
                given: None,
            });
        }
        if focus.has_focus()
            && let Some(spell) = spells.get(view.chosen)
        {
            let moves = format!("moves {}", spell.name);
            controls::key_hint_text(ui, &EditorKey::Reorder.cap(), &moves);
        }
    });
    act = act.or(naming(ui, cx, spells, view, at));
    if act.is_none()
        && let Some(reason) = name_refused(cx, spells, at)
    {
        field::refusal(ui, &reason);
    }
    if shown::probed(ui.ctx()) {
        let told = spells.iter().zip(&chips).enumerate();
        shown::spells(
            ui.ctx(),
            ShownSpells {
                pointer: at.to_owned(),
                rect,
                spells: told
                    .map(|(index, (spell, chip))| ShownSpell {
                        name: spell.name.clone(),
                        rect: *chip,
                        chosen: index == view.chosen,
                        remove: removes.filter(|_| index == view.chosen),
                    })
                    .collect(),
                arrows,
                add,
                focused: focus.has_focus(),
            },
        );
    }
    match act {
        Some(act) => {
            let changed = FormChange::at(&act.changes(at, spells));
            act.apply(spells, view);
            changed
        }
        None => FormChange::default(),
    }
}

/// What was done to the row of spells.
enum SpellAct {
    Move(usize, usize),
    Remove(usize),
    Rename(usize, String),
    Add(String),
}

impl SpellAct {
    /// Where the act changes the spells at `at`: a name given stands at its spell's name, where
    /// the game's refusal of it lands.
    fn changes(&self, at: &str, spells: &[Spell]) -> String {
        match self {
            SpellAct::Rename(index, _) => name_at(at, *index),
            SpellAct::Add(_) => name_at(at, spells.len()),
            SpellAct::Move(..) | SpellAct::Remove(_) => at.to_owned(),
        }
    }

    fn apply(self, spells: &mut Vec<Spell>, view: &mut SpellsView) {
        match self {
            SpellAct::Move(from, to) => {
                let moved = spells.remove(from);
                spells.insert(to, moved);
                view.chosen = to;
            }
            SpellAct::Remove(index) => {
                let gone = spells.remove(index);
                for spell in spells.iter_mut() {
                    spell.next.retain(|next| next.spell != gone.name);
                }
                view.chosen = index.min(spells.len().saturating_sub(1));
            }
            SpellAct::Rename(index, name) => {
                let before = std::mem::replace(&mut spells[index].name, name.clone());
                let follows = spells.iter_mut().flat_map(|spell| &mut spell.next);
                for next in follows.filter(|next| next.spell == before) {
                    next.spell.clone_from(&name);
                }
            }
            SpellAct::Add(name) => {
                let chosen = &mut spells[view.chosen];
                chosen.next.push(NextSpell {
                    spell: name.clone(),
                    share: 1.0,
                });
                chosen.lasts.get_or_insert(LASTS);
                let back = NextSpell {
                    spell: chosen.name.clone(),
                    share: 1.0,
                };
                let wind = chosen.wind;
                spells.push(Spell {
                    name,
                    wind,
                    clouds: 0.0,
                    water: 0.0,
                    rain: 0.0,
                    lightning: 0.0,
                    lasts: Some(LASTS),
                    next: vec![back],
                    only_where: None,
                });
            }
        }
    }
}

/// What the keys do to the row while it has them: the arrows choose, and move with the reorder
/// key held; the rename key names the chosen spell, and the delete key removes it.
fn keys(ui: &Ui, row_id: Id, spells: &[Spell], view: &mut SpellsView) -> Option<SpellAct> {
    let filter = egui::EventFilter {
        horizontal_arrows: true,
        vertical_arrows: true,
        ..egui::EventFilter::default()
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(row_id, filter));
    let chosen = view.chosen;
    if let Some([_, down]) = ui.input_mut(|input| EditorKey::Reorder.take_arrow(input)) {
        let to = chosen.checked_add_signed(down as isize)?;
        return (to < spells.len()).then_some(SpellAct::Move(chosen, to));
    }
    let step = ui.input_mut(|input| {
        i32::from(input.consume_key(Modifiers::NONE, Key::ArrowRight))
            - i32::from(input.consume_key(Modifiers::NONE, Key::ArrowLeft))
    });
    if let Some(to) = chosen.checked_add_signed(step as isize)
        && to < spells.len()
    {
        view.chosen = to;
    }
    if ui.input_mut(|input| EditorKey::Rename.consume(input)) {
        view.naming = Some(SpellNaming {
            of: Some(chosen),
            typed: spells[chosen].name.clone(),
            given: None,
        });
    }
    let gone = ui.input_mut(|input| EditorKey::Delete.consume(input));
    (gone && spells.len() > 1).then_some(SpellAct::Remove(chosen))
}

/// The box a spell's name is typed in, for a new one or one renamed: it stays until the weather
/// takes the name, and keeps the keys when the game refuses it.
fn naming(
    ui: &mut Ui,
    cx: &mut FormCx,
    spells: &[Spell],
    view: &mut SpellsView,
    at: &str,
) -> Option<SpellAct> {
    let mut naming = view.naming.take()?;
    if naming.of.is_some_and(|index| index >= spells.len()) {
        return None;
    }
    if let Some((count, before)) = &naming.given {
        let taken = match naming.of {
            Some(index) => spells[index].name != *before,
            None => spells.len() > *count,
        };
        if taken {
            forget_names(cx, spells, at);
            return None;
        }
    }
    let refused = name_refused(cx, spells, at).is_some() && naming.given.take().is_some();
    let mut act = None;
    let mut left = false;
    ui.horizontal(|ui| {
        let said = match naming.of {
            Some(index) => format!("Rename {}", spells[index].name),
            None => "Name of the spell".to_owned(),
        };
        let id = Id::new(("spell name", &cx.row_key));
        let typed = InputField::new(&mut naming.typed)
            .id(id)
            .hint(&said)
            .width(NAME)
            .show(ui);
        let confirmed = typed.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
        let name = naming.typed.trim().to_owned();
        if confirmed && !name.is_empty() {
            let before = naming.of.map(|index| spells[index].name.clone());
            naming.given = Some((spells.len(), before.clone().unwrap_or_default()));
            act = match naming.of {
                Some(index) if before.as_deref() != Some(name.as_str()) => {
                    Some(SpellAct::Rename(index, name))
                }
                Some(_) => None,
                None => Some(SpellAct::Add(name)),
            };
            left = act.is_none();
        } else if refused {
            // The box still counts as having lost the keys to the key that gave the name.
            typed.request_focus();
        } else if naming.given.is_none() {
            if typed.lost_focus() {
                left = true;
            } else if !typed.has_focus() {
                typed.request_focus();
            }
        }
    });
    // A name given anew is refused anew or not at all, and a box left takes its refusal along.
    if left || act.is_some() {
        forget_names(cx, spells, at);
    }
    if !left {
        view.naming = Some(naming);
    }
    act
}

/// Why the game refuses a name given to one of the spells at `at`: it says so at the later of
/// two spells that share a name, whichever was named, and at a new spell's place for one that
/// was never taken in.
fn name_refused(cx: &FormCx, spells: &[Spell], at: &str) -> Option<String> {
    (0..=spells.len())
        .find_map(|index| cx.wrong_at(&name_at(at, index)))
        .map(str::to_owned)
}

fn forget_names(cx: &mut FormCx, spells: &[Spell], at: &str) {
    for index in 0..=spells.len() {
        cx.forget(&name_at(at, index));
    }
}

/// Where the name of the spell at `index` of the spells at `at` stands.
fn name_at(at: &str, index: usize) -> String {
    format!("{at}/{index}{}", field!(Spell, name))
}

const NAME: f32 = 220.0;

/// Where each chip of the row stands, from the row's own corner, and how much room the row takes.
struct LaidSpells {
    chips: Vec<Rect>,
    size: Vec2,
}

fn lay(ui: &Ui, spells: &[Spell], chosen: usize) -> LaidSpells {
    let room = ui.available_width();
    let columns = ((room / CELL).floor() as usize).clamp(1, 3);
    let cell = room / columns as f32;
    let chips = spells.iter().enumerate().map(|(index, spell)| {
        let text = chip_text(index, spell);
        let words = ui::paint::text_size(ui.ctx(), &text, TextRole::Body.font_id());
        let cross = if index == chosen && spells.len() > 1 {
            CROSS
        } else {
            0.0
        };
        let width = (PAD + ICON + GAP + words.x + cross + PAD).min(cell - 24.0);
        let column = index % columns;
        let left = column as f32 * cell;
        // The first of a row stands at its start and the last at its end, so the arrows
        // between them have the most room.
        let middle = if column == 0 {
            left + width / 2.0
        } else if column + 1 == columns {
            left + cell - width / 2.0
        } else {
            left + cell / 2.0
        };
        let middle = Pos2::new(middle, (index / columns) as f32 * ROW + ROW / 2.0);
        Rect::from_center_size(middle, Vec2::new(width, controls::CONTROL_HEIGHT))
    });
    LaidSpells {
        chips: chips.collect(),
        size: Vec2::new(room, spells.len().div_ceil(columns).max(1) as f32 * ROW),
    }
}

const CELL: f32 = 170.0;
// A chip's row leaves a band over and under it for what the arrows say.
const ROW: f32 = 72.0;
const PAD: f32 = 8.0;
const ICON: f32 = 16.0;
const GAP: f32 = 6.0;
const CROSS: f32 = 20.0;

fn chip_text(index: usize, spell: &Spell) -> String {
    format!("{} {}", index + 1, spell.name)
}

fn cross_of(chip: Rect) -> Rect {
    Rect::from_center_size(
        Pos2::new(chip.right() - PAD - 5.0, chip.center().y),
        Vec2::splat(16.0),
    )
}

fn paint_chip(
    painter: &egui::Painter,
    chip: Rect,
    (index, spell): (usize, &Spell),
    chosen: bool,
    lit: bool,
) {
    let (fill, edge) = match (chosen, lit) {
        (true, _) => (ink::wash(ink::CREAM, 0.9), Stroke::new(2.0, ink::RUBRIC)),
        (false, true) => (ink::ink_wash(0.08), Stroke::new(1.0, ink::INK2)),
        (false, false) => (ink::ink_wash(0.04), Stroke::new(1.0, theme::BORDER)),
    };
    painter.rect(chip, controls::RADIUS, fill, edge, egui::StrokeKind::Inside);
    let sign = Rect::from_center_size(
        Pos2::new(chip.left() + PAD + ICON / 2.0, chip.center().y),
        Vec2::splat(ICON),
    );
    icon_of(spell).paint(painter, sign, ink::INK2);
    let room = Rect::from_min_max(
        Pos2::new(sign.right() + GAP, chip.top()),
        Pos2::new(chip.right() - PAD, chip.bottom()),
    );
    painter.with_clip_rect(room).text(
        Pos2::new(room.left(), chip.center().y),
        Align2::LEFT_CENTER,
        chip_text(index, spell),
        TextRole::Body.font_id(),
        ink::INK,
    );
}

/// The arrows from the chosen spell to each that may follow it, a likelier one thicker: a short
/// one arriving at each follower from the chosen spell's side, its share and per cent beside it
/// in the band over or under the follower, so that nothing drawn for one spell crosses another.
fn arrows(
    painter: &egui::Painter,
    spells: &[Spell],
    chosen: usize,
    chips: &[Rect],
) -> Vec<ShownSpellArrow> {
    let Some(spell) = spells.get(chosen) else {
        return Vec::new();
    };
    let from = chips[chosen];
    let mut told = Vec::new();
    for (index, next) in spell.next.iter().enumerate() {
        let Some(to) = spells.iter().position(|other| other.name == next.spell) else {
            continue;
        };
        let likely = per_cent(spell, index);
        let said = format!("{} · {} %", next.share, likely.round());
        let stroke = Stroke::new(1.0 + 2.0 * likely / 100.0, ARROW);
        let label = if to == chosen {
            turn_back(painter, from, stroke, &said)
        } else {
            arrives(painter, from, chips[to], stroke, &said)
        };
        told.push(ShownSpellArrow {
            to,
            share: next.share,
            per_cent: likely,
            rect: label,
        });
    }
    told
}

const ARROW: Color32 = ink::INK2;
/// How long the arrow arriving at a follower is.
const ARRIVES: f32 = 16.0;
/// How far from a chip's edge the middle of what is said in its band lies.
const SAID_OFF: f32 = 9.0;

/// The arrow arriving at the follower `to` from the side of the chosen spell `from`, saying
/// `said` in the follower's band that faces the chosen spell. Where it says it.
fn arrives(painter: &egui::Painter, from: Rect, to: Rect, stroke: Stroke, said: &str) -> Rect {
    let lands = edge_toward(to, from);
    let along = (to.center() - from.center()).normalized();
    let tail = lands - along * ARRIVES;
    glyph::arrow(painter, tail, lands, stroke, false);
    let level = if to.center().y < from.center().y {
        to.bottom() + SAID_OFF
    } else {
        to.top() - SAID_OFF
    };
    // An arrow that lands on the follower's top or bottom stands in the band the words are in:
    // they go beside it, on the side it comes from, or the side with room when it comes straight.
    let in_band = (lands.y - to.center().y).abs() > to.height() / 2.0;
    let words_right = match along.x {
        x if x < -0.05 => true,
        x if x > 0.05 => false,
        _ => tail.x < painter.clip_rect().center().x,
    };
    let (at, anchored) = if !in_band {
        (Pos2::new(tail.x, level), Align2::CENTER_CENTER)
    } else if words_right {
        (
            Pos2::new(tail.x.max(lands.x) + 8.0, level),
            Align2::LEFT_CENTER,
        )
    } else {
        (
            Pos2::new(tail.x.min(lands.x) - 8.0, level),
            Align2::RIGHT_CENTER,
        )
    };
    painter.text(at, anchored, said, TextRole::Small.font_id(), ink::INK2)
}

/// The arrow of a spell that may follow itself: out of its chip's top and back in.
fn turn_back(painter: &egui::Painter, chip: Rect, stroke: Stroke, said: &str) -> Rect {
    let (out, back) = (
        Pos2::new(chip.center().x - 14.0, chip.top()),
        Pos2::new(chip.center().x + 14.0, chip.top()),
    );
    let rise = Vec2::new(0.0, -8.0);
    painter.line_segment([out, out + rise], stroke);
    painter.line_segment([out + rise, back + rise], stroke);
    glyph::arrow(painter, back + rise, back, stroke, false);
    painter.text(
        Pos2::new(chip.center().x, chip.top() - 16.0),
        Align2::CENTER_CENTER,
        said,
        TextRole::Small.font_id(),
        ink::INK2,
    )
}

/// Where a line from the middle of `from` to the middle of `to` leaves `from`, a little clear of
/// its edge.
fn edge_toward(from: Rect, to: Rect) -> Pos2 {
    let toward = to.center() - from.center();
    if toward.length() <= f32::EPSILON {
        return from.center();
    }
    let half = from.size() / 2.0 + Vec2::splat(4.0);
    let reach =
        (half.x / toward.x.abs().max(f32::EPSILON)).min(half.y / toward.y.abs().max(f32::EPSILON));
    from.center() + toward * reach
}
