use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use cargo_metadata::{Metadata, MetadataCommand, Package};
use syn::UseTree;
use syn::visit::{self, Visit};
use walkdir::{DirEntry, WalkDir};

mod builds;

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
    check_frames_wait_for_nothing(package("editor"), &mut violations);
    check_standalone(&metadata, &mut violations);
    builds::check(metadata.workspace_root.as_std_path(), &mut violations);

    if violations.is_empty() {
        println!(
            "lint: layering, standalone crates, content keys, JSON keys, mapped messages, frames that wait for nothing and build profiles OK"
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

/// A program that draws hands what takes long to the threads off its frames: waiting for it instead
/// compiles, and holds the frame up for as long as it takes.
fn check_frames_wait_for_nothing(package: &Package, out: &mut Vec<String>) {
    let name = &package.name;
    for (rel, file) in rust_files(package) {
        for (line, call) in visited(&file, Waits::default()).hits {
            out.push(format!(
                "[{name}] src/{rel}:{line}: `{call}` — a frame waits for nothing: hand it to `engine::core::work::Work`"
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

const WAITS: &[&str] = &["wait_for", "block_on"];

#[derive(Default)]
struct Waits {
    hits: Vec<(usize, String)>,
}

impl<'ast> Visit<'ast> for Waits {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*call.func
            && let Some(last) = path.path.segments.last()
            && WAITS.contains(&last.ident.to_string().as_str())
        {
            let line = last.ident.span().start().line;
            self.hits.push((line, last.ident.to_string()));
        }
        visit::visit_expr_call(self, call);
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
