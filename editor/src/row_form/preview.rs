use engine::core::content::{Content, ContentFile};
use engine::core::geometry::Capsule;
use engine::core::math::Offset;
use engine::core::units::{Meters, Seconds};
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
use ui::controls;
use ui::egui::{Ui, Vec2};
use ui::glyph::{self, Mark};
use ui::theme;

use super::built;
use super::grounds::{self, GroundPreview, PreviewLight};
use super::reads;
use super::styles;
use crate::app::Editor;
use crate::does::run;
use crate::forms::FormState;
use crate::play;
use crate::shell;
use crate::stage::live::TARGET_REACH;
use crate::stage::{self, Scenario, Scene};
use crate::thumbs::ProjectImages;
use crate::views::area::viewport::{StageClip, StandingActor};
use crate::views::character;
use crate::views::not_shown;
use crate::views::preview_face::PreviewFace;
use crate::views::rounds::{Round, RoundTakes, Rounds};
use crate::views::stage::{self as view_stage, StageState};
use crate::views::world;

pub struct RowPreviewState {
    pub action: Action,
    pub playing: bool,
    round: Round,
    takes: Option<RoundTakes>,
    /// The body a status is shown on; whoever is played as until one is picked.
    pub status_body: Option<String>,
    /// What the preview of a skill shows of it.
    pub skill_face: PreviewFace,
    /// The turntable of each actor row shown, by the row.
    pub stages: HashMap<String, StageState>,
    /// The light a liquid's and a terrain's previews are drawn under.
    pub light: PreviewLight,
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
            playing: true,
            round: Round::default(),
            takes: None,
            status_body: None,
            skill_face: PreviewFace::Model,
            stages: HashMap::new(),
            light: PreviewLight::default(),
            ground: GroundPreview::default(),
            made_of: None,
            show_equipment: true,
        }
    }
}

