pub mod board;
pub mod compile;
mod default;
pub mod field;
pub mod layer;
pub mod play;
pub mod render;
pub mod shader;
pub mod sheet;
pub mod stage;
pub mod standing;
pub mod uniform;

pub use layer::{
    ColorFill, LayerMotion, LayerPlace, LayerRun, LayerScale, LayerSpan, LightLayer, ModelLayer,
    NOT_OF_ITS_SHAPE, ParticleEmit, ParticleLayer, ParticleLook, ParticleSource, ParticleVelocity,
    ShaderFit, ShaderLayer, ShaderShape, ShakeLayer, SurfaceLayer, Travel, VfxAnchor, VfxBlend,
    VfxColor, VfxEase, VfxLayer, VfxTrack,
};
pub use play::LayerTime;
pub use shader::{
    BodyShape, CompiledVfxShader, CompiledVfxShaders, ParamKind, ShaderError, ShaderParam,
    ShaderUse, SiteKind, VfxShaderDef, VfxShaderId, names_read, prelude_names,
};
pub use stage::{MovingShape, ShaderPass, Stage, StageKind, StageSpec, Stages};

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::core::content::SchemaMark;
use crate::core::math::PosSchema;
use std::sync::OnceLock;

use bevy_ecs::entity::MapEntities;
use bevy_ecs::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::core::content::{
    BuiltOfRows, Content, ContentFile, ContentId, ContentProblem, ContentRegistry, InOrder, Laid,
    LoadStep, Loading, RowCheck, RowError, pieces_of, serial,
};
use crate::core::geometry::PlacedShape;
use crate::core::math::{Pos, Rgba};
use crate::core::time::UnixMillis;
use crate::core::units::{Meters, Radians, Seconds, Storey};

pub type VfxId = ContentId<VfxDef>;

pub const MAX_PARAMS: usize = 32;
pub const MAX_LAYERS: usize = 24;

/// The shortest a layer may run: long enough to be seen.
// An f64 so the schema states the bound as written; an f32 widened would read 0.0500000007.
const SHORTEST_RUN: f64 = 0.05;
// As f64 for the same reason: the bounds of a light's reach, in metres.
const SHORTEST_REACH: f64 = 0.5;
const LONGEST_REACH: f64 = 32.0;
/// The nearest to a light that something may start casting its shadow, in metres.
const NEAREST_SHADOW: f64 = 0.02;
/// The narrowest an aura may be, in metres.
const NARROWEST_AURA: f64 = 0.1;

/// `plays` tell every effect the game's things play.
pub fn content(registry: &mut ContentRegistry, plays: &'static [PlaysVfx]) {
    registry
        .file::<VfxDef>()
        .bundle::<VfxShaderDef>()
        .builds(LoadStep::Files, shader::compile_all)
        .builds(LoadStep::Files, move |loading: &mut Loading| {
            let found = OnceLock::new();
            loading.built(PlayedSites { plays, found });
        })
        .judges(LoadStep::Across, check_all)
        .judges(LoadStep::Across, move |loading: &mut Loading| {
            check_played(loading, plays);
        });
}

/// A visual effect: a stack of layers played together on one site, and what whoever plays it may
/// set.
#[derive(JsonSchema, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxDef {
    /// How long the effect is. Played over and over, it starts again this often; what was flung
    /// lives on past it.
    #[schemars(extend("minimum" = SHORTEST_RUN))]
    pub lasts: Seconds,
    /// What whoever plays the effect may set, each with the value it has otherwise.
    #[serde(default, skip_serializing_if = "InOrder::is_empty")]
    #[schemars(transform = crate::core::content::laid_as_group)]
    pub params: InOrder<ParamValue>,
    /// The parts the effect is made of, all played together.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[schemars(transform = SchemaMark::Unordered.with(true))]
    pub layers: Vec<VfxLayer>,
    /// The joint it sits on: the point of whatever model it plays on, by the name the model gives
    /// it, where layers that stand on a socket stand.
    // The head of a torch in a hand, the wick of a candle. What the thing holds counts as part of
    // it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("no layer sits on a joint"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub socket: Option<String>,
    /// Played on everyone inside the area this one plays on, with the same settings.
    // Those a skill struck in the area, else everyone standing in it. It plays on each headed the
    // area's way, so a blow lands from where it came: what a blast does to whoever it catches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("nothing more plays"))]
    #[schemars(transform = SchemaMark::Part.with(true))]
    pub on_actors_inside: Option<VfxId>,
}

