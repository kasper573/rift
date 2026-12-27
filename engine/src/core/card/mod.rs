//! How a card looks, apart from its picture and its words: what content states of it, and what that
//! comes to on the card of whatever wears it.

use bevy::prelude::Resource;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};
use ui::{card, sheet};

use crate::core::content::{
    Content, ContentFile, ContentId, FileShape, GameText, ImageRef, NamedContent, RowCheck,
    SchemaMark, laid_as_group, laid_as_value, serial,
};
use crate::core::math::{ColorGradient, Rgb};
use crate::core::units::{Degrees, Seconds};

pub mod dress;

pub type CardStyleId = ContentId<CardStyleRow>;

/// How a card is dressed, as content states it: what it leaves out is as the style it is based on
/// has it, else as every card has it. It paints in the colours, the icon and the name of whatever
/// wears it, unless it says its own.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = laid_as_group)]
pub struct CardFinish {
    /// The shared style it is drawn in but for what it states itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("a card of its own"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub based_on: Option<CardStyleId>,
    /// The two colours the looks below paint in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("those of whatever wears it"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub colours: Option<ColorGradient>,
    /// The icon the looks below draw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("that of whatever wears it"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub icon: Option<ImageRef>,
    /// The word a banner, a strip or a seal writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("the name of whatever wears it"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(title = "Word")]
    pub label: Option<GameText>,
    /// The two colours behind the picture. The card of an item always has those of its kind.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("those of its kind of card"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(title = "Behind the picture")]
    pub ground: Option<ColorGradient>,
    /// How its corners are cut, and how far from each the cut begins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("rounded, as every panel's"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub corners: Option<CardCorners>,
    /// Whether the icon stands before the name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("where it has an icon that isn't its crest"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    #[schemars(title = "Icon beside the name")]
    pub name_icon: Option<bool>,
    /// The stroke round it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("a thin line of ink"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub border: Option<CardBorder>,
    /// What rises over its top edge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("nothing"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub crest: Option<CardCrest>,
    /// The band the name stands on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("bare paper"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub name_band: Option<CardNameBand>,
    /// Where its label is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("nowhere"))]
    #[schemars(title = "Label")]
    pub label_line: Option<CardLabelLine>,
    /// How far the picture is set in from the frame, with a thin border of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("from edge to edge"))]
    #[schemars(title = "Picture set in by")]
    pub art_margin: Option<CardPoints>,
    /// What the card is made of, and so how it shines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("matte"))]
    pub material: Option<CardMaterial>,
    /// What lies under its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("plain cream"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub paper: Option<CardPaper>,
    /// What lies between the parts of its text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("a plain line"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub dividers: Option<CardDividers>,
    /// How far a glow in its colours spreads round it, in place of its soft shadow.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("a soft shadow"))]
    #[schemars(transform = SchemaMark::Start.with(MOST_GLOW))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub glow: Option<CardPoints>,
}

/// A look several cards share.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CardStyleRow {
    /// What the style is called.
    pub name: String,
    /// How a card in it is dressed.
    pub card: CardFinish,
}

/// The kinds of card, each with two colours of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum CardKind {
    Equipment,
    Usable,
    Resource,
    ActiveSkill,
    PassiveSkill,
    Quest,
}

/// What a card has of whatever wears it, which its finish paints with where it says nothing else.
#[derive(Clone, Copy, Debug)]
pub struct CardWearer<'a> {
    /// Behind the picture.
    pub ground: ColorGradient,
    /// Whether the ground is the kind's whatever the finish says.
    pub keeps_ground: bool,
    pub colours: ColorGradient,
    pub icon: Option<&'a ImageRef>,
    pub label: Option<&'a str>,
}

/// How a card is drawn: every look its finish picks, in the colours, the icon and the word it
/// paints them with.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CardStyleDef {
    /// The colours behind the picture.
    pub ground: ColorGradient,
    /// The two colours the looks paint with.
    pub gradient: ColorGradient,
    /// The icon the looks draw.
    pub icon: Option<ImageRef>,
    /// The word the looks write.
    pub label: Option<String>,
    pub border: CardBorder,
    pub corners: CardCorners,
    pub crest: CardCrest,
    pub name_band: CardNameBand,
    /// Whether the icon stands before the name.
    pub name_icon: bool,
    pub label_line: CardLabelLine,
    /// How far the picture is set in from the frame.
    pub art_margin: Option<CardPoints>,
    pub material: CardMaterial,
    pub paper: CardPaper,
    pub dividers: CardDividers,
    /// How far it glows, where it does.
    pub glow: Option<CardPoints>,
}

