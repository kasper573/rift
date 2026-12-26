//! Where a thing appears: what gives, sells, teaches, places or names it, by the headings of its
//! kind. It is worked out from the places that name it and from what things may do, never from a
//! list of its own.

mod adds;
mod worn;

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use engine::core::audio::playback::SfxDef;
use engine::core::content::based::Layer;
use engine::core::content::{
    Content, ContentFile, ContentId, RULES_FILE, SETTINGS_FILE, fields_file, table_of,
};
use engine::core::script::{ReachDef, RoutineDef};
use engine::core::units::Percent;
use engine::core::vfx::VfxDef;
use engine::field;
use engine::systems::actor::body::BodyDef;
use engine::systems::area::material::MaterialDef;
use engine::systems::area::{
    AreaDef, AreaModule, GroupDef, Life, LifeGround, LifeKind, PropDef, TerrainDef, WeatherDef,
};
use engine::systems::build::building::BuildingDef;
use engine::systems::build::{FloorDef, WallDef};
use engine::systems::class::ClassDef;
use engine::systems::crafting::{Crafts, RecipeBookDef};
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::effects::{Drops, Gives};
use engine::systems::item::{DropRow, ItemDef, ItemId, ItemStack};
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::{NpcDef, NpcSkill};
use engine::systems::quest::{Accepts, Objective, Offers, QuestDef, TurnsIn};
use engine::systems::registry;
use engine::systems::shop::{OpensShop, ShopDef};
use engine::systems::skill::SkillDef;
use engine::systems::status::effects::{Applies, Cleanses, Wards};
use engine::systems::status::{StatusEffectDef, StatusEffectId, StatusFilter};
use engine::systems::way::WayDef;
use ui::words;

pub(crate) use self::adds::{AppearsAdd, AppearsChange, Holding, write_move, write_recipe};
pub(crate) use self::worn::{boosted_on, worn_by};
use crate::does::quest_talk::QuestTalk;
use crate::does::row;
use crate::does::status_step::StatusStep;
use crate::forms::{name_in, name_of_thing};
use crate::landing::PagePlace;
use crate::names::title_of_file;
use crate::project::Project;
use crate::project::files::content_holding;
use crate::project::scene_kept_in;
use crate::reaches;
use crate::rules;
use crate::scene_graph;
use crate::usages::ContentUsage;
use crate::views::area::nodes;

/// The things a thing appears in under one heading, and what puts it in one more.
#[derive(Clone, Debug)]
pub(crate) struct AppearsGroup {
    pub title: &'static str,
    /// What the group says while nothing stands in it.
    pub none: &'static str,
    pub places: Vec<Appearance>,
    pub adds: Vec<AppearsAdd>,
    /// Whether each is known by its picture before its name.
    pub pictures: bool,
}

/// One thing another appears in.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Appearance {
    /// The thing, or the settings' file.
    pub path: String,
    pub name: String,
    /// How it appears there.
    pub note: String,
    /// The place in it its name opens: its page as a whole without one.
    pub place: Option<PagePlace>,
    /// What puts it there from its own page, for one of the rows that does.
    pub by: Option<AppearsAdd>,
    /// What of the note is said by neither how many there are of it nor how often.
    pub rest: Option<String>,
    /// Which of the things based on it have it too, and which don't.
    pub based: Option<String>,
}

