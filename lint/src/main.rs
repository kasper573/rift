use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use cargo_metadata::{Metadata, MetadataCommand, Package};
use syn::UseTree;
use syn::visit::{self, Visit};
use walkdir::{DirEntry, WalkDir};

mod builds;
mod parts;

fn main() {
    let metadata = MetadataCommand::new()
        .no_deps()
        .exec()
        .expect("run `cargo metadata`");

    let mut violations = Vec::new();
    let package = |name: &str| {
        metadata
            .packages
            .iter()
            .find(|package| package.name == name)
            .unwrap_or_else(|| panic!("the {name} package in the workspace"))
    };
    check_crate(package("engine"), &mut violations);
    check_mapped_messages(package("engine"), &mut violations);
    for package in metadata
        .packages
        .iter()
        .filter(|package| CONTENT_CODE.contains(&package.name.as_str()))
    {
        check_json_keys(package, &mut violations);
    }
    for package in metadata
        .packages
        .iter()
        .filter(|package| FRAME_CODE.contains(&package.name.as_str()))
    {
        check_frames_wait_for_nothing(package, &mut violations);
    }
    let code = metadata
        .packages
        .iter()
        .filter(|package| CONTENT_CODE.contains(&package.name.as_str()));
    let content_code = code.flat_map(|package| {
        let name = &package.name;
        rust_files(package).map(move |(rel, file)| (format!("[{name}] src/{rel}"), file))
    });
    parts::check(&content_code.collect::<Vec<_>>(), &mut violations);
    check_standalone(&metadata, &mut violations);
    builds::check(metadata.workspace_root.as_std_path(), &mut violations);

    if violations.is_empty() {
        println!(
            "lint: layering, standalone crates, content keys, JSON keys, mapped messages, frames that wait for nothing, parts and build profiles OK"
        );
        return;
    }
    for violation in &violations {
        eprintln!("{violation}");
    }
    eprintln!("\nlint: {} violation(s)", violations.len());
    std::process::exit(1);
}

fn check_crate(package: &Package, out: &mut Vec<String>) {
    let name = &package.name;
    for (rel, file) in rust_files(package) {
        if rel.starts_with("core/") {
            for reference in visited(&file, SystemsRefs::default()).hits {
                out.push(format!(
                    "[{name}] src/{rel}: `{reference}` — core may not depend on any systems layer"
                ));
            }
        }
        if !rel.starts_with("core/content/") {
            for (line, call) in visited(&file, KeyLookups::default()).hits {
                out.push(format!(
                    "[{name}] src/{rel}:{line}: `{call}` — code names content: use a setting in game.settings.json"
                ));
            }
        }
    }
}

/// Code reads and writes JSON through the types that declare its fields; only code that walks a
/// JSON Schema, and so takes its keys from the schema or names the schema's own, handles JSON by
/// key.
fn check_json_keys(package: &Package, out: &mut Vec<String>) {
    let name = &package.name;
    for (rel, file) in rust_files(package) {
        if SCHEMA_WALKERS.contains(&(name.as_str(), rel.as_str())) {
            continue;
        }
        for (line, access) in visited(&file, JsonKeys::default()).hits {
            out.push(format!(
                "[{name}] src/{rel}:{line}: `{access}` — JSON by literal key: read and write it as the type that declares the field"
            ));
        }
    }
}

/// A message that names entities reaches the other side naming the same ones only when it is
/// registered as mapped. Registered plainly it compiles, and arrives naming whatever the sender's
/// ids stand for on the receiver.
fn check_mapped_messages(package: &Package, out: &mut Vec<String>) {
    let name = &package.name;
    let files: Vec<(String, PathBuf)> = rust_files(package).collect();
    let mapped: BTreeSet<String> = files
        .iter()
        .flat_map(|(_, file)| visited(file, EntityMappers::default()).types)
        .collect();
    for (rel, file) in &files {
        for (line, method, message) in visited(file, PlainMessages::default()).hits {
            if mapped.contains(&message) {
                out.push(format!(
                    "[{name}] src/{rel}:{line}: `{method}::<{message}>` — the message names entities: register it mapped"
                ));
            }
        }
    }
}