/// Which of a thing's surfaces an effect plays on: chosen by whoever plays it, so one plays on a
/// blade, a hand, a whole body or a prop alike.
#[derive(JsonSchema, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum VfxPart {
    /// Everything the thing is drawn with, what it holds included.
    #[default]
    Whole,
    /// What it holds.
    Held,
    /// Its own body, not what it holds.
    Body,
    /// The part of its body round one point, such as a hand or the head.
    #[schemars(title = "Round one point")]
    Node(PartNode),
}

/// A point of a body, and how far round it is covered.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartNode {
    /// The joint or the named point of the model it plays around.
    pub name: String,
    /// How far around that point the body is covered.
    pub radius: Meters,
}

/// An effect as something plays it: on which part of the thing it plays on, and with what set.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[schemars(transform = crate::core::content::laid_as_value)]
#[serde(deny_unknown_fields)]
pub struct VfxPlay {
    /// The effect that plays.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub effect: VfxId,
    /// The part of the thing it covers.
    #[schemars(extend("default" = VfxPart::default()))]
    #[serde(default, skip_serializing_if = "serial::is_default")]
    pub part: VfxPart,
    /// What the effect lets whoever plays it choose.
    #[schemars(title = "Choices")]
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = SchemaMark::ParamsOf.with("effect"))]
    pub params: BTreeMap<String, ParamValue>,
}

/// What a layer hands one of its shader's params: one of the effect's own by its name, filled by
/// whoever plays it; a colour, made brighter or seen through; or a number or a flag of its own.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
#[schemars(transform = SchemaMark::ParamFill.with(true))]
pub enum ParamFill {
    #[schemars(title = "A yes or no")]
    Flag(bool),
    #[schemars(title = "A number")]
    Number(f32),
    #[schemars(title = "Set by whoever plays it")]
    Param(String),
    #[schemars(title = "A colour")]
    Color(VfxColor),
}

impl ParamFill {
    /// What kind of param it fills, where it isn't one of the effect's own.
    pub fn kind(&self) -> Option<ParamKind> {
        match self {
            ParamFill::Flag(_) => Some(ParamKind::Bool),
            ParamFill::Number(_) => Some(ParamKind::Number),
            ParamFill::Color(_) => Some(ParamKind::Color),
            ParamFill::Param(_) => None,
        }
    }
}

/// A value of a param: its form says what kind of param it is.
#[derive(JsonSchema, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamValue {
    #[schemars(title = "A yes or no")]
    Bool(bool),
    #[schemars(title = "A number")]
    Number(f32),
    #[schemars(title = "A colour")]
    Color(
        #[serde(with = "serial::color")]
        #[schemars(schema_with = "serial::color::schema")]
        Rgba,
    ),
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(from = "WireParams", into = "WireParams")]
pub struct VfxParams(pub Vec<(String, ParamValue)>);

/// One playing vfx on one site, spawned by the server and drawn by every client that sees it.
#[derive(Component, Serialize, Deserialize, MapEntities, Clone, Debug, PartialEq)]
pub struct VfxInstance {
    pub vfx: VfxId,
    #[entities]
    pub site: VfxSite,
    /// The part of the thing the site is that the vfx plays on.
    pub part: VfxPart,
    pub params: VfxParams,
    /// Whoever dealt it: where a layer anchored at the hand leaves from.
    #[entities]
    pub dealer: Option<Entity>,
    /// The way the vfx travels: from whoever dealt it toward the one it lands on. None for a vfx
    /// on a thing that no one else dealt, which heads the way that thing faces as it turns. A vfx
    /// on an area heads the way the area faces, whatever this says.
    pub heading: Option<Radians>,
    pub started: UnixMillis,
    /// When its last layer ends; none for one that plays over and over until it is removed.
    pub until: Option<UnixMillis>,
    /// The storey the area it plays on, or the points of the path it plays along, lie on.
    pub storey: Storey,
}

