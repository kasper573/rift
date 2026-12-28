//! What models with joints, files of clips and masks become as they are brought in: a body, or a
//! part of one there is. All of it is made at once from what the files propose, as one step, so the
//! page of the body shows it as the game does; each line answered otherwise makes that step again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use engine::core::content::files::part_file;
use engine::core::content::{
    ContentFile, FolderReader, GameText, ImageRef, ModelRef, fields_file, parent_of,
};
use engine::core::units::Millis;
use engine::field;
use engine::systems::actor::LookDef;
use engine::systems::actor::body::{
    ATTACK, BodyDef, BodyHand, BodyHitbox, BorrowedClips, Play, Point, SIT, WardrobeGroup,
    WardrobePiece,
};
use engine::systems::actor::skeleton::{
    BodyRegion, ClipName, JointName, PieceGroupKey, PlayName, TintName,
};
use engine::systems::class::ClassDef;
use engine::systems::mount::{Ridden, Travels};
use engine::systems::npc::NpcDef;
use engine::systems::registry;
use serde_json::Value;

use super::model::Model;
use super::rig::{self, ProposedPiece};
use super::taking::taken_in;
use super::{masks, returning};
use crate::app::Editor;
use crate::make;
use crate::moves::free_path;
use crate::names::{in_words, title_of_file};
use crate::project::history::StepVersion;
use crate::project::{ContentEdit, FileBytes, Project, ProjectFiles};
use crate::rows::{self, name_from};

/// Where the files were let go of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SheetPlace {
    /// In this folder.
    Folder(String),
    /// Nowhere of their own: each thing made of them lies where most of its kind do.
    Game,
    /// On the page of this body, the pieces of this group of them in sight.
    Body {
        body: String,
        group: Option<PieceGroupKey>,
    },
    /// On the page of this creature or class.
    Wearer(String),
}

impl SheetPlace {
    pub(crate) fn is_a_body(&self) -> bool {
        matches!(self, SheetPlace::Body { .. })
    }
}

/// What the files become.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Becomes {
    NewBody,
    /// A body based on the one at this path, drawn as the model and moved as that one is.
    VariantOf(String),
    /// The model of the body at this path, compared with the one it has.
    ModelOf(String),
    ClipsOf(String),
    PiecesOf(String, PieceGroupKey),
    /// Where the paints of the body at this path lie.
    MasksOf(String),
}

/// A model brought in, called as its file was.
pub struct SheetModel {
    pub name: String,
    pub model: Model,
    /// The joint of the first model it hangs from, for one that brings joints of its own.
    pub hangs_from: Option<String>,
}

pub struct ImportSheet {
    pub models: Vec<SheetModel>,
    /// The pictures brought in, each called as its file was.
    pub pictures: Vec<(String, Vec<u8>)>,
    place: SheetPlace,
    pub becomes: Becomes,
    /// All the files could become instead.
    pub offered: Vec<Becomes>,
    pub name: String,
    pub plays: BTreeMap<PlayName, ClipName>,
    pub hitbox: Option<BodyHitbox>,
    /// Whether the hitbox was said rather than proposed.
    pub hitbox_said: bool,
    pub hit: Option<Millis>,
    pub hit_said: bool,
    /// The joints of the clips made on another rig.
    pub theirs: BTreeSet<String>,
    /// Which joint of the body each joint of the clips moves, where they were made on another rig.
    pub pairs: BTreeMap<JointName, JointName>,
    pub hands: bool,
    pub seat: bool,
    /// The paint that lies where the picture is red, green, blue and black.
    pub paints: [Option<TintName>; 4],
    /// Whether a creature is made that has the body, or the one it was dropped on takes it.
    pub worn: bool,
    /// Why what was answered last can't be.
    pub refused: Option<String>,
    /// The page it shows on.
    pub page: String,
    /// The step that makes it all.
    step: Option<StepVersion>,
    label: String,
    /// Every file the step wrote, as it was before.
    before: BTreeMap<String, Option<FileBytes>>,
}

/// The nodes of a model that say where something is held or sat on.
const GRIP: &str = "grip";
const SEAT: &str = "seat";
const HAND_RIGHT: &str = "hand_right";
const HAND_LEFT: &str = "hand_left";

