//! The forms every value of the game is edited in, drawn from the schema of its type: each field on
//! a row of its own with where its value comes from, and each part and list on a card.

mod cells;
mod choices;
mod counted;
mod followed;
pub(crate) mod lists;
mod numbered;
mod several;
mod stacks;
mod standing;
mod starts;
mod takers;
mod terms;
mod values;

use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::ops::BitOrAssign;
use std::sync::Arc;

use engine::core::content::{
    AssetKind, Content, ContentFile, LoadReport, SchemaMark, default_file, fields_file, locate,
    table_of,
};
use engine::core::math::Pos;
use engine::core::script::ComesTo;
use engine::core::stage::card::StagedCard;
use engine::core::units::{MeterPos, Meters};
use engine::core::work::OffFrame;
use engine::systems::area::{Area, AreaModule};
use schemars::JsonSchema;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use ui::egui::{self, Id, LayerId, Ui};
use ui::field::{self, Beside, FieldAct, FieldRoom, FieldRow, FieldShown};
use ui::fold::FoldCard;
use ui::link::{self, LinkPress};
use ui::{controls, face, form, input, menu, panel, sheet, theme};

use self::followed::FollowedRows;
use self::lists::AskedFirst;
pub(crate) use self::lists::{
    EntryAt, EntryPart, IN_LINE_GAP, OwnEntries, OwnLook, REMOVES, entry_of, sentence_in,
};
pub(crate) use self::lists::{ListEdit, NEW_ENTRY};
pub(crate) use self::numbered::{NumberedAct, NumberedRow, NumberedTable, Numbers};
pub(crate) use self::several::{SeveralEdits, SeveralThings, plain_pointer, put_at};
pub(crate) use self::stacks::{read as read_stacks, said as said_stacks};
pub(crate) use self::standing::{
    Beneath, FieldOf, LaidFields, Standing, name_in, name_of_thing, named_in, names_like, standing,
    thing_called, worded, worded_in,
};
pub(crate) use self::starts::StartsFrom;
pub(crate) use self::terms::{EntryTerms, Floated, LentValue, OfferedField, PageTerms};
pub use self::values::metres;
pub(crate) use self::values::{boxed, kept_typed};
pub(crate) use self::values::{number_box, reference_or_input, text_of};
use crate::app::Editor;
use crate::doc::ops::NodePath;
use crate::doc::{path_of, pointer_of};
use crate::does::field::ValueInHand;
use crate::does::{BoostAmount, PageScript, ScriptView};
use crate::landing::{self, ComesInSight, PageLanding, PagePlace};
use crate::picker::{self, LastUsed};
use crate::pools::MadeBeside;
use crate::project::{FileBytes, NodesSince, Project, ProjectFiles, file_pointer};
use crate::rules::ListHome;
use crate::schema::{self, SchemaKind, SchemaShapes};
use crate::shown::{self, ShownField};
use crate::thumbs;
use crate::usages::ContentUsages;
use crate::views::character::SetUpMoment;
use crate::views::vfx::PlayedBeside;

pub struct FormCx<'a> {
    pub project: &'a Project,
    pub root: &'a Value,
    pub content: Option<Content>,
    pub files: &'a ProjectFiles,
    pub usages: &'a ContentUsages,
    pub shapes: &'a SchemaShapes,
    pub state: &'a mut FormState,
    pub actions: &'a mut Vec<FormAction>,
    /// The test character the game is played as, where one is.
    pub(crate) played_as: Option<String>,
    pub row_table: Option<String>,
    pub row_key: Option<String>,
    pub autofocus: bool,
    /// Which of its files states each value of the thing the form is of, when it is a whole one.
    pub laid: Option<Arc<LaidFields>>,
    /// What several things edited as one hold, when the form is of more than one.
    pub(crate) several: Option<Arc<SeveralThings>>,
    /// What was done to them while the form was drawn.
    pub(crate) edits: SeveralEdits,
    /// What every thing of the kind starts from, when the form is of that.
    pub(crate) starts: Option<Arc<StartsFrom>>,
    /// Whether the form is a page's own.
    is_page: bool,
    pub room: FieldRoom,
    /// What the kind of the thing the form is of knows of its fields, on its page.
    pub(crate) terms: Arc<PageTerms>,
    /// Whether what is drawn stands in a cell beside others, as wide as what it holds.
    pub(crate) in_a_cell: bool,
    /// How many parts and lists the field being drawn stands within.
    within: usize,
    /// Whether what is drawn stands on a card.
    on_card: bool,
    /// Whether the fields being drawn are those of a node of a script.
    pub(crate) in_node: bool,
    /// Whether what is drawn is a condition of the sky.
    pub(crate) of_the_sky: bool,
    /// The script whose nodes are being drawn.
    pub(crate) script: Option<Arc<PageScript>>,
    /// The value being dragged over that node, where one is.
    pub(crate) in_hand: Option<ValueInHand>,
    /// What the field being drawn takes of an expression, where not its type but another value
    /// decides that.
    pub(crate) decided: Option<ComesTo>,
    /// The amount of the boost whose fields are being drawn, where they are one's.
    pub(crate) boosts: Option<BoostAmount>,
    /// Whose the list being drawn is, where it is none of the thing's own: every row follows it.
    follows: Option<String>,
    /// The place of the field being drawn, and what its page calls it.
    named: Option<(String, String)>,
    /// What the field being drawn says while it is empty.
    empty: Option<String>,
    /// What the line of an entry of a list says of it, by pointer, where a view words it itself.
    pub(crate) lines: HashMap<String, String>,
    /// The module of a scene the form is of, and where it is in the scene's file.
    placed: Option<PlacedModule>,
    /// Whether what the form is of stands in no file yet, so none can name what is made for it.
    pub(crate) unwritten: bool,
    /// The values several things the form is of hold apart, by pointer.
    pub(crate) mixed: HashSet<String>,
    report: Option<&'a LoadReport>,
    load_errors: HashMap<String, String>,
}

/// A module of a scene and where it is in the scene's file.
#[derive(Clone)]
pub(crate) struct PlacedModule {
    pub at: String,
    pub written: Arc<Value>,
}

/// The thing a form is of, to be asked what it holds once the form itself is in use.
#[derive(Clone)]
pub(crate) struct ThingOfForm {
    key: Option<String>,
    placed: Option<PlacedModule>,
}

impl ThingOfForm {
    /// What `read` makes of what the thing holds at `path` of its form, as the files have it.
    pub(crate) fn holds<R>(
        &self,
        project: &Project,
        path: &str,
        read: impl FnOnce(&Value) -> R,
    ) -> Option<R> {
        if let Some(PlacedModule { at, written }) = &self.placed
            && let Some(within) = path.strip_prefix(at.as_str())
        {
            return written.pointer(within).map(read);
        }
        let laid = project.laid_json(self.key.as_deref()?)?;
        laid.pointer(path).map(read)
    }
}

impl<'a> FormCx<'a> {
    pub(crate) fn thing(&self) -> ThingOfForm {
        ThingOfForm {
            key: self.row_key.clone(),
            placed: self.placed.clone(),
        }
    }

    /// What `read` makes of what the thing the form is of holds at `path` of it, as the files have
    /// it.
    pub(crate) fn holds<R>(&self, path: &str, read: impl FnOnce(&Value) -> R) -> Option<R> {
        self.thing().holds(self.project, path, read)
    }

    /// The module of a scene the form is of, where it is one's.
    pub(crate) fn placed(&self) -> Option<&PlacedModule> {
        self.placed.as_ref()
    }

    /// Tells that what the row's file holds at `path` was drawn in `rect`.
    pub(crate) fn drawn(&mut self, ui: &Ui, path: &str, rect: egui::Rect) {
        self.state.refusal_drawn(ui, path, rect);
        self.lands(ui, path, (rect, rect));
    }

    fn lands(&mut self, ui: &Ui, path: &str, marked_and_whole: (egui::Rect, egui::Rect)) {
        // What a node holds stands on its diagram, which brings the node in sight itself.
        if let Some(key) = self.row_key.as_ref().filter(|_| !self.in_node) {
            let landing = &mut self.state.landing;
            landing.drawn_with(ui, key, path, marked_and_whole);
        }
    }

    /// Has the part at `path` stay on the page though the thing states nothing of its own there.
    pub(crate) fn keep_on_page(&mut self, path: &str) {
        let folds = self.folds_at(path);
        self.state.brought.insert(folds);
    }

    /// Has the part at `path` no longer stand on the page of a thing that states nothing there.
    pub(crate) fn take_off_page(&mut self, path: &str) {
        let folds = self.folds_at(path);
        self.state.brought.remove(&folds);
    }

    /// Brings what was just put at `path` in sight, and marks it.
    pub(crate) fn come_to(&mut self, path: &str) {
        if let Some(key) = &self.row_key {
            self.state.landing.in_sight(PagePlace {
                file: fields_file(key),
                pointer: path.to_owned(),
            });
        }
    }

    /// Has the row just added at `row` land open.
    pub(crate) fn open_added(&mut self, row: &str) {
        let key = self.row_key.as_deref().unwrap_or_default();
        self.state.followed.open_added(key, row);
    }

    /// Has the row just added at `row` land open, with the list of the thing it waits for open at
    /// its box `waits`: a row that is of a thing is not left closed and empty.
    pub(crate) fn open_waiting(&mut self, row: &str, waits: String) {
        self.open_added(row);
        self.state.waits = self.row_key.clone().map(|thing| (thing, waits));
    }

    /// Whether the box at `path` is the one a row just added waits at, which it is told once.
    pub(crate) fn takes_wait(&mut self, path: &str) -> bool {
        let here = |(thing, waits): &(String, String)| {
            self.row_key.as_ref() == Some(thing) && waits == path
        };
        let waits = self.state.waits.as_ref().is_some_and(here);
        if waits {
            self.state.waits = None;
        }
        waits
    }

    /// Has the keyboard go to the box at `path` as it is next drawn.
    pub(crate) fn waits_at(&mut self, path: &str) {
        if let Some(row) = self.row_key.clone() {
            self.state.waits = Some((row, path.to_owned()));
        }
    }

    /// Asks for ground to walk on in `area`, the nearest to `near`, or to what lies `clear` of it,
    /// which [`FormCx::ground_found`] gives at `path` once it is known.
    pub(crate) fn seek_ground(
        &mut self,
        path: &str,
        area: Arc<Area>,
        near: Pos<Meters>,
        clear: Option<Meters>,
    ) {
        self.actions.push(FormAction::FindGround(GroundSought {
            asks: (self.row_key.clone(), path.to_owned()),
            area,
            near,
            clear,
        }));
    }

    /// The ground asked for at `path`, told once it was looked for: none of it where there is none.
    pub(crate) fn ground_found(&mut self, path: &str) -> Option<Option<Pos<Meters>>> {
        let here = |found: &mut GroundFound| found.asks.0 == self.row_key && found.asks.1 == path;
        Some(self.state.ground.take_if(here)?.at)
    }

    /// Has `link` lead `to` a page, once it is pressed.
    pub(crate) fn leads(&mut self, link: &egui::Response, to: impl FnOnce() -> FormAction) {
        if let Some(press) = link::pressed(link) {
            self.actions.push(FormAction::Follow(Box::new(to()), press));
        }
    }

    /// Has the thing no longer state the value at `path`, so what lies under it shows.
    pub(crate) fn back_to_inherited(&mut self, path: &str) {
        self.actions.push(FormAction::BackToInherited {
            pointer: path.to_owned(),
        });
    }

    /// Draws with `add` the rows of a list that is `from`'s and none of the thing's own.
    pub(crate) fn following<R>(
        &mut self,
        from: Option<String>,
        add: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let around = std::mem::replace(&mut self.follows, from);
        let made = add(self);
        self.follows = around;
        made
    }

    /// Tells the page's legend of a heading a view draws itself, at `top` of the page.
    pub(crate) fn heading(&mut self, title: &str, top: egui::Pos2) {
        heading(self, title, egui::Rect::from_min_size(top, HEADING));
    }

    /// The place within what the row's file holds at `path` that the page was opened at.
    pub(crate) fn landed_under(&self, path: &str) -> Option<String> {
        let place = self.state.landing.place()?;
        let ours = self.row_key.as_deref().map(fields_file)?;
        let within = place.pointer.strip_prefix(path)?;
        (place.file == ours).then(|| within.to_owned())
    }

