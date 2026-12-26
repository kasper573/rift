//! What the parts of a body are proposed to be from the models brought in for it: which clip it
//! plays for what, the space it is hit in, which joints of another rig move which of its own, and
//! which files are the pieces it may wear. Starting points, every one of them.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::LazyLock;

use engine::core::content::files::name_char;
use engine::core::units::{Meters, Millis};
use engine::systems::actor::body::{
    ATTACK, BodyHitbox, DEATH, HITBOX_HEIGHTS, HITBOX_RADII, IDLE, RUN, Swapped, TALK, WALK,
};
use engine::systems::actor::skeleton::{ClipName, JointName, PieceKey, PlayName};

use super::model::Model;
use crate::rows::{name_from, part_of_name};
use crate::tabs::file_title;

/// What every body is asked what it plays for, in the order it is asked.
pub const MATCHED: [&str; 6] = [IDLE, WALK, RUN, ATTACK, DEATH, TALK];

/// The words a clip for each of [`MATCHED`] goes by, the likeliest first.
static CLIP_WORDS: LazyLock<BTreeMap<PlayName, Vec<String>>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("clip_words.json")).expect("the words clips go by")
});

/// The clip each of [`MATCHED`] plays by the names of `clips`, none for two of them.
pub fn matched(clips: &[String]) -> BTreeMap<PlayName, ClipName> {
    let mut left: Vec<(&String, Vec<String>)> =
        clips.iter().map(|clip| (clip, words_of(clip))).collect();
    let mut matched = BTreeMap::new();
    for play in MATCHED.map(PlayName::new) {
        let words = CLIP_WORDS.get(&play).map_or(&[][..], Vec::as_slice);
        let fitting = left.iter().enumerate().filter_map(|(at, (_, named))| {
            let rank = words.iter().position(|word| named.contains(word))?;
            Some((rank, named.len(), at))
        });
        if let Some((.., at)) = fitting.min() {
            let (clip, _) = left.remove(at);
            matched.insert(play, ClipName::new(clip.as_str()));
        }
    }
    matched
}

/// The space the thing `model` shows is hit in: as tall as its top at rest, and as wide as holds
/// most of it.
pub fn hitbox(model: &Model) -> BodyHitbox {
    let corners = model.faces().into_iter().flat_map(|face| face.corners);
    let (mut top, mut reaches) = (0.0_f32, Vec::new());
    for corner in corners {
        top = top.max(corner.y);
        reaches.push(corner.x.hypot(corner.z));
    }
    reaches.sort_by(f32::total_cmp);
    let median = reaches.get(reaches.len() / 2).copied().unwrap_or_default();
    let whole = |value: f32, within: &std::ops::RangeInclusive<f64>| {
        let rounded = (f64::from(value) * 100.0).round() / 100.0;
        Meters(rounded.clamp(*within.start(), *within.end()))
    };
    BodyHitbox {
        radius: whole(median * REACH_OF_MOST, &HITBOX_RADII),
        height: whole(top, &HITBOX_HEIGHTS),
    }
}

/// How many times the median reach of a body holds most of it.
const REACH_OF_MOST: f32 = 1.5;

/// When the blow of an attack that runs `length` lands: nothing in a file says.
pub fn hit(length: Millis) -> Millis {
    Millis((length.0 / 2.0).round())
}

/// Which joint of `ours` each of `theirs` moves: the one of the same name, or of the same name but
/// for how its side and its words are written.
pub fn joint_pairs(
    theirs: &BTreeSet<String>,
    ours: &BTreeSet<String>,
) -> BTreeMap<JointName, JointName> {
    let mut left: BTreeSet<&String> = ours.iter().collect();
    let mut pairs = BTreeMap::new();
    let mut pair = |his: &String, own: &String| {
        pairs.insert(JointName::new(his.as_str()), JointName::new(own.as_str()));
    };
    let mut unpaired = Vec::new();
    for his in theirs {
        if left.remove(his) {
            pair(his, his);
        } else {
            unpaired.push(his);
        }
    }
    for his in unpaired {
        let named = SidedName::of(his);
        let own = left.iter().find(|own| SidedName::of(own) == named).copied();
        if let Some(own) = own {
            left.remove(own);
            pair(his, own);
        }
    }
    pairs
}

/// Which of `joints` what hung from the node `above` elsewhere hangs from: the one named after it.
pub fn hangs_from(joints: &BTreeSet<String>, above: &str) -> Option<String> {
    if joints.contains(above) {
        return Some(above.to_owned());
    }
    let named = SidedName::of(above);
    joints
        .iter()
        .find(|name| SidedName::of(name) == named)
        .cloned()
}

/// A piece a body may wear and the files it is made of, by where each came from among those given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProposedPiece {
    pub key: PieceKey,
    /// The place of each file among those given, with the path it gets.
    pub files: Vec<(usize, String)>,
    /// The files other bodies wear in place of those, where they go by their swapped names.
    pub twins: Vec<(usize, String)>,
}