/// Where a vfx plays: always one thing, or one place of the world.
#[derive(Serialize, Deserialize, JsonSchema, MapEntities, Clone, Debug, PartialEq)]
pub enum VfxSite {
    Actor(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    Object(
        #[entities]
        #[schemars(with = "u64")]
        Entity,
    ),
    Area(PlacedShape),
    /// From whoever deals it through what it reaches, in order.
    Path(
        #[entities]
        #[schemars(with = "Vec<PathStopSchema>")]
        Vec<PathStop>,
    ),
}

/// A point a path passes through: an actor, wherever it stands as the path is drawn, or a place
/// on the ground.
#[derive(Serialize, Deserialize, MapEntities, Clone, Copy, Debug, PartialEq)]
pub enum PathStop {
    Actor(#[entities] Entity),
    Point(Pos<Meters>),
}

#[derive(JsonSchema)]
#[allow(dead_code)]
enum PathStopSchema {
    Actor(u64),
    Point(PosSchema),
}

impl ParamValue {
    pub fn kind(self) -> ParamKind {
        match self {
            ParamValue::Bool(_) => ParamKind::Bool,
            ParamValue::Number(_) => ParamKind::Number,
            ParamValue::Color(_) => ParamKind::Color,
        }
    }
}

impl VfxParams {
    pub fn get(&self, name: &str) -> Option<ParamValue> {
        self.0
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| *value)
    }
}

impl VfxPlay {
    /// `effect` played on the whole of what it plays on, with nothing set.
    pub fn of(effect: VfxId) -> VfxPlay {
        VfxPlay {
            effect,
            part: VfxPart::Whole,
            params: BTreeMap::new(),
        }
    }

    /// What it sets, as an instance carries it.
    pub fn set(&self) -> VfxParams {
        VfxParams(
            self.params
                .iter()
                .map(|(name, value)| (name.clone(), *value))
                .collect(),
        )
    }
}

impl VfxDef {
    /// When `layer`, one of its own, runs.
    pub fn run(&self, layer: &VfxLayer) -> LayerRun {
        let LayerSpan { delay, lasts } = layer.time();
        LayerRun {
            delay,
            duration: lasts.unwrap_or(self.lasts - delay),
        }
    }

    /// When all of it is over: its last layer ended and the last particle any layer flung died.
    pub fn ends(&self) -> Seconds {
        Seconds(
            self.layers
                .iter()
                .map(|layer| (self.run(layer).ends() + layer.lingers()).0)
                .fold(self.lasts.0, f32::max),
        )
    }

    /// Whether a layer of it coats the surfaces of the thing it plays on.
    pub fn coats(&self) -> bool {
        self.layers.iter().any(|layer| {
            matches!(
                layer,
                VfxLayer::Shader(ShaderLayer {
                    on: ShaderShape::Body { .. },
                    ..
                })
            )
        })
    }

    /// When the vfx lands: when the last of its layers that travel its path arrives, or, with none
    /// travelling, when it ends.
    pub fn lands(&self) -> Seconds {
        let travelling = self
            .layers
            .iter()
            .filter(|layer| layer.place().is_some_and(|place| place.travel.is_some()))
            .map(|layer| self.run(layer).ends().0)
            .reduce(f32::max);
        travelling.map_or(self.ends(), Seconds)
    }

    pub fn declares(&self, name: &str) -> Option<ParamKind> {
        self.params.get(name).map(|default| default.kind())
    }

    pub fn param_names(&self) -> Vec<&str> {
        self.params.names().collect()
    }

    /// The value of the effect's param `name` as `given` sets it, else its own.
    pub fn param(&self, name: &str, given: &VfxParams) -> Option<ParamValue> {
        let default = *self.params.get(name)?;
        Some(
            given
                .get(name)
                .filter(|value| value.kind() == default.kind())
                .unwrap_or(default),
        )
    }
}

impl ContentFile for VfxDef {
    const TABLE: &'static str = "effect";
    const BASED: bool = true;
    const DEFAULTED: bool = true;

    fn check(&self, check: &mut RowCheck) {
        check.at_least("/lasts", f64::from(self.lasts.0), SHORTEST_RUN, "seconds");
        check.count("/layers", self.layers.len(), 0, MAX_LAYERS, "layers");
        check.count("/params", self.params.len(), 0, MAX_PARAMS, "parameters");
        for name in self.params.names() {
            shader::check_param_name(check, &format!("/params/{name}"), name);
        }
        if let Some(socket) = &self.socket {
            check.text("/socket", socket, 1, 40);
        }
        for (index, layer) in self.layers.iter().enumerate() {
            layer.check(self, &format!("/layers/{index}"), check);
        }
    }

