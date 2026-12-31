use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{Display, Formatter};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError};

use bevy::shader::Shader;
use rayon::prelude::*;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use strum::{IntoStaticStr, VariantArray};

use super::uniform::{MAX_PATH_POINTS, ParamsUniform, ShaderValue};
use super::{MovingShape, ParamValue, Stage, Stages};
use crate::core::content::{
    BuiltOfRows, Bundle, Content, ContentFile, ContentId, ContentProblem, ErrorPlace, FileShape,
    FileWriter, InOrder, Loading, PartSpec, Parts, RowCheck, SchemaMark, fields_file, pieces_of,
};
use crate::core::render::origin::ORIGIN_REACH;
use crate::core::units::Meters;

pub type VfxShaderId = ContentId<VfxShaderDef>;

/// The bytes the parameter uniform spans, however few parameters a shader declares.
pub const PARAMS_BYTES: usize = 256;

/// Code that draws a surface: plain WGSL that defines the function its stage calls, under a comment
/// that says as JSON what it is for and what whoever uses it may set.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VfxShaderDef {
    /// What the shader draws, and so which names its code may use.
    #[schemars(title = "Draws")]
    #[serde(default = "effect_stage", skip_serializing_if = "is_effect_stage")]
    #[schemars(extend("default" = Stage::EFFECT))]
    pub stage: Stage,
    /// The one of its own numbers that says how far it moves a shape, such as leaves in the wind.
    /// The bounds and the shadow of a prop it draws are widened by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("it moves nothing"))]
    #[schemars(transform = SchemaMark::Part.with(true), title = "Moves the shape by")]
    pub reach: Option<String>,
    /// What whoever uses the shader may set, read in its code as params.name.
    // Their order lays them out in memory.
    #[serde(default, skip_serializing_if = "InOrder::is_empty")]
    pub params: InOrder<ShaderParam>,
    /// The file as it is, its opening comment with it, so every line of the code keeps its number.
    #[serde(skip)]
    pub code: String,
}

fn effect_stage() -> Stage {
    Stage::EFFECT
}

fn is_effect_stage(stage: &Stage) -> bool {
    *stage == Stage::EFFECT
}

impl Bundle for VfxShaderDef {
    const PARTS: &'static [PartSpec] = &[];

    fn read_parts(&mut self, parts: &mut Parts) {
        let code = parts.text(&format!(".{EXTENSION}"));
        self.code = code.unwrap_or_default();
    }

    fn write_parts(&self, _: &str, _: &mut FileWriter) -> std::io::Result<()> {
        Ok(())
    }

    fn code(&self) -> Option<&str> {
        Some(&self.code)
    }
}

/// A shader something is drawn by, filled with `params`: each parameter it leaves out keeps what
/// the shader says.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[schemars(transform = crate::core::content::laid_as_value)]
pub struct ShaderUse {
    /// The shader it is drawn by.
    pub shader: VfxShaderId,
    /// The values the shader is filled with. What is left out keeps what the shader says.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(title = "Options")]
    #[schemars(transform = SchemaMark::ParamsOf.with("shader"))]
    pub params: BTreeMap<String, ParamValue>,
}

impl ShaderUse {
    /// The shader is one of `stage`, and is filled only with the parameters it declares, each with
    /// a value of its kind and within its range.
    pub fn check(&self, content: &Content, stage: Stage, pointer: &str, check: &mut RowCheck) {
        let shader = self.shader.get(content);
        if shader.stage != stage {
            check.error(
                format!("{pointer}/shader"),
                "shader of another stage",
                format!("a shader that draws the {}", shader.stage.label()),
                format!("a shader that draws the {}", stage.label()),
            );
        }
        for (name, value) in &self.params {
            shader.check_fill(check, &format!("{pointer}/params/{name}"), name, *value);
        }
    }

    /// How far it moves the shape it draws.
    pub fn reach(&self, content: &Content) -> Meters {
        let shader = self.shader.get(content);
        shader.reach(|name| self.params.get(name).copied())
    }