/// A frame hands what takes long to the threads off it, and a pool's thread does what it needs
/// itself: waiting for it instead compiles, and holds the frame up for as long as it takes, or the
/// pool for good where it waits for work that only its own thread is left to do.
fn check_frames_wait_for_nothing(package: &Package, out: &mut Vec<String>) {
    let name = &package.name;
    for (rel, file) in rust_files(package) {
        for (line, call) in visited(&file, Waits::of(name, &rel)).hits {
            out.push(format!(
                "[{name}] src/{rel}:{line}: `{call}` — neither a frame nor a pool's work waits: hand it to `engine::core::work::Work` and take it up once it is done, or work it out here by an `OffFrame`"
            ));
        }
        for (line, call) in visited(&file, SharedMakings::default()).hits {
            out.push(format!(
                "[{name}] src/{rel}:{line}: `{call}` — whoever else asks waits for the pass its making runs, which may come to wait for itself: make it by `engine::core::par::made_once`"
            ));
        }
    }
}

/// Every Rust file of the package's `src`, with its path relative to it.
fn rust_files(package: &Package) -> impl Iterator<Item = (String, PathBuf)> {
    let src = package
        .manifest_path
        .parent()
        .expect("a manifest has a parent directory")
        .as_std_path()
        .join("src");
    WalkDir::new(&src)
        .into_iter()
        .filter_map(Result::ok)
        .map(DirEntry::into_path)
        .filter(|path| path.extension().is_some_and(|ext| ext == "rs"))
        .map(move |file| {
            let rel = file
                .strip_prefix(&src)
                .unwrap_or(&file)
                .to_string_lossy()
                .replace('\\', "/");
            (rel, file)
        })
}

fn visited<V: for<'ast> Visit<'ast>>(file: &Path, mut visitor: V) -> V {
    if let Ok(source) = fs::read_to_string(file)
        && let Ok(ast) = syn::parse_file(&source)
    {
        visitor.visit_file(&ast);
    }
    visitor
}

/// The packages whose code reads and writes game content. Tests and the testkit declare their games
/// as JSON literals, as the files hold them: the loader reads every one and refuses fields its
/// types don't have, so a stale literal fails its test loudly.
const CONTENT_CODE: &[&str] = &["engine", "game-server", "editor", "cli"];

/// The packages whose code runs on frames, or on the pools beside them. A server's own loop, a tool
/// and a test have no frame to hold up, and wait as they please.
const FRAME_CODE: &[&str] = &[
    "engine",
    "editor",
    "ui",
    "bevy_replication",
    "bevy_terminal",
];

/// The files that walk a JSON Schema, keyed by the package they are in.
const SCHEMA_WALKERS: &[(&str, &str)] = &[("editor", "schema.rs")];

/// The folders of the crates that know nothing of rift, so any game or tool could use them.
const STANDALONE: &[&str] = &["ui", "bevy"];

fn check_standalone(metadata: &Metadata, out: &mut Vec<String>) {
    let root = metadata.workspace_root.as_std_path();
    let members: BTreeSet<&str> = metadata
        .packages
        .iter()
        .map(|package| package.name.as_str())
        .collect();
    for package in &metadata.packages {
        let folder = package
            .manifest_path
            .as_std_path()
            .strip_prefix(root)
            .expect("a member inside the workspace");
        if !STANDALONE
            .iter()
            .any(|standalone| folder.starts_with(standalone))
        {
            continue;
        }
        for dependency in package
            .dependencies
            .iter()
            .filter(|dependency| members.contains(dependency.name.as_str()))
        {
            out.push(format!(
                "[{}] depends on `{}` — a standalone crate may not depend on another crate in this repo",
                package.name, dependency.name
            ));
        }
    }
}

