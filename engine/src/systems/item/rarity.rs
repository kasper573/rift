use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::card::{CardFinish, CardWearer};
use crate::core::content::media::ImageSizes;
use crate::core::content::{
    Content, ContentFile, ContentId, FileShape, ImageRef, Loading, NamedContent, RowCheck,
    SchemaMark, called,
};
use crate::core::content::{GameText, NameForms, serial};
use crate::core::math::ColorGradient;
use crate::core::units::Seconds;
use crate::core::vfx::{PlayedVfx, SiteKind, VfxPlay, check_play};

pub type ItemRarityId = ContentId<ItemRarityDef>;

/// The pixels of a rarity's icon: what a slot's pip and a name draw it in.
pub const RARITY_ICON_SIZE: (u32, u32) = (16, 16);

/// How rare an item is, and all that shows it: its place among the game's rarities, from the most
/// common to the rarest, and the icon and colours its items are marked with wherever they show.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemRarityDef {
    /// The rarity's name, as players see it.
    pub name: GameText,
    /// How a text says the name where the name itself doesn't fit its sentence, as where it tells of
    /// several: each form by a word of its own.
    #[serde(default, skip_serializing_if = "NameForms::is_empty")]
    #[schemars(title = "Forms of the name")]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(transform = SchemaMark::Explained.with(true))]
    pub forms: NameForms,
    /// The colours that mark its items wherever they show.
    pub colours: ColorGradient,
    /// The picture that marks its items beside their name, and on the minimap.
    #[schemars(transform = SchemaMark::Blank.with("no icon"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<ImageRef>,
    /// How the cards of its items are dressed. They paint in the rarity's colours, icon and name.
    #[schemars(transform = SchemaMark::Blank.with("a plain card"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card: Option<CardFinish>,
    /// When the name of a dropped item shows.
    #[schemars(extend("default" = DropNaming::default()))]
    #[serde(default, skip_serializing_if = "DropNaming::is_on_key")]
    pub name_shows: DropNaming,
    /// Played over and over on a dropped item for as long as it lies.
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lies_with: Option<VfxPlay>,
    /// Played once on a dropped item as it lands.
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lands_with: Option<VfxPlay>,
    /// Heard once as a dropped item lands, over the item's own sound.
    #[schemars(transform = SchemaMark::Blank.with("only the item's own"))]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(title = "Landing sound")]
    pub lands_sound: Option<SfxId>,
    /// Whether a dropped item is marked on the minimap, with the rarity's icon.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    #[schemars(title = "On the minimap")]
    pub on_minimap: bool,
}

impl ItemRarityDef {
    /// Each effect it plays, and the field that says so.
    fn plays(&self) -> Vec<(&'static str, &VfxPlay)> {
        let plays = [
            ("lies_with", &self.lies_with),
            ("lands_with", &self.lands_with),
        ];
        let plays = plays.into_iter();
        plays
            .filter_map(|(field, play)| Some((field, play.as_ref()?)))
            .collect()
    }

    /// What the card of an item of the rarity paints with, on `ground` behind its picture.
    pub fn wearing(&self, ground: ColorGradient) -> CardWearer<'_> {
        CardWearer {
            ground,
            keeps_ground: true,
            colours: self.colours,
            icon: self.icon.as_ref(),
            label: Some(&self.name),
        }
    }
}

impl ItemRarityId {
    /// Its place among the game's rarities, the rarest highest.
    pub fn rank(self, content: &Content) -> RarityRank {
        let listed = content.table::<ItemRarityDef>().listed_at(self);
        RarityRank(listed.map_or(0, |place| place.index as u32) + 1)
    }
}

/// When a dropped item is named without being asked: in a file a word, or how many seconds from the
/// moment it lands.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DropNaming {
    #[schemars(title = "By a rule")]
    Rule(DropNamingRule),
    /// For so long from the moment it lands.
    #[schemars(title = "For a while")]
    For(Seconds),
}

#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[schemars(transform = called(&[("on_key", "when asked for"), ("always", "always")]))]
#[serde(rename_all = "snake_case")]
pub enum DropNamingRule {
    /// Only under the pointer, or when the player asks for names.
    OnKey,
    /// For as long as it lies within reach of the player.
    Always,
}

impl DropNaming {
    pub const ON_KEY: DropNaming = DropNaming::Rule(DropNamingRule::OnKey);
    pub const ALWAYS: DropNaming = DropNaming::Rule(DropNamingRule::Always);

    fn is_on_key(&self) -> bool {
        *self == DropNaming::ON_KEY
    }
}

impl Default for DropNaming {
    fn default() -> DropNaming {
        DropNaming::ON_KEY
    }
}

/// How rare an item is as a number, counted from one: what a player's own settings keep.
#[derive(
    JsonSchema,
    Serialize,
    Deserialize,
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
)]
pub struct RarityRank(pub u32);

impl ContentFile for ItemRarityDef {
    const TABLE: &'static str = "rarities";
    const ONE: &'static str = "rarity";
    const SHAPE: FileShape = FileShape::Row;
    const ORDERED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        if let DropNaming::For(seconds) = self.name_shows {
            check.at_least("/name_shows", seconds.0, 0.0, "seconds");
        }
        if self.on_minimap && self.icon.is_none() {
            check.error(
                "/on_minimap",
                "mark without an icon",
                "no icon",
                "an icon, which is its mark on the minimap",
            );
        }
    }
}

impl NamedContent for ItemRarityDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// The effects rarities play, on an item lying on the ground.
pub fn plays(content: &Content) -> Vec<PlayedVfx> {
    let rarities = content.table::<ItemRarityDef>().iter();
    let plays = rarities.flat_map(|(id, rarity)| {
        let by = id.path(content);
        let plays = rarity.plays().into_iter();
        plays.map(move |(_, play)| PlayedVfx::by(by, play.effect, &[SiteKind::Object]))
    });
    plays.collect()
}

/// Every rarity's icon is the size it is drawn, and the vfx it plays take what they are given.
pub fn check_all(loading: &mut Loading) {
    let content = loading.content();
    let sizes = content.built::<ImageSizes>();
    for (id, rarity) in loading.rows::<ItemRarityDef>(&content) {
        let mut check = RowCheck::default();
        if let Some(icon) = &rarity.icon
            && let Some(&size) = sizes.0.get(icon.as_str())
            && size != RARITY_ICON_SIZE
        {
            check.error(
                "/icon",
                "wrong size",
                format!("{} × {} pixels", size.0, size.1),
                format!("{} × {} pixels", RARITY_ICON_SIZE.0, RARITY_ICON_SIZE.1),
            );
        }
        if let Some(card) = &rarity.card {
            let worn = rarity.wearing(ColorGradient::BLANK);
            card.check(&content, "/card", worn, &mut check);
        }
        for (field, play) in rarity.plays() {
            check_play(&content, play, &format!("/{field}"), &mut check);
        }
        loading.row_errors(id, check);
    }
}
