use std::collections::HashMap;
use ui::dusk;
use ui::egui;

use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use ui::egui::emath::{GuiRounding, TSTransform};
use ui::egui::{Align, Color32, FontId, Layout, Sense, UiBuilder};
use ui::face::Face;
use ui::glyph::{self, Halo};
use ui::ink::{Ground, Prose};
use ui::vitals::{self, Gilding, Held, Shown};

use crate::core::content::Content;
use crate::core::gui::{self, Band, GuiImage};
use crate::core::math::Pos;
use crate::core::render::transition::{ActiveTransition, ScreenTransitionPhase};
use crate::core::render::world::opacity::Opacity;
use crate::core::render::{self, view_of, window_point, window_point_through};
use crate::core::units::Meters;
use crate::systems::GameSettings;
use crate::systems::actor::{Action, Actor, ActorMessages, Hitbox, Name};
use crate::systems::area::{self, AreaObject};
use crate::systems::attention;
use crate::systems::class;
use crate::systems::combat::{self, Attitude};
use crate::systems::messages;
use crate::systems::movement::{Position, RenderPosition};
use crate::systems::npc::{NameplateShown, Npc, PlatePart};
use crate::systems::player::{Away, PlayedBy, session};
use crate::systems::reach::Engaged;
use crate::systems::resource::{self, ResourceMessages};
use crate::systems::screen::ClientScreen;
use crate::systems::settings::UserSettings;
use crate::systems::stat::Vital;
use crate::systems::stat::bars::{self, PlateRelation, VitalBarStyles};
use crate::systems::visibility::Perceivers;
use ui::glyph::Mark;
use ui::{ink, paint};

const HEAD_ROOM: f32 = 6.0;
const BAR: egui::Vec2 = egui::Vec2::new(56.0, 5.0);
const BAR_DROP: f32 = 10.0;
/// How large the most pressing mark is drawn, over the name.
const MARK: f32 = 34.0;
/// How large each further mark is drawn, after the name.
const PIP: f32 = 20.0;
const PIP_GAP: f32 = 3.0;
/// The most further marks a plate shows, so a busy townsperson never wears a wall of them.
const MOST_PIPS: usize = 3;
const TEXT_SIZE: f32 = 15.0;
/// How large a plate is at the edge of sight, beside its size at the player.
const FARTHEST: f32 = 0.8;
/// How large the plate of what the pointer is on is drawn, to stand out of a crowd.
const POINTED: f32 = 1.1;
/// The steps a plate's size moves in, so its words are laid out at a few sizes only.
const SCALE_STEP: f32 = 0.05;
/// How far below a mark its shadow falls, so its edge holds on any ground.
const MARK_DROP: f32 = 1.5;
const MARK_SHADOW: Color32 = Color32::from_black_alpha(130);
/// How large the eye over someone who sees through the player's concealment is drawn.
const EYE: f32 = 18.0;
const EYE_GAP: f32 = 2.0;
const HOSTILE: Color32 = Prose::Danger.on(Ground::Dusk);
/// How far a plate's bars reach past its level's diamond, and how tall its health and mana bars
/// stand, at its size.
const BARS_WIDTH: f32 = 96.0;
const HEALTH_HEIGHT: f32 = 10.0;
const MANA_HEIGHT: f32 = 3.0;
/// How far a plate's level diamond reaches past its frame, above and below.
const LEVEL_OVERHANG: f32 = 4.0;
const LEVEL_TEXT: f32 = 14.0;
/// How much darker than the foot of its health a plate's level diamond is.
const LEVEL_DARK: f32 = 0.47;
/// The gap between a plate's name and its bars.
const BLOCK_GAP: f32 = 2.0;

pub struct PlatePlugin;

impl Plugin for PlatePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Plates>()
            .add_systems(
                EguiPrimaryContextPass,
                draw_plates
                    .in_set(Band::World)
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(OnExit(ClientScreen::Area), clear_plates);
    }
}