/// The headings of the thing at `path` with what stands under each: none for a kind that says
/// nowhere it appears, and for what every thing of a kind starts from.
pub(crate) fn of(project: &Project, path: &str) -> Option<Vec<AppearsGroup>> {
    if registry().default_of(path).is_some() {
        return None;
    }
    let naming = Naming::of(project, path);
    let groups = match table_of(path)? {
        ItemDef::TABLE => item(&naming)?,
        SkillDef::TABLE => skill(&naming)?,
        StatusEffectDef::TABLE => status(&naming),
        ShopDef::TABLE => vec![
            naming.opened_by::<OpensShop, ShopDef>("Nobody opens it yet", |OpensShop(shop)| *shop),
        ],
        RecipeBookDef::TABLE => recipe_book(&naming),
        QuestDef::TABLE => quest(&naming),
        NpcDef::TABLE => creature(&naming)?,
        TerrainDef::TABLE => vec![
            naming.laid_in("Painted in", "Painted nowhere yet"),
            naming.lives_on("Nothing lives on it alone"),
            naming.told(
                "Laid by",
                "No way or floor lays it",
                &[WayDef::TABLE, FloorDef::TABLE],
            ),
        ],
        LiquidDef::TABLE => vec![
            naming.laid_in("Lies in", "Lies nowhere yet"),
            naming.told(
                "Frozen from",
                "No liquid freezes into it",
                &[LiquidDef::TABLE],
            ),
            naming.lives_on("Nothing lives on it alone"),
        ],
        PropDef::TABLE => vec![
            naming.told("Stands in", "Stands nowhere yet", &[AreaDef::TABLE]),
            naming.told("Grows on", "No terrain grows it", &[TerrainDef::TABLE]),
            naming.told("In saved groups", "In no saved group", &[GroupDef::TABLE]),
            naming.told(
                "The look of",
                "No item looks like it",
                &[ItemDef::TABLE, EquipmentCategoryDef::TABLE],
            ),
            naming.told(
                "Built with",
                "Nothing is built with it",
                &[
                    BuildingDef::TABLE,
                    WallDef::TABLE,
                    FloorDef::TABLE,
                    WayDef::TABLE,
                ],
            ),
        ],
        MaterialDef::TABLE => vec![
            AppearsGroup {
                pictures: true,
                ..naming.told("On props", "No prop wears it", &[PropDef::TABLE])
            },
            AppearsGroup {
                pictures: true,
                ..naming.told(
                    "Built of it",
                    "Nothing is built of it",
                    &[
                        WallDef::TABLE,
                        FloorDef::TABLE,
                        WayDef::TABLE,
                        BuildingDef::TABLE,
                    ],
                )
            },
        ],
        GroupDef::TABLE => vec![naming.told(
            "Copies of it",
            "No copy stands anywhere yet",
            &[AreaDef::TABLE, GroupDef::TABLE],
        )],
        WeatherDef::TABLE => {
            vec![naming.laid_in("The weather of", "The weather of no area yet")]
        }
        VfxDef::TABLE | SfxDef::TABLE => naming.by_kind(),
        _ => return None,
    };
    Some(groups)
}

/// The areas that name the thing at `path` as the game reads each, in the order of their paths,
/// with where: in its own file, in that of one it is based on, or in what every area starts with.
/// A scene names a ground only as where something lives, which lays none of it.
pub(crate) fn areas_naming<'p>(
    project: &'p Project,
    path: &str,
) -> Vec<(String, Vec<&'p ContentUsage>)> {
    let mut usages = project.places_naming(path);
    usages.retain(|usage| {
        let thing = content_holding(&usage.file).unwrap_or(&usage.file);
        table_of(thing) == Some(AreaDef::TABLE) && scene_kept_in(&usage.file).is_none()
    });
    let mut areas = project.names_of(AreaDef::TABLE);
    areas.sort();
    areas
        .into_iter()
        .filter_map(|area| {
            let laid = project.laid_json(&area)?;
            let names = |usage: &&ContentUsage| usage.named_in(&laid).as_deref() == Some(path);
            let named: Vec<_> = usages.iter().copied().filter(names).collect();
            (!named.is_empty()).then_some((area, named))
        })
        .collect()
}

/// The places that name a thing, by the thing each is in.
struct Naming<'p> {
    project: &'p Project,
    path: &'p str,
    /// The game as it loaded last, which tells what its steps do.
    content: Option<&'p Content>,
    namers: Vec<Namer>,
}

/// Something that names the thing, in its own file or by what it is laid over.
struct Namer {
    path: String,
    /// Where its own files name it: nowhere where only what it is laid over does.
    places: Vec<PagePlace>,
}

impl Namer {
    fn table(&self) -> &str {
        table_at(&self.path)
    }
}

/// The table of the thing at `path`, a file or a row of the rules.
pub(crate) fn table_at(path: &str) -> &str {
    match rules::row_of(path) {
        Some((table, _)) => table,
        None => table_of(path).unwrap_or_default(),
    }
}

