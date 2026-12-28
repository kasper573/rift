//! What the editor may hold: its budget table, with every pool it fills and the most that pool
//! may hold.

use engine::core::audio::playback::SOUND_CLIPS;
use engine::core::budget::Budget;
use engine::core::ground::{GROUND_BLOCKS, GROUND_TILES, GROUND_TILES_DRAWN};
use engine::core::parts::PARTS;
use engine::core::render::video::ViewDistance;
use engine::core::render::world::gpu::arena::PROP_INSTANCES;
use engine::core::render::world::gpu::impostor::IMPOSTORS;
use engine::core::units::Bytes;
use engine::systems::movement::field::WALK_FIELDS;

/// What the editor may hold while its video settings see as far as `view`.
pub fn editor(view: ViewDistance) -> &'static Budget {
    match view {
        ViewDistance::Near => &NEAR,
        ViewDistance::Middle => &MIDDLE,
        ViewDistance::Far => &FAR,
    }
}

static NEAR: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(256)),
    (&GROUND_BLOCKS, Bytes::mebibytes(128)),
    (&GROUND_TILES_DRAWN, Bytes::mebibytes(256)),
    (&WALK_FIELDS, Bytes::mebibytes(128)),
    (&PARTS, Bytes::mebibytes(128)),
    (&SOUND_CLIPS, Bytes::mebibytes(24)),
    (&IMPOSTORS, Bytes::mebibytes(256)),
    (&PROP_INSTANCES, Bytes::mebibytes(48)),
]);

static MIDDLE: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(256)),
    (&GROUND_BLOCKS, Bytes::mebibytes(128)),
    (&GROUND_TILES_DRAWN, Bytes::mebibytes(320)),
    (&WALK_FIELDS, Bytes::mebibytes(128)),
    (&PARTS, Bytes::mebibytes(128)),
    (&SOUND_CLIPS, Bytes::mebibytes(24)),
    (&IMPOSTORS, Bytes::mebibytes(256)),
    (&PROP_INSTANCES, Bytes::mebibytes(96)),
]);

static FAR: Budget = Budget(&[
    (&GROUND_TILES, Bytes::mebibytes(256)),
    (&GROUND_BLOCKS, Bytes::mebibytes(128)),
    (&GROUND_TILES_DRAWN, Bytes::mebibytes(384)),
    (&WALK_FIELDS, Bytes::mebibytes(128)),
    (&PARTS, Bytes::mebibytes(128)),
    (&SOUND_CLIPS, Bytes::mebibytes(24)),
    (&IMPOSTORS, Bytes::mebibytes(256)),
    (&PROP_INSTANCES, Bytes::mebibytes(160)),
]);