pub fn crown(world: &mut World, actor: Entity) -> Option<Vec2> {
    let plate = world.resource::<Plates>().0.get(&actor).copied();
    match plate {
        Some(rect) => Some(Vec2::new(rect.center().x, rect.min.y)),
        None => {
            let at = world
                .get::<RenderPosition>(actor)
                .map(|rendered| rendered.0)
                .or_else(|| world.get::<Position>(actor).map(|position| position.pos))?;
            let lift = super::lift(world, actor, at);
            window_point(world, at, lift + world.get::<Hitbox>(actor)?.0.height)
        }
    }
}

/// Draws under an actor's feet the bar of what it has under way, filled to `share` of it in
/// `tint`.
pub fn bar_under(world: &mut World, gui: &egui::Context, actor: Entity, share: f32, tint: Color32) {
    let Some(at) = world
        .get::<RenderPosition>(actor)
        .map(|drawn| drawn.0)
        .or_else(|| world.get::<Position>(actor).map(|at| at.pos))
    else {
        return;
    };
    let Some(feet) = window_point(world, at, Meters(0.0)) else {
        return;
    };
    gui::world_area(world, ("bar under", actor))
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(egui::pos2(feet.x, feet.y + BAR_DROP))
        .show(gui, |ui| {
            paint::progress_line(ui, BAR, share, tint);
        });
}

/// How high in the window the plate `actor` wears reaches, if it wears one now.
pub fn top(world: &World, actor: Entity) -> Option<f32> {
    let plate = world.resource::<Plates>().0.get(&actor)?;
    Some(plate.min.y)
}

#[derive(Resource, Default)]
struct Plates(HashMap<Entity, egui::Rect>);

/// What a plate says: a name in the colour of its wearer's standing, and under a resource's who
/// works it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlateLabel {
    pub name: Option<String>,
    pub state: Option<String>,
    pub color: Color32,
}

impl PlateLabel {
    /// The plate of one that wears none, kept for what stands over it.
    fn bare() -> PlateLabel {
        PlateLabel {
            name: None,
            state: None,
            color: Color32::WHITE,
        }
    }

    pub fn npc(name: &str, hostile: bool) -> PlateLabel {
        PlateLabel {
            name: Some(name.to_owned()),
            state: None,
            color: if hostile { HOSTILE } else { Color32::WHITE },
        }
    }

    pub fn resource(words: &ResourceMessages, name: &str, working: u32, room: u32) -> PlateLabel {
        PlateLabel {
            name: Some(name.to_owned()),
            state: resource::render::plate_line(words, working, room),
            color: Color32::WHITE,
        }
    }

    /// A character's plate, under its name what is `said` of it while its player is gone.
    pub fn character(name: &str, said: Option<&str>) -> PlateLabel {
        PlateLabel {
            name: Some(name.to_owned()),
            state: said.map(str::to_owned),
            color: dusk::CHARACTER,
        }
    }
}

/// What a plate shows of its wearer beside its name: its level, its health with the shield laid
/// over it, and its mana, each where it shows them, coloured by how it stands to the player's
/// character.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlateVitals {
    pub level: Option<u32>,
    pub health: Option<Held>,
    pub mana: Option<Held>,
    pub relation: PlateRelation,
}

impl PlateVitals {
    /// What `actor`'s plate shows of it, as the player's character sees it.
    pub fn of(world: &World, actor: Entity) -> Option<PlateVitals> {
        let content = world.resource::<Content>();
        vitals_of(world, content, session::me(world), actor)
    }

    /// How large its level diamond and framed bars are, `scale` times their size, at `pixels` to
    /// the point.
    pub fn size(&self, pixels: f32, scale: f32) -> egui::Vec2 {
        self.shape(pixels, scale).size
    }