#[derive(Default)]
struct SystemsRefs {
    hits: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for SystemsRefs {
    fn visit_path(&mut self, path: &'ast syn::Path) {
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        if segments.len() >= 2 && segments[1] == "systems" {
            self.hits.insert(segments.join("::"));
        }
        visit::visit_path(self, path);
    }

    fn visit_use_tree(&mut self, tree: &'ast UseTree) {
        if let UseTree::Path(path) = tree
            && use_reaches_systems(&path.tree)
        {
            self.hits.insert(format!("use {}::systems::…", path.ident));
        }
        visit::visit_use_tree(self, tree);
    }
}

fn use_reaches_systems(tree: &UseTree) -> bool {
    match tree {
        UseTree::Path(path) => path.ident == "systems",
        UseTree::Name(name) => name.ident == "systems",
        UseTree::Rename(rename) => rename.ident == "systems",
        UseTree::Group(group) => group.items.iter().any(use_reaches_systems),
        UseTree::Glob(_) => false,
    }
}

#[derive(Default)]
struct EntityMappers {
    types: BTreeSet<String>,
}

impl<'ast> Visit<'ast> for EntityMappers {
    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        if derives_map_entities(&item.attrs) {
            self.types.insert(item.ident.to_string());
        }
        visit::visit_item_struct(self, item);
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        if derives_map_entities(&item.attrs) {
            self.types.insert(item.ident.to_string());
        }
        visit::visit_item_enum(self, item);
    }
}

fn derives_map_entities(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .filter(|attr| attr.path().is_ident("derive"))
        .any(|attr| {
            let mut found = false;
            let parsed = attr.parse_nested_meta(|meta| {
                found |= meta
                    .path
                    .segments
                    .last()
                    .is_some_and(|last| last.ident == "MapEntities");
                Ok(())
            });
            parsed.is_ok() && found
        })
}

const PLAIN_MESSAGES: &[&str] = &["add_client_message", "add_server_message"];

#[derive(Default)]
struct PlainMessages {
    hits: Vec<(usize, String, String)>,
}

impl<'ast> Visit<'ast> for PlainMessages {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if PLAIN_MESSAGES.contains(&call.method.to_string().as_str())
            && let Some(turbofish) = &call.turbofish
            && let Some(syn::GenericArgument::Type(syn::Type::Path(message))) =
                turbofish.args.first()
            && let Some(last) = message.path.segments.last()
        {
            self.hits.push((
                call.method.span().start().line,
                call.method.to_string(),
                last.ident.to_string(),
            ));
        }
        visit::visit_expr_method_call(self, call);
    }
}

/// A function that waits for whoever calls it, so its callers are refused in its place.
struct Waiter {
    package: &'static str,
    file: &'static str,
    name: &'static str,
    /// How many arguments a call of it has: none where its name is others' too, whose calls can't be
    /// told from its own.
    args: Option<usize>,
}

const fn waiter(
    package: &'static str,
    file: &'static str,
    name: &'static str,
    args: Option<usize>,
) -> Waiter {
    Waiter {
        package,
        file,
        name,
        args,
    }
}