impl<'p> Naming<'p> {
    fn of(project: &'p Project, path: &'p str) -> Naming<'p> {
        let mut namers: Vec<Namer> = Vec::new();
        let mut name = |path: String, place: Option<PagePlace>| match namers
            .iter_mut()
            .find(|namer| namer.path == path)
        {
            Some(namer) => namer.places.extend(place),
            None => namers.push(Namer {
                path,
                places: place.into_iter().collect(),
            }),
        };
        let reader = project.reader();
        for usage in project.places_naming(path) {
            let place = PagePlace {
                file: usage.file.clone(),
                pointer: usage.pointer.clone(),
            };
            if let Some(table) = registry().default_of(&usage.file) {
                for thing in project.names_of(table) {
                    name(thing, None);
                }
            } else if usage.file == RULES_FILE {
                if let Some((row, _)) = rules::split(project, &usage.pointer) {
                    name(row, Some(place));
                }
            } else {
                let thing = content_holding(&usage.file).unwrap_or(&usage.file);
                name(thing.to_owned(), Some(place));
                let files = table_of(thing).and_then(|table| reader.scope().files_named(table));
                for based in files.iter().flat_map(|files| files.based_on(thing)) {
                    name(based.to_owned(), None);
                }
            }
        }
        namers.sort_by(|a, b| a.path.cmp(&b.path));
        Naming {
            project,
            path,
            content: project.content.as_ref(),
            namers,
        }
    }

    /// What of `Row` names it, as each reads now.
    fn read<Row: ContentFile>(&self) -> impl Iterator<Item = (&Namer, Arc<Row>)> {
        self.namers
            .iter()
            .filter(|namer| namer.table() == Row::TABLE)
            .filter_map(|namer| Some((namer, self.project.read::<Row>(&namer.path).ok()?)))
    }

    /// What of `tables` names it, each told by how often it does.
    fn told(
        &self,
        title: &'static str,
        none: &'static str,
        tables: &[&'static str],
    ) -> AppearsGroup {
        let named = self
            .namers
            .iter()
            .filter(|namer| tables.contains(&namer.table()) && !namer.places.is_empty());
        group(
            title,
            none,
            named.map(|namer| self.counted(namer)).collect(),
        )
    }

    /// The areas whose ground holds it.
    fn laid_in(&self, title: &'static str, none: &'static str) -> AppearsGroup {
        let areas = areas_naming(self.project, self.path).into_iter();
        let laid = areas.map(|(area, usages)| {
            let own = fields_file(&area);
            let stated = usages.into_iter().find(|usage| usage.file == own);
            let place = stated.map(|usage| PagePlace {
                file: usage.file.clone(),
                pointer: usage.pointer.clone(),
            });
            self.appears(&area, place.as_ref(), String::new())
        });
        group(title, none, laid.collect())
    }

    fn counted(&self, namer: &Namer) -> Appearance {
        let note = match (namer.places.len(), table_at(&namer.path)) {
            (count, AreaDef::TABLE | GroupDef::TABLE) if count > 1 => format!("× {count}"),
            _ => String::new(),
        };
        self.appears(&namer.path, namer.places.first(), note)
    }

    fn appears(&self, path: &str, place: Option<&PagePlace>, note: String) -> Appearance {
        Appearance {
            name: called(self.project, path),
            note,
            place: place.cloned(),
            path: path.to_owned(),
            by: None,
            rest: None,
            based: None,
        }
    }

    /// The thing at `path` as the row there that `add` puts it in says it: how many and how often,
    /// and the `rest` of it.
    fn put_by(
        &self,
        add: AppearsAdd,
        path: &str,
        (held, rest): (Option<String>, Option<String>),
    ) -> Appearance {
        Appearance {
            by: Some(add),
            rest: rest.clone(),
            ..self.appears(path, None, joined([held, rest]))
        }
    }

    /// Every kind of thing that names it, each under a heading of its own, and what uses a
    /// routine that does in the routine's place.
    fn by_kind(&self) -> Vec<AppearsGroup> {
        let mut places: Vec<Appearance> = Vec::new();
        for namer in self.namers.iter().filter(|namer| !namer.places.is_empty()) {
            if namer.table() != RoutineDef::TABLE {
                places.push(self.counted(namer));
                continue;
            }
            for user in users(self.project, &namer.path) {
                if !places.iter().any(|known| known.path == user) {
                    places.push(self.appears(&user, None, "by its routine".to_owned()));
                }
            }
        }
        let mut groups: Vec<AppearsGroup> = Vec::new();
        for (title, tables) in KINDS {
            let (of, others): (Vec<_>, Vec<_>) = places
                .into_iter()
                .partition(|place| tables.contains(&table_at(&place.path)));
            places = others;
            if !of.is_empty() {
                groups.push(group(title, "", of));
            }
        }
        if !places.is_empty() {
            groups.push(group("Elsewhere", "", places));
        }
        if groups.is_empty() {
            groups.push(group("Anywhere", "Nothing plays it yet", Vec::new()));
        }
        groups
    }

    /// The creatures and the harvests that live on it, by the lives of each area that name it as
    /// their ground.
    fn lives_on(&self, none: &'static str) -> AppearsGroup {
        let mut places: Vec<Appearance> = Vec::new();
        for (area, place, module) in self.modules() {
            let AreaModule::Life(life) = &module else {
                continue;
            };
            for lives in self.living(life) {
                let known = places.iter().any(|known| known.path == lives);
                if !known {
                    let within = format!("in {}", called(self.project, area));
                    places.push(Appearance {
                        place: Some(place.clone()),
                        ..self.appears(&lives, None, within)
                    });
                }
            }
        }
        group("Lives on it", none, places)
    }

    fn living(&self, life: &Life) -> Vec<String> {
        let reader = self.project.reader();
        let on_it = life.lives_on.iter().any(|ground| {
            let ground = match ground {
                LifeGround::Terrain(terrain) => reader.path_of(*terrain),
                LifeGround::Liquid(liquid) => reader.path_of(*liquid),
            };
            ground == Some(self.path)
        });
        if !on_it {
            return Vec::new();
        }
        life.shares()
            .filter_map(|(_, share)| match share.what {
                LifeKind::Npc(npc) => reader.path_of(npc),
                LifeKind::Prop(prop) => reader.path_of(prop),
            })
            .map(str::to_owned)
            .collect()
    }

    /// The modules of the scenes that name it, with the area or the saved group each is of and
    /// where it stands in that.
    fn modules(&self) -> Vec<(&str, PagePlace, AreaModule)> {
        let mut found: Vec<(&str, PagePlace, AreaModule)> = Vec::new();
        for namer in &self.namers {
            let Some(bundle) = namer
                .places
                .iter()
                .find_map(|place| scene_kept_in(&place.file))
                .and_then(|bundle| nodes::bundle_in(self.project, bundle))
            else {
                continue;
            };
            let mut seen = BTreeSet::new();
            for place in &namer.places {
                let node = scene_graph::node_pointer(&place.pointer);
                if let Some(module) = nodes::module(bundle.nodes(), &node)
                    && seen.insert(node.clone())
                {
                    found.push((&namer.path, place.clone(), module.clone()));
                }
            }
        }
        found
    }

    /// Whoever may do to it what `does` looks for in what its steps reach.
    fn doers<R: ReachDef + Clone>(&self, does: impl Fn(&R) -> Option<String>) -> Vec<Appearance> {
        let Some(content) = self.content else {
            return Vec::new();
        };
        let mut places: Vec<Appearance> = Vec::new();
        for (_, doer, said) in reaches::who_does::<R, _>(content, does) {
            let thing = content_holding(&doer.place.file).unwrap_or(&doer.place.file);
            let known = self.appears(thing, Some(&doer.place), said);
            let appearance = match doer.object {
                Some(object) => {
                    let within = format!("in {}", known.name);
                    Appearance {
                        name: object,
                        note: match known.note.as_str() {
                            "" => within,
                            said => format!("{within} · {said}"),
                        },
                        ..known
                    }
                }
                None => Appearance {
                    place: None,
                    ..known
                },
            };
            if !places.contains(&appearance) {
                places.push(appearance);
            }
        }
        places
    }

    /// `doers`, each once, with whoever's file names it right in `within`, the word of a step or
    /// what that holds. The game reads a thing that still lacks something as it last was whole,
    /// so what such a thing does is told by its file.
    fn as_written(&self, doers: Vec<Appearance>, within: &str) -> Vec<Appearance> {
        let gaps = self.content.iter().flat_map(|content| content.gaps());
        let unfinished: HashSet<&str> = gaps.filter_map(|gap| content_holding(&gap.file)).collect();
        let lacks = |path: &str| unfinished.contains(path);
        let within = format!("/{within}");
        let written = (self.namers.iter())
            .filter(|namer| lacks(&namer.path))
            .filter(|namer| {
                let mut places = namer.places.iter();
                places.any(|place| {
                    let held_in = place.pointer.rsplit_once('/');
                    held_in.is_some_and(|(held_in, _)| held_in.ends_with(&within))
                })
            })
            .map(|namer| self.appears(&namer.path, None, String::new()));
        let mut found: Vec<Appearance> = Vec::new();
        for doer in (doers.into_iter().filter(|doer| !lacks(&doer.path))).chain(written) {
            if !found.contains(&doer) {
                found.push(doer);
            }
        }
        found
    }

    fn opened_by<R: ReachDef + Clone, Row: ContentFile>(
        &self,
        none: &'static str,
        of: impl Fn(&R) -> ContentId<Row>,
    ) -> AppearsGroup {
        let id = self
            .content
            .and_then(|content| content.by_path::<Row>(self.path));
        let opens = |reach: &R| (Some(of(reach)) == id).then(String::new);
        group("Opened by", none, self.doers(opens))
    }

    /// `based` split into who has the thing at `path`'s list at `pointer` with it, and who has a
    /// list of its own without it.
    fn based_said(
        &self,
        path: &str,
        pointer: &str,
        what: &str,
        has: impl Fn(&str) -> bool,
    ) -> Option<String> {
        let reader = self.project.reader();
        let files = reader.scope().files_named(table_of(path)?)?;
        let (mut also, mut without) = (Vec::new(), Vec::new());
        for based in files.based_on(path) {
            let own = reader
                .laid(based)
                .is_some_and(|laid| laid.from.of(pointer) == Layer::Own);
            match (own, has(based)) {
                (false, true) => also.push(called(self.project, based)),
                (true, false) => without.push(called(self.project, based)),
                _ => {}
            }
        }
        also.sort();
        without.sort();
        let base = called(self.project, path);
        let said: Vec<String> = [
            (!also.is_empty()).then(|| {
                let has = if also.len() == 1 { "has" } else { "have" };
                format!(
                    "also by {}, which {has} {base}'s {what}",
                    words::join_and(&also)
                )
            }),
            (!without.is_empty()).then(|| {
                let own = match without.len() {
                    1 => format!("which has a {what} of its own"),
                    _ => format!("which have {what}s of their own"),
                };
                format!("not by {}, {own}", words::join_or(&without))
            }),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!said.is_empty()).then(|| said.join(" · "))
    }

    /// Whether the thing at `path` has its own list at `pointer`, or stands on nothing whose list
    /// it could have.
    fn has_its_own(&self, path: &str, pointer: &str) -> bool {
        let reader = self.project.reader();
        reader
            .laid(path)
            .is_none_or(|laid| laid.from.of(pointer) != Layer::Base)
    }
}

