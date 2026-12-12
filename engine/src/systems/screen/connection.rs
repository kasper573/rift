use bevy::app::AppExit;
use bevy::prelude::*;
use bevy::tasks::Task;
use bevy_egui::EguiPrimaryContextPass;
use bevy_replication::ServerLink;
use ui::egui;
use ui::ink;

use super::characters::SessionRefused;
use super::sign_in::SignInFailure;
use super::{ClientScreen, Notice, Retry, notice_screen};
use crate::core::content::sync::SyncedContent;
use crate::core::content::{Content, version};
use crate::core::gui::{self, Band};
use crate::core::math::Rng;
use crate::core::net::auth::Credentials;
use crate::core::net::transport::{Connection, read_token};
use crate::core::os::{FetchFailure, Http, StartParams};
use crate::core::render::transition::{ActiveTransition, ScreenTransitionPhase};
use crate::core::time;
use crate::core::timeline;
use crate::core::units::Seconds;
use crate::core::work::{Work, WorkKind, WorkStep};
use crate::systems::messages;
use crate::systems::player::characters::{ChosenCharacter, SessionRefusal, SessionRequest};
use crate::systems::player::{JoinRequest, session};

/// A session asked of the server, to connect to the world it hands out.
pub static CONNECTING: WorkKind = WorkKind::new("Connecting to the server", WorkStep::Connecting);

pub struct ConnectionPlugin;

impl Plugin for ConnectionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Retry>()
            .init_resource::<Backdrop>()
            .add_systems(OnEnter(ClientScreen::Connecting), (veil, begin_session))
            .add_systems(OnEnter(ClientScreen::Lost), (veil, lost))
            .add_systems(OnEnter(ClientScreen::Area), settle)
            .add_systems(Update, retry_when_due.run_if(in_state(ClientScreen::Lost)))
            .add_systems(
                EguiPrimaryContextPass,
                (
                    connecting.run_if(in_state(ClientScreen::Connecting)),
                    connection_lost.run_if(in_state(ClientScreen::Lost)),
                )
                    .in_set(Band::System),
            );
    }
}

/// Where a player leaving the world goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaveTo {
    Characters,
    Desktop,
}

/// Leaves the world. The connection says goodbye as it closes, so the server lets the character
/// go as it does any whose player is gone, and everything the server sent is let go of with it.
pub(crate) fn leave_world(world: &mut World, to: LeaveTo) {
    world.remove_resource::<PendingSession>();
    world.remove_resource::<JoinOnWelcome>();
    world.remove_resource::<Connection>();
    world.remove_resource::<ServerLink>();
    match to {
        LeaveTo::Characters => {
            world.remove_resource::<ChosenCharacter>();
            world
                .resource_mut::<NextState<ClientScreen>>()
                .set(ClientScreen::Characters);
        }
        LeaveTo::Desktop => {
            world.write_message(AppExit::Success);
        }
    }
}

/// Set once the server welcomes the connection, until the client asks to join.
#[derive(Resource)]
pub(super) struct JoinOnWelcome;

pub(super) fn join_once_welcomed(world: &mut World) {
    if world.get_resource::<JoinOnWelcome>().is_none() || session::my_id(world).is_none() {
        return;
    }
    info!("connection welcomed; joining");
    timeline::mark("session welcomed");
    world.write_message(JoinRequest);
    world.remove_resource::<JoinOnWelcome>();
}

#[derive(Resource)]
pub struct PendingSession {
    task: Task<Result<String, FetchFailure>>,
}

/// Set while the server last refused a session because it could not read what it has saved of
/// the account.
#[derive(Resource)]
struct RecordsUnreachable;

fn begin_session(world: &mut World) {
    world.remove_resource::<RecordsUnreachable>();
    let Some(credentials) = world.get_resource::<Credentials>().cloned() else {
        error!("no access token; cannot open a session");
        return;
    };
    let game_server_url = world.resource::<StartParams>().game_server_url.clone();
    let content = world
        .resource::<SyncedContent>()
        .manifest
        .index
        .hash
        .clone();
    let character = world
        .get_resource::<ChosenCharacter>()
        .and_then(|chosen| chosen.0.clone());
    let body = serde_json::to_string(&SessionRequest {
        build: version::build().to_owned(),
        content,
        character,
    })
    .expect("a session request serializes");
    let fetch = world.resource::<Http>().post(
        format!("{game_server_url}/session"),
        credentials.authorization,
        body,
    );
    let task = world.resource::<Work>().spawn_io(&CONNECTING, fetch);
    timeline::mark("session asked");
    world.insert_resource(PendingSession { task });
}

