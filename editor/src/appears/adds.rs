//! What puts a thing in one more place from its own page: each writes the other thing as that
//! thing's page does.

use engine::core::content::ContentFile;
use engine::core::units::Percent;
use engine::systems::area::PropDef;
use engine::systems::class::ClassDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::{DropRow, ItemDef, ItemId};
use engine::systems::npc::{NpcDef, NpcSkill};
use engine::systems::quest::QuestDef;
use engine::systems::shop::{ShopDef, ShopWare};
use engine::systems::skill::{Rank, SkillDef, SkillId};

use super::{called, table_at};
use crate::does::quest_talk::{self, QuestTalk};
use crate::does::status_step::{GivenFor, StatusStep, StepChange};
use crate::project::{ContentEdit, Project};
use crate::rules;
use crate::views::class::tree;
use crate::views::recipe_book;

/// A way a thing is put in another from its own page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum AppearsAdd {
    /// An item falls from a creature.
    Loot,
    /// A shop sells it.
    Ware,
    /// A recipe book makes it.
    Recipe,
    /// A quest rewards it.
    Prize,
    /// A prop is harvested for it.
    Harvest,
    /// A class has a skill in its tree.
    Lesson,
    /// An item, or every item of a category, teaches it.
    Teaching,
    /// A creature knows it.
    Known,
    /// A creature's talk offers it or takes it back.
    Talk(QuestTalk),
    /// The use of a skill or an item gives a status, or takes it off.
    Status(StatusStep),
}

/// What the row that puts a thing in another holds, by what such a row can hold.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Holding {
    pub count: Option<u32>,
    /// How often, for a row that may come to nothing.
    pub chance: Option<Percent>,
    pub rank: Option<Rank>,
    /// For how long, for a row that gives a status.
    pub lasts: Option<GivenFor>,
}

/// What is done to the row that puts a thing in another.
#[derive(Clone, Copy, Debug)]
pub(crate) enum AppearsChange {
    Put(Holding),
    Set(Holding),
    TakeOut,
}

