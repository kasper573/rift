//! Saved groups: things of an area kept in a file for reuse, whose copies follow the file but for
//! what each says of its own, and what an area's scene comes to with its copies laid out.

use std::collections::BTreeMap;
use std::ops::Deref;
use std::sync::{Arc, OnceLock};

use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::keyed::SceneNodeKey;
use super::laid_scene::ModuleKey;
use super::prop::PropLight;
use super::scene::{self, SceneGroup, SceneNode, scene_file};
use super::thing::StandsOn;
use super::{AreaId, AreaModule, LaidModule};
use crate::core::content::id::nearest;
use crate::core::content::load::{ParseError, parse_value, shape_problem};
use crate::core::content::locate::escape;
use crate::core::content::over::Said;
use crate::core::content::{
    Content, ContentFile, ContentId, ContentProblem, ContentScope, RowCheck, SchemaMark, serial,
    with_content,
};
use crate::core::math::{Pos, Rect};
use crate::core::units::{Degrees, Meters, Seconds};
use crate::systems::GameSettings;

pub type GroupId = ContentId<GroupDef>;

/// Copies nest at most this deep.
pub const MAX_DEPTH: usize = 8;
/// How many things a copy comes to at the most, those of the copies in it among them.
pub const MAX_PARTS: usize = 4096;
/// How many modules an area holds flattened on any tile of its ground, and bound to no stretch of
/// it.
pub const MAX_AREA_PARTS: usize = 65_536;

/// Things of an area saved for reuse. Its copies follow it: what is changed here changes in each,
/// but where a copy says otherwise.
#[derive(JsonSchema, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupDef {
    /// The things it holds, each placed from the group's own foot.
    #[schemars(transform = SchemaMark::Essential.with(true))]
    pub children: Vec<SceneNode>,
}

/// A copy of a saved group standing in an area, or in another saved group.
#[derive(JsonSchema, Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupCopy {
    /// What it is called in the scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(transform = SchemaMark::Name.with(true))]
    #[schemars(transform = SchemaMark::Blank.with("called by its group"))]
    pub name: Option<String>,
    /// The saved group this is a copy of.
    pub based_on: GroupId,
    /// Where the group's foot stands.
    #[schemars(with = "serial::PosRow")]
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")]
    #[schemars(transform = SchemaMark::Essential.with(true))]
    #[schemars(transform = SchemaMark::Lacked.with("a place"))]
    pub at: Pos<Meters>,
    /// How far the copy is turned.
    #[schemars(extend("default" = 0.0))]
    #[serde(default, skip_serializing_if = "Degrees::is_zero")]
    pub turn: Degrees,
    /// What this copy says of its own of a thing in the file, by the thing's name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    #[schemars(transform = crate::core::content::laid_as_group)]
    #[schemars(transform = SchemaMark::Blank.with("just as its file"))]
    pub own: BTreeMap<String, Said>,
}

/// Where the things of a group's file are held in it.
pub const CHILDREN: &str = "/children";

impl ContentFile for GroupDef {
    const TABLE: &'static str = "group";
    const BASED: bool = true;

    fn parse(value: &Value) -> Result<GroupDef, ParseError> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct GroupFile {
            children: Vec<Value>,
        }
        let GroupFile { children } = parse_value(value)?;
        let read = scene::nodes_of(&children, CHILDREN);
        match read.problems.into_iter().next() {
            None => Ok(GroupDef {
                children: read.nodes,
            }),
            Some(problem) => Err(problem),
        }
    }

    fn check(&self, cx: &mut RowCheck) {
        if self.children.is_empty() {
            cx.gap(CHILDREN, "holds nothing", "something to lay");
        }
        for (pointer, problem) in scene::structure_faults(&self.children, CHILDREN) {
            cx.problem(pointer, problem);
        }
        let mut seen: Vec<&str> = Vec::new();
        scene::walk(&self.children, &mut |pointer, node, _| {
            let Some(name) = node.name() else {
                return;
            };
            if seen.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                cx.error(
                    format!("{CHILDREN}{pointer}/name"),
                    "duplicate name",
                    format!("{name:?} twice in one group"),
                    "names unique in the whole file, since a copy names its things by them",
                );
            }
            seen.push(name);
        });
    }
}

impl GroupDef {
    /// The names a copy may say something of its own of.
    pub fn names(&self) -> Vec<&str> {
        let mut names = Vec::new();
        scene::walk(&self.children, &mut |_, node, _| names.extend(node.name()));
        names
    }
}

