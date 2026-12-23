use engine::core::audio::playback::SfxDef;
use engine::core::content::{Content, ContentFile, MODULES};
use engine::core::units::Seconds;
use engine::systems::GameSettings;
use engine::systems::area::material::MaterialDef;
use engine::systems::area::{Pictured, TerrainDef};
use engine::systems::build::{BuildingDef, FloorDef, WallDef};
use engine::systems::way::WayDef;
use std::collections::{BTreeMap, HashMap};

use engine::core::script::Scripts;
use engine::systems::actor::plate::{self, PlateLabel};
use engine::systems::actor::skeleton::EquipmentSlot;
use engine::systems::actor::stance::{self, HandIndex};
use engine::systems::actor::{
    Action, ActorModel, Appearance, BodyDef, Motion, Pose as BodyPose, appearance, held,
};
use engine::systems::class::{ClassDef, ClassId};
use engine::systems::equipment::{self, Belongings, Equipment};
use engine::systems::item::ItemId;
use engine::systems::item::card::CardLook;
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::summon::{TurnsFriendly, TurnsHostile};
use engine::systems::npc::{NpcDef, NpcModule};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::quest::card::{QuestCardLook, QuestMoment};
use engine::systems::quest::{self, Parties, QuestDef};
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use strum::VariantArray;
use ui::controls;
use ui::egui::{Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::theme;

use super::built;
use super::grounds::{self, PreviewLight};
use super::quests::quest_parties_sections;
use super::reads;
use super::styles;
use crate::app::Editor;
use crate::forms::FormState;
use crate::play;
use crate::stage::{self, Scenario, Scene};
use crate::thumbs::ProjectImages;
use crate::views::area::viewport::StageClip;
use crate::views::character;
use crate::views::script::panel;
use crate::views::stage::{self as view_stage, StageState};

pub struct RowPreviewState {
    pub action: Action,
    pub playing: bool,
    pub started: f64,
    /// The body a status is shown on; whoever is played as until one is picked.
    pub status_body: Option<String>,
    /// Whether the status shown was taken off.
    pub status_off: bool,
    /// The turntable of each actor row shown, by the row.
    pub stages: HashMap<String, StageState>,
    /// The light a liquid's and a terrain's previews are drawn under.
    pub light: PreviewLight,
    /// The liquid file a terrain is previewed under, once one is picked.
    pub under: Option<String>,
    /// Which of the things made of a material its page shows.
    pub made_of: Option<String>,
    /// Whether a test character is shown in what it wears and holds.
    pub show_equipment: bool,
}

impl Default for RowPreviewState {
    fn default() -> RowPreviewState {
        RowPreviewState {
            action: Action::Idle,
            playing: true,
            started: 0.0,
            status_body: None,
            status_off: false,
            stages: HashMap::new(),
            light: PreviewLight::default(),
            under: None,
            made_of: None,
            show_equipment: true,
        }
    }
}

pub(super) struct Pose {
    action: Action,
    playing: bool,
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
            | SfxDef::TABLE
    )
}

