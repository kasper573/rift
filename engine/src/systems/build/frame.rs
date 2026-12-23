//! The beams standing proud of a framed wall: rails along its foot and head, posts at its ends
//! and between them, braces up from its end posts, and under a roof the frame of a gable or of
//! a wall under one slope.

use bevy::math::Vec2;

use super::look::FrameLook;
use super::mesh::{Face, Mesher};

/// The frame of a stretch of wall on `face`, from `low` to `high` along and up it, standing
/// clear of what is `blocked`, each a box from its low corner to its high one: the openings cut
/// in the stretch.
pub(super) fn wall(
    mesher: &mut Mesher,
    frame: &FrameLook,
    face: &Face,
    (low, high): (Vec2, Vec2),
    blocked: &[(Vec2, Vec2)],
) {
    let beam = frame.beam.0 as f32;
    let proud = frame.proud.0 as f32;
    let tile = frame.tile.0 as f32;
    let length = high.x - low.x;
    if length <= beam * 2.0 || high.y - low.y <= beam * 2.0 {
        return;
    }
    let mut lay = |from: Vec2, to: Vec2, across: f32, proud: f32| {
        mesher.beam(
            frame.material,
            face,
            (from, to),
            (across, proud, SUNK),
            tile,
        );
    };
    // A post at either end, wide enough to meet the post of the face round the corner.
    let post = beam + proud;
    for middle in [low.x - proud + post / 2.0, high.x + proud - post / 2.0] {
        lay(
            Vec2::new(middle, low.y),
            Vec2::new(middle, high.y),
            post,
            proud,
        );
    }
    let (inside_low, inside_high) = (low + Vec2::splat(beam), high - Vec2::splat(beam));
    let bays = (length / frame.posts.0 as f32).ceil().max(1.0) as usize;
    let clear = |from: f32, to: f32, foot: f32, head: f32| {
        blocked.iter().all(|(block_low, block_high)| {
            to <= block_low.x || from >= block_high.x || head <= block_low.y || foot >= block_high.y
        })
    };
    let mut posts: Vec<f32> = vec![inside_low.x, inside_high.x];
    for bay in 1..bays {
        let middle = low.x + length * bay as f32 / bays as f32;
        if clear(
            middle - beam / 2.0,
            middle + beam / 2.0,
            inside_low.y,
            inside_high.y,
        ) {
            lay(
                Vec2::new(middle, inside_low.y),
                Vec2::new(middle, inside_high.y),
                beam,
                proud,
            );
            posts.push(middle - beam / 2.0);
            posts.push(middle + beam / 2.0);
        }
    }
    if frame.rails {
        for (foot, head) in [(low.y, inside_low.y), (inside_high.y, high.y)] {
            let mut gaps: Vec<(f32, f32)> = blocked
                .iter()
                .filter(|(block_low, block_high)| block_low.y < head && block_high.y > foot)
                .map(|(block_low, block_high)| (block_low.x, block_high.x))
                .collect();
            gaps.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut from = inside_low.x;
            for (start, end) in gaps.into_iter().chain([(inside_high.x, inside_high.x)]) {
                let to = start.min(inside_high.x);
                if to - from > beam {
                    let middle = (foot + head) / 2.0;
                    lay(Vec2::new(from, middle), Vec2::new(to, middle), beam, proud);
                }
                from = from.max(end);
            }
        }
    }
    if frame.braces {
        // A brace runs from part way up each end post to the head, as far along as it rises.
        let rise = (inside_high.y - inside_low.y) * BRACE_RISE;
        posts.sort_by(f32::total_cmp);
        let room = posts.get(1).map_or(0.0, |next| next - inside_low.x);
        if rise > beam && room >= rise {
            let ends = [(inside_low.x, 1.0), (inside_high.x, -1.0)];
            for (post, way) in ends {
                let (from, to) = (
                    Vec2::new(post, inside_high.y - rise),
                    Vec2::new(post + way * rise, inside_high.y),
                );
                if clear(from.x.min(to.x), from.x.max(to.x), from.y, to.y) {
                    lay(from, to, beam * BRACE_WIDTH, proud * BRACE_PROUD);
                }
            }
        }
    }
}

