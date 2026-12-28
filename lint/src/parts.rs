use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proc_macro2::{TokenStream, TokenTree};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use super::visited;

/// A part is made again when what it asked for is another. What a file of a folder that makes parts keeps
/// beside them is asked of nobody, and neither is what changes within a part, or within anything it holds: a part
/// made from it compiles, and stands on as it was once that changes. Each of `files` goes by what it is
/// told as.
pub fn check(files: &[(String, PathBuf)], out: &mut Vec<String>) {
    let files = beside_parts(files);
    check_held(&files, &kinds(&files), out);
    check_fields(&files, out);
    for (told, file) in files {
        for (line, changeable) in visited(file, KeptBeside::default()).0 {
            out.push(format!(
                "{told}:{line}: `{changeable}` — a file of a folder that makes parts keeps nothing that can change: ask for it through `Asking`, or make it a part or a field"
            ));
        }
    }
}

/// Those of `files` in a folder that makes parts: what a kind holds of any other is made elsewhere, and
/// asked for.
fn beside_parts(files: &[(String, PathBuf)]) -> Vec<&(String, PathBuf)> {
    let makers = files.iter().filter(|(_, file)| makes_parts(file));
    let folders: BTreeSet<&Path> = makers.filter_map(|(_, file)| file.parent()).collect();
    let within = |file: &Path| folders.iter().any(|folder| file.starts_with(folder));
    files.iter().filter(|(_, file)| within(file)).collect()
}

/// What the kinds hold, and all that holds: nothing in it changes by itself or tells nobody of its changes,
/// and all of it is told alike by all it holds. A part made again and told alike to what stood is dropped
/// for that one, so a comparison that leaves something out keeps the old where the new differs in just that.
fn check_held(files: &[&(String, PathBuf)], kinds: &BTreeSet<String>, out: &mut Vec<String>) {
    let mut defined: BTreeMap<String, Vec<(&str, HeldType)>> = BTreeMap::new();
    for (told, file) in files {
        for (name, held) in visited(file, DefinedTypes::default()).0 {
            defined.entry(name).or_default().push((told, held));
        }
    }
    let mut reached = kinds.clone();
    let mut next: Vec<String> = kinds.iter().cloned().collect();
    while let Some(holder) = next.pop() {
        for (told, HeldType { line, held }) in defined.get(&holder).into_iter().flatten() {
            for held in held {
                if WHOLE.contains(&held.as_str()) {
                    out.push(format!(
                        "{told}:{line}: `{holder}` holds `{held}` — no part made from a kept copy is told once it changes: hold what is read of it"
                    ));
                } else if changes(held) && !WORKS_OUT.contains(&(&holder, held)) {
                    out.push(format!(
                        "{told}:{line}: `{holder}` holds `{held}` — a part, and all it holds, stays as it was made: make what changes a part or a field"
                    ));
                } else if reached.insert(held.clone()) {
                    next.push(held.clone());
                }
            }
        }
    }
    for (told, file) in files {
        for (line, compared) in visited(file, Implemented::of(&["PartialEq"])).types {
            if reached.contains(&compared) && !TOLD_BY_HAND.contains(&compared.as_str()) {
                out.push(format!(
                    "{told}:{line}: `impl PartialEq for {compared}` — what is told alike stands on as it was: derive it, so nothing it holds is left out"
                ));
            }
        }
    }
}

/// A field that leaves out of what it tells something it holds keeps the old where that is another.
fn check_fields(files: &[&(String, PathBuf)], out: &mut Vec<String>) {
    let fields = |file: &PathBuf| visited(file, Implemented::of(&["SceneField"])).types;
    let fields = files.iter().flat_map(|(_, file)| fields(file));
    let fields: BTreeSet<String> = fields.map(|(_, field)| field).collect();
    for (told, file) in files {
        for (line, field) in visited(file, Implemented::of(&["ReadByPlace"])).types {
            if fields.contains(&field) && !FIELDS_TOLD_BY_HAND.contains(&field.as_str()) {
                out.push(format!(
                    "{told}:{line}: `impl ReadByPlace for {field}` — a field tells of a change by all it holds: declare it with `read_by_place!`, and tell by hand only of a thing that fields are made of"
                ));
            }
        }
    }
}