/// The row as the game shows it, beside its form: the actor, item or quest card it stands for, a
/// status effect on an actor, a skill cast over and over.
pub fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    // The game in hand knows a thing just renamed or moved by the path it had when it loaded:
    // what is drawn from it stays drawn while the load after the move is on its way.
    let project = editor.project.as_ref();
    let loaded = project.map_or_else(|| key.to_owned(), |project| project.loaded_as(key));
    match table {
        StatusEffectDef::TABLE => return show_status(editor, ui, &loaded),
        SkillDef::TABLE => return show_skill(editor, ui, &loaded),
        SfxDef::TABLE => {
            super::usages::places(editor, ui, key);
            return;
        }
        LiquidDef::TABLE => return grounds::show_liquid(editor, ui, &loaded),
        TerrainDef::TABLE => return grounds::show_terrain(editor, ui, &loaded),
        MaterialDef::TABLE
        | WallDef::TABLE
        | FloorDef::TABLE
        | WayDef::TABLE
        | BuildingDef::TABLE => return built::show(editor, ui, table, &loaded),
        _ => {}
    }
    let now = ui.input(|i| i.time);
    let state = &editor.views.preview;
    let pose = Pose {
        action: state.action,
        playing: state.playing,
    };
    draw_preview(editor, ui, table, (key, &loaded), &pose);
    if table == QuestDef::TABLE {
        quest_parties_sections(editor, ui, key);
    }
    if table == TestCharacterDef::TABLE {
        character::preview_extras(editor, ui, key);
    }
    if matches!(table, NpcDef::TABLE | ClassDef::TABLE | BodyDef::TABLE) {
        ui.horizontal(|ui| {
            let state = &mut editor.views.preview;
            controls::combo("preview-action")
                .selected_text(state.action.as_ref())
                .width(80.0)
                .show_ui(ui, |ui| {
                    for &action in Action::VARIANTS {
                        ui.selectable_value(&mut state.action, action, action.as_ref());
                    }
                });
            let (mark, word) = if state.playing {
                (Mark::Pause, "Pause")
            } else {
                (Mark::Play, "Play")
            };
            if glyph::button(ui, mark, 14.0, theme::TEXT, word).clicked() {
                state.playing = !state.playing;
                state.started = now;
            }
        });
        if editor.views.preview.playing {
            ui.ctx().request_repaint();
        }
    }
}

/// A status effect on one actor of the designer's choosing, applied and removed at a press, in a
/// game world that plays the effect out for real.
fn show_status(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview plays once the content loads"));
        return;
    };
    let Some(effect) = content.by_path::<StatusEffectDef>(key) else {
        ui.label(theme::muted("the preview plays once the row loads"));
        return;
    };
    let bodies = content.table::<BodyDef>().paths().iter();
    let bodies: Vec<(String, String)> = bodies
        .map(|path| (path.clone(), editor.name_of(path)))
        .collect();
    let played = play::played_body(editor, &content);
    let state = &mut editor.views.preview;
    let mut chosen = state.status_body.clone().unwrap_or(played);
    let called = bodies.iter().find(|(path, _)| *path == chosen);
    let called = called.map_or("", |(_, name)| name.as_str()).to_owned();
    ui.horizontal_wrapped(|ui| {
        controls::combo("preview-status-body")
            .selected_text(called)
            .width(160.0)
            .show_ui(ui, |ui| {
                for (path, name) in &bodies {
                    let picked = ui.selectable_value(&mut chosen, path.clone(), name);
                    if picked.clicked() {
                        state.status_body = Some(path.clone());
                    }
                }
            });
        let label = if state.status_off {
            "Put it on"
        } else {
            "Take it off"
        };
        if controls::button(ui, label).clicked() {
            state.status_off = !state.status_off;
        }
    });
    let Some(body) = content.by_path::<BodyDef>(&chosen) else {
        ui.label(theme::warn("Pick a body to show the status on"));
        return;
    };
    let scene = Scene::Live(Scenario::Status {
        body,
        effect,
        applied: !state.status_off,
    });
    stage::show(editor, ui, &format!("status_effect/{key}"), scene);
    reads::status(ui, &content, effect);
}

/// A skill cast on a loop by a character set up to cast it, at whatever it targets, in a game
/// world that plays each cast out for real.
fn show_skill(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview plays once the content loads"));
        return;
    };
    let Some(skill) = content.by_path::<SkillDef>(key) else {
        ui.label(theme::muted("the preview plays once the row loads"));
        return;
    };
    let scene = Scene::Live(Scenario::Skill { skill });
    if let Some(shown) = stage::show(editor, ui, &format!("skill/{key}"), scene)
        && let Some(report) = shown.report
    {
        ui.label(theme::muted(report).size(12.0));
    }
    reads::skill(ui, &content, skill);
}

