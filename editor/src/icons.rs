//! What stands for a file wherever the editor lists one: a picture of what it holds when it has
//! one, or else the icon of its kind.

use engine::core::audio::playback::SfxDef;
use engine::core::babble::{BabbleBankDef, BabbleDef};
use engine::core::card::CardStyleDef;
use engine::core::content::{AssetKind, ImageRef};
use engine::core::content::{ContentFile, SETTINGS_FILE, table_of};
use engine::core::script::ScriptDef;
use engine::core::vfx::VfxDef;
use engine::core::vfx::shader::VfxShaderDef;
use engine::systems::account::RoleDef;
use engine::systems::actor::preset::ModelPresetDef;
use engine::systems::actor::skeleton::SkeletonDef;
use engine::systems::actor::stance::StanceDef;
use engine::systems::actor::{MaterialDef, ModelDef, ModelPartDef};
use engine::systems::area::blueprint::BlueprintDef;
use engine::systems::area::prop::{PropDef, StrewDef};
use engine::systems::area::prop_material::PropMaterialDef;
use engine::systems::area::spawnable::SpawnableDef;
use engine::systems::area::terrain::{SurfaceDef, TerrainDef};
use engine::systems::area::{AreaDef, ClimateDef, LightingDef, SoundscapeDef};
use engine::systems::attention::AttentionDef;
use engine::systems::build::{BuildingStyleDef, ClimbDef, FloorDef, RoofDef, WallDef};
use engine::systems::chat::ChatChannelDef;
use engine::systems::class::ClassDef;
use engine::systems::combat::damage_type::DamageTypeDef;
use engine::systems::command::TerminalCommandDef;
use engine::systems::crafting::RecipeBookDef;
use engine::systems::emote::EmoteDef;
use engine::systems::equipment::category::EquipmentCategoryDef;
use engine::systems::input::map::InputDef;
use engine::systems::interface::{CursorDef, InterfaceIconDef};
use engine::systems::item::rarity::ItemRarityDef;
use engine::systems::item::{ItemDef, ToolTypeDef};
use engine::systems::liquid::LiquidDef;
use engine::systems::memory::MemoryDef;
use engine::systems::messages::Messages;
use engine::systems::mount::MountDef;
use engine::systems::notification::NotificationDef;
use engine::systems::npc::NpcDef;
use engine::systems::player::CharacterDef;
use engine::systems::player::names::WordListDef;
use engine::systems::player::test_character::TestCharacterDef;
use engine::systems::population::PopulationDef;
use engine::systems::quest::QuestDef;
use engine::systems::resource::ResourceDef;
use engine::systems::screen::characters::glyph::GlyphDef;
use engine::systems::shop::ShopDef;
use engine::systems::skill::{SkillDef, SkillTypeDef};
use engine::systems::status::{StatusEffectDef, StatusTypeDef};
use engine::systems::way::WayDef;
use ui::egui;
use ui::egui::{Color32, Painter, Rect, TextureId, Vec2};
use ui::glyph::{Icon, Mark, phosphor};
use ui::ink;
use ui::theme;

use crate::project::files::FolderIndex;
use crate::project::{Project, ProjectFiles};
use crate::thumbs::{self, Thumbnails};

/// The largest picture, in pixels each way, that still reads as an icon; a bigger one leaves its
/// file to its kind's icon.
const PREVIEW_MAX: f32 = 64.0;
/// The largest a picture is, in pixels a side, to be shown whole on a card.
const CARD_PICTURE_MAX: f32 = 512.0;

/// How many pictures a list decodes in one frame, so opening a long list never stalls a frame.
pub(crate) const DECODES_PER_FRAME: u32 = 4;

/// The icon of a kind of file, with a smaller badge on its corner for a kind that is a variant of
/// another, in the colour of its family when it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KindIcon {
    pub icon: Icon,
    pub badge: Option<Icon>,
    pub family: Option<KindFamily>,
    /// Whether a file of the kind may stand in by a picture of its own in place of the icon.
    pub pictured: bool,
}

/// Kinds of content that share a colour: the colour tells a file's family at a glance, its icon
/// the exact kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KindFamily {
    World,
    Characters,
    Items,
    Abilities,
    Story,
    Sound,
    Interface,
}

/// How strongly an icon reads: as itself, or faded with a row or control that is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconTone {
    Normal,
    Dim,
}

impl KindIcon {
    pub(crate) const fn plain(glyph: &'static str) -> KindIcon {
        KindIcon {
            icon: Icon::regular(glyph),
            badge: None,
            family: None,
            pictured: true,
        }
    }