    /// Draws its level diamond and framed bars from `min`, `scale` times their size, the bars
    /// kept from frame to frame under `id`.
    pub fn draw(
        &self,
        ui: &egui::Ui,
        min: egui::Pos2,
        id: egui::Id,
        scale: f32,
        styles: &VitalBarStyles,
        words: &ActorMessages,
    ) -> egui::Rect {
        let painter = ui.painter();
        let pixels = painter.pixels_per_point();
        let colors = styles.toward(self.relation);
        let shape = self.shape(pixels, scale);
        let min = min.round_to_pixels(pixels);
        let whole = egui::Rect::from_min_size(min, shape.size);
        let top = (whole.center().y - shape.block_height / 2.0).round_to_pixels(pixels);
        let block_from = min.x + shape.half;
        let block = egui::Rect::from_min_max(
            egui::pos2(block_from, top),
            egui::pos2(whole.max.x, top + shape.block_height),
        );
        // The diamond is set where its figure's ink stands in its middle, and the bars begin at
        // its tip, so however thin a fill grows beside a long shield the diamond never hides it.
        let level = self.level.map(|level| {
            let text = words.plate_level(level);
            let font = Face::BookBold.id(LEVEL_TEXT * scale);
            let at = glyph::ink_center(
                painter,
                egui::pos2(block_from, block.center().y),
                &text,
                font.clone(),
            );
            (text, font, at)
        });
        let bars_from = level
            .as_ref()
            .map(|(.., at)| (at.x + shape.half - shape.gilding.line).round_to_pixels(pixels));
        let inside = shape.gilding.frame(painter, block, bars_from);
        let mut top = inside.min.y;
        for (vital, held, height) in [
            (Vital::Health, self.health, shape.health),
            (Vital::Mana, self.mana, shape.mana),
        ] {
            let Some(held) = held else {
                continue;
            };
            let rect = egui::Rect::from_min_size(
                egui::pos2(inside.min.x, top),
                egui::vec2(inside.width(), height),
            );
            let shown = Shown::ease(ui.ctx(), id.with(vital.is_health()), held);
            let ticks = vital.is_health().then(|| styles.ticks());
            vitals::paint(painter, rect, &shown, &colors.look(vital), ticks);
            top = rect.max.y + shape.gilding.line;
        }
        if let Some((text, font, at)) = level {
            let fill = ui::ink::on(colors.health.to.into(), Color32::BLACK, LEVEL_DARK);
            shape.gilding.diamond(painter, at, shape.half, fill);
            glyph::haloed_ink_centered(
                painter,
                at,
                &text,
                font,
                Color32::WHITE,
                Halo {
                    color: Color32::from_black_alpha(200),
                    width: scale,
                },
            );
        }
        whole
    }

    /// The room it takes on a plate: its size, and the gap over it.
    fn room(&self, pixels: f32, scale: f32) -> egui::Vec2 {
        self.size(pixels, scale) + egui::vec2(0.0, BLOCK_GAP * scale)
    }

    /// How its parts measure on whole pixels, `scale` times their size.
    fn shape(&self, pixels: f32, scale: f32) -> PlateShape {
        let gilding = Gilding::of(pixels, scale);
        let whole = |points: f32| (points * scale * pixels).round().max(1.0) / pixels;
        let (health, mana) = (whole(HEALTH_HEIGHT), whole(MANA_HEIGHT));
        let bars: Vec<f32> = [self.health.map(|_| health), self.mana.map(|_| mana)]
            .into_iter()
            .flatten()
            .collect();
        let block_height = 2.0 * gilding.edge()
            + bars.iter().sum::<f32>()
            + bars.len().saturating_sub(1) as f32 * gilding.line;
        let half = self.level.map_or(0.0, |_| {
            (block_height / 2.0 + whole(LEVEL_OVERHANG)).round_to_pixels(pixels)
        });
        PlateShape {
            gilding,
            health,
            mana,
            block_height,
            half,
            size: egui::vec2(2.0 * half + whole(BARS_WIDTH), block_height.max(2.0 * half)),
        }
    }
}

/// How a plate's parts measure, each on whole pixels.
struct PlateShape {
    gilding: Gilding,
    health: f32,
    mana: f32,
    /// How tall its frame stands round its bars.
    block_height: f32,
    /// How far its level diamond reaches from its middle, which is none without a level.
    half: f32,
    size: egui::Vec2,
}