pub(super) fn poll_session(world: &mut World) {
    let Some((_, outcome)) =
        super::finished::<PendingSession, _>(world, |pending| &mut pending.task)
    else {
        return;
    };
    match outcome {
        Ok(token) => match read_token(&token).map(Connection::open) {
            Some(Ok(connection)) => {
                world.insert_resource(connection);
                world.insert_resource(JoinOnWelcome);
                info!("connection opened");
                timeline::mark("session opened");
            }
            Some(Err(error)) => error!("could not open a connection: {error}"),
            None => error!("the server handed out no connect token"),
        },
        Err(FetchFailure::Status { status: 401, body }) => {
            info!("the server refused the sign-in: {body}");
            world.remove_resource::<Credentials>();
            let refused = messages::of(world.resource::<Content>())
                .screen
                .sign_in_refused()
                .to_owned();
            world.insert_resource(SignInFailure(refused));
            world
                .resource_mut::<NextState<ClientScreen>>()
                .set(ClientScreen::SigningIn);
        }
        Err(FetchFailure::Status { body, .. })
            if let Ok(refusal) = serde_json::from_str::<SessionRefusal>(&body) =>
        {
            info!("the server refused the character chosen: {refusal:?}");
            world.insert_resource(SessionRefused(refusal));
            world
                .resource_mut::<NextState<ClientScreen>>()
                .set(ClientScreen::Characters);
        }
        Err(FetchFailure::Status { status: 503, body }) => {
            info!("the server refused the session: {body}");
            world.insert_resource(RecordsUnreachable);
        }
        // Loading again finds out what changed, and catches the client up or relaunches it.
        Err(FetchFailure::Status { status: 409, body }) => {
            info!("the server refused the session: {body}");
            world
                .resource_mut::<NextState<ClientScreen>>()
                .set(ClientScreen::Loading);
        }
        Err(error) => error!("could not open a session: {error}"),
    }
}

/// Whether the screen hides the world, decided as it opens: a transition already under way
/// covers the world itself.
#[derive(Resource, Default)]
struct Backdrop(Option<egui::Color32>);

fn veil(transition: Res<ActiveTransition>, mut backdrop: ResMut<Backdrop>) {
    backdrop.0 = overlay(transition.phase());
}

/// Says it connects in a notice, unless a cover stands over the screen, whose corner says it.
fn connecting(world: &mut World) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let Some(backdrop) = world.resource::<Backdrop>().0 else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).screen;
    let notice = Notice {
        title: words.connecting(),
        lines: &[],
        notes: &[],
        progress: None,
        actions: &[],
    };
    notice_screen(&gui, "connecting", Some(backdrop), notice);
}

fn lost(world: &mut World) {
    let now = time::uptime(world);
    let retry = *world.resource::<Retry>();
    let next = retry.failed(now, &mut world.resource_mut::<Rng>());
    world.insert_resource(next);
}

fn connection_lost(world: &mut World) {
    let Some(gui) = gui::context(world) else {
        return;
    };
    let content = world.resource::<Content>().clone();
    let words = &messages::of(&content).screen;
    let (title, line, action) = if world.contains_resource::<RecordsUnreachable>() {
        (
            words.records_unreachable(),
            words.records_safe(),
            words.try_again(),
        )
    } else {
        (
            words.connection_lost(),
            words.reconnecting(),
            words.retry_now(),
        )
    };
    let notice = Notice {
        title,
        lines: &[line.to_owned()],
        notes: &[],
        progress: None,
        actions: &[
            egui::RichText::new(action),
            egui::RichText::new(words.character_select()),
        ],
    };
    match notice_screen(&gui, "lost", world.resource::<Backdrop>().0, notice) {
        Some(0) => {
            let held = world.resource::<Retry>().held();
            world.insert_resource(held);
            world
                .resource_mut::<NextState<ClientScreen>>()
                .set(ClientScreen::Loading);
        }
        Some(_) => {
            world.insert_resource(Retry::default());
            leave_world(world, LeaveTo::Characters);
        }
        None => {}
    }
}

fn settle(mut retry: ResMut<Retry>) {
    *retry = Retry::default();
}

fn retry_when_due(
    time: Res<Time>,
    mut retry: ResMut<Retry>,
    mut next: ResMut<NextState<ClientScreen>>,
) {
    let now = Seconds(time.elapsed_secs());
    if retry.is_due(now) {
        *retry = retry.held();
        next.set(ClientScreen::Loading);
    }
}

fn overlay(phase: ScreenTransitionPhase) -> Option<egui::Color32> {
    (phase == ScreenTransitionPhase::Idle).then_some(ink::VEIL)
}