    fn lay_lines(default: &Map<String, Value>, laid: &mut Laid) {
        default::lay(default, laid);
    }

    fn unlay_lines(
        default: &Map<String, Value>,
        stated: &Map<String, Value>,
        own: &mut Map<String, Value>,
    ) {
        default::unlay(default, stated, own);
    }

    fn lines_under(
        default: &Map<String, Value>,
        laid: &Map<String, Value>,
        under: &mut Laid,
    ) -> Vec<String> {
        default::lie_under(default, laid, under)
    }
}

/// Where a vfx row's layers are refused for the sites they play on.
impl VfxDef {
    /// What the layer at `index` holds that no site would mend, as loading the effect tells it.
    pub fn wrong_with(&self, index: usize) -> Vec<RowError> {
        let mut check = RowCheck::default();
        if let Some(layer) = self.layers.get(index) {
            layer.check(self, &format!("/layers/{index}"), &mut check);
        }
        check.into_errors()
    }

    /// Refuses, at each layer, one that a site of `sites` the vfx plays on, `by` whom, cannot
    /// carry.
    pub fn check_sites(&self, sites: &[SiteKind], by: &str, check: &mut RowCheck) {
        for (index, layer) in self.layers.iter().enumerate() {
            for site in sites.iter().filter(|site| !layer.plays_on(**site)) {
                check.error(
                    format!("/layers/{index}"),
                    "layer off its site",
                    format!(
                        "a {} layer played on {} site by {by}",
                        layer.label(),
                        site.label()
                    ),
                    format!("a layer {} site carries", site.label()),
                );
            }
        }
    }
}

/// Refuses, at `pointer` of whatever plays it, an effect with a layer that `site` cannot carry.
pub fn check_site_layers(def: &VfxDef, site: SiteKind, pointer: &str, check: &mut RowCheck) {
    if let Some(layer) = def.layers.iter().find(|layer| !layer.plays_on(site)) {
        check.error(
            pointer,
            "layer off its site",
            format!("its {} layer can't play on {}", layer.label(), site.label()),
            format!("an effect made of layers {} carries", site.label()),
        );
    }
}

/// An effect something of the game plays.
pub struct PlayedVfx {
    pub effect: VfxId,
    /// The kinds of site it is played on.
    pub sites: Vec<SiteKind>,
    /// What plays it, as its errors say: none where whatever plays it tells its own.
    pub by: Option<String>,
}

impl PlayedVfx {
    pub fn by(by: &str, effect: VfxId, sites: &[SiteKind]) -> PlayedVfx {
        PlayedVfx {
            effect,
            sites: sites.to_vec(),
            by: Some(by.to_owned()),
        }
    }
}

/// Tells every effect that the things of one kind play.
pub type PlaysVfx = fn(&Content) -> Vec<PlayedVfx>;

/// The effects that effects play on the actors inside them.
pub fn plays(content: &Content) -> Vec<PlayedVfx> {
    let effects = content.table::<VfxDef>().iter();
    let plays = effects.filter_map(|(id, def)| {
        let by = format!("{} on the actors inside it", id.path(content));
        Some(PlayedVfx::by(
            &by,
            def.on_actors_inside?,
            &[SiteKind::Actor],
        ))
    });
    plays.collect()
}

/// The kinds of site each effect is played on, by whatever plays it: found once something asks.
pub struct PlayedSites {
    plays: &'static [PlaysVfx],
    found: OnceLock<HashMap<VfxId, BTreeSet<SiteKind>>>,
}

impl PlayedSites {
    /// The kinds of site the game `content` is of plays `vfx` on: none for one nothing plays.
    pub fn of(content: &Content, vfx: VfxId) -> Vec<SiteKind> {
        let Some(played) = content.try_built::<PlayedSites>() else {
            return Vec::new();
        };
        let sites = played.found(content).get(&vfx).into_iter().flatten();
        sites.copied().collect()
    }

