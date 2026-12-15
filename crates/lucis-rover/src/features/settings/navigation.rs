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
    About,
}

impl Page {
    pub(in crate::features::settings) const ALL: [Page; 11] = [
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
        Page::About,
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
            Page::About => "About",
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
            Page::About => glyph::INFO,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn about_is_a_searchable_settings_page() {
        assert!(Page::ALL.contains(&Page::About));
        assert_eq!(Page::About.label(), "About");
        assert_eq!(Page::About.glyph(), glyph::INFO);
        assert!(Page::ALL.contains(&Page::Updates));
        assert_eq!(Page::Updates.label(), "Updates");
    }
}