impl<'a> CardWearer<'a> {
    /// Something whose card has the two `colours` of its kind, and no icon or word of its own.
    pub fn plain(colours: ColorGradient) -> CardWearer<'a> {
        CardWearer {
            ground: colours,
            keeps_ground: false,
            colours,
            icon: None,
            label: None,
        }
    }
}

impl CardFinish {
    /// The finish with what it leaves out as the style it is based on has it.
    fn whole(&self, content: &Content) -> CardFinish {
        let Some(style) = self.based_on else {
            return self.clone();
        };
        let under = &style.get(content).card;
        macro_rules! laid {
            ($($field:ident),+) => {
                CardFinish {
                    based_on: None,
                    $($field: self.$field.clone().or_else(|| under.$field.clone()),)+
                }
            };
        }
        laid!(
            colours, icon, label, ground, corners, name_icon, border, crest, name_band, label_line,
            art_margin, material, paper, dividers, glow
        )
    }

    /// Refuses, under `pointer`, looks beyond their measures, and with `worn` those that paint with
    /// what neither the finish nor whatever wears it has.
    pub fn check(&self, content: &Content, pointer: &str, worn: CardWearer, check: &mut RowCheck) {
        let style = CardStyleDef::of(content, Some(self), worn);
        style.check_measures(pointer, check);
        let written = style.needs().contains(&("label_line", StyleNeed::Label))
            || style.crest == CardCrest::Banner;
        if let Some(label) = style.label.as_ref().filter(|_| written) {
            check.text(format!("{pointer}/label"), label, 1, MOST_LABEL);
        }
        for (field, need) in style.needs() {
            let (has, found, expected) = match need {
                StyleNeed::Icon => (
                    style.icon.is_some(),
                    "no icon",
                    "an icon, which this look draws",
                ),
                StyleNeed::Label => (
                    style.label.is_some(),
                    "no label",
                    "a label, which this look writes",
                ),
            };
            if !has {
                check.error(
                    format!("{pointer}/{field}"),
                    "look without what it paints with",
                    found,
                    expected,
                );
            }
        }
    }
}

impl CardStyleDef {
    /// How the card of `worn` is drawn, finished as `finish` says, or plainly.
    pub fn of(content: &Content, finish: Option<&CardFinish>, worn: CardWearer) -> CardStyleDef {
        CardStyleDef::dressed(
            finish.map_or_else(CardFinish::default, |finish| finish.whole(content)),
            worn,
        )
    }

    fn dressed(finish: CardFinish, worn: CardWearer) -> CardStyleDef {
        let icon = finish.icon.or_else(|| worn.icon.cloned());
        let crest = finish.crest.unwrap_or_default();
        let name_icon = icon.is_some() && !matches!(crest, CardCrest::Icon { .. });
        CardStyleDef {
            ground: finish
                .ground
                .filter(|_| !worn.keeps_ground)
                .unwrap_or(worn.ground),
            gradient: finish.colours.unwrap_or(worn.colours),
            label: (finish.label.map(String::from)).or_else(|| worn.label.map(str::to_owned)),
            border: finish.border.unwrap_or_default(),
            corners: finish.corners.unwrap_or_default(),
            name_band: finish.name_band.unwrap_or_default(),
            name_icon: finish.name_icon.unwrap_or(name_icon),
            label_line: finish.label_line.unwrap_or_default(),
            art_margin: finish.art_margin.filter(|margin| margin.0 > 0.0),
            material: finish.material.unwrap_or_default(),
            paper: finish.paper.unwrap_or_default(),
            dividers: finish.dividers.unwrap_or_default(),
            glow: finish.glow,
            icon,
            crest,
        }
    }
}

impl ContentFile for CardStyleRow {
    const TABLE: &'static str = "card_styles";
    const ONE: &'static str = "card_style";
    const SHAPE: FileShape = FileShape::Row;

    fn check(&self, check: &mut RowCheck) {
        check.text("/name", &self.name, 1, 40);
        if self.card.based_on.is_some() {
            check.error(
                "/card/based_on",
                "style based on another",
                "a card style is based on nothing",
                "every look stated here",
            );
        }
        self.card.check_stated("/card", check);
    }
}

impl NamedContent for CardStyleRow {
    const READ: bool = false;

    fn shown_name(&self) -> &str {
        &self.name
    }
}

