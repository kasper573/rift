//! What wearing an item comes to for whoever *Play* plays as.

use engine::core::content::Content;
use engine::core::script::{OwnerRow, Scripts};
use engine::systems::GameSettings;
use engine::systems::actor::ActorModel;
use engine::systems::equipment;
use engine::systems::item::{ItemDef, ItemId};
use engine::systems::messages;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::stat::{self, BoostBy, StatKind};
use engine::systems::status::effects::BoostsStat;
use strum::VariantArray;

/// The stats the item at `path` changes on `character`, from what each is without it to what it
/// is with it on: none for what isn't worn, and for what changes no stat outright.
pub(crate) fn worn_by(
    content: &Content,
    character: &TestCharacterDef,
    path: &str,
) -> Option<String> {
    let item = content.by_path::<ItemDef>(path)?;
    let (others, with) = put_on(content, character, item)?;
    let words = &messages::of(content).stat;
    let changes: Vec<String> = StatKind::VARIANTS
        .iter()
        .filter_map(|&kind| {
            let before = stat_of(content, character, &others, kind, None);
            let after = stat_of(content, character, &with, kind, None);
            let name = kind.named(words).to_lowercase();
            (before != after).then(|| format!("{name} {} → {}", rounded(before), rounded(after)))
        })
        .collect();
    (!changes.is_empty()).then(|| changes.join(" · "))
}

/// The stat `kind` of `character` without the thing a boost is of, and with it and each of
/// `boosts` alone of what it does, one after the other: `worn` is where the thing lies when it is
/// an item, which takes the place of what is worn where it goes.
pub(crate) fn boosted_on(
    content: &Content,
    character: &TestCharacterDef,
    worn: Option<&str>,
    kind: StatKind,
    boosts: &[BoostBy],
) -> Option<(f32, Vec<f32>)> {
    let wears = character.worn(content).to_vec();
    let (others, beside) = match worn {
        Some(path) => {
            let item = content.by_path::<ItemDef>(path)?;
            if item.get(content).wear(content).is_some() {
                let (others, mut with) = put_on(content, character, item)?;
                with.retain(|worn| *worn != item);
                (others, with)
            } else {
                (wears.clone(), wears)
            }
        }
        None => (wears.clone(), wears),
    };
    let before = stat_of(content, character, &others, kind, None);
    let after = boosts
        .iter()
        .map(|boost| rounded(stat_of(content, character, &beside, kind, Some(*boost))));
    Some((rounded(before), after.collect()))
}

/// What `character` wears besides `item`, and what they wear once it is on: none where it isn't
/// worn, or not by them.
fn put_on(
    content: &Content,
    character: &TestCharacterDef,
    item: ItemId,
) -> Option<(Vec<ItemId>, Vec<ItemId>)> {
    item.get(content).wear(content)?;
    let mut others = character.worn(content).to_vec();
    others.retain(|worn| *worn != item);
    let body = ActorModel::loaded(content, character.look(content).resolve(content).body)?;
    let mut with = others.clone();
    with.push(item);
    let with: Vec<ItemId> = equipment::put_on(content, body, &with)
        .slots
        .into_values()
        .collect();
    with.contains(&item).then_some((others, with))
}

/// What `character` has of a stat with `worn` on, by its class and level, by what what it wears
/// states outright and by `boost`.
fn stat_of(
    content: &Content,
    character: &TestCharacterDef,
    worn: &[ItemId],
    kind: StatKind,
    boost: Option<BoostBy>,
) -> f32 {
    let settings = content.built::<GameSettings>();
    let own = character.stats.0.get(&kind).copied();
    let base = own.unwrap_or_else(|| settings.player.stats.get(kind));
    let class = character.class(content).get(content);
    let of_level = class
        .stats_at(character.xp)
        .filter(|stat| stat.kind == kind)
        .map(|stat| BoostBy::Points(stat.value));
    let scripts = content.try_built::<Scripts>();
    let of_worn = worn.iter().flat_map(|item| {
        let may_do = scripts.map(|scripts| scripts.may_do(OwnerRow::of_row(*item)));
        let boosts = may_do.map(|may_do| {
            let boosts = may_do.reaching::<BoostsStat>();
            let of_kind = boosts.filter(|boost| boost.stat == kind);
            let by = of_kind.filter_map(|boost| {
                let by = if boost.share {
                    BoostBy::Share
                } else {
                    BoostBy::Points
                };
                boost.amount.map(by)
            });
            by.collect::<Vec<_>>()
        });
        boosts.unwrap_or_default()
    });
    stat::boosted(base, of_level.chain(of_worn).chain(boost))
}

fn rounded(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}