/// Takes `models` and `pictures` in where they were let go of, as they propose themselves, and
/// opens the page they show on with the sheet of what was proposed.
pub fn begin(
    editor: &mut Editor,
    place: SheetPlace,
    models: Vec<(String, Model)>,
    pictures: Vec<(String, Vec<u8>)>,
) -> Result<(), String> {
    let mut sheet = ImportSheet::proposed(editor, place, models, pictures)?;
    if let Becomes::ModelOf(body) = &sheet.becomes {
        let body = body.clone();
        return become_model(editor, &sheet, &body);
    }
    sheet.make(editor)?;
    show_page(editor, &sheet.page.clone());
    editor.views.sheet = Some(sheet);
    Ok(())
}

/// Makes again what the open sheet makes, now that `answer` changed it. What can't be is refused on
/// the sheet, and all stays as it was.
pub fn answer(editor: &mut Editor, answer: impl FnOnce(&mut ImportSheet)) {
    let Some(mut sheet) = editor.views.sheet.take() else {
        return;
    };
    let (becomes, page) = (sheet.becomes.clone(), sheet.page.clone());
    answer(&mut sheet);
    if sheet.becomes != becomes {
        if let Becomes::ModelOf(body) = &sheet.becomes {
            let body = body.clone();
            editor.undo();
            if let Err(reason) = become_model(editor, &sheet, &body) {
                editor.warn(reason);
            }
            return;
        }
        sheet.propose(editor);
    }
    sheet.refused = sheet.make(editor).err();
    if sheet.page != page {
        show_page(editor, &sheet.page.clone());
    }
    editor.views.sheet = Some(sheet);
}

/// Whether the step the open sheet makes is still the last one: once anything else was done, or it
/// was taken back, the body is worked on by its page alone.
pub fn stands(editor: &Editor) -> bool {
    let sheet = editor.views.sheet.as_ref();
    let made = sheet.and_then(|sheet| sheet.step);
    let last = (editor.project.as_ref()).and_then(last_step);
    made.is_some() && made.map(|step| step.step) == last.map(|step| step.step)
}

/// Says on the open sheet that the game doesn't load with what it was answered last, `label` being
/// the step that was taken back: all stays as it was before that answer.
pub(crate) fn refused(editor: &mut Editor, label: &str, reason: &str) {
    if let Some(sheet) = &mut editor.views.sheet
        && sheet.label == label
    {
        sheet.refused = Some(reason.to_owned());
    }
}

/// Closes the sheet, all it made staying.
pub fn keep(editor: &mut Editor) {
    editor.views.sheet = None;
}

/// Closes the sheet and takes back all it made.
pub fn cancel(editor: &mut Editor) {
    if stands(editor) {
        editor.undo();
    }
    editor.views.sheet = None;
}

fn last_step(project: &Project) -> Option<StepVersion> {
    Some(project.history.standing().last()?.version)
}

fn show_page(editor: &mut Editor, body: &str) {
    editor.open_row(BodyDef::TABLE, body);
}

fn become_model(editor: &mut Editor, sheet: &ImportSheet, body: &str) -> Result<(), String> {
    let first = sheet.models.first().ok_or("there is no model")?;
    show_page(editor, body);
    let model = part_file(body, ".glb");
    returning::replaced(editor, &model, &first.model.clone().write())
}

impl ImportSheet {
    fn proposed(
        editor: &Editor,
        place: SheetPlace,
        models: Vec<(String, Model)>,
        pictures: Vec<(String, Vec<u8>)>,
    ) -> Result<ImportSheet, String> {
        let project = editor.project.as_ref().ok_or("no folder is open")?;
        let mut models: Vec<SheetModel> = models
            .into_iter()
            .map(|(name, model)| SheetModel {
                name,
                model,
                hangs_from: None,
            })
            .collect();
        // What is drawn comes before what only moves it.
        models.sort_by_key(|held| held.model.shows_nothing());
        let offered = offered(project, &place, &models, &pictures);
        let becomes = offered.first().cloned();
        let becomes = becomes.ok_or("nothing here can be made of it")?;
        let named = models.first().map(|held| &held.name);
        let named = named.or(pictures.first().map(|(name, _)| name));
        let name = named.map_or_else(String::new, |name| in_words(&name_from(name)));
        let mut sheet = ImportSheet {
            hitbox: models.first().map(|held| rig::hitbox(&held.model)),
            hitbox_said: false,
            models,
            pictures,
            place,
            becomes,
            offered,
            label: format!("Bring in {name}"),
            name,
            plays: BTreeMap::new(),
            hit: None,
            hit_said: false,
            theirs: BTreeSet::new(),
            pairs: BTreeMap::new(),
            hands: false,
            seat: false,
            paints: [None, None, None, None],
            worn: true,
            refused: None,
            page: String::new(),
            step: None,
            before: BTreeMap::new(),
        };
        sheet.propose(editor);
        Ok(sheet)
    }