    fn found(&self, content: &Content) -> &HashMap<VfxId, BTreeSet<SiteKind>> {
        self.found.get_or_init(|| {
            let mut found: HashMap<VfxId, BTreeSet<SiteKind>> = HashMap::new();
            for played in self.plays.iter().flat_map(|plays| plays(content)) {
                found.entry(played.effect).or_default().extend(played.sites);
            }
            found
        })
    }
}

impl BuiltOfRows for PlayedSites {
    fn pieces(&self, content: &Content) -> BTreeMap<String, String> {
        pieces_of(self.found(content))
    }
}

/// Refuses, on the vfx row, a layer that a site the vfx is played on by any of `plays` can't carry.
fn check_played(loading: &mut Loading, plays: &[PlaysVfx]) {
    let content = loading.content();
    for played in plays.iter().flat_map(|plays| plays(&content)) {
        let Some(by) = played.by else {
            continue;
        };
        let mut check = RowCheck::default();
        let vfx = played.effect.get(&content);
        vfx.check_sites(&played.sites, &by, &mut check);
        loading.row_errors(played.effect, check);
    }
}

/// Refuses, at `pointer` of whatever plays it, a play that sets what the effect has no param for,
/// or sets one in another form.
pub fn check_play(content: &Content, play: &VfxPlay, pointer: &str, check: &mut RowCheck) {
    let def = play.effect.get(content);
    for (name, value) in &play.params {
        let at = format!("{pointer}/params/{name}");
        match def.declares(name) {
            None => check.error(at, "undeclared parameter", name, taken(def)),
            Some(kind) if kind != value.kind() => check.error(
                at,
                "wrong parameter kind",
                value.kind().label(),
                format!("a {}", kind.label()),
            ),
            Some(_) => {}
        }
    }
}

/// What may be set of `def`, as whoever sets another is told.
pub fn taken(def: &VfxDef) -> String {
    let names = def.param_names();
    if names.is_empty() {
        "nothing: this effect takes no params".to_owned()
    } else {
        format!("a param this effect takes: {}", names.join(", "))
    }
}

fn check_all(loading: &mut Loading) {
    let content = loading.content();
    for (id, def) in loading.rows::<VfxDef>(&content) {
        if def.layers.is_empty() {
            loading.row_warning(
                id,
                "",
                ContentProblem::new(
                    "nothing drawn",
                    "has no layers, so it draws nothing",
                    "a layer",
                ),
            );
        }
        let mut check = RowCheck::default();
        for (index, layer) in def.layers.iter().enumerate() {
            let Some((shader, params)) = layer.shader() else {
                continue;
            };
            let at = |field: &str| format!("/layers/{index}/{field}");
            let shader = shader.get(&content);
            if shader.stage != Stage::EFFECT {
                check.error(
                    at("shader"),
                    "shader of another stage",
                    shader.stage.label(),
                    format!("a shader of the {} stage", Stage::EFFECT.label()),
                );
            }
            for (name, fill) in params {
                let at = at(&format!("params/{name}"));
                let given = match fill {
                    ParamFill::Param(param) => def.declares(param),
                    fill => fill.kind(),
                };
                let number = match fill {
                    ParamFill::Number(number) => Some(*number),
                    _ => None,
                };
                shader.check_filled(&mut check, &at, name, (given, number));
            }
        }
        loading.row_errors(id, check);
    }
}

// Replication serializes with postcard, which cannot read the untagged value content uses.
#[derive(Serialize, Deserialize)]
struct WireParams(Vec<(String, WireValue)>);

#[derive(Serialize, Deserialize)]
enum WireValue {
    Bool(bool),
    Number(f32),
    Color(Rgba),
}

impl From<VfxParams> for WireParams {
    fn from(params: VfxParams) -> WireParams {
        WireParams(
            params
                .0
                .into_iter()
                .map(|(name, value)| {
                    let wire = match value {
                        ParamValue::Bool(flag) => WireValue::Bool(flag),
                        ParamValue::Number(number) => WireValue::Number(number),
                        ParamValue::Color(color) => WireValue::Color(color),
                    };
                    (name, wire)
                })
                .collect(),
        )
    }
}

impl From<WireParams> for VfxParams {
    fn from(wire: WireParams) -> VfxParams {
        VfxParams(
            wire.0
                .into_iter()
                .map(|(name, value)| {
                    let value = match value {
                        WireValue::Bool(flag) => ParamValue::Bool(flag),
                        WireValue::Number(number) => ParamValue::Number(number),
                        WireValue::Color(color) => ParamValue::Color(color),
                    };
                    (name, value)
                })
                .collect(),
        )
    }
}