/// The headings what plays an effect or a sound is listed under, by its kinds.
const KINDS: [(&str, &[&str]); 9] = [
    ("Skills", &[SkillDef::TABLE]),
    ("Items", &[ItemDef::TABLE, "sounds", "rarities"]),
    ("Statuses", &[StatusEffectDef::TABLE]),
    ("Creatures", &[NpcDef::TABLE]),
    ("Props", &[PropDef::TABLE]),
    ("Bodies", &[BodyDef::TABLE]),
    (
        "The world",
        &["area", "group", "weather", "terrain", "liquid", "material"],
    ),
    ("Buildings", &["building", "wall", "floor", "way"]),
    ("Interface", &["settings", "messages"]),
];

fn item(naming: &Naming) -> Option<Vec<AppearsGroup>> {
    let project = naming.project;
    let id = project.reader().id_of::<ItemDef>(naming.path)?;
    let of_item = |rows: &[DropRow]| -> Vec<DropRow> {
        rows.iter().filter(|row| row.item == id).copied().collect()
    };
    let loot = |npc: &NpcDef| of_item(&npc.drops);
    let mut dropped = Vec::new();
    let mut held = Vec::new();
    for (namer, npc) in naming.read::<NpcDef>() {
        if naming.has_its_own(&namer.path, field!(NpcDef, drops)) {
            for row in loot(&npc) {
                let has = |path: &str| {
                    let npc = project.read::<NpcDef>(path);
                    npc.is_ok_and(|npc| !loot(&npc).is_empty())
                };
                dropped.push(Appearance {
                    based: naming.based_said(&namer.path, field!(NpcDef, drops), "list", has),
                    ..naming.put_by(AppearsAdd::Loot, &namer.path, (drop_said(&row), None))
                });
            }
        }
        if npc.held.contains(&id) {
            held.push(naming.appears(&namer.path, None, String::new()));
        }
    }
    let mut won = Vec::new();
    for (namer, quest) in naming.read::<QuestDef>() {
        for drop in quest.drops().filter(|drop| drop.item == id) {
            if let Some(from) = project.reader().path_of(drop.from) {
                let chance = chance_said(Some(drop.chance)).unwrap_or_default();
                let on = format!("{chance} while on {}", called(project, &namer.path));
                dropped.push(naming.appears(from, None, on.trim().to_owned()));
            }
        }
        for row in of_item(&quest.reward.items) {
            won.push(naming.put_by(AppearsAdd::Prize, &namer.path, (drop_said(&row), None)));
        }
        let choices = &quest.pick_one;
        for stack in choices.iter().filter(|stack| stack.item == id) {
            let one_of = format!("one of {} to choose from", choices.len());
            let said = joined([count_said(stack.count), Some(one_of)]);
            won.push(naming.appears(&namer.path, None, said));
        }
    }
    let sold = naming.read::<ShopDef>().flat_map(|(namer, shop)| {
        let wares: Vec<_> = shop
            .sells
            .iter()
            .filter(|ware| ware.item == id)
            .map(|ware| {
                let price = match ware.price.as_slice() {
                    [] => "for nothing".to_owned(),
                    price => format!("for {}", stacks_said(project, price)),
                };
                (count_said(ware.count), Some(price))
            })
            .collect();
        let sold = wares.into_iter();
        sold.map(|said| naming.put_by(AppearsAdd::Ware, &namer.path, said))
            .collect::<Vec<_>>()
    });
    let made = naming.read::<RecipeBookDef>().flat_map(|(namer, book)| {
        let recipes: Vec<_> = book
            .recipes
            .iter()
            .filter(|recipe| recipe.makes_item(id))
            .map(|recipe| {
                (
                    None,
                    Some(format!("from {}", stacks_said(project, &recipe.from))),
                )
            })
            .collect();
        let made = recipes.into_iter();
        made.map(|said| naming.put_by(AppearsAdd::Recipe, &namer.path, said))
            .collect::<Vec<_>>()
    });
    let harvested = naming.read::<PropDef>().flat_map(|(namer, prop)| {
        let drops = prop.harvest.as_ref().map(|harvest| of_item(&harvest.drops));
        let drops = drops.into_iter().flatten();
        drops
            .map(|row| naming.put_by(AppearsAdd::Harvest, &namer.path, (drop_said(&row), None)))
            .collect::<Vec<_>>()
    });
    let (sold, made, harvested) = (sold.collect(), made.collect(), harvested.collect());
    let loaded = naming
        .content
        .and_then(|content| content.by_path::<ItemDef>(naming.path));
    let is_it = |item: ItemId| (Some(item) == loaded).then(|| "by its behaviour".to_owned());
    dropped.extend(naming.doers(|Drops(item): &Drops| is_it(*item)));
    let given = naming.doers(|Gives(item): &Gives| is_it(*item));
    let mut groups = vec![
        group("Held by", "Held by nobody yet", held),
        group("Dropped by", "Dropped by nobody yet", dropped).adding(AppearsAdd::Loot),
        group("Sold by", "Sold by nobody yet", sold).adding(AppearsAdd::Ware),
        group("Made in", "Made in nothing yet", made).adding(AppearsAdd::Recipe),
        group("Won in", "Won in nothing yet", won).adding(AppearsAdd::Prize),
        group("Harvested from", "Harvested from nothing yet", harvested)
            .adding(AppearsAdd::Harvest),
    ];
    if !given.is_empty() {
        groups.push(group("Given by", "", given));
    }
    Some(groups)
}

