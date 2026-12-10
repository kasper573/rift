use std::path::Path;

use editor::app::Editor;
use editor::app::content_version;
use editor::doc::SceneEdit;
use editor::project::FileBytes;
use editor::project::journal::{
    JournalHead, JournalRevision, RecoveryJournal, RecoveryJournalData, RecoveryJournalFile,
};
use editor::user::{EditorSettings, UserFolder};
use editor::views::area::nodes::{self, SceneTree};
use engine::core::content::fields_file;
use engine::core::work::Work;
use engine::systems::area::AreaModule;
use serde_json::json;
use testkit::path;

use crate::support;

#[test]
fn a_journal_the_folder_refuses_is_kept_aside_and_said_where() {
    let crier = path("npc", "crier");
    let game = || {
        support::game()
            .npc("orc", 10.0, json!([]))
            .babble("crier")
            .npc(
                "crier",
                8.0,
                json!([{ "type": "voice", "babble": path("babble", "crier") }]),
            )
            .row(
                "notification",
                "call",
                json!({ "kind": { "type": "speech", "speaker": crier }, "text": ["Hear ye!"] }),
            )
    };
    let unknown_field = |_: &Path| {
        let orc = fields_file(&path("npc", "orc"));
        journaled(&orc, None, json!({ "name": "Orc", "not_a_field": true }))
    };
    let breaks_another_file = |folder: &Path| {
        let npc = fields_file(&crier);
        let mut fields: serde_json::Value =
            serde_json::from_slice(&std::fs::read(folder.join(&npc)).expect("the npc"))
                .expect("json");
        fields["modules"] = json!([]);
        journaled(&npc, None, fields)
    };
    let cases: [&dyn Fn(&Path) -> RecoveryJournalFile; 2] = [&unknown_field, &breaks_another_file];

    for journal in cases {
        let scratch = tempfile::tempdir().expect("scratch");
        let folder = scratch.path().join("game");
        game().write_to(&folder);
        let mut editor = Editor::new(
            UserFolder::at(scratch.path().join("user")),
            EditorSettings::default(),
            Work::default(),
        );
        write_journal(&editor, &folder, vec![journal(&folder)]);

        let data = RecoveryJournal::recover(&editor.user, &folder).expect("a journal");
        editor.open_now(&folder, data.files);
        editor.finish_busy();

        assert!(editor.project.as_ref().expect("a project").loads());
        let said = said(&editor);
        let aside = said
            .iter()
            .find_map(|line| {
                line.split_once("it is kept at ")
                    .map(|(_, at)| at.to_owned())
            })
            .unwrap_or_else(|| panic!("says where the journal is kept: {said:?}"));
        let kept = RecoveryJournal::read(Path::new(&aside)).expect("the journal is kept");
        assert_eq!(kept.files.len(), 1);
        assert!(RecoveryJournal::recover(&editor.user, &folder).is_none());
    }
}

#[test]
fn recovering_a_file_changed_on_disk_since_says_saving_replaces_it() {
    let scratch = tempfile::tempdir().expect("scratch");
    let (mut editor, folder) = editor_on_camp(&scratch);
    let npc = fields_file(&path("npc", "orc"));
    let mut fields: serde_json::Value =
        serde_json::from_slice(&std::fs::read(folder.join(&npc)).expect("the npc")).expect("json");
    fields["name"] = json!("Grumpy orc");
    let file = journaled(&npc, Some("the bytes before"), fields);
    write_journal(&editor, &folder, vec![file]);

    let data = RecoveryJournal::recover(&editor.user, &folder).expect("a journal");
    editor.open_now(&folder, data.files);
    editor.finish_busy();

    let said = said(&editor);
    assert!(
        said.iter()
            .any(|line| line.contains("changed on disk since") && line.contains(&npc)),
        "{said:?}"
    );
    assert!(editor.project.as_ref().expect("a project").loads());
}