/// A module that a node of a scene lays, groups dissolved and copies laid out, told from the node on.
#[derive(Clone)]
pub struct Flattened {
    pub module: LaidModule,
    /// The copies it came through, each with the path of the node in that group's file that is the
    /// module or the next copy.
    pub chain: Vec<(GroupId, String)>,
    /// For a scatter a building is dressed with, the place of its dressing among its kind's: the
    /// building is the module before it brought by the same node.
    pub dressing: Option<usize>,
    /// The light a thing shines, its own laid over its prop's.
    pub light: Option<PropLight>,
    /// Which floor a thing stands on, and how far over it.
    pub stands: Option<StandsOn>,
    /// Where the foot of the outermost copy it came through stands: heights its file gives count
    /// from the ground there.
    pub foot: Option<Pos<Meters>>,
    /// Where a copy says something of its own of it, which is then where what is wrong with it is
    /// told.
    pub(super) said_at: Option<FlattenAt>,
    pub(super) written: OnceLock<String>,
}

/// How it is written follows from the rest, and is worked out only of some.
impl PartialEq for Flattened {
    fn eq(&self, other: &Flattened) -> bool {
        let Flattened {
            module,
            chain,
            dressing,
            light,
            stands,
            foot,
            said_at,
            written: _,
        } = self;
        *module == other.module
            && *chain == other.chain
            && *dressing == other.dressing
            && *light == other.light
            && *stands == other.stands
            && *foot == other.foot
            && *said_at == other.said_at
    }
}

impl Flattened {
    fn new(module: LaidModule, chain: Vec<(GroupId, String)>) -> Flattened {
        Flattened {
            module,
            chain,
            dressing: None,
            light: None,
            stands: None,
            foot: None,
            said_at: None,
            written: OnceLock::new(),
        }
    }

    /// The module as it is written, ids as the paths they name in `content`, the content it was
    /// flattened in. Written once: a load holds a module to its rules again by how it was written
    /// in the load before.
    pub fn written(&self, content: &Content) -> &str {
        self.written.get_or_init(|| {
            with_content(ContentScope::of(content), || {
                serde_json::to_string(&(&self.module, &self.light)).unwrap_or_default()
            })
            .0
        })
    }

    /// Which node of which saved group it is, where a copy brings it: one the scene holds itself is told
    /// by where that holds it.
    pub fn brought_as(&self, content: &Content) -> Option<String> {
        let ((group, pointer), through) = self.chain.split_last()?;
        let mut text = format!("node {pointer} of {}", group.name(content));
        if !through.is_empty() {
            let through: Vec<&str> = (through.iter())
                .map(|(group, _)| group.name(content))
                .collect();
            text.push_str(&format!(", through {}", through.join(" → ")));
        }
        Some(text)
    }

    /// The file and JSON pointer the module is written at, where the scene of `of` holds the node that
    /// lays it at `origin`: that node, or the copy that says something of its own of it.
    pub fn site(&self, origin: &str, content: &Content, of: SceneOf) -> (String, String) {
        let own = match self.chain.last() {
            None => FlattenAt::Scene(String::new()),
            Some((group, pointer)) => FlattenAt::Group(*group, pointer.clone()),
        };
        let at = self.said_at.as_ref().unwrap_or(&own);
        at.in_scene(origin).site(content, of)
    }
}

/// A module of a scene, with where the scene lays it. A copy shares the module.
#[derive(Clone)]
pub struct PlacedModule {
    pub key: ModuleKey,
    /// The path of the node in the scene that is the module or brings it.
    pub origin: Arc<str>,
    pub laid: Arc<Flattened>,
}

impl Deref for PlacedModule {
    type Target = Flattened;

    fn deref(&self) -> &Flattened {
        &self.laid
    }
}

impl PlacedModule {
    /// The file and JSON pointer the module is written at, in the scene of `of`.
    pub fn site(&self, content: &Content, of: SceneOf) -> (String, String) {
        self.laid.site(&self.origin, content, of)
    }

    /// The copy it came through last, told apart from every other of its area: none for a module
    /// the area's own scene holds.
    pub fn copy(&self) -> Option<CopyKey> {
        let (_, through) = self.chain.split_last()?;
        let through = through.iter().map(|(_, pointer)| pointer.as_str());
        let key: Vec<&str> = std::iter::once(&*self.origin).chain(through).collect();
        Some(CopyKey(key.join(" ").into()))
    }
}