    /// Answers every line anew as the files propose for what they become.
    fn propose(&mut self, editor: &Editor) {
        let Some(project) = editor.project.as_ref() else {
            return;
        };
        self.plays.clear();
        self.theirs.clear();
        self.pairs.clear();
        self.hit = None;
        self.hit_said = false;
        let points = self.models.first().map(|held| held.model.names());
        let points = points.unwrap_or_default();
        self.hands = [HAND_RIGHT, HAND_LEFT, GRIP]
            .iter()
            .any(|point| points.contains(*point));
        self.seat = points.contains(SEAT) && somebody_sits(project);
        match &self.becomes {
            Becomes::NewBody => {
                self.hitbox = self.models.first().map(|held| rig::hitbox(&held.model));
                self.hitbox_said = false;
                self.propose_hanging();
                self.plays = rig::matched(&self.clips());
                self.propose_hit();
                let ours = self.models.first().map(|held| held.model.joints());
                self.propose_pairs(&ours.unwrap_or_default());
            }
            Becomes::VariantOf(base) => {
                if let Ok(base) = project.read::<BodyDef>(base) {
                    self.hitbox = Some(base.hitbox);
                    self.hitbox_said = false;
                }
            }
            Becomes::ClipsOf(body) => {
                let ours = rig_of(project, body).map(|rig| rig.names());
                self.propose_pairs(&ours.unwrap_or_default());
            }
            Becomes::MasksOf(body) => {
                if let Ok(body) = project.read::<BodyDef>(body) {
                    let mut paints = body.paints.keys().cloned();
                    self.paints = [paints.next(), paints.next(), paints.next(), None];
                }
            }
            Becomes::ModelOf(_) | Becomes::PiecesOf(..) => {}
        }
    }

    fn propose_hanging(&mut self) {
        let Some((first, others)) = self.models.split_first_mut() else {
            return;
        };
        let known = first.model.names();
        let top = first.model.top_joint().map(|(top, _)| top);
        for held in others {
            held.hangs_from = held.model.top_joint().and_then(|(own, above)| {
                if held.model.shows_nothing() || known.contains(&own) {
                    return None;
                }
                let above = above.and_then(|above| rig::hangs_from(&known, &above));
                above.or_else(|| top.clone())
            });
        }
    }

    fn propose_hit(&mut self) {
        let attack = self.plays.get(&PlayName::new(ATTACK));
        let length = attack.and_then(|clip| self.length_of(clip));
        self.hit = length.map(rig::hit);
    }

    fn propose_pairs(&mut self, ours: &BTreeSet<String>) {
        self.theirs = (self.models.iter())
            .filter(|held| self.is_foreign(&held.model, ours))
            .flat_map(|held| held.model.joints())
            .collect();
        self.pairs = rig::joint_pairs(&self.theirs, ours);
    }

    /// Whether `model` is a file of clips made on other joints than `ours`.
    fn is_foreign(&self, model: &Model, ours: &BTreeSet<String>) -> bool {
        model.shows_nothing() && !model.joints().is_subset(ours)
    }

    /// The joints of the clips that move none of the body's.
    pub fn unpaired(&self) -> Vec<String> {
        let paired = |his: &&String| self.pairs.contains_key(&JointName::new(his.as_str()));
        self.theirs
            .iter()
            .filter(|his| !paired(his))
            .cloned()
            .collect()
    }

    /// The joints of the body something of the files can go on.
    pub fn joints(&self, editor: &Editor) -> Vec<String> {
        let rig = match &self.becomes {
            Becomes::ClipsOf(body) => {
                let project = editor.project.as_ref();
                project.and_then(|project| rig_of(project, body))
            }
            _ => self.models.first().map(|held| held.model.clone()),
        };
        rig.map_or_else(Vec::new, |rig| rig.joints().into_iter().collect())
    }

    /// Every clip the files hold, each once.
    pub fn clips(&self) -> Vec<String> {
        let mut clips: Vec<String> = Vec::new();
        for clip in self.models.iter().flat_map(|held| held.model.clips()) {
            if !clips.contains(&clip) {
                clips.push(clip);
            }
        }
        clips
    }

