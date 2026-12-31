use engine::core::content::{Content, ContentFile};
use engine::systems::GameSettings;
use engine::systems::area::material::MaterialDef;
use engine::systems::area::{Pictured, TerrainDef, WeatherDef};
use engine::systems::build::{BuildingDef, FloorDef, WallDef};
use engine::systems::way::WayDef;
use std::collections::{BTreeMap, HashMap};

use engine::core::card::CardMaterial;
use engine::core::script::Scripts;
use engine::systems::actor::plate::{self, PlateLabel};
use engine::systems::actor::skeleton::EquipmentSlot;
use engine::systems::actor::stance::{self, HandIndex};
use engine::systems::actor::{
    Action, ActorModel, Appearance, BodyDef, Motion, Pose as BodyPose, held,
};
use engine::systems::class::{ClassDef, ClassId};
use engine::systems::equipment::{self, Belongings, Equipment};
use engine::systems::item::ItemId;
use engine::systems::item::card::CardLook;
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::{self, NpcDef};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::quest::card::{QuestCardLook, QuestMoment};
use engine::systems::quest::{self, QuestDef};
use engine::systems::skill::{self, SkillDef};
use engine::systems::status::StatusEffectDef;
use strum::VariantArray;
use ui::egui::{Ui, Vec2};
use ui::space;

use super::built;
use super::grounds::{self, GroundPreview};
use super::reads;
use super::styles;
use crate::app::Editor;
use crate::does::run;
use crate::forms::FormState;
use crate::stage::{self, Scenario, Scene};
use crate::thumbs::ProjectImages;
use crate::views::area::viewport::StageClip;
use crate::views::character;
use crate::views::cues::Scrub;
use crate::views::not_shown;
use crate::views::options as view_options;
use crate::views::preview_face::PreviewFace;
use crate::views::stage::{self as view_stage, StageState};
use crate::views::steps::run::{self as steps, RunSetup};
use crate::views::world;

pub struct RowPreviewState {
    pub action: Action,
    scrub: Scrub,
    /// What the preview of a skill shows of it.
    pub skill_face: PreviewFace,
    /// The turntable of each actor row shown, by the row.
    pub stages: HashMap<String, StageState>,
    /// How the previews of terrains and liquids stand.
    pub ground: GroundPreview,
    /// Which of the things made of a material its page shows.
    pub made_of: Option<String>,
    /// Whether a test character is shown in what it wears and holds.
    pub show_equipment: bool,
}

impl Default for RowPreviewState {
    fn default() -> RowPreviewState {
        RowPreviewState {
            action: Action::Idle,
            scrub: Scrub::default(),
            skill_face: PreviewFace::Model,
            stages: HashMap::new(),
            ground: GroundPreview::default(),
            made_of: None,
            show_equipment: true,
        }
    }
}

/// Whether something shows a thing of `table` beside its page.
pub(crate) fn is_shown(table: &str) -> bool {
    matches!(
        table,
        NpcDef::TABLE
            | ClassDef::TABLE
            | BodyDef::TABLE
            | QuestDef::TABLE
            | TestCharacterDef::TABLE
            | StatusEffectDef::TABLE
            | SkillDef::TABLE
            | LiquidDef::TABLE
            | MaterialDef::TABLE
            | WallDef::TABLE
            | FloorDef::TABLE
            | WayDef::TABLE
            | BuildingDef::TABLE
            | TerrainDef::TABLE
            | WeatherDef::TABLE
    )
}

/// What a preview that shows a thing's card is said to show.
pub(crate) const ITS_CARD: &str = "its card";

/// Heads the preview of a thing of `table`.
pub(super) fn heading(editor: &mut Editor, ui: &mut Ui, table: &str) {
    if table == SkillDef::TABLE {
        editor.views.preview.skill_face.heading(ui);
    } else {
        crate::shell::preview_heading(ui);
    }
}

/// The row as the game shows it, beside its form: the actor, item or quest card it stands for, a
/// status effect on an actor, a skill used over and over. What it is shown by stands under it.
pub fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let size = view_options::stage_size(ui);
    run::seen(editor, ui, (table, key), size, |editor, ui| {
        at_rest(editor, ui, table, key);
    });
    options(editor, ui, table, key);
    run::words(editor, ui, table, key);
}

