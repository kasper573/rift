use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::picker::LastUsed;
use engine::core::os::Profile;
use engine::core::render::video::VideoPreferences;
use engine::core::time::UnixMillis;
use serde::{Deserialize, Serialize};

use crate::app::Editor;
use crate::doc::ops::{NodeMove, follow_through};
use crate::doc::{path_of, pointer_of};
use crate::tree::RowToggle;
use crate::views::area::camera::OrbitCamera;
use crate::views::area::catalogue::Hotbar;

// Per-user state stays outside content folders, so it never ships with a game.
#[derive(Clone, Debug)]
pub struct UserFolder {
    root: PathBuf,
}

/// The editor's settings as they were read, and where the file of them was set aside to when it
/// held none.
pub struct SettingsRead {
    pub settings: EditorSettings,
    pub aside: Option<PathBuf>,
}

impl UserFolder {
    pub fn at(root: PathBuf) -> UserFolder {
        UserFolder { root }
    }

    pub fn locate() -> UserFolder {
        let base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
        UserFolder::at(base.join("rift-editor"))
    }

    /// The folder as a profile, for what the engine caches per user.
    pub fn profile(&self) -> Profile {
        Profile(self.root.clone())
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("settings.json")
    }

    /// The file the undo history of the game at `folder` is kept in.
    pub fn history_file(&self, folder: &Path) -> PathBuf {
        let name = format!("{}.jsonl", UserFolder::folder_key(folder));
        self.root.join("history").join(name)
    }

    /// The folder that says how the 3D programs its user added are started.
    pub fn programs_dir(&self) -> PathBuf {
        self.root.join("programs")
    }

    /// Where the 3D programs the editor itself knows are laid out for their scripts to be run.
    pub(crate) fn shipped_programs_dir(&self) -> PathBuf {
        self.root.join("shipped_programs")
    }

    /// The folder the versions kept of the models of the game at `folder` lie in.
    pub fn models_dir(&self, folder: &Path) -> PathBuf {
        self.every_model_dir().join(UserFolder::folder_key(folder))
    }

    /// The folder the versions kept of the models of every game lie in.
    pub fn every_model_dir(&self) -> PathBuf {
        self.root.join("models")
    }

    /// Lets go of every version kept of a model, of every game.
    pub fn forget_models(&self) -> std::io::Result<()> {
        std::fs::remove_dir_all(self.every_model_dir())
    }

    /// The folder the files of clips of the game at `folder` are lent from to the program they are
    /// edited in.
    pub fn lent_dir(&self, folder: &Path) -> PathBuf {
        self.root.join("lent").join(UserFolder::folder_key(folder))
    }

    pub(crate) fn locks_dir(&self) -> PathBuf {
        self.root.join("locks")
    }

    pub(crate) fn profiles_dir(&self) -> PathBuf {
        self.root.join("profiles")
    }

    /// Reads the editor's settings: none where there are none yet, nor where the file of them
    /// doesn't read, which is then set aside.
    pub fn load_settings(&self) -> SettingsRead {
        let file = self.settings_file();
        let read = match std::fs::read(&file) {
            Ok(bytes) => serde_json::from_slice(&bytes).ok(),
            Err(error) if error.kind() == ErrorKind::NotFound => Some(EditorSettings::default()),
            Err(_) => None,
        };
        SettingsRead {
            aside: read.is_none().then(|| set_aside(&file)).flatten(),
            settings: read.unwrap_or_default(),
        }
    }

    pub fn save_settings(&self, settings: &EditorSettings) {
        let _ = self.write_settings(settings);
    }

    pub fn folder_key(folder: &Path) -> String {
        blake3::hash(folder.to_string_lossy().as_bytes()).to_hex()[..16].to_owned()
    }

    fn write_settings(&self, settings: &EditorSettings) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let text = serde_json::to_string_pretty(settings).map_err(std::io::Error::other)?;
        let file = self.settings_file();
        let written = file.with_extension("json.tmp");
        std::fs::write(&written, text + "\n")?;
        std::fs::rename(&written, &file)
    }
}

