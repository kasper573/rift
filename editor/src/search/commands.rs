//! What the window can do by name.

use engine::core::content::ContentFile;
use engine::systems::messages::Messages;
use strum::VariantArray;
use ui::glyph::Mark;

use crate::app::Editor;
use crate::icons::KindIcon;
use crate::lists::{self, EditorList, EditorSection, LISTS};
use crate::play;
use crate::shell;
use crate::tabs::EditorPage;

#[derive(Clone, Debug, PartialEq)]
pub enum SearchCommand {
    /// What a list's *New* does.
    New(&'static EditorList),
    OpenGame,
    Play,
    Stop,
    Page(EditorPage),
    Section(EditorSection),
    List(&'static EditorList),
}

impl SearchCommand {
    /// Every command that does something as the editor stands, with what it goes by.
    pub(super) fn every(editor: &Editor) -> Vec<(String, SearchCommand)> {
        let news = LISTS
            .iter()
            .filter(|list| list.makes_new())
            .map(|list| (lists::new_name(list), SearchCommand::New(list)));
        let playing = match editor.play.running {
            Some(_) => ("Stop", SearchCommand::Stop),
            None => ("Play", SearchCommand::Play),
        };
        let window = [("Open a game", SearchCommand::OpenGame), playing]
            .map(|(name, command)| (name.to_owned(), command));
        let messages = editor.project.iter().flat_map(|project| {
            let files = project.files.paths_of(Messages::TABLE);
            files.into_iter().take(1)
        });
        let pages = [
            EditorPage::Problems,
            EditorPage::EditorSettings,
            EditorPage::Help,
            EditorPage::PlayLog,
            EditorPage::Game,
            EditorPage::Interface,
            EditorPage::Controls,
        ];
        let pages = pages
            .into_iter()
            .chain(messages.map(|file| EditorPage::for_row(Messages::TABLE, &file)))
            .map(|page| (page.title(), SearchCommand::Page(page)));
        let sections = EditorSection::VARIANTS
            .iter()
            .filter(|section| LISTS.iter().all(|list| list.title != section.title()))
            .map(|&section| (section.title().to_owned(), SearchCommand::Section(section)));
        let lists = LISTS
            .iter()
            .map(|list| (list.title.to_owned(), SearchCommand::List(list)));
        window
            .into_iter()
            .chain(pages)
            .chain(news)
            .chain(sections)
            .chain(lists)
            .collect()
    }

    /// Why it can't be done as the editor stands, where it can't.
    pub(super) fn refused(&self, editor: &Editor) -> Option<&'static str> {
        match self {
            SearchCommand::Play => play::refused(editor),
            _ => None,
        }
    }

    pub(super) fn icon(&self) -> KindIcon {
        match self {
            SearchCommand::New(_) => Mark::Plus.into(),
            SearchCommand::OpenGame => Mark::Folder.into(),
            SearchCommand::Play => Mark::Play.into(),
            SearchCommand::Stop => Mark::Stop.into(),
            SearchCommand::Page(page) => page.icon(),
            SearchCommand::Section(section) => section.icon(),
            SearchCommand::List(list) => list.icon(),
        }
    }

    /// Where the command leads, in words.
    pub(super) fn leads(&self) -> &'static str {
        match self {
            SearchCommand::New(list) => list.section.title(),
            SearchCommand::OpenGame | SearchCommand::Play | SearchCommand::Stop => "The window",
            SearchCommand::Page(_) => "Page",
            SearchCommand::Section(_) => "Section",
            SearchCommand::List(list) => list.section.title(),
        }
    }

    pub(super) fn run(self, editor: &mut Editor, apart: bool) {
        match self {
            SearchCommand::New(list) => lists::make_new(editor, list),
            SearchCommand::OpenGame => shell::start::pick_folder(editor),
            SearchCommand::Play => play::start(editor, None),
            SearchCommand::Stop => play::stop(editor),
            SearchCommand::Page(page) if apart => editor.open_page_apart(page),
            SearchCommand::Page(page) => editor.open_page(page),
            SearchCommand::Section(section) => lists::show_section(editor, section),
            SearchCommand::List(list) => lists::show_list(editor, list),
        }
    }
}