    pub fn length_of(&self, clip: &ClipName) -> Option<Millis> {
        let mut lengths = (self.models.iter()).filter_map(|held| held.model.clip_length(&clip.0));
        lengths.next().map(|length| length.millis())
    }

    /// Whether the first model has a node called `point`.
    pub fn has_point(&self, points: &[&str]) -> bool {
        let names = self.models.first().map(|held| held.model.names());
        names.is_some_and(|names| points.iter().any(|point| names.contains(*point)))
    }

    /// Who is dressed in what is made: the creature or class the files were dropped on.
    pub fn wearer(&self) -> Option<&str> {
        match &self.place {
            SheetPlace::Wearer(wearer) => Some(wearer),
            _ => None,
        }
    }

    /// The pieces of `body` the files are.
    pub fn pieces(&self, project: &Project, body: &str) -> Vec<ProposedPiece> {
        let names: Vec<String> = self.models.iter().map(|held| held.name.clone()).collect();
        let held = project.read::<BodyDef>(body).ok();
        let files = held.iter().flat_map(|held| held.pieces());
        let files = files.flat_map(|(.., piece)| &piece.files);
        let folder = rows::fullest_folder(files.map(|file| file.as_str().to_owned()));
        let folder = folder.unwrap_or_else(|| parent_of(body).to_owned());
        let swaps = swaps_over(project, body);
        rig::pieces(&names, &title_of_file(body), &folder, &swaps)
    }

    /// Makes all of it as the lines say, as one step in place of the one before.
    fn make(&mut self, editor: &mut Editor) -> Result<(), String> {
        let project = editor.project.as_ref().ok_or("no folder is open")?;
        let mut edit = ContentEdit::new(self.label.clone());
        if self.step.is_some() {
            edit = edit.amending(&self.label);
        }
        for (file, before) in &self.before {
            match before {
                Some(bytes) => edit.write_as_is(file.clone(), bytes.clone()),
                None if project.files.contains(file) => edit.remove(file.clone()),
                None => &mut edit,
            };
        }
        let page = self.write(&mut edit, project)?;
        let mut before = self.before.clone();
        for change in &edit.changes {
            let was = || project.files.get(&change.file);
            before.entry(change.file.clone()).or_insert_with(was);
        }
        editor.try_apply(edit)?;
        self.before = before;
        self.page = page;
        self.step = self.step.or(editor.project.as_ref().and_then(last_step));
        Ok(())
    }

    /// Writes all of it into `edit`: the body it shows on.
    fn write(&self, edit: &mut ContentEdit, project: &Project) -> Result<String, String> {
        match &self.becomes {
            Becomes::NewBody | Becomes::VariantOf(_) => self.write_body(edit, project),
            Becomes::ClipsOf(body) => {
                self.write_clips(edit, project, body)?;
                Ok(body.clone())
            }
            Becomes::PiecesOf(body, group) => {
                self.write_pieces(edit, project, body, group)?;
                Ok(body.clone())
            }
            Becomes::MasksOf(body) => {
                self.write_masks(edit, project, body)?;
                Ok(body.clone())
            }
            Becomes::ModelOf(_) => Err("a model is compared with the one there is".to_owned()),
        }
    }

    fn write_body(&self, edit: &mut ContentEdit, project: &Project) -> Result<String, String> {
        let stem = name_from(&self.name);
        if stem.is_empty() {
            return Err("It needs a name".to_owned());
        }
        let files = project.files.with(&edit.changes);
        let folder = match &self.place {
            SheetPlace::Folder(folder) => folder.clone(),
            SheetPlace::Body { body, .. } => parent_of(body).to_owned(),
            SheetPlace::Game | SheetPlace::Wearer(_) => {
                rows::home_of(&files.index(), BodyDef::TABLE)
            }
        };
        let path = rows::new_path(&files, &folder, BodyDef::TABLE, &stem);
        let first = self.models.first().ok_or("there is no model")?;
        let file = part_file(&path, ".glb");
        if let Becomes::VariantOf(base) = &self.becomes {
            write_model(edit, &files, &file, first.model.clone())?;
            let reader = project.reader_after(edit);
            let fields = reader.new_based_on(BodyDef::TABLE, &path, base);
            let fields = fields.ok_or("it can't be based on that body")?;
            edit.write(fields_file(&path), FileBytes::from(fields));
            if self.hitbox_said {
                self.state_body(edit, project, &path, |_| {})?;
            }
        } else {
            let mut model = first.model.clone();
            let mut foreign = Vec::new();
            let ours = first.model.joints();
            for held in &self.models[1..] {
                if self.is_foreign(&held.model, &ours) {
                    foreign.push(held);
                } else {
                    join(&mut model, held)?;
                }
            }
            let mut held: BTreeSet<String> = model.clips().into_iter().collect();
            write_model(edit, &files, &file, model)?;
            let mut borrowed = Vec::new();
            for of in foreign {
                let clips = self.write_foreign(edit, &files, (parent_of(&path), of), &mut held)?;
                borrowed.push(clips);
            }
            let reader = project.reader_after(edit);
            let fields = reader.new_thing(BodyDef::TABLE, &path, &self.name);
            let fields = fields.ok_or("this game holds no bodies")?;
            edit.write(fields_file(&path), FileBytes::from(fields));
            self.state_body(edit, project, &path, |body| self.fill(body, borrowed))?;
            self.seat_rider(edit, project, &path)?;
        }
        if self.worn {
            self.dress(edit, project, &path)?;
        }
        Ok(path)
    }

