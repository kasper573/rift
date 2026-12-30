//! What the fields of every kind are sorted under on its page: by what they mean to a designer, and
//! not by how a file holds them.

use engine::core::audio::playback::SfxDef;
use engine::core::card::CardStyleRow;
use engine::core::content::ContentFile;
use engine::core::script::RoutineDef;
use engine::core::vfx::{VfxDef, VfxShaderDef};
use engine::systems::actor::LookRow;
use engine::systems::actor::body::BodyDef;
use engine::systems::actor::stance::StanceRow;
use engine::systems::area::material::MaterialDef;
use engine::systems::area::prop::PropDef;
use engine::systems::area::terrain::TerrainDef;
use engine::systems::area::weather::WeatherDef;
use engine::systems::area::{AreaDef, AreaModuleKind, AreaPlace, GroupCopy, Life, Thing};
use engine::systems::build::{Building, BuildingDef, Floor, FloorDef, WallDef, WallRun};
use engine::systems::class::ClassDef;
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::command::TerminalCommandDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::emote::EmoteRow;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::item::ItemDef;
use engine::systems::item::rarity::ItemRarityDef;
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::NpcDef;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::quest::QuestDef;
use engine::systems::resource::work::WorkDef;
use engine::systems::shop::ShopDef;
use engine::systems::skill::SkillDef;
use engine::systems::skill::skill_type::SkillTypeDef;
use engine::systems::status::{StatusEffectDef, StatusTypeDef};
use engine::systems::way::{Way, WayDef};
use engine::{field_name, field_names};

use crate::forms::PageCategory;