/// Moves `file`, which doesn't read, to a name nothing has, where whoever wrote it can still look
/// into it: that name, unless it can't be moved.
pub(crate) fn set_aside(file: &Path) -> Option<PathBuf> {
    let name = file.file_name()?.to_string_lossy().into_owned();
    let aside = (1..)
        .map(|number| match number {
            1 => file.with_file_name(format!("{name}.broken")),
            number => file.with_file_name(format!("{name}.broken-{number}")),
        })
        .find(|aside| !aside.exists())?;
    std::fs::rename(file, &aside).ok()?;
    Some(aside)
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct EditorSettings {
    /// How the editor's window and its views of the world are shown, as the game's are.
    pub video: VideoPreferences,
    pub text_size: TextSize,
    /// Whether nothing on screen flashes, slides or fades.
    pub less_motion: bool,
    /// The program sounds are edited in, where it isn't the system's own choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_program: Option<PathBuf>,
    /// The programs files are opened in.
    pub programs: PickedPrograms,
    /// What is remembered of each game, by its folder.
    pub games: BTreeMap<String, RememberedGame>,
}

/// The programs files are opened in: each the one found on this computer where none is picked.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PickedPrograms {
    /// The 3D program models are edited in.
    pub model: Option<PathBuf>,
}

/// What the editor remembers of a game, for the next time it opens.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RememberedGame {
    pub opened: UnixMillis,
    /// The files the open pages are about, in the tabs' order.
    #[serde(default)]
    pub tabs: Vec<String>,
    #[serde(default)]
    pub panel_width: PanelWidth,
    /// The test character to play as.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub play_as: Option<String>,
    /// Where the camera stood over each area and saved group.
    #[serde(default)]
    pub cameras: BTreeMap<String, OrbitCamera>,
    /// How the table of each kind was left.
    #[serde(default)]
    pub tables: BTreeMap<String, TableView>,
    /// The kinds the area page's hotbar holds.
    #[serde(default)]
    pub hotbar: Hotbar,
    /// How the scene graph of each area and saved group is shown.
    #[serde(default)]
    pub scene_trees: BTreeMap<String, TreeView>,
    /// What is hidden or locked in the scene of each area and saved group while it is worked on.
    #[serde(default)]
    pub scene_rows: BTreeMap<String, SceneRows>,
    /// Whether the area and group boxes above a scene graph are folded to one line.
    #[serde(default)]
    pub boxes_folded: bool,
    /// What was picked last for the boxes of each kind.
    #[serde(default)]
    pub last_used: LastUsed,
}

impl RememberedGame {
    fn opened_now() -> RememberedGame {
        RememberedGame {
            opened: SystemTime::now().into(),
            tabs: Vec::new(),
            panel_width: PanelWidth::default(),
            play_as: None,
            cameras: BTreeMap::new(),
            tables: BTreeMap::new(),
            hotbar: Hotbar::default(),
            scene_trees: BTreeMap::new(),
            scene_rows: BTreeMap::new(),
            boxes_folded: false,
            last_used: LastUsed::default(),
        }
    }
}

/// How wide a panel its user drags the edge of is, in points.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct PanelWidth(pub f32);

impl Default for PanelWidth {
    fn default() -> PanelWidth {
        PanelWidth(264.0)
    }
}

/// How large everything in the window is drawn, as a share of its usual size.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, PartialOrd)]
#[serde(transparent)]
pub struct TextSize(pub f32);

impl Default for TextSize {
    fn default() -> TextSize {
        TextSize(1.0)
    }
}

impl TextSize {
    pub const SMALLEST: TextSize = TextSize(0.8);
    pub const LARGEST: TextSize = TextSize(2.0);
    const STEP: f32 = 0.1;

    /// The size `steps` steps larger, or smaller below zero, within what the window can be read at.
    pub fn stepped(self, steps: i32) -> TextSize {
        let share = ((self.0 / TextSize::STEP).round() + steps as f32) * TextSize::STEP;
        TextSize(share).within()
    }

    pub fn within(self) -> TextSize {
        TextSize(self.0.clamp(TextSize::SMALLEST.0, TextSize::LARGEST.0))
    }
}

/// How a tree is shown: the folders open, by path, and the kinds of rows left out.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TreeView {
    pub open: BTreeSet<String>,
    pub hidden_kinds: BTreeSet<String>,
    pub hide_empty_folders: bool,
}

impl TreeView {
    /// Keeps open the folders that moved, where they went.
    pub fn moved(&mut self, moved: &dyn Fn(&str) -> Option<String>) {
        self.open = std::mem::take(&mut self.open)
            .into_iter()
            .map(|path| moved(&path).unwrap_or(path))
            .collect();
    }
}

