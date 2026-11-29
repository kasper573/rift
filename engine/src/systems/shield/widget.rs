use bevy_ecs::prelude::*;

use super::{Shielded, held};
use crate::core::content::Content;
use crate::core::text::LineText;
use crate::core::time::UnixMillis;
use crate::systems::dialogue::span::Picture;
use crate::systems::messages;
use crate::systems::stat;
use crate::systems::status::widget::time_left;

/// How much shield `actor` holds in all, as everyone who sees it is told.
pub fn shown(world: &World, actor: Entity) -> f32 {
    world.get::<Shielded>(actor).map_or(0.0, |shown| shown.0)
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