    /// What it fills the shader's parameters with.
    pub fn uniform(&self, content: &Content) -> ParamsUniform {
        ParamsUniform::pack(self.shader.get(content), |name| {
            self.params.get(name).copied().map(ShaderValue::from)
        })
    }
}

/// The extension of a file of the language shaders are written in.
const EXTENSION: &str = "wgsl";

/// One thing whoever uses a shader may set. The form of its default says what it is: a yes or no,
/// a number or a colour.
#[derive(JsonSchema, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShaderParam {
    /// What it is when nothing sets it.
    pub default: ParamValue,
    /// The least a number may be set to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("not a number"))]
    pub min: Option<f32>,
    /// The most a number may be set to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Blank.with("not a number"))]
    pub max: Option<f32>,
}

#[derive(
    JsonSchema,
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    VariantArray,
    IntoStaticStr,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ParamKind {
    Number,
    Bool,
    Color,
}

/// What a shader is drawn on, as the prelude's `site.kind` and `SITE_*` constants name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "SCREAMING_SNAKE_CASE")]
pub enum SiteKind {
    Actor,
    Object,
    Area,
    Path,
    Text,
}

impl SiteKind {
    /// The site as a sentence names it: "an actor", "the screen".
    pub fn label(self) -> &'static str {
        match self {
            SiteKind::Actor => "an actor",
            SiteKind::Object => "an object",
            SiteKind::Area => "an area",
            SiteKind::Path => "a path",
            SiteKind::Text => "a text",
        }
    }
}

/// The body of an area site, as the prelude's `site.shape` and `SHAPE_*` constants name it; a site
/// without one is its image's box, or the corridor along a path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, VariantArray, IntoStaticStr)]
#[strum(serialize_all = "SCREAMING_SNAKE_CASE")]
pub enum BodyShape {
    #[default]
    None,
    Circle,
    Rect,
    Cone,
    Line,
}

/// Where each parameter sits in the uniform, by the layout rules WGSL gives the generated struct,
/// and what fills it when nothing else does.
#[derive(Clone, Debug, PartialEq)]
pub struct ParamSlot {
    pub name: String,
    pub kind: ParamKind,
    pub offset: usize,
    pub default: ParamValue,
}

/// Every shader row as composed, built once at load so every client compiles the same text the
/// load validated.
pub struct CompiledVfxShaders(pub HashMap<VfxShaderId, Arc<CompiledVfxShader>>);

/// A shader row's composed source, and the asset a program that draws holds it as.
pub struct CompiledVfxShader {
    pub source: String,
    name: String,
    wesl: bool,
    asset: OnceLock<Shader>,
}

impl BuiltOfRows for CompiledVfxShaders {
    fn pieces(&self, _: &Content) -> BTreeMap<String, String> {
        let shaders = self.0.iter();
        pieces_of(shaders.map(|(id, shader)| (id, (&shader.source, &shader.name, shader.wesl))))
    }
}

impl CompiledVfxShaders {
    /// Reads every shader as the asset it is drawn with, side by side: what a program that
    /// draws does as it loads, so the frame that takes the content in finds them read.
    pub fn read(&self) {
        self.0.par_iter().for_each(|(_, shader)| {
            shader.asset();
        });
    }
}

