use bevy::prelude::*;
use ui::egui::emath::GuiRounding;
use ui::egui::{self, Align, Align2, Color32, Id, Order, Pos2, Rect, Sense, Ui, UiBuilder, Vec2};
use ui::face::{Face, TextRole};
use ui::glyph::{self, Halo};
use ui::vitals::{self, Gilding, Held, Shown};
use ui::{controls, ink, paint, slip};

use crate::core::content::Content;
use crate::core::gui::{self, Tier};
use crate::systems::GameSettings;
use crate::systems::dialogue::stage;
use crate::systems::hud::menu::{self, MenuTabName};
use crate::systems::hud::{self, HudWidget};
use crate::systems::player::PlayerMessages;
use crate::systems::player::session;
use crate::systems::skill::bar::{self, BarSlots};
use crate::systems::stat::bars::{self, PlateRelation, VitalBarColors};
use crate::systems::stat::{self, Vital};
use crate::systems::{class, messages, status};

pub const PLAYER_BAR: &str = "player_bar";

pub struct PlayerBarWidget;

impl HudWidget for PlayerBarWidget {
    fn fallback(&self, world: &World, screen: Rect) -> Pos2 {
        let mana = character_sheet(world).is_some_and(|sheet| sheet.mana.is_some());
        let size = Layout::of(Pos2::ZERO, BarSlots::resting_size(), mana)
            .paper
            .size();
        Pos2::new(
            screen.center().x - size.x / 2.0,
            screen.bottom() - size.y - BOTTOM,
        )
    }

    // The dialogue stands where the bar rests.
    fn hidden(&self, world: &World) -> bool {
        stage::leavable(world)
    }

    fn show(&self, ui: &mut Ui, world: &mut World) -> Option<Rect> {
        let now = ui.input(|input| input.time);
        let sheet = current_sheet(world, now)?;
        let slots = BarSlots::shown(world, ui.ctx());
        let layout = Layout::of(ui.cursor().min, slots.size(), sheet.mana.is_some());
        ui.allocate_rect(layout.paper, Sense::hover());
        slip::paint(ui.painter(), layout.paper);
        if let Some(experience) = &sheet.experience {
            experience_row(ui, world, layout.experience, experience);
        }
        ui.scope_builder(UiBuilder::new().max_rect(layout.slots), |ui| {
            slots.show(ui, world);
        });
        bar::reshape_grip(ui, world, layout.paper);
        vitals(ui, world, layout.vitals, &sheet);
        let outside = RowOutside::of(ui.ctx(), &layout);
        if let Some(gain) = sheet.gain {
            let content = world.resource::<Content>().clone();
            gain_float(
                ui,
                &messages::of(&content).player,
                gain,
                layout.experience.center_top().x,
                layout.paper.min.y,
                now,
            );
        }
        let points = points_button(ui.ctx(), world, &outside, sheet.points);
        let statuses = status_row(ui.ctx(), world, &outside);
        let notice_foot = Pos2::new(layout.paper.center().x, outside.notice_foot);
        bar::rebind_notice(ui.ctx(), world, notice_foot);
        match (points, statuses) {
            (Some(points), Some(statuses)) => Some(points.union(statuses)),
            (points, statuses) => points.or(statuses),
        }
    }
}

const BOTTOM: f32 = 8.0;
const PADDING: Vec2 = Vec2::new(12.0, 6.0);
const EXPERIENCE_ROW: f32 = 12.0;
const EXPERIENCE_BAR: f32 = 7.0;
const ROW_GAP: f32 = 4.0;
const LABEL_GAP: f32 = 8.0;
const TENTHS: u32 = 10;
/// How tall the bars of health and mana stand under the slots, and the black outline round them
/// and between them.
const HEALTH_BAR: f32 = 19.0;
const MANA_BAR: f32 = 15.0;
const OUTLINE: f32 = 1.0;
/// How large the figures on the bars of health and mana are lettered.
const HEALTH_FIGURES: f32 = 15.0;
const MANA_FIGURES: f32 = 13.0;
/// The gap between a bar's figures and the shield after them.
const SHIELD_GAP: f32 = 6.0;
const OUTSIDE_GAP: f32 = 7.0;
const OUTSIDE_ROW: f32 = 28.0;
// Kept clear for the points button whether or not it is there, so the status effects never
// reach where it comes to stand.
const POINTS_ROOM: f32 = 170.0;
const GAIN_SECONDS: f64 = 1.8;
const GAIN_RISE: f32 = 14.0;