    /// Brings what the pages of its kind begin with onto the page of a thing just made, as it is
    /// first drawn, and of one still being named, which has no file yet: left empty, it is gone the
    /// next time the page is opened.
    fn begin_page(&mut self) {
        let made = match &self.row_key {
            Some(key) => self.state.just_made.remove(key),
            None => true,
        };
        let begins = crate::does::begins_with(self.row_table.as_deref());
        if let Some(at) = begins.filter(|_| made && self.is_page && self.several.is_none()) {
            self.state.brought.insert(self.folds_at(at));
        }
    }

    /// Says what the next field drawn says while it is empty.
    pub(crate) fn says_while_empty(&mut self, words: Option<String>) {
        self.empty = words;
    }

    /// A context for fields edited outside any schema, such as a tool's pickers.
    pub fn schemaless(
        project: &'a Project,
        shapes: &'a SchemaShapes,
        state: &'a mut FormState,
        actions: &'a mut Vec<FormAction>,
    ) -> FormCx<'a> {
        FormCx::new(project, &Value::Null, shapes, state, actions)
    }

    pub fn new(
        project: &'a Project,
        root: &'a Value,
        shapes: &'a SchemaShapes,
        state: &'a mut FormState,
        actions: &'a mut Vec<FormAction>,
    ) -> FormCx<'a> {
        FormCx {
            project,
            root,
            content: project.content.clone(),
            files: &project.files,
            usages: &project.usages,
            shapes,
            state,
            actions,
            played_as: None,
            row_table: None,
            row_key: None,
            autofocus: false,
            laid: None,
            several: None,
            edits: SeveralEdits::default(),
            starts: None,
            is_page: false,
            room: FieldRoom::Narrow,
            terms: Arc::default(),
            in_a_cell: false,
            within: 0,
            on_card: false,
            in_node: false,
            in_hand: None,
            of_the_sky: false,
            script: None,
            decided: None,
            boosts: None,
            follows: None,
            named: None,
            empty: None,
            lines: HashMap::new(),
            placed: None,
            unwritten: false,
            mixed: HashSet::new(),
            report: project.report.as_deref(),
            load_errors: HashMap::new(),
        }
    }

    /// The row this form edits, whose load errors it then shows beside their fields.
    pub(crate) fn editing(mut self, table: &str, key: Option<&str>) -> FormCx<'a> {
        self.row_table = Some(table.to_owned());
        self.row_key = key.map(str::to_owned);
        if let Some(key) = key {
            self.state.follow(self.project, key);
        }
        self.load_errors = match (self.report, key) {
            (Some(report), Some(key)) => crate::project::errors_in(report, &fields_file(key))
                .into_iter()
                .collect(),
            _ => HashMap::new(),
        };
        self
    }

    /// Shows the load errors of `file` beside their fields instead: a part of the bundle being
    /// edited that this form edits rather than its config.
    pub(crate) fn errors_of(mut self, file: &str) -> FormCx<'a> {
        self.load_errors = self
            .report
            .map(|report| {
                crate::project::errors_in(report, file)
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
        self
    }

    /// Where a fresh value of this form is written.
    pub fn nearby(&self) -> schema::Nearby<'_> {
        schema::Nearby {
            files: self.files,
            from: self.row_key.as_deref(),
            loaded: self.content.as_ref(),
        }
    }

    /// Where a new row of this form is written. Which things it is of, only its maker knows: a file
    /// waits for them, and what stands in a scene can't, being whole or not there at all.
    pub(crate) fn nearby_new_row(&self) -> schema::Nearby<'_> {
        if self.is_page {
            self.nearby().leaving_choices()
        } else {
            self.nearby()
        }
    }

    /// Draws the form as the page of the thing at `path`, `width` wide: where each value comes from,
    /// and what it is for, beside and under each box while there is room.
    pub(crate) fn page_of(mut self, path: &str, width: f32) -> FormCx<'a> {
        self.laid = self.state.laid(self.project, path);
        self.starts = self.state.starts(self.project, path);
        self.is_page = true;
        self.room = room_for(width);
        self
    }

    /// Draws the form as the page of `several` things of one kind, `width` wide.
    pub(crate) fn page_of_several(mut self, several: Arc<SeveralThings>, width: f32) -> FormCx<'a> {
        let key = several.paths().collect::<Vec<_>>().join("\n");
        let revision = Some(self.project.files.revision());
        (self.state).follow_rows((&key, ""), revision, || Some(several.shown()));
        self.several = Some(several);
        self.is_page = true;
        self.room = room_for(width);
        self
    }

    /// Has the form be of what stands in no file yet.
    pub(crate) fn unwritten(mut self) -> Self {
        self.unwritten = true;
        self
    }

    /// Has the form be that of `module`, which stands in a scene, or will, at `path` of the form.
    pub(crate) fn places(&mut self, module: &AreaModule, path: &str) {
        let written = self.project.reader().to_json(module).ok();
        let key = self.row_key.as_deref().unwrap_or_default();
        let revision = (!self.unwritten).then(|| self.project.files.revision());
        (self.state).follow_rows((key, path), revision, || written.as_ref());
        self.placed = written.map(|written| PlacedModule {
            at: path.to_owned(),
            written: Arc::new(written),
        });
    }

    /// Whether a probe is told of what the form draws: a page, or the panel of what stands in a
    /// scene.
    pub(crate) fn is_told(&self, ui: &Ui) -> bool {
        (self.is_page || self.placed.is_some()) && shown::probed(ui.ctx())
    }

    /// What the field being drawn says while it is empty, taken by the control that says it.
    pub(crate) fn said_while_empty(&mut self) -> Option<String> {
        self.empty.take()
    }

    /// The same, for a control that opens a list to choose from.
    pub(crate) fn chosen_words(&mut self) -> String {
        self.said_while_empty()
            .filter(|words| !words.is_empty())
            .unwrap_or_else(|| field::CHOOSE.to_owned())
    }

    /// What the value at `path` is called where its control is told by name.
    pub(crate) fn name_at(&self, path: &str) -> String {
        match &self.named {
            Some((at, name)) if at == path => name.clone(),
            _ => values::name_at(path),
        }
    }

    /// Forgets what was typed at `path` and why it couldn't be, as a box that closes on it does.
    pub(crate) fn forget(&mut self, path: &str) {
        self.state.let_go(path);
    }

    /// Whether what the keys take away or copy is the row at `index` of `list`, though nothing has
    /// the keyboard: on the page of a thing, where they would else be about the thing.
    pub(crate) fn row_answers(&self, ui: &Ui, list: Id, index: usize, head: Option<Id>) -> bool {
        self.is_page && ui::list_row::answers(ui, list, index, head)
    }

    /// Whether the card of the entry at `path` is open: one stays folded until it is opened.
    pub(crate) fn entry_open(&self, path: &str) -> bool {
        self.state.unfolded.contains(&self.folds_at(path))
    }

    /// Folds the card at `path`, which is `open`, or opens it where it isn't.
    pub(crate) fn turn_card(&mut self, path: &str, open: bool) {
        let folds = self.folds_at(path);
        self.state.turn(&folds, open);
    }

    /// Whether the game as it last loaded waits for a value at `path` of the row: one that a rule
    /// across files asks of it, as a skill's steps ask for its power.
    pub(crate) fn waited_for(&self, path: &str) -> bool {
        let Some(file) = self.row_key.as_deref().map(fields_file) else {
            return false;
        };
        let mut gaps = self.project.gaps.iter();
        gaps.any(|gap| gap.file == file && gap.at.pointer() == path)
    }

    /// What is wrong with the value at `path` or with one under it, whatever stands under a part
    /// `apart` knows left to what draws that.
    pub(crate) fn wrong_under(&self, path: &str, apart: impl Fn(&str) -> bool) -> Option<String> {
        let under = |at: &str| match at.strip_prefix(path) {
            Some("") => true,
            Some(rest) => rest
                .strip_prefix('/')
                .is_some_and(|rest| !apart(rest.split('/').next().unwrap_or_default())),
            None => false,
        };
        let wrong = self.state.errors.iter().chain(&self.load_errors);
        wrong
            .filter(|(at, _)| under(at))
            .min_by_key(|(at, _)| at.len())
            .map(|(_, wrong)| wrong.clone())
    }

    /// What is wrong with the value at `path`.
    pub(crate) fn wrong_at(&self, path: &str) -> Option<&str> {
        let wrong = self.state.errors.get(path);
        wrong
            .or_else(|| self.load_errors.get(path))
            .map(String::as_str)
    }

    /// Whether what is at `path` is a field of the thing itself.
    fn is_at_top(&self, path: &str) -> bool {
        path.matches('/').count() == 1
    }

    pub(crate) fn folds_at(&self, path: &str) -> String {
        format!("{}{path}", self.row_key.as_deref().unwrap_or_default())
    }

    /// Whether the part at `path` was brought onto the page though the thing states nothing of
    /// its own there.
    pub(crate) fn is_brought(&self, path: &str) -> bool {
        self.state.brought.contains(&self.folds_at(path))
    }
}

pub(crate) fn room_for(width: f32) -> FieldRoom {
    if width >= PAGE_ROOM {
        FieldRoom::Page
    } else {
        FieldRoom::Narrow
    }
}

#[derive(Default)]
pub struct FormState {
    /// Why the value at each pointer can't be.
    pub errors: HashMap<String, String>,
    /// The reasons brought in sight where they are told, by the pointer each is told at.
    told: HashMap<String, (String, ComesInSight)>,
    /// What was typed at each of them, which its box goes on showing.
    typed: HashMap<String, RefusedText>,
    /// The revision of the files at which the game took back the change refused at each pointer:
    /// taking it back is no act on what stands there.
    taken_back: HashMap<String, u64>,
    /// What was refused at each pointer and stands there no longer, which its box may still hold as
    /// it has the keyboard.
    gone: HashMap<String, String>,
    /// The box last confirmed, which keeps the keyboard when what it holds is refused.
    confirmed: Option<String>,
    /// What a box was left with as the change in hand was typed, by the pointer the box is at.
    committed: Option<CommittedText>,
    pub folded: HashSet<String>,
    pub unfolded: HashSet<String>,
    followed: FollowedRows,
    pub status: Vec<String>,
    /// The files the change a form of the settings makes brings into the game.
    pub(crate) brings: Vec<(String, FileBytes)>,
    pub thumbnails: thumbs::Thumbnails,
    /// The cards the previews painted this pass, each with the layer it belongs on: a preview
    /// has no world to put its card on the game's card stage in, so they wait here for the pass
    /// to be drawn.
    pub staged: Vec<(StagedCard, LayerId)>,
    pub renders: thumbs::Renders,
    /// The effect played beside the box that picks it.
    pub(crate) played: PlayedBeside,
    /// The headings and cards of the page drawn last, in their order.
    pub headings: Vec<PageHeading>,
    /// The place the page in front was opened at, which its forms bring in sight and mark.
    pub landing: PageLanding,
    /// The ground last looked for, until the form that asked takes it.
    ground: Option<GroundFound>,
    /// The area a place is to lead to, once ground for it there is found.
    pub(crate) leads_to: Option<Value>,
    /// The moment a test character is to be set up for, once the ground it starts at is found.
    pub(crate) sets_up_for: Option<SetUpMoment>,
    added: Option<takers::AddedRow>,
    /// Whether the change being made adds a row that itself says what it lacks.
    pub(crate) adds_unfinished: bool,
    /// The box a row just added waits at for the thing it is of, by its thing and its place: the
    /// list of that box opens when it is next drawn.
    waits: Option<(String, String)>,
    /// The box of the count of a thing just picked, which is typed in next.
    counts_next: Option<String>,
    /// The adder the change in hand was made at: the pointer it changed, and that of the object
    /// or the list the adder adds to.
    adding: Option<(String, String)>,
    /// Why what an adder was last asked for couldn't be added, by the pointer of the object or
    /// the list it was to be added to: told beside the adder there.
    add_refused: Option<AddRefused>,
    /// The step the form last made: where it is told why, should the game take the step back.
    made_last: Option<MadeLast>,
    /// The fields brought onto the page in front though the thing states none of its own yet.
    brought: HashSet<String>,
    /// The diagrams of the scripts shown, each by the thing and the place of its script.
    pub(crate) scripts: HashMap<String, ScriptView>,
    /// The things made whose pages haven't been drawn yet.
    just_made: HashSet<String>,
    /// Whether the page in front is asked to open what its thing can be based on.
    pub(crate) base_asked: bool,
    /// The things used last in each kind's picker, the latest first.
    pub(crate) last_used: LastUsed,
    /// Who the formulas of the skills shown were worked out for.
    pub(crate) at_ranks: crate::does::RankUsers,
    /// How many copies there are of the saved group whose copy was shown last.
    pub(crate) copies: MadeBeside<(u64, String), (String, String)>,
    /// What those who give the statuses shown do by them.
    pub(crate) given: crate::does::StatusGivers,
    laid: Option<OfFiles<String, Option<Arc<LaidFields>>>>,
    starts: Option<OfFiles<String, Option<Arc<StartsFrom>>>>,
    several: Option<OfFiles<Vec<String>, Option<Arc<SeveralThings>>>>,
    script: Option<OfFiles<(String, String, u64), Arc<PageScript>>>,
    terms: Option<OfFiles<(String, u64), Arc<PageTerms>>>,
}

