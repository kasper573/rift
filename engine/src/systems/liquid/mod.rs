//! Liquid as content: a liquid is a file of its own, which an area lays over its ground wherever
//! its liquid map names it. The engine knows only liquid: what a water, a lava, an ice or a sludge
//! is, the game says, each as a file. What the liquid looks like is worked out from the few plain
//! things the file says of it, the ground under it and the light.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::core::content::{
    AudioRef, ContentFile, ContentId, ContentRegistry, LoadStep, Loading, NamedContent, RowCheck,
    SchemaMark, serial,
};
use crate::core::math::Rgb;
use crate::core::units::{Celsius, Meters, MetersPerSec, Seconds};
use crate::core::vfx::{ParamValue, SiteKind, VfxId, VfxShaderId, check_played};
use crate::systems::area::terrain::SurfaceId;
use crate::systems::status::StatusEffectId;

pub mod hiss;
pub mod immerse;
pub mod laid;
pub mod ripples;
pub mod shown;
pub mod sound;
pub mod stage;

pub use laid::LiquidLaid;
pub use ripples::Ripples;
pub use stage::LIQUID;

pub type LiquidId = ContentId<LiquidDef>;

/// A liquid an area lays over its ground: what it looks like, how it moves, what it is to walk
/// into, how it takes rain and snow, and what whoever stands in it carries.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiquidDef {
    /// What the liquid is called.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub name: String,
    /// What it looks like.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub look: LiquidLook,
    /// What a step in it sounds like.
    pub surface: SurfaceId,
    /// 0 runs like water, 1 barely moves: it slows whoever wades it, its own flow and its
    /// ripples alike.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub viscosity: f32,
    /// What it is like to walk into.
    pub footing: Footing,
    /// How fast it runs where its surface falls, and how much of that it carries a body along.
    /// Still without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow: Option<LiquidFlow>,
    /// How ripples travel over it from where its surface is broken. It lies smooth without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ripples: Option<Ripples>,
    #[schemars(extend("default" = RainOn::default()))]
    #[serde(default, skip_serializing_if = "RainOn::is_rings")]
    pub rain: RainOn,
    #[schemars(extend("default" = SnowOn::default()))]
    #[serde(default, skip_serializing_if = "SnowOn::melts")]
    pub snow: SnowOn,
    /// Turns it into another liquid where the air is cold: a lake into its ice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freezes: Option<Freezes>,
    /// The status effects whoever stands in it carries, each while it stands deeper than its
    /// depth.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub carries: Vec<Immersion>,
    /// What is heard beside it, still and running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sounds: Option<LiquidSounds>,
    /// Whether craft float on it.
    #[schemars(extend("default" = false))]
    #[serde(default, skip_serializing_if = "serial::is_false")]
    pub floats: bool,
}

/// What a liquid looks like: how far down it is seen through, the colour its depths take, how
/// milky it is, the light it gives off, and the shader of the liquid stage that draws its
/// surface, with the parameters the liquid fills it with.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct LiquidLook {
    /// How deep a white bed still shows through it, looking straight down under a noon sun.
    pub clarity: Meters,
    /// The colour of its depths under a white light.
    pub depths: Rgb,
    /// How much light it sends back from within: 0 a clear liquid, dark where it is deep, to 1
    /// a milk of silt or rock flour.
    pub murk: f32,
    /// The light it gives off. Without it, it only sends light back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glow: Option<LiquidGlow>,
    /// Draws the liquid's surface.
    pub shader: VfxShaderId,
    /// The values the surface's shader is filled with.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = SchemaMark::ParamsOf.with("shader"))]
    pub params: BTreeMap<String, ParamValue>,
}

/// The light a liquid gives off: its colour, and how many times as bright as a white surface
/// in full daylight it shines.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiquidGlow {
    /// The colour of the light it gives off.
    pub color: Rgb,
    /// How bright it shines, against a white surface in full daylight.
    pub strength: f32,
}

/// What a liquid is to walk into.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Footing {
    /// Waded into, slowing the wader the deeper it gets.
    Waded {
        /// The share of their pace a wader keeps at the slowest.
        slowest: f32,
        /// The depth at which wading is at its slowest.
        deepest: Meters,
        /// Deeper than this, nobody on foot can go.
        too_deep: Meters,
    },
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
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct LiquidFlow {
    /// How fast it runs down a fall as steep as it is long.
    pub pace: MetersPerSec,
    /// How much of the current's speed carries along whoever stands in it, from 0 to 1.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "serial::is_zero_f32")]
    pub carries: f32,
}

/// What rain does where it strikes a liquid.
#[derive(JsonSchema, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum RainOn {
    /// Each drop breaks the surface into rings, where it ripples.
    #[default]
    Rings,
    /// Drops hiss off the surface.
    Hisses {
        /// The effect played where a drop strikes.
        vfx: VfxId,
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
    #[default]
    Melts,
    /// It lies on the liquid as it lies on the ground.
    Settles,
}

/// The liquid a liquid lies as where the air over it is colder than `below`.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct Freezes {
    /// The air temperature under which it freezes.
    pub below: Celsius,
    /// The liquid it lies as when frozen.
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
#[schemars(transform = crate::core::content::laid_as_value)]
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

