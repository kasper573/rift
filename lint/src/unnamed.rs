use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use cargo_metadata::Package;
use syn::punctuated::Punctuated;
use syn::{Expr, Item, Lit, Meta, Token};
use walkdir::WalkDir;

/// A file no `mod` names compiles into nothing: whatever it tests or does never runs, and nothing
/// says so.
pub fn check(root: &Path, packages: &[Package], out: &mut Vec<String>) {
    for package in packages {
        let mut named = BTreeSet::new();
        for target in &package.targets {
            let start = target.src_path.as_std_path();
            let folder = start.parent().unwrap_or(root);
            follow(start, folder, &mut named);
        }
        let Some(home) = package.manifest_path.as_std_path().parent() else {
            continue;
        };
        let held = ["src", "tests"].map(|folder| WalkDir::new(home.join(folder)));
        let files = held.into_iter().flatten().filter_map(Result::ok);
        for file in files.map(|entry| entry.into_path()) {
            if file.extension().is_some_and(|kind| kind == "rs") && !named.contains(&file) {
                let shown = file.strip_prefix(root).unwrap_or(&file).display();
                out.push(format!("{shown}: no `mod` names it, so it never compiles"));
            }
        }
    }
}

fn follow(file: &Path, folder: &Path, named: &mut BTreeSet<PathBuf>) {
    if !named.insert(file.to_owned()) {
        return;
    }
    let read = fs::read_to_string(file).ok();
    let Some(parsed) = read.and_then(|text| syn::parse_file(&text).ok()) else {
        return;
    };
    follow_items(&parsed.items, folder, named);
}

fn follow_items(items: &[Item], folder: &Path, named: &mut BTreeSet<PathBuf>) {
    for item in items {
        let Item::Mod(module) = item else {
            continue;
        };
        let inner = folder.join(module.ident.to_string());
        if let Some((_, items)) = &module.content {
            follow_items(items, &inner, named);
            continue;
        }
        let beside = inner.with_extension("rs");
        let within = inner.join("mod.rs");
        let pointed = module.attrs.iter().filter_map(|attr| path_in(&attr.meta));
        let pointed = pointed.map(|path| folder.join(path));
        let files = [beside, within].into_iter().chain(pointed);
        for file in files.filter(|file| file.is_file()) {
            follow(&file, &inner, named);
        }
    }
}

fn path_in(attr: &Meta) -> Option<String> {
    match attr {
        Meta::NameValue(set) if set.path.is_ident("path") => match &set.value {
            Expr::Lit(value) => match &value.lit {
                Lit::Str(path) => Some(path.value()),
                _ => None,
            },
            _ => None,
        },
        Meta::List(list) if list.path.is_ident("cfg_attr") => {
            let within = Punctuated::<Meta, Token![,]>::parse_terminated;
            list.parse_args_with(within).ok()?.iter().find_map(path_in)
        }
        _ => None,
    }
}