/// Ground a form asks for to put a place on, looked for beside the frames.
pub struct GroundSought {
    /// Where the form asks: the thing it is of, and the place within it.
    asks: GroundAsk,
    area: Arc<Area>,
    near: Pos<Meters>,
    /// How far from there it is at the least, where not on the very spot.
    clear: Option<Meters>,
}

type GroundAsk = (Option<String>, String);

struct GroundFound {
    asks: GroundAsk,
    at: Option<Pos<Meters>>,
}

impl GroundSought {
    fn find(&self, off: &OffFrame) -> Option<Pos<Meters>> {
        let walk = self.area.whole(off).walk();
        let Some(clear) = self.clear else {
            return walk.nearest(self.near);
        };
        walk.nearest_where(self.near, self.area.bodies.spacing(), |at| {
            at.distance(self.near) >= clear
        })
    }
}

impl Editor {
    /// Looks for the ground a form asks for while the editor waits, for the form to take as it is
    /// next drawn.
    pub(crate) fn find_ground(&mut self, sought: GroundSought) {
        self.run_busy(
            "Finding ground to stand on",
            move |_, off| GroundFound {
                at: sought.find(off),
                asks: sought.asks,
            },
            |editor, found| editor.form.ground = Some(found),
        );
    }
}

/// What was typed in a box and refused, which belongs to the value it was typed over: it moves
/// with it, and goes once another stands there or none does.
struct RefusedText {
    text: String,
    /// That value as the box shows it: none until the box is drawn with it.
    over: Option<String>,
}

/// What a box was left with.
pub(crate) struct CommittedText {
    at: String,
    text: String,
    /// The value it was typed over, as the box shows it.
    over: String,
}

/// A step made in a form, which the game has yet to load with.
pub(crate) struct MadeLast {
    pub label: String,
    /// The pointer of what it changed.
    pub changed: String,
    /// What was typed for it, where it was typed in a box.
    pub typed: Option<String>,
    /// The pointer of the object or the list it added to, for one made at an adder.
    pub adder: Option<String>,
}

/// What was worked out of the thing or the things `of` while the files stood as at `revision`.
struct OfFiles<Of, Made> {
    revision: u64,
    of: Of,
    made: Made,
}

impl<Of: PartialEq, Made: Clone> OfFiles<Of, Made> {
    /// What `kept` has for `of` as the files stand, or what `make` makes, kept from here on.
    fn at(kept: &mut Option<Self>, revision: u64, of: Of, make: impl FnOnce(&Of) -> Made) -> Made {
        if let Some(kept) = kept
            && kept.revision == revision
            && kept.of == of
        {
            return kept.made.clone();
        }
        let made = make(&of);
        *kept = Some(OfFiles {
            revision,
            of,
            made: made.clone(),
        });
        made
    }
}

/// A heading or a card of a page, where its legend leads.
#[derive(Clone, Debug)]
pub struct PageHeading {
    pub title: String,
    pub rect: egui::Rect,
}

/// An add that was refused, told beside its adder.
struct AddRefused {
    label: String,
    /// The pointer of the object or the list it was to be added to.
    adder: String,
    reason: String,
    sight: ComesInSight,
}

impl FormState {
    /// Forgets every value that couldn't be, as a page left behind does.
    pub fn drop_refused(&mut self) {
        self.errors.clear();
        self.told.clear();
        self.typed.clear();
        self.taken_back.clear();
        self.gone.clear();
        self.added = None;
        self.add_refused = None;
        self.made_last = None;
        self.brought.clear();
        self.scripts.values_mut().for_each(ScriptView::leave);
    }

    /// Has the page of the thing just made at `path` begin with what its kind's pages do.
    pub(crate) fn begins(&mut self, path: &str) {
        self.just_made.insert(path.to_owned());
    }

    /// Forgets what was wrong with the form as a whole, once an edit went through: a box that holds
    /// what can't be goes on holding it.
    pub fn went_through(&mut self) {
        let typed = &self.typed;
        self.errors.retain(|pointer, _| typed.contains_key(pointer));
        self.told.retain(|pointer, _| typed.contains_key(pointer));
        self.add_refused = None;
        self.made_last = None;
    }

    /// Keeps that the change in hand, at `changed`, is made at the adder of the object or the
    /// list at `adder`.
    pub(crate) fn adding_at(&mut self, changed: &str, adder: &str) {
        self.adding = Some((changed.to_owned(), adder.to_owned()));
    }

    /// Forgets what a box was left with in the pass before: it was of the change made then.
    pub(crate) fn begin_pass(&mut self) {
        self.committed = None;
    }

    /// What was typed for the change at `changed`, where it was typed in a box; no change is in
    /// hand after.
    pub(crate) fn take_typed(&mut self, changed: &str) -> Option<String> {
        let typed = self.committed.take()?;
        (typed.at == changed).then_some(typed.text)
    }

    /// The object or the list whose adder the change at `changed` was made at, where it was made
    /// at one; no change is in hand after.
    pub(crate) fn take_adder(&mut self, changed: &str) -> Option<String> {
        let (at, adder) = self.adding.take()?;
        (at == changed).then_some(adder)
    }

    /// Keeps why nothing could be added to the object or the list at `pointer`, for its adder to
    /// tell and nothing else there.
    pub(crate) fn refuse_add(&mut self, label: String, pointer: &str, reason: String) {
        self.errors.remove(pointer);
        self.add_refused = Some(AddRefused {
            label,
            adder: pointer.to_owned(),
            reason,
            sight: ComesInSight::default(),
        });
    }

    /// What the line is to say of an add that was refused while the page draws no adder to say it
    /// beside, once the page is drawn.
    pub(crate) fn refused_undrawn(&mut self) -> Option<String> {
        let undrawn = |refused: &mut AddRefused| !refused.sight.was_drawn();
        let refused = self.add_refused.take_if(undrawn)?;
        Some(format!("{}: refused · {}", refused.label, refused.reason))
    }

    /// Has what is kept of the page of the thing at `key` by where it stands go with it, as the
    /// files have the thing now.
    pub(crate) fn follow(&mut self, project: &Project, key: &str) {
        let revision = project.files.revision();
        self.follow_rows((key, ""), Some(revision), || project.laid_json(key));
    }

    /// The same of what stands at `at` of the page of `key`, which is `now` as the files at
    /// `revision` have it, or stands in none yet.
    fn follow_rows<Held: Borrow<Value>>(
        &mut self,
        (key, at): (&str, &str),
        revision: Option<u64>,
        now: impl FnOnce() -> Option<Held>,
    ) {
        let page = format!("{key}{at}");
        let Some(change) = self.followed.follow(&page, revision, now) else {
            return;
        };
        for places in [&mut self.folded, &mut self.unfolded] {
            *places = std::mem::take(places)
                .into_iter()
                .filter_map(|place| within(&page, place, |place| change.place_now(place)))
                .collect();
        }
        for added in &change.opened {
            self.unfolded.insert(format!("{page}{added}"));
        }
        let taken_back = std::mem::take(&mut self.taken_back);
        self.move_refused(|place| {
            if revision.is_some() && taken_back.get(&place).copied() == revision {
                return Some(place);
            }
            within(at, place, |place| change.sure_place_now(place))
        });
        self.taken_back = taken_back;
    }

    /// Has what was refused of the nodes of the scene of `bundle`, whose page is in front, go with
    /// them where `since` says they went.
    pub(crate) fn follow_nodes(&mut self, bundle: &str, since: &NodesSince) {
        let within = file_pointer(bundle, "");
        self.move_refused(|place| {
            let Some(at) = place.strip_prefix(&within) else {
                return Some(place);
            };
            let Some((node, field)) = node_and_field(at) else {
                return Some(place);
            };
            let node = pointer_of(&since.follow(&node)?);
            Some(format!("{within}{node}{field}"))
        });
        self.followed.forget(bundle);
    }

    /// Has each value that couldn't be, with why and what was typed for it, stand where `stands`
    /// says that what stood there does now, and forgets those it says are gone.
    fn move_refused(&mut self, stands: impl Fn(String) -> Option<String>) {
        fn moved<Kept>(
            kept: &mut HashMap<String, Kept>,
            stands: impl Fn(String) -> Option<String>,
        ) {
            *kept = std::mem::take(kept)
                .into_iter()
                .filter_map(|(place, kept)| Some((stands(place)?, kept)))
                .collect();
        }
        moved(&mut self.errors, &stands);
        moved(&mut self.told, &stands);
        for (place, typed) in std::mem::take(&mut self.typed) {
            let now = stands(place.clone());
            if now.as_ref() != Some(&place) {
                self.gone.insert(place, typed.text.clone());
            }
            if let Some(now) = now {
                self.typed.insert(now, typed);
            }
        }
    }

    /// Keeps the step `made` as the last one made in the form.
    pub(crate) fn made(&mut self, made: MadeLast) {
        self.made_last = Some(made);
    }

    /// Tells `reason`, why the game took back the step called `label`, which left the files at
    /// `revision`, where the page in front made it: whether an adder made it, which then says all
    /// there is to say.
    pub(crate) fn refuse_made(&mut self, label: &str, reason: &str, revision: u64) -> bool {
        let Some(made) = self.made_last.take().filter(|made| made.label == label) else {
            return false;
        };
        self.took_back(&made.changed, revision);
        if let Some(typed) = made.typed {
            self.refuse(&made.changed, typed, reason.to_owned());
            return true;
        }
        let Some(adder) = made.adder else {
            self.refuse_pick(&made.changed, reason);
            return false;
        };
        self.refuse_add(made.label, &adder, reason.to_owned());
        true
    }

