//! What the game server and the game client may each hold: a budget table for each, with every
//! pool it fills and the most that pool may hold.

use bevy_app::{App, Plugin, Update};
use bevy_ecs::prelude::*;
use bevy_replication::SendBound;

use crate::core::audio::playback::SOUND_CLIPS;
use crate::core::budget::Budget;
use crate::core::ground::{GROUND_BLOCKS, GROUND_TILES, GROUND_TILES_DRAWN};
use crate::core::parts::PARTS;
use crate::core::render::video::{VideoPreferences, ViewDistance};
use crate::core::render::world::gpu::arena::PROP_INSTANCES;
use crate::core::render::world::gpu::impostor::IMPOSTORS;
use crate::core::units::Bytes;
use crate::systems::movement::field::WALK_FIELDS;

/// What a game server may hold of what it works out of its areas' ground, all its worlds
/// together. The ground its players hold counts toward a pool first and stays for as long as
/// they hold it, over the pool if it must; what nobody holds keeps to what that leaves. So a
/// server's memory follows its game's content, who plays and how far apart, and this table,
/// never how much land its areas hold or how far its players have roamed.
pub static SERVER: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(48)),
    (&GROUND_BLOCKS, Bytes::mebibytes(48)),
    (&WALK_FIELDS, Bytes::mebibytes(96)),
    (&PARTS, Bytes::mebibytes(32)),
]);

/// How much a game server tells each client a send, however many things it sees: every change
/// of the nearest, and of the rest those whose turn it is, so a crowd of thousands in one place
/// costs each of its clients a fixed amount.
pub const SERVER_SEND: SendBound = SendBound {
    nearest: 64,
    in_turn: 64,
};

/// What a game client may hold while its video settings see as far as `view`.
pub fn client(view: ViewDistance) -> &'static Budget {
    match view {
        ViewDistance::Near => &CLIENT_NEAR,
        ViewDistance::Middle => &CLIENT_MIDDLE,
        ViewDistance::Far => &CLIENT_FAR,
    }
}

/// Keeps the app under the budget its table gives for how far its video settings see, from its
/// first frame and whenever they change.
pub struct VideoBudgetPlugin(pub fn(ViewDistance) -> &'static Budget);

impl Plugin for VideoBudgetPlugin {
    fn build(&self, app: &mut App) {
        let table = self.0;
        app.add_systems(
            Update,
            (move |video: Res<VideoPreferences>| table(video.view_distance).adopt())
                .run_if(resource_changed::<VideoPreferences>),
        );
    }
}

static CLIENT_NEAR: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(64)),
    (&GROUND_BLOCKS, Bytes::mebibytes(48)),
    (&GROUND_TILES_DRAWN, Bytes::mebibytes(192)),
    (&WALK_FIELDS, Bytes::mebibytes(32)),
    (&PARTS, Bytes::mebibytes(32)),
    (&SOUND_CLIPS, Bytes::mebibytes(24)),
    (&IMPOSTORS, Bytes::mebibytes(144)),
    (&PROP_INSTANCES, Bytes::mebibytes(48)),
]);

static CLIENT_MIDDLE: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(96)),
    (&GROUND_BLOCKS, Bytes::mebibytes(64)),
    (&GROUND_TILES_DRAWN, Bytes::mebibytes(256)),
    (&WALK_FIELDS, Bytes::mebibytes(32)),
    (&PARTS, Bytes::mebibytes(32)),
    (&SOUND_CLIPS, Bytes::mebibytes(24)),
    (&IMPOSTORS, Bytes::mebibytes(176)),
    (&PROP_INSTANCES, Bytes::mebibytes(96)),
]);

static CLIENT_FAR: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(128)),
    (&GROUND_BLOCKS, Bytes::mebibytes(64)),
    (&GROUND_TILES_DRAWN, Bytes::mebibytes(320)),
    (&WALK_FIELDS, Bytes::mebibytes(32)),
    (&PARTS, Bytes::mebibytes(32)),
    (&SOUND_CLIPS, Bytes::mebibytes(24)),
    (&IMPOSTORS, Bytes::mebibytes(208)),
    (&PROP_INSTANCES, Bytes::mebibytes(160)),
]);