/// The nodes of a scene its user hid or locked, by their pointers in it.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct SceneRows {
    pub hidden: BTreeSet<String>,
    pub locked: BTreeSet<String>,
}

impl SceneRows {
    pub fn is_empty(&self) -> bool {
        self.hidden.is_empty() && self.locked.is_empty()
    }

    pub(crate) fn of(&mut self, toggle: RowToggle) -> &mut BTreeSet<String> {
        match toggle {
            RowToggle::Hide => &mut self.hidden,
            RowToggle::Lock => &mut self.locked,
        }
    }

    /// Keeps to the nodes as `moves` moved them, letting go of those taken away.
    pub fn follow(&mut self, moves: &[NodeMove]) {
        for rows in [&mut self.hidden, &mut self.locked] {
            *rows = std::mem::take(rows)
                .into_iter()
                .filter_map(|pointer| {
                    Some(pointer_of(&follow_through(moves, &path_of(&pointer)?)?))
                })
                .collect();
        }
    }
}

/// How the table of a kind is shown.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct TableView {
    /// The columns shown, in order: those the kind's table opens with where none are picked.
    pub columns: Vec<String>,
    /// The column sorted by: by name where none is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sorted_by: Option<String>,
    pub descending: bool,
    /// What every row shown passes.
    pub filters: Vec<TableFilter>,
    /// What is worked out in columns of their own.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub formulas: Vec<String>,
}

/// A test of a row's value in a column.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TableFilter {
    pub field: String,
    pub test: FilterTest,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub value: String,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FilterTest {
    Is,
    IsNot,
    Below,
    Above,
    IsSet,
    IsNotSet,
    /// Of a list: whether the value is on it.
    Has,
    HasNot,
    /// Whether it is any of several, a comma between them.
    IsOneOf,
}

impl FilterTest {
    pub fn words(self) -> &'static str {
        match self {
            FilterTest::Is => "is",
            FilterTest::IsNot => "is not",
            FilterTest::Below => "below",
            FilterTest::Above => "above",
            FilterTest::IsSet => "is set",
            FilterTest::IsNotSet => "is not set",
            FilterTest::IsOneOf => "is one of",
            FilterTest::Has => "has",
            FilterTest::HasNot => "has not",
        }
    }
}

impl EditorSettings {
    /// Notes that the game at `folder` is opened now.
    pub fn opened(&mut self, folder: &Path) {
        let now = RememberedGame::opened_now();
        let game = self.games.entry(game_key(folder)).or_insert(now.clone());
        game.opened = now.opened;
    }

    pub fn forget(&mut self, folder: &Path) {
        self.games.remove(&game_key(folder));
    }

    pub fn game(&self, folder: &Path) -> Option<&RememberedGame> {
        self.games.get(&game_key(folder))
    }

    /// The folders of the games opened, the last opened first.
    pub fn recent(&self) -> Vec<PathBuf> {
        let mut games: Vec<_> = self.games.iter().collect();
        games.sort_by_key(|(_, game)| std::cmp::Reverse(game.opened));
        games
            .into_iter()
            .take(RECENT)
            .map(|(folder, _)| PathBuf::from(folder))
            .collect()
    }

    pub(crate) fn opened_ago(&self, folder: &Path) -> String {
        self.game(folder).map_or_else(String::new, |game| {
            ui::words::ago(UnixMillis::from(SystemTime::now()).since(game.opened).0)
        })
    }
}

impl Editor {
    /// What is remembered of the open game.
    pub fn remembered(&self) -> Option<&RememberedGame> {
        self.settings.game(&self.project.as_ref()?.root)
    }

    /// What is remembered of the open game, to be changed: what is changed so is on disk only
    /// once the settings are next saved, as they are when the game closes.
    pub(crate) fn remembered_mut(&mut self) -> Option<&mut RememberedGame> {
        let key = game_key(&self.project.as_ref()?.root);
        let games = &mut self.settings.games;
        Some(games.entry(key).or_insert_with(RememberedGame::opened_now))
    }

    /// Changes what is remembered of the open game, and keeps it on disk when it changed.
    pub fn remember(&mut self, change: impl FnOnce(&mut RememberedGame)) {
        let Some(game) = self.remembered_mut() else {
            return;
        };
        let before = game.clone();
        change(game);
        if *game != before {
            self.save_settings();
        }
    }
}

/// How many games the start page lists.
const RECENT: usize = 12;

fn game_key(folder: &Path) -> String {
    folder.display().to_string()
}