const WAITERS: &[Waiter] = &[
    waiter("engine", "core/work.rs", "wait", Some(0)),
    waiter("engine", "core/par.rs", "wait", Some(0)),
    waiter("engine", "core/par.rs", "on_every_thread", Some(1)),
    waiter("engine", "core/jobs.rs", "finish_begun", Some(0)),
    waiter("engine", "core/jobs.rs", "run", None),
    waiter("engine", "core/jobs.rs", "take", None),
    waiter("engine", "core/content/sync.rs", "read", None),
    waiter("engine", "core/vfx/compile.rs", "uncompiled", Some(2)),
    waiter("engine", "core/vfx/compile.rs", "settle", None),
    waiter("engine", "core/vfx/compile.rs", "embedded_files", Some(1)),
    waiter("engine", CULL, "read_buffer", Some(3)),
    waiter("engine", CULL, "read", None),
    waiter("engine", GRASS, "read", None),
    waiter("engine", "systems/launch.rs", "start_game_server", Some(3)),
    waiter("engine", "systems/area/told.rs", "told", None),
    waiter("engine", "systems/save/mod.rs", "hear", None),
    waiter("engine", "systems/save/mod.rs", "save_all", Some(3)),
    waiter("editor", "inbox.rs", "recv", Some(0)),
    waiter("editor", "busy.rs", "joined", Some(1)),
    waiter("editor", "busy.rs", "block", None),
    waiter("editor", "busy.rs", "finish_busy", Some(0)),
    waiter("editor", "drops.rs", "finished", Some(0)),
    waiter("editor", "drops.rs", "finish_held", Some(0)),
    waiter("editor", "schema.rs", "wait_for_missed", Some(0)),
    waiter("editor", "overview.rs", "finish", None),
    waiter("editor", FOLLOWING, "finish_following", Some(0)),
    waiter("editor", PROJECT, "settle", Some(0)),
    waiter("editor", PROJECT, "finish_loads", Some(0)),
    waiter("editor", PROJECT, "settle_unverified", Some(0)),
    waiter("editor", PROJECT, "write_out", Some(0)),
    waiter("editor", PROJECT, "outside_changes", Some(1)),
    // What of an area is worked out over its ground whole, for its load and for whoever first asks.
    waiter("engine", "systems/area/loading.rs", "flatten_all", Some(1)),
    waiter("engine", "systems/area/loading.rs", "stand_again", Some(1)),
    waiter("engine", "systems/area/loading.rs", "bind_scripts", None),
    waiter("engine", "systems/area/loading.rs", "build_all", Some(1)),
    waiter("engine", "systems/area/walk.rs", "chunk", None),
    waiter("engine", "systems/area/prop.rs", "depth_at", None),
    // The area read a point at a time over its ground whole.
    waiter("engine", AREA_READS, "height_at", None),
    waiter("engine", AREA_READS, "sees", None),
    waiter("engine", AREA_READS, "suits", None),
    waiter("engine", AREA_READS, "lying_at", None),
    waiter("engine", AREA_READS, "immersed", None),
    waiter("engine", AREA_READS, "stood_at", None),
    waiter("engine", AREA_READS, "pace_at", None),
    waiter("engine", AREA_READS, "flow_at", None),
    waiter("engine", AREA_READS, "warmth_at", None),
    waiter("engine", AREA_READS, "weather_region", None),
    waiter("engine", AREA_READS, "housing", None),
    waiter("engine", AREA_READS, "housing_at", None),
    waiter("engine", AREA_READS, "footstep_at", None),
];

const AREA_READS: &str = "systems/area/reads.rs";
const CULL: &str = "core/render/world/gpu/cull.rs";
const GRASS: &str = "core/render/world/gpu/grass.rs";
const FOLLOWING: &str = "project/following.rs";
const PROJECT: &str = "project/mod.rs";

/// The waits for threads that do nothing else, and so end whatever the pools do: work off the frame
/// may wait for them.
const THREAD_WAITS: &[&str] = &["join", "joined", "finished", "on_every_thread"];

/// What hands a closure to a thread of its own, which may wait for anything.
const OWN_THREAD: &[&str] = &["thread", "service", "unblock"];

/// What hands a closure or a future to a pool.
const TO_A_POOL: &[&str] = &[
    "spawn",
    "refine",
    "behind",
    "spawn_io",
    "spawn_on",
    "work_out_on",
    "run_busy",
];

struct Waits {
    package: String,
    file: String,
    off_frame: bool,
    hits: Vec<(usize, String)>,
}

impl Waits {
    fn of(package: &str, file: &str) -> Waits {
        Waits {
            package: package.to_owned(),
            file: file.to_owned(),
            off_frame: false,
            hits: Vec::new(),
        }
    }