fn skill(naming: &Naming) -> Option<Vec<AppearsGroup>> {
    let project = naming.project;
    let reader = project.reader();
    let id = reader.id_of::<SkillDef>(naming.path)?;
    let mut taught = Vec::new();
    for (namer, class) in naming.read::<ClassDef>() {
        let Some(node) = class.tree.node_of(id) else {
            continue;
        };
        let after = node.after.iter().filter_map(|first| {
            let name = called(project, reader.path_of(first.skill)?);
            Some(match first.rank.0 {
                0 | 1 => name,
                rank => format!("{name} {rank}"),
            })
        });
        let after: Vec<String> = after.collect();
        let after = (!after.is_empty()).then(|| format!("after {}", words::join_and(&after)));
        let level = node.level.map(|level| format!("from level {level}"));
        let needs = Some(joined([after, level])).filter(|needs| !needs.is_empty());
        taught.push(naming.put_by(AppearsAdd::Lesson, &namer.path, (None, needs)));
    }
    let worn = || "while it is equipped".to_owned();
    let (mut used, mut items) = (Vec::new(), Vec::new());
    for (namer, item) in naming.read::<ItemDef>() {
        if item.own_skills().is_some_and(|skills| skills.contains(&id)) {
            taught.push(naming.put_by(AppearsAdd::Teaching, &namer.path, (None, Some(worn()))));
        }
        if item.uses_skill == Some(id) {
            items.push(naming.appears(&namer.path, None, String::new()));
        }
    }
    for namer in &naming.namers {
        let Some((EquipmentCategoryDef::TABLE, word)) = rules::row_of(&namer.path) else {
            continue;
        };
        let category = rules::read::<EquipmentCategoryDef>(project, word);
        if category.is_some_and(|category| category.own.skills.contains(&id)) {
            let every = "every item of it that names no skills of its own".to_owned();
            taught.push(naming.put_by(AppearsAdd::Teaching, &namer.path, (None, Some(every))));
        }
    }
    for (namer, npc) in naming.read::<NpcDef>() {
        let marked = |known: &&NpcSkill| {
            let skill = reader.path_of(known.skill);
            skill
                .and_then(|skill| project.read::<SkillDef>(skill).ok())
                .is_some_and(|skill| skill.basic_attack)
        };
        let attack = npc.skills.iter().find(marked);
        let attack = attack.is_some_and(|attack| attack.skill == id);
        let known = npc.skills.iter().find(|known| known.skill == id);
        if let Some(known) = known {
            let rank = Some(format!("at rank {}", known.rank.0));
            let attack = attack.then(|| "its attack".to_owned());
            used.push(naming.put_by(AppearsAdd::Known, &namer.path, (rank, attack)));
        }
    }
    Some(vec![
        group("Taught by", "Taught by nothing yet", taught)
            .adding(AppearsAdd::Lesson)
            .adding(AppearsAdd::Teaching),
        group("Used by", "No creature yet", used).adding(AppearsAdd::Known),
        group("Items that use it", "No item uses it yet", items),
    ])
}