/// The plate `actor` wears in `world`, if it wears one.
pub fn label_of(world: &World, content: &Content, actor: Entity) -> Option<PlateLabel> {
    label(
        content,
        world.get::<Name>(actor),
        world.get::<Npc>(actor),
        world.get::<PlayedBy>(actor),
        world.get::<Away>(actor).is_some(),
        world.get::<Attitude>(actor),
        world.get::<AreaObject>(actor),
    )
}

/// Draws a plate without marks, hanging over `top` as the game hangs them over an actor's head.
pub fn draw_label(ui: &mut egui::Ui, top: egui::Pos2, label: &PlateLabel) {
    draw_marked(ui, top, label, &[], 1.0);
}

/// Draws a plate wearing `marks`, most pressing first, `scale` times its size, hanging over
/// `top` as the game hangs them over an actor's head.
pub fn draw_marked(
    ui: &mut egui::Ui,
    top: egui::Pos2,
    label: &PlateLabel,
    marks: &[Option<GuiImage>],
    scale: f32,
) {
    let scale = stepped(scale);
    let size = plate_size(ui.ctx(), label, marks, scale);
    draw_plate(
        ui,
        &Plate {
            actor: Entity::PLACEHOLDER,
            label: label.clone(),
            marks: marks.to_vec(),
            vitals: None,
            rect: plate_rect(ui.ctx(), top, size),
            scale,
            shown: 1.0,
            sees_me: None,
        },
        None,
    );
}

struct Plate {
    actor: Entity,
    label: PlateLabel,
    /// The marks it wears, most pressing first.
    marks: Vec<Option<GuiImage>>,
    vitals: Option<PlateVitals>,
    rect: egui::Rect,
    /// How many times its size it is drawn.
    scale: f32,
    /// How much of the plate shows: as much as what it is over does.
    shown: f32,
    /// What a screen reader names the eye over it, when it sees through the concealment of the
    /// player's character.
    sees_me: Option<String>,
}

fn clear_plates(mut plates: ResMut<Plates>) {
    plates.0.clear();
}