    /// Has the body at `path`, new in `edit`, state what `state` makes of it.
    fn state_body(
        &self,
        edit: &mut ContentEdit,
        project: &Project,
        path: &str,
        state: impl FnOnce(&mut BodyDef),
    ) -> Result<(), String> {
        let hitbox = self.hitbox.ok_or("there is no model")?;
        let reader = project.reader_after(edit);
        let laid = reader.laid_json(path).ok_or("the body doesn't read")?;
        let mut fields = registry().own_fields(BodyDef::TABLE, laid.clone());
        // Only the model tells what a body is hit in, and none reads without it.
        put(&reader, &mut fields, field!(BodyDef, hitbox), &hitbox)?;
        let mut body: BodyDef = reader.from_json(&fields)?;
        state(&mut body);
        let fields = reader.to_json(&body)?;
        let stated = reader.stating(path, &fields);
        edit.hold(path, stated.ok_or("the body doesn't write")?);
        Ok(())
    }

    fn fill(&self, body: &mut BodyDef, borrowed: Vec<ModelRef>) {
        for (play, clip) in &self.plays {
            body.plays.0.insert(play.clone(), Play::Clip(clip.clone()));
        }
        if let Some((hit, attack)) = self.hit.zip(self.plays.get(&PlayName::new(ATTACK))) {
            body.marks.entry(attack.clone()).or_default().hit = Some(hit);
        }
        if !borrowed.is_empty() {
            body.retarget.push(BorrowedClips {
                clips: borrowed,
                joints: self.pairs.clone(),
            });
        }
        let names = self.models.first().map(|held| held.model.names());
        let names = names.unwrap_or_default();
        if self.hands {
            let main = if names.contains(HAND_RIGHT) {
                HAND_RIGHT
            } else {
                GRIP
            };
            let hands = [(main, "Main hand"), (HAND_LEFT, "Off hand")];
            for (joint, name) in hands
                .into_iter()
                .filter(|(joint, _)| names.contains(*joint))
            {
                body.hands.push(BodyHand {
                    name: name.into(),
                    at: Point::on(joint),
                    mirrored: joint == HAND_LEFT,
                    strap: None,
                    clasp: None,
                });
            }
        }
    }

    /// Has the body at `path` be ridden from its seat, the rest of how as every body starts.
    fn seat_rider(
        &self,
        edit: &mut ContentEdit,
        project: &Project,
        path: &str,
    ) -> Result<(), String> {
        if !self.seat || !self.has_point(&[SEAT]) {
            return Ok(());
        }
        let reader = project.reader_after(edit);
        let mut ridden = Value::Object(Default::default());
        put(&reader, &mut ridden, field!(Ridden, name), &self.name)?;
        put(&reader, &mut ridden, field!(Ridden, seat), &Point::on(SEAT))?;
        put(
            &reader,
            &mut ridden,
            field!(Ridden, rides),
            &PlayName::new(SIT),
        )?;
        put(
            &reader,
            &mut ridden,
            field!(Ridden, travels),
            &Travels::Riding,
        )?;
        let file = fields_file(path);
        let stated = edit.update_json(&project.files, &file, |fields| {
            put(&reader, fields, field!(BodyDef, ridden), &ridden).ok()
        });
        stated.ok_or_else(|| "the body doesn't write".to_owned())
    }