    const fn badged(glyph: &'static str, badge: &'static str) -> KindIcon {
        KindIcon {
            icon: Icon::regular(glyph),
            badge: Some(Icon::fill(badge)),
            family: None,
            pictured: true,
        }
    }

    /// For a kind whose files' pictures say little about them at an icon's size.
    const fn unpictured(self) -> KindIcon {
        KindIcon {
            pictured: false,
            ..self
        }
    }

    const fn in_family(self, family: KindFamily) -> KindIcon {
        KindIcon {
            family: Some(family),
            ..self
        }
    }

    pub fn color(self, tone: IconTone) -> Color32 {
        match (self.family, tone) {
            (Some(family), IconTone::Normal) => family.color(),
            (Some(family), IconTone::Dim) => family.color().gamma_multiply(0.45),
            (None, IconTone::Normal) => theme::MUTED,
            (None, IconTone::Dim) => theme::FAINT,
        }
    }

    pub fn paint(self, painter: &Painter, rect: Rect, tone: IconTone) {
        self.icon.paint(painter, rect, self.color(tone));
        let Some(badge) = self.badge else {
            return;
        };
        let size = rect.width().min(rect.height()) * 0.6;
        let at = rect.right_bottom() - Vec2::splat(size * 0.4);
        painter.circle_filled(at, size * 0.55, ink::CREAM);
        badge.paint(
            painter,
            Rect::from_center_size(at, Vec2::splat(size * 0.85)),
            ink::WAX,
        );
    }
}

impl From<Mark> for KindIcon {
    fn from(mark: Mark) -> KindIcon {
        KindIcon {
            icon: mark.icon(),
            badge: None,
            family: None,
            pictured: true,
        }
    }
}

impl KindFamily {
    pub fn of_table(table: &str) -> Option<KindFamily> {
        Some(match table {
            AreaDef::TABLE
            | LightingDef::TABLE
            | ClimateDef::TABLE
            | SoundscapeDef::TABLE
            | StrewDef::TABLE
            | PopulationDef::TABLE
            | BlueprintDef::TABLE
            | PropDef::TABLE
            | PropMaterialDef::TABLE
            | WallDef::TABLE
            | FloorDef::TABLE
            | RoofDef::TABLE
            | ClimbDef::TABLE
            | WayDef::TABLE
            | BuildingStyleDef::TABLE
            | TerrainDef::TABLE
            | SurfaceDef::TABLE
            | LiquidDef::TABLE
            | ResourceDef::TABLE
            | SpawnableDef::TABLE => KindFamily::World,
            NpcDef::TABLE
            | CharacterDef::TABLE
            | TestCharacterDef::TABLE
            | WordListDef::TABLE
            | ClassDef::TABLE
            | ModelDef::TABLE
            | ModelPresetDef::TABLE
            | ModelPartDef::TABLE
            | MaterialDef::TABLE
            | SkeletonDef::TABLE
            | EmoteDef::TABLE
            | RoleDef::TABLE => KindFamily::Characters,
            ItemDef::TABLE
            | ShopDef::TABLE
            | RecipeBookDef::TABLE
            | StanceDef::TABLE
            | ToolTypeDef::TABLE
            | EquipmentCategoryDef::TABLE
            | ItemRarityDef::TABLE => KindFamily::Items,
            SkillDef::TABLE
            | SkillTypeDef::TABLE
            | DamageTypeDef::TABLE
            | StatusEffectDef::TABLE
            | StatusTypeDef::TABLE
            | MountDef::TABLE
            | VfxDef::TABLE
            | VfxShaderDef::TABLE => KindFamily::Abilities,
            QuestDef::TABLE | MemoryDef::TABLE | NotificationDef::TABLE | ScriptDef::TABLE => {
                KindFamily::Story
            }
            SfxDef::TABLE | BabbleDef::TABLE | BabbleBankDef::TABLE => KindFamily::Sound,
            InputDef::TABLE
            | CursorDef::TABLE
            | InterfaceIconDef::TABLE
            | AttentionDef::TABLE
            | CardStyleDef::TABLE
            | GlyphDef::TABLE
            | ChatChannelDef::TABLE
            | Messages::TABLE
            | TerminalCommandDef::TABLE => KindFamily::Interface,
            _ => return None,
        })
    }