/// The categories of the page of a thing of `table`, none for one whose page is its own.
pub(crate) fn of(table: &str) -> &'static [PageCategory] {
    match table {
        NpcDef::TABLE => {
            &const {
                [
                    category("Identity", field_names!(NpcDef, name, forms, nameplate)),
                    category("Appearance", field_names!(NpcDef, look, size, held, voice)),
                    category("Stats", field_names!(NpcDef, stats)),
                    category("Skills", field_names!(NpcDef, skills)),
                    category("Loot", field_names!(NpcDef, xp, drops)),
                    category("Movement", field_names!(NpcDef, climbs, leash, away)),
                    category(
                        "Behaviour",
                        field_names!(NpcDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        ItemDef::TABLE => {
            &const {
                [
                    category(
                        "Identity",
                        field_names!(ItemDef, name, forms, icon, art, rarity, flavour),
                    ),
                    category(
                        "Inventory",
                        &[
                            field_name!(ItemDef, category),
                            ItemDef::STACK,
                            field_name!(ItemDef, money),
                            field_name!(ItemDef, bound),
                            ItemDef::SOUNDS,
                        ],
                    ),
                    category(
                        "Equipment",
                        &[
                            ItemDef::LOOK,
                            ItemDef::GRIP,
                            ItemDef::LOOKS,
                            ItemDef::STANCE,
                            ItemDef::DAMAGE_TYPE,
                            ItemDef::SKILLS,
                            field_name!(ItemDef, requires),
                        ],
                    ),
                    category("Use", field_names!(ItemDef, uses_skill, used_up)),
                    category(
                        "Behaviour",
                        field_names!(ItemDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        SkillDef::TABLE => {
            &const {
                [
                    category(
                        "Identity",
                        field_names!(SkillDef, name, forms, icon, types, finish),
                    ),
                    category(
                        "Aim",
                        field_names!(SkillDef, target, range, area, area_from, max_targets),
                    ),
                    category(
                        "Ranks",
                        field_names!(SkillDef, points, power, duration, mana, cooldown),
                    ),
                    category(
                        "Use",
                        field_names!(
                            SkillDef,
                            requires,
                            wielding,
                            uses_up,
                            use_time,
                            sound,
                            basic_attack
                        ),
                    ),
                    category("Crafting", field_names!(SkillDef, masters)),
                    category(
                        "Behaviour",
                        field_names!(SkillDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        StatusEffectDef::TABLE => {
            &const {
                [
                    category(
                        "Identity",
                        &[
                            field_name!(StatusEffectDef, name),
                            field_name!(StatusEffectDef, forms),
                            field_name!(StatusEffectDef, icon),
                            field_name!(StatusEffectDef, kind),
                            StatusEffectDef::HARMFUL,
                            field_name!(StatusEffectDef, description),
                        ],
                    ),
                    category(
                        "Effects",
                        field_names!(
                            StatusEffectDef,
                            effect,
                            sound,
                            start_effect,
                            start_sound,
                            end_effect,
                            end_sound,
                            pop_colour
                        ),
                    ),
                    category(
                        "Behaviour",
                        field_names!(StatusEffectDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        ClassDef::TABLE => {
            &const {
                [
                    category(
                        "Identity",
                        field_names!(
                            ClassDef,
                            name,
                            forms,
                            icon,
                            flavour,
                            backdrop,
                            backdrop_frame
                        ),
                    ),
                    category("Appearance", field_names!(ClassDef, look)),
                    category("Belongings", field_names!(ClassDef, starting_items)),
                    category("Levels", field_names!(ClassDef, xp, skill_points, stats)),
                    category("Skill tree", field_names!(ClassDef, tree)),
                ]
            }
        }
        QuestDef::TABLE => {
            &const {
                [
                    category(
                        "Identity",
                        field_names!(QuestDef, name, forms, category, art, blurb, reveal, finish),
                    ),
                    category(
                        "Requirements",
                        field_names!(QuestDef, when, requires, gives, time_limit, daily),
                    ),
                    category("Objectives", field_names!(QuestDef, goals, drops)),
                    category(
                        "Reward",
                        field_names!(QuestDef, hand_over, also_takes, reward, pick_one),
                    ),
                    category(
                        "Behaviour",
                        field_names!(QuestDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        ShopDef::TABLE => {
            &const {
                [
                    category("Identity", field_names!(ShopDef, name, forms, mark)),
                    category("Sells", field_names!(ShopDef, sells)),
                    category("Buying", field_names!(ShopDef, buys, buys_back)),
                    category(
                        "Behaviour",
                        field_names!(ShopDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        RecipeBookDef::TABLE => {
            &const {
                [
                    category("Book", field_names!(RecipeBookDef, mark, work)),
                    category("Recipes", field_names!(RecipeBookDef, recipes)),
                    category(
                        "Behaviour",
                        field_names!(RecipeBookDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        RoutineDef::TABLE => {
            &const {
                [
                    category("Parameters", field_names!(RoutineDef, asks)),
                    category("Behaviour", field_names!(RoutineDef, while_active, script)),
                ]
            }
        }
        TerminalCommandDef::TABLE => {
            &const {
                [
                    category(
                        "Command",
                        field_names!(TerminalCommandDef, roles, requires, cooldown),
                    ),
                    category("Parameters", field_names!(TerminalCommandDef, inputs)),
                    category(
                        "Behaviour",
                        field_names!(TerminalCommandDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        TestCharacterDef::TABLE => {
            &const {
                [
                    category(
                        "Character",
                        field_names!(TestCharacterDef, name, class, xp, look),
                    ),
                    category("Stats", field_names!(TestCharacterDef, stats)),
                    category(
                        "Belongings",
                        field_names!(TestCharacterDef, wears, bag, bar),
                    ),
                    category(
                        "Knowledge",
                        field_names!(TestCharacterDef, skills, recipes, known_areas),
                    ),
                    category(
                        "Progress",
                        field_names!(TestCharacterDef, quests, memories, statuses),
                    ),
                    category("Start", field_names!(TestCharacterDef, start)),
                ]
            }
        }
        BodyDef::TABLE => {
            &const {
                [
                    category(
                        "Model",
                        field_names!(BodyDef, size, texture, portrait, hitbox, swap),
                    ),
                    category(
                        "Pieces and paint",
                        field_names!(BodyDef, wears, slots, paints, wardrobe, players_choose),
                    ),
                    category(
                        "Movement",
                        field_names!(BodyDef, flies, hovers, in_step, feet, eases),
                    ),
                    category(
                        "Motions",
                        field_names!(BodyDef, retarget, plays, stances, carries, marks),
                    ),
                    category("Holding", field_names!(BodyDef, hands, chest)),
                    category("Loose parts", field_names!(BodyDef, springs, sways, squash)),
                    category("Effects", field_names!(BodyDef, effects)),
                    category("Riding", field_names!(BodyDef, ridden)),
                ]
            }
        }
        PropDef::TABLE => {
            &const {
                [
                    category(
                        "Appearance",
                        field_names!(PropDef, materials, varies, shadow, fade),
                    ),
                    category(
                        "Ground",
                        field_names!(
                            PropDef, footprint, stands, shelter, opening, carvable, ripples
                        ),
                    ),
                    category("Atmosphere", field_names!(PropDef, light, effects, sound)),
                    category(
                        "Interaction",
                        &[
                            "use",
                            field_name!(PropDef, harvest),
                            field_name!(PropDef, lasts),
                        ],
                    ),
                    category(
                        "Behaviour",
                        field_names!(PropDef, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        TerrainDef::TABLE => {
            &const {
                [
                    category(
                        "Appearance",
                        field_names!(TerrainDef, color, picture, mottle, wet),
                    ),
                    category(
                        "Underfoot",
                        field_names!(TerrainDef, footstep, blocks, silt, sounds),
                    ),
                    category("Growth", field_names!(TerrainDef, clumps, stands, litter)),
                ]
            }
        }
        LiquidDef::TABLE => {
            &const {
                [
                    category(
                        "Appearance",
                        field_names!(LiquidDef, color, clarity, murk, drawn_by, glow, ripples),
                    ),
                    category("Flow", field_names!(LiquidDef, viscosity, flow)),
                    category(
                        "Contact",
                        field_names!(LiquidDef, underfoot, wading, footstep, floats, gives),
                    ),
                    category("Sound", field_names!(LiquidDef, sounds)),
                    category("Weather", field_names!(LiquidDef, rain, snow, freezes)),
                ]
            }
        }
        WeatherDef::TABLE => {
            &const {
                [
                    category("Sky", field_names!(WeatherDef, spells, turns, patches)),
                    category("Rain", field_names!(WeatherDef, rain)),
                    category("Snow", field_names!(WeatherDef, snow)),
                    category("Lightning", field_names!(WeatherDef, lightning)),
                ]
            }
        }
        WallDef::TABLE => {
            &const {
                [
                    category(
                        "Wall",
                        field_names!(WallDef, made_of, height, thick, apart, stops),
                    ),
                    category("Trim", field_names!(WallDef, cap, frame, top)),
                    category("Openings", field_names!(WallDef, gate, post)),
                ]
            }
        }
        FloorDef::TABLE => {
            &const {
                [
                    category("Floor", field_names!(FloorDef, made_of, thick, ground)),
                    category("Edges", field_names!(FloorDef, edge, along, skirt)),
                    category("Posts", field_names!(FloorDef, posts)),
                ]
            }
        }
        WayDef::TABLE => {
            &const {
                [
                    category(
                        "Way",
                        field_names!(WayDef, terrain, width, steepest, shoulder),
                    ),
                    category("Sides", field_names!(WayDef, along)),
                    category("Stairs", field_names!(WayDef, steps)),
                    category("Water", field_names!(WayDef, deck, ford)),
                ]
            }
        }
        BuildingDef::TABLE => {
            &const {
                [
                    category(
                        "Sides",
                        field_names!(BuildingDef, walls, inner, door, windows, dressing),
                    ),
                    category("Floors", field_names!(BuildingDef, floor, stairs, posts)),
                    category("Roof", field_names!(BuildingDef, roof)),
                    category("Interior", field_names!(BuildingDef, indoors, mounts)),
                ]
            }
        }
        MaterialDef::TABLE => {
            &const {
                [
                    category(
                        "Appearance",
                        field_names!(
                            MaterialDef,
                            picture,
                            drawn_by,
                            relief,
                            tile,
                            translucency,
                            shadow,
                            wear,
                            rolled
                        ),
                    ),
                    category("Underfoot", field_names!(MaterialDef, footstep)),
                ]
            }
        }
        VfxDef::TABLE => {
            &const {
                [
                    category(
                        "Effect",
                        field_names!(VfxDef, lasts, socket, on_actors_inside),
                    ),
                    category("Parameters", field_names!(VfxDef, params)),
                    category("Layers", field_names!(VfxDef, layers)),
                ]
            }
        }
        VfxShaderDef::TABLE => {
            &const {
                [
                    category("Shader", field_names!(VfxShaderDef, stage, reach)),
                    category("Parameters", field_names!(VfxShaderDef, params)),
                ]
            }
        }
        EquipmentCategoryDef::TABLE => {
            &const {
                [
                    category("Identity", field_names!(EquipmentCategoryDef, name, forms)),
                    category(
                        "Equipment",
                        field_names!(EquipmentCategoryDef, held, slot, look, stance, work, sounds),
                    ),
                    category(
                        "Combat",
                        field_names!(EquipmentCategoryDef, damage_type, skills),
                    ),
                ]
            }
        }
        ItemRarityDef::TABLE => {
            &const {
                [
                    category(
                        "Identity",
                        field_names!(ItemRarityDef, name, forms, name_shows),
                    ),
                    category("Style", field_names!(ItemRarityDef, colours, icon, card)),
                    category(
                        "Drop",
                        field_names!(
                            ItemRarityDef,
                            lies_with,
                            lands_with,
                            lands_sound,
                            on_minimap
                        ),
                    ),
                ]
            }
        }
        CardStyleRow::TABLE => {
            &const {
                [
                    category("Identity", field_names!(CardStyleRow, name)),
                    category("Style", field_names!(CardStyleRow, card)),
                ]
            }
        }
        WorkDef::TABLE => {
            &const {
                [
                    category(
                        "Labour",
                        &[
                            "move",
                            field_name!(WorkDef, holds),
                            field_name!(WorkDef, grip),
                            field_name!(WorkDef, cursor),
                        ],
                    ),
                    category("Sounds", field_names!(WorkDef, lands_sound, ran_out_sound)),
                ]
            }
        }
        StanceRow::TABLE => {
            &const {
                [category(
                    "Stance",
                    field_names!(StanceRow, name, forms, held_in, made_of),
                )]
            }
        }
        DamageTypeDef::TABLE => {
            &const {
                [category(
                    "Damage type",
                    field_names!(DamageTypeDef, name, forms, icon, armor),
                )]
            }
        }
        StatusTypeDef::TABLE => {
            &const {
                [category(
                    "Status type",
                    field_names!(StatusTypeDef, name, forms, icon, description, harmful),
                )]
            }
        }
        SkillTypeDef::TABLE => {
            &const {
                [category(
                    "Skill type",
                    field_names!(SkillTypeDef, name, forms, icon, description),
                )]
            }
        }
        EmoteRow::TABLE => {
            &const {
                [category(
                    "Emote",
                    field_names!(EmoteRow, name, forms, icon, plays),
                )]
            }
        }
        AreaDef::TABLE => {
            &const {
                [
                    category(
                        "Place",
                        field_names!(
                            AreaDef,
                            name,
                            forms,
                            size,
                            inside,
                            private,
                            mounts,
                            steepest_walk
                        ),
                    ),
                    category("Sky and air", field_names!(AreaDef, weather, light, air)),
                    category(
                        "Ground",
                        field_names!(AreaDef, terrains, liquids, relief, made, left_out),
                    ),
                    category("Map and view", field_names!(AreaDef, map_detail, overlook)),
                ]
            }
        }
        SfxDef::TABLE => &const { [category("Sound", field_names!(SfxDef, volume, pitch))] },
        ITEM_SOUNDS => &const { [category("Sounds", &[])] },
        LookRow::TABLE => &const { [category("Look", field_names!(LookRow, name, look))] },
        _ => &[],
    }
}

/// What the field is sorted under on the page of a thing of `table`, none for one nobody sorted.
pub fn heading_of(table: &str, field: &str) -> Option<&'static str> {
    heading(of(table), field)
}

/// The same of a field of a thing of `kind` where it stands in an area.
pub fn placed_heading_of(kind: AreaModuleKind, field: &str) -> Option<&'static str> {
    heading(of_placed(kind), field)
}

/// Those of what is known of a thing of `kind` where it stands in an area.
pub(crate) fn of_placed(kind: AreaModuleKind) -> &'static [PageCategory] {
    match kind {
        AreaModuleKind::Thing => {
            &const {
                [
                    category(
                        "Placement",
                        field_names!(Thing, name, prop, at, turn, scale, storey, lift),
                    ),
                    category(
                        "Interaction",
                        &["use", field_name!(Thing, light), field_name!(Thing, when)],
                    ),
                    category(
                        "Behaviour",
                        field_names!(Thing, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
        AreaModuleKind::Wall => {
            &const {
                [category(
                    "Placement",
                    field_names!(WallRun, name, wall, points, left_out),
                )]
            }
        }
        AreaModuleKind::Floor => {
            &const {
                [category(
                    "Placement",
                    field_names!(Floor, name, floor, outline, height, storey, left_out),
                )]
            }
        }
        AreaModuleKind::Way => {
            &const {
                [category(
                    "Placement",
                    field_names!(Way, name, way, width, points, storeys, left_out),
                )]
            }
        }
        AreaModuleKind::Building => {
            &const {
                [
                    category(
                        "Placement",
                        field_names!(Building, name, building, at, turn, base, left_out),
                    ),
                    category("Roofing", field_names!(Building, roof, roof_turns)),
                    category("Storeys", field_names!(Building, storeys)),
                ]
            }
        }
        AreaModuleKind::Group => {
            &const {
                [category(
                    "Saved group",
                    field_names!(GroupCopy, name, based_on, at, turn, own),
                )]
            }
        }
        AreaModuleKind::Life => {
            &const {
                [
                    category(
                        "Creatures",
                        field_names!(Life, name, who, pose, respawn, when),
                    ),
                    category(
                        "Position",
                        field_names!(
                            Life,
                            at,
                            facing,
                            storey,
                            outline,
                            count,
                            per_square_km,
                            lives_on,
                            on_water
                        ),
                    ),
                    category("Waves", field_names!(Life, waves)),
                    category("Behaviour", field_names!(Life, script)),
                ]
            }
        }
        AreaModuleKind::Place => {
            &const {
                [
                    category(
                        "Place",
                        field_names!(
                            AreaPlace, name, shows_name, outlines, inside, safe, left_out
                        ),
                    ),
                    category(
                        "Air and sound",
                        field_names!(AreaPlace, fog, sounds, scatter),
                    ),
                    category(
                        "Behaviour",
                        field_names!(AreaPlace, while_active, routines, script, heard_as),
                    ),
                ]
            }
        }
    }
}

/// The table of how items sound, whose type is the engine's own.
const ITEM_SOUNDS: &str = "item_sounds";

fn heading(categories: &'static [PageCategory], field: &str) -> Option<&'static str> {
    let holds = |category: &&PageCategory| category.fields.contains(&field);
    categories.iter().find(holds).map(|category| category.title)
}

const fn category(title: &'static str, fields: &'static [&'static str]) -> PageCategory {
    PageCategory { title, fields }
}