impl CompiledVfxShader {
    /// The shader composed from the file at `path` to `source`, in WESL where its stage composes
    /// that.
    fn of(path: &str, source: String, wesl: bool) -> CompiledVfxShader {
        let mut text = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut text);
        CompiledVfxShader {
            name: format!(
                "shader/{path}-{:016x}.{}",
                text.finish(),
                if wesl { "wesl" } else { "wgsl" }
            ),
            source,
            wesl,
            asset: OnceLock::new(),
        }
    }

    /// What its asset is named: by its file and its text, so a load keeps the pipelines compiled
    /// for every shader whose text it didn't change, and compiles anew the ones it did.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The asset it is drawn with, read when first asked for: reading it finds what its text
    /// imports, which for a game's worth of shaders holds a frame up.
    pub fn asset(&self) -> &Shader {
        self.asset.get_or_init(|| {
            if self.wesl {
                Shader::from_wesl(self.source.clone(), self.name.clone())
            } else {
                Shader::from_wgsl(self.source.clone(), self.name.clone())
            }
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShaderError {
    pub place: ErrorPlace,
    pub fault: ShaderFault,
    pub message: String,
}

/// What a shader is refused for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderFault {
    /// Its code doesn't compile as its stage asks.
    Code,
    /// It moves the shape it draws, and names no number that says how far.
    MovesUntold,
}

impl ParamKind {
    pub fn label(self) -> &'static str {
        match self {
            ParamKind::Bool => "bool",
            ParamKind::Number => "number",
            ParamKind::Color => "color",
        }
    }

    /// The kind as a designer reads it.
    pub fn said(self) -> &'static str {
        match self {
            ParamKind::Bool => "boolean",
            ParamKind::Number => "float",
            ParamKind::Color => "colour",
        }
    }

    // A flag reaches the shader as 0.0 or 1.0, which mixes and selects without a cast.
    fn wgsl(self) -> &'static str {
        match self {
            ParamKind::Bool | ParamKind::Number => "f32",
            ParamKind::Color => "vec4<f32>",
        }
    }

    fn size(self) -> usize {
        match self {
            ParamKind::Bool | ParamKind::Number => 4,
            ParamKind::Color => 16,
        }
    }
}

impl ShaderParam {
    pub fn kind(&self) -> ParamKind {
        self.default.kind()
    }

    /// The range a number is set within; a flag or a colour has none.
    pub fn range(&self) -> Option<(f32, f32)> {
        Some((self.min?, self.max?))
    }
}

impl VfxShaderDef {
    pub fn param(&self, name: &str) -> Option<&ShaderParam> {
        self.params.get(name)
    }

    /// Checks a value set of the param `name` at `at`: one the shader has, of its kind and within
    /// its range.
    pub fn check_fill(&self, check: &mut RowCheck, at: &str, name: &str, value: ParamValue) {
        let number = match value {
            ParamValue::Number(number) => Some(number),
            ParamValue::Bool(_) | ParamValue::Color(_) => None,
        };
        self.check_filled(check, at, name, (Some(value.kind()), number));
    }

    /// As [`check_fill`](Self::check_fill), of a value of which the kind and the number are known, or
    /// neither where whoever plays the shader sets it.
    pub(super) fn check_filled(
        &self,
        check: &mut RowCheck,
        at: &str,
        name: &str,
        (kind, number): (Option<ParamKind>, Option<f32>),
    ) {
        let Some(declared) = self.param(name) else {
            let known: Vec<&str> = self.params.names().collect();
            let expected = if known.is_empty() {
                "nothing: this shader takes no params".to_owned()
            } else {
                format!("one of {}", known.join(", "))
            };
            check.error(at, "unknown shader parameter", name, expected);
            return;
        };
        if let Some(kind) = kind
            && kind != declared.kind()
        {
            check.error(
                at,
                "wrong parameter kind",
                kind.label(),
                format!("a {}", declared.kind().label()),
            );
        }
        if let (Some(number), Some((min, max))) = (number, declared.range())
            && !(min..=max).contains(&number)
        {
            check.error(
                at,
                "parameter out of range",
                number,
                format!("{min}..{max}"),
            );
        }
    }

    /// How far a use of the shader that sets its params as `set` says moves the shape it draws.
    pub fn reach(&self, set: impl Fn(&str) -> Option<ParamValue>) -> Meters {
        let reach = self.reach.as_deref().and_then(|name| {
            let own = self.param(name)?.default;
            set(name).or(Some(own))
        });
        match reach {
            Some(ParamValue::Number(reach)) => Meters(f64::from(reach)),
            _ => Meters(0.0),
        }
    }

    pub fn layout(&self) -> Vec<ParamSlot> {
        layout(&self.params)
    }