    pub fn color(self) -> Color32 {
        match self {
            KindFamily::World => Color32::from_rgb(0x2F, 0x62, 0xB0),
            KindFamily::Characters => Color32::from_rgb(0x2F, 0x8A, 0x52),
            KindFamily::Items => Color32::from_rgb(0xC0, 0x8A, 0x12),
            KindFamily::Abilities => Color32::from_rgb(0x8A, 0x44, 0xB0),
            KindFamily::Story => Color32::from_rgb(0xB3, 0x40, 0x2A),
            KindFamily::Sound => Color32::from_rgb(0x1F, 0x80, 0x88),
            KindFamily::Interface => Color32::from_rgb(0x5C, 0x68, 0x78),
        }
    }
}

/// The icon of the content files of `table`.
pub fn of_table(table: &str) -> KindIcon {
    let icon = match table {
        AreaDef::TABLE => KindIcon::plain(phosphor::MAP_TRIFOLD),
        LightingDef::TABLE => KindIcon::plain(phosphor::SUN),
        ClimateDef::TABLE => KindIcon::plain(phosphor::CLOUD_SUN),
        SoundscapeDef::TABLE => KindIcon::plain(phosphor::VINYL_RECORD),
        StrewDef::TABLE => KindIcon::plain(phosphor::GRAINS),
        PopulationDef::TABLE => KindIcon::plain(phosphor::PAW_PRINT),
        BlueprintDef::TABLE => KindIcon::plain(phosphor::STAMP),
        PropDef::TABLE => KindIcon::plain(phosphor::TREE).unpictured(),
        PropMaterialDef::TABLE => KindIcon::plain(phosphor::PAINT_BRUSH),
        WallDef::TABLE => KindIcon::plain(phosphor::WALL),
        FloorDef::TABLE => KindIcon::plain(phosphor::CHECKERBOARD),
        RoofDef::TABLE => KindIcon::plain(phosphor::TRIANGLE),
        ClimbDef::TABLE => KindIcon::plain(phosphor::STAIRS),
        WayDef::TABLE => KindIcon::plain(phosphor::ROAD_HORIZON),
        BuildingStyleDef::TABLE => KindIcon::plain(phosphor::HOUSE_LINE),
        TerrainDef::TABLE => KindIcon::plain(phosphor::SQUARES_FOUR).unpictured(),
        SurfaceDef::TABLE => KindIcon::plain(phosphor::FOOTPRINTS),
        LiquidDef::TABLE => KindIcon::plain(phosphor::WAVES).unpictured(),
        NpcDef::TABLE => KindIcon::plain(phosphor::ROBOT).unpictured(),
        CharacterDef::TABLE => KindIcon::plain(phosphor::USER).unpictured(),
        TestCharacterDef::TABLE => KindIcon::badged(phosphor::USER, phosphor::FLASK),
        ClassDef::TABLE => KindIcon::plain(phosphor::SHIELD_STAR),
        WordListDef::TABLE => KindIcon::plain(phosphor::PROHIBIT).unpictured(),
        GlyphDef::TABLE => KindIcon::plain(phosphor::CIRCLE_DASHED).unpictured(),
        ModelDef::TABLE => KindIcon::plain(phosphor::PERSON_ARMS_SPREAD).unpictured(),
        ModelPresetDef::TABLE => KindIcon::plain(phosphor::COAT_HANGER).unpictured(),
        ModelPartDef::TABLE => KindIcon::plain(phosphor::PUZZLE_PIECE).unpictured(),
        MaterialDef::TABLE => KindIcon::plain(phosphor::PALETTE).unpictured(),
        SkeletonDef::TABLE => KindIcon::plain(phosphor::BONE).unpictured(),
        StanceDef::TABLE => KindIcon::plain(phosphor::HAND_FIST),
        EmoteDef::TABLE => KindIcon::plain(phosphor::HAND_WAVING),
        ItemDef::TABLE => KindIcon::plain(phosphor::BACKPACK),
        ToolTypeDef::TABLE => KindIcon::plain(phosphor::TOOLBOX),
        EquipmentCategoryDef::TABLE => KindIcon::plain(phosphor::SWORD),
        ItemRarityDef::TABLE => KindIcon::plain(phosphor::SPARKLE).unpictured(),
        CardStyleDef::TABLE => KindIcon::plain(phosphor::CARDS).unpictured(),
        ResourceDef::TABLE => KindIcon::plain(phosphor::DIAMOND).unpictured(),
        SpawnableDef::TABLE => KindIcon::plain(phosphor::TENT),
        SkillDef::TABLE => KindIcon::plain(phosphor::LIGHTNING),
        SkillTypeDef::TABLE => KindIcon::badged(phosphor::LIGHTNING, phosphor::TAG),
        DamageTypeDef::TABLE => KindIcon::plain(phosphor::FIRE),
        StatusEffectDef::TABLE => KindIcon::plain(phosphor::HEARTBEAT),
        StatusTypeDef::TABLE => KindIcon::badged(phosphor::HEARTBEAT, phosphor::TAG),
        MountDef::TABLE => KindIcon::plain(phosphor::HORSE).unpictured(),
        QuestDef::TABLE => KindIcon::plain(phosphor::SCROLL),
        ShopDef::TABLE => KindIcon::plain(phosphor::STOREFRONT),
        RecipeBookDef::TABLE => KindIcon::plain(phosphor::BOOK_OPEN_TEXT),
        MemoryDef::TABLE => KindIcon::plain(phosphor::BRAIN),
        NotificationDef::TABLE => KindIcon::plain(phosphor::BELL_RINGING),
        ScriptDef::TABLE => KindIcon::plain(phosphor::TREE_STRUCTURE),
        InputDef::TABLE => KindIcon::plain(phosphor::KEYBOARD),
        CursorDef::TABLE => KindIcon::plain(phosphor::CURSOR),
        InterfaceIconDef::TABLE => KindIcon::plain(phosphor::APP_WINDOW),
        AttentionDef::TABLE => KindIcon::plain(phosphor::SEAL_WARNING),
        ChatChannelDef::TABLE => KindIcon::plain(phosphor::CHAT_CIRCLE),
        Messages::TABLE => KindIcon::plain(phosphor::TRANSLATE),
        TerminalCommandDef::TABLE => KindIcon::plain(phosphor::TERMINAL_WINDOW),
        RoleDef::TABLE => KindIcon::plain(phosphor::CROWN),
        SfxDef::TABLE => KindIcon::plain(phosphor::SPEAKER_HIGH),
        BabbleDef::TABLE => KindIcon::plain(phosphor::WAVEFORM),
        BabbleBankDef::TABLE => KindIcon::plain(phosphor::CHATS),
        VfxDef::TABLE => KindIcon::plain(phosphor::SPARKLE),
        VfxShaderDef::TABLE => KindIcon::plain(phosphor::MAGIC_WAND),
        _ => FILE,
    };
    match KindFamily::of_table(table) {
        Some(family) => icon.in_family(family),
        None => icon,
    }
}

