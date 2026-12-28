//! The names a body's fields may hold: what bodies play, and the clips, joints, pieces, regions,
//! slots and paints of the body a form is about.

use std::collections::{BTreeMap, BTreeSet};

use engine::core::content::media::GltfInfos;
use engine::core::content::{Content, ContentFile, ContentNames, GameFact, RowCheck, SchemaMark};
use engine::systems::actor::body::{BodyDef, BodyId, ENGINE_PLAYS, RESTING_PLAYS};
use engine::systems::actor::look;
use engine::systems::actor::model::Declared;
use engine::systems::actor::rigging::RigFiles;
pub use engine::systems::actor::skeleton::NameKind;
use engine::systems::actor::skeleton::{ClipName, MoveName, PlayName, Rung};
use engine::systems::actor::{ActorModel, LookDef, LookRow, Motion, Pose};
use engine::systems::class::ClassDef;
use engine::systems::emote::EmoteRow;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::{ItemDef, Wear};
use engine::systems::npc::NpcDef;
use engine::systems::player::test_character::TestCharacterDef;

/// The kind of name a field of `schema` holds, by the marker its schema carries.
pub(crate) fn kind_of_schema(schema: &serde_json::Value) -> Option<NameKind> {
    schema
        .as_object()?
        .keys()
        .find_map(|key| SchemaMark::of_key(key).and_then(NameKind::of_mark))
}

/// A name a field may take, with what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct NameChoice {
    pub name: String,
    pub note: String,
}

impl NameChoice {
    fn new(name: impl Into<String>, note: impl Into<String>) -> NameChoice {
        NameChoice {
            name: name.into(),
            note: note.into(),
        }
    }
}

/// What a body plays for a move: always and in each stance it has something for, the clips found
/// and whether that is where the body names the move itself.
pub struct MoveCoverage {
    pub body: String,
    pub cells: Vec<(String, String, bool)>,
}

/// What every body that loaded plays for the move `name`.
pub fn coverage(content: &Content, name: &MoveName) -> Vec<MoveCoverage> {
    let motion = Motion::Move(name.clone());
    let models = content.table::<BodyDef>().ids();
    let models = models.filter_map(|id| Some((id, ActorModel::loaded(content, id)?)));
    let covered = models.map(|(id, model)| {
        let columns = std::iter::once(None).chain(model.stances().into_iter().map(Some));
        let cells = columns.map(|stance| {
            let named = stance.map_or("Always".to_owned(), |stance| content.name_of(stance));
            let clips = model.cell(stance, &motion, Pose::Idle).clips.iter();
            let clips: Vec<&str> = clips.map(|kept| kept.clip.as_str()).collect();
            let own = match stance {
                Some(_) => Rung::Stance,
                None => Rung::Always,
            };
            let found = model.rung(stance, &motion, Pose::Idle);
            (named, clips.join(" / "), found == own)
        });
        MoveCoverage {
            body: id.name(content).to_owned(),
            cells: cells.collect(),
        }
    });
    covered.collect()
}

/// The names a field of `kind` at `path` may hold in the form editing the row at `row`, or none
/// when the form knows no body to take them from, or the field is where its body makes them up.
pub fn choices(
    content: &Content,
    kind: NameKind,
    row: Option<(&str, &str)>,
    path: &str,
) -> Option<Vec<NameChoice>> {
    known(content, kind, row, path).filter(|_| !made_up(kind, row, path))
}

/// Every name of `kind` there is where [`choices`] says, also where new ones are made up.
pub fn known(
    content: &Content,
    kind: NameKind,
    row: Option<(&str, &str)>,
    path: &str,
) -> Option<Vec<NameChoice>> {
    match (kind, row) {
        (NameKind::Move | NameKind::Gesture, _) => return Some(asked(content)),
        (NameKind::Play, Some((EmoteRow::TABLE, _))) => return Some(asked(content)),
        (NameKind::Slot, Some((ItemDef::TABLE | EquipmentCategoryDef::TABLE, _))) => {
            return Some(every_slot(content));
        }
        _ => {}
    }
    let body = body_of(content, row?, path)?;
    let def = body.get(content);
    Some(match kind {
        NameKind::Move | NameKind::Gesture => return None,
        NameKind::Play => {
            let names = def.every_play().map(|(_, name, _)| name.as_str());
            let names: BTreeSet<&str> = names.chain(ENGINE_PLAYS).collect();
            names
                .into_iter()
                .map(|name| NameChoice::new(name, about(name)))
                .collect()
        }
        NameKind::Clip => clips(content, def),
        NameKind::Joint => {
            let tree = &ActorModel::loaded(content, body)?.rig().tree;
            tree.joints()
                .map(|joint| {
                    let under = format!("under {}", tree.parent_name(joint));
                    NameChoice::new(&tree.nodes[joint].name, under)
                })
                .collect()
        }
        NameKind::Group => (def.wardrobe.iter())
            .map(|(group, of)| NameChoice::new(group.as_str(), &of.label))
            .collect(),
        NameKind::Piece => (def.pieces())
            .map(|(group, key, _)| NameChoice::new(key.as_str(), format!("of {group}")))
            .collect(),
        NameKind::Region => {
            let groups = def.wardrobe.values();
            let regions: BTreeSet<&str> = groups
                .flat_map(|group| group.covers.iter().chain(&group.hides))
                .map(|region| region.as_str())
                .collect();
            regions
                .into_iter()
                .map(|region| NameChoice::new(region, ""))
                .collect()
        }
        NameKind::Slot => (def.slots.iter())
            .map(|slot| NameChoice::new(slot.as_str(), ""))
            .collect(),
        NameKind::Tint => (def.paints.iter())
            .map(|(paint, of)| {
                let [r, g, b] = of.colour.0;
                NameChoice::new(
                    paint.as_str(),
                    format!("#{r:02x}{g:02x}{b:02x} unless painted"),
                )
            })
            .collect(),
        NameKind::LookOption => (look::offered(def).iter())
            .map(|option| NameChoice::new(option.key.as_str(), "what players may choose"))
            .collect(),
    })
}

