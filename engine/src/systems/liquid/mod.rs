//! Liquid as content: a liquid is a file of its own, which an area lays over its ground wherever
//! its liquid map names it. The engine knows only liquid: what a water, a lava, an ice or a sludge
//! is, the game says, each as a file. What the liquid looks like is worked out from the few plain
//! things the file says of it, the ground under it and the light.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::audio::playback::SfxId;
use crate::core::content::{
    AudioRef, Content, ContentFile, ContentId, ContentRegistry, LoadStep, Loading, RowCheck,
    SchemaMark, name_of, serial,
};
use crate::core::math::Rgb;
use crate::core::units::{Celsius, Meters, MetersPerSec, Seconds};
use crate::core::vfx::{PlayedVfx, ShaderUse, SiteKind, VfxId};
use crate::systems::status::StatusEffectId;

pub mod hiss;
pub mod immerse;
pub mod ripples;
pub mod shown;
pub mod sound;
pub mod stage;

pub use ripples::Ripples;
pub use stage::LIQUID;

pub type LiquidId = ContentId<LiquidDef>;

/// A liquid an area lays over its ground: what it looks like, how it moves, what it is to walk
/// into, how it takes rain and snow, and what whoever stands in it is given.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiquidDef {
    /// The colour of its depths under a white light.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub color: Rgb,
    /// How deep a white bed still shows through it, looking straight down under a noon sun.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub clarity: Meters,
    /// How much light it sends back from within: 0 a clear liquid, dark where it is deep, to 1
    /// a milk of silt or rock flour.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub murk: f32,
    /// What draws the liquid's surface.
    pub drawn_by: ShaderUse,
    /// What a step in or on it sounds like.
    pub footstep: SfxId,
    /// Whether it is waded through or walked on.
    #[schemars(extend("default" = Underfoot::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub underfoot: Underfoot,
    /// What it is like to wade.
    pub wading: LiquidWading,
    /// How ripples travel over it from where its surface is broken. It lies smooth without, as a
    /// solid one does whatever it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ripples: Option<Ripples>,
    /// 0 runs like water, 1 barely moves: it slows whoever wades it, its own flow and its
    /// ripples alike.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub viscosity: f32,
    /// How fast it runs where its surface falls, and how much of that it carries a body along.
    /// Still without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<LiquidFlow>,
    /// The light it gives off of itself. It only sends light back without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<LiquidGlow>,
    /// The statuses whoever stands in it is given, each while it stands deeper than its depth.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub gives: Vec<Immersion>,
    /// What is heard beside it, still and running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sounds: Option<LiquidSounds>,
    /// What rain does where it strikes it.
    #[schemars(extend("default" = RainOn::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub rain: RainOn,
    /// What snow does on it: it settles on a solid liquid and melts on a waded one where the file
    /// doesn't say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("by how it is underfoot"))]
    pub snow: Option<SnowOn>,
    /// Whether craft float on it: on a waded liquid and not on a solid one where the file doesn't
    /// say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("by how it is underfoot"))]
    pub floats: Option<bool>,
    /// Where the air over it lies colder than `below`, it lies as `into`: a lake as its ice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freezes: Option<Freezes>,
}

/// The light a liquid gives off: its colour, and how many times as bright as a white surface
/// in full daylight it shines.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct LiquidGlow {
    /// The colour of the light it gives off.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub color: Rgb,
    /// How bright it shines, against a white surface in full daylight.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub strength: f32,
}

/// Whether a liquid is waded through or walked on as ground is: ice.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Underfoot {
    /// Waded through, slower the deeper it is.
    #[default]
    Waded,
    /// Walked on as ground is: ice.
    Solid,
}

/// What it is to walk in a waded liquid: not slowed at its edge, slowed toward `slowest` of
/// one's pace as it deepens to `deepest`, the sooner the more viscous it is, and carrying nobody
/// on foot where it stands `too_deep`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct LiquidWading {
    /// The share of their pace a wader keeps at the slowest.
    pub slowest: f32,
    /// The depth at which wading is at its slowest.
    pub deepest: Meters,
    /// Deeper than this, nobody on foot can go.
    pub too_deep: Meters,
}

/// What a liquid is to walk into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Footing {
    Waded(LiquidWading),
    /// Walked on as ground is: ice.
    Solid,
    /// Nobody enters it on foot.
    Barred,
}

/// How a liquid runs: at `pace` down a fall as steep as it is long, slower down a gentler one
/// by the square root of its steepness and by the liquid's viscosity, and carrying whoever
/// stands in it along at `carries` of that.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct LiquidFlow {
    /// How fast it runs down a fall as steep as it is long.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub pace: MetersPerSec,
    /// How much of the current's speed carries along whoever stands in it, from 0 to 1.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub carries: f32,
}