    fn is_waiter(&self, name: &syn::Ident) -> bool {
        WAITERS.iter().any(|waiter| {
            waiter.package == self.package && waiter.file == self.file && name == waiter.name
        })
    }

    fn calls_waiter(&self, name: &syn::Ident, args: usize) -> bool {
        // The other packages call the engine's.
        WAITERS.iter().any(|waiter| {
            (waiter.package == self.package || waiter.package == "engine")
                && name == waiter.name
                && waiter.args == Some(args)
        })
    }

    fn refuse(&mut self, call: &syn::Ident) {
        let name = call.to_string();
        if !(self.off_frame && THREAD_WAITS.contains(&name.as_str())) {
            self.hits.push((call.span().start().line, name));
        }
    }

    /// Visits by `visit` what runs off the frame where `is_off`, else where what is around it does.
    fn within(&mut self, is_off: bool, visit: impl FnOnce(&mut Waits)) {
        let around = self.off_frame;
        self.off_frame |= is_off;
        visit(self);
        self.off_frame = around;
    }

    /// Visits the `args` of a call of `name`. The first closure or future among them is what it hands
    /// off the frame, where it does: one after it takes what that came to, back on the frame.
    fn visit_args<'ast>(
        &mut self,
        name: &syn::Ident,
        args: impl IntoIterator<Item = &'ast syn::Expr>,
    ) {
        let name = name.to_string();
        let mut hands_off = true;
        for arg in args {
            let handed = is_work(arg) && std::mem::take(&mut hands_off);
            if handed && OWN_THREAD.contains(&name.as_str()) {
                continue;
            }
            let to_a_pool = handed && TO_A_POOL.contains(&name.as_str());
            self.within(to_a_pool, |waits| waits.visit_expr(arg));
            if let syn::Expr::Path(path) = arg
                && let Some(last) = path.path.segments.last()
                && last.ident == "NextFrame"
            {
                self.refuse(&last.ident);
            }
        }
    }
}

impl<'ast> Visit<'ast> for Waits {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !self.is_waiter(&item.sig.ident) {
            let is_off = takes_token(&item.sig);
            self.within(is_off, |waits| visit::visit_item_fn(waits, item));
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !self.is_waiter(&item.sig.ident) {
            let is_off = takes_token(&item.sig);
            self.within(is_off, |waits| visit::visit_impl_item_fn(waits, item));
        }
    }

    fn visit_field_value(&mut self, field: &'ast syn::FieldValue) {
        if !matches!(&field.member, syn::Member::Named(name) if self.is_waiter(name)) {
            visit::visit_field_value(self, field);
        }
    }

    /// What is told to be finished is taken, not waited for.
    fn visit_arm(&mut self, arm: &'ast syn::Arm) {
        let finished = matches!(&arm.pat, syn::Pat::Guard(guarded)
            if matches!(&*guarded.guard, syn::Expr::MethodCall(asked) if asked.method == "is_finished"));
        if !finished {
            visit::visit_arm(self, arm);
        }
    }

    /// What is awaited leaves its thread to other work meanwhile.
    fn visit_expr_await(&mut self, awaited: &'ast syn::ExprAwait) {
        match &*awaited.base {
            syn::Expr::MethodCall(call) => {
                self.visit_expr(&call.receiver);
                self.visit_args(&call.method, &call.args);
            }
            base => self.visit_expr(base),
        }
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        let called = match &*call.func {
            syn::Expr::Path(path) => path.path.segments.last(),
            _ => None,
        };
        let Some(called) = called else {
            return visit::visit_expr_call(self, call);
        };
        if ["wait_for", "block_on"]
            .iter()
            .any(|wait| called.ident == wait)
            || self.calls_waiter(&called.ident, call.args.len())
        {
            self.refuse(&called.ident);
        }
        self.visit_args(&called.ident, &call.args);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let waits = match call.method.to_string().as_str() {
            "wait" | "recv" => call.args.is_empty(),
            "recv_timeout" | "recv_deadline" | "block_on" => true,
            "install" => matches!(call.args.first(), Some(syn::Expr::Closure(_))),
            _ => false,
        };
        if waits || self.calls_waiter(&call.method, call.args.len()) {
            self.refuse(&call.method);
        }
        if let Some(join) = thread_join(&call.receiver) {
            self.refuse(join);
        }
        self.visit_expr(&call.receiver);
        self.visit_args(&call.method, &call.args);
    }