/// The frame of a wall under one slope on `face`, `wide` long, `near` high where it starts and
/// `far` high where it ends: a beam under the slope, posts up to it as far apart as the wall's
/// are, and a rail along its foot where the wall has rails.
pub(super) fn under_slope(
    mesher: &mut Mesher,
    frame: &FrameLook,
    face: &Face,
    wide: f32,
    (near, far): (f32, f32),
) {
    let beam = frame.beam.0 as f32;
    let proud = frame.proud.0 as f32;
    let tile = frame.tile.0 as f32;
    if wide <= beam * 2.0 || near.max(far) <= beam * 2.0 {
        return;
    }
    let mut lay = |from: Vec2, to: Vec2, across: f32, proud: f32| {
        mesher.beam(
            frame.material,
            face,
            (from, to),
            (across, proud, SUNK),
            tile,
        );
    };
    let slope = Vec2::new(wide, far - near).normalize();
    // The rafter lies just under the slope, so it shows whole under the roof's edge.
    let under = beam / 2.0 / slope.x.max(f32::EPSILON);
    lay(
        Vec2::new(0.0, near - under),
        Vec2::new(wide, far - under),
        beam,
        proud,
    );
    let foot = if frame.rails {
        lay(
            Vec2::new(0.0, beam / 2.0),
            Vec2::new(wide, beam / 2.0),
            beam,
            proud,
        );
        beam
    } else {
        0.0
    };
    let bays = (wide / frame.posts.0 as f32).ceil().max(1.0) as usize;
    for bay in 0..=bays {
        // The posts at its ends stand within it, the rest astride their marks.
        let along = (wide * bay as f32 / bays as f32).clamp(beam / 2.0, wide - beam / 2.0);
        let head = near + (far - near) * along / wide - under * 2.0;
        if head - foot <= beam {
            continue;
        }
        lay(
            Vec2::new(along, foot),
            Vec2::new(along, head),
            beam,
            proud * BRACE_PROUD,
        );
    }
}

/// The frame of a gable on `face`, `span` wide at its foot and rising to `rise` in the middle:
/// a beam under each slope, a post under the ridge and more either side of it, a collar across
/// half way up, and a rail along its foot where the wall has rails.
pub(super) fn gable(mesher: &mut Mesher, frame: &FrameLook, face: &Face, span: f32, rise: f32) {
    let beam = frame.beam.0 as f32;
    let proud = frame.proud.0 as f32;
    let tile = frame.tile.0 as f32;
    if span <= beam * 4.0 || rise <= beam * 2.0 {
        return;
    }
    let mut lay = |from: Vec2, to: Vec2, across: f32, proud: f32| {
        mesher.beam(
            frame.material,
            face,
            (from, to),
            (across, proud, SUNK),
            tile,
        );
    };
    let middle = span / 2.0;
    let slope = Vec2::new(middle, rise).normalize();
    // Each rafter lies just under its slope, so it shows whole under the roof's edge.
    let under = beam / 2.0 / slope.x.max(f32::EPSILON);
    for foot in [0.0, span] {
        lay(
            Vec2::new(foot, -under),
            Vec2::new(middle, rise - under),
            beam,
            proud,
        );
    }
    let foot = if frame.rails {
        lay(
            Vec2::new(0.0, beam / 2.0),
            Vec2::new(span, beam / 2.0),
            beam,
            proud,
        );
        beam
    } else {
        0.0
    };
    lay(
        Vec2::new(middle, foot),
        Vec2::new(middle, rise - under * 2.0),
        beam,
        proud * BRACE_PROUD,
    );
    // Posts either side of the one under the ridge, as far apart as the wall's are, each up
    // to the rafter over it.
    let bays = (middle / frame.posts.0 as f32).ceil().max(1.0) as usize;
    for bay in 1..bays {
        let out = middle * bay as f32 / bays as f32;
        let head = rise * (1.0 - out / middle) - under * 2.0;
        if head - foot <= beam {
            continue;
        }
        for way in [-1.0, 1.0] {
            lay(
                Vec2::new(middle + way * out, foot),
                Vec2::new(middle + way * out, head),
                beam,
                proud * BRACE_PROUD,
            );
        }
    }
    let collar = rise * COLLAR_RISE;
    let half = middle * (1.0 - COLLAR_RISE) - under;
    if half > beam {
        lay(
            Vec2::new(middle - half, collar),
            Vec2::new(middle + half, collar),
            beam,
            proud * BRACE_PROUD,
        );
        if frame.braces {
            for way in [-1.0, 1.0] {
                lay(
                    Vec2::new(middle + way * beam / 2.0, collar * STRUT_FOOT),
                    Vec2::new(middle + way * half * STRUT_REACH, collar - beam / 2.0),
                    beam * BRACE_WIDTH,
                    proud * BRACE_PROUD * BRACE_PROUD,
                );
            }
        }
    }
}

/// How far a beam is let into the wall it lies on, so nothing shows between them.
const SUNK: f32 = 0.02;
/// How far up a wall, from its head down, a brace meets its post, as a share of the wall's
/// height between its rails.
const BRACE_RISE: f32 = 0.55;
/// How wide a brace is, and how far it stands out, as shares of a post's: a brace is the
/// lighter timber, and lies behind the faces of the beams it runs into.
const BRACE_WIDTH: f32 = 0.7;
const BRACE_PROUD: f32 = 0.8;
/// How far up a gable its collar lies.
const COLLAR_RISE: f32 = 0.5;
/// Where a gable's struts stand: from so far up the post under the collar, out to so far along
/// the collar's half.
const STRUT_FOOT: f32 = 0.15;
const STRUT_REACH: f32 = 0.75;
