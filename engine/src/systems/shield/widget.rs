use bevy_ecs::prelude::*;
use ui::egui::{Context, Id, Painter, Pos2, Rect, Stroke, Vec2};
use ui::{globe, ink};

use super::{ShieldShown, held};
use crate::core::content::Content;
use crate::core::text::LineText;
use crate::core::time::UnixMillis;
use crate::systems::dialogue::span::Picture;
use crate::systems::messages;
use crate::systems::stat;
use crate::systems::status::widget::time_left;

/// How much shield `actor` holds in all, as its player and its party are told: none for anyone
/// else.
pub fn shown(world: &World, actor: Entity) -> f32 {
    world.get::<ShieldShown>(actor).map_or(0.0, |shown| shown.0)
}

/// A shield as laps of `most`, the health its holder has at most: a full lap for each `most`.
pub fn laps(shield: f32, most: f32) -> f32 {
    if most > 0.0 { shield / most } else { 0.0 }
}

/// A shield's stripe as it is drawn this frame, nearing what it stands for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stripe {
    pub laps: f32,
    /// How bright the stripe flares as the last of it goes, from none to all.
    pub flare: f32,
}

impl Stripe {
    /// The stripe kept under `id`, a frame nearer to `laps`, so that a shield's change is seen
    /// as movement and never as a jump. One that has just lost the last of its shield flares
    /// once as it goes.
    pub fn glide(gui: &Context, id: Id, laps: f32) -> Stripe {
        let frame = gui.input(|input| input.stable_dt);
        let id = id.with("shield stripe");
        let was: Option<Glided> = gui.data(|data| data.get_temp(id));
        let glided = match was {
            Some(was) => {
                let nearer =
                    was.shown.laps + (laps - was.shown.laps) * (1.0 - (-GLIDE * frame).exp());
                let flare = if laps <= 0.0 && was.to > 0.0 {
                    1.0
                } else {
                    (was.shown.flare - frame / FLARE_SECONDS).max(0.0)
                };
                let laps_shown = if (laps - nearer).abs() < SETTLED {
                    laps
                } else {
                    nearer
                };
                Glided {
                    shown: Stripe {
                        laps: laps_shown,
                        flare,
                    },
                    to: laps,
                }
            }
            None => Glided {
                shown: Stripe { laps, flare: 0.0 },
                to: laps,
            },
        };
        gui.data_mut(|data| data.insert_temp(id, glided));
        if glided.shown.laps != laps || glided.shown.flare > 0.0 {
            gui.request_repaint();
        }
        glided.shown
    }
}

/// A stripe as it was drawn last, and the length it was nearing then.
#[derive(Clone, Copy, Debug)]
struct Glided {
    shown: Stripe,
    to: f32,
}

/// A shield's stripe along the top edge of a health `bar`, as long as the shield is a share of
/// the health its holder has at most, lapping past a full bar as the globe's stripe does.
pub fn stripe_on_bar(painter: &Painter, bar: Rect, stripe: Stripe) {
    if stripe.laps <= 0.0 {
        return;
    }
    let (whole, part) = (stripe.laps.floor(), stripe.laps.fract());
    let edge = Rect::from_min_size(bar.min, Vec2::new(bar.width(), STRIPE));
    let tone = |lap: f32| ink::on(globe::lap_tone(lap), ink::STEEL_TIP, stripe.flare);
    if whole >= 1.0 {
        painter.rect_filled(edge, 0.0, tone(whole - 1.0));
    }
    let reach = edge.min.x + edge.width() * part;
    if part > 0.0 {
        let laid = Rect::from_min_max(edge.min, Pos2::new(reach, edge.max.y));
        painter.rect_filled(laid, 0.0, tone(whole));
    }
    let tip = [Pos2::new(reach, bar.min.y), Pos2::new(reach, bar.max.y)];
    painter.line_segment(tip, Stroke::new(TIP, ink::STEEL_TIP));
}

/// What the shields `actor` holds say of themselves on its player's tooltips: their total, and
/// a line for each shield, with its status's icon and name, what is left of it and how long it
/// lasts. Nothing when it holds none.
pub fn held_told(
    world: &World,
    content: &Content,
    actor: Entity,
    now: Option<UnixMillis>,
) -> Vec<LineText> {
    let shields = held(world, actor);
    if shields.is_empty() {
        return Vec::new();
    }
    let messages = messages::of(content);
    let words = &messages.combat;
    let total = stat::whole(shown(world, actor));
    let each = shields.into_iter().map(|shield| {
        let def = shield.status.get(content);
        let time = time_left(messages, shield.until, now);
        let said = words.shield_held(&def.name, stat::whole(shield.left), time);
        LineText(vec![Picture(def.icon.clone()).into()]).then(said)
    });
    std::iter::once(words.shield_of(total).into())
        .chain(each)
        .collect()
}

/// How quickly a stripe nears the length it is to stand at, per second, as a globe's liquid
/// nears its height.
const GLIDE: f32 = 6.0;
/// How near, in laps, a stripe is to its length when it stands at it.
const SETTLED: f32 = 0.002;
const FLARE_SECONDS: f32 = 0.3;
/// How tall a stripe is along a bar's top edge, and how wide its tip.
const STRIPE: f32 = 2.0;
const TIP: f32 = 1.5;