/// What rain does where it strikes a liquid.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum RainOn {
    /// Each drop breaks the surface into rings, where it ripples.
    #[default]
    Rings,
    /// Drops hiss off it as `effect`, played once on its surface where one strikes: in the hardest
    /// rain one `every` so often on each patch of it `scatter` across, fewer in a lighter rain.
    Hisses {
        /// The effect played where a drop strikes.
        effect: VfxId,
        /// How often a drop strikes each patch in the hardest rain.
        every: Seconds,
        /// How wide each of those patches is.
        scatter: Meters,
    },
    /// Rain leaves no mark on it.
    Nothing,
}

/// What snow does where it falls on a liquid.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SnowOn {
    /// It is gone as it lands.
    #[default]
    Melts,
    /// It lies on the liquid as it lies on the ground.
    Settles,
}

/// The liquid a liquid lies as where the air over it is colder than `below`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct Freezes {
    /// The air temperature under which it freezes.
    pub below: Celsius,
    /// The liquid it lies as when frozen.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a liquid to freeze into"))]
    pub into: LiquidId,
}

/// A status effect a liquid gives whoever stands in it deeper than `deeper_than`, renewed for
/// as long as they do and holding for `lasts` once they stand out of it.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Immersion {
    /// The status effect given to whoever stands in it.
    pub status: StatusEffectId,
    /// How deep it must be before the effect is given.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Meters::is_zero")]
    pub deeper_than: Meters,
    /// How long the effect holds after they step out.
    pub lasts: Seconds,
}

/// What is heard beside a liquid: `still` wherever it lies, `running` where it runs, each
/// within `reach` of it.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_group)]
pub struct LiquidSounds {
    /// The loop heard wherever it lies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("silent"))]
    pub still: Option<AudioRef>,
    /// The loop heard where it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("silent"))]
    pub running: Option<AudioRef>,
    /// How far from the liquid it is heard.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub reach: Meters,
}

/// The clearest and the cloudiest a liquid may be: how deep a white bed shows through it.
pub const CLOUDIEST: Meters = Meters(0.05);
pub const CLEAREST: Meters = Meters(200.0);
/// How many liquids an area may name: as many as a pixel of its liquid map tells apart, one
/// byte value kept for what a level leaves to the level above it.
pub const MAX_LIQUIDS: usize = 255;
/// The brightest a liquid may glow, in times a white surface in full daylight.
pub const BRIGHTEST_GLOW: f32 = 64.0;
/// What a drop's hiss is played on: the effect a liquid hisses with is one such a site carries.
pub const HISSES_ON: SiteKind = SiteKind::Object;

impl Footing {
    /// The share of their pace a body on foot keeps in a liquid of `viscosity` standing `depth`
    /// deep: all of it on a liquid walked on, which nobody stands in.
    pub fn pace_kept(self, viscosity: f32, depth: Meters) -> f32 {
        let Footing::Waded(LiquidWading {
            slowest, deepest, ..
        }) = self
        else {
            return 1.0;
        };
        if depth.0 <= 0.0 {
            return 1.0;
        }
        let deep = (depth.0 / deepest.0).clamp(0.0, 1.0) as f32;
        1.0 - (1.0 - slowest) * deep.powf(1.0 - viscosity.clamp(0.0, 1.0))
    }

    /// Whether a liquid standing `depth` deep carries nobody on foot.
    pub fn bars(self, depth: Meters) -> bool {
        match self {
            Footing::Waded(wading) => depth > wading.too_deep,
            Footing::Solid => false,
            Footing::Barred => depth.0 > 0.0,
        }
    }
}

impl LiquidWading {
    fn check(self, cx: &mut RowCheck) {
        cx.range("/wading/deepest", self.deepest.0, 0.01, 100.0, "meters");
        cx.range(
            "/wading/slowest",
            self.slowest,
            0.01,
            1.0,
            "of a wader's pace",
        );
        if self.too_deep < self.deepest {
            cx.error(
                "/wading/too_deep",
                "out of range",
                format!("{} m, slowest at {} m", self.too_deep.0, self.deepest.0),
                "Too deep can't be shallower than where one is slowest.",
            );
        }
    }
}

impl LiquidDef {
    pub fn footing(&self) -> Footing {
        match self.underfoot {
            Underfoot::Waded => Footing::Waded(self.wading),
            Underfoot::Solid => Footing::Solid,
        }
    }