/// A length on a card, in the points the interface is drawn in.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct CardPoints(pub f32);

/// The stroke round a card.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub enum CardBorder {
    /// A thin line of ink.
    #[default]
    Ink,
    /// A stroke in the gradient along the card's edge.
    Gradient {
        /// How wide the stroke is.
        #[schemars(transform = SchemaMark::Start.with(BORDER_START))]
        width: CardPoints,
    },
    /// A stroke in the gradient along the card's edge, and one of ink a gap inside it.
    Double {
        /// How wide each stroke is.
        #[schemars(transform = SchemaMark::Start.with(BORDER_START))]
        width: CardPoints,
        /// How far apart the two are.
        #[schemars(transform = SchemaMark::Start.with(BORDER_START))]
        gap: CardPoints,
    },
    /// An image tiled along the edge and tinted by the gradient.
    Patterned {
        /// The picture tiled along the edge.
        image: ImageRef,
        /// How wide the pattern is.
        #[schemars(transform = SchemaMark::Start.with(BORDER_START))]
        width: CardPoints,
    },
}

/// The shape of a card's corners.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub enum CardCorners {
    /// Rounded.
    Round {
        /// How far in from its corner it curves.
        #[schemars(extend("default" = ui::card::CORNER))]
        #[serde(default = "every_corner")]
        radius: CardPoints,
    },
    /// Cut off at an angle.
    Cut {
        /// How far along each edge the corner is taken off.
        #[schemars(transform = SchemaMark::Start.with(ui::card::CORNER_ROOM))]
        size: CardPoints,
    },
    /// Stepped inward.
    Notched {
        /// How far along each edge the step goes.
        #[schemars(transform = SchemaMark::Start.with(ui::card::CORNER_ROOM))]
        size: CardPoints,
    },
}

impl Default for CardCorners {
    fn default() -> CardCorners {
        CardCorners::Round {
            radius: every_corner(),
        }
    }
}

fn every_corner() -> CardPoints {
    CardPoints(ui::card::CORNER)
}

/// What rises over a card's top edge.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub enum CardCrest {
    /// Nothing at its head.
    #[default]
    None,
    /// A tab holding the icon.
    Icon {
        /// How large the icon is.
        #[schemars(transform = SchemaMark::Start.with(CREST_ICON.1))]
        size: CardPoints,
    },
    /// A banner carrying the label.
    Banner,
}

/// How the band the name stands on is filled.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub enum CardNameBand {
    /// Bare paper.
    #[default]
    Plain,
    /// Washed in the two colours at both ends.
    Washed {
        /// How strongly the ends are washed, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        strength: f32,
    },
    /// Filled with the two colours, under a light name.
    Filled,
    /// A ribbon that reaches past the card's edge on both sides.
    Ribbon {
        /// How far past the edge it reaches.
        #[schemars(transform = SchemaMark::Start.with(MOST_OVERHANG))]
        overhang: CardPoints,
    },
}

/// Where a card writes its label.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardLabelLine {
    /// The label isn't written.
    #[default]
    None,
    /// On a strip under the name band.
    Strip,
    /// As a seal stamped on the paper.
    Seal,
}

/// What a card is made of, and so what it does with the lamp's light. Each measure is a share
/// of one.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub enum CardMaterial {
    /// Takes no shine, and only shades a little as it turns.
    #[default]
    Matte,
    /// A wide, soft glow, the tighter the higher its gloss.
    Satin {
        /// How sharp its highlight is, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        gloss: f32,
    },
    /// A clear coat over the print: a small, bright highlight, the sharper the higher its gloss.
    Lacquer {
        /// How sharp its highlight is, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        gloss: f32,
    },
    /// The print itself is metal, the more mirror-like the higher its polish.
    Metal {
        /// How like a mirror it is, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        polish: f32,
    },
    /// Splits the lamp's light into colours over a part of the print, or all of it. The image
    /// shapes how the colours break up.
    Foil {
        /// The picture that shapes how the colours break up.
        pattern: ImageRef,
        /// How much of the print shimmers, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        strength: f32,
    },
    /// Raised as the image says, a normal map of which way each point of the face leans. Its
    /// ridges catch the lamp the brighter the higher its gloss.
    Embossed {
        /// The picture of which way each point of the face leans, a normal map.
        relief: ImageRef,
        /// How sharp its highlight is, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        gloss: f32,
    },
}