/// The pieces the files called `names` are of the body called `body`, laid in `folder`: left and
/// right are one piece, and so are the files bodies based on it wear in their place, by the words
/// `swaps` they swap in its names.
pub fn pieces(
    names: &[String],
    body: &str,
    folder: &str,
    swaps: &[BTreeMap<String, String>],
) -> Vec<ProposedPiece> {
    let words: BTreeSet<&str> = (swaps.iter().flat_map(BTreeMap::keys))
        .map(String::as_str)
        .collect();
    let file_of = |name: &String| format!("{}.glb", spelled(name, &words));
    let laid = |name: &String| match folder {
        "" => file_of(name),
        folder => format!("{folder}/{}", file_of(name)),
    };
    let mut twins: BTreeMap<usize, (usize, String)> = BTreeMap::new();
    for (at, name) in names.iter().enumerate() {
        for words in swaps {
            let twin = Swapped::of(words).word(&laid(name));
            let called = words_of(file_title(&twin).trim_end_matches(".glb"));
            let found = names.iter().position(|other| words_of(other) == called);
            if let Some(found) = found.filter(|found| *found != at) {
                twins.insert(found, (at, twin));
            }
        }
    }
    let swapped = swaps.iter().flat_map(BTreeMap::iter);
    let bodies: BTreeSet<String> = swapped
        .flat_map(|(from, to)| [from, to])
        .map(String::as_str)
        .chain([body])
        .flat_map(words_of)
        .collect();
    let mut pieces: Vec<ProposedPiece> = Vec::new();
    for (at, name) in names.iter().enumerate() {
        if twins.contains_key(&at) {
            continue;
        }
        let words = words_of(name).into_iter();
        let kept: Vec<String> = words
            .filter(|word| !bodies.contains(word) && side_of(word).is_none())
            .collect();
        let key = match kept.as_slice() {
            [] => name_from(name),
            kept => kept.join("_"),
        };
        let own = twins.iter().filter(|(_, (of, _))| *of == at);
        let own = own.map(|(twin, (_, path))| (*twin, path.clone()));
        let piece = pieces.iter_mut().find(|piece| piece.key.as_str() == key);
        match piece {
            Some(piece) => {
                piece.files.push((at, laid(name)));
                piece.twins.extend(own);
            }
            None => pieces.push(ProposedPiece {
                key: PieceKey::new(key),
                files: vec![(at, laid(name))],
                twins: own.collect(),
            }),
        }
    }
    pieces
}

/// The name of the file called `name`, those of `words` it holds spelled as they are: a body swaps
/// a word in the names of its files only where it is written so.
fn spelled(name: &str, words: &BTreeSet<&str>) -> String {
    let parts = parts_of(name);
    let mut file = String::new();
    let (mut at, mut written) = (0, 0);
    while let Some(first) = parts.get(at) {
        let longest = (at..parts.len()).rev().find_map(|last| {
            let said = name[first.start..parts[last].end].to_lowercase();
            let word = words.iter().find(|word| word.to_lowercase() == said)?;
            let named = |c: char| c.is_ascii_alphanumeric() || name_char(c);
            word.chars().all(named).then_some((last, word))
        });
        if let Some((last, word)) = longest {
            file.push_str(&part_of_name(&name[written..first.start]));
            file.push_str(word);
            written = parts[last].end;
            at = last;
        }
        at += 1;
    }
    file.push_str(&part_of_name(&name[written..]));
    file.trim_matches('_').to_owned()
}

/// A name taken apart: its words but for the one that says a side, and that side.
#[derive(PartialEq, Eq)]
struct SidedName {
    words: String,
    side: Option<Side>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Left,
    Right,
}

impl SidedName {
    fn of(name: &str) -> SidedName {
        let words = words_of(name);
        SidedName {
            side: words.iter().find_map(|word| side_of(word)),
            words: (words.into_iter())
                .filter(|word| side_of(word).is_none())
                .collect(),
        }
    }
}

fn side_of(word: &str) -> Option<Side> {
    match word {
        "l" | "left" => Some(Side::Left),
        "r" | "right" => Some(Side::Right),
        _ => None,
    }
}

/// The words of a name in lower case.
fn words_of(name: &str) -> Vec<String> {
    let parts = parts_of(name).into_iter();
    parts.map(|part| name[part].to_lowercase()).collect()
}

/// Where the words of a name are, parted by whatever is no letter or digit, by a capital after a
/// small letter, and between letters and digits.
fn parts_of(name: &str) -> Vec<Range<usize>> {
    let mut parts: Vec<Range<usize>> = Vec::new();
    let mut before = None;
    for (at, c) in name.char_indices() {
        if c.is_alphanumeric() {
            let starts = before.is_none_or(|before: char| {
                !before.is_alphanumeric()
                    || before.is_lowercase() && c.is_uppercase()
                    || before.is_numeric() != c.is_numeric()
            });
            if starts {
                parts.push(at..at);
            }
            if let Some(part) = parts.last_mut() {
                part.end = at + c.len_utf8();
            }
        }
        before = Some(c);
    }
    parts
}