    /// Has a creature of the body's name look as the body at `path`, or whoever the files were
    /// dropped on.
    fn dress(&self, edit: &mut ContentEdit, project: &Project, path: &str) -> Result<(), String> {
        let wearer = match self.wearer() {
            Some(wearer) => wearer.to_owned(),
            None => {
                let files = project.files.with(&edit.changes);
                let folder = rows::home_of(&files.index(), NpcDef::TABLE);
                let stem = name_from(&self.name);
                let npc = rows::new_path(&files, &folder, NpcDef::TABLE, &stem);
                make::content_file(edit, project, NpcDef::TABLE, &npc, &self.name)?;
                npc
            }
        };
        let reader = project.reader_after(edit);
        let look = LookDef {
            body: reader.id_of::<BodyDef>(path),
            ..LookDef::default()
        };
        let table = engine::core::content::table_of(&wearer).unwrap_or_default();
        let pointer = match table {
            NpcDef::TABLE => field!(NpcDef, look),
            ClassDef::TABLE => field!(ClassDef, look),
            _ => return Err(format!("{} has no look", title_of_file(&wearer))),
        };
        let laid = reader
            .laid_json(&wearer)
            .ok_or("its creature doesn't read")?;
        let mut fields = registry().own_fields(table, laid);
        put(&reader, &mut fields, pointer, &look)?;
        let stated = reader.stating(&wearer, &fields);
        edit.hold(&wearer, stated.ok_or("its creature doesn't write")?);
        Ok(())
    }

    /// Adds the clips to the body at `path`: into the file of its joints those made on them, and
    /// as files of their own those made on others.
    fn write_clips(
        &self,
        edit: &mut ContentEdit,
        project: &Project,
        path: &str,
    ) -> Result<(), String> {
        let files = project.files.with(&edit.changes);
        let reader = project.reader_after(edit);
        let body = reader.read::<BodyDef>(path);
        let mut body = Arc::unwrap_or_clone(body.map_err(|_| "the body doesn't read")?);
        let rig = body.model.rig().ok_or("the body has no joints")?.clone();
        let bytes = files.get(rig.as_str()).ok_or("the body's model is gone")?;
        let mut own = Model::read(&bytes)?;
        let ours = own.names();
        let mut held: BTreeSet<String> = own.clips().into_iter().collect();
        for file in body.retarget.iter().flat_map(|from| &from.clips) {
            let model = files
                .get(file.as_str())
                .and_then(|bytes| Model::read(&bytes).ok());
            held.extend(model.iter().flat_map(Model::clips));
        }
        let mut adopted = false;
        let mut borrowed = Vec::new();
        for of in &self.models {
            if of.model.joints().is_subset(&ours) {
                for clip in of.model.clips() {
                    let called = free_clip(&clip, &held);
                    own.adopt_clip(&of.model, &clip, &called);
                    held.insert(called);
                    adopted = true;
                }
            } else {
                let place = (parent_of(path), of);
                borrowed.push(self.write_foreign(edit, &files, place, &mut held)?);
            }
        }
        if adopted {
            write_model(edit, &files, rig.as_str(), own)?;
        }
        if borrowed.is_empty() {
            return Ok(());
        }
        let alike = body
            .retarget
            .iter_mut()
            .find(|from| from.joints == self.pairs);
        match alike {
            Some(from) => from.clips.extend(borrowed),
            None => body.retarget.push(BorrowedClips {
                clips: borrowed,
                joints: self.pairs.clone(),
            }),
        }
        edit.write_content_in(&reader, path, &body)?;
        Ok(())
    }

    /// Writes the file of clips `of`, made on other joints, into `folder`, its clips by names none
    /// of `held` has.
    fn write_foreign(
        &self,
        edit: &mut ContentEdit,
        files: &ProjectFiles,
        (folder, of): (&str, &SheetModel),
        held: &mut BTreeSet<String>,
    ) -> Result<ModelRef, String> {
        let mut model = of.model.clone();
        for clip in model.clips() {
            let called = free_clip(&clip, held);
            if called != clip {
                model.rename_clip(&clip, &called);
            }
            held.insert(called);
        }
        let file = free_path(files, folder, &format!("{}.glb", name_from(&of.name)), &[]);
        write_model(edit, files, &file, model)?;
        Ok(ModelRef::new(file))
    }