/// What lies under a card's text.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[schemars(transform = laid_as_value)]
pub enum CardPaper {
    /// Plain cream.
    #[default]
    Cream,
    /// Cream tinted with the two colours.
    Tinted {
        /// How strongly it shows, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        strength: f32,
    },
    /// Cream with the icon on it, large and faint.
    Watermarked {
        /// How strongly it shows, up to 1.
        #[schemars(transform = SchemaMark::Start.with(1.0))]
        strength: f32,
    },
}

/// The rule between the sections of a card's text.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardDividers {
    /// A plain line.
    #[default]
    Line,
    /// A line in the gradient that fades at both ends.
    Gradient,
    /// A line broken by the icon.
    Ornament,
}

/// How every card answers the pointer, and the lamp that lights it.
#[derive(Resource, JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CardHandling {
    /// How far a card is turned when the pointer is at its edge.
    pub tilt: Degrees,
    /// How long a card takes to follow the pointer, and to lie flat again once it has left.
    pub settles_in: Seconds,
    /// How far in front of the window the eye is, in window heights. The nearer, the more a
    /// tilted card's far edge shrinks.
    pub eye: f32,
    pub lamp: CardLamp,
}

/// The light every card is lit by. It hangs still, or moves no faster than the day does: a
/// highlight moves only as a card does.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct CardLamp {
    /// Where over the window it hangs, as shares of the window's width and height from its top
    /// left corner.
    pub across: f32,
    /// How far down the window it hangs, from 0 at the top to 1 at the bottom.
    pub down: f32,
    /// How far in front of the window it hangs, in window heights.
    pub height: f32,
    pub color: Rgb,
    /// How much of a card's light is the lamp's. The rest falls evenly, so at nought a matte
    /// card takes no shading at all.
    pub strength: f32,
    /// Whether the lamp is the light of the sky wherever one stands over the player: the sun, or
    /// by night the moon. The window then faces that sky where its light stands at noon: the
    /// light rises to the window's left, stands highest over its middle at noon and sets to its
    /// right, in front of the window all the while and as far from its middle as the lamp hangs
    /// here, so the nearer the horizon it stands the smaller the pool of light under it. It has
    /// that light's colour, and as much of the strength written here as that light has of a
    /// full sun's to an eye grown used to it. No cloud dims it. Under no sky the lamp hangs as
    /// it is written here.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub follows_sky: bool,
}

impl CardHandling {
    pub fn check(&self, at: &str, check: &mut RowCheck) {
        check.range(format!("{at}/tilt"), self.tilt.0, 0.0, MOST_TILT, "degrees");
        let shift = self.corner_shift();
        if shift > sheet::CROSS / 2.0 {
            check.error(
                format!("{at}/tilt"),
                "tilt too steep",
                format!(
                    "{} degrees, drawing a card's corner {shift:.0} points from where it is clicked",
                    self.tilt.0
                ),
                "a tilt, with the eye's distance, that keeps a card's close button under the pointer",
            );
        }
        check.at_least(
            format!("{at}/settles_in"),
            self.settles_in.0,
            0.0,
            "seconds",
        );
        check.above_up_to(
            format!("{at}/eye"),
            self.eye,
            0.0,
            FARTHEST_EYE,
            "window heights",
        );
        let lamp = &self.lamp;
        check.range(
            format!("{at}/lamp/across"),
            lamp.across,
            0.0,
            1.0,
            "a share",
        );
        check.range(format!("{at}/lamp/down"), lamp.down, 0.0, 1.0, "a share");
        check.above_up_to(
            format!("{at}/lamp/height"),
            lamp.height,
            0.0,
            FARTHEST_EYE,
            "window heights",
        );
        check.range(
            format!("{at}/lamp/strength"),
            lamp.strength,
            0.0,
            1.0,
            "a share",
        );
    }
}

const MOST_LABEL: usize = 24;
/// The width a border and the gap in one start as: one that every kind of border has room for, since
/// a border keeps its width as its kind is changed.
const BORDER_START: f32 = ui::card::BORDER_ROOM / 4.0;
const CREST_ICON: (f32, f32) = (8.0, 48.0);
const MOST_OVERHANG: f32 = 24.0;
const MOST_ART_MARGIN: f32 = 24.0;
const MOST_GLOW: f32 = 48.0;
impl CardHandling {
    /// How far from where it lies flat a card's corner is drawn with the pointer on it, where
    /// the card is turned the most both ways, in the smallest window the tallest card fits in:
    /// there the eye stands nearest, and the far corner shrinks the most.
    fn corner_shift(&self) -> f32 {
        let (across, down) = (card::WIDTH / 2.0, card::HEIGHT / 2.0);
        let turn = self.tilt.0.to_radians();
        let eye = self.eye * card::HEIGHT;
        let sunk = (across + down) * turn.sin();
        across.hypot(down) * (1.0 - turn.cos() * eye / (eye + sunk))
    }
}

