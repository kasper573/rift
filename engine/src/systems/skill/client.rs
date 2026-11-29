use bevy::prelude::*;
use bevy_egui::EguiPrimaryContextPass;
use ui::ink;

use super::{Casting, aim, bar, card, prompt, window};
use crate::core::gui::{self, Band};
use crate::core::time;
use crate::systems::actor::plate;
use crate::systems::input::map::InputAction;
use crate::systems::item::widget::{SlotAction, slot_action};
use crate::systems::screen::ClientScreen;

/// The client's side of skills: the tree window's plan, the bar's keys and drops, aiming, the
/// pinned card and the reset question.
pub struct SkillClientPlugin;

impl Plugin for SkillClientPlugin {
    fn build(&self, app: &mut App) {
        app.add_plugins(card::SkillCardPlugin)
            .init_resource::<window::SkillPlan>()
            .init_resource::<window::TreeView>()
            .init_resource::<window::ShownSkillType>()
            .init_resource::<bar::BarState>()
            .init_resource::<aim::Aiming>()
            .init_resource::<prompt::PromptState>()
            .add_systems(
                Update,
                (
                    bar::capture_key,
                    bar::keys,
                    window::settle_plan,
                    aim::settle,
                    aim::surface,
                    prompt::ask,
                    settle_shown_casts,
                )
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(
                EguiPrimaryContextPass,
                (
                    aim::draw_aim.in_set(Band::World),
                    draw_cast_bars.in_set(Band::World),
                    bar::drop_off_bar.in_set(Band::Pointer),
                )
                    .run_if(in_state(ClientScreen::Area)),
            )
            .add_systems(
                OnExit(ClientScreen::Area),
                (
                    window::forget_plan,
                    bar::forget,
                    aim::forget,
                    prompt::forget,
                ),
            );
        slot_action(
            app,
            SlotAction {
                action: InputAction::PinToBar,
                active: |_| true,
                act: bar::pin_bag_slot,
                does: |messages| messages.item.pin_to_bar(),
            },
        );
    }
}

/// On a client, the cast it shows an actor readying. The client keeps it for itself until it
/// has shown the end of a cast that ran its time, which is after the server took its own away.
#[derive(Component, Clone, Copy, PartialEq)]
pub struct ShownCast(pub Casting);

/// Keeps the cast every actor is shown readying: the one the server tells of, and after the
/// server took one away at its end, that one until the client has shown its end. A cast cut short
/// is gone at once.
fn settle_shown_casts(world: &mut World) {
    let (Some(shown_now), Some(server_now)) = (time::shown_now(world), time::server_now(world))
    else {
        return;
    };
    let casters: Vec<(Entity, Option<Casting>, Option<ShownCast>)> = world
        .query_filtered::<(Entity, Option<&Casting>, Option<&ShownCast>), Or<(With<Casting>, With<ShownCast>)>>()
        .iter(world)
        .map(|(caster, told, shown)| (caster, told.copied(), shown.copied()))
        .collect();
    for (caster, told, was) in casters {
        let shown = told
            .or_else(|| was.map(|was| was.0).filter(|was| was.until <= server_now))
            .filter(|cast| shown_now < cast.until)
            .map(ShownCast);
        if shown == was {
            continue;
        }
        let mut caster = world.entity_mut(caster);
        match shown {
            Some(shown) => caster.insert(shown),
            None => caster.remove::<ShownCast>(),
        };
    }
}

/// Under everyone shown readying a skill, the bar of its cast time filling.
fn draw_cast_bars(world: &mut World) {
    let (Some(gui), Some(now)) = (gui::context(world), time::shown_now(world)) else {
        return;
    };
    let casters: Vec<(Entity, Casting)> = world
        .query::<(Entity, &ShownCast)>()
        .iter(world)
        .map(|(caster, shown)| (caster, shown.0))
        .filter(|(_, cast)| cast.since <= now)
        .collect();
    for (caster, cast) in casters {
        let share = time::share_done(now, cast.since, cast.until);
        plate::bar_under(world, &gui, caster, share, ink::AZURE);
    }
}
