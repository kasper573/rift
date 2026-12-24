//! What a body or a held item loads with and is worth a look.

use std::collections::BTreeSet;

use super::body::{ATTACK, BodyDef, BodyId, RUN, WALK};
use super::skeleton::ClipName;
use super::stance::StanceId;
use crate::core::content::media::GltfInfos;
use crate::core::content::{Content, ContentProblem, Loading, ModelRef, name_of};
use crate::systems::GameSettings;
use crate::systems::item::{ItemDef, Wear};

pub fn look_over(loading: &mut Loading) {
    let content = loading.content();
    let worn = worn(loading, &content);
    let table = content.table::<BodyDef>();
    for (id, body) in loading.rows::<BodyDef>(&content) {
        if !worn.contains(&id) {
            let problem = ContentProblem::new(
                "worn by nobody",
                "Nobody wears this body",
                "a creature, a class or an item that names it",
            );
            loading.row_warning(id, "", problem);
        }
        // What a body takes from its base is told where the base says it.
        let base = table.based_on(id).map(|base| base.get(&content));
        for (index, borrowed) in body.retarget.iter().enumerate() {
            let told = base.is_some_and(|base| base.retarget.contains(borrowed));
            if borrowed.joints.is_empty() && !told {
                let problem = ContentProblem::new(
                    "no joint paired",
                    "None of the joints these clips were made on is paired with one of its own. \
                     They move nothing",
                    "which joint of this body each of theirs moves",
                );
                loading.row_warning(id, &format!("/retarget/{index}/joints"), problem);
            }
        }
        let base = base.map(unmarked);
        let base = base.unwrap_or_default();
        for found in unmarked(body) {
            if (base.iter()).any(|known| (&known.at, known.lacks) == (&found.at, found.lacks)) {
                continue;
            }
            let (rule, said, expected) = match found.lacks {
                Lacks::Hit => (
                    "attack without a hit",
                    format!("{} has no hit. The blow lands at the start", found.clip),
                    "a mark where the blow lands",
                ),
                Lacks::Pace => (
                    "step without a pace",
                    format!("{} has no pace. Its feet may slide", found.clip),
                    "how much ground the clip covers",
                ),
            };
            loading.row_warning(id, &found.at, ContentProblem::new(rule, said, expected));
        }
    }
    check_taken_in(loading, &content);
    check_held(loading, &content);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Lacks {
    Hit,
    Pace,
}

/// A clip that lacks a mark what plays it goes by.
struct Unmarked {
    at: String,
    clip: ClipName,
    lacks: Lacks,
}

/// The clips of `body` that land a blow or take a step without saying where or how far.
fn unmarked(body: &BodyDef) -> Vec<Unmarked> {
    let mut found = Vec::new();
    for (at, name, play) in body.every_play() {
        let lacks = match name.as_str() {
            ATTACK => Lacks::Hit,
            WALK | RUN => Lacks::Pace,
            _ => continue,
        };
        for clip in play.clips() {
            let marks = body.marks.get(clip);
            let marked = marks.is_some_and(|marks| match lacks {
                Lacks::Hit => marks.hit.is_some(),
                Lacks::Pace => marks.pace.is_some(),
            });
            let told = found
                .iter()
                .any(|known: &Unmarked| known.clip == *clip && known.lacks == lacks);
            if !marked && !told {
                found.push(Unmarked {
                    at: at.clone(),
                    clip: clip.clone(),
                    lacks,
                });
            }
        }
    }
    found
}

/// The bodies something of the game names, and those a body it names is based on.
fn worn(loading: &Loading, content: &Content) -> BTreeSet<BodyId> {
    let table = content.table::<BodyDef>();
    let named = table.ids().filter(|&id| loading.is_named(content, id));
    named
        .flat_map(|id| [Some(id), table.based_on(id)])
        .flatten()
        .collect()
}

fn check_taken_in(loading: &mut Loading, content: &Content) {
    let infos = &content.built::<GltfInfos>().0;
    let mut told: BTreeSet<&ModelRef> = BTreeSet::new();
    for (id, body) in loading.rows::<BodyDef>(content) {
        let own = body.model.own.iter().map(|model| (String::new(), model));
        let borrowed = body.retarget.iter().enumerate().flat_map(|(index, from)| {
            let clips = from.clips.iter().enumerate();
            clips.map(move |(clip, file)| (format!("/retarget/{index}/clips/{clip}"), file))
        });
        let clothes = body.wardrobe.iter().flat_map(|(group, held)| {
            held.pieces.iter().flat_map(move |(piece, of)| {
                let at = format!("/wardrobe/{group}/pieces/{piece}/files");
                let files = of.files.iter().enumerate();
                files.map(move |(file, model)| (format!("{at}/{file}"), model))
            })
        });
        for (at, model) in own.chain(borrowed).chain(clothes) {
            let unknown = infos.get(model.as_str()).is_some_and(|info| !info.signed);
            if unknown && told.insert(model) {
                let problem = ContentProblem::new(
                    "not taken in",
                    "Saved by another program and not taken in yet",
                    "open it in the editor",
                );
                loading.row_warning(id, &at, problem);
            }
        }
    }
}

/// An item players hold in a stance the body a new character has knows nothing of.
fn check_held(loading: &mut Loading, content: &Content) {
    let settings = content.try_built::<GameSettings>();
    let class = settings.and_then(|settings| settings.player.classes.first());
    let Some(look) = class.and_then(|class| class.get(content).look.laid(content)) else {
        return;
    };
    let body = look.body;
    let def = body.get(content);
    let knows = |stance: StanceId| {
        def.stances.contains_key(&stance) || def.carries.iter().any(|arm| arm.r#in == stance)
    };
    for (id, item) in loading.rows::<ItemDef>(content) {
        let Some((stance, _)) = item.wear(content).and_then(Wear::grasp) else {
            continue;
        };
        let parts = stance.get(content).pairs().iter().flatten();
        if knows(stance) || parts.copied().any(knows) {
            continue;
        }
        let problem = ContentProblem::new(
            "held as nothing",
            format!(
                "{} does nothing of its own with a {}",
                in_title_case(name_of(body.path(content))),
                item.name
            ),
            format!(
                "plays or a carried arm for the stance {}",
                stance.get(content).name
            ),
        );
        loading.row_warning(id, "", problem);
    }
}

fn in_title_case(name: &str) -> String {
    let words = name.split('_').map(|word| {
        let mut letters = word.chars();
        letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        })
    });
    words.collect::<Vec<String>>().join(" ")
}