    /// Tells at `pointer`, which was changed by no typing and at no adder, why it couldn't be, but
    /// where the reason is told within it already.
    pub(crate) fn refuse_pick(&mut self, pointer: &str, reason: &str) {
        let within = |at: &String| {
            at.strip_prefix(pointer)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        if !self.errors.keys().any(within) {
            self.errors.insert(pointer.to_owned(), reason.to_owned());
        }
        self.told.retain(|at, _| !within(at));
    }

    /// Tells that the value at `path` was drawn in `rect`, which comes in sight where a reason why
    /// it can't be is new there.
    fn refusal_drawn(&mut self, ui: &Ui, path: &str, rect: egui::Rect) {
        let Some(reason) = self.errors.get(path) else {
            self.told.remove(path);
            return;
        };
        if self.told.get(path).is_none_or(|(told, _)| told != reason) {
            let new = (reason.clone(), ComesInSight::default());
            self.told.insert(path.to_owned(), new);
        }
        if let Some((_, sight)) = self.told.get_mut(path) {
            sight.drawn(ui, rect);
        }
    }

    /// Keeps `text` in the box at `path`, which can't be for `reason`.
    pub fn refuse(&mut self, path: &str, text: String, reason: String) {
        let typed = self.committed.as_ref().filter(|typed| typed.at == path);
        let over = typed.map(|typed| typed.over.clone());
        self.typed
            .insert(path.to_owned(), RefusedText { text, over });
        self.errors.insert(path.to_owned(), reason);
        self.told.remove(path);
        self.gone.remove(path);
    }

    /// Notes that the game took back what was done at `pointer`, which left the files at
    /// `revision`.
    pub(crate) fn took_back(&mut self, pointer: &str, revision: u64) {
        self.taken_back.insert(pointer.to_owned(), revision);
    }

    /// The text refused at `path` that is there no longer, as the box there, which is to show
    /// `held`, is told once.
    fn gone_from(&mut self, path: &str, held: &str) -> Option<String> {
        if let Some(refused) = self.typed.get_mut(path)
            && refused.over.get_or_insert_with(|| held.to_owned()) != held
        {
            self.let_go(path);
        }
        self.gone.remove(path)
    }

    /// Forgets what was refused at `path`, where something else is put.
    fn let_go(&mut self, path: &str) {
        if let Some(refused) = self.typed.remove(path) {
            self.gone.insert(path.to_owned(), refused.text);
        }
        self.accept(path);
    }

    pub(crate) fn accept(&mut self, path: &str) {
        self.typed.remove(path);
        self.errors.remove(path);
        self.taken_back.remove(path);
    }

    /// Which of its files states each value of the thing at `path`, worked out once for the files
    /// as they stand.
    pub(crate) fn laid(&mut self, project: &Project, path: &str) -> Option<Arc<LaidFields>> {
        let revision = project.files.revision();
        OfFiles::at(&mut self.laid, revision, path.to_owned(), |path| {
            LaidFields::of(project, path).map(Arc::new)
        })
    }

    /// What things start from the default file at `path`, where it is one, worked out as `laid` is.
    pub(crate) fn starts(&mut self, project: &Project, path: &str) -> Option<Arc<StartsFrom>> {
        let revision = project.files.revision();
        OfFiles::at(&mut self.starts, revision, path.to_owned(), |path| {
            StartsFrom::of(project, path).map(Arc::new)
        })
    }

    /// What the page of the thing at `path` knows of its fields, worked out as `laid` is and again
    /// once the game has loaded.
    pub(crate) fn terms(
        &mut self,
        project: &Project,
        path: &str,
        make: impl FnOnce(&Project) -> PageTerms,
    ) -> Arc<PageTerms> {
        let of = (path.to_owned(), project.generation);
        let revision = project.files.revision();
        OfFiles::at(&mut self.terms, revision, of, |_| Arc::new(make(project)))
    }

    /// The script of the thing at a place of the page of `key`, `of` being the two, worked out as
    /// `laid` is and again once the game has loaded.
    pub(crate) fn script(
        &mut self,
        project: &Project,
        (key, path): (&str, &str),
        make: impl FnOnce(&Project) -> PageScript,
    ) -> Arc<PageScript> {
        let of = (key.to_owned(), path.to_owned(), project.generation);
        let revision = project.files.revision();
        OfFiles::at(&mut self.script, revision, of, |_| Arc::new(make(project)))
    }

    /// What the things at `paths` hold together, worked out as `laid` is.
    pub(crate) fn several(
        &mut self,
        project: &Project,
        root: &Value,
        paths: &[String],
    ) -> Option<Arc<SeveralThings>> {
        let revision = project.files.revision();
        OfFiles::at(&mut self.several, revision, paths.to_vec(), |paths| {
            SeveralThings::of(project, root, paths).map(Arc::new)
        })
    }

    pub(crate) fn turn(&mut self, folds: &str, open: bool) {
        if open {
            self.unfolded.remove(folds);
            self.folded.insert(folds.to_owned());
        } else {
            self.folded.remove(folds);
            self.unfolded.insert(folds.to_owned());
        }
    }
}

/// What was kept at `place`, by where what stood within `root` stands `now`: none where that is
/// gone.
fn within(root: &str, place: String, now: impl FnOnce(&str) -> Option<String>) -> Option<String> {
    match place.strip_prefix(root).filter(|at| at.starts_with('/')) {
        Some(at) => Some(format!("{root}{}", now(at)?)),
        None => Some(place),
    }
}

/// The node of a scene that `at` leads into, and the place in it: none for a place in no node.
pub(crate) fn node_and_field(at: &str) -> Option<(NodePath, &str)> {
    let ends = at.match_indices('/').map(|(end, _)| end).skip(1);
    let nodes = ends.chain([at.len()]);
    nodes
        .filter_map(|end| Some((path_of(&at[..end])?, &at[end..])))
        .last()
}

pub enum FormAction {
    /// Does the other, which opens a page, as the link to it was pressed.
    Follow(Box<FormAction>, LinkPress),
    OpenRow {
        table: String,
        key: String,
    },
    /// Opens the page of a thing at a place in its file.
    OpenPlace(PagePlace),
    /// Has the place at `path` picked on the ground, that of the area it names in front meanwhile.
    PickPlace {
        path: String,
        area: Option<String>,
    },
    /// Has the ground a place is to stand on looked for: the form draws the place at that path anew
    /// once it is.
    FindGround(GroundSought),
    /// Plays the sound at this path as the game plays it.
    Hear(String),
    /// Makes a thing of `table` called `name` and names it at `path`: in the list `home`, for a row
    /// of one of the lists a designer makes.
    NewRow {
        table: String,
        path: String,
        name: String,
        home: Option<ListHome>,
    },
    /// Makes an empty set of letters, called `name` where one was typed, names it at `path` and
    /// opens its page.
    NewLetters {
        path: String,
        name: String,
    },
    /// Opens the page of the set of letters in this folder.
    OpenLetters(String),
    /// Brings a file of `kind` from outside into the game and names it at `path`.
    TakeFile {
        kind: AssetKind,
        path: String,
    },
    /// Makes a thing of the kind of the one the form is of, called `name`, and bases that on it.
    NewBase {
        name: String,
    },
    /// Opens the table of the things of `table` whose value at `pointer`, or whose name
    /// where that is none, is any of `values`.
    OpenThoseWith {
        table: &'static str,
        pointer: Option<&'static str>,
        values: Vec<String>,
    },
    /// Makes a routine a creature fights by, and has the creature share it in place of the
    /// routines at `out` of its list at `list`, with `uses` after it.
    NewWayToFight {
        list: String,
        out: Vec<usize>,
        uses: Option<String>,
    },
    /// Has the thing's file no longer state the value at `pointer`, so what lies under shows.
    BackToInherited {
        pointer: String,
    },
    /// Has whoever plays the effect set what it holds at `pointer`, which stays what it is where
    /// they don't.
    LetChoose {
        pointer: String,
    },
    /// Renames a value the effect or the shader lets others set, wherever it is set or taken.
    RenameValue {
        from: String,
        to: String,
    },
    /// Takes off a value the effect lets others set: what took it keeps what it is as its own.
    RemoveValue(String),
    /// Has the default file the form is of state at `pointer` what the starter's states there.
    TakeStarters {
        pointer: String,
    },
}

#[derive(Default)]
pub struct FormChange(pub Option<String>);

impl FormChange {
    pub fn at(path: &str) -> FormChange {
        FormChange(Some(path.to_owned()))
    }

    pub fn is_some(&self) -> bool {
        self.0.is_some()
    }

    /// The history step the change makes to the thing called `name`: the field it changed, by
    /// name, and an entry of a list by its place counted from one ("layers #2 › duration").
    pub fn label(&self, name: &str) -> Option<String> {
        let mut field = String::new();
        for segment in self.0.as_deref()?.split('/').filter(|s| !s.is_empty()) {
            match segment.parse::<usize>() {
                Ok(index) => field.push_str(&format!(" #{}", index + 1)),
                Err(_) => {
                    let called = schema::title(several::without_shape(segment)).to_lowercase();
                    let after = if field.is_empty() { "" } else { " › " };
                    field.push_str(&format!("{after}{called}"));
                }
            }
        }
        Some(match field.as_str() {
            "" => format!("Edit {name}"),
            field => format!("Edit {field} of {name}"),
        })
    }
}

impl BitOrAssign for FormChange {
    fn bitor_assign(&mut self, other: FormChange) {
        if self.0.is_none() {
            self.0 = other.0;
        }
    }
}

/// The control of `value`, of the type `schema` describes, without its label.
pub fn value(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    values::plain(ui, cx, schema, value, path)
}

pub fn object(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    object_without(ui, cx, schema, value, path, &[])
}

/// The fields of `value`, the object `schema` describes, without those `hidden`: a row for each
/// plain one, a card for each part and list it has, and at the end what it could have besides.
pub(crate) fn object_without(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
    hidden: &[&str],
) -> FormChange {
    let mut changed = FormChange::default();
    let absent = fields(ui, cx, schema, value, path, hidden, &mut changed);
    changed |= offer_parts(ui, cx, &absent, value, path);
    changed
}

/// What adds one of the parts `absent` to `value`, which stands at `path`, by its name: nothing
/// where it lacks none.
pub(crate) fn offer_parts(
    ui: &mut Ui,
    cx: &mut FormCx,
    absent: &[AbsentPart],
    value: &mut Value,
    path: &str,
) -> FormChange {
    if absent.is_empty() {
        return FormChange::default();
    }
    let mut picked = None;
    let button = ui::list_row::adder(ui, true, "Add");
    add_refused(ui, cx, &button, path);
    egui::Popup::from_toggle_button_response(&button)
        .id(ui.id().with(path).with("add"))
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .width(ADDS_WIDTH)
        .show(|ui| picked = adds(ui, absent));
    add_part(ui, cx, &button, absent, picked, value)
}

/// The fields of `value`, what a node of a script says, as `object_without` draws them.
pub(crate) fn node_fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
    hidden: &[&str],
) -> FormChange {
    let schema = schema::non_null(cx.root, schema);
    if !matches!(schema::kind(cx.root, schema), SchemaKind::Object) {
        return node_value(ui, cx, schema, value, path);
    }
    within_node(cx, |cx| object_without(ui, cx, schema, value, path, hidden))
}

/// The control of `value`, one a node of a script holds, without its label.
pub(crate) fn node_value(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
) -> FormChange {
    within_node(cx, |cx| {
        let changed = self::value(ui, cx, schema, value, path);
        error_line(ui, cx, path);
        changed
    })
}

fn within_node<R>(cx: &mut FormCx, add: impl FnOnce(&mut FormCx) -> R) -> R {
    let around = std::mem::replace(&mut cx.in_node, true);
    cx.within += 1;
    let made = add(cx);
    cx.within -= 1;
    cx.in_node = around;
    made
}

/// How `value`, of the shape `schema`, reads in a few words.
pub(crate) fn said_in(project: &Project, root: &Value, schema: &Value, value: &Value) -> String {
    worded_in(project, root, schema, value)
        .unwrap_or_else(|| lists::sentence_in(project, root, schema, value))
}