impl AppearsAdd {
    pub fn says(self) -> &'static str {
        match self {
            AppearsAdd::Loot => "from a creature…",
            AppearsAdd::Ware => "in a shop…",
            AppearsAdd::Recipe => "in a recipe book…",
            AppearsAdd::Prize => "in a quest…",
            AppearsAdd::Harvest => "from a prop…",
            AppearsAdd::Lesson => "in a class…",
            AppearsAdd::Teaching => "by an item or a category…",
            AppearsAdd::Known => "by a creature…",
            AppearsAdd::Talk(QuestTalk::Whole) => "offered and handed in, in someone's talk…",
            AppearsAdd::Talk(QuestTalk::HandIn) => "handed in only, in someone's talk…",
            AppearsAdd::Status(_) => "from a skill or an item…",
        }
    }

    /// What tells it from every other add of a page.
    pub fn id(self) -> &'static str {
        match self {
            AppearsAdd::Status(StatusStep::Gives) => "given by",
            AppearsAdd::Status(StatusStep::TakesOff) => "taken off by",
            other => other.says(),
        }
    }

    /// The kinds it picks from.
    pub fn tables(self) -> &'static [&'static str] {
        match self {
            AppearsAdd::Loot | AppearsAdd::Known | AppearsAdd::Talk(_) => &[NpcDef::TABLE],
            AppearsAdd::Ware => &[ShopDef::TABLE],
            AppearsAdd::Recipe => &[RecipeBookDef::TABLE],
            AppearsAdd::Prize => &[QuestDef::TABLE],
            AppearsAdd::Harvest => &[PropDef::TABLE],
            AppearsAdd::Lesson => &[ClassDef::TABLE],
            AppearsAdd::Teaching => &[ItemDef::TABLE, EquipmentCategoryDef::TABLE],
            AppearsAdd::Status(_) => &[SkillDef::TABLE, ItemDef::TABLE],
        }
    }

    /// The step that puts `thing` in `other`, as the history words it.
    pub fn puts(self, project: &Project, thing: &str, other: &str) -> String {
        let (thing, other) = (called(project, thing), called(project, other));
        match self {
            AppearsAdd::Loot => format!("Drop {thing} from {other}"),
            AppearsAdd::Ware => format!("Sell {thing} in {other}"),
            AppearsAdd::Recipe => format!("Add a recipe for {thing} to {other}"),
            AppearsAdd::Prize => format!("Reward {thing} in {other}"),
            AppearsAdd::Harvest => format!("Harvest {thing} from {other}"),
            AppearsAdd::Lesson => format!("Teach {thing} in {other}"),
            AppearsAdd::Teaching => format!("Teach {thing} by {other}"),
            AppearsAdd::Known => format!("Have {other} know {thing}"),
            AppearsAdd::Talk(_) => format!("Put {thing} into the talk of {other}"),
            AppearsAdd::Status(StatusStep::Gives) => format!("Have {other} give {thing}"),
            AppearsAdd::Status(StatusStep::TakesOff) => format!("Have {other} take off {thing}"),
        }
    }

    /// Why `thing` can't be put in `other`, when it can't.
    pub fn blocked(self, project: &Project, thing: &str, other: &str) -> Option<String> {
        let named = self.holding(project, thing, other).is_some();
        match self {
            AppearsAdd::Harvest => {
                let prop = project.read::<PropDef>(other).ok()?;
                (prop.harvest.is_none())
                    .then(|| "is nothing to harvest: add that on its own page first".to_owned())
            }
            AppearsAdd::Lesson if named => Some("teaches it already".to_owned()),
            AppearsAdd::Known if named => Some("knows it already".to_owned()),
            AppearsAdd::Teaching if named => Some("teaches it already".to_owned()),
            AppearsAdd::Teaching if table_at(other) == ItemDef::TABLE => {
                let item = project.read::<ItemDef>(other).ok()?;
                (item.category.equipment().is_none())
                    .then(|| "is neither worn nor held, so it teaches nothing".to_owned())
            }
            AppearsAdd::Status(StatusStep::Gives) if named => Some("gives it already".to_owned()),
            AppearsAdd::Status(StatusStep::TakesOff) if named => {
                Some("takes it off already".to_owned())
            }
            AppearsAdd::Status(_) if table_at(other) == ItemDef::TABLE => {
                let item = project.read::<ItemDef>(other).ok()?;
                if item.category.equipment().is_some() {
                    Some("is worn or held, so it is never used".to_owned())
                } else {
                    (item.uses_skill.is_some()).then(|| "uses a skill as it is used".to_owned())
                }
            }
            _ => None,
        }
    }

    /// What the last row that puts `thing` in `other` holds: none while none does.
    pub fn holding(self, project: &Project, thing: &str, other: &str) -> Option<Holding> {
        let reader = project.reader();
        let item = || reader.id_of::<ItemDef>(thing);
        let skill = || reader.id_of::<SkillDef>(thing);
        match self {
            AppearsAdd::Loot => {
                let npc = project.read::<NpcDef>(other).ok()?;
                of_drops(&npc.drops, item()?)
            }
            AppearsAdd::Prize => {
                let quest = project.read::<QuestDef>(other).ok()?;
                of_drops(&quest.reward.items, item()?)
            }
            AppearsAdd::Harvest => {
                let prop = project.read::<PropDef>(other).ok()?;
                of_drops(&prop.harvest.as_ref()?.drops, item()?)
            }
            AppearsAdd::Ware => {
                let (shop, item) = (project.read::<ShopDef>(other).ok()?, item()?);
                let ware = shop.sells.iter().rfind(|ware| ware.item == item)?;
                Some(Holding {
                    count: Some(ware.count),
                    ..Holding::default()
                })
            }
            AppearsAdd::Recipe => {
                let (book, item) = (project.read::<RecipeBookDef>(other).ok()?, item()?);
                let recipe = book
                    .recipes
                    .iter()
                    .rfind(|recipe| recipe.makes_item(item))?;
                let made = recipe.makes.iter().find(|made| made.item == item)?;
                Some(Holding {
                    count: Some(made.count),
                    chance: Some(recipe.chance),
                    ..Holding::default()
                })
            }
            AppearsAdd::Lesson => {
                let class = project.read::<ClassDef>(other).ok()?;
                class.tree.node_of(skill()?).map(|_| Holding::default())
            }
            AppearsAdd::Known => {
                let (npc, skill) = (project.read::<NpcDef>(other).ok()?, skill()?);
                let known = npc.skills.iter().find(|known| known.skill == skill)?;
                Some(Holding {
                    rank: Some(known.rank),
                    ..Holding::default()
                })
            }
            AppearsAdd::Teaching => {
                let skill = skill()?;
                let teaches = match rules::row_of(other) {
                    Some((_, word)) => rules::read::<EquipmentCategoryDef>(project, word)?
                        .own
                        .skills
                        .contains(&skill),
                    None => {
                        let item = project.read::<ItemDef>(other).ok()?;
                        item.own_skills().is_some_and(|own| own.contains(&skill))
                    }
                };
                teaches.then(Holding::default)
            }
            AppearsAdd::Talk(_) => None,
            AppearsAdd::Status(part) => {
                let lasts = part.held(project, thing, other)?;
                Some(Holding {
                    lasts: (part == StatusStep::Gives).then_some(lasts),
                    ..Holding::default()
                })
            }
        }
    }

    /// Writes into `edit` the other thing as `change` leaves the row in it that `thing` is in.
    pub fn write(
        self,
        project: &Project,
        edit: &mut ContentEdit,
        (thing, other): (&str, &str),
        change: AppearsChange,
    ) -> Result<(), String> {
        let reader = project.reader();
        let gone = || format!("{} is gone", called(project, thing));
        let item = || reader.id_of::<ItemDef>(thing).ok_or_else(gone);
        let skill = || reader.id_of::<SkillDef>(thing).ok_or_else(gone);
        match self {
            AppearsAdd::Loot => {
                let item = item()?;
                rewritten(project, edit, other, |npc: &mut NpcDef| {
                    change_drops(&mut npc.drops, item, change);
                    Ok(())
                })
            }
            AppearsAdd::Prize => {
                let item = item()?;
                rewritten(project, edit, other, |quest: &mut QuestDef| {
                    change_drops(&mut quest.reward.items, item, change);
                    Ok(())
                })
            }
            AppearsAdd::Harvest => {
                let item = item()?;
                rewritten(project, edit, other, |prop: &mut PropDef| {
                    let harvest = prop.harvest.as_mut().ok_or("it is nothing to harvest")?;
                    change_drops(&mut harvest.drops, item, change);
                    Ok(())
                })
            }
            AppearsAdd::Ware => {
                let item = item()?;
                rewritten(project, edit, other, |shop: &mut ShopDef| {
                    let at = shop.sells.iter().rposition(|ware| ware.item == item);
                    match (change, at) {
                        (AppearsChange::Put(holding), _) => shop.sells.push(ShopWare {
                            item,
                            count: holding.count.unwrap_or(1),
                            price: Vec::new(),
                            stock: None,
                            restock: None,
                            requires: None,
                        }),
                        (AppearsChange::Set(holding), Some(at)) => {
                            shop.sells[at].count = holding.count.unwrap_or(1);
                        }
                        (AppearsChange::TakeOut, Some(at)) => {
                            shop.sells.remove(at);
                        }
                        _ => {}
                    }
                    Ok(())
                })
            }
            AppearsAdd::Recipe => {
                let item = item()?;
                rewritten(project, edit, other, |book: &mut RecipeBookDef| {
                    let at = book.recipes.iter().rposition(|made| made.makes_item(item));
                    let at = at.ok_or("a recipe is made of something")?;
                    match change {
                        AppearsChange::TakeOut => {
                            book.recipes.remove(at);
                        }
                        AppearsChange::Put(holding) | AppearsChange::Set(holding) => {
                            let recipe = &mut book.recipes[at];
                            recipe.chance = holding.chance.unwrap_or(Percent::WHOLE);
                            let made = recipe.makes.iter_mut().find(|made| made.item == item);
                            if let Some(made) = made {
                                made.count = holding.count.unwrap_or(1);
                            }
                        }
                    }
                    Ok(())
                })
            }
            AppearsAdd::Lesson => {
                let skill = skill()?;
                rewritten(project, edit, other, |class: &mut ClassDef| {
                    match (
                        change,
                        class.tree.0.iter().position(|node| node.skill == skill),
                    ) {
                        (AppearsChange::Put(_), None) => {
                            tree::add_node(&mut class.tree, skill, thing);
                        }
                        (AppearsChange::TakeOut, Some(node)) => {
                            tree::remove_node(&mut class.tree, node);
                        }
                        _ => {}
                    }
                    Ok(())
                })
            }
            AppearsAdd::Known => {
                let skill = skill()?;
                rewritten(project, edit, other, |npc: &mut NpcDef| {
                    npc.skills.retain(|known| {
                        known.skill != skill || !matches!(change, AppearsChange::TakeOut)
                    });
                    let rank = match change {
                        AppearsChange::TakeOut => return Ok(()),
                        AppearsChange::Put(holding) | AppearsChange::Set(holding) => {
                            holding.rank.unwrap_or_else(Rank::first)
                        }
                    };
                    match npc.skills.iter_mut().find(|known| known.skill == skill) {
                        Some(known) => known.rank = rank,
                        None => npc.skills.push(NpcSkill {
                            skill,
                            rank,
                            when: None,
                        }),
                    }
                    Ok(())
                })
            }
            AppearsAdd::Teaching => teach(project, edit, other, skill()?, change),
            AppearsAdd::Talk(part) => match change {
                AppearsChange::Put(_) => quest_talk::write(project, edit, (thing, other), part),
                _ => Err("a talk is changed on its own page".to_owned()),
            },
            AppearsAdd::Status(part) => {
                let change = match change {
                    AppearsChange::TakeOut => StepChange::TakeOut,
                    AppearsChange::Put(holding) | AppearsChange::Set(holding) => {
                        StepChange::Put(match holding.lasts {
                            Some(GivenFor::For(seconds)) => Some(seconds),
                            _ => None,
                        })
                    }
                };
                part.write(project, edit, (thing, other), change)
            }
        }
    }
}