/// The options under the preview of the thing at `key`. What lands and air are made of, and what is
/// built, have theirs with their stage.
fn options(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let of = (table, key);
    match table {
        NpcDef::TABLE | ClassDef::TABLE | TestCharacterDef::TABLE => {
            let motions: Vec<(Action, String)> = (Action::VARIANTS.iter())
                .map(|action| (*action, action.as_ref().to_owned()))
                .collect();
            view_options::play_or_pause(editor, ui, key, true);
            let mut action = editor.views.preview.action;
            run::rows(editor, ui, of, &motions, &mut action);
            let state = &mut editor.views.preview;
            if state.action != action {
                state.action = action;
                state.scrub.restart();
            }
            if table == TestCharacterDef::TABLE {
                view_options::tick(ui, "Equipment", &mut state.show_equipment);
            }
        }
        QuestDef::TABLE => {
            if run::does_anything(editor, ui, of.0, key) {
                let plays = !is_card(editor, ui, of);
                view_options::play_or_pause(editor, ui, key, plays);
            }
            run::rows(editor, ui, of, &[((), ITS_CARD.to_owned())], &mut ());
        }
        SkillDef::TABLE if is_card(editor, ui, of) => return,
        StatusEffectDef::TABLE | SkillDef::TABLE => {
            view_options::play_or_pause(editor, ui, key, true);
            run::starts(editor, ui, of);
        }
        _ => return,
    }
    if !is_card(editor, ui, of) {
        view_options::lights(editor, ui);
    }
    if table == TestCharacterDef::TABLE {
        space::group(ui);
        character::preview_extras(editor, ui, key);
    }
}

/// Whether the preview of the thing of `table` at `key` shows its card.
fn is_card(editor: &Editor, ui: &Ui, (table, key): (&str, &str)) -> bool {
    match table {
        QuestDef::TABLE => !run::is_playing(editor, ui, table, key),
        SkillDef::TABLE => editor.views.preview.skill_face == PreviewFace::Card,
        _ => false,
    }
}

/// What players will read of the thing at `key`, where the game words any of it from what it does.
pub(super) fn reads(editor: &Editor, ui: &mut Ui, table: &str, key: &str) {
    let Some(content) = editor.loaded() else {
        return;
    };
    match table {
        StatusEffectDef::TABLE => {
            if let Some(effect) = content.by_path::<StatusEffectDef>(key) {
                reads::status(ui, &content, effect);
            }
        }
        SkillDef::TABLE => {
            if let Some(skill) = content.by_path::<SkillDef>(key) {
                reads::skill(ui, &content, skill);
            }
        }
        _ => {}
    }
}

fn at_rest(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    match table {
        StatusEffectDef::TABLE => return show_status(editor, ui, key),
        SkillDef::TABLE => return show_skill(editor, ui, key),
        LiquidDef::TABLE => return grounds::show_liquid(editor, ui, key),
        TerrainDef::TABLE => return grounds::show_terrain(editor, ui, key),
        WeatherDef::TABLE => return world::run::preview(editor, ui, key),
        MaterialDef::TABLE
        | WallDef::TABLE
        | FloorDef::TABLE
        | WayDef::TABLE
        | BuildingDef::TABLE => return built::show(editor, ui, table, key),
        _ => {}
    }
    draw_preview(editor, ui, table, key);
}