/// A part a thing hasn't, which it could have.
pub(crate) struct AbsentPart {
    name: String,
    /// What the part is called.
    pub title: String,
    fresh: Value,
    /// Every word it may be, where it is one of a few.
    others: Vec<Value>,
    /// Whether it is there and empty until it is given its first entry.
    begins_empty: bool,
    /// What else the thing is given with it.
    with: Vec<(&'static str, Value)>,
    path: String,
    /// What its first entry is asked for before the part lands, where it is a list that asks.
    asks: Option<AskedFirst>,
    /// The box of its first entry that waits for the thing the entry is of, where one does.
    waits: Option<String>,
}

impl AbsentPart {
    /// The part called `title` at `path`, which the page shows empty until it is given something.
    fn brought(title: &str, path: String) -> AbsentPart {
        AbsentPart {
            name: path.rsplit('/').next().unwrap_or_default().to_owned(),
            title: title.to_owned(),
            fresh: Value::Null,
            others: Vec::new(),
            begins_empty: true,
            with: Vec::new(),
            path,
            asks: None,
            waits: None,
        }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// What it may begin as, the likeliest first.
    pub(crate) fn starts(&self) -> Vec<Value> {
        let others = self.others.iter().filter(|other| **other != self.fresh);
        std::iter::once(&self.fresh)
            .chain(others)
            .cloned()
            .collect()
    }

    pub(crate) fn begin_as(&mut self, start: Value) {
        self.fresh = start;
    }
}

/// The rows and cards of `value` as `object_without` draws them: what it could have besides.
pub(crate) fn fields(
    ui: &mut Ui,
    cx: &mut FormCx,
    schema: &Value,
    value: &mut Value,
    path: &str,
    hidden: &[&str],
    changed: &mut FormChange,
) -> Vec<AbsentPart> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    let required = schema::required(schema);
    let tag = schema::tag_of(schema).map(|(tag, _)| tag);
    let does = if cx.in_node {
        Vec::new()
    } else {
        crate::does::fields_shown(cx, schema, value, path)
    };
    let mut listed: Vec<(FieldOf, Holding)> = schema::properties(schema)
        .into_iter()
        .filter(|(name, field)| {
            tag.as_ref() != Some(*name)
                && !hidden.contains(&name.as_str())
                && !does.contains(&name.as_str())
                && !SchemaMark::Identity.is_on(field)
                && !SchemaMark::Wire.is_on(field)
                && !cx.terms.apart.contains(&format!("{path}/{name}"))
                && !cx
                    .boosts
                    .as_ref()
                    .is_some_and(|boost| boost.tells(&format!("{path}/{name}")))
        })
        .map(|(name, schema)| {
            let field = FieldOf {
                name,
                schema,
                required: required.contains(&name.as_str()),
            };
            let counts = cx.in_node && schema::all_counted_of(cx.root, schema).is_some();
            let holding = if counts {
                Holding::Row
            } else {
                Holding::of(cx.root, schema)
            };
            (field, holding)
        })
        .collect();
    let mut counts = HashMap::new();
    if cx.in_node {
        let named: Vec<FieldOf> = listed.iter().map(|(field, _)| *field).collect();
        for pair in named.windows(2) {
            if schema::counts(cx.root, pair[1].schema, pair[0].schema) {
                counts.insert(pair[0].name, pair[1]);
            }
        }
        listed.retain(|(field, _)| !counts.values().any(|count| count.name == field.name));
    }
    let terms = if path.is_empty() {
        cx.terms.clone()
    } else {
        Arc::default()
    };
    if path.is_empty() {
        cx.begin_page();
        listed.retain(|(field, _)| !terms.hidden.contains(field.name));
        listed.sort_by_key(|(field, _)| (terms.place(field.name), !field.essential(cx.root)));
    }
    let is_row = |field: &FieldOf, holding: &Holding| {
        terms.first.contains(&field.name) || matches!(holding, Holding::Row | Holding::Choice)
    };
    let whole = cx.terms.whole;
    let mut absent = Vec::new();
    for rows in [true, false] {
        for (field, holding) in &listed {
            if is_row(field, holding) != rows {
                continue;
            }
            let at = format!("{path}/{}", locate::escape(field.name));
            let held = value.get(field.name);
            let stands = terms.standing(cx, *field, standing(cx, *field, held, &at));
            let stands = match (stands, cx.terms.barred_within.get(&at)) {
                (Standing::TakenOff { .. }, Some(why)) => Standing::Barred { why: why.clone() },
                (stands, _) => stands,
            };
            let tucked = terms.tucked.contains(&field.name)
                && matches!(stands, Standing::Inherited { .. })
                && !cx.laid.as_ref().is_some_and(|laid| laid.is_of_base(&at))
                && !cx.state.brought.contains(&cx.folds_at(&at));
            let waited_for = cx.in_node
                && field.required
                && *holding == Holding::List
                && SchemaMark::Lacked.is_on(field.schema);
            let stands_empty = waited_for
                || cx.state.brought.contains(&cx.folds_at(&at))
                || terms.stand.contains(&field.name);
            if tucked || !whole && !stands_empty && holding.waits(cx.root, *field, held, &stands) {
                let barred =
                    terms.barred.contains(field.name) || cx.terms.barred_within.contains_key(&at);
                if !barred {
                    absent.push(absent_part(cx, *field, *holding, at, &terms));
                }
                continue;
            }
            let object = value.as_object_mut().expect("made an object above");
            if let Some(draws) = terms.draws(field.name) {
                let top = ui.cursor().min;
                *changed |= draws(ui, cx, object);
                let rect = egui::Rect::from_min_size(top, HEADING);
                cx.drawn(ui, &at, landing::around(rect));
                continue;
            }
            if let Some(count) = counts.get(field.name) {
                *changed |= counted::row(ui, cx, (*field, *count), object, path);
                continue;
            }
            *changed |= match holding {
                Holding::Part | Holding::List | Holding::Map
                    if whole && schema::is_optional(field.schema) =>
                {
                    switched(ui, cx, (*field, *holding), &stands, object, &at)
                }
                Holding::List | Holding::Map | Holding::Given if stands.mixed().is_some() => {
                    several::differing(ui, cx, *field, &stands, &at)
                }
                _ if matches!(
                    stands,
                    Standing::EachItsOwn { .. } | Standing::Lacking { .. }
                ) && *holding != Holding::Row =>
                {
                    gone(ui, cx, *field, &stands, object, &at)
                }
                Holding::Row
                    if stands.mixed().is_some()
                        && schema::names_several(cx.root, field.schema).is_some() =>
                {
                    several::differing(ui, cx, *field, &stands, &at)
                }
                Holding::Row => row(ui, cx, *field, &stands, object, &at),
                Holding::Choice => choice(ui, cx, *field, &stands, object, &at),
                _ if matches!(stands, Standing::TakenOff { .. } | Standing::Barred { .. }) => {
                    gone(ui, cx, *field, &stands, object, &at)
                }
                Holding::Part if !field.may_go(cx.root) => group(ui, cx, *field, object, &at),
                _ => card(ui, cx, schema, (*field, *holding), &stands, object, &at),
            };
            *changed |= crate::does::under_field(ui, cx, value, &at);
        }
    }
    for offered in &terms.offered {
        let at = format!("/{}", offered.name);
        if cx.state.brought.contains(&cx.folds_at(&at)) {
            continue;
        }
        let schema = schema::property(schema, offered.name);
        absent.push(AbsentPart {
            name: offered.name.to_owned(),
            title: schema::label(offered.name, schema),
            fresh: offered.fresh.clone(),
            others: Vec::new(),
            begins_empty: false,
            with: offered.with.clone(),
            asks: None,
            waits: None,
            path: at,
        });
    }
    absent.sort_by_key(|part| terms.offered_at(&part.name));
    *changed |= choices::flattened(ui, cx, schema, value, path);
    let elsewhere = does.iter().any(|name| hidden.contains(name));
    if !does.is_empty() && !elsewhere && cx.several.is_none() {
        *changed |= crate::does::show(ui, cx, schema, value, path);
        if let Some(at) = crate::does::lacks_script(cx, value, path) {
            absent.push(AbsentPart::brought("Script", at));
        }
    }
    absent
}

/// The most names or words a list shows before it is unfolded.
const UNFOLDED: usize = 8;

/// How a field is drawn, by what it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Holding {
    /// One value, on a row.
    Row,
    /// One of several shapes, picked on a row, its own fields right under it.
    Choice,
    /// An object of fields.
    Part,
    List,
    /// Values by names the designer gives.
    Map,
    /// Values by names another file gives.
    Given,
}

impl Holding {
    pub(crate) fn of(root: &Value, field: &Value) -> Holding {
        if SchemaMark::ParamsOf.is_on(field) {
            return Holding::Given;
        }
        let held = schema::non_null(root, field);
        if crate::does::field::takes(root, held) {
            return Holding::Row;
        }
        if values::one_control(held) || schema::names_several(root, field).is_some() {
            return Holding::Row;
        }
        match schema::kind(root, held) {
            SchemaKind::Object if schema::stack_of(root, held).is_some() => Holding::Row,
            SchemaKind::Object => Holding::Part,
            SchemaKind::Union(_) => Holding::Choice,
            SchemaKind::Choice(among) if choices::larger(root, &among) => Holding::Choice,
            SchemaKind::Map(_) => Holding::Map,
            SchemaKind::Array(_) if schema::cells(root, held).is_some() => Holding::Row,
            SchemaKind::Array(items) => match schema::kind(root, items) {
                SchemaKind::Enum(_) => Holding::Row,
                _ => Holding::List,
            },
            _ => Holding::Row,
        }
    }

    /// Whether the thing hasn't the field, so it is offered by name until it does.
    fn waits(self, root: &Value, field: FieldOf, held: Option<&Value>, stands: &Standing) -> bool {
        let part = self.is_part(root, field);
        let has = held.is_some_and(|held| match held {
            Value::Null => false,
            Value::Array(items) => !items.is_empty(),
            Value::Object(entries) if self == Holding::Map => !entries.is_empty(),
            _ => true,
        });
        let told = matches!(
            stands,
            Standing::TakenOff { .. }
                | Standing::Barred { .. }
                | Standing::Changed { .. }
                | Standing::Lacking { .. }
                | Standing::EachItsOwn { .. }
                | Standing::Mixed { .. }
        );
        part && !has && !told && !SchemaMark::Ready.is_on(field.schema)
    }

    /// Whether a thing either has the field or doesn't, rather than always having some value there.
    fn is_part(self, root: &Value, field: FieldOf) -> bool {
        match self {
            Holding::Row => SchemaMark::Part.is_on(field.schema),
            Holding::Choice | Holding::Part => field.may_go(root),
            Holding::List | Holding::Map => !field.essential(root),
            Holding::Given => false,
        }
    }
}

/// What `field` is called for a thing of whose fields `terms` tells.
fn called(terms: &PageTerms, field: FieldOf) -> String {
    let called = terms.called.get(field.name);
    called.map_or_else(|| field.label(), |called| (*called).to_owned())
}

/// `fresh`, what a thing begins with at `path`, with each value its kind's default file has there.
fn over_default(cx: &FormCx, mut fresh: Value, path: &str) -> Value {
    let Some(fields) = fresh.as_object_mut().filter(|fields| !fields.is_empty()) else {
        return fresh;
    };
    let table = cx.row_table.as_deref();
    let default = table.and_then(|table| cx.project.files.json(&default_file(table)));
    let given = default.as_ref().and_then(|default| default.pointer(path));
    for (name, value) in given.and_then(Value::as_object).into_iter().flatten() {
        fields.insert(name.clone(), value.clone());
    }
    fresh
}

fn absent_part(
    cx: &FormCx,
    field: FieldOf,
    holding: Holding,
    path: String,
    terms: &PageTerms,
) -> AbsentPart {
    let held = schema::non_null(cx.root, field.schema);
    let start = SchemaMark::Start.on(field.schema);
    let mut asks = None;
    let mut waits = None;
    let fresh = match schema::kind(cx.root, held) {
        _ if let Some(begins) = cx.terms.begins.get(&path) => begins.clone(),
        _ if let Some(start) = start => start.clone(),
        SchemaKind::Array(items) if holding == Holding::List => {
            asks = lists::asked_first(cx, items, &path);
            let first = lists::fresh_item(cx, items, &[], &path);
            // One asked which it is of has nothing left to wait for.
            if asks.is_none() {
                waits = lists::waiting_box(cx.root, items, &first, &format!("{path}/0"));
            }
            Value::Array(vec![first])
        }
        SchemaKind::Map(_) => Value::Object(Map::new()),
        _ => {
            let template = schema::template(cx.root, held, cx.nearby());
            let least = SchemaMark::Least.on(field.schema);
            let below = |least: &&Value| template.as_f64() < least.as_f64();
            least
                .filter(|_| template.is_number())
                .filter(below)
                .cloned()
                .unwrap_or(template)
        }
    };
    let fresh = over_default(cx, fresh, &path);
    let begins_empty = holding == Holding::Map
        || terms.begin_empty.contains(&field.name)
        || values::waits_to_be_typed(cx.root, field.schema)
        || fresh.as_array().is_some_and(Vec::is_empty);
    AbsentPart {
        name: field.name.to_owned(),
        title: called(terms, field),
        fresh,
        others: schema::words_of(cx.root, held)
            .into_iter()
            .map(Value::String)
            .collect(),
        begins_empty,
        with: Vec::new(),
        path,
        asks,
        waits,
    }
}

impl AbsentPart {
    /// Where the first entry of the part lands, when it is a list.
    fn first_entry(&self) -> String {
        format!("{}/0", self.path)
    }
}

/// Gives `value` the one of `parts` that was `picked` in the list `opener` opens, with only what
/// the part can't be without: at once, or, where its first entry is asked which thing it is of,
/// once one is picked in the list that opens there for it.
pub(crate) fn add_part(
    ui: &mut Ui,
    cx: &mut FormCx,
    opener: &egui::Response,
    parts: &[AbsentPart],
    picked: Option<usize>,
    value: &mut Value,
) -> FormChange {
    let mut changed = FormChange::default();
    for (index, part) in parts.iter().enumerate() {
        let picked = picked == Some(index);
        let Some(asks) = &part.asks else {
            if picked {
                let fresh = fitting(cx, part.fresh.clone(), &part.path);
                changed |= put_part(cx, part, fresh, value);
            }
            continue;
        };
        let first = part.first_entry();
        let answer = asks.ask(ui, cx, opener, &first, picked);
        if let Some((answer, entries)) = answer.zip(part.fresh.as_array()) {
            let entries = entries.iter().cloned();
            let whole = entries.map(|entry| asks.answered(entry, &answer));
            changed |= put_part(cx, part, Value::Array(whole.collect()), value);
        }
    }
    changed
}

/// `fresh`, what a part begins with at `path`, naming the nearest thing that suits its place
/// wherever the one it names doesn't.
fn fitting(cx: &FormCx, mut fresh: Value, path: &str) -> Value {
    let fit = |named: &mut Value, at: &str| {
        let Some(key) = named.as_str() else {
            return;
        };
        let Some(table) = table_of(key) else {
            return;
        };
        let suits = |key: &str| picker::suits(cx, table, at, key);
        if suits(key) {
            return;
        }
        if let Some(other) = cx.nearby().content_that(table, suits) {
            *named = other.into();
        }
    };
    match &mut fresh {
        Value::Object(fields) => {
            for (name, named) in fields {
                fit(named, &format!("{path}/{}", locate::escape(name)));
            }
        }
        one => fit(one, path),
    }
    fresh
}