// One area holds every plate, so they all sit under the bubbles that float above them.
pub fn draw_plates(world: &mut World) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let mut plates = world.resource_mut::<Plates>();
    plates.0.clear();
    if world.resource::<ActiveTransition>().phase() != ScreenTransitionPhase::Idle {
        return;
    }
    let content = world.resource::<Content>().clone();
    let viewer = session::me(world);
    let sized = world.resource::<UserSettings>().nameplate_size().0 / 100.0;
    let sight = content.built::<GameSettings>().sight;
    let eye = viewer.and_then(|viewer| world.get::<Position>(viewer).map(|at| at.pos));
    let pointed = render::pointed(world)
        .and_then(|pointed| super::target_at(world, &pointed, viewer, |_, _| true));
    let seers = viewer
        .and_then(|viewer| world.get::<Perceivers>(viewer))
        .map(|seers| seers.0.clone())
        .unwrap_or_default();
    let seen = messages::of(&content).control.seen();
    let engaged = viewer.and_then(|viewer| world.get::<Engaged>(viewer).map(|engaged| engaged.0));
    let singled_out = [pointed, engaged];
    let mut labelled: Vec<(Entity, PlateLabel, Pos<Meters>, Hitbox)> = world
        .query_filtered::<(
            Entity,
            Option<&Name>,
            Option<&Npc>,
            Option<&PlayedBy>,
            Has<Away>,
            Option<&Attitude>,
            Option<&AreaObject>,
            Option<&RenderPosition>,
            &Position,
            &Hitbox,
            Option<&Actor>,
        ), Or<(With<Actor>, With<AreaObject>)>>()
        .iter(world)
        .filter(|(.., body)| body.is_none_or(|body| body.action != Action::Dead))
        .filter_map(
            |(actor, name, npc, owner, away, attitude, object, rendered, at, hitbox, _)| {
                let kept_back = !singled_out.contains(&Some(actor))
                    && npc.and_then(|npc| npc.def.get(&content).nameplate())
                        == Some(NameplateShown::SingledOut);
                let label = label(&content, name, npc, owner, away, attitude, object)
                    .filter(|_| !kept_back)
                    .or_else(|| seers.contains(&actor).then(PlateLabel::bare))?;
                let at = rendered.map_or(at.pos, |rendered| rendered.0);
                Some((actor, label, at, *hitbox))
            },
        )
        .collect();
    labelled.extend(resource::render::plates(world));
    labelled.extend(area::render::object_plates(world));
    let view = view_of(world);
    let window = gui.content_rect();
    let mut plates: Vec<(f32, Plate)> = labelled
        .into_iter()
        .filter_map(|(actor, label, at, hitbox)| {
            let lift = super::lift(world, actor, at);
            let top = window_point_through(world, view.as_ref()?, at, lift + hitbox.0.height)?;
            let marks: Vec<Option<GuiImage>> = attention::plate_marks(world, viewer, actor)
                .into_iter()
                .take(1 + MOST_PIPS)
                .map(|mark| gui::image(world, &mark.get(&content).picture))
                .collect();
            let sees_me = seers.contains(&actor).then(|| seen.to_owned());
            let vitals = vitals_of(world, &content, viewer, actor);
            let bare = label.name.is_none() && label.state.is_none() && marks.is_empty();
            if bare && sees_me.is_none() {
                return None;
            }
            let away = eye.map_or(0.0, |eye| eye.distance_to(at));
            let far = (away / sight.0.max(f64::EPSILON)).clamp(0.0, 1.0) as f32;
            let near = 1.0 - (1.0 - FARTHEST) * far;
            let scale = stepped(sized * near * if pointed == Some(actor) { POINTED } else { 1.0 });
            let size = plate_size(&gui, &label, &marks, scale)
                + vitals.map_or(egui::Vec2::ZERO, |vitals| {
                    vitals.room(gui.pixels_per_point(), scale)
                });
            let rect = plate_rect(&gui, egui::pos2(top.x, top.y), size);
            if !window.intersects(rect) {
                return None;
            }
            // Far plates first and the singled out last, the pointed one over the engaged one,
            // so where two meet the one the player looks at is whole.
            let order = if pointed == Some(actor) {
                f32::INFINITY
            } else if engaged == Some(actor) {
                f32::MAX
            } else {
                -away as f32
            };
            let plate = Plate {
                actor,
                label,
                marks,
                vitals,
                rect,
                scale,
                shown: Opacity::of(world, actor),
                sees_me,
            };
            Some((order, plate))
        })
        .collect();
    plates.sort_by(|(a, ..), (b, ..)| a.total_cmp(b));
    let plates: Vec<Plate> = plates.into_iter().map(|(_, plate)| plate).collect();
    let styles = content.built::<GameSettings>().vital_bars.clone();
    let words = &messages::of(&content).actor;
    gui::world_area(world, "plates")
        .fixed_pos(egui::Pos2::ZERO)
        .show(&gui, |ui| {
            for plate in &plates {
                draw_plate(ui, plate, Some((&styles, words)));
            }
        });
    world.resource_mut::<Plates>().0 = plates
        .iter()
        .map(|plate| (plate.actor, plate.rect))
        .collect();
}