    fn write_pieces(
        &self,
        edit: &mut ContentEdit,
        project: &Project,
        path: &str,
        group: &PieceGroupKey,
    ) -> Result<(), String> {
        let files = project.files.with(&edit.changes);
        let reader = project.reader_after(edit);
        let body = reader.read::<BodyDef>(path);
        let mut body = Arc::unwrap_or_clone(body.map_err(|_| "the body doesn't read")?);
        for piece in self.pieces(project, path) {
            if body.pieces().any(|(_, known, _)| *known == piece.key) {
                return Err(format!("It has a piece called {} already", piece.key));
            }
            for (from, file) in piece.files.iter().chain(&piece.twins) {
                if files.contains(file) {
                    return Err(format!(
                        "{} is another file's place already",
                        title_of_file(file)
                    ));
                }
                write_model(edit, &files, file, self.models[*from].model.clone())?;
            }
            let pieces = body.wardrobe.entry(group.clone());
            let pieces = pieces.or_insert_with(|| WardrobeGroup {
                label: GameText::default(),
                covers: vec![BodyRegion::new(group.as_str())],
                hides: Vec::new(),
                pieces: Default::default(),
            });
            let files = piece.files.into_iter().map(|(_, file)| ModelRef::new(file));
            let held = WardrobePiece {
                id: None,
                files: files.collect(),
                only_here: false,
                covers: None,
                hides: None,
                texture: None,
                masks: Default::default(),
            };
            pieces.pieces.insert(piece.key, held);
        }
        edit.write_content_in(&reader, path, &body)?;
        Ok(())
    }

    fn write_masks(
        &self,
        edit: &mut ContentEdit,
        project: &Project,
        path: &str,
    ) -> Result<(), String> {
        let files = project.files.with(&edit.changes);
        let reader = project.reader_after(edit);
        let body = reader.read::<BodyDef>(path);
        let mut body = Arc::unwrap_or_clone(body.map_err(|_| "the body doesn't read")?);
        for (name, bytes) in &self.pictures {
            let parts = masks::split(bytes)?;
            for (paint, mask) in self.paints.iter().zip(parts) {
                let Some((paint, mask)) = paint.as_ref().zip(mask) else {
                    continue;
                };
                let file = format!("{}_{}.png", name_from(name), name_from(paint.as_str()));
                let file = free_path(&files, parent_of(path), &file, &[]);
                edit.write(file.clone(), FileBytes::from(mask));
                if let Some(paint) = body.paints.get_mut(paint) {
                    paint.mask = Some(ImageRef::new(file));
                }
            }
        }
        edit.write_content_in(&reader, path, &body)?;
        Ok(())
    }
}

/// Whether a body of the game plays sitting, without which nobody can ride.
fn somebody_sits(project: &Project) -> bool {
    let sit = PlayName::new(SIT);
    let reader = project.reader();
    let mut bodies = reader.paths_of::<BodyDef>().iter();
    bodies.any(|path| {
        let body = project.read::<BodyDef>(path);
        body.is_ok_and(|body| body.plays.0.contains_key(&sit))
    })
}

/// Joins `held` to `model`: its clips where it only moves the same joints, and all of it where it
/// hangs from one of them.
fn join(model: &mut Model, held: &SheetModel) -> Result<(), String> {
    if !held.model.shows_nothing() {
        let from = held.hangs_from.as_ref();
        let from = from.ok_or_else(|| format!("Say what {} hangs from", held.name))?;
        return model.hang(&held.model, from);
    }
    let mut known: BTreeSet<String> = model.clips().into_iter().collect();
    for clip in held.model.clips() {
        let called = free_clip(&clip, &known);
        model.adopt_clip(&held.model, &clip, &called);
        known.insert(called);
    }
    Ok(())
}

/// `clip`, or the next name after it none of `held` has.
fn free_clip(clip: &str, held: &BTreeSet<String>) -> String {
    let numbered = (2..).map(|number| format!("{clip} {number}"));
    std::iter::once(clip.to_owned())
        .chain(numbered)
        .find(|name| !held.contains(name))
        .expect("a free name")
}

fn write_model(
    edit: &mut ContentEdit,
    files: &ProjectFiles,
    path: &str,
    model: Model,
) -> Result<(), String> {
    taken_in(files, path, model)
        .map_err(|why| format!("{}: {why}", title_of_file(path)))?
        .write(edit, path);
    Ok(())
}

/// Puts `value` at the field `pointer` of `fields`.
fn put<T: serde::Serialize>(
    reader: &FolderReader,
    fields: &mut Value,
    pointer: &str,
    value: &T,
) -> Result<(), String> {
    let value = reader.to_json(value)?;
    let fields = fields.as_object_mut().ok_or("it has no fields")?;
    fields.insert(pointer.trim_start_matches('/').to_owned(), value);
    Ok(())
}