    fn visit_local(&mut self, local: &'ast syn::Local) {
        if let Some(join) = local.init.as_ref().and_then(|init| thread_join(&init.expr)) {
            self.refuse(join);
        }
        visit::visit_local(self, local);
    }

    fn visit_expr_let(&mut self, asked: &'ast syn::ExprLet) {
        if let Some(join) = thread_join(&asked.expr) {
            self.refuse(join);
        }
        visit::visit_expr_let(self, asked);
    }
}

/// Whether `arg` is a closure or a future, by itself or at the end of a block that readies what it
/// takes along.
fn is_work(arg: &syn::Expr) -> bool {
    match arg {
        syn::Expr::Closure(_) | syn::Expr::Async(_) => true,
        syn::Expr::Block(block) => {
            matches!(block.block.stmts.last(), Some(syn::Stmt::Expr(last, None)) if is_work(last))
        }
        _ => false,
    }
}

/// The `join` of a thread's handle, where `taken`, whose value is looked at, is one: a handle's says
/// whether the thread panicked, which no caller may leave unread, where another type's `join` is a
/// statement of its own or somebody's argument.
fn thread_join(taken: &syn::Expr) -> Option<&syn::Ident> {
    match taken {
        syn::Expr::MethodCall(call) if call.method == "join" && call.args.is_empty() => {
            Some(&call.method)
        }
        _ => None,
    }
}

/// Whether a function is given an `OffFrame`, which nothing on a frame has to give.
fn takes_token(sig: &syn::Signature) -> bool {
    sig.inputs.iter().any(|input| match input {
        syn::FnArg::Typed(typed) => {
            matches!(&*typed.ty, syn::Type::Reference(of)
                if matches!(&*of.elem, syn::Type::Path(path)
                    if path.path.segments.last().is_some_and(|last| last.ident == "OffFrame")))
        }
        syn::FnArg::Receiver(_) => false,
    })
}

/// The values made where they are first asked for whose making runs a pass on a pool.
#[derive(Default)]
struct SharedMakings {
    hits: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for SharedMakings {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if call.method == "get_or_init" && call.args.first().is_some_and(runs_a_pass) {
            let line = call.method.span().start().line;
            self.hits.push((line, call.method.to_string()));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func
            && let Some(of) = path.path.segments.iter().find(|of| of.ident == "LazyLock")
            && call.args.first().is_some_and(runs_a_pass)
        {
            let line = of.ident.span().start().line;
            self.hits.push((line, "LazyLock::new".to_owned()));
        }
        visit::visit_expr_call(self, call);
    }
}

fn runs_a_pass(making: &syn::Expr) -> bool {
    let mut passes = Passes::default();
    passes.visit_expr(making);
    passes.0
}

#[derive(Default)]
struct Passes(bool);

impl<'ast> Visit<'ast> for Passes {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        self.0 |= name.starts_with("par_") || name == "into_par_iter";
        visit::visit_expr_method_call(self, call);
    }

    fn visit_path(&mut self, path: &'ast syn::Path) {
        let is_pass = path.segments.first().is_some_and(|of| of.ident == "rayon")
            && (path.segments.last())
                .is_some_and(|run| run.ident == "join" || run.ident == "scope");
        self.0 |= is_pass;
        visit::visit_path(self, path);
    }
}