/// Where the bar's parts lie on its paper: the experience row over the skill slots, and under
/// them the well of the character's vitals, its health and, for a character that has any, its
/// mana, as wide as the slots.
struct Layout {
    paper: Rect,
    experience: Rect,
    slots: Rect,
    vitals: Rect,
}

impl Layout {
    fn of(origin: Pos2, slots: Vec2, mana: bool) -> Layout {
        let experience = Rect::from_min_size(origin + PADDING, Vec2::new(slots.x, EXPERIENCE_ROW));
        let slots = Rect::from_min_size(experience.left_bottom() + Vec2::new(0.0, ROW_GAP), slots);
        let bars = HEALTH_BAR + if mana { OUTLINE + MANA_BAR } else { 0.0 };
        let vitals = Rect::from_min_size(
            slots.left_bottom() + Vec2::new(0.0, ROW_GAP),
            Vec2::new(slots.width(), bars + 2.0 * OUTLINE),
        );
        Layout {
            paper: Rect::from_min_max(origin, vitals.max + PADDING),
            experience,
            slots,
            vitals,
        }
    }
}

struct RowOutside {
    left: f32,
    right: f32,
    stands_on: f32,
    side: Align,
    notice_foot: f32,
}

impl RowOutside {
    fn of(gui: &egui::Context, layout: &Layout) -> RowOutside {
        let (left, right) = (layout.slots.min.x, layout.paper.max.x);
        let over = layout.paper.min.y - OUTSIDE_GAP;
        if over - OUTSIDE_ROW >= gui.content_rect().top() {
            RowOutside {
                left,
                right,
                stands_on: over,
                side: Align::Max,
                notice_foot: over - OUTSIDE_ROW,
            }
        } else {
            RowOutside {
                left,
                right,
                stands_on: layout.paper.max.y + OUTSIDE_GAP,
                side: Align::Min,
                notice_foot: layout.paper.min.y,
            }
        }
    }

    fn area(&self, gui: &egui::Context, id: &str, end: Align) -> egui::Area {
        let (x, across) = match end {
            Align::Max => (self.right, Align::Max),
            Align::Min | Align::Center => (self.left, Align::Min),
        };
        let area = egui::Area::new(Id::new(id))
            .order(Order::Background)
            .pivot(Align2([across, self.side]))
            .fixed_pos(Pos2::new(x, self.stands_on))
            .constrain(false)
            .fade_in(false);
        gui::stack(gui, Tier::Mid, area.layer());
        area
    }
}

// Between areas there is no character for a moment; the bar keeps what it last showed.
#[derive(Resource, Default)]
struct LastSheet(Option<CharacterSheet>);

#[derive(Clone)]
struct CharacterSheet {
    who: Entity,
    /// Its health, and the shield it holds over it.
    health: Held,
    /// None for a character that has no mana to its name.
    mana: Option<Held>,
    xp: u32,
    experience: Option<Experience>,
    points: u32,
    gain: Option<Gain>,
}

#[derive(Clone)]
struct Experience {
    level: u32,
    /// None at the last level.
    next: Option<NextLevel>,
}

#[derive(Clone, Copy)]
struct NextLevel {
    had: u32,
    needed: u32,
}

#[derive(Clone, Copy)]
struct Gain {
    amount: u32,
    at: f64,
}