    /// The shader's text as the pipeline compiles it for its stage: the row's file first, so its
    /// lines keep their numbers, then the header of the stage it runs on, the stage's prelude and
    /// the struct its parameters are read through.
    pub fn compose(&self, source: &str) -> String {
        self.composed(&(self.stage.spec().header)(), source)
    }

    /// The source goes first so its lines keep their numbers in what the validator reports; a WESL
    /// header's imports alone go before it, as the module must open with them.
    fn composed(&self, header: &str, source: &str) -> String {
        let prelude = (self.stage.spec().prelude)();
        let mut composed = String::with_capacity(source.len() + header.len() + prelude.len() + 512);
        let (imports, declarations) = split_imports(header);
        for import in imports {
            composed.push_str(import);
            composed.push('\n');
        }
        composed.push_str(source);
        if !source.ends_with('\n') {
            composed.push('\n');
        }
        for line in declarations {
            composed.push_str(line);
            composed.push('\n');
        }
        composed.push_str(&prelude);
        composed.push_str("\nstruct Params {\n");
        for (name, param) in self.params.iter() {
            composed.push_str(&format!("    {name}: {},\n", param.kind().wgsl()));
        }
        // WGSL has no empty struct.
        if self.params.is_empty() {
            composed.push_str("    _none: vec4<f32>,\n");
        }
        composed.push_str("}\n");
        composed
    }

    pub fn check_source(&self, source: &str) -> Result<String, ShaderError> {
        for required in self.stage.spec().required {
            if !source.contains(&format!("fn {required}(")) {
                return Err(ShaderError {
                    place: ErrorPlace::WholeFile,
                    fault: ShaderFault::Code,
                    message: format!("no {required} function"),
                });
            }
        }
        let checked = self.composed(&(self.stage.spec().check_header)(), source);
        let own_lines = source.lines().count();
        let moving = self.stage.spec().moving;
        let moves = validate(&checked, moving).map_err(|error| ShaderError {
            place: match error.place {
                ErrorPlace::Text { line, .. } if line > own_lines => ErrorPlace::WholeFile,
                place => place,
            },
            ..error
        })?;
        if let Some(MovingShape { placed_by, .. }) = moving
            && moves
            && !self.moves()
        {
            let named = format!("fn {placed_by}(");
            let line = source.lines().position(|line| line.contains(&named));
            return Err(ShaderError {
                place: line.map_or(ErrorPlace::WholeFile, |line| ErrorPlace::Text {
                    line: line + 1,
                    column: 1,
                }),
                fault: ShaderFault::MovesUntold,
                message: format!(
                    "{placed_by} moves the shape with the time or the weather, and no reach says how far"
                ),
            });
        }
        Ok(self.compose(source))
    }

    /// Whether it moves the shape it draws from moment to moment: one that names no number for how
    /// far is refused where it does.
    pub fn moves(&self) -> bool {
        self.reach.is_some()
    }
}

/// Every name the stages give a shader to read, in their headers and their preludes, and the
/// functions they make it define: what an editor highlights as the vfx vocabulary.
pub fn prelude_names() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for stage in Stages::get().all() {
        names.extend(stage.spec().required.iter().map(|name| (*name).to_owned()));
        names.extend(names_read(*stage));
    }
    names.sort();
    names.dedup();
    names
}

/// Every name a shader of `stage` is given to read or to call.
pub fn names_read(stage: Stage) -> Vec<String> {
    let spec = stage.spec();
    let given = spec.names.iter().map(|name| (*name).to_owned());
    let prelude = (spec.prelude)();
    let declared = prelude.lines().filter_map(|line| {
        line.strip_prefix("fn ")
            .and_then(|rest| rest.split_once('('))
            .or_else(|| line.strip_prefix("const ")?.split_once(':'))
            .map(|(name, _)| name.trim().to_owned())
    });
    given.chain(declared).collect()
}

impl ContentFile for VfxShaderDef {
    const TABLE: &'static str = "shader";
    const SHAPE: FileShape = FileShape::Source(&[EXTENSION]);

