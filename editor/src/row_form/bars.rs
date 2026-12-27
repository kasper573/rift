//! The bars of vitals as the settings colour them, each beside the settings it is coloured by.

use std::collections::HashMap;

use engine::systems::GameSettings;
use engine::systems::actor::plate::PlateVitals;
use engine::systems::messages;
use engine::systems::stat::bars::{HealthBarColors, PlateRelation, VitalBarStyles};
use engine::{field, field_name};
use serde::Deserialize;
use serde_json::Value;
use ui::egui::{self, Vec2};
use ui::vitals::Held;

use crate::forms::Floated;

/// How many times its size in the game a bar is shown.
const SCALE: f32 = 1.75;
const SIZE: Vec2 = Vec2::new(230.0, 38.0);
const LEVEL: u32 = 12;
const MOST: f32 = 100.0;
/// How long a bar stands whole, and then hurt, before it is whole again.
const WHOLE_SECONDS: f64 = 1.2;
const HURT_SECONDS: f64 = 2.4;

/// Which bar shows a part of the settings.
#[derive(Clone, Copy)]
enum Bar {
    Health,
    Mana,
    Shield,
}

/// The bar beside each part of the settings of the bars, by the part's pointer.
pub(super) fn floated(settings: &Value) -> HashMap<String, Floated> {
    let at = field!(GameSettings, vital_bars);
    let styles = settings.pointer(at);
    let Some(styles) = styles.and_then(|held| VitalBarStyles::deserialize(held).ok()) else {
        return HashMap::new();
    };
    let health = field!(VitalBarStyles, health);
    let own = [
        (field!(HealthBarColors, own), PlateRelation::Own),
        (field!(HealthBarColors, enemies), PlateRelation::Enemy),
        (field!(HealthBarColors, allies), PlateRelation::Ally),
    ];
    let healths = own.map(|(whose, relation)| (format!("{health}{whose}"), relation, Bar::Health));
    let others = [
        ("", PlateRelation::Own),
        (field!(VitalBarStyles, enemies), PlateRelation::Enemy),
        (field!(VitalBarStyles, allies), PlateRelation::Ally),
    ];
    let others = others.into_iter().flat_map(|(whose, relation)| {
        [
            (field_name!(VitalBarStyles, mana), Bar::Mana),
            (field_name!(VitalBarStyles, lost), Bar::Health),
            (field_name!(VitalBarStyles, shield), Bar::Shield),
        ]
        .map(|(part, bar)| (format!("{whose}/{part}"), relation, bar))
    });
    healths
        .into_iter()
        .chain(others)
        .map(|(part, relation, bar)| {
            let styles = styles.clone();
            let floated = Floated {
                size: SIZE,
                draw: Box::new(move |ui, cx, rect| {
                    let Some(content) = &cx.project.content else {
                        return;
                    };
                    let hurt = hurt(ui);
                    let vitals = bar.vitals(relation, hurt);
                    let size = vitals.size(ui.pixels_per_point(), SCALE);
                    let min = egui::pos2(rect.max.x - size.x, rect.min.y);
                    let words = &messages::of(content).actor;
                    vitals.draw(ui, min, ui.id().with("bar"), SCALE, &styles, words);
                }),
            };
            (format!("{at}{part}"), floated)
        })
        .collect()
}

impl Bar {
    fn vitals(self, relation: PlateRelation, hurt: bool) -> PlateVitals {
        let held = |now: f32, shield: f32| Held {
            now,
            most: MOST,
            shield,
        };
        let left = if hurt { 0.4 * MOST } else { MOST };
        let (health, mana) = match self {
            Bar::Health => (held(left, 0.0), None),
            Bar::Mana => (held(MOST, 0.0), Some(held(left, 0.0))),
            Bar::Shield => {
                let shield = if hurt { 0.15 * MOST } else { 0.4 * MOST };
                (held(0.6 * MOST, shield), None)
            }
        };
        PlateVitals {
            level: Some(LEVEL),
            health: Some(health),
            mana,
            relation,
        }
    }
}

/// Whether the bars shown are hurt now, which they are over and over.
fn hurt(ui: &egui::Ui) -> bool {
    let through = ui.input(|input| input.time) % (WHOLE_SECONDS + HURT_SECONDS);
    let (hurt, turns) = if through < WHOLE_SECONDS {
        (false, WHOLE_SECONDS - through)
    } else {
        (true, WHOLE_SECONDS + HURT_SECONDS - through)
    };
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs_f64(turns));
    hurt
}