/// Whether a name of `kind` at `path` of the body `row` is made up there rather than picked.
pub fn made_up(kind: NameKind, row: Option<(&str, &str)>, path: &str) -> bool {
    if !matches!(row, Some((BodyDef::TABLE, _))) {
        return false;
    }
    match kind {
        NameKind::Slot => true,
        NameKind::Region => path.starts_with("/wardrobe"),
        NameKind::Play => path.starts_with("/plays") || path.starts_with("/stances"),
        NameKind::Tint => path.starts_with("/paints"),
        NameKind::Group | NameKind::Piece => path.starts_with("/wardrobe"),
        _ => false,
    }
}

/// Everything a move or a gesture can ask a body for, with the bodies that play it.
fn asked(content: &Content) -> Vec<NameChoice> {
    let mut by: BTreeMap<&PlayName, Vec<&str>> = BTreeMap::new();
    if let Some(declared) = content.try_built::<Declared>() {
        by.extend(declared.names().map(|name| (name, Vec::new())));
    }
    for (id, body) in content.table::<BodyDef>().iter() {
        for (_, name, _) in body.every_play() {
            if !is_asked(name) {
                continue;
            }
            let bodies = by.entry(name).or_default();
            let named = id.name(content);
            if !bodies.contains(&named) {
                bodies.push(named);
            }
        }
    }
    let named = by.into_iter();
    named
        .map(|(name, by)| NameChoice::new(name.as_str(), by.join(", ")))
        .collect()
}

/// Whether a move or a gesture can ask for `name`, which a body plays.
fn is_asked(name: &PlayName) -> bool {
    !ENGINE_PLAYS.contains(&name.as_str()) || RESTING_PLAYS.contains(&name.as_str())
}

/// The first name a move or a gesture can hold that some body plays.
#[derive(Clone, PartialEq)]
pub(crate) struct FirstAsked(pub Option<String>);

impl GameFact for FirstAsked {
    fn of(content: &Content) -> FirstAsked {
        let bodies = content.table::<BodyDef>().iter();
        let names = bodies.flat_map(|(_, body)| body.play_names());
        let first = names.filter(|name| is_asked(name)).min();
        FirstAsked(first.map(|name| name.as_str().to_owned()))
    }
}

fn about(name: &str) -> &'static str {
    if ENGINE_PLAYS.contains(&name) {
        "asked for by the game"
    } else {
        "a move or a gesture"
    }
}

/// Every clip in the files of `body`, those nothing plays first, with the file that holds each.
fn clips(content: &Content, body: &BodyDef) -> Vec<NameChoice> {
    let infos = &content.built::<GltfInfos>().0;
    let Some(files) = RigFiles::read(body, infos, &mut RowCheck::default()) else {
        return Vec::new();
    };
    let played: BTreeSet<&ClipName> = body.clips().into_iter().map(|(_, clip)| clip).collect();
    let (used, unused): (Vec<_>, Vec<_>) =
        files.clips().partition(|clip| played.contains(&clip.name));
    unused
        .into_iter()
        .chain(used)
        .map(|clip| {
            let file = crate::names::title_of_file(clip.file.as_str());
            NameChoice::new(clip.name.as_str(), format!("in {file}"))
        })
        .collect()
}

/// Every slot any body has, with the bodies that have it: an item names its slot by the word a
/// player reads, the same on every body.
fn every_slot(content: &Content) -> Vec<NameChoice> {
    let mut slots: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (id, body) in content.table::<BodyDef>().iter() {
        for slot in &body.slots {
            slots
                .entry(slot.as_str())
                .or_default()
                .push(id.name(content));
        }
    }
    let slots = slots.into_iter();
    slots
        .map(|(name, bodies)| NameChoice::new(name, format!("on {}", bodies.join(", "))))
        .collect()
}

/// The body the names of the field at `path` of a row belong to: the row itself, the one somebody
/// looks as, or the one a worn item's look at `path` is for.
fn body_of(content: &Content, (table, key): (&str, &str), path: &str) -> Option<BodyId> {
    let of_look = |look: &LookDef| look.laid(content).map(|laid| laid.body);
    match table {
        BodyDef::TABLE => content.by_path::<BodyDef>(key),
        NpcDef::TABLE => of_look(&content.by_path::<NpcDef>(key)?.get(content).look),
        ClassDef::TABLE => of_look(&content.by_path::<ClassDef>(key)?.get(content).look),
        LookRow::TABLE => of_look(&content.by_path::<LookRow>(key)?.get(content).look),
        TestCharacterDef::TABLE => {
            let character = content.by_path::<TestCharacterDef>(key)?.get(content);
            of_look(character.look(content))
        }
        ItemDef::TABLE => {
            let index = path.strip_prefix("/looks/")?.split('/').next()?;
            let index: usize = index.parse().ok()?;
            let item = content.by_path::<ItemDef>(key)?.get(content);
            match item.wear(content)? {
                Wear::Worn { looks, .. } => of_look(looks.get(index)?),
                Wear::Held { .. } | Wear::Tool { .. } => None,
            }
        }
        _ => None,
    }
}