    fn check(&self, check: &mut RowCheck) {
        check.count(
            "/params",
            self.params.len(),
            0,
            super::MAX_PARAMS,
            "parameters",
        );
        for (name, param) in self.params.iter() {
            check_param_name(check, &format!("/params/{name}"), name);
            param.check(&format!("/params/{name}"), check);
        }
        if let Some(reach) = &self.reach {
            let number = self.param(reach).map(ShaderParam::kind) == Some(ParamKind::Number);
            if !number {
                check.error(
                    "/reach",
                    "no such number",
                    format!("reach names {reach}, which is no number of this shader"),
                    "one of the numbers whoever uses it may set",
                );
            }
        }
        let size = layout(&self.params)
            .last()
            .map_or(0, |slot| slot.offset + slot.kind.size());
        if size > PARAMS_BYTES {
            check.error(
                "/params",
                "parameters too large",
                format!("{size} bytes"),
                format!("at most {PARAMS_BYTES} bytes of parameters"),
            );
        }
    }
}

impl ShaderParam {
    fn check(&self, pointer: &str, check: &mut RowCheck) {
        let ParamValue::Number(default) = self.default else {
            if self.min.is_some() || self.max.is_some() {
                check.error(
                    format!("{pointer}/min"),
                    "range on a flag or color",
                    "a min or max",
                    "no range",
                );
            }
            return;
        };
        for (field, end, expected) in [
            ("min", self.min, "the least a number may be set to"),
            ("max", self.max, "the most a number may be set to"),
        ] {
            if end.is_none() {
                check.error(
                    format!("{pointer}/{field}"),
                    "range missing",
                    "nothing",
                    expected,
                );
            }
        }
        let Some((min, max)) = self.range() else {
            return;
        };
        if min >= max {
            check.error(
                format!("{pointer}/max"),
                "empty range",
                format!("{min}..{max}"),
                "a max above the min",
            );
        } else if !(min..=max).contains(&default) {
            check.error(
                format!("{pointer}/default"),
                "default out of range",
                default,
                format!("{min}..{max}"),
            );
        }
    }
}

/// A parameter is a field of the shader's `Params` struct, so it must be a WGSL identifier that
/// is not a reserved word, nor the field standing in for none, which alone starts with `_`.
pub fn check_param_name(check: &mut RowCheck, pointer: &str, name: &str) {
    let identifier = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit() || c == '_')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    if !identifier || naga::keywords::wgsl::RESERVED.contains(&name) {
        check.error(
            pointer,
            "invalid parameter name",
            name,
            "letters, digits and underscores, starting with a letter, not a WGSL reserved word",
        );
    }
}

/// Composes every shader that is to be worked out, beside those composed already.
pub fn compile_all(loading: &mut Loading) {
    if !loading.any_differ::<VfxShaderDef>() && loading.read_earlier().is_some() {
        loading.keep_built::<CompiledVfxShaders>();
        return;
    }
    let content = loading.content();
    let known = content.try_built::<CompiledVfxShaders>();
    let mut compiled = known.map_or_else(HashMap::new, |known| known.0.clone());
    compiled.retain(|id, _| !loading.is_over(VfxShaderDef::TABLE, id.raw()));
    for (id, def) in loading.rows::<VfxShaderDef>(&content) {
        let path = id.path(&content);
        let checked = if loading.rechecks(VfxShaderDef::TABLE, path) {
            def.check_source(&def.code)
        } else {
            Ok(def.compose(&def.code))
        };
        match checked {
            Ok(composed) => {
                let shader = CompiledVfxShader::of(path, composed, def.stage.composes_wesl());
                compiled.insert(id, Arc::new(shader));
            }
            Err(error) if error.fault == ShaderFault::MovesUntold => loading.file_error(
                fields_file(path),
                error.place,
                ContentProblem::new(
                    "shader doesn't say how far it moves",
                    error.message,
                    "reach, in the comment that opens the file, naming the one of its numbers that says how many metres it moves the shape at most",
                ),
            ),
            Err(error) => {
                let defining = def.stage.spec().required.join(", ");
                let undeclared = error
                    .undeclared(&def.code)
                    .map(|name| format!("; declare {name} in the comment that opens the file"));
                loading.file_error(
                    fields_file(path),
                    error.place,
                    ContentProblem::new(
                        "shader does not compile",
                        error.message,
                        format!(
                            "WGSL defining {defining} as the {} stage asks{}",
                            def.stage.label(),
                            undeclared.unwrap_or_default()
                        ),
                    ),
                )
            }
        }
    }
    loading.built(CompiledVfxShaders(compiled));
}