fn status(naming: &Naming) -> Vec<AppearsGroup> {
    let content = naming.content;
    let id = content.and_then(|content| content.by_path::<StatusEffectDef>(naming.path));
    let meant = |filter: &StatusFilter| {
        let (content, id) = content.zip(id)?;
        filter
            .passes(content, id)
            .then(|| by_which(content, filter, id))
    };
    let mut given =
        naming.doers(|Applies(status): &Applies| (Some(*status) == id).then(String::new));
    let in_reader = naming
        .project
        .reader()
        .id_of::<StatusEffectDef>(naming.path);
    for (namer, liquid) in naming.read::<LiquidDef>() {
        let gives = liquid.gives.iter();
        for immersion in gives.filter(|immersion| Some(immersion.status) == in_reader) {
            let said = match immersion.deeper_than.0 {
                0.0 => "to whoever stands in it".to_owned(),
                depth => format!("to whoever stands deeper than {depth} m in it"),
            };
            given.push(naming.appears(&namer.path, None, said));
        }
    }
    let given = naming.as_written(given, &StatusStep::Gives.names_within());
    let mut taken = naming.doers(|Cleanses(filter): &Cleanses| meant(filter));
    for written in naming.as_written(Vec::new(), &StatusStep::TakesOff.names_within()) {
        if !taken.iter().any(|known| known.path == written.path) {
            taken.push(written);
        }
    }
    let used = |part: StatusStep, places: Vec<Appearance>| {
        let add = AppearsAdd::Status(part);
        let of_use = |place: Appearance| {
            let puts = place.place.is_none()
                && add
                    .holding(naming.project, naming.path, &place.path)
                    .is_some();
            Appearance {
                by: puts.then_some(add),
                ..place
            }
        };
        places.into_iter().map(of_use).collect()
    };
    vec![
        group(
            "Given by",
            "Given by nothing yet",
            used(StatusStep::Gives, given),
        )
        .adding(AppearsAdd::Status(StatusStep::Gives)),
        group(
            "Taken off by",
            "Nothing takes it off",
            used(StatusStep::TakesOff, taken),
        )
        .adding(AppearsAdd::Status(StatusStep::TakesOff)),
        group(
            "Kept off by",
            "Nothing keeps it off",
            naming.doers(|Wards(filter): &Wards| meant(filter)),
        ),
    ]
}