const KEY_LOOKUPS: &[&str] = &["by_path", "id_of"];

#[derive(Default)]
struct KeyLookups {
    hits: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for KeyLookups {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if KEY_LOOKUPS.contains(&call.method.to_string().as_str())
            && let Some(key) = call.args.first().and_then(string_literal)
        {
            self.hits.push((
                call.method.span().start().line,
                format!("{}({key:?})", call.method),
            ));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func
            && let Some(last) = path.path.segments.last()
            && KEY_LOOKUPS.contains(&last.ident.to_string().as_str())
            && let Some(key) = call.args.iter().find_map(string_literal)
        {
            self.hits.push((
                last.ident.span().start().line,
                format!("{}({key:?})", last.ident),
            ));
        }
        visit::visit_expr_call(self, call);
    }
}

const KEYED_ACCESS: &[&str] = &[
    "get",
    "get_mut",
    "pointer",
    "pointer_mut",
    "remove",
    "insert",
    "contains_key",
    "entry",
];

#[derive(Default)]
struct JsonKeys {
    hits: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for JsonKeys {
    fn visit_item_fn(&mut self, item: &'ast syn::ItemFn) {
        if !walks_a_schema(&item.sig) {
            visit::visit_item_fn(self, item);
        }
    }

    fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
        if !walks_a_schema(&item.sig) {
            visit::visit_impl_item_fn(self, item);
        }
    }

    fn visit_expr_index(&mut self, index: &'ast syn::ExprIndex) {
        if let Some(key) = string_literal(&index.index) {
            self.hits.push((
                index.bracket_token.span.open().start().line,
                format!("[{key:?}]"),
            ));
        }
        visit::visit_expr_index(self, index);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        if KEYED_ACCESS.contains(&call.method.to_string().as_str())
            && let Some(key) = call.args.first().and_then(string_literal)
        {
            self.hits.push((
                call.method.span().start().line,
                format!(".{}({key:?})", call.method),
            ));
        }
        visit::visit_expr_method_call(self, call);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        let builds_object = mac.path.segments.last().is_some_and(|last| last.ident == "json")
            && mac.tokens.clone().into_iter().next().is_some_and(|token| {
                matches!(token, proc_macro2::TokenTree::Group(group) if group.delimiter() == proc_macro2::Delimiter::Brace)
            });
        if builds_object && let Some(last) = mac.path.segments.last() {
            self.hits
                .push((last.ident.span().start().line, "json!({…})".to_owned()));
        }
        visit::visit_macro(self, mac);
    }
}

/// Whether a function takes or makes a JSON Schema, whose keys are the schema's own vocabulary.
fn walks_a_schema(sig: &syn::Signature) -> bool {
    let names_a_schema = |ty: &syn::Type| {
        let mut found = SchemaTypes::default();
        found.visit_type(ty);
        found.0
    };
    let output = match &sig.output {
        syn::ReturnType::Type(_, ty) => names_a_schema(ty),
        syn::ReturnType::Default => false,
    };
    output
        || sig.inputs.iter().any(|input| match input {
            syn::FnArg::Typed(typed) => names_a_schema(&typed.ty),
            syn::FnArg::Receiver(_) => false,
        })
}

#[derive(Default)]
struct SchemaTypes(bool);

impl<'ast> Visit<'ast> for SchemaTypes {
    fn visit_path_segment(&mut self, segment: &'ast syn::PathSegment) {
        if segment.ident == "Schema" || segment.ident == "SchemaGenerator" {
            self.0 = true;
        }
        visit::visit_path_segment(self, segment);
    }
}

fn string_literal(expr: &syn::Expr) -> Option<String> {
    let expr = match expr {
        syn::Expr::Reference(reference) => &*reference.expr,
        other => other,
    };
    match expr {
        syn::Expr::Lit(syn::ExprLit {
            lit: syn::Lit::Str(text),
            ..
        }) => Some(text.value()),
        _ => None,
    }
}