impl SiteKind {
    fn name(self) -> &'static str {
        self.into()
    }
}

impl BodyShape {
    fn name(self) -> &'static str {
        self.into()
    }
}

impl ShaderError {
    /// The param `code` reads that the shader doesn't have, where that is the error.
    fn undeclared<'c>(&self, code: &'c str) -> Option<&'c str> {
        let ErrorPlace::Text { line, column } = self.place else {
            return None;
        };
        let line = code.lines().nth(line.checked_sub(1)?)?;
        let (before, here) = line.split_at_checked(column.checked_sub(1)?)?;
        let name = here
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .next()?;
        (before.ends_with("params.") && !name.is_empty()).then_some(name)
    }
}

impl Display for ShaderError {
    fn fmt(&self, f: &mut Formatter) -> std::fmt::Result {
        match self.place {
            ErrorPlace::Text { line, column } => write!(f, "{line}:{column}: {}", self.message),
            _ => write!(f, "{}", self.message),
        }
    }
}

/// The prelude a shader drawn on a site is composed with: the site and the helpers a shader reads
/// it through.
const SITE_PRELUDE: &str = include_str!("prelude.wgsl");
/// The header of a shader drawn on a quad: its vertex output, its bindings in the group `GROUP`
/// stands for, `sample` and the fragment entry, which calls the shader's `vfx`.
const QUAD_HEADER: &str = include_str!("quad.wgsl");
/// The header of an effect shader, the plain WGSL the validator reads in its place, and the
/// helpers every effect shader is composed with.
const EFFECT_HEADER: &str = include_str!("effect.wesl");
const EFFECT_CHECK_HEADER: &str = include_str!("effect_check.wgsl");
const EFFECT_PRELUDE: &str = include_str!("effect_prelude.wgsl");
/// Numbers drawn from seeds, which the prelude and the helpers of features read alike.
const HASH_HELPERS: &str = include_str!("hash.wgsl");
/// The frame's globals as the validator sees them, where the runtime headers import bevy's.
pub const CLOCK_CHECK: &str = "struct Globals {\n    time: f32,\n    delta_time: f32,\n    frame_count: u32,\n}\n@group(0) @binding(11) var<uniform> globals: Globals;";

/// The hashes helpers of features may draw on, for a shader composed with them and no prelude.
pub fn hash_helpers() -> String {
    format!(
        "{HASH_HELPERS}\nconst WORLD_REPEAT: f32 = {:?};\n",
        ORIGIN_REACH.0 as f32
    )
}

/// The prelude of every stage whose shaders draw on a site: the site, its helpers, and the
/// constants that name its kinds and shapes.
pub fn site_prelude() -> String {
    let mut prelude = format!(
        "{}\n{}\n",
        SITE_PRELUDE.replace("PATH_POINTS", &format!("{MAX_PATH_POINTS}u")),
        hash_helpers()
    );
    for (index, kind) in SiteKind::VARIANTS.iter().enumerate() {
        prelude.push_str(&format!("const SITE_{}: u32 = {index}u;\n", kind.name()));
    }
    for (index, shape) in BodyShape::VARIANTS.iter().enumerate() {
        prelude.push_str(&format!("const SHAPE_{}: u32 = {index}u;\n", shape.name()));
    }
    prelude
}

pub(super) fn quad_header(group: u32) -> String {
    QUAD_HEADER.replace("GROUP", &group.to_string())
}

pub(super) fn effect_header() -> String {
    EFFECT_HEADER.to_owned()
}