/// The icon of the file at `path` in the game folder, by what kind of file it is.
pub(crate) fn of_file(index: &FolderIndex, path: &str) -> KindIcon {
    if path == SETTINGS_FILE {
        return KindIcon::from(Mark::Settings);
    }
    if index.folders.contains(path) {
        return KindIcon::from(Mark::Folder);
    }
    if index.notes.contains(path) {
        return NOTE;
    }
    if index.media.contains(path) {
        return of_media(path);
    }
    if index.other.contains(path) {
        return FILE;
    }
    table_of(path).map_or(FILE, of_table)
}

/// The icon of a media file, by its kind.
pub(crate) fn of_media(path: &str) -> KindIcon {
    AssetKind::of(path).map_or(FILE, of_media_kind)
}

pub(crate) fn of_media_kind(kind: AssetKind) -> KindIcon {
    match kind {
        AssetKind::Image => IMAGE,
        AssetKind::Audio => KindIcon::plain(phosphor::FILE_AUDIO),
        AssetKind::Model => KindIcon::plain(phosphor::DIAMOND).unpictured(),
    }
}

pub const FILE: KindIcon = KindIcon::plain(phosphor::FILE);
pub const NOTE: KindIcon = KindIcon::plain(phosphor::NOTE);
pub(crate) const IMAGE: KindIcon = KindIcon::plain(phosphor::IMAGE);
pub const TABLE: KindIcon = KindIcon::plain(phosphor::TABLE);

/// The picture a file is known by: the picture itself for an image, or a content file's icon or
/// image.
pub struct FilePicture {
    pub path: String,
}

pub(crate) fn picture_of(project: &Project, path: &str) -> Option<FilePicture> {
    if AssetKind::of(path) == Some(AssetKind::Image) {
        return Some(FilePicture {
            path: path.to_owned(),
        });
    }
    let whole = |image: &ImageRef| {
        Some(FilePicture {
            path: image.as_str().to_owned(),
        })
    };
    let table = table_of(path)?;
    if !of_table(table).pictured {
        return None;
    }
    match table {
        ItemDef::TABLE => whole(&project.read::<ItemDef>(path).ok()?.icon),
        SkillDef::TABLE => whole(&project.read::<SkillDef>(path).ok()?.icon),
        AttentionDef::TABLE => whole(&project.read::<AttentionDef>(path).ok()?.icon),
        InterfaceIconDef::TABLE => whole(&project.read::<InterfaceIconDef>(path).ok()?.image),
        CursorDef::TABLE => whole(&project.read::<CursorDef>(path).ok()?.image),
        _ => None,
    }
}

