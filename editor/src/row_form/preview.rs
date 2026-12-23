use engine::core::audio::playback::SfxDef;
use engine::core::content::{Content, ContentFile, MODULES, NamedContent};
use engine::core::units::{Degrees, Meters, Seconds};
use engine::systems::area::prop::Footprint;
use engine::systems::area::{AreaModuleKind, Pictured, TerrainDef};
use engine::systems::movement::Bodies;
use engine::systems::resource::ResourceDef;
use engine::systems::{GameSettings, messages};
use std::collections::{BTreeMap, HashMap};

use engine::core::script::Scripts;
use engine::systems::actor::MaterialDef;
use engine::systems::actor::model::{ActorModel, ModelDef};
use engine::systems::actor::plate::{self, PlateLabel};
use engine::systems::actor::preset::ModelPresetDef;
use engine::systems::actor::skeleton::{Colours, EquipmentSlot, TintName};
use engine::systems::actor::stance::{self, HandIndex};
use engine::systems::actor::{Action, Appearance, Motion, Pose as BodyPose, appearance, held};
use engine::systems::class::{ClassDef, ClassId};
use engine::systems::equipment::{self, Belongings, Equipment};
use engine::systems::item::card::CardLook;
use engine::systems::item::{ItemId, ItemStack};
use engine::systems::liquid::LiquidDef;
use engine::systems::npc::summon::{TurnsFriendly, TurnsHostile};
use engine::systems::npc::{NpcDef, NpcModule};
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::quest::card::{QuestCardLook, QuestMoment};
use engine::systems::quest::{self, Parties, QuestDef};
use engine::systems::skill::SkillDef;
use engine::systems::status::StatusEffectDef;
use strum::VariantArray;
use ui::egui::{self, Ui, Vec2};
use ui::face;
use ui::glyph::{self, Mark};
use ui::sheet;
use ui::theme;
use ui::{chip, controls};

use super::grounds::{self, PreviewLight};
use super::quests::quest_parties_sections;
use super::reads;
use super::styles;
use crate::app::Editor;
use crate::forms::FormState;
use crate::stage::{self, Scenario, Scene};
use crate::tabs::shown_path;
use crate::thumbs::{FULL_UV, ProjectImages};
use crate::views::area::overlays::module_color;
use crate::views::area::shapes::draw_footprint;
use crate::views::area::viewport::StageClip;
use crate::views::character;
use crate::views::script::panel;
use crate::views::stage::{self as view_stage, StageState};

pub struct RowPreviewState {
    pub action: Action,
    pub playing: bool,
    pub started: f64,
    /// The model a status effect is shown on; the player's until one is picked.
    pub status_model: Option<String>,
    pub status_applied: bool,
    /// The turntable of each actor row shown, by the row.
    pub stages: HashMap<String, StageState>,
    /// The light a liquid's and a terrain's previews are drawn under.
    pub light: PreviewLight,
    /// The liquid file a terrain is previewed under, once one is picked.
    pub under: Option<String>,
    /// Whether a test character is shown in what it wears and holds.
    pub show_equipment: bool,
}