/// One copy of a saved group in an area: the things in it know one another by their names, and
/// those of no other copy.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CopyKey(Arc<str>);

/// What a scene, or a node of one, comes to: the modules, each an `M`.
pub struct Flattening<M = PlacedModule> {
    pub modules: Vec<M>,
    /// Every group laid, at any depth.
    pub groups: Vec<GroupId>,
    /// What breaks the rules a node keeps alone, each once.
    pub refused: Vec<FlattenError>,
}

impl<M> Default for Flattening<M> {
    fn default() -> Flattening<M> {
        Flattening {
            modules: Vec::new(),
            groups: Vec::new(),
            refused: Vec::new(),
        }
    }
}

/// What a module may be laid by besides its own fields and the content, each asked only where it
/// decides something.
pub(super) trait LaidBy: Sync {
    fn bounds(&self) -> Rect<Meters>;

    /// How long after they fell the game has what lives somewhere back.
    fn respawn(&self) -> Option<Seconds>;
}

struct LaidInGame<'a> {
    content: &'a Content,
    bounds: Rect<Meters>,
}

impl LaidBy for LaidInGame<'_> {
    fn bounds(&self) -> Rect<Meters> {
        self.bounds
    }

    fn respawn(&self) -> Option<Seconds> {
        respawn_of(self.content)
    }
}

impl Flattening {
    /// Strews each building round with its kind's dressing, as [`dressed`] does.
    pub fn dress(&mut self, content: &Content, noon: impl Fn() -> Option<Degrees>) {
        let modules = std::mem::take(&mut self.modules);
        for of_node in modules.chunk_by(|one, other| one.key.node == other.key.node) {
            let (node, origin) = (of_node[0].key.node, of_node[0].origin.clone());
            let laid = of_node.iter().map(|placed| placed.laid.clone());
            let laid = dressed(content, laid, &noon);
            self.modules.extend(placed_by(node, origin, laid));
        }
    }
}

/// `modules`, each building among them strewn round with its kind's dressing, `noon` the way the sun
/// stands at noon over the area under a sky that has one: each patch right after its building.
pub(super) fn dressed(
    content: &Content,
    modules: impl IntoIterator<Item = Arc<Flattened>>,
    noon: &dyn Fn() -> Option<Degrees>,
) -> Vec<Arc<Flattened>> {
    let mut dressed = Vec::new();
    for laid in modules {
        let dressing = match &laid.module {
            LaidModule::Building(building) => building.dressing(content, noon),
            _ => Vec::new(),
        };
        let patches = dressing.into_iter().map(|(index, strewn)| Flattened {
            dressing: Some(index),
            ..Flattened::new(LaidModule::Strewn(strewn), laid.chain.clone())
        });
        let patches: Vec<Arc<Flattened>> = patches.map(Arc::new).collect();
        dressed.push(laid);
        dressed.extend(patches);
    }
    dressed
}

/// What a node that goes by `node` lays, where its scene holds it at `origin`.
pub(super) fn placed_by(
    node: SceneNodeKey,
    origin: Arc<str>,
    laid: impl IntoIterator<Item = Arc<Flattened>>,
) -> impl Iterator<Item = PlacedModule> {
    (0..).zip(laid).map(move |(nth, laid)| PlacedModule {
        key: ModuleKey { node, nth },
        origin: origin.clone(),
        laid,
    })
}