/// A picture ready to draw: which part of which texture, and its own size in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PictureTexture {
    pub texture: TextureId,
    pub uv: Rect,
    pub size: Vec2,
}

impl PictureTexture {
    /// Draws the picture as large as fits in `rect`, centred, its pixels kept square.
    pub fn paint(self, painter: &Painter, rect: Rect) {
        painter.image(self.texture, self.fit(rect), self.uv, Color32::WHITE);
    }

    /// The rect the picture is drawn in to fit in `rect`.
    pub fn fit(self, rect: Rect) -> Rect {
        let scale = (rect.width() / self.size.x).min(rect.height() / self.size.y);
        Rect::from_center_size(rect.center(), self.size * scale)
    }

    fn small(self) -> bool {
        self.size.x <= PREVIEW_MAX && self.size.y <= PREVIEW_MAX
    }
}

/// The picture of the file at `path` at any size, decoded within `budget`.
pub fn picture(
    ctx: &egui::Context,
    thumbnails: &mut Thumbnails,
    project: &Project,
    path: &str,
    budget: &mut u32,
) -> Option<PictureTexture> {
    let picture = picture_of(project, path)?;
    shown(ctx, thumbnails, &project.files, &picture, budget)
}

/// The picture of the file at `path`, when it is small enough to stand in for its kind's icon.
pub fn preview(
    ctx: &egui::Context,
    thumbnails: &mut Thumbnails,
    project: &Project,
    path: &str,
    budget: &mut u32,
) -> Option<PictureTexture> {
    let files = &project.files;
    let picture = picture_of(project, path)?;
    let small = thumbnails
        .dimensions(files, &picture.path)
        .is_some_and(|[w, h]| w as f32 <= PREVIEW_MAX && h as f32 <= PREVIEW_MAX);
    if !small {
        return None;
    }
    shown(ctx, thumbnails, files, &picture, budget).filter(|preview| preview.small())
}

/// The picture of the file at `path` as a list shows it: whole where it is small enough to be, or
/// where the list shows pictures `large`, and otherwise cut down to an icon.
pub(crate) fn listed(
    ctx: &egui::Context,
    thumbnails: &mut Thumbnails,
    project: &Project,
    path: &str,
    large: bool,
    budget: &mut u32,
) -> Option<PictureTexture> {
    let files = &project.files;
    let picture = picture_of(project, path)?;
    let most = if large { CARD_PICTURE_MAX } else { PREVIEW_MAX };
    let whole = thumbnails
        .dimensions(files, &picture.path)
        .is_some_and(|[w, h]| w as f32 <= most && h as f32 <= most);
    if whole {
        return shown(ctx, thumbnails, files, &picture, budget);
    }
    let icon = thumbnails.icon(ctx, files, &picture.path, budget)?;
    Some(PictureTexture {
        texture: icon.texture.id(),
        uv: thumbs::FULL_UV,
        size: icon.texture.size_vec2(),
    })
}

pub(crate) fn has_pictures(table: &str) -> bool {
    [
        ItemDef::TABLE,
        SkillDef::TABLE,
        AttentionDef::TABLE,
        InterfaceIconDef::TABLE,
        CursorDef::TABLE,
    ]
    .contains(&table)
}

/// What stands for the file at `path` in a list: its preview, or else its kind's icon.
pub(crate) fn paint_file(
    painter: &Painter,
    rect: Rect,
    preview: Option<PictureTexture>,
    kind: KindIcon,
    tone: IconTone,
) {
    match preview {
        Some(preview) => preview.paint(painter, rect),
        None => kind.paint(painter, rect, tone),
    }
}

fn shown(
    ctx: &egui::Context,
    thumbnails: &mut Thumbnails,
    files: &ProjectFiles,
    picture: &FilePicture,
    budget: &mut u32,
) -> Option<PictureTexture> {
    let ready = |thumb: thumbs::Thumbnail, uv: Rect, size: Vec2| PictureTexture {
        texture: thumb.texture.id(),
        uv,
        size,
    };
    let thumb = thumbnails.image_within(ctx, files, &picture.path, budget)?;
    let size = Vec2::new(thumb.size[0] as f32, thumb.size[1] as f32);
    Some(ready(thumb, thumbs::FULL_UV, size))
}
