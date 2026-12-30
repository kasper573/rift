//! Stills of the creatures and the bodies, as they are dressed and coloured: the game's own
//! pictures of a whole body standing idle, taken a few at a time.

use std::collections::HashMap;

use bevy::prelude::*;
use engine::core::content::{Content, ContentFile, table_of};
use engine::systems::actor::portrait::ActorPortraits;
use engine::systems::actor::{ActorModel, Appearance, BodyDef, BodySize};
use engine::systems::npc::NpcDef;
use ui::egui;

use crate::app::Editor;

/// How many bodies stand to be pictured at once: a list opens faster than its bodies load.
const AT_ONCE: usize = 4;

/// The stills of the creatures and the bodies shown last, by the path of each.
#[derive(Default)]
pub struct ActorStills {
    /// None for what no still can be taken of.
    settled: HashMap<String, Option<egui::TextureId>>,
    /// What was shown since the last frame.
    asked: Vec<String>,
}

impl ActorStills {
    /// The still of the creature or the body at `path`, taken before long when there is none yet.
    pub fn still(&mut self, ctx: &egui::Context, path: &str) -> Option<egui::TextureId> {
        if !self.asked.iter().any(|asked| asked == path) {
            self.asked.push(path.to_owned());
        }
        let settled = self.settled.get(path).copied();
        if settled.is_none() {
            ctx.request_repaint();
        }
        settled.flatten()
    }
}

/// Has the stills shown taken that are missing. To be called once the pictures of a game that
/// loaded again are given up, since what is kept here is among them.
pub fn sync(editor: &mut Editor, world: &mut World) {
    let stills = &mut editor.form.thumbnails.renders.actors;
    let asked = std::mem::take(&mut stills.asked);
    stills.settled.clear();
    let content = (editor.project.as_ref()).and_then(|project| project.content.as_ref());
    let (Some(content), Some(mut portraits)) =
        (content, world.get_resource_mut::<ActorPortraits>())
    else {
        return;
    };
    for path in asked {
        let Some(appearance) =
            appearance_of(content, &path).filter(|appearance| portraits.has_idling(appearance))
        else {
            stills.settled.insert(path, None);
            continue;
        };
        if let Some(texture) = portraits.idling(&appearance) {
            stills.settled.insert(path, Some(texture));
        } else if portraits.waiting() < AT_ONCE {
            portraits.ask_idling(&appearance);
        }
    }
}

/// What the thing at `path` looks like, where its body loaded.
fn appearance_of(content: &Content, path: &str) -> Option<Appearance> {
    let appearance = match table_of(path)? {
        NpcDef::TABLE => {
            let npc = content.by_path::<NpcDef>(path)?.get(content);
            npc.look.laid(content)?;
            npc.appearance(content)
        }
        BodyDef::TABLE => Appearance::of(content.by_path::<BodyDef>(path)?),
        _ => return None,
    };
    ActorModel::loaded(content, appearance.body)?;
    // Taken to fill its picture, a body looks the same at any size.
    Some(Appearance {
        size: BodySize::OWN,
        ..appearance
    })
}