impl Footing {
    /// The share of their pace a body on foot keeps in a liquid of `viscosity` standing `depth`
    /// deep: all of it on a liquid walked on, which nobody stands in.
    pub fn pace_kept(self, viscosity: f32, depth: Meters) -> f32 {
        let Footing::Waded {
            slowest, deepest, ..
        } = self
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
            Footing::Waded { too_deep, .. } => depth > too_deep,
            Footing::Solid => false,
            Footing::Barred => depth.0 > 0.0,
        }
    }

    fn check(self, cx: &mut RowCheck) {
        let Footing::Waded {
            slowest,
            deepest,
            too_deep,
        } = self
        else {
            return;
        };
        cx.range("/footing/deepest", deepest.0, 0.01, 100.0, "meters");
        cx.range("/footing/slowest", slowest, 0.01, 1.0, "of a wader's pace");
        cx.at_least(
            "/footing/too_deep",
            too_deep.0,
            deepest.0,
            "meters, no shallower than `deepest`",
        );
    }
}

impl LiquidFlow {
    /// How fast a liquid of `viscosity` runs where its surface falls `fall` metres a metre.
    pub fn speed(self, viscosity: f32, fall: f64) -> MetersPerSec {
        let thin = f64::from(1.0 - viscosity.clamp(0.0, 1.0));
        MetersPerSec(Meters(self.pace.0.0 * thin * fall.clamp(0.0, 1.0).sqrt()))
    }
}

impl RainOn {
    fn is_rings(&self) -> bool {
        *self == RainOn::Rings
    }
}

impl SnowOn {
    fn melts(&self) -> bool {
        *self == SnowOn::Melts
    }
}

impl ContentFile for LiquidDef {
    const TABLE: &'static str = "liquid";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, cx: &mut RowCheck) {
        cx.text("/name", &self.name, 1, 60);
        cx.range(
            "/look/clarity",
            self.look.clarity.0,
            CLOUDIEST.0,
            CLEAREST.0,
            "metres down a white bed still shows",
        );
        cx.range(
            "/look/murk",
            self.look.murk,
            0.0,
            1.0,
            "of the way to a milk",
        );
        if let Some(glow) = &self.look.glow {
            cx.range(
                "/look/glow/strength",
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
        self.footing.check(cx);
        if let Some(flow) = &self.flow {
            cx.range("/flow/pace", flow.pace.0.0, 0.01, 30.0, "meters a second");
            cx.range("/flow/carries", flow.carries, 0.0, 1.0, "of its pace");
        }
        if let Some(ripples) = &self.ripples {
            ripples.check("/ripples", cx);
        }
        if let RainOn::Hisses { every, scatter, .. } = self.rain {
            cx.range("/rain/every", every.0, 0.05, 600.0, "seconds");
            cx.range("/rain/scatter", scatter.0, 0.25, 64.0, "meters");
        }
        if let Some(freezes) = &self.freezes {
            cx.range("/freezes/below", freezes.below.0, -100.0, 100.0, "°C");
        }
        for (index, immersion) in self.carries.iter().enumerate() {
            cx.range(
                format!("/carries/{index}/deeper_than"),
                immersion.deeper_than.0,
                0.0,
                100.0,
                "meters",
            );
            cx.range(
                format!("/carries/{index}/lasts"),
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

impl NamedContent for LiquidDef {
    fn shown_name(&self) -> &str {
        &self.name
    }
}

pub fn content(registry: &mut ContentRegistry) {
    registry
        .file::<LiquidDef>()
        .named::<LiquidDef>()
        .hook(LoadStep::Across, check_all);
}

/// Every liquid is drawn by a shader of the liquid stage, filled only with the parameters it
/// declares, each with a value of its kind and within its range; and what it freezes into is
/// another liquid, which stays as it is however cold: a liquid lies as itself or as what it
/// freezes into, never further on.
fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, liquid) in loading.rows::<LiquidDef>(&content) {
        let mut check = RowCheck::default();
        let shader = liquid.look.shader.get(&content);
        if shader.stage != LIQUID {
            check.error(
                "/look/shader",
                "a shader of another stage",
                shader.stage.label(),
                format!("a shader of the {} stage", LIQUID.label()),
            );
        }
        for (name, value) in &liquid.look.params {
            shader.check_fill(
                &mut check,
                &format!("/look/params/{name}"),
                name,
                Some(value),
            );
        }
        if let RainOn::Hisses { vfx, .. } = liquid.rain {
            check_played(loading, vfx, &[SiteKind::Object], id.path(&content));
        }
        if let Some(freezes) = &liquid.freezes {
            let into = freezes.into.get(&content);
            if freezes.into == id {
                check.error(
                    "/freezes/into",
                    "a liquid that freezes into itself",
                    &liquid.name,
                    "another liquid",
                );
            } else if into.freezes.is_some() {
                check.error(
                    "/freezes/into",
                    "a liquid that freezes in its turn",
                    &into.name,
                    "a liquid that stays as it is however cold",
                );
            }
        }
        loading.row_errors(id, check);
    }
}