/// How `filter` means the status `id`: nothing to say where it names it.
fn by_which(content: &Content, filter: &StatusFilter, id: StatusEffectId) -> String {
    if filter.effect == Some(id) {
        return String::new();
    }
    let sort = filter
        .category
        .map(|category| <&str>::from(category).to_lowercase());
    let types: Vec<String> = filter
        .types
        .iter()
        .map(|kind| kind.get(content).name.to_lowercase())
        .collect();
    match (types.is_empty(), sort) {
        (true, None) => "with any status".to_owned(),
        (true, Some(sort)) => format!("with any {sort}"),
        (false, None) => format!("with any {} status", words::join_or(&types)),
        (false, Some(sort)) => format!("with any {} {sort}", words::join_or(&types)),
    }
}

fn recipe_book(naming: &Naming) -> Vec<AppearsGroup> {
    let id = naming.project.reader().id_of::<RecipeBookDef>(naming.path);
    let mastered = naming.read::<SkillDef>().filter_map(|(namer, skill)| {
        let masters = skill.masters.iter();
        let recipes: Vec<String> = masters
            .filter(|mastered| Some(mastered.book) == id)
            .map(|mastered| mastered.recipe.0.replace('_', " "))
            .collect();
        let said = format!("masters {}", words::join_and(&recipes));
        (!recipes.is_empty()).then(|| naming.appears(&namer.path, None, said))
    });
    vec![
        naming.opened_by::<Crafts, RecipeBookDef>("Nobody opens it yet", |Crafts(book)| *book),
        group(
            "Mastered by",
            "No skill masters its recipes",
            mastered.collect(),
        ),
    ]
}

/// Who offers the quest at `path` and who takes it back, each by the name its link goes by.
pub(crate) fn quest_parties(project: &Project, path: &str) -> [Vec<String>; 2] {
    let named = |group: &AppearsGroup| -> Vec<String> {
        let places = group.places.iter();
        places.map(|place| place.name.clone()).collect()
    };
    match quest(&Naming::of(project, path)).as_slice() {
        [offered, handed] => [named(offered), named(handed)],
        _ => Default::default(),
    }
}

fn quest(naming: &Naming) -> Vec<AppearsGroup> {
    let id = naming
        .content
        .and_then(|content| content.by_path::<QuestDef>(naming.path));
    let offers = naming.doers(|Offers(quest): &Offers| (Some(*quest) == id).then(String::new));
    let accepts = naming.doers(|Accepts(quest): &Accepts| (Some(*quest) == id).then(String::new));
    let handed = naming.doers(|TurnsIn(quest): &TurnsIn| (Some(*quest) == id).then(String::new));
    let offered = offers.into_iter().chain(accepts).collect();
    let mut groups = [
        group(
            "Offered by",
            "Nobody offers it yet",
            naming.as_written(offered, row::OFFERS),
        ),
        group(
            "Handed in to",
            "Nobody takes it back yet",
            naming.as_written(handed, row::HANDS_IN),
        ),
    ];
    // A talk can name the quest once the game reads it.
    if naming.project.read::<QuestDef>(naming.path).is_ok() {
        groups[0].adds.push(AppearsAdd::Talk(QuestTalk::Whole));
        groups[1].adds.push(AppearsAdd::Talk(QuestTalk::HandIn));
    }
    groups.into()
}