// The most pressing mark stands over the name, the others follow it as pips, and the bars hang
// under the name.
fn draw_plate(ui: &mut egui::Ui, plate: &Plate, bars: Option<(&VitalBarStyles, &ActorMessages)>) {
    let scale = plate.scale;
    let mut column = ui.new_child(
        UiBuilder::new()
            .max_rect(plate.rect)
            .layout(Layout::top_down(Align::Center)),
    );
    column.spacing_mut().item_spacing = egui::Vec2::ZERO;
    column.set_opacity(plate.shown);
    if let Some(said) = &plate.sees_me {
        let side = EYE * scale;
        let over = plate.rect.center_top() - egui::vec2(0.0, side / 2.0 + EYE_GAP * scale);
        let rect = egui::Rect::from_center_size(over, egui::Vec2::splat(side));
        let dropped = rect.translate(egui::vec2(0.0, MARK_DROP * scale));
        Mark::Eye.paint(column.painter(), dropped, MARK_SHADOW);
        Mark::Eye.paint(column.painter(), rect, ink::GOLD2);
        column
            .interact(
                rect,
                column.id().with(("sees me", plate.actor)),
                Sense::hover(),
            )
            .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, said.clone()));
    }
    if let Some(mark) = plate.marks.first() {
        let (rect, _) = column.allocate_exact_size(egui::Vec2::splat(MARK * scale), Sense::hover());
        if let Some(mark) = mark {
            let painter = column.painter();
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            let dropped = rect.translate(egui::vec2(0.0, MARK_DROP * scale));
            painter.image(mark.texture, dropped, whole, MARK_SHADOW);
            painter.image(mark.texture, rect, whole, Color32::WHITE);
        }
    }
    let pips = pips(&plate.marks);
    let name = plate.label.name.as_ref();
    if name.is_some() || !pips.is_empty() {
        let row = Layout::left_to_right(Align::Center);
        let size = name_row_size(column.ctx(), name, pips.len(), scale);
        column.allocate_ui_with_layout(size, row, |ui| {
            ui.spacing_mut().item_spacing.x = PIP_GAP * scale;
            if let Some(name) = name {
                dusk::label(
                    ui,
                    name,
                    name_font(scale),
                    plate.label.color,
                    dusk::EDGED,
                    TSTransform::IDENTITY,
                );
            }
            for pip in pips {
                let side = egui::Vec2::splat(PIP * scale);
                match pip {
                    Some(pip) => {
                        ui.add(pip.widget(side));
                    }
                    None => {
                        ui.allocate_exact_size(side, Sense::hover());
                    }
                }
            }
        });
    }
    if let (Some(vitals), Some((styles, words))) = (&plate.vitals, bars) {
        let pixels = column.ctx().pixels_per_point();
        let (room, _) = column.allocate_exact_size(vitals.room(pixels, scale), Sense::hover());
        let block = vitals.size(pixels, scale);
        let at = egui::pos2(room.center().x - block.x / 2.0, room.max.y - block.y);
        let id = column.id().with(("vitals", plate.actor));
        vitals.draw(&column, at, id, scale, styles, words);
    }
    if let Some(state) = &plate.label.state {
        dusk::label(
            &mut column,
            state,
            state_font(scale),
            Color32::WHITE.gamma_multiply(0.7),
            dusk::EDGED,
            TSTransform::IDENTITY,
        );
    }
}

/// How much room a plate wearing `marks` takes, `scale` times its size.
pub fn size_of(
    gui: &egui::Context,
    label: &PlateLabel,
    marks: &[Option<GuiImage>],
    scale: f32,
) -> egui::Vec2 {
    plate_size(gui, label, marks, stepped(scale))
}

/// The marks after the most pressing one that a plate shows.
fn pips(marks: &[Option<GuiImage>]) -> &[Option<GuiImage>] {
    marks
        .get(1..)
        .map_or(&[], |rest| &rest[..rest.len().min(MOST_PIPS)])
}

/// `scale` to the nearest step plates are drawn at.
fn stepped(scale: f32) -> f32 {
    ((scale / SCALE_STEP).round() * SCALE_STEP).max(SCALE_STEP)
}

fn plate_rect(gui: &egui::Context, top: egui::Pos2, size: egui::Vec2) -> egui::Rect {
    egui::Rect::from_min_size(
        egui::pos2(top.x - size.x / 2.0, top.y - HEAD_ROOM - size.y)
            .round_to_pixels(gui.pixels_per_point()),
        size,
    )
}