fn current_sheet(world: &mut World, now: f64) -> Option<CharacterSheet> {
    let fresh = character_sheet(world);
    let mut last = world.get_resource_or_init::<LastSheet>();
    if let Some(mut fresh) = fresh {
        fresh.gain = match &last.0 {
            Some(was) if was.who == fresh.who && fresh.xp > was.xp => Some(Gain {
                amount: fresh.xp - was.xp,
                at: now,
            }),
            Some(was) if was.who == fresh.who => was.gain,
            _ => None,
        };
        last.0 = Some(fresh);
    }
    last.0.clone()
}

fn character_sheet(world: &World) -> Option<CharacterSheet> {
    let me = session::me(world)?;
    let content = world.resource::<Content>();
    let xp = class::xp_of(world, me);
    let experience = class::of(world, me).map(|class| {
        let def = class.get(content);
        let from = def
            .xp
            .iter()
            .copied()
            .filter(|at| *at <= xp)
            .max()
            .unwrap_or(0);
        let to = def.xp.iter().copied().filter(|at| *at > xp);
        Experience {
            level: def.level_at(xp),
            next: to.min().map(|to| NextLevel {
                had: xp - from,
                needed: to - from,
            }),
        }
    });
    Some(CharacterSheet {
        who: me,
        health: bars::held(world, me, Vital::Health),
        mana: Some(bars::held(world, me, Vital::Mana)).filter(|mana| mana.most > 0.0),
        xp,
        experience,
        points: class::points_to_spend(world, me).0,
        gain: None,
    })
}

/// The character's vitals in a black outline: its health bar, and its mana bar under it.
fn vitals(ui: &mut Ui, world: &World, well: Rect, sheet: &CharacterSheet) {
    let content = world.resource::<Content>();
    let bars = &content.built::<GameSettings>().vital_bars;
    let colors = &bars.toward(PlateRelation::Own);
    let words = &messages::of(content).player;
    let gilding = Gilding::at(ui.painter(), 1.0);
    let inner = vitals::outlined(ui.painter(), well, &gilding);
    let Some(mana) = sheet.mana else {
        vital_bar(ui, inner, Vital::Health, sheet.health, colors, words);
        return;
    };
    let tall = HEALTH_BAR.round_to_pixels(ui.ctx().pixels_per_point());
    let health = Rect::from_min_size(inner.min, Vec2::new(inner.width(), tall));
    vital_bar(ui, health, Vital::Health, sheet.health, colors, words);
    let rect = Rect::from_min_max(
        Pos2::new(inner.min.x, health.max.y + gilding.line),
        inner.max,
    );
    vital_bar(ui, rect, Vital::Mana, mana, colors, words);
}

/// The bar of one of the character's vitals, as full as the character is of it, with the
/// shield it holds after it, and its figures across it.
fn vital_bar(
    ui: &mut Ui,
    rect: Rect,
    vital: Vital,
    held: Held,
    colors: &VitalBarColors<'_>,
    words: &PlayerMessages,
) {
    let (name, size) = match vital {
        Vital::Health => (words.health(), HEALTH_FIGURES),
        Vital::Mana => (words.mana(), MANA_FIGURES),
    };
    let (now, most) = (held.now.ceil(), held.most.round());
    let shield = (held.shield > 0.0).then(|| stat::whole(held.shield));
    let response = ui.interact(
        rect,
        ui.id().with(("vital", vital.is_health())),
        Sense::hover(),
    );
    let said = match shield {
        Some(shield) => words.vital_amount_shielded(name, now, most, shield),
        None => words.vital_amount(name, now, most),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.clone()));
    let painter = ui.painter();
    let shown = Shown::ease(ui.ctx(), response.id, held);
    vitals::paint(painter, rect, &shown, &colors.look(vital), None);
    let font = Face::BookBold.id(size);
    let halo = Halo {
        color: Color32::from_black_alpha(220),
        width: 1.5,
    };
    let figures = words.vital_figures(now, most);
    let Some(shield) = shield.map(|shield| words.vital_shield(shield)) else {
        let middle = rect.center();
        glyph::haloed(
            painter,
            middle,
            Align2::CENTER_CENTER,
            &figures,
            font,
            ink::LIGHT,
            halo,
        );
        return;
    };
    let width = |text: &str| {
        painter
            .layout_no_wrap(text.to_owned(), font.clone(), ink::LIGHT)
            .size()
            .x
    };
    let (figures_width, shield_width) = (width(&figures), width(&shield));
    let left = rect.center().x - (figures_width + SHIELD_GAP + shield_width) / 2.0;
    let y = rect.center().y;
    let font_again = font.clone();
    glyph::haloed(
        painter,
        Pos2::new(left, y),
        Align2::LEFT_CENTER,
        &figures,
        font,
        ink::LIGHT,
        halo,
    );
    let after = Pos2::new(left + figures_width + SHIELD_GAP, y);
    glyph::haloed(
        painter,
        after,
        Align2::LEFT_CENTER,
        &shield,
        font_again,
        colors.shield_figures(),
        halo,
    );
}