impl Default for RowPreviewState {
    fn default() -> RowPreviewState {
        RowPreviewState {
            action: Action::Idle,
            playing: true,
            started: 0.0,
            status_model: None,
            status_applied: false,
            stages: HashMap::new(),
            light: PreviewLight::default(),
            under: None,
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
            | ModelDef::TABLE
            | QuestDef::TABLE
            | TestCharacterDef::TABLE
            | StatusEffectDef::TABLE
            | SkillDef::TABLE
            | ResourceDef::TABLE
            | MaterialDef::TABLE
            | LiquidDef::TABLE
            | TerrainDef::TABLE
            | SfxDef::TABLE
    )
}

/// The row as the game shows it, beside its form: the actor, item or quest card it stands for, a
/// status effect on an actor, a skill cast over and over.
pub fn show(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str) {
    match table {
        StatusEffectDef::TABLE => return show_status(editor, ui, key),
        SkillDef::TABLE => return show_skill(editor, ui, key),
        SfxDef::TABLE => return super::usages::show_usages_grouped(editor, ui, key),
        MaterialDef::TABLE => return show_material(editor, ui, key),
        ResourceDef::TABLE => return show_resource(editor, ui, key),
        LiquidDef::TABLE => return grounds::show_liquid(editor, ui, key),
        TerrainDef::TABLE => return grounds::show_terrain(editor, ui, key),
        _ => {}
    }
    let now = ui.input(|i| i.time);
    let state = &editor.views.preview;
    let pose = Pose {
        action: state.action,
        playing: state.playing,
    };
    draw_preview(editor, ui, table, key, &pose);
    if table == QuestDef::TABLE {
        quest_parties_sections(editor, ui, key);
    }
    if table == TestCharacterDef::TABLE {
        character::preview_extras(editor, ui, key);
    }
    if matches!(
        table,
        NpcDef::TABLE | ClassDef::TABLE | ModelDef::TABLE | ModelPresetDef::TABLE
    ) {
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

/// A resource as it stands in the game: its prop under the plate a full one wears, ringed as far
/// out as its workers stand, and what a full one comes to.
fn show_resource(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview stands once the content loads"));
        return;
    };
    let Some(id) = content.by_path::<ResourceDef>(key) else {
        ui.label(theme::muted("the preview stands once the row loads"));
        return;
    };
    let def = id.get(&content);
    let body = def.look.get(&content).body(&content);
    let reach = Bodies::of(&content).map(|bodies| Meters(body.radius.0 + bodies.spacing().0));
    let view_key = format!("preview:{}/{key}", ResourceDef::TABLE);
    let mut state = editor
        .views
        .preview
        .stages
        .remove(&view_key)
        .unwrap_or_else(|| {
            StageState::framing(
                body.height
                    .0
                    .max(reach.map_or(body.radius.0, |reach| reach.0)),
            )
        });
    let width = ui.available_width();
    let turntable = view_stage::turntable(
        editor,
        ui,
        &view_key,
        Vec2::new(width, width * 0.8),
        &mut state,
        Pictured::Prop(def.look),
    );
    editor.views.preview.stages.insert(view_key, state);
    if let Some(turntable) = turntable {
        if let Some(radius) = reach {
            draw_footprint(
                &ui.painter_at(turntable.rect),
                &turntable.canvas,
                &Footprint::Circle { radius },
                view_stage::center(),
                Degrees(0.0),
                1.0,
                egui::Stroke::new(1.0, module_color(AreaModuleKind::Place)),
            );
        }
        plate::draw_label(
            ui,
            turntable.rect.center_top() + Vec2::new(0.0, 28.0),
            &PlateLabel::resource(
                &messages::of(&content).resource,
                &def.name,
                0,
                def.max_occupants,
            ),
        );
        turntable.stand(editor, ui, Vec::new(), view_stage::StageLight::default());
    }
    sheet::section(ui, "a full one");
    for line in resource_summary(&content, def) {
        ui.label(line);
    }
    ui.label(theme::faint(
        "At a gathering speed of 1 and no gathering efficiency. A worker's speed divides the \
         time, and its efficiency is the chance of rolling the drops again.",
    ));
}

/// What a full resource comes to, worked out from its fields: what it gives and spends, how long
/// one worker takes to empty it, the bag room work needs and how far off it is done from.
fn resource_summary(content: &Content, def: &ResourceDef) -> Vec<String> {
    let mut lines: Vec<String> = def
        .drops
        .iter()
        .map(|drop| {
            let name = &drop.item.get(content).name;
            let all = def.quantity * drop.count;
            match drop.chance {
                None => format!("Gives {all} {name}"),
                Some(chance) => format!(
                    "Gives about {:.1} {name}, {}% of the times",
                    all as f32 * chance.0 / 100.0,
                    chance.0
                ),
            }
        })
        .collect();
    lines.extend(def.spends.iter().map(|spent| {
        let all = def.quantity * spent.count;
        format!(
            "Spends {}",
            ItemStack::new(spent.item, all).describe(content)
        )
    }));
    lines.push(format!(
        "Empty after {} s of one worker's work",
        def.quantity as f32 * def.takes.0
    ));
    let mut items: Vec<_> = def.drops.iter().map(|drop| drop.item).collect();
    items.sort_unstable_by_key(|item| item.raw());
    items.dedup();
    lines.push(match items.len() {
        1 => "Work needs room in the bag for 1 kind of item".to_owned(),
        kinds => format!("Work needs room in the bag for {kinds} kinds of item"),
    });
    if let Some(reach) = def.reach {
        lines.push(format!("Worked from up to {} m off", reach.0));
    }
    lines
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
    let models: Vec<String> = content.table::<ModelDef>().paths().to_vec();
    let state = &mut editor.views.preview;
    let chosen = state
        .status_model
        .get_or_insert_with(|| starting_model(&content));
    ui.horizontal_wrapped(|ui| {
        controls::combo("preview-status-model")
            .selected_text(face::mono(chosen.as_str()).size(13.0))
            .width(160.0)
            .show_ui(ui, |ui| {
                for candidate in &models {
                    ui.selectable_value(chosen, candidate.clone(), candidate);
                }
            });
        let label = if state.status_applied {
            "remove status effect"
        } else {
            "apply status effect"
        };
        if controls::button(ui, label).clicked() {
            state.status_applied = !state.status_applied;
        }
    });
    let Some(model) = content.by_path::<ModelDef>(chosen) else {
        ui.label(theme::warn("pick a model to show the effect on"));
        return;
    };
    let scene = Scene::Live(Scenario::Status {
        model,
        effect,
        applied: state.status_applied,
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

/// A material as the game paints it in its skeleton's colours, and the tint each channel of its
/// masks paints.
fn show_material(editor: &mut Editor, ui: &mut Ui, key: &str) {
    let Some(content) = editor.loaded() else {
        ui.label(theme::muted("the preview paints once the content loads"));
        return;
    };
    let Some(material) = content.by_path::<MaterialDef>(key) else {
        ui.label(theme::muted("the preview paints once the row loads"));
        return;
    };
    let material = material.get(&content);
    let skeleton = material.skeleton.get(&content);
    let ctx = ui.ctx().clone();
    let Editor { project, form, .. } = &mut *editor;
    let files = &project.as_ref().expect("a project").files;
    let width = ui.available_width();
    let paint = material.paint(skeleton, &Colours::default());
    let finish = content.built::<GameSettings>().look.materials;
    match form.thumbnails.painted(&ctx, files, &paint, finish) {
        Some(painted) => {
            let size = painted.texture.size_vec2();
            ui.image((painted.texture.id(), size * (width / size.x)));
            ui.label(
                theme::faint(format!(
                    "painted in the colours of {}",
                    skeleton.shown_name()
                ))
                .size(12.0),
            );
        }
        None => {
            ui.label(theme::muted("the base or a mask does not read"));
        }
    }
    let colour_of = |tint: &TintName| {
        skeleton
            .tints
            .iter()
            .find(|known| known.name == *tint)
            .map_or(theme::DANGER, |known| known.colour.into())
    };
    for mask in &material.masks {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let thumb = form.thumbnails.image(&ctx, files, mask.image.as_str());
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(56.0), egui::Sense::hover());
            if let Some(thumb) = thumb {
                ui.painter()
                    .image(thumb.texture.id(), rect, FULL_UV, egui::Color32::WHITE);
            }
            ui.vertical(|ui| {
                let mut name = shown_path(mask.image.as_str()).to_owned();
                if mask.inverted {
                    name.push_str(" · inverted");
                }
                ui.label(face::mono(name).size(13.0));
                for (channel, tint) in mask.painting() {
                    chip::swatch(
                        ui,
                        face::mono(format!("{} {tint}", ["r", "g", "b", "a"][channel])).size(12.0),
                        colour_of(tint),
                    );
                }
            });
        });
    }
}

fn draw_preview(editor: &mut Editor, ui: &mut Ui, table: &str, key: &str, pose: &Pose) {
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
        let Some(quest) = content.by_path::<QuestDef>(key) else {
            return;
        };
        let material = quest::card::style_of(&content, quest).material;
        styles::on_stage(staged, ui, &material, |ui| {
            quest_card(ui, &mut images, &content, key);
        });
        return;
    }
    let show_equipment = editor.views.preview.show_equipment;
    let Some(dressed) = dressed(&content, table, key, show_equipment) else {
        ui.label(theme::muted("the preview stands once the row loads"));
        return;
    };
    let Some(model) = ActorModel::loaded(&content, dressed.appearance.model) else {
        ui.label(theme::muted("the preview stands once its model loads"));
        return;
    };
    let stance = stance::of_hands(&content, &dressed.hands);
    let clip = Some(StageClip::played(
        model.skeleton(),
        model.standing_clip(stance, &Motion::Action(pose.action), BodyPose::Idle),
    ));
    let body = model.dressed(
        &content,
        &appearance::look(&content, &dressed.appearance, &dressed.worn),
    );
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
    let appearance = class.get(content).look.resolve(content).clone();
    let model = ActorModel::loaded(content, appearance.model)?;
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
    let bare = |model| Dressed {
        appearance: Appearance::of(model),
        worn: BTreeMap::new(),
        hands: BTreeMap::new(),
        plate: None,
    };
    match table {
        ModelDef::TABLE => Some(bare(content.by_path::<ModelDef>(key)?)),
        ClassDef::TABLE => starting(content, content.by_path::<ClassDef>(key)?),
        ModelPresetDef::TABLE => Some(Dressed {
            appearance: content
                .by_path::<ModelPresetDef>(key)?
                .get(content)
                .0
                .clone(),
            ..bare(content.by_path::<ModelPresetDef>(key)?.get(content).0.model)
        }),
        NpcDef::TABLE => {
            let npc = content.by_path::<NpcDef>(key)?.get(content);
            let model = ActorModel::loaded(content, npc.look(content).model)?;
            let hostile = attitude(content, key, npc) == Some(true);
            Some(Dressed {
                appearance: npc.look(content).clone(),
                worn: BTreeMap::new(),
                hands: held::listed(content, model.hands().len(), &npc.held).hands,
                plate: npc.nameplate().map(|_| PlateLabel::npc(&npc.name, hostile)),
            })
        }
        TestCharacterDef::TABLE => {
            let character = content.by_path::<TestCharacterDef>(key)?.get(content);
            let look = character.look(content).resolve(content);
            let model = ActorModel::loaded(content, look.model)?;
            let equipped: &[ItemId] = if show_equipment {
                character.worn(content)
            } else {
                &[]
            };
            let equipment = Equipment {
                slots: equipment::put_on(content, model, equipped).slots,
            };
            Some(Dressed {
                appearance: look.clone(),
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
pub(crate) fn starting_model(content: &Content) -> String {
    let settings = content.built::<GameSettings>();
    let class = settings.player.first_class().get(content);
    let look = class.look.resolve(content);
    look.model.path(content).to_owned()
}