/// Writes into `edit` the row `add` puts `thing` in out of `from` and into `to`.
pub(crate) fn write_move(
    project: &Project,
    edit: &mut ContentEdit,
    (add, thing): (AppearsAdd, &str),
    (from, to): (&str, &str),
) -> Result<(), String> {
    if add == AppearsAdd::Recipe {
        let item = project.reader().id_of::<ItemDef>(thing);
        let book = project.read::<RecipeBookDef>(from).ok();
        let recipe = book.zip(item).and_then(|(book, item)| {
            let recipes = book.recipes.iter();
            recipes
                .rev()
                .find(|recipe| recipe.makes_item(item))
                .cloned()
        });
        let recipe = recipe.ok_or("the recipe is gone")?;
        rewritten(project, edit, to, |book: &mut RecipeBookDef| {
            recipe_book::take_in(book, recipe);
            Ok(())
        })?;
    } else {
        let holding = add.holding(project, thing, from).unwrap_or_default();
        add.write(project, edit, (thing, to), AppearsChange::Put(holding))?;
    }
    add.write(project, edit, (thing, from), AppearsChange::TakeOut)
}

/// Writes into `edit` a recipe of the book at `book` that makes `thing` from the item at `from`.
pub(crate) fn write_recipe(
    project: &Project,
    edit: &mut ContentEdit,
    (thing, book): (&str, &str),
    from: &str,
) -> Result<(), String> {
    let reader = project.reader();
    let id = |path: &str| {
        reader
            .id_of::<ItemDef>(path)
            .ok_or_else(|| format!("{} is gone", called(project, path)))
    };
    let (made, taken) = (id(thing)?, id(from)?);
    rewritten(project, edit, book, |book: &mut RecipeBookDef| {
        recipe_book::push_recipe(book, thing, made, taken);
        Ok(())
    })
}