fn experience_row(ui: &mut Ui, world: &World, row: Rect, experience: &Experience) {
    let content = world.resource::<Content>();
    let words = &messages::of(content).player;
    let level = words.level_of(experience.level);
    let (share, toward) = match experience.next {
        Some(next) => (
            next.had as f32 / next.needed.max(1) as f32,
            words.toward(next.had, next.needed, experience.level + 1),
        ),
        None => (1.0, words.last_level().to_owned()),
    };
    let response = ui.interact(row, ui.id().with("experience"), Sense::hover());
    let said = format!("{level} · {toward}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.clone()));
    let label = ui.painter().text(
        row.left_center(),
        Align2::LEFT_CENTER,
        &level,
        TextRole::Section.font_id(),
        ink::INK2,
    );
    let bar = Rect::from_min_max(
        Pos2::new(
            label.max.x + LABEL_GAP,
            row.center().y - EXPERIENCE_BAR / 2.0,
        ),
        Pos2::new(row.max.x, row.center().y + EXPERIENCE_BAR / 2.0),
    );
    paint::ticked_bar(ui.painter(), bar, share, ink::GOLD, TENTHS);
    hud::tooltip(&response, world, words.experience(), &[toward.into()], None);
}

fn gain_float(ui: &Ui, words: &PlayerMessages, gain: Gain, x: f32, paper_top: f32, now: f64) {
    let age = ((now - gain.at) / GAIN_SECONDS) as f32;
    if !(0.0..1.0).contains(&age) {
        return;
    }
    let fade = 1.0 - age * age;
    glyph::haloed(
        ui.painter(),
        Pos2::new(x, paper_top - 2.0 - GAIN_RISE * age),
        Align2::CENTER_BOTTOM,
        &words.experience_gained(gain.amount),
        Face::BookBold.id(TextRole::Small.size()),
        ink::GOLD2.gamma_multiply(fade),
        Halo {
            color: ink::FRAME.gamma_multiply(fade),
            width: 1.0,
        },
    );
    ui.ctx().request_repaint();
}

fn points_button(
    gui: &egui::Context,
    world: &mut World,
    outside: &RowOutside,
    points: u32,
) -> Option<Rect> {
    if points == 0 {
        return None;
    }
    let content = world.resource::<Content>().clone();
    let said = messages::of(&content).player.points_to_spend(points);
    let shown = outside
        .area(gui, "player bar points", Align::Min)
        .show(gui, |ui| controls::notice(ui, &said));
    if shown.inner.clicked() {
        menu::open_on(world, MenuTabName::Skills);
    }
    Some(shown.response.rect)
}

fn status_row(gui: &egui::Context, world: &mut World, outside: &RowOutside) -> Option<Rect> {
    let width = (outside.right - outside.left - POINTS_ROOM).max(0.0);
    let shown = outside
        .area(gui, "player bar statuses", Align::Max)
        .show(gui, |ui| {
            status::widget::row(ui, world, width, outside.side)
        });
    let rect = shown.response.rect;
    rect.is_positive().then_some(rect)
}