/// A status effect on one actor of the designer's choosing, put on, held and taken off over and
/// over in a game world that plays it out for real.
fn show_status(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        let size = crate::views::options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(effect) = content.by_path::<StatusEffectDef>(key) else {
        let size = crate::views::options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let setup = setup_of(editor, &content, StatusEffectDef::TABLE, key);
    let scene = Scene::Live(Scenario::Status { effect, setup });
    stage::show(editor, ui, (&format!("status_effect/{key}"), key), scene);
}

/// What the scene of the thing at `key` starts from, as its page has it set.
fn setup_of(editor: &Editor, content: &Content, table: &str, key: &str) -> RunSetup {
    let owner = steps::owner_row(content, table, key, "");
    owner.map_or_else(RunSetup::default, |owner| steps::setup_of(editor, &owner))
}

/// A skill as its card, or used on a loop by a character set up to use it, at whatever it targets,
/// in a game world that plays each use out for real.
fn show_skill(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        let size = crate::views::options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(skill) = content.by_path::<SkillDef>(key) else {
        let size = crate::views::options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    match editor.views.preview.skill_face {
        PreviewFace::Card => {
            let material = skill::card::style_of(&content, skill).material;
            card_on_stage(editor, ui, &material, |ui, images| {
                let look = CardLook {
                    closable: false,
                    ..CardLook::PINNED
                };
                skill::card::show_to_nobody(ui, images, &content, skill, look);
            });
        }
        PreviewFace::Model => {
            let setup = setup_of(editor, &content, SkillDef::TABLE, key);
            let scene = Scene::Live(Scenario::Skill { skill, setup });
            stage::show(editor, ui, (&format!("skill/{key}"), key), scene);
        }
    }
}

fn draw_preview(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let Some(content) = editor.loaded() else {
        return;
    };
    if table == QuestDef::TABLE {
        let Some(quest) = content.by_path::<QuestDef>(key) else {
            return;
        };
        let material = quest::card::style_of(&content, quest).material;
        card_on_stage(editor, ui, &material, |ui, images| {
            quest_card(ui, images, &content, key);
        });
        return;
    }
    let show_equipment = editor.views.preview.show_equipment;
    let Some(dressed) = dressed_as(&content, table, key, show_equipment) else {
        let size = view_options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(model) = ActorModel::loaded(&content, dressed.appearance.body) else {
        let size = view_options::stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let stance = stance::of_hands(&content, &dressed.hands);
    let motion = Motion::Action(editor.views.preview.action);
    let resolved = model.resolve(stance, &motion, BodyPose::Idle, 0);
    let clip = Some(StageClip::played(model.rig(), resolved.played));
    let paused = editor.views.toggles.is_paused(key);
    let scrub = &mut editor.views.preview.scrub;
    let length = resolved.length.millis();
    if paused {
        scrub.stand();
    } else {
        scrub.advance(ui, length, motion.once());
    }
    let held = Some(scrub.playhead.seconds());
    let crossed = scrub.crossed(resolved.cues, length);
    let props = view_stage::props(&content, model, model.hands(), &dressed.hands);
    let view_key = format!("preview:{table}/{key}");
    let mut state = editor
        .views
        .preview
        .stages
        .remove(&view_key)
        .unwrap_or_else(|| {
            StageState::framing_body(dressed.appearance.hitbox(&content).0, model.hovers())
        });
    let size = view_options::stage_size(ui);
    let turntable = view_stage::turntable(editor, ui, &view_key, size, &mut state, Pictured::Stage);
    editor.views.preview.stages.insert(view_key, state);
    let Some(turntable) = turntable else {
        return;
    };
    if let Some(plate) = &dressed.plate {
        plate::draw_label(
            &mut turntable.over(ui),
            turntable.rect.center_top() + Vec2::new(0.0, 28.0),
            plate,
        );
    }
    let look = (&dressed.appearance, &dressed.worn);
    let standing = view_stage::standing(&content, look, clip, held, crossed, props);
    let lit = view_options::light(editor, turntable.canvas.area());
    turntable.stand(editor, ui, vec![standing], lit);
    ui.ctx().request_repaint();
}

/// Draws a card finished in `material` on the stage the game shows cards on.
fn card_on_stage(
    editor: &mut Editor,
    ui: &mut Ui,
    material: &CardMaterial,
    card: impl FnOnce(&mut Ui, &mut ProjectImages),
) {
    let ctx = ui.ctx().clone();
    let Editor { project, form, .. } = &mut *editor;
    let FormState {
        thumbnails, staged, ..
    } = form;
    let mut images = ProjectImages {
        ctx: &ctx,
        files: &project.as_ref().expect("a project").files,
        thumbnails,
    };
    styles::on_stage(staged, ui, material, |ui| card(ui, &mut images));
}

/// How the row's actor stands on the stage: its appearance, what it wears in each slot and shows
/// in each hand, and the plate it wears in game, an npc's name once it has a nameplate,
/// a test character's name as a player.
struct Dressed {
    appearance: Appearance,
    worn: BTreeMap<EquipmentSlot, ItemId>,
    hands: BTreeMap<HandIndex, ItemId>,
    plate: Option<PlateLabel>,
}

/// A new character of `class` as it starts: in the class's look, its starting items on.
fn starting(content: &Content, class: ClassId) -> Option<Dressed> {
    let appearance = class.get(content).look.resolve(content);
    let model = ActorModel::loaded(content, appearance.body)?;
    let equipment = Equipment {
        slots: equipment::put_on(content, model, &class.get(content).starting_items).slots,
    };
    Some(Dressed {
        appearance,
        worn: equipment::worn_slots(&equipment)
            .map(|(slot, item)| (slot.clone(), *item))
            .collect(),
        hands: equipment::hands(&equipment),
        plate: None,
    })
}

fn dressed_as(content: &Content, table: &str, key: &str, show_equipment: bool) -> Option<Dressed> {
    let bare = |body| Dressed {
        appearance: Appearance::of(body),
        worn: BTreeMap::new(),
        hands: BTreeMap::new(),
        plate: None,
    };
    match table {
        BodyDef::TABLE => Some(bare(content.by_path::<BodyDef>(key)?)),
        ClassDef::TABLE => starting(content, content.by_path::<ClassDef>(key)?),
        NpcDef::TABLE => {
            let id = content.by_path::<NpcDef>(key)?;
            let npc = id.get(content);
            let appearance = npc.appearance(content);
            let model = ActorModel::loaded(content, appearance.body)?;
            let hostile = content.has_built::<Scripts>()
                && npc::can_be_fought(content.built::<Scripts>(), id);
            Some(Dressed {
                appearance,
                worn: BTreeMap::new(),
                hands: held::listed(content, model.hands().len(), &npc.held).hands,
                plate: npc.nameplate().map(|_| PlateLabel::npc(&npc.name, hostile)),
            })
        }
        TestCharacterDef::TABLE => {
            let character = content.by_path::<TestCharacterDef>(key)?.get(content);
            let look = character.look(content).resolve(content);
            let model = ActorModel::loaded(content, look.body)?;
            let equipped: &[ItemId] = if show_equipment {
                character.worn(content)
            } else {
                &[]
            };
            let equipment = Equipment {
                slots: equipment::put_on(content, model, equipped).slots,
            };
            Some(Dressed {
                appearance: look,
                worn: equipment::worn_slots(&equipment)
                    .map(|(slot, item)| (slot.clone(), *item))
                    .collect(),
                hands: equipment::hands(&equipment),
                plate: Some(PlateLabel::character(&character.name, None)),
            })
        }
        _ => None,
    }
}

pub(super) fn quest_card(ui: &mut Ui, images: &mut ProjectImages, content: &Content, key: &str) {
    let Some(quest) = content.by_path::<QuestDef>(key) else {
        return;
    };
    let Some(parties) = quest::parties(content) else {
        return;
    };
    let width = ui.available_width();
    ui.vertical(|ui| {
        ui.set_width(width);
        let shown_as = QuestCardLook {
            moment: Some(QuestMoment::Offer),
            action: None,
            look: CardLook::DOCKED,
        };
        quest::card::show(ui, images, content, quest, shown_as, |ui, images, plate| {
            quest::card::offer(
                ui,
                images,
                content,
                parties,
                quest,
                Belongings::default(),
                plate,
            );
        });
    });
}

/// The model a new character of the game begins as.
pub(crate) fn starting_body(content: &Content) -> String {
    let settings = content.built::<GameSettings>();
    let class = settings.player.first_class().get(content);
    let look = class.look.resolve(content);
    look.body.path(content).to_owned()
}