/// Whose scene is flattened: an area's, or a saved group's own things.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneOf {
    Area(AreaId),
    Group(GroupId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlattenAt {
    /// A JSON pointer in the scene flattened.
    Scene(String),
    /// A JSON pointer among the things of a group's file.
    Group(GroupId, String),
}

impl FlattenAt {
    /// The file and the JSON pointer it is, where the scene flattened is that of `of`.
    pub fn site(&self, content: &Content, of: SceneOf) -> (String, String) {
        let in_group = |group: GroupId, pointer: &str| {
            let file = group.path(content).to_owned();
            (file, format!("{CHILDREN}{pointer}"))
        };
        match (self, of) {
            (FlattenAt::Scene(pointer), SceneOf::Area(area)) => {
                (scene_file(area.path(content)), pointer.clone())
            }
            (FlattenAt::Scene(pointer), SceneOf::Group(group)) => in_group(group, pointer),
            (FlattenAt::Group(group, pointer), _) => in_group(*group, pointer),
        }
    }

    /// A place told from a node on, as one of the scene that holds the node at `path`.
    pub(super) fn in_scene(&self, path: &str) -> FlattenAt {
        match self {
            FlattenAt::Scene(pointer) => FlattenAt::Scene(format!("{path}{pointer}")),
            FlattenAt::Group(..) => self.clone(),
        }
    }

    fn within(&self, field: &str) -> FlattenAt {
        match self {
            FlattenAt::Scene(pointer) => FlattenAt::Scene(format!("{pointer}{field}")),
            FlattenAt::Group(group, pointer) => {
                FlattenAt::Group(*group, format!("{pointer}{field}"))
            }
        }
    }

    fn pointer(&self) -> &str {
        match self {
            FlattenAt::Scene(pointer) | FlattenAt::Group(_, pointer) => pointer,
        }
    }

    fn at(&self, pointer: String) -> FlattenAt {
        match self {
            FlattenAt::Scene(_) => FlattenAt::Scene(pointer),
            FlattenAt::Group(group, _) => FlattenAt::Group(*group, pointer),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlattenError {
    pub at: FlattenAt,
    pub problem: ContentProblem,
}

impl FlattenError {
    /// What is wrong with a node by itself, as one of the scene that holds the node at `path`.
    pub(super) fn in_scene(&self, path: &str) -> FlattenError {
        FlattenError {
            at: self.at.in_scene(path),
            problem: self.problem.clone(),
        }
    }
}

/// The modules an area's scene adds up to on ground within `bounds`, in tree order: groups dissolve and
/// each copy brings its file's things, placed.
pub fn flatten(
    content: &Content,
    nodes: &[SceneNode],
    bounds: Rect<Meters>,
    errors: &mut Vec<FlattenError>,
) -> Flattening {
    flatten_kept(content, nodes, bounds, &|_| true, errors)
}

/// `flatten`, leaving out every module node `keep` refuses. A node is named by its path: its
/// pointer in the scene, then for a node a copy brings, its pointer in each group on the way to it.
pub fn flatten_kept(
    content: &Content,
    nodes: &[SceneNode],
    bounds: Rect<Meters>,
    keep: &dyn Fn(&[&str]) -> bool,
    errors: &mut Vec<FlattenError>,
) -> Flattening {
    let by = LaidInGame { content, bounds };
    let mut found = Vec::new();
    scene::walk(nodes, &mut |pointer, node, _| {
        if let SceneNode::Module(module) = node
            && keep(&[pointer])
        {
            found.push((pointer.to_owned(), module));
        }
    });
    let checks: Vec<RowCheck> = found
        .par_iter()
        .map(|(_, module)| laid_alone(module, ""))
        .collect();
    let mut whole = Flattening::default();
    for (nth, ((pointer, module), check)) in (0..).zip(found.into_iter().zip(checks)) {
        let mut wrong = Vec::new();
        let mut laid = Laid::new(content, &by, &mut wrong);
        laid.node(module, &pointer, check, keep);
        let laid = laid.flattening;
        errors.extend(wrong.iter().map(|error| error.in_scene(&pointer)));
        for refused in laid.refused {
            let refused = refused.in_scene(&pointer);
            if !whole
                .refused
                .iter()
                .any(|other: &FlattenError| other.at == refused.at)
            {
                whole.refused.push(refused);
            }
        }
        whole.groups.extend(laid.groups);
        whole
            .modules
            .extend(placed_by(SceneNodeKey(nth), pointer.into(), laid.modules));
    }
    whole
}

pub(super) fn respawn_of(content: &Content) -> Option<Seconds> {
    let settings = content.try_built::<GameSettings>()?;
    Some(settings.respawn)
}

/// What one module node lays by itself, every pointer told from the node on: the node's own is empty.
pub(super) fn flatten_node(
    content: &Content,
    module: &AreaModule,
    by: &dyn LaidBy,
    errors: &mut Vec<FlattenError>,
) -> Flattening<Arc<Flattened>> {
    let mut laid = Laid::new(content, by, errors);
    let check = laid_alone(module, "");
    laid.node(module, "", check, &|_| true);
    laid.flattening
}

/// A saved group flattened by itself, its foot at `foot` on ground that is flat at 0, leaving out
/// every module node `keep` refuses, named by its path as `flatten_kept` names it. Origins are
/// pointers among the group's things, as an area's are in the area's scene.
pub fn flatten_group(
    content: &Content,
    group: GroupId,
    foot: Pos<Meters>,
    keep: &dyn Fn(&[&str]) -> bool,
    errors: &mut Vec<FlattenError>,
) -> Flattening {
    let bounds = Rect::zero();
    let by = LaidInGame { content, bounds };
    let mut laid = Laid::new(content, &by, errors);
    let copy = GroupCopy {
        name: None,
        based_on: group,
        at: foot,
        turn: Degrees(0.0),
        own: BTreeMap::new(),
    };
    laid.expand(
        &copy,
        &Copied {
            origin: String::new(),
            chain: Vec::new(),
            at: FlattenAt::Group(group, String::new()),
            own: Vec::new(),
            foot,
            keep: &|path| keep(&path[1..]),
        },
    );
    let Flattening {
        modules,
        groups,
        refused,
    } = laid.flattening;
    let mut placed: Vec<PlacedModule> = Vec::new();
    for laid in modules {
        let mut laid = Arc::unwrap_or_clone(laid);
        let (_, origin) = laid.chain.remove(0);
        laid.foot = None;
        let (node, nth) = match placed.last() {
            None => (0, 0),
            Some(last) if *last.origin == *origin => (last.key.node.0, last.key.nth + 1),
            Some(last) => (last.key.node.0 + 1, 0),
        };
        placed.push(PlacedModule {
            key: ModuleKey {
                node: SceneNodeKey(node),
                nth,
            },
            origin: origin.into(),
            laid: Arc::new(laid),
        });
    }
    Flattening {
        modules: placed,
        groups,
        refused,
    }
}

/// The parts of `copy` as an ordinary group holds them: its file's things with what the copy says
/// of its own laid over them, moved and turned to where the copy has them. Copies inside stay
/// copies, holding what this one says of theirs. `group` is its file as read among `scope`'s paths.
pub fn standing_alone(
    scope: &ContentScope,
    group: &GroupDef,
    copy: &GroupCopy,
) -> Result<SceneGroup, Vec<FlattenError>> {
    let mut errors = Vec::new();
    let at = FlattenAt::Group(copy.based_on, String::new());
    let own = [OwnLayer {
        own: &copy.own,
        at: at.clone(),
    }];
    let children = alone(
        scope,
        (&group.children, &at),
        &own,
        (copy.at, copy.turn),
        &mut errors,
    );
    if errors.is_empty() {
        Ok(SceneGroup {
            name: copy.name.clone(),
            children,
        })
    } else {
        Err(errors)
    }
}

fn alone(
    scope: &ContentScope,
    (nodes, at): (&[SceneNode], &FlattenAt),
    own: &[OwnLayer],
    (foot, turn): (Pos<Meters>, Degrees),
    errors: &mut Vec<FlattenError>,
) -> Vec<SceneNode> {
    let mut stood = Vec::new();
    for node in nodes {
        let said = said_of(node, own);
        if said.left_out {
            continue;
        }
        match node {
            SceneNode::Group(group) => stood.push(SceneNode::Group(SceneGroup {
                name: group.name.clone(),
                children: alone(scope, (&group.children, at), own, (foot, turn), errors),
            })),
            SceneNode::Module(module) => match module.with_own(scope, &said.fields()) {
                Ok(mut module) => {
                    module.place(foot, turn);
                    stood.push(SceneNode::module(module));
                }
                Err(error) => errors.push(FlattenError {
                    at: at.within(&error.pointer),
                    problem: *error.problem,
                }),
            },
        }
    }
    stood
}

/// What one copy says of its own, and where it says it.
#[derive(Clone)]
struct OwnLayer<'a> {
    own: &'a BTreeMap<String, Said>,
    at: FlattenAt,
}

/// What the copies round a node say of it, the innermost first.
struct SaidOf<'a> {
    left_out: bool,
    layers: Vec<(&'a Map<String, Value>, FlattenAt)>,
}

impl<'a> SaidOf<'a> {
    fn fields(&self) -> Vec<&'a Map<String, Value>> {
        self.layers.iter().map(|(fields, _)| *fields).collect()
    }
}

fn said_of<'a>(node: &SceneNode, own: &[OwnLayer<'a>]) -> SaidOf<'a> {
    let mut said = SaidOf {
        left_out: false,
        layers: Vec::new(),
    };
    let Some(name) = node.name() else {
        return said;
    };
    for layer in own {
        match layer.own.get(name) {
            None => {}
            Some(Said::TakenOff) => said.left_out = true,
            Some(Said::Differs(fields)) => said
                .layers
                .push((fields, layer.at.within(&format!("/own/{}", escape(name))))),
        }
    }
    said
}

