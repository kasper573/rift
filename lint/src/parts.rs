use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use syn::spanned::Spanned;
use syn::visit::{self, Visit};

use super::visited;

/// A part is made again when what it asked for is another. What a file that makes parts keeps beside
/// them is asked of nobody: a part made from it compiles, and stands on as it was once that changes.
/// Each of `files` goes by what it is told as.
pub fn check(files: &[(String, PathBuf)], out: &mut Vec<String>) {
    check_told_alike(files, out);
    for (told, file) in files.iter().filter(|(_, file)| makes_parts(file)) {
        let kept = visited(file, KeptBeside::default());
        for (line, changeable) in kept.changeable {
            out.push(format!(
                "{told}:{line}: `{changeable}` — a file that makes parts keeps nothing that can change: ask for it through `Asking`, or make it a part or a field"
            ));
        }
        for (line, holder, whole) in kept.whole {
            out.push(format!(
                "{told}:{line}: `{holder}` holds `{whole}` — no part made from a kept copy is told once it changes: hold what is read of it"
            ));
        }
    }
}

/// A part made again and told alike to what stood is dropped for that one, so a comparison that
/// leaves something out keeps the old where the new differs in just that.
fn check_told_alike(files: &[(String, PathBuf)], out: &mut Vec<String>) {
    let kinds: BTreeSet<String> = (files.iter())
        .flat_map(|(_, file)| visited(file, Implemented::of(COMPARED)).types)
        .map(|(_, kind)| kind)
        .filter(|kind| !TOLD_BY_HAND.contains(&kind.as_str()))
        .collect();
    for (told, file) in files {
        for (line, compared) in visited(file, Implemented::of(&["PartialEq"])).types {
            if kinds.contains(&compared) {
                out.push(format!(
                    "{told}:{line}: `impl PartialEq for {compared}` — what is told alike stands on as it was: derive it, so nothing it holds is left out"
                ));
            }
        }
    }
}

/// The traits by which a scene's kinds are kinds.
const KINDS: &[&str] = &["ScenePart", "SceneField", "SceneSetting", "LazyPart"];

/// Those of them whose values are held against what stood.
const COMPARED: &[&str] = KINDS;

/// The kinds whose own comparison leaves nothing out: one tells every one made again apart, the others
/// hold numbers, which stand for something only on the ground they lie on.
const TOLD_BY_HAND: &[&str] = &["LaidNode", "PlayedLiquidMap", "PlayedPaint"];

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

#[derive(Default)]
struct KeptBeside {
    changeable: Vec<(usize, String)>,
    whole: Vec<(usize, String, String)>,
}

impl KeptBeside {
    fn take(&mut self, holder: &syn::Ident, ty: &syn::Type) {
        let held = held_by(ty).into_iter();
        let whole = held.filter(|held| WHOLE.contains(&held.as_str()));
        let line = ty.span().start().line;
        self.whole
            .extend(whole.map(|whole| (line, holder.to_string(), whole)));
    }

    fn take_fields(&mut self, holder: &syn::Ident, fields: &syn::Fields) {
        for field in fields {
            self.take(holder, &field.ty);
        }
    }
}

impl<'ast> Visit<'ast> for KeptBeside {
    fn visit_item_static(&mut self, item: &'ast syn::ItemStatic) {
        let changes =
            |held: &String| CHANGEABLE.contains(&held.as_str()) || held.starts_with("Atomic");
        if matches!(item.mutability, syn::StaticMutability::Mut(_))
            || held_by(&item.ty).iter().any(changes)
        {
            let line = item.ident.span().start().line;
            self.changeable
                .push((line, format!("static {}", item.ident)));
        }
        self.take(&item.ident, &item.ty);
        visit::visit_item_static(self, item);
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        if let Some(last) = mac.path.segments.last()
            && last.ident == "thread_local"
        {
            let line = last.ident.span().start().line;
            self.changeable.push((line, "thread_local!".to_owned()));
        }
        visit::visit_macro(self, mac);
    }

    fn visit_item_struct(&mut self, item: &'ast syn::ItemStruct) {
        self.take_fields(&item.ident, &item.fields);
        visit::visit_item_struct(self, item);
    }

    fn visit_item_enum(&mut self, item: &'ast syn::ItemEnum) {
        for variant in &item.variants {
            self.take_fields(&item.ident, &variant.fields);
        }
        visit::visit_item_enum(self, item);
    }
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