#[test]
fn a_journal_kept_as_a_scene_is_edited_holds_only_the_changes_and_brings_them_back() {
    let scratch = tempfile::tempdir().expect("scratch");
    let mut editor = support::open(support::large_game(), &scratch);
    let folder = editor.project.as_ref().expect("a project").root.clone();
    let mut journal = RecoveryJournal::for_folder(&editor.user, &folder);
    let keep = |editor: &Editor, journal: &mut RecoveryJournal| {
        let project = editor.project.as_ref().expect("a project");
        let files = &project.files;
        let revision = JournalRevision {
            files: files.revision(),
            disk: 0,
        };
        let head = JournalHead {
            build: String::new(),
            content_version: content_version().to_owned(),
            folder: project.root.clone(),
        };
        journal.keep(revision, files, &project.unsaved(), head);
    };
    let edits: [&SceneChange; 4] = [
        &|scene| scene.change_head("/0", |head| head.label = Some("Renamed".to_owned())),
        &|scene| {
            SceneTree::new(scene).append("/1", vec![support::object("newcomer")]);
            Some(())
        },
        &|scene| {
            match &mut scene.module_mut("/2/children/5")?.module {
                AreaModule::Object(object) => object.name = Some("Changed".to_owned()),
                _ => return None,
            }
            Some(())
        },
        &|scene| {
            let pointers = ["/3/children/0".to_owned(), "/4/children/7".to_owned()];
            SceneTree::new(scene).group(&pointers, "Gathered")?;
            Some(())
        },
    ];
    for edit in edits {
        assert!(nodes::change_scene(
            &mut editor,
            &support::area(),
            |scene| { edit(scene).map(|()| "An edit".to_owned()) }
        ));
        keep(&editor, &mut journal);
    }
    editor.undo();
    keep(&editor, &mut journal);
    let edited = support::names(&support::scene(&editor, &support::area()));
    drop(journal);

    let scene_file = std::fs::metadata(folder.join(format!("{}/scene.json", support::area())))
        .expect("the scene file")
        .len();
    let journaled: u64 = std::fs::read_dir(scratch.path().join("user").join("journal"))
        .expect("the journal's folder")
        .map(|entry| entry.expect("an entry").metadata().expect("its size").len())
        .sum();
    assert!(
        journaled * 10 < scene_file,
        "the journal holds the changes, not the scene: {journaled} bytes against {scene_file}"
    );

    let data = RecoveryJournal::recover(&editor.user, &folder).expect("a journal");
    let mut again = Editor::new(
        UserFolder::at(scratch.path().join("user")),
        EditorSettings::default(),
        Work::default(),
    );
    again.open_now(&folder, data.files);
    again.finish_busy();
    assert_eq!(
        support::names(&support::scene(&again, &support::area())),
        edited
    );
}

/// A change made to a scene, when it can be made.
type SceneChange = dyn Fn(&mut SceneEdit) -> Option<()>;

fn editor_on_camp(scratch: &tempfile::TempDir) -> (Editor, std::path::PathBuf) {
    let folder = scratch.path().join("game");
    support::game()
        .npc("orc", 10.0, json!([]))
        .write_to(&folder);
    let editor = Editor::new(
        UserFolder::at(scratch.path().join("user")),
        EditorSettings::default(),
        Work::default(),
    );
    (editor, folder)
}

fn journaled(file: &str, base: Option<&str>, fields: serde_json::Value) -> RecoveryJournalFile {
    let bytes = serde_json::to_vec_pretty(&fields).expect("json");
    RecoveryJournalFile::of(file, base, Some(&FileBytes::from(bytes)))
}

fn write_journal(editor: &Editor, folder: &Path, files: Vec<RecoveryJournalFile>) {
    let data = RecoveryJournalData {
        build: String::new(),
        content_version: content_version().to_owned(),
        folder: folder.to_path_buf(),
        written: std::time::SystemTime::now().into(),
        files,
    };
    RecoveryJournal::for_folder(&editor.user, folder)
        .write(JournalRevision { files: 0, disk: 0 }, move || data);
}

fn said(editor: &Editor) -> Vec<String> {
    editor
        .output
        .lines
        .iter()
        .map(|line| line.text.clone())
        .collect()
}
