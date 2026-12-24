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
    if !with.contains(&item) {
        return None;
    }
    let words = &messages::of(content).stat;
    let changes: Vec<String> = StatKind::VARIANTS
        .iter()
        .filter_map(|&kind| {
            let before = stat_of(content, character, &others, kind);
            let after = stat_of(content, character, &with, kind);
            let name = kind.named(words).to_lowercase();
            (before != after).then(|| format!("{name} {} → {}", rounded(before), rounded(after)))
        })
        .collect();
    (!changes.is_empty()).then(|| changes.join(" · "))
}

/// What `character` has of a stat with `worn` on, by its class and level and by what the scripts
/// of what it wears state outright.
fn stat_of(
    content: &Content,
    character: &TestCharacterDef,
    worn: &[ItemId],
    kind: StatKind,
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
    stat::boosted(base, of_level.chain(of_worn))
}

fn rounded(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}