/// Says beside `adder`, the adder of the object or the list at `path`, why what it was last asked
/// for couldn't be added: until something else is done there, or the adder is pressed again.
pub(crate) fn add_refused(ui: &mut Ui, cx: &mut FormCx, adder: &egui::Response, path: &str) {
    if adder.clicked() {
        cx.state.add_refused = None;
    }
    if let Some(refused) = &mut cx.state.add_refused
        && refused.adder == path
    {
        let said = ui.colored_label(theme::DANGER, &refused.reason);
        refused.sight.drawn(ui, said.rect.union(adder.rect));
    }
}

fn put_part(cx: &mut FormCx, absent: &AbsentPart, fresh: Value, value: &mut Value) -> FormChange {
    let Some(fields) = value.as_object_mut() else {
        return FormChange::default();
    };
    let around = absent
        .path
        .rsplit_once('/')
        .map_or("", |(around, _)| around);
    cx.state.adding_at(&absent.path, around);
    let folds = cx.folds_at(&absent.path);
    let is_empty = |value: &Value| value.as_array().is_some_and(Vec::is_empty);
    let held = fields.get(&absent.name);
    let begins = held.is_some_and(is_empty) && !is_empty(&absent.fresh);
    let lies_under = held.is_some() && !begins && absent.with.is_empty();
    if lies_under || absent.begins_empty {
        cx.state.brought.insert(folds);
        cx.come_to(&absent.path);
        return FormChange::default();
    }
    cx.state.folded.remove(&folds);
    if fresh.as_object().is_some_and(Map::is_empty) {
        cx.state.unfolded.insert(folds);
    }
    // A list is added for the entry it begins with.
    let begun = fresh.as_array().is_some_and(|entries| !entries.is_empty());
    fields.insert(absent.name.clone(), fresh);
    for (name, value) in &absent.with {
        fields.insert((*name).to_owned(), value.clone());
    }
    if let Some(waits) = &absent.waits {
        cx.open_waiting(&absent.first_entry(), waits.clone());
    }
    if begun {
        let first = absent.first_entry();
        let folds = cx.folds_at(&first);
        cx.state.unfolded.insert(folds);
        cx.come_to(&first);
    } else {
        cx.come_to(&absent.path);
    }
    FormChange::at(&absent.path)
}

pub(crate) const ADDS_WIDTH: f32 = 320.0;

/// Which of `parts`, what the thing hasn't, is picked to be added, found by typing: what is nearest
/// to what is typed stands first.
pub(crate) fn adds(ui: &mut Ui, parts: &[AbsentPart]) -> Option<usize> {
    use crate::keymap::EditorKey;
    use ui::draft::{clear_draft, draft_of, set_draft};

    let id = ui.id().with("adds");
    if menu::opened_afresh(ui, id) {
        clear_draft(ui, id);
    }
    let mut typed = draft_of(ui, id).unwrap_or_default();
    let search = menu::search_box(ui, &mut typed, "Find what to add");
    if search.changed() {
        set_draft(ui, id, &typed);
    }
    input::default_focus(ui, &search);
    let typed = typed.trim().to_lowercase();
    let confirmed = ui.input(|i| EditorKey::Confirm.pressed(i));
    let mut picked = None;
    let mut lines: Vec<(usize, &str, usize)> = (parts.iter().enumerate())
        .filter_map(|(index, part)| {
            Some((index, part.title.as_str(), nearness(&part.title, &typed)?))
        })
        .collect();
    if !typed.is_empty() {
        lines.sort_by_key(|(.., nearness)| *nearness);
    }
    let first = lines.first().map(|(index, ..)| *index);
    menu::list(ADDS_HEIGHT).show(ui, |ui| {
        for (index, title, _) in &lines {
            let lit = first == Some(*index) && !typed.is_empty();
            if menu::line(ui, title, "", lit).clicked() {
                picked = Some(*index);
            }
        }
        if lines.is_empty() {
            form::hint(ui, "Nothing of that name can be added");
        }
    });
    if picked.is_none() && confirmed {
        picked = first;
    }
    if picked.is_some() {
        clear_draft(ui, id);
        ui.close();
    }
    picked
}

/// How near `title` is to `typed`, the nearest least: nothing where it isn't found.
fn nearness(title: &str, typed: &str) -> Option<usize> {
    let title = title.to_lowercase();
    if title == typed {
        Some(0)
    } else if title.starts_with(typed) {
        Some(1)
    } else {
        title.contains(typed).then_some(2)
    }
}

const ADDS_HEIGHT: f32 = 380.0;

/// How wide the box of a number is on a page of several things, which says between what they lie.
const MIXED_NUMBERS: f32 = 190.0;

/// A field of one value on its row.
fn row(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: FieldOf,
    stands: &Standing,
    object: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let mut held = held_of(object, field, stands);
    let mut lent = None;
    if held.is_null() && cx.is_at_top(path) {
        let terms = cx.terms.clone();
        lent = terms.lent.get(field.name).map(|lent| lent.value.clone());
        held = lent.clone().unwrap_or(held);
    }
    let label = field.label();
    cx.named = Some((path.to_owned(), label.to_lowercase()));
    cx.empty = Some(empty_words(cx, field, stands));
    let mut changed = FormChange::default();
    let said = said_under(cx, field, path);
    let answers = values::is_yes_or_no(cx.root, field.schema);
    let shown = FieldRow {
        label: &label,
        about: said.as_deref(),
        state: match stands {
            Standing::Mixed { said } if answers => field::FieldState::Mixed { said: Some(said) },
            _ => stands.state(),
        },
        refused: refused_at(cx, stands, path).as_deref(),
        width: match &cx.several {
            Some(_) if values::is_number(cx.root, field.schema) => Some(MIXED_NUMBERS),
            Some(_) if stands.mixed().is_some() => values::unchosen_width(cx.root, field.schema),
            _ => values::width_of(cx.root, field.schema),
        },
        room: values::room_of(cx, field.schema),
    }
    .show(ui, |ui| {
        let decided = crate::does::decided(cx.project, cx.root, field.schema, object);
        let around = std::mem::replace(&mut cx.decided, decided);
        changed = value(ui, cx, field.schema, &mut held, path);
        cx.decided = around;
    });
    cx.empty = None;
    if changed.is_some() {
        put(object, field.name, held);
        settled_whole(cx, stands, path);
    }
    let counted = crate::does::unit_at(cx, field.schema, path);
    let said = match (&lent, counted) {
        (Some(lent), _) if object.get(field.name).is_none_or(Value::is_null) => {
            worded(cx, field.schema, lent)
        }
        (_, Some(unit)) => {
            let mut counted = object.clone();
            if let Some(held) = counted.get_mut(field.name) {
                *held = unit.said(held);
            }
            shown_value(ui, cx, field, stands, &counted)
        }
        _ => shown_value(ui, cx, field, stands, object),
    };
    report(ui, cx, (&label, stands, path), said, &shown);
    changed |= settled(cx, field.name, object, path, shown.beside.act);
    changed
}

/// What the control of `field` begins with: nothing where several things hold it apart.
fn held_of(object: &Map<String, Value>, field: FieldOf, stands: &Standing) -> Value {
    let held = object.get(field.name).filter(|_| stands.mixed().is_none());
    held.cloned().unwrap_or(Value::Null)
}

/// Tells that what several things held apart at `path` was set to one value for all.
fn settled_whole(cx: &mut FormCx, stands: &Standing, path: &str) {
    if stands.mixed().is_some() {
        cx.set_whole(path);
    }
}

/// What stands under the box of `field`: what its page or its type says there, and on the page of
/// what a kind starts from, how many things take it.
fn said_under(cx: &FormCx, field: FieldOf, path: &str) -> Option<String> {
    let said = cx.terms.said.get(field.name);
    let said = said.filter(|_| cx.is_at_top(path)).map(String::as_str);
    let about = said.or_else(|| explanation(cx.root, field.schema));
    let more = cx.starts.as_ref().and_then(|starts| starts.used(path));
    match (more, about) {
        (Some(more), Some(about)) => Some(format!("{more} · {about}")),
        (Some(more), None) => Some(more),
        (None, about) => about.map(str::to_owned),
    }
}

/// Why the value at `path` can't stay as it is.
pub(crate) fn refused_at(cx: &FormCx, stands: &Standing, path: &str) -> Option<String> {
    let lacking = matches!(stands, Standing::Lacking { .. });
    cx.wrong_at(path)
        .filter(|_| !lacking || cx.state.typed.contains_key(path))
        .map(str::to_owned)
        .or_else(|| {
            let starts = cx.starts.as_ref().filter(|_| lacking)?;
            Some(starts.lacks(cx.project, path))
        })
}

/// A field of one of several shapes: which, on a row, and that shape's own fields beside it where
/// they are few, or else right under it.
fn choice(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: FieldOf,
    stands: &Standing,
    object: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let mut held = held_of(object, field, stands);
    if matches!(stands, Standing::HeldBySome { .. }) {
        cx.only_in_some(path);
    }
    let beside = choices::stand_beside(cx, field.schema, &held);
    let label = field.label();
    cx.named = Some((path.to_owned(), label.to_lowercase()));
    cx.empty = Some(empty_words(cx, field, stands));
    let mut changed = FormChange::default();
    let said = said_under(cx, field, path);
    let shown = FieldRow {
        label: &label,
        about: said.as_deref(),
        state: stands.state(),
        refused: refused_at(cx, stands, path).as_deref(),
        width: stands
            .mixed()
            .and_then(|_| values::unchosen_width(cx.root, field.schema)),
        room: cx.room,
    }
    .show(ui, |ui| {
        changed = if beside {
            choices::pick_with_body(ui, cx, field.schema, &mut held, path)
        } else {
            choices::pick(ui, cx, field.schema, &mut held, path)
        };
    });
    cx.empty = None;
    if !beside && !held.is_null() && !matches!(stands, Standing::TakenOff { .. }) {
        let inherited = matches!(stands, Standing::Inherited { .. });
        ui.indent(ui.id().with(path).with("body"), |ui| {
            if inherited {
                ui.multiply_opacity(field::INHERITED);
            }
            changed |= choices::body(ui, cx, field.schema, &mut held, path);
        });
    }
    if changed.is_some() {
        put(object, field.name, held);
        settled_whole(cx, stands, path);
    }
    let said = shown_value(ui, cx, field, stands, object);
    report(ui, cx, (&label, stands, path), said, &shown);
    changed |= settled(cx, field.name, object, path, shown.beside.act);
    changed
}

/// What the box of `field` shows, for a probe.
pub(crate) fn shown_value(
    ui: &Ui,
    cx: &FormCx,
    field: FieldOf,
    stands: &Standing,
    object: &Map<String, Value>,
) -> Option<String> {
    if !shown::probed(ui.ctx()) {
        return None;
    }
    if let Some(mixed) = stands.mixed() {
        return Some(mixed.to_owned());
    }
    let Some(value) = object.get(field.name).filter(|value| !value.is_null()) else {
        return Some(empty_words(cx, field, stands));
    };
    let shape = schema::non_null(cx.root, field.schema);
    match (value.as_str(), schema::kind(cx.root, shape)) {
        (Some(text), SchemaKind::Text) if schema::marker(shape).is_none() => Some(text.to_owned()),
        _ => worded(cx, field.schema, value)
            .or_else(|| Some(lists::sentence(cx, shape, value)).filter(|said| !said.is_empty()))
            .or_else(|| choices::called(cx, shape, value)),
    }
}

/// A part that is always there, under its heading.
fn group(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: FieldOf,
    object: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let title = field.label();
    let top = ui.cursor().min;
    sheet::section(ui, &title);
    let at = egui::Rect::from_min_size(top, HEADING);
    heading(cx, &title, at);
    let across = egui::pos2(ui.max_rect().right(), ui.cursor().top());
    cx.drawn(ui, path, egui::Rect::from_min_max(top, across));
    error_line(ui, cx, path);
    let mut held = object.get(field.name).cloned().unwrap_or(Value::Null);
    let schema = schema::non_null(cx.root, field.schema);
    cx.within += 1;
    let changed = beside_floated(ui, cx, path, |ui, cx| {
        object_without(ui, cx, schema, &mut held, path, &[])
    });
    cx.within -= 1;
    if changed.is_some() {
        put(object, field.name, held);
    }
    changed
}