/// A copy being laid out: how it was come to, and what the copies round it say of its things.
struct Copied<'a> {
    /// The pointer of the node of the scene that brings it, which `keep` is asked by.
    origin: String,
    chain: Vec<(GroupId, String)>,
    /// Where the copy is written: in the area's scene, or in the file of the group that holds it.
    at: FlattenAt,
    /// What each copy round it says of its things, the innermost first.
    own: Vec<OwnLayer<'a>>,
    foot: Pos<Meters>,
    keep: &'a dyn Fn(&[&str]) -> bool,
}

/// What a scene comes to as it is flattened.
struct Laid<'a> {
    content: &'a Content,
    by: &'a dyn LaidBy,
    flattening: Flattening<Arc<Flattened>>,
    errors: &'a mut Vec<FlattenError>,
}

impl<'a> Laid<'a> {
    fn new(
        content: &'a Content,
        by: &'a dyn LaidBy,
        errors: &'a mut Vec<FlattenError>,
    ) -> Laid<'a> {
        Laid {
            content,
            by,
            flattening: Flattening::default(),
            errors,
        }
    }

    /// Lays a module node, with what `check` found of the rules it keeps alone, every pointer told from
    /// the node on: `keep` alone is asked by the pointer `origin` its scene holds it at.
    fn node(
        &mut self,
        module: &AreaModule,
        origin: &str,
        check: RowCheck,
        keep: &dyn Fn(&[&str]) -> bool,
    ) {
        let at = FlattenAt::Scene(String::new());
        match module {
            AreaModule::Group(copy) => self.expand(
                copy,
                &Copied {
                    origin: origin.to_owned(),
                    chain: Vec::new(),
                    at,
                    own: vec![],
                    foot: copy.at,
                    keep,
                },
            ),
            module => {
                let brought = |module| Flattened::new(module, Vec::new());
                self.lay(module.clone(), brought, at, check);
            }
        }
    }

    fn refuse(&mut self, at: FlattenAt, rule: &'static str, found: String, expected: String) {
        self.errors.push(FlattenError {
            at,
            problem: ContentProblem::new(rule, found, expected),
        });
    }

    /// Lays `module`, written at `at` and brought as `brought` says, with what `check` found of the
    /// rules it keeps alone.
    fn lay(
        &mut self,
        module: AreaModule,
        brought: impl Fn(LaidModule) -> Flattened,
        at: FlattenAt,
        mut check: RowCheck,
    ) {
        let content = self.content;
        let pointer = at.pointer();
        let mut one = |laid: LaidModule| self.flattening.modules.push(Arc::new(brought(laid)));
        match module {
            AreaModule::Thing(thing) => {
                if let Some(laid) = thing.laid(content, pointer, &mut check) {
                    self.flattening.modules.push(Arc::new(Flattened {
                        light: laid.light,
                        stands: Some(laid.stands),
                        ..brought(laid.module)
                    }));
                }
            }
            AreaModule::Life(life) => {
                let laid = life.lowered(content, pointer, || self.by.respawn(), &mut check);
                laid.into_iter().for_each(one);
            }
            AreaModule::Place(place) => {
                place.lowered(|| self.by.bounds()).into_iter().for_each(one);
            }
            AreaModule::Building(building) => {
                let laid = building.laid(content, pointer, &mut check);
                laid.map(LaidModule::Building).into_iter().for_each(one);
            }
            AreaModule::Floor(floor) => one(LaidModule::Floor(floor)),
            AreaModule::Wall(run) => one(LaidModule::Wall(run)),
            AreaModule::Way(way) => {
                way.check_made(content, pointer, &mut check);
                one(match way.climb(content) {
                    Some(climb) => LaidModule::Climb(climb),
                    None => LaidModule::Way(way),
                });
            }
            AreaModule::Group(_) => {}
        }
        for error in check.into_errors() {
            let at = at.at(error.pointer);
            let refused = &mut self.flattening.refused;
            if !refused.iter().any(|refused| refused.at == at) {
                refused.push(FlattenError {
                    at,
                    problem: error.problem,
                });
            }
        }
    }

    /// Lays the things of the file of `copy`, come to as `copied` says.
    fn expand(&mut self, copy: &GroupCopy, copied: &Copied) {
        let content = self.content;
        let group = copy.based_on;
        let Some(def) = group.try_get(content) else {
            self.flattening.groups.push(group);
            return;
        };
        let depth = copied.chain.len() + 1;
        if depth > MAX_DEPTH {
            return self.refuse(
                copied.at.clone(),
                "nested too deep",
                format!("{depth} deep: {}", self.holding(&copied.chain, group)),
                format!("at most {MAX_DEPTH} copies in one another"),
            );
        }
        if copied.chain.iter().any(|(held, _)| *held == group) {
            return self.refuse(
                copied.at.clone(),
                "a group that holds itself",
                self.holding(&copied.chain, group),
                "a group that never holds itself, at any depth".to_owned(),
            );
        }
        self.flattening.groups.push(group);
        let mut own = vec![OwnLayer {
            own: &copy.own,
            at: copied.at.clone(),
        }];
        own.extend(copied.own.iter().cloned());
        self.check_named(group, def, &own[..1]);
        let start = self.flattening.modules.len();
        self.expand_nodes(copy, copied, (&def.children, ""), &own);
        let parts = &self.flattening.modules[start..];
        if parts.len() > MAX_PARTS {
            let found = format!("{} comes to {}", group.name(content), parts.len());
            self.refuse(
                copied.at.clone(),
                "too many parts",
                found,
                format!("at most {MAX_PARTS} things in one copy"),
            );
        }
    }

    /// Lays `nodes`, held at `prefix` in the file of `copy`, but those the copies round them leave
    /// out.
    fn expand_nodes(
        &mut self,
        copy: &GroupCopy,
        copied: &Copied,
        (nodes, prefix): (&[SceneNode], &str),
        own: &[OwnLayer],
    ) {
        let content = self.content;
        for (index, node) in nodes.iter().enumerate() {
            let pointer = format!("{prefix}/{index}");
            let said = said_of(node, own);
            if said.left_out {
                continue;
            }
            let module = match node {
                SceneNode::Group(group) => {
                    if let Some((fields, at)) = said.layers.first()
                        && let Some(field) = fields.keys().next()
                    {
                        self.refuse(
                            at.within(&format!("/{}", escape(field))),
                            "unknown field",
                            field.clone(),
                            "null, which leaves the group out of the copy".to_owned(),
                        );
                    }
                    let inner = format!("{pointer}/children");
                    self.expand_nodes(copy, copied, (&group.children, &inner), own);
                    continue;
                }
                SceneNode::Module(module) => module,
            };
            let above = std::iter::once(copied.origin.as_str())
                .chain(copied.chain.iter().map(|(_, pointer)| pointer.as_str()));
            let path: Vec<&str> = above.chain([pointer.as_str()]).collect();
            if !(copied.keep)(&path) {
                continue;
            }
            let mut chain = copied.chain.clone();
            chain.push((copy.based_on, pointer.clone()));
            let in_file = FlattenAt::Group(copy.based_on, pointer);
            if let AreaModule::Group(nested) = &**module {
                self.nest(nested, copy, copied, (&said, chain, in_file));
                continue;
            }
            let said_at = said.layers.last().map(|(_, at)| at.clone());
            let laid = match said.layers.as_slice() {
                [] => Ok((**module).clone()),
                _ => self
                    .keeps_its_kind(&said)
                    .then(|| module.with_own(&ContentScope::of(content), &said.fields()))
                    .transpose()
                    .map(|laid| laid.unwrap_or_else(|| (**module).clone())),
            };
            let mut module = match laid {
                Ok(module) => module,
                Err(error) => {
                    let at = said_at.unwrap_or(in_file).within(&error.pointer);
                    let mut problem = *error.problem;
                    problem.found =
                        format!("{}, in {}", problem.found, copy.based_on.path(content));
                    self.errors.push(FlattenError { at, problem });
                    continue;
                }
            };
            module.place(copy.at, copy.turn);
            let foot = copied.foot;
            let told_at = said_at.clone().unwrap_or(in_file);
            let brought = move |module| Flattened {
                foot: Some(foot),
                said_at: said_at.clone(),
                ..Flattened::new(module, chain.clone())
            };
            let check = laid_alone(&module, told_at.pointer());
            self.lay(module, brought, told_at, check);
        }
    }

    /// Lays a copy held in the file of another, `copy`, with what the copies round it say of it.
    fn nest(
        &mut self,
        nested: &GroupCopy,
        copy: &GroupCopy,
        copied: &Copied,
        (said, chain, in_file): (&SaidOf, Vec<(GroupId, String)>, FlattenAt),
    ) {
        let mut whole = nested.clone();
        let mut owned = Vec::new();
        for (fields, at) in &said.layers {
            match OwnOfCopy::read(fields) {
                Ok(says) => {
                    if let Some(stands) = says.at {
                        whole.at = stands.0;
                    }
                    if let Some(turn) = says.turn {
                        whole.turn = turn;
                    }
                    owned.push((says.own, at.clone()));
                }
                Err(error) => {
                    if self.keeps_its_kind(said) {
                        self.errors.push(FlattenError {
                            at: at.within(&error.pointer),
                            problem: shape_problem(&error),
                        });
                    }
                    return;
                }
            }
        }
        let own: Vec<OwnLayer> = (owned.iter())
            .map(|(own, at)| OwnLayer {
                own,
                at: at.clone(),
            })
            .collect();
        if let Some(def) = nested.based_on.try_get(self.content) {
            for layer in &own {
                self.check_named(nested.based_on, def, std::slice::from_ref(layer));
            }
        }
        whole.at = copy.at + copy.turn.rotate(whole.at.to_vector());
        whole.turn = Degrees((whole.turn.0 + copy.turn.0).rem_euclid(360.0));
        self.expand(
            &whole,
            &Copied {
                origin: copied.origin.clone(),
                chain,
                at: in_file,
                own,
                foot: copied.foot,
                keep: copied.keep,
            },
        );
    }

    /// Whether what is `said` of a node leaves it the kind it is, telling where it doesn't.
    fn keeps_its_kind(&mut self, said: &SaidOf) -> bool {
        let mut keeps = true;
        for (fields, at) in &said.layers {
            for field in fields
                .keys()
                .filter(|field| MAKES_A_KIND.contains(&field.as_str()))
            {
                keeps = false;
                self.refuse(
                    at.within(&format!("/{field}")),
                    "another kind",
                    field.clone(),
                    "a copy can't make it another kind".to_owned(),
                );
            }
        }
        keeps
    }

    /// Holds every name `layers` say something of to being one of the file of `group`.
    fn check_named(&mut self, group: GroupId, def: &GroupDef, layers: &[OwnLayer]) {
        let names: Vec<String> = def.names().into_iter().map(str::to_owned).collect();
        for layer in layers {
            for name in layer.own.keys() {
                if names.contains(name) {
                    continue;
                }
                let holds = match names.as_slice() {
                    [] => "nothing with a name".to_owned(),
                    [only] => only.clone(),
                    [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
                };
                let path = group.path(self.content);
                let file = path.rsplit('/').next().unwrap_or(path);
                let problem = ContentProblem::new(
                    "no such thing",
                    format!("{file} holds nothing called {name}"),
                    format!("one of what it holds: {holds}"),
                )
                .near(nearest(&names, name));
                self.errors.push(FlattenError {
                    at: layer.at.within(&format!("/own/{}", escape(name))),
                    problem,
                });
            }
        }
    }

    /// How the groups of `chain` hold one another down to `last`, in words.
    fn holding(&self, chain: &[(GroupId, String)], last: GroupId) -> String {
        let name = |group: GroupId| group.name(self.content).to_owned();
        let held: Vec<String> = chain
            .iter()
            .map(|(group, _)| *group)
            .chain([last])
            .map(name)
            .collect();
        match held.split_first() {
            Some((first, rest)) if !rest.is_empty() => {
                format!("{first} holds {}", rest.join(", which holds "))
            }
            _ => name(last),
        }
    }
}

/// The fields that say what kind of thing a node is, which its file alone does.
const MAKES_A_KIND: [&str; 3] = ["type", "children", "based_on"];

/// What a copy says of its own of a copy inside it.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnOfCopy {
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<Stands>,
    #[serde(skip_serializing_if = "Option::is_none")]
    turn: Option<Degrees>,
    /// What it says of the things of that copy, by their names.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub own: BTreeMap<String, Said>,
}

impl OwnOfCopy {
    pub fn read(fields: &Map<String, Value>) -> Result<OwnOfCopy, ParseError> {
        parse_value(&Value::Object(fields.clone()))
    }

    /// It as said over the copy; `None` where it says nothing.
    pub fn said(&self) -> Option<Said> {
        parse_value::<Said>(&serde_json::to_value(self).ok()?)
            .ok()
            .filter(|said| !said.is_empty())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct Stands(
    #[serde(serialize_with = "serial::pos", deserialize_with = "serial::pos_from")] Pos<Meters>,
);

/// `module`, written at `pointer`, held to the rules it keeps alone.
fn laid_alone(module: &AreaModule, pointer: &str) -> RowCheck {
    let mut check = RowCheck::default();
    module.check(pointer, &mut check);
    check
}