pub(super) fn effect_check_header() -> String {
    format!("{EFFECT_CHECK_HEADER}\n{CLOCK_CHECK}")
}

pub(super) fn effect_prelude() -> String {
    EFFECT_PRELUDE.to_owned()
}

fn layout(params: &InOrder<ShaderParam>) -> Vec<ParamSlot> {
    let mut cursor: usize = 0;
    params
        .iter()
        .map(|(name, param)| {
            let kind = param.kind();
            let align = kind.size();
            let offset = cursor.div_ceil(align) * align;
            cursor = offset + kind.size();
            ParamSlot {
                name: name.to_owned(),
                kind,
                offset,
                default: param.default,
            }
        })
        .collect()
}

/// Parses and validates a composed shader as the GPU driver would, headless, once per text: a
/// folder loads again on every edit in the editor, its shaders mostly as they were, and naga's
/// parse and validation of one outweighs the rest of its load.
///
/// Tells whether the shader moves the shape it draws, where `moving` says how one of its stage may.
fn validate(composed: &str, moving: Option<MovingShape>) -> Result<bool, ShaderError> {
    static VALIDATED: LazyLock<Mutex<HashMap<blake3::Hash, Result<bool, ShaderError>>>> =
        LazyLock::new(Mutex::default);
    let key = blake3::hash(composed.as_bytes());
    let known = VALIDATED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
        .cloned();
    known.unwrap_or_else(|| {
        let validated = validate_now(composed, moving);
        VALIDATED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, validated.clone());
        validated
    })
}

fn validate_now(composed: &str, moving: Option<MovingShape>) -> Result<bool, ShaderError> {
    let module = naga::front::wgsl::parse_str(composed).map_err(|error| ShaderError {
        place: place(error.location(composed)),
        fault: ShaderFault::Code,
        message: error.message().to_owned(),
    })?;
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    );
    let info = validator.validate(&module).map_err(|error| ShaderError {
        place: place(error.location(composed)),
        fault: ShaderFault::Code,
        message: chain(error.as_inner()),
    })?;
    // What a function uses, the functions it calls use too.
    let uses = |name: &str| {
        (module.functions.iter())
            .find(|(_, function)| function.name.as_deref() == Some(name))
            .map(|(function, _)| {
                (module.global_variables.iter())
                    .map(|(global, _)| global)
                    .filter(|&global| !info[function][global].is_empty())
                    .collect::<HashSet<_>>()
            })
            .unwrap_or_default()
    };
    Ok(moving
        .is_some_and(|moving| !uses(moving.placed_by).is_disjoint(&uses(moving.passing_read_by))))
}

fn place(location: Option<naga::SourceLocation>) -> ErrorPlace {
    match location {
        Some(location) => ErrorPlace::Text {
            line: location.line_number as usize,
            column: location.line_position as usize,
        },
        None => ErrorPlace::WholeFile,
    }
}

fn chain(error: &dyn std::error::Error) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        message.push_str(": ");
        message.push_str(&cause.to_string());
        source = cause.source();
    }
    message
}

/// A header's imports, each with the `@if`/`@elif`/`@else` line that guards it and every line it
/// runs on to its `;`, apart from its declarations, so the imports can lead the composed shader.
fn split_imports(header: &str) -> (Vec<&str>, Vec<&str>) {
    let mut imports = Vec::new();
    let mut declarations = Vec::new();
    let mut guard: Option<&str> = None;
    let mut importing = false;
    for line in header.lines() {
        if importing {
            imports.push(line);
            importing = !line.contains(';');
            continue;
        }
        if line.starts_with("@if(") || line.starts_with("@elif(") || line == "@else" {
            if let Some(earlier) = guard.replace(line) {
                declarations.push(earlier);
            }
            continue;
        }
        let into = if line.starts_with("import ") {
            importing = !line.contains(';');
            &mut imports
        } else {
            &mut declarations
        };
        into.extend(guard.take());
        into.push(line);
    }
    declarations.extend(guard);
    (imports, declarations)
}