/// Draws the fields of the part at `path` with `add`, clear of what floats at their right where
/// the page has such a thing for them.
fn beside_floated<R>(
    ui: &mut Ui,
    cx: &mut FormCx,
    path: &str,
    add: impl FnOnce(&mut Ui, &mut FormCx) -> R,
) -> R {
    let terms = cx.terms.clone();
    let Some(floated) = terms.floated.get(path) else {
        return add(ui, cx);
    };
    let room = ui.available_rect_before_wrap();
    let at = egui::pos2(room.max.x - floated.size.x, room.min.y);
    ui.push_id(("floated", path), |ui| {
        (floated.draw)(ui, cx, egui::Rect::from_min_size(at, floated.size));
        ui.set_max_width(room.width() - floated.size.x - FLOATED_GAP);
        add(ui, cx)
    })
    .inner
}

/// A part there may be none of, behind a switch that has it or not.
fn switched(
    ui: &mut Ui,
    cx: &mut FormCx,
    (field, holding): (FieldOf, Holding),
    stands: &Standing,
    object: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let title = schema::label(field.name, field.schema);
    let mut held = object.get(field.name).cloned().unwrap_or(Value::Null);
    let was_on = !held.is_null();
    let kept_on = cx.terms.kept_on.get(path).cloned().filter(|_| was_on);
    let blank = SchemaMark::Blank.text_on(field.schema);
    let mut on = was_on;
    let top = ui.cursor().min;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        controls::switch(ui, &title, &mut on, kept_on.is_none());
        match (&kept_on, blank) {
            (Some(why), _) => ui.label(face::small_faint(why)),
            (None, Some(blank)) if !was_on => ui.label(face::small_faint(blank)),
            _ => ui.label(""),
        };
    });
    error_line(ui, cx, path);
    let mut changed = FormChange::default();
    if was_on {
        let schema = schema::non_null(cx.root, field.schema);
        cx.within += 1;
        ui.indent(ui.id().with(path).with("body"), |ui| {
            changed = beside_floated(ui, cx, path, |ui, cx| match holding {
                Holding::Part => object_without(ui, cx, schema, &mut held, path, &[]),
                _ => value(ui, cx, field.schema, &mut held, path),
            });
        });
        cx.within -= 1;
        if changed.is_some() {
            put(object, field.name, held);
        }
    }
    ui.add_space(4.0);
    let said = Some(if was_on { "On" } else { "Off" }.to_owned());
    tell_field(ui, cx, (&title, stands, path), said, top, Beside::default());
    if on == was_on {
        return changed;
    }
    if was_on {
        object.remove(field.name);
    } else if matches!(stands, Standing::TakenOff { .. }) {
        cx.back_to_inherited(path);
        return changed;
    } else {
        let begins = cx.terms.begins.get(path).cloned();
        let begins = begins.unwrap_or_else(|| Value::Object(Map::new()));
        object.insert(field.name.to_owned(), begins);
    }
    FormChange::at(path)
}

/// A part of a page: what `add` draws, on a card called `title`.
pub(crate) fn page_part(
    ui: &mut Ui,
    cx: &mut FormCx,
    title: &str,
    add: impl FnOnce(&mut Ui, &mut FormCx),
) {
    let shown = panel::tile_across(ui, false, |ui| {
        ui.label(theme::strong(title));
        ui.add_space(4.0);
        let on_card = std::mem::replace(&mut cx.on_card, true);
        cx.within += 1;
        add(ui, cx);
        cx.within -= 1;
        cx.on_card = on_card;
    });
    heading(cx, title, shown.response.rect);
    ui.add_space(8.0);
}

/// What stands where a part was taken off that something under has.
fn gone(
    ui: &mut Ui,
    cx: &mut FormCx,
    field: FieldOf,
    stands: &Standing,
    object: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let label = field.label();
    cx.named = Some((path.to_owned(), label.to_lowercase()));
    let shown = FieldRow {
        label: &label,
        about: None,
        state: stands.state(),
        refused: refused_at(cx, stands, path).as_deref(),
        width: None,
        room: cx.room,
    }
    .show(ui, |_| {});
    report(ui, cx, (&label, stands, path), None, &shown);
    settled(cx, field.name, object, path, shown.beside.act)
}

/// A part or a list the thing has, on a card of its own that folds to a sentence.
fn card(
    ui: &mut Ui,
    cx: &mut FormCx,
    around: &Value,
    (field, holding): (FieldOf, Holding),
    stands: &Standing,
    object: &mut Map<String, Value>,
    path: &str,
) -> FormChange {
    let held_schema = schema::non_null(cx.root, field.schema);
    let listed = matches!(holding, Holding::List | Holding::Map | Holding::Given);
    card_with(
        ui,
        cx,
        (field, listed),
        stands,
        object,
        path,
        |ui, cx, object, held| match holding {
            Holding::Given => lists::given(ui, cx, around, field.schema, object, held, path),
            Holding::Part => object_without(ui, cx, held_schema, held, path, &[]),
            _ => value(ui, cx, field.schema, held, path),
        },
    )
}

/// The card of a part or a list of the thing whose body a view draws itself, in the place of the
/// form of its type.
pub(crate) fn own_card(
    ui: &mut Ui,
    cx: &mut FormCx,
    (field, listed): (FieldOf, bool),
    object: &mut Map<String, Value>,
    path: &str,
    body: impl FnOnce(&mut Ui, &mut FormCx, &mut Value) -> FormChange,
) -> FormChange {
    let stands = standing(cx, field, object.get(field.name), path);
    card_with(
        ui,
        cx,
        (field, listed),
        &stands,
        object,
        path,
        |ui, cx, _, held| body(ui, cx, held),
    )
}

/// A card of the field `field` of `object`, `listed` where it holds a list: its title, how it
/// stands and what it folds to, round the `body` that edits what it holds.
fn card_with(
    ui: &mut Ui,
    cx: &mut FormCx,
    (field, listed): (FieldOf, bool),
    stands: &Standing,
    object: &mut Map<String, Value>,
    path: &str,
    body: impl FnOnce(&mut Ui, &mut FormCx, &mut Map<String, Value>, &mut Value) -> FormChange,
) -> FormChange {
    let title = if cx.is_at_top(path) {
        called(&cx.terms, field)
    } else {
        field.label()
    };
    let held_schema = schema::non_null(cx.root, field.schema);
    let mut held = object.get(field.name).cloned().unwrap_or(Value::Null);
    let folds = cx.folds_at(path);
    let long = match schema::kind(cx.root, held_schema) {
        SchemaKind::Array(items) => {
            let item = schema::resolve(cx.root, items);
            (has_one_control(item) || matches!(schema::kind(cx.root, item), SchemaKind::Text))
                && held.as_array().is_some_and(|rows| rows.len() > UNFOLDED)
        }
        _ => false,
    };
    let open = if long {
        cx.state.unfolded.contains(&folds)
    } else {
        !cx.state.folded.contains(&folds)
    };
    let used = cx.starts.as_ref().and_then(|starts| starts.used(path));
    let said = match (stands, &used) {
        (_, Some(used)) => Some(used.as_str()),
        (Standing::HeldBySome { said, .. }, _) => Some(said.as_str()),
        (Standing::Changed { .. }, _) if listed => Some("Its own list"),
        _ => None,
    };
    if matches!(stands, Standing::HeldBySome { .. }) {
        cx.only_in_some(path);
    }
    let nothing = match &held {
        Value::Null => true,
        Value::Array(entries) => entries.is_empty(),
        Value::Object(entries) => entries.is_empty(),
        _ => false,
    };
    let blank = schema::blank_words(cx.root, field.schema).filter(|_| nothing);
    let sentence = blank.map_or_else(|| lists::sentence(cx, held_schema, &held), str::to_owned);
    let inherited = match stands {
        Standing::Inherited { from, .. } if listed => Some(from.clone()),
        _ => None,
    };
    let mut changed = FormChange::default();
    let terms = cx.terms.clone();
    let at_head = |drawn: &[(&'static str, terms::DrawsField)]| {
        let drawn = drawn.iter().find(|(name, _)| *name == field.name);
        let drawn = drawn.filter(|_| cx.is_page && cx.is_at_top(path));
        drawn.map(|(_, draws)| (*draws, object.clone(), FormChange::default()))
    };
    let mut tools = at_head(&terms.tools);
    let mut head = at_head(&terms.heads);
    let on_card = cx.on_card;
    let card = FoldCard {
        id: Id::new(("card", &folds)),
        title: &title,
        sentence: &sentence,
        state: stands.state(),
        said,
        open,
        marked: false,
        room: cx.room,
    };
    let show_tools = |cx: &mut FormCx, ui: &mut Ui| {
        if let Some((draws, whole, reset)) = &mut tools {
            *reset = draws(ui, cx, whole);
        }
    };
    let show_body = |cx: &mut FormCx, ui: &mut Ui| {
        if let Some((draws, whole, reset)) = &mut head {
            *reset = draws(ui, cx, whole);
        }
        if let Some(blank) = blank {
            ui.label(face::small_faint(blank));
        }
        error_line(ui, cx, path);
        if inherited.is_some() {
            ui.multiply_opacity(field::INHERITED);
        }
        cx.within += 1;
        cx.on_card = true;
        changed = cx.following(inherited, |cx| {
            beside_floated(ui, cx, path, |ui, cx| body(ui, cx, object, &mut held))
        });
        cx.on_card = on_card;
        cx.within -= 1;
    };
    let shown = if on_card {
        card.show_as_section(ui, cx, show_tools, show_body)
    } else {
        card.show_with(ui, cx, show_tools, show_body)
    };
    ui.add_space(4.0);
    if shown.turned {
        cx.state.turn(&folds, open);
    }
    heading(cx, &title, shown.rect);
    if changed.is_some() {
        // A list no file may take away says nothing once it is empty, where the thing may have none.
        let says_nothing = SchemaMark::Kept.is_on(field.schema)
            && matches!(stands, Standing::Set { off: true })
            && held.as_array().is_some_and(Vec::is_empty);
        put(
            object,
            field.name,
            if says_nothing { Value::Null } else { held },
        );
        // One entry more may make the list a long one, which would fold under who added it.
        cx.state.unfolded.insert(folds);
    }
    for (_, whole, reset) in [tools, head].into_iter().flatten() {
        if reset.is_some() {
            *object = whole;
            changed = reset;
        }
    }
    let shown = FieldShown {
        rect: shown.rect,
        boxed: if on_card { shown.head } else { shown.rect },
        beside: shown.beside,
    };
    report(ui, cx, (&title, stands, path), Some(sentence), &shown);
    changed |= settled(cx, field.name, object, path, shown.beside.act);
    changed
}

/// The least width of a page that has room for words beside and under its boxes.
const PAGE_ROOM: f32 = 440.0;
/// Between the fields of a part and what floats at their right.
const FLOATED_GAP: f32 = 12.0;
pub(crate) const HEADING: egui::Vec2 = egui::vec2(200.0, controls::CONTROL_HEIGHT);

fn put(object: &mut Map<String, Value>, name: &str, value: Value) {
    if value.is_null() {
        object.remove(name);
    } else {
        object.insert(name.to_owned(), value);
    }
}

/// Does what a mark beside the field at `path` was pressed for.
pub(crate) fn settled(
    cx: &mut FormCx,
    name: &str,
    object: &mut Map<String, Value>,
    path: &str,
    act: Option<FieldAct>,
) -> FormChange {
    let Some(act) = act else {
        return FormChange::default();
    };
    cx.state.accept(path);
    match act {
        FieldAct::BackToInherited
            if let Some(starters) =
                (cx.starts.as_ref()).and_then(|starts| starts.starters(path)) =>
        {
            object.insert(name.to_owned(), starters.clone());
            FormChange::at(path)
        }
        FieldAct::TakeOffered => {
            cx.actions.push(FormAction::TakeStarters {
                pointer: path.to_owned(),
            });
            FormChange::default()
        }
        FieldAct::AddToAll => {
            cx.add_to_all(path);
            FormChange::at(path)
        }
        FieldAct::BackToInherited => {
            cx.actions.push(FormAction::BackToInherited {
                pointer: path.to_owned(),
            });
            FormChange::default()
        }
        FieldAct::TakeOff => {
            object.remove(name);
            FormChange::at(path)
        }
    }
}

/// Tells the page's legend of a heading or a card that stands on the page itself.
pub(crate) fn heading(cx: &mut FormCx, title: &str, rect: egui::Rect) {
    if cx.is_page && cx.within == 0 {
        cx.state.headings.push(PageHeading {
            title: title.to_owned(),
            rect,
        });
    }
}

/// Tells a probe of a field drawn on the page as something else than a row or a card, from `top`
/// down.
pub(crate) fn tell_field(
    ui: &Ui,
    cx: &mut FormCx,
    told: (&str, &Standing, &str),
    value: Option<String>,
    top: egui::Pos2,
    beside: Beside,
) {
    let rect = egui::Rect::from_min_size(top, HEADING);
    let shown = FieldShown {
        rect,
        boxed: landing::around(rect),
        beside,
    };
    report(ui, cx, told, value, &shown);
}

/// Tells the landing and a probe of a field drawn in `rect` as something else than a row or a card.
pub(crate) fn tell_shown(
    ui: &Ui,
    cx: &mut FormCx,
    told: (&str, &Standing, &str),
    value: Option<String>,
    rect: egui::Rect,
) {
    let shown = FieldShown {
        rect,
        boxed: rect,
        beside: Beside::default(),
    };
    report(ui, cx, told, value, &shown);
}

pub(crate) fn report(
    ui: &Ui,
    cx: &mut FormCx,
    (label, stands, path): (&str, &Standing, &str),
    value: Option<String>,
    shown: &FieldShown,
) {
    cx.state.refusal_drawn(ui, path, shown.rect);
    cx.lands(ui, path, (shown.boxed, shown.rect));
    if cx.is_told(ui) {
        let in_sight = |mark: &egui::Rect| ui.clip_rect().intersects(*mark);
        let followed = match (&cx.follows, stands) {
            (Some(from), Standing::Set { off }) => Standing::Inherited {
                from: from.clone(),
                off: *off,
            },
            (_, stands) => stands.clone(),
        };
        shown::field(
            ui.ctx(),
            ShownField {
                pointer: path.to_owned(),
                label: label.to_owned(),
                rect: shown.rect.intersect(ui.clip_rect()),
                stands: followed,
                value,
                uses: cx.starts.as_ref().and_then(|starts| starts.use_of(path)),
                refused: refused_at(cx, stands, path),
                mark: shown.beside.mark.filter(in_sight),
                offer: shown.beside.offer.filter(in_sight),
            },
        );
    }
}

/// A heading of the page, over a part of it a kind draws itself.
pub(crate) fn headed(ui: &mut Ui, cx: &mut FormCx, title: &str) {
    let top = ui.cursor().min;
    sheet::section(ui, title);
    heading(cx, title, egui::Rect::from_min_size(top, HEADING));
}

/// How what the thing holds at `path`, which `schema` describes, stands.
pub(crate) fn stands_at(cx: &FormCx, schema: &Value, held: Option<&Value>, path: &str) -> Standing {
    let field = FieldOf {
        name: path.rsplit('/').next().unwrap_or_default(),
        schema,
        required: false,
    };
    standing(cx, field, held, path)
}

/// How the value of the field `name` of the thing the form is of stands.
pub(crate) fn standing_of(cx: &FormCx, name: &str, value: &Value, path: &str) -> Option<Standing> {
    let schema = schema::property(cx.root, name);
    let field = FieldOf {
        name,
        schema,
        required: false,
    };
    let stands = standing(cx, field, Some(value), path);
    (!matches!(stands, Standing::Set { .. })).then_some(stands)
}

/// Whether a page draws the field on a row, which says what it means while it holds nothing, and
/// not on a card there only while it holds something.
pub fn is_on_a_row(root: &Value, field: &Value) -> bool {
    matches!(Holding::of(root, field), Holding::Row | Holding::Choice)
}

/// Whether a page draws the field as a part with fields of its own.
pub(crate) fn is_a_part(root: &Value, field: &Value) -> bool {
    Holding::of(root, field) == Holding::Part
}

/// Whether what `schema` describes has one control, whatever its shape as JSON.
pub fn has_one_control(schema: &Value) -> bool {
    values::one_control(schema)
}

/// What is said under the name of a field, for one whose type marks it as needing it.
pub fn explanation<'s>(root: &'s Value, field: &'s Value) -> Option<&'s str> {
    schema::explanation(field)
        .or_else(|| schema::explanation(schema::resolve(root, field)))
        .or_else(|| schema::explanation(schema::non_null(root, field)))
}

/// What a field says while it holds nothing.
fn empty_words(cx: &FormCx, of: FieldOf, stands: &Standing) -> String {
    if let Some(mixed) = stands.mixed() {
        return mixed.to_owned();
    }
    if matches!(stands, Standing::Lacking { .. }) {
        return "needed".to_owned();
    }
    if *stands == Standing::Needed {
        let chosen = values::opens_a_list(cx.root, of.schema);
        return if chosen { field::CHOOSE } else { "" }.to_owned();
    }
    if let Some(blank) = schema::blank_words(cx.root, of.schema) {
        return blank.to_owned();
    }
    schema::usual(of.schema)
        .and_then(|usual| worded(cx, of.schema, usual))
        .unwrap_or_else(|| "none".to_owned())
}

/// The form of `typed`, drawn from the schema of its type as the game reads it: a part of a file
/// edited as its type, with no field of it named here.
pub fn of_type<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    path: &str,
) -> FormChange {
    of_type_without(ui, cx, typed, path, &[])
}

