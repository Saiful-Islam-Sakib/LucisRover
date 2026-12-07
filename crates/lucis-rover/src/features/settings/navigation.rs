//! Settings navigation.

use crate::theme::glyph;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::features::settings) enum Page {
    #[default]
    Appearance,
    Files,
    Views,
    Behavior,
    Keyboard,
    Search,
    Startup,
    Plugins,
    Components,
    Updates,
}

impl Page {
    pub(in crate::features::settings) const ALL: [Page; 10] = [
        Page::Appearance,
        Page::Files,
        Page::Views,
        Page::Behavior,
        Page::Keyboard,
        Page::Search,
        Page::Startup,
        Page::Plugins,
        Page::Components,
        Page::Updates,
    ];

    pub(in crate::features::settings) fn label(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Files => "Files and folders",
            Page::Views => "Views and sorting",
            Page::Behavior => "Behavior",
            Page::Keyboard => "Keyboard shortcuts",
            Page::Search => "Search",
            Page::Startup => "Startup",
            Page::Plugins => "Plugins",
            Page::Components => "Components",
            Page::Updates => "Updates",
        }
    }

    pub(in crate::features::settings) fn glyph(self) -> char {
        match self {
            Page::Appearance => glyph::VIEW,
            Page::Files => glyph::FOLDER,
            Page::Views => glyph::SORT,
            Page::Behavior => glyph::OPEN,
            Page::Keyboard => glyph::COMMANDS,
            Page::Search => glyph::SEARCH,
            Page::Startup => glyph::HOME,
            Page::Plugins => glyph::PLUGIN,
            Page::Components => glyph::DOWNLOAD,
            Page::Updates => glyph::SYNC,
        }
    }
}