/// The model that holds the joints of the body at `path`.
fn rig_of(project: &Project, path: &str) -> Option<Model> {
    let body = project.read::<BodyDef>(path).ok()?;
    let bytes = project.files.get(body.model.rig()?.as_str())?;
    Model::read(&bytes).ok()
}

/// The words each body based on the one at `path` swaps in its names.
fn swaps_over(project: &Project, path: &str) -> Vec<BTreeMap<String, String>> {
    let reader = project.reader();
    let files = reader.scope().files_named(BodyDef::TABLE);
    let based = files.into_iter().flat_map(|files| files.based_on(path));
    let swaps = based.filter_map(|path| Some(project.read::<BodyDef>(path).ok()?.swap.clone()));
    swaps.filter(|swap| !swap.is_empty()).collect()
}

/// What `models` and `pictures` let go of at `place` can become, the likeliest first.
fn offered(
    project: &Project,
    place: &SheetPlace,
    models: &[SheetModel],
    pictures: &[(String, Vec<u8>)],
) -> Vec<Becomes> {
    let Some(first) = models.first() else {
        return match place {
            SheetPlace::Body { body, .. } if !pictures.is_empty() => {
                vec![Becomes::MasksOf(body.clone())]
            }
            _ => Vec::new(),
        };
    };
    let joints = joints_as_taken_in(&first.model);
    let mut here = Vec::new();
    let mut elsewhere = Vec::new();
    let reader = project.reader();
    let files = reader.scope().files_named(BodyDef::TABLE);
    for path in reader.paths_of::<BodyDef>() {
        let stands_alone = files.is_some_and(|files| files.base_of(path).is_none());
        let alike = || RigNames::of(project, path).is_some_and(|rig| rig.moves(&joints));
        if stands_alone && !first.model.shows_nothing() && alike() {
            elsewhere.push(Becomes::VariantOf(path.clone()));
        }
    }
    if let SheetPlace::Body { body, group } = place {
        let rig = RigNames::of(project, body);
        let on_its_joints = rig.is_some_and(|rig| joints.is_subset(&rig.nodes));
        let is_alike = elsewhere.contains(&Becomes::VariantOf(body.clone()));
        let group = group.clone().unwrap_or(PieceGroupKey::new("pieces"));
        let clips = Becomes::ClipsOf(body.clone());
        let pieces = Becomes::PiecesOf(body.clone(), group);
        let model = Becomes::ModelOf(body.clone());
        if first.model.shows_nothing() {
            return vec![clips];
        }
        let moves = !first.model.clips().is_empty();
        if is_alike && moves {
            here.push(model);
            here.push(clips);
        } else if on_its_joints {
            here.push(pieces);
            if is_alike {
                here.push(model);
            }
        } else if moves {
            elsewhere.push(clips);
        }
    }
    if first.model.shows_nothing() {
        return here;
    }
    let (variants, rest): (Vec<_>, Vec<_>) =
        (elsewhere.into_iter()).partition(|becomes| matches!(becomes, Becomes::VariantOf(_)));
    here.into_iter()
        .chain(variants)
        .chain([Becomes::NewBody])
        .chain(rest)
        .collect()
}

/// The names of the joints of a body, as the game loaded it where it did.
struct RigNames {
    nodes: BTreeSet<String>,
    /// Those its own shape hangs on, none where it shows nothing itself.
    hung: BTreeSet<String>,
}

impl RigNames {
    fn of(project: &Project, path: &str) -> Option<RigNames> {
        let body = project.read::<BodyDef>(path).ok()?;
        let file = body.model.rig()?.as_str();
        let content = project.content.as_ref()?;
        let info = content.model(file)?;
        let named = |node: usize| info.tree.nodes[node].name.clone();
        Some(RigNames {
            nodes: info.tree.joints().map(named).collect(),
            hung: info.skin_joints.iter().map(|&joint| named(joint)).collect(),
        })
    }

    /// Whether what hangs on `joints` moves as the body does: they are its own, or most of them
    /// where the body shows nothing to tell them by.
    fn moves(&self, joints: &BTreeSet<String>) -> bool {
        if self.hung.is_empty() {
            joints.is_subset(&self.nodes) && joints.len() * 2 > self.nodes.len()
        } else {
            *joints == self.hung
        }
    }
}

fn joints_as_taken_in(model: &Model) -> BTreeSet<String> {
    let mut model = model.clone();
    model.make_points_joints();
    model.joints()
}