/// Every type that is a kind, by an `impl` or by a macro that writes one.
fn kinds(files: &[&(String, PathBuf)]) -> BTreeSet<String> {
    let all = |file: &PathBuf| visited(file, Implemented::of(KINDS)).types;
    let written = files.iter().flat_map(|(_, file)| all(file));
    let mut kinds: BTreeSet<String> = written.map(|(_, kind)| kind).collect();
    let macros = files
        .iter()
        .map(|(_, file)| visited(file, KindMacros::default()));
    let macros: Vec<KindMacros> = macros.collect();
    let writes: BTreeSet<&String> = macros.iter().flat_map(|macros| &macros.writes).collect();
    let calls = macros.iter().flat_map(|macros| &macros.calls);
    for (name, given) in calls.filter(|(name, _)| writes.contains(name)) {
        kinds.extend(given.iter().filter(|given| *given != name).cloned());
    }
    kinds
}

/// The traits by which a scene's kinds are kinds.
const KINDS: &[&str] = &[
    "ScenePart",
    "SceneField",
    "SceneSetting",
    "LazyPart",
    "ModuleRule",
];

/// Those of them, and of what they hold, whose own comparison leaves nothing out that another made of the
/// same could hold: what it passes over follows from what it compares, or is told by itself.
const TOLD_BY_HAND: &[&str] = &[
    "Breach",
    "Flattened",
    "GrownStand",
    "LaidFog",
    "SharedTop",
    "SkyAnswer",
    "SkyCondition",
    "Upward",
];

/// The fields that tell by hand, of more ground than what is otherwise in them lies on.
const FIELDS_TOLD_BY_HAND: &[&str] = &["StoodRegions", "StoodWarps"];

/// Those that work something out of what they hold themselves once it is asked for, with what they keep it
/// in: it comes to the same whenever that is.
const WORKS_OUT: &[(&str, &str)] = &[("Flattened", "OnceLock"), ("LaidFog", "Mutex")];

/// What nobody can tell the changes of from a copy of it.
const WHOLE: &[&str] = &["Content", "Area"];

/// What changes behind a shared reference, beside the atomics.
const CHANGEABLE: &[&str] = &[
    "Cell",
    "LazyCell",
    "Mutex",
    "OnceCell",
    "OnceLock",
    "RefCell",
    "RwLock",
    "SyncCell",
    "UnsafeCell",
];

fn makes_parts(file: &Path) -> bool {
    !visited(file, Implemented::of(KINDS)).types.is_empty()
}

/// The types that any of `traits` is implemented for, each with the line.
struct Implemented {
    traits: &'static [&'static str],
    types: Vec<(usize, String)>,
}

impl Implemented {
    fn of(traits: &'static [&'static str]) -> Implemented {
        Implemented {
            traits,
            types: Vec::new(),
        }
    }
}

impl<'ast> Visit<'ast> for Implemented {
    fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
        if let Some((of, _)) = &item.trait_
            && let Some(of) = of.segments.last()
            && self.traits.iter().any(|named| of.ident == named)
            && let syn::Type::Path(ty) = &*item.self_ty
            && let Some(ty) = ty.path.segments.last()
        {
            let line = item.impl_token.span.start().line;
            self.types.push((line, ty.ident.to_string()));
        }
        visit::visit_item_impl(self, item);
    }
}

/// The macros that write kinds, and what each call of any macro is given.
#[derive(Default)]
struct KindMacros {
    writes: Vec<String>,
    calls: Vec<(String, Vec<String>)>,
}

