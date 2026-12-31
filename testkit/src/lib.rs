//! What the engine's tests stand on: a game of only the rows a test declares, loaded the way the
//! engine loads any game, and a bare world running only the systems a test names. The server bench
//! stands on one such game too, the crowd.

#![recursion_limit = "256"]

mod art;
mod bag;
mod cases;
mod crowd;
mod defaults;
mod game;
mod held;
mod interface;
mod notices;
mod players;
mod refusals;
mod script;
mod sim;
mod talk;
mod village;
mod wait;

pub use art::{
    BoxedNode, box_glb, boxes_glb, cut_out_boxes_glb, glb, glb_naming_image, glb_of,
    glb_with_image_inside, library_glb, named_boxes_glb, pixels_png, plain_png, png, pose_glb, rig,
    rig_glb, roof_glb, skin_glb, skin_glb_at, skin_glb_resting, wav, wav_over_full,
};
pub use bag::saved_bag;
pub use cases::{at_once, during};
pub use crowd::{crowd, wide_crowd};
pub use defaults::{look, speech, typing};
pub use game::{
    APEX, CLIP, Declared, GEAR, Game, HEIGHTS, Map, POND, ROCK, RUN_PACE, STEP, TURF, WALK_PACE,
    area_id, body_clips, box_border, box_footprint, character_stats, letters, path, piece_file,
    round_footprint, stats, still_liquid, strewn_over,
};
pub use held::{all_standing, held_otherwise, named_in_vain};
pub use interface::{CHARACTER_SELECT_AREA, mark};
pub use players::{confer, saved, saved_as};
pub use refusals::{rules, rules_in};
pub use script::{chain, dialogue, hunting, leads, said, script, told};
pub use sim::{Sim, drawn_seed, sent};
pub use village::{BARREL, GRAVEL, YARD, one_of_each, village, yard};
pub use wait::{off, until};