fn plate_size(
    gui: &egui::Context,
    label: &PlateLabel,
    marks: &[Option<GuiImage>],
    scale: f32,
) -> egui::Vec2 {
    let pips = pips(marks).len();
    let named = label.name.is_some() || pips > 0;
    [
        (!marks.is_empty()).then(|| egui::Vec2::splat(MARK * scale)),
        named.then(|| name_row_size(gui, label.name.as_ref(), pips, scale)),
        label
            .state
            .as_ref()
            .map(|state| paint::text_size(gui, state, state_font(scale))),
    ]
    .into_iter()
    .flatten()
    .fold(egui::Vec2::ZERO, |size, part| {
        egui::vec2(size.x.max(part.x), size.y + part.y)
    })
}

/// The name and the pips after it, side by side.
fn name_row_size(
    gui: &egui::Context,
    name: Option<&String>,
    pips: usize,
    scale: f32,
) -> egui::Vec2 {
    let words = name.map_or(egui::Vec2::ZERO, |name| {
        paint::text_size(gui, name, name_font(scale))
    });
    let parts = usize::from(name.is_some()) + pips;
    let pip = PIP * scale;
    egui::vec2(
        words.x + pips as f32 * pip + parts.saturating_sub(1) as f32 * PIP_GAP * scale,
        words.y.max(if pips > 0 { pip } else { 0.0 }),
    )
}

fn label(
    content: &Content,
    name: Option<&Name>,
    npc: Option<&Npc>,
    owner: Option<&PlayedBy>,
    away: bool,
    attitude: Option<&Attitude>,
    object: Option<&AreaObject>,
) -> Option<PlateLabel> {
    if let Some(object) = object {
        return Some(PlateLabel {
            name: object.title.clone().filter(|_| object.nameplate),
            state: None,
            color: Color32::WHITE,
        });
    }
    match (npc, owner) {
        (Some(npc), _) => {
            let def = npc.def.get(content);
            def.nameplate()
                .map(|_| PlateLabel::npc(&def.name, matches!(attitude, Some(Attitude::Hostile))))
        }
        (None, Some(_)) => {
            let party = &messages::of(content).party;
            Some(PlateLabel::character(
                &name?.name,
                away.then(|| party.away()),
            ))
        }
        (None, None) => None,
    }
}

fn name_font(scale: f32) -> FontId {
    Face::BookBold.id(TEXT_SIZE * scale)
}

fn state_font(scale: f32) -> FontId {
    Face::Book.id(TEXT_SIZE * scale)
}

/// What `actor`'s plate shows of it beside its name, as `viewer` sees it: everything of a
/// player's character, and of an npc what its plate does not leave out. Nothing of what has no
/// health or mana to show.
fn vitals_of(
    world: &World,
    content: &Content,
    viewer: Option<Entity>,
    actor: Entity,
) -> Option<PlateVitals> {
    let player = world.get::<PlayedBy>(actor).is_some();
    let hides: &[PlatePart] = if player {
        &[]
    } else {
        &world.get::<Npc>(actor)?.def.get(content).plate()?.hides
    };
    let shows = |part: PlatePart| !hides.contains(&part);
    let bar = |part: PlatePart, vital: Vital| {
        Some(bars::held(world, actor, vital)).filter(|held| shows(part) && held.most > 0.0)
    };
    let health = bar(PlatePart::Health, Vital::Health);
    let mana = bar(PlatePart::Mana, Vital::Mana);
    if health.is_none() && mana.is_none() {
        return None;
    }
    let level = shows(PlatePart::Level).then(|| {
        if player {
            class::level(world, actor)
        } else {
            // Npcs have no levels yet: their plates say 1 until npc levels are made.
            1
        }
    });
    let relation = match viewer {
        Some(viewer) if viewer == actor => PlateRelation::Own,
        Some(viewer) if combat::relation(world, viewer, actor) == combat::Relation::Enemy => {
            PlateRelation::Enemy
        }
        _ => PlateRelation::Ally,
    };
    Some(PlateVitals {
        level,
        health,
        mana,
        relation,
    })
}