/// The form of `typed` as `of_type` draws it, with only the fields at `shown` of it, pointers
/// into the value: the few a view puts first.
pub(crate) fn of_type_only<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    path: &str,
    shown: &[&str],
) -> FormChange {
    let Some(shape) = schema::at_hand::<T>(&cx.project.work) else {
        ui.ctx().request_repaint();
        return FormChange::default();
    };
    let hidden: Vec<String> = schema::properties(shape)
        .into_iter()
        .map(|(name, _)| format!("/{name}"))
        .filter(|pointer| !shown.contains(&pointer.as_str()))
        .collect();
    let hidden: Vec<&str> = hidden.iter().map(String::as_str).collect();
    if hidden.is_empty() {
        return of_type(ui, cx, typed, path);
    }
    of_type_without(ui, cx, typed, path, &hidden)
}

/// The form of `typed` as `of_type` draws it, without the fields at `hidden`, pointers into the
/// value that another part of the view edits.
pub(crate) fn of_type_without<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    path: &str,
    hidden: &[&str],
) -> FormChange {
    let hidden: Vec<&str> = hidden
        .iter()
        .map(|pointer| pointer.trim_start_matches('/'))
        .collect();
    as_shaped(ui, cx, typed, path, |ui, cx, shape, json| {
        if hidden.is_empty() {
            value(ui, cx, shape, json, path)
        } else {
            object_without(ui, cx, shape, json, path, &hidden)
        }
    })
}

/// The control of what `typed` holds at `field`, a pointer into it, without its label, and why it
/// is refused under it. `empty` is what it says while it holds nothing.
pub(crate) fn control_in<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    (path, field): (&str, &str),
    empty: &str,
) -> FormChange {
    let name = field.trim_start_matches('/');
    let at = format!("{path}{field}");
    as_shaped(ui, cx, typed, path, |ui, cx, shape, json| {
        let mut held = json.get(name).cloned().unwrap_or(Value::Null);
        cx.says_while_empty(Some(empty.to_owned()));
        let top = ui.cursor().min;
        let changed = value(ui, cx, schema::property(shape, name), &mut held, &at);
        cx.says_while_empty(None);
        let drawn = egui::Rect::from_min_max(top, ui.min_rect().max.max(top));
        cx.drawn(ui, &at, drawn);
        error_line(ui, cx, &at);
        if changed.is_some()
            && let Some(object) = json.as_object_mut()
        {
            put(object, name, held);
        }
        changed
    })
}

/// The list `typed` holds at `field`, a pointer into it, straight where it stands with no card
/// round it, its entries drawn as `own` says.
pub(crate) fn list_in<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    (path, field): (&str, &str),
    own: OwnEntries,
) -> FormChange {
    let name = field.trim_start_matches('/');
    let at = format!("{path}{field}");
    as_shaped(ui, cx, typed, path, |ui, cx, shape, json| {
        let list_of = schema::non_null(cx.root, schema::property(shape, name));
        let (SchemaKind::Array(item_of), Some(object)) =
            (schema::kind(cx.root, list_of), json.as_object_mut())
        else {
            return FormChange::default();
        };
        let list = object.entry(name).or_insert(Value::Null);
        error_line(ui, cx, &at);
        lists::items_as(ui, cx, (list_of, item_of), list, &at, Some(own))
    })
}

/// `typed` edited as the JSON its files hold, by an editor that is given its shape.
fn as_shaped<T: JsonSchema + Serialize + DeserializeOwned + 'static>(
    ui: &mut Ui,
    cx: &mut FormCx,
    typed: &mut T,
    path: &str,
    edit: impl FnOnce(&mut Ui, &mut FormCx, &'static Value, &mut Value) -> FormChange,
) -> FormChange {
    let reader = cx.project.reader();
    let Ok(mut json) = reader.to_json(typed) else {
        form::hint(ui, "does not write as the game reads it");
        return FormChange::default();
    };
    let Some(shape) = schema::at_hand::<T>(&cx.project.work) else {
        ui.ctx().request_repaint();
        return FormChange::default();
    };
    let root = std::mem::replace(&mut cx.root, shape);
    let changed = edit(ui, cx, shape, &mut json);
    cx.root = root;
    let says_why = std::mem::take(&mut cx.state.adds_unfinished);
    if !changed.is_some() {
        return changed;
    }
    match reader.from_json(&json) {
        Ok(read) => {
            *typed = read;
            changed
        }
        Err(error) => {
            if !says_why {
                cx.state.errors.insert(path.to_owned(), error);
            }
            FormChange::default()
        }
    }
}

/// The file `value` edited as the `Row` it reads as, by an editor of a part of it: a row that
/// doesn't read shows a hint instead, its form saying why.
pub fn of_row<Row: ContentFile>(
    ui: &mut Ui,
    cx: &mut FormCx,
    value: &mut Value,
    path: &str,
    edit: impl FnOnce(&mut Ui, &mut FormCx, &mut Row) -> FormChange,
) -> FormChange {
    let reader = cx.project.reader();
    let Ok(mut row) = reader.row_from_json::<Row>(value) else {
        form::hint(ui, "shows once the row reads");
        return FormChange::default();
    };
    let changed = edit(ui, cx, &mut row);
    if !changed.is_some() {
        return changed;
    }
    match reader.to_json(&row) {
        Ok(json) => {
            *value = json;
            changed
        }
        Err(error) => {
            cx.state.errors.insert(path.to_owned(), error);
            FormChange::default()
        }
    }
}

/// `value` edited as the `T` it reads as, by an editor of `T`'s own: where the form of a schema
/// meets a type it doesn't walk. One that doesn't read says why, and can be begun again.
pub(crate) fn as_type<T: Serialize + DeserializeOwned>(
    ui: &mut Ui,
    cx: &mut FormCx,
    value: &mut Value,
    path: &str,
    edit: impl FnOnce(&mut Ui, &mut FormCx, &mut T) -> FormChange,
) -> FormChange {
    let reader = cx.project.reader();
    let mut typed = match reader.from_json::<T>(value) {
        Ok(typed) => typed,
        Err(why) => {
            field::refusal(ui, &why);
            if controls::button(ui, "Begin again").clicked() {
                *value = Value::Null;
                return FormChange::at(path);
            }
            return FormChange::default();
        }
    };
    let changed = edit(ui, cx, &mut typed);
    if !changed.is_some() {
        return changed;
    }
    match reader.to_json(&typed) {
        Ok(json) => {
            *value = json;
            changed
        }
        Err(error) => {
            cx.state.errors.insert(path.to_owned(), error);
            FormChange::default()
        }
    }
}

/// Why the value at `path` can't be, under its box in a form whose rows don't say it themselves.
pub fn error_line(ui: &mut Ui, cx: &mut FormCx, path: &str) {
    if let Some(reason) = cx.wrong_at(path) {
        let top = ui.cursor().min;
        field::refusal(ui, reason);
        let said = egui::Rect::from_min_max(top, ui.min_rect().max.max(top));
        cx.state.refusal_drawn(ui, path, said);
    }
}

// The column is allocated at its full width whatever the label's length, so every value beside it
// starts on the same line: the line the boxes of the form's own fields start on in that `room`.
pub(crate) fn label_column(ui: &mut Ui, room: FieldRoom) -> Ui {
    let width = match room {
        FieldRoom::Page | FieldRoom::Spread => 138.0,
        FieldRoom::Narrow | FieldRoom::Named => 106.0,
        FieldRoom::Node => 74.0,
    };
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, ui.spacing().interact_size.y),
        egui::Sense::hover(),
    );
    ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    )
}