/// Draws the thing at `key`, which the game in hand knows as `loaded`.
fn draw_preview(
    editor: &mut Editor,
    ui: &mut Ui,
    table: &str,
    (key, loaded): (&str, &str),
    pose: &Pose,
) {
    let ctx = ui.ctx().clone();
    let Some(content) = editor.loaded() else {
        return;
    };
    if table == QuestDef::TABLE {
        let Editor { project, form, .. } = &mut *editor;
        let FormState {
            thumbnails, staged, ..
        } = form;
        let mut images = ProjectImages {
            ctx: &ctx,
            files: &project.as_ref().expect("a project").files,
            thumbnails,
        };
        let Some(quest) = content.by_path::<QuestDef>(loaded) else {
            return;
        };
        let material = quest::card::style_of(&content, quest).material;
        styles::on_stage(staged, ui, &material, |ui| {
            quest_card(ui, &mut images, &content, loaded);
        });
        return;
    }
    let show_equipment = editor.views.preview.show_equipment;
    let Some(dressed) = dressed(&content, table, loaded, show_equipment) else {
        ui.label(theme::muted("the preview stands once the row loads"));
        return;
    };
    let Some(model) = ActorModel::loaded(&content, dressed.appearance.body) else {
        ui.label(theme::muted("the preview stands once its body loads"));
        return;
    };
    let stance = stance::of_hands(&content, &dressed.hands);
    let clip = Some(StageClip::played(
        model.rig(),
        model.standing_clip(stance, &Motion::Action(pose.action), BodyPose::Idle),
    ));
    let body = model.dressed(&appearance::look(
        &content,
        &dressed.appearance,
        &dressed.worn,
    ));
    let props = view_stage::props(&content, model, model.hands(), &dressed.hands);
    let view_key = format!("preview:{table}/{key}");
    let mut state = editor
        .views
        .preview
        .stages
        .remove(&view_key)
        .unwrap_or_else(|| StageState::framing(model.hitbox().height.0 * 1.1));
    let width = ui.available_width();
    let turntable = view_stage::turntable(
        editor,
        ui,
        &view_key,
        Vec2::new(width, width * 1.1),
        &mut state,
        Pictured::Stage,
    );
    editor.views.preview.stages.insert(view_key, state);
    let Some(turntable) = turntable else {
        return;
    };
    if let Some(plate) = &dressed.plate {
        plate::draw_label(
            ui,
            turntable.rect.center_top() + Vec2::new(0.0, 28.0),
            plate,
        );
    }
    let held = (!pose.playing).then_some(Seconds(0.0));
    let standing = view_stage::standing(body, clip, held, Vec::new(), props);
    turntable.stand(
        editor,
        ui,
        vec![standing],
        view_stage::StageLight::default(),
    );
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

fn dressed(content: &Content, table: &str, key: &str, show_equipment: bool) -> Option<Dressed> {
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
            let npc = content.by_path::<NpcDef>(key)?.get(content);
            let appearance = npc.appearance(content);
            let model = ActorModel::loaded(content, appearance.body)?;
            let hostile = attitude(content, key, npc) == Some(true);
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
    if !content.has_built::<Scripts>() {
        return;
    }
    let parties = Parties::of(content, content.built::<Scripts>());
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
                &parties,
                quest,
                Belongings::default(),
                plate,
            );
        });
    });
}

fn attitude(content: &Content, key: &str, npc: &NpcDef) -> Option<bool> {
    if !content.has_built::<Scripts>() {
        return None;
    }
    let scripts = content.built::<Scripts>();
    let mut friendly = false;
    for (index, module) in npc.modules.iter().enumerate() {
        if !matches!(module, NpcModule::Script(_)) {
            continue;
        }
        let pointer = format!("/{MODULES}/{index}");
        let Some(bound) = panel::owner_row(content, NpcDef::TABLE, key, &pointer) else {
            continue;
        };
        for reach in scripts.may_do(bound.row).reaches {
            if reach.is::<TurnsHostile>() {
                return Some(true);
            }
            if reach.is::<TurnsFriendly>() {
                friendly = true;
            }
        }
    }
    friendly.then_some(false)
}

/// The model a new character of the game begins as.
pub(crate) fn starting_body(content: &Content) -> String {
    let settings = content.built::<GameSettings>();
    let class = settings.player.first_class().get(content);
    let look = class.look.resolve(content);
    look.body.path(content).to_owned()
}