impl RowPreviewState {
    fn is_over(&self, rounds: Rounds) -> bool {
        let takes = self.takes.filter(|_| self.playing);
        takes.is_some_and(|takes| self.round.is_held_at_its_end(rounds, takes))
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

/// Heads the preview of a thing of `table`.
pub(super) fn heading(editor: &mut Editor, ui: &mut Ui, table: &str) {
    if table == SkillDef::TABLE {
        editor.views.preview.skill_face.heading(ui);
    } else {
        shell::preview_heading(ui);
    }
}

/// The row as the game shows it, beside its form: the actor, item or quest card it stands for, a
/// status effect on an actor, a skill used over and over.
pub fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    let size = actor_stage_size(ui);
    run::seen(editor, ui, (table, key), size, |editor, ui| {
        at_rest(editor, ui, table, key);
    });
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
    if table == TestCharacterDef::TABLE {
        character::preview_extras(editor, ui, key);
    }
    if matches!(table, NpcDef::TABLE | ClassDef::TABLE | BodyDef::TABLE) {
        ui.horizontal(|ui| {
            let rounds = editor.views.toggles.rounds;
            let state = &mut editor.views.preview;
            let was = state.action;
            controls::combo("preview-action")
                .selected_text(state.action.as_ref())
                .width(80.0)
                .show_ui(ui, |ui| {
                    for &action in Action::VARIANTS {
                        ui.selectable_value(&mut state.action, action, action.as_ref());
                    }
                });
            if state.action != was {
                state.round = Round::default();
            }
            let over = state.is_over(rounds);
            let (mark, word) = if state.playing && !over {
                (Mark::Pause, "Pause")
            } else {
                (Mark::Play, "Play")
            };
            if glyph::button(ui, mark, 14.0, theme::TEXT, word).clicked() {
                state.playing = !state.playing || over;
                if over {
                    state.round.begin(Seconds(0.0));
                }
            }
            if Motion::Action(state.action).once() {
                editor.views.toggles.rounds.options(ui);
            }
        });
        if editor.views.preview.playing {
            ui.ctx().request_repaint();
        }
    }
}

/// A status effect on one actor of the designer's choosing, put on, held and taken off over and
/// over in a game world that plays it out for real.
fn show_status(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        let size = crate::stage::size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(effect) = content.by_path::<StatusEffectDef>(key) else {
        let size = crate::stage::size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let bodies = content.table::<BodyDef>().paths().iter();
    let bodies: Vec<(String, String)> = bodies
        .map(|path| (path.clone(), editor.name_of(path)))
        .collect();
    let played = play::played_body(editor, &content);
    let picked = editor.views.preview.status_body.clone();
    let mut chosen = picked.unwrap_or(played);
    let called = bodies.iter().find(|(path, _)| *path == chosen);
    let called = called.map_or("", |(_, name)| name.as_str()).to_owned();
    if let Some(body) = content.by_path::<BodyDef>(&chosen) {
        let setup = run::setup_of(editor, ui, StatusEffectDef::TABLE, key);
        let hour = setup.map(|setup| setup.game_hour);
        let scene = Scene::Live(Scenario::Status { body, effect }, hour);
        stage::show(editor, ui, &format!("status_effect/{key}"), scene);
        ui.horizontal(|ui| editor.views.toggles.rounds.options(ui));
    } else {
        ui.label(theme::warn("Pick a body to show the status on"));
    }
    ui.horizontal_wrapped(|ui| {
        controls::combo("preview-status-body")
            .selected_text(called)
            .width(160.0)
            .show_ui(ui, |ui| {
                for (path, name) in &bodies {
                    let picked = ui.selectable_value(&mut chosen, path.clone(), name);
                    if picked.clicked() {
                        editor.views.preview.status_body = Some(path.clone());
                    }
                }
            });
    });
}

/// A skill as its card, or used on a loop by a character set up to use it, at whatever it targets,
/// in a game world that plays each use out for real.
fn show_skill(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        let size = crate::stage::size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(skill) = content.by_path::<SkillDef>(key) else {
        let size = crate::stage::size(ui);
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
            let setup = run::setup_of(editor, ui, SkillDef::TABLE, key);
            let hour = setup.map(|setup| setup.game_hour);
            let scene = Scene::Live(Scenario::Skill { skill }, hour);
            stage::show(editor, ui, &format!("skill/{key}"), scene);
            if !skill.is_passive(&content) {
                ui.horizontal(|ui| editor.views.toggles.rounds.options(ui));
            }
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
    let setup = run::setup_of(editor, ui, table, key);
    let show_equipment = editor.views.preview.show_equipment;
    let Some(dressed) = dressed_as(&content, table, key, show_equipment) else {
        let size = actor_stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let Some(model) = ActorModel::loaded(&content, dressed.appearance.body) else {
        let size = actor_stage_size(ui);
        not_shown(editor, ui, key, size);
        return;
    };
    let stance = stance::of_hands(&content, &dressed.hands);
    let motion = Motion::Action(editor.views.preview.action);
    let resolved = model.resolve(stance, &motion, BodyPose::Idle, 0);
    let clip = Some(StageClip::played(model.rig(), resolved.played));
    let rounds = editor.views.toggles.rounds;
    let state = &mut editor.views.preview;
    let held = if motion.once() {
        let takes = RoundTakes::just(resolved.length);
        state.takes = Some(takes);
        if state.playing {
            let dt = Seconds(ui.input(|input| input.stable_dt));
            state.round.advance(rounds, takes, dt);
        }
        Some(state.round.within(takes.lasts))
    } else {
        state.takes = None;
        (!state.playing).then_some(Seconds(0.0))
    };
    let props = view_stage::props(&content, model, model.hands(), &dressed.hands);
    let picked = setup.as_ref().and_then(|setup| setup.character.as_deref());
    let beside = picked.and_then(|key| dressed_as(&content, TestCharacterDef::TABLE, key, true));
    let view_key = match beside {
        Some(_) => format!("preview:{table}/{key} with someone"),
        None => format!("preview:{table}/{key}"),
    };
    let mut state = editor
        .views
        .preview
        .stages
        .remove(&view_key)
        .unwrap_or_else(|| {
            let of_it = dressed.appearance.hitbox(&content).0;
            let Some(beside) = &beside else {
                return StageState::framing_body(of_it, model.hovers());
            };
            let of_them = beside.appearance.hitbox(&content).0;
            let both = Capsule {
                radius: Meters(TARGET_REACH / 2.0 + of_it.radius.0.max(of_them.radius.0)),
                height: Meters(of_it.height.0.max(of_them.height.0)),
            };
            StageState::framing_body(both, model.hovers())
        });
    let size = actor_stage_size(ui);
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
    let mut standing = view_stage::standing(&content, look, clip, held, Vec::new(), props);
    let mut cast = Vec::new();
    if let Some(mut other) = beside.and_then(|beside| beside.idling(&content)) {
        standing.place.at += Offset::new(-TARGET_REACH / 2.0, 0.0);
        other.place.at += Offset::new(TARGET_REACH / 2.0, 0.0);
        cast.push(other);
    }
    cast.push(standing);
    let lit = view_stage::StageLight {
        hour: setup.map(|setup| setup.game_hour),
        ..view_stage::StageLight::default()
    };
    turntable.stand(editor, ui, cast, lit);
}

/// How large the stage of an actor is in `ui`.
fn actor_stage_size(ui: &Ui) -> Vec2 {
    let width = ui.available_width();
    Vec2::new(width, width * 1.1)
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

impl Dressed {
    /// It standing idle in the middle of a stage, holding what it holds.
    fn idling(&self, content: &Content) -> Option<StandingActor> {
        let model = ActorModel::loaded(content, self.appearance.body)?;
        let stance = stance::of_hands(content, &self.hands);
        let idle = model.standing_clip(stance, &Motion::Action(Action::Idle), BodyPose::Idle);
        let clip = Some(StageClip::played(model.rig(), idle));
        let props = view_stage::props(content, model, model.hands(), &self.hands);
        let look = (&self.appearance, &self.worn);
        Some(view_stage::standing(
            content,
            look,
            clip,
            None,
            Vec::new(),
            props,
        ))
    }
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