impl<'ast> Visit<'ast> for KindMacros {
    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        let mut named = Vec::new();
        idents_in(item.mac.tokens.clone(), &mut named);
        match (&item.ident, item.mac.path.segments.last()) {
            (Some(written), _) => {
                let is_kind = |pair: &[String]| pair[0] == "impl" && KINDS.contains(&&*pair[1]);
                if named.windows(2).any(is_kind) {
                    self.writes.push(written.to_string());
                }
            }
            (None, Some(called)) => self.calls.push((called.ident.to_string(), named)),
            _ => {}
        }
    }
}

fn idents_in(tokens: TokenStream, named: &mut Vec<String>) {
    for token in tokens {
        match token {
            TokenTree::Ident(ident) => named.push(ident.to_string()),
            TokenTree::Group(group) => idents_in(group.stream(), named),
            _ => {}
        }
    }
}

/// What a file keeps that can change, each with its line.
#[derive(Default)]
struct KeptBeside(Vec<(usize, String)>);

impl<'ast> Visit<'ast> for KeptBeside {
    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        if matches!(item.mutability, syn::StaticMutability::Mut(_))
            || held_by(&item.ty).iter().any(|held| changes(held))
        {
            let line = item.ident.span().start().line;
            self.0.push((line, format!("static {}", item.ident)));
        }
        visit::visit_item_static(self, item);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(last) = mac.path.segments.last()
            && last.ident == "thread_local"
        {
            let line = last.ident.span().start().line;
            self.0.push((line, "thread_local!".to_owned()));
        }
        visit::visit_macro(self, mac);
    }
}

/// The types a field holds, and the field's line.
struct HeldType {
    line: usize,
    held: Vec<String>,
}

/// Every type a file defines, with what each of its fields holds.
#[derive(Default)]
struct DefinedTypes(Vec<(String, HeldType)>);

impl DefinedTypes {
    fn take(&mut self, holder: &syn::Ident, fields: &syn::Fields) {
        for field in fields {
            let line = field.ty.span().start().line;
            let held = held_by(&field.ty);
            self.0.push((holder.to_string(), HeldType { line, held }));
        }
    }
}

impl<'ast> Visit<'ast> for DefinedTypes {
    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        self.take(&item.ident, &item.fields);
    }

    // A field is declared through a macro, whole.
    fn visit_item_macro(&mut self, item: &'ast syn::ItemMacro) {
        if let Ok(declared) = item.mac.parse_body::<syn::ItemStruct>() {
            self.take(&declared.ident, &declared.fields);
        }
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        for variant in &item.variants {
            self.take(&item.ident, &variant.fields);
        }
    }
}

fn changes(held: &str) -> bool {
    CHANGEABLE.contains(&held) || held.starts_with("Atomic")
}

fn held_by(ty: &syn::Type) -> Vec<String> {
    let mut held = HeldTypes::default();
    held.visit_type(ty);
    held.0
}

/// The types a value of a type holds itself. What it borrows, or a function of it takes or gives,
/// isn't its own: nothing that stands on can hold a borrow.
#[derive(Default)]
struct HeldTypes(Vec<String>);

impl<'ast> Visit<'ast> for HeldTypes {
    fn visit_type_path(&mut self, path: &'ast syn::TypePath) {
        if let Some(last) = path.path.segments.last() {
            self.0.push(last.ident.to_string());
            visit::visit_path_arguments(self, &last.arguments);
        }
    }

    fn visit_type_reference(&mut self, _: &'ast syn::TypeReference) {}

    fn visit_type_ptr(&mut self, _: &'ast syn::TypePtr) {}

    fn visit_type_fn_ptr(&mut self, _: &'ast syn::TypeFnPtr) {}

    fn visit_parenthesized_generic_arguments(
        &mut self,
        _: &'ast syn::ParenthesizedGenericArguments,
    ) {
    }
}