    /// How ripples travel over it, if they do.
    pub fn rippling(&self) -> Option<&Ripples> {
        self.ripples
            .as_ref()
            .filter(|_| self.underfoot == Underfoot::Waded)
    }

    pub fn snow_on(&self) -> SnowOn {
        self.snow.unwrap_or(match self.underfoot {
            Underfoot::Waded => SnowOn::Melts,
            Underfoot::Solid => SnowOn::Settles,
        })
    }

    /// Whether craft float on it.
    pub fn floats_craft(&self) -> bool {
        self.floats.unwrap_or(self.underfoot == Underfoot::Waded)
    }
}

impl LiquidFlow {
    /// How fast a liquid of `viscosity` runs where its surface falls `fall` metres a metre.
    pub fn speed(self, viscosity: f32, fall: f64) -> MetersPerSec {
        let thin = f64::from(1.0 - viscosity.clamp(0.0, 1.0));
        MetersPerSec(Meters(self.pace.0.0 * thin * fall.clamp(0.0, 1.0).sqrt()))
    }
}

impl ContentFile for LiquidDef {
    const TABLE: &'static str = "liquid";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.range(
            "/clarity",
            self.clarity.0,
            CLOUDIEST.0,
            CLEAREST.0,
            "metres down a white bed still shows",
        );
        cx.range("/murk", self.murk, 0.0, 1.0, "of the way to a milk");
        if let Some(glow) = &self.glow {
            cx.range(
                "/glow/strength",
                glow.strength,
                0.0,
                BRIGHTEST_GLOW,
                "times a white surface in full daylight",
            );
        }
        cx.range(
            "/viscosity",
            self.viscosity,
            0.0,
            1.0,
            "from running like water to barely moving",
        );
        self.wading.check(cx);
        if let Some(flow) = &self.flow {
            cx.range("/flow/pace", flow.pace.0.0, 0.01, 30.0, "meters a second");
            cx.range("/flow/carries", flow.carries, 0.0, 1.0, "of its pace");
        }
        if let Some(ripples) = &self.ripples {
            ripples.check("/ripples", cx);
        }
        if let RainOn::Hisses { every, scatter, .. } = self.rain {
            cx.range("/rain/hisses/every", every.0, 0.05, 600.0, "seconds");
            cx.range("/rain/hisses/scatter", scatter.0, 0.25, 64.0, "meters");
        }
        if let Some(freezes) = &self.freezes {
            cx.range("/freezes/below", freezes.below.0, -100.0, 100.0, "°C");
        }
        for (index, immersion) in self.gives.iter().enumerate() {
            cx.range(
                format!("/gives/{index}/deeper_than"),
                immersion.deeper_than.0,
                0.0,
                100.0,
                "meters",
            );
            cx.range(
                format!("/gives/{index}/lasts"),
                immersion.lasts.0,
                0.1,
                3600.0,
                "seconds",
            );
        }
        if let Some(sounds) = &self.sounds {
            cx.range("/sounds/reach", sounds.reach.0, 0.5, 64.0, "meters");
        }
    }
}

pub fn content(registry: &mut ContentRegistry) {
    registry
        .file::<LiquidDef>()
        .judges(LoadStep::Across, check_all);
}

/// The effects liquids play.
pub fn plays(content: &Content) -> Vec<PlayedVfx> {
    let liquids = content.table::<LiquidDef>().iter();
    let plays = liquids.filter_map(|(id, liquid)| match liquid.rain {
        RainOn::Hisses { effect, .. } => {
            Some(PlayedVfx::by(id.path(content), effect, &[HISSES_ON]))
        }
        _ => None,
    });
    plays.collect()
}

/// Every liquid is drawn by a shader of the liquid stage, and what it freezes into is another
/// liquid, which stays as it is however cold: a liquid lies as itself or as what it freezes into,
/// never further on.
fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, liquid) in loading.rows::<LiquidDef>(&content) {
        let mut check = RowCheck::default();
        liquid
            .drawn_by
            .check(&content, LIQUID, "/drawn_by", &mut check);
        if let Some(freezes) = &liquid.freezes {
            let into = name_of(freezes.into.path(&content));
            if freezes.into == id {
                check.error(
                    "/freezes/into",
                    "a liquid that freezes into itself",
                    into,
                    "Pick another liquid.",
                );
            } else if freezes.into.get(&content).freezes.is_some() {
                check.error(
                    "/freezes/into",
                    "a liquid that freezes in its turn",
                    into,
                    "Ice that freezes again isn't drawn. Pick a liquid that stays as it is.",
                );
            }
        }
        loading.row_errors(id, check);
    }
}
