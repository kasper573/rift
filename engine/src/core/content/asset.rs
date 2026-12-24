use super::SchemaMark;
use std::borrow::Cow;
use std::fmt::{Display, Formatter};
use std::sync::Arc;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use strum::{EnumString, IntoStaticStr, VariantArray};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, EnumString, IntoStaticStr, VariantArray)]
#[strum(serialize_all = "snake_case")]
pub enum AssetKind {
    Image,
    Audio,
    Model,
}

impl AssetKind {
    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            AssetKind::Image => &["png"],
            AssetKind::Audio => &["flac", "wav"],
            AssetKind::Model => &["glb"],
        }
    }

    pub fn of(path: &str) -> Option<AssetKind> {
        let (_, extension) = path.rsplit_once('.')?;
        AssetKind::VARIANTS.iter().copied().find(|kind| {
            kind.extensions()
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
        })
    }
}

macro_rules! asset_ref {
    ($name:ident, $kind:ident) => {
        #[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(String);

        impl $name {
            pub fn new(path: impl Into<String>) -> $name {
                $name(path.into())
            }

            pub fn path(&self) -> String {
                self.0.clone()
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl JsonSchema for $name {
            fn schema_name() -> Cow<'static, str> {
                Cow::Borrowed(stringify!($name))
            }

            fn json_schema(generator: &mut SchemaGenerator) -> Schema {
                let mut schema = String::json_schema(generator);
                let kind: &'static str = AssetKind::$kind.into();
                SchemaMark::Asset.set(&mut schema, kind);
                schema
            }

            fn inline_schema() -> bool {
                true
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&super::id::written_path(&self.0))
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(
                deserializer: D,
            ) -> Result<$name, D::Error> {
                let human = deserializer.is_human_readable();
                let path = String::deserialize(deserializer)?;
                if human {
                    super::id::scope_asset(&path);
                }
                Ok($name(path))
            }
        }
    };
}

asset_ref!(ImageRef, Image);
asset_ref!(AudioRef, Audio);
asset_ref!(ModelRef, Model);

/// A folder of clips, named by its path from the game folder, each clip telling what it is of by
/// its own name.
#[derive(Clone, Debug, PartialEq)]
pub struct ClipFolder {
    path: String,
    clips: Arc<[AudioRef]>,
}

impl ClipFolder {
    /// The folder at `path`, holding `clips`.
    pub fn of(path: impl Into<String>, clips: impl IntoIterator<Item = AudioRef>) -> ClipFolder {
        ClipFolder {
            path: path.into(),
            clips: clips.into_iter().collect(),
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    /// Every clip in it, with the name of each without its extension.
    pub fn clips(&self) -> impl Iterator<Item = (&str, &AudioRef)> {
        self.clips.iter().map(|clip| {
            let (path, _) = clip.0.rsplit_once('.').unwrap_or((&clip.0, ""));
            (path.rsplit('/').next().unwrap_or(path), clip)
        })
    }

    /// The clip named `name`, where it has one.
    pub fn clip(&self, name: &str) -> Option<&AudioRef> {
        self.clips()
            .find(|(known, _)| *known == name)
            .map(|(_, clip)| clip)
    }
}

impl JsonSchema for ClipFolder {
    fn schema_name() -> Cow<'static, str> {
        Cow::Borrowed("ClipFolder")
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        let mut schema = String::json_schema(generator);
        let kind: &'static str = AssetKind::Audio.into();
        SchemaMark::AssetFolder.set(&mut schema, kind);
        schema
    }

    fn inline_schema() -> bool {
        true
    }
}

impl Serialize for ClipFolder {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let written = super::id::written_path(&self.path);
        if written != self.path {
            return serializer.serialize_str(&written);
        }
        // One whose files all go to one place went there with them.
        let mut goes = self.clips.iter().map(|clip| {
            let written = super::id::written_path(&clip.0);
            super::files::parent_of(&written).to_owned()
        });
        let first = goes.next().unwrap_or_else(|| self.path.clone());
        let whole = goes.all(|folder| folder == first);
        serializer.serialize_str(if whole { &first } else { &self.path })
    }
}

impl<'de> Deserialize<'de> for ClipFolder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<ClipFolder, D::Error> {
        let path = String::deserialize(deserializer)?;
        let clips = super::id::scope_folder(&path, AssetKind::Audio);
        Ok(ClipFolder::of(path, clips.into_iter().map(AudioRef)))
    }
}

/// How much a file weighs to download.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileSize(pub usize);

impl FileSize {
    pub const fn kib(kib: usize) -> FileSize {
        FileSize(kib * 1024)
    }
}

impl Display for FileSize {
    fn fmt(&self, f: &mut Formatter) -> std::fmt::Result {
        write!(f, "{} KiB", self.0.div_ceil(1024))
    }
}