fn creature(naming: &Naming) -> Option<Vec<AppearsGroup>> {
    let reader = naming.project.reader();
    let id = reader.id_of::<NpcDef>(naming.path)?;
    let mut lives: Vec<(Appearance, usize)> = Vec::new();
    for (scene, place, module) in naming.modules() {
        if !matches!(module, AreaModule::Life(_)) {
            continue;
        }
        match lives.iter_mut().find(|(lives, _)| lives.path == scene) {
            Some((_, count)) => *count += 1,
            None => {
                let life = module.name().unwrap_or_default().to_owned();
                lives.push((naming.appears(scene, Some(&place), life), 1));
            }
        }
    }
    let lives = lives.into_iter().map(|(lives, count)| match count {
        1 => lives,
        count => Appearance {
            note: format!("in {count} places"),
            ..lives
        },
    });
    let wanted = naming.read::<QuestDef>().filter_map(|(namer, quest)| {
        let defeats = quest.objectives().find_map(|objective| match objective {
            Objective::Defeat { npc, count } if *npc == id => Some(format!("{count} of them")),
            _ => None,
        });
        let drops = quest.drops().find(|drop| drop.from == id).and_then(|drop| {
            let item = called(naming.project, reader.path_of(drop.item)?);
            Some(format!("for its {item}"))
        });
        let said = joined([defeats, drops]);
        (!said.is_empty()).then(|| naming.appears(&namer.path, None, said))
    });
    Some(vec![
        group("Lives in", "Lives nowhere yet", lives.collect()),
        group("Wanted by", "No quest asks for it", wanted.collect()),
    ])
}

impl AppearsGroup {
    fn adding(mut self, add: AppearsAdd) -> AppearsGroup {
        self.adds.push(add);
        self
    }
}

fn group(title: &'static str, none: &'static str, places: Vec<Appearance>) -> AppearsGroup {
    AppearsGroup {
        title,
        none,
        places,
        adds: Vec::new(),
        pictures: false,
    }
}

/// What uses the routine at `path`, or a routine that does.
fn users(project: &Project, path: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut routines = vec![path.to_owned()];
    let mut read = BTreeSet::from([path.to_owned()]);
    while let Some(routine) = routines.pop() {
        for namer in Naming::of(project, &routine).namers {
            if namer.table() != RoutineDef::TABLE {
                found.insert(namer.path);
            } else if read.insert(namer.path.clone()) {
                routines.push(namer.path);
            }
        }
    }
    found
}

/// What the thing at `path`, a file, a row of the rules or the settings, is called.
pub(crate) fn called(project: &Project, path: &str) -> String {
    match rules::row_of(path) {
        Some((table, word)) => name_in(project, table, word),
        None if path == SETTINGS_FILE => "The game's settings".to_owned(),
        None if table_of(path).is_some() => name_of_thing(project, path),
        None => title_of_file(path),
    }
}

fn drop_said(row: &DropRow) -> Option<String> {
    Some(joined([count_said(row.count), chance_said(row.chance)])).filter(|said| !said.is_empty())
}

fn count_said(count: u32) -> Option<String> {
    (count > 1).then(|| format!("{count} of it"))
}

/// How often, with the times it comes to where it is seldom: nothing for every time.
pub(crate) fn chance_said(chance: Option<Percent>) -> Option<String> {
    let chance = chance.filter(|chance| !chance.is_whole())?;
    Some(match about_one_in(chance) {
        Some(about) => format!("{} % · {about}", chance.0),
        None => format!("{} %", chance.0),
    })
}

/// A chance as one time in so many, for one seldom enough to be read so.
pub(crate) fn about_one_in(chance: Percent) -> Option<String> {
    const SELDOM: f32 = 50.0;
    (chance.0 > 0.0 && chance.0 <= SELDOM).then(|| {
        format!(
            "about 1 in {}",
            words::thousands((100.0 / chance.0).round() as usize)
        )
    })
}

fn stacks_said(project: &Project, stacks: &[ItemStack]) -> String {
    let reader = project.reader();
    let said = stacks.iter().map(|stack| {
        let name = reader.path_of(stack.item);
        let name = name.map_or_else(|| "?".to_owned(), |path| called(project, path));
        format!("{} {name}", stack.count)
    });
    words::join_and(&said.collect::<Vec<_>>())
}

fn joined<const N: usize>(said: [Option<String>; N]) -> String {
    let said: Vec<String> = said.into_iter().flatten().collect();
    said.join(" · ")
}