fn teach(
    project: &Project,
    edit: &mut ContentEdit,
    other: &str,
    skill: SkillId,
    change: AppearsChange,
) -> Result<(), String> {
    let changed = |mut skills: Vec<SkillId>| {
        skills.retain(|known| *known != skill);
        if !matches!(change, AppearsChange::TakeOut) {
            skills.push(skill);
        }
        skills
    };
    if let Some((_, word)) = rules::row_of(other) {
        let row = rules::read::<EquipmentCategoryDef>(project, word);
        let mut category = row.ok_or("the rules don't read")?.own;
        category.skills = changed(category.skills);
        return rules::state(edit, project, word, &category);
    }
    rewritten(project, edit, other, |item: &mut ItemDef| {
        let category = item.category.equipment();
        let category = category
            .and_then(|category| project.reader().path_of(category).map(str::to_owned))
            .and_then(|word| rules::read::<EquipmentCategoryDef>(project, &word))
            .map(|row| row.own.skills)
            .unwrap_or_default();
        // An item that states skills no longer has its category's, so it states those as well.
        let own = item.own_skills().map(<[SkillId]>::to_vec);
        let taught = changed(own.unwrap_or_else(|| category.clone()));
        item.teach((taught != category).then_some(taught));
        Ok(())
    })
}

fn of_drops(rows: &[DropRow], item: ItemId) -> Option<Holding> {
    let row = rows.iter().rfind(|row| row.item == item)?;
    Some(Holding {
        count: Some(row.count),
        chance: Some(row.chance.unwrap_or(Percent::WHOLE)),
        ..Holding::default()
    })
}

fn change_drops(rows: &mut Vec<DropRow>, item: ItemId, change: AppearsChange) {
    let row = |holding: Holding| DropRow {
        item,
        count: holding.count.unwrap_or(1),
        chance: holding.chance.filter(|chance| !chance.is_whole()),
    };
    let at = rows.iter().rposition(|row| row.item == item);
    match (change, at) {
        (AppearsChange::Put(holding), _) => rows.push(row(holding)),
        (AppearsChange::Set(holding), Some(at)) => rows[at] = row(holding),
        (AppearsChange::TakeOut, Some(at)) => {
            rows.remove(at);
        }
        _ => {}
    }
}

/// Writes into `edit` the thing at `path` as `change` leaves it.
fn rewritten<Row: ContentFile + Clone>(
    project: &Project,
    edit: &mut ContentEdit,
    path: &str,
    change: impl FnOnce(&mut Row) -> Result<(), String>,
) -> Result<(), String> {
    let row = project
        .read::<Row>(path)
        .map_err(|_| format!("{} doesn't read", called(project, path)))?;
    let mut row = (*row).clone();
    change(&mut row)?;
    edit.write_content(project, path, &row).map(|_| ())
}
