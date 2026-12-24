//! Changing a look in the world: a script opens its subject's look for change, and the player
//! asks for the look they made. The server checks it as it checks a new character's, and only the
//! options the script opened may differ; then the look is given, and every client that sees the
//! character sees it through replication.

use bevy_app::App;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::appearance::{self, Appearance};
use super::look::{self, LookFraming, LookRefusal};
use super::skeleton::LookOptionKey;
use crate::core::content::id::nearest;
use crate::core::content::{Content, SchemaMark};
use crate::core::script::{
    Answer, Arrow, CLOSED, Compiler, EffectCall, EffectDef, EffectStep, Expr, FlowKey, Instances,
    ScriptFault,
};
use crate::systems::aim as effects;
use crate::systems::class;
use crate::systems::dialogue;
use crate::systems::player::{RequestNeeds, player_requests};
use crate::systems::window::{AnswerCount, OpenWindow, WindowStep, WindowSteps};

/// The output an effect that opened a look for change takes once a change is given.
pub const CHANGED: &str = "changed";

pub fn register(app: &mut App) {
    use bevy_replication::{AppMessageExt, AppReplicationExt};

    app.replicate_private::<LookChangeView>()
        .add_client_message::<ChangeLook>();
}

/// Opens the subject's look for change in the model editor, until the window closes or a change
/// is given.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[schemars(transform = SchemaMark::System.with("look"))]
pub struct OpenLookChange {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(extend("default" = {"type": "subject"}))]
    pub who: Option<Expr>,
    /// The options it offers: every one when it names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opens: Vec<LookOptionKey>,
    /// The option open as the window opens: the first offered when it names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<LookOptionKey>,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub changed: Arrow,
    #[serde(default, skip_serializing_if = "Arrow::is_none")]
    pub closed: Arrow,
}

impl EffectDef for OpenLookChange {
    fn needs_subject(&self) -> bool {
        self.who.is_none()
    }
    crate::outputs!(CHANGED => changed, CLOSED => closed);
    fn fails(&self) -> &'static [&'static str] {
        &[CLOSED]
    }
    fn pauses(&self) -> bool {
        true
    }
    fn keeps_box(&self) -> bool {
        true
    }
    fn compile<'c>(&'c self, cx: &mut Compiler<'c>) -> Result<EffectCall, ScriptFault> {
        let content = cx.content;
        for body in class::bodies(content) {
            let offered: Vec<String> = look::offered(body.get(content))
                .iter()
                .map(|option| option.key.as_str().to_owned())
                .collect();
            let lacked = (self.opens.iter().chain(&self.first))
                .find(|key| !offered.iter().any(|name| name == key.as_str()));
            if let Some(lacked) = lacked {
                let nearest = nearest(&offered, lacked.as_str())
                    .map(|name| format!(", such as {name}"))
                    .unwrap_or_default();
                return Err(ScriptFault::new(
                    "unknown look option",
                    format!(
                        "a look option players choose on {}{nearest}, got {}",
                        body.path(content),
                        lacked.as_str()
                    ),
                ));
            }
        }
        if let Some(first) = &self.first
            && !self.opens.is_empty()
            && !self.opens.contains(first)
        {
            return Err(ScriptFault::new(
                "first not opened",
                format!("one of the options opened, got {}", first.as_str()),
            ));
        }
        let who = effects::aim(cx, &self.who)?;
        let (opens, first, camera) = (self.opens.clone(), self.first.clone(), cx.camera());
        Ok(Box::new(move |world, flow, cx| {
            let Some(player) = effects::aimed_character(world, cx, &who) else {
                return EffectStep::Done;
            };
            if world.get::<Appearance>(player).is_none()
                || !dialogue::card(
                    world,
                    flow,
                    player,
                    Vec::new(),
                    Answer::Output(CLOSED),
                    None,
                    camera,
                )
            {
                return EffectStep::Done;
            }
            let step = world.resource_mut::<WindowSteps>().deal();
            world.entity_mut(player).insert((
                LookChangeSession { flow },
                LookChangeView {
                    step,
                    opens: opens.clone(),
                    first: first.clone(),
                    refused: None,
                    answered: AnswerCount::default(),
                },
            ));
            EffectStep::Pause
        }))
    }
}

/// What the player's window of a look opened for change shows: its turn, the options it offers
/// and the one open first, and the server's word on the last look asked for that it refused.
#[derive(Component, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct LookChangeView {
    pub step: WindowStep,
    pub opens: Vec<LookOptionKey>,
    pub first: Option<LookOptionKey>,
    pub refused: Option<LookRefusal>,
    pub answered: AnswerCount,
}

/// The look the player asks for, in the window's turn `step`.
#[derive(JsonSchema, Message, Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ChangeLook {
    pub step: WindowStep,
    pub appearance: Appearance,
}

/// On the client, the look the player is trying on in the window, which their character's body
/// wears on this machine alone, bare of what it wears when `bare`, and how the camera frames it
/// for the option open.
#[derive(Component, Clone, Debug, PartialEq)]
pub struct LookTrial {
    pub appearance: Appearance,
    pub bare: bool,
    pub framing: LookFraming,
}

#[derive(Component)]
pub struct LookChangeSession {
    flow: FlowKey,
}

impl OpenWindow for LookChangeSession {
    fn kept(&self, world: &World, player: Entity) -> bool {
        dialogue::flow_of(world, player) == Some(self.flow)
    }

    fn close(world: &mut World, player: Entity) {
        close(world, player);
    }
}

pub fn requests(world: &mut World) {
    player_requests::<ChangeLook>(world, RequestNeeds::Nothing, |world, player, asked| {
        let Some(session) = world.get::<LookChangeSession>(player) else {
            return Ok(());
        };
        let flow = session.flow;
        let current = world
            .get::<LookChangeView>(player)
            .is_some_and(|view| view.step == asked.step);
        if !session.kept(world, player) || !current {
            return Ok(());
        }
        let Some(before) = world.get::<Appearance>(player).cloned() else {
            return Ok(());
        };
        let content = world.resource::<Content>().clone();
        let opens = world
            .get::<LookChangeView>(player)
            .map(|view| view.opens.clone())
            .unwrap_or_default();
        match allowed(&content, &before, &asked.appearance, &opens) {
            Ok(()) => {
                appearance::change(world, player, asked.appearance);
                close(world, player);
                dialogue::close_for(world, player);
                world
                    .resource_mut::<Instances>()
                    .answer(flow, Answer::Output(CHANGED));
            }
            Err(refusal) => {
                if let Some(mut view) = world.get_mut::<LookChangeView>(player) {
                    view.refused = Some(refusal);
                    view.answered.raise();
                }
            }
        }
        Ok(())
    });
}

/// Whether a character looking as `before` may change to `after` with `opens` open: a look the
/// game takes from a new character, on a body of the same family, differing only in what was opened.
fn allowed(
    content: &Content,
    before: &Appearance,
    after: &Appearance,
    opens: &[LookOptionKey],
) -> Result<(), LookRefusal> {
    if !look::kin(content, before.body, after.body) {
        return Err(LookRefusal { option: None });
    }
    look::check(content, after)?;
    look::changes_only(content, before, after, opens)
}

fn close(world: &mut World, player: Entity) {
    world
        .entity_mut(player)
        .remove::<(LookChangeSession, LookChangeView)>();
}