const MOST_TILT: f32 = 12.0;
const FARTHEST_EYE: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StyleNeed {
    Icon,
    Label,
}

impl CardFinish {
    /// Refuses, under `pointer`, what the finish states beyond what a card has room for, whoever
    /// wears it.
    fn check_stated(&self, pointer: &str, check: &mut RowCheck) {
        let worn = CardWearer::plain(ColorGradient::BLANK);
        CardStyleDef::dressed(self.clone(), worn).check_measures(pointer, check);
        if let Some(label) = &self.label {
            check.text(format!("{pointer}/label"), label, 1, MOST_LABEL);
        }
    }
}

impl CardStyleDef {
    fn check_measures(&self, pointer: &str, check: &mut RowCheck) {
        let at = |field: &str| format!("{pointer}/{field}");
        let room = ui::card::BORDER_ROOM;
        match &self.border {
            CardBorder::Ink => {}
            CardBorder::Gradient { width } | CardBorder::Patterned { width, .. } => {
                check.above_up_to(at("border/width"), width.0, 0.0, room, "points");
            }
            CardBorder::Double { width, gap } => {
                check.above_up_to(at("border/width"), width.0, 0.0, room / 2.0, "points");
                let left = (room - 2.0 * width.0).max(0.0);
                check.range(at("border/gap"), gap.0, 0.0, left, "points");
            }
        }
        match self.corners {
            CardCorners::Round { radius } => {
                let room = ui::card::ROUND_ROOM;
                check.range(at("corners/radius"), radius.0, 0.0, room, "points");
            }
            CardCorners::Cut { size } | CardCorners::Notched { size } => {
                let room = ui::card::CORNER_ROOM;
                check.above_up_to(at("corners/size"), size.0, 0.0, room, "points");
            }
        }
        if let CardCrest::Icon { size } = self.crest {
            let (least, most) = CREST_ICON;
            check.range(at("crest/size"), size.0, least, most, "points");
        }
        let mut share = |field: &str, strength: f32| {
            check.above_up_to(at(field), strength, 0.0, 1.0, "a share of one,");
        };
        match &self.material {
            CardMaterial::Matte => {}
            CardMaterial::Satin { gloss }
            | CardMaterial::Lacquer { gloss }
            | CardMaterial::Embossed { gloss, .. } => share("material/gloss", *gloss),
            CardMaterial::Metal { polish } => share("material/polish", *polish),
            CardMaterial::Foil { strength, .. } => share("material/strength", *strength),
        }
        if let CardPaper::Tinted { strength } | CardPaper::Watermarked { strength } = self.paper {
            share("paper/strength", strength);
        }
        match self.name_band {
            CardNameBand::Washed { strength } => share("name_band/strength", strength),
            CardNameBand::Ribbon { overhang } => {
                let most = MOST_OVERHANG;
                check.above_up_to(at("name_band/overhang"), overhang.0, 0.0, most, "points");
            }
            CardNameBand::Plain | CardNameBand::Filled => {}
        }
        if let Some(margin) = self.art_margin {
            let most = MOST_ART_MARGIN;
            check.above_up_to(at("art_margin"), margin.0, 0.0, most, "points");
        }
        if let Some(glow) = self.glow {
            check.above_up_to(at("glow"), glow.0, 0.0, MOST_GLOW, "points");
        }
    }

    /// What each look it is drawn in needs beside colours, by the field that picks it.
    fn needs(&self) -> Vec<(&'static str, StyleNeed)> {
        let mut needs = Vec::new();
        match self.crest {
            CardCrest::None => {}
            CardCrest::Icon { .. } => needs.push(("crest", StyleNeed::Icon)),
            CardCrest::Banner => needs.push(("crest", StyleNeed::Label)),
        }
        if self.name_icon {
            needs.push(("name_icon", StyleNeed::Icon));
        }
        if self.label_line != CardLabelLine::None {
            needs.push(("label_line", StyleNeed::Label));
        }
        if let CardPaper::Watermarked { .. } = self.paper {
            needs.push(("paper", StyleNeed::Icon));
        }
        if self.dividers == CardDividers::Ornament {
            needs.push(("dividers", StyleNeed::Icon));
        }
        needs
    }
}
