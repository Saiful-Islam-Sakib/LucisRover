//! User preferences shown on the Settings page, persisted in `settings.json` next to the session.

use myproject_core::{
    format::{DateStyle, SizeUnits},
    group::GroupBy,
    sort::SortSpec,
};
use serde::{Deserialize, Serialize};

use crate::session::Session;

const FILE: &str = "settings.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeChoice {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Density {
    #[default]
    Compact,
    Comfortable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ClickMode {
    /// Click selects, double-click opens.
    #[default]
    Double,
    /// Click opens, like a web page (Ctrl/Shift+click still select).
    Single,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum OpenFolders {
    #[default]
    SameTab,
    NewTab,
    NewWindow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Startup {
    #[default]
    Home,
    ThisPc,
    LastFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ViewMode {
    #[default]
    Details,
    SmallIcons,
    MediumIcons,
    LargeIcons,
}

impl ViewMode {
    pub const ALL: [ViewMode; 4] = [
        ViewMode::Details,
        ViewMode::SmallIcons,
        ViewMode::MediumIcons,
        ViewMode::LargeIcons,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Details => "Details",
            ViewMode::SmallIcons => "Small icons",
            ViewMode::MediumIcons => "Medium icons",
            ViewMode::LargeIcons => "Large icons",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    // Appearance
    pub theme: ThemeChoice,
    pub density: Density,
    // Files and folders
    pub show_hidden: bool,
    pub show_protected: bool,
    pub hide_extensions: bool,
    pub color_compressed: bool,
    pub folder_tips: bool,
    pub checkboxes: bool,
    pub drive_letter_first: bool,
    pub full_path_title: bool,
    // Sorting and views
    pub folders_first: bool,
    pub natural_sort: bool,
    pub remember_views: bool,
    pub default_view: ViewMode,
    pub date_style: DateStyle,
    pub size_units: SizeUnits,
    pub details_pane: bool,
    // Behavior
    pub click: ClickMode,
    pub open_folders: OpenFolders,
    pub confirm_delete: bool,
    pub use_recycle_bin: bool,
    pub frequent_folders: bool,
    pub windows_search: bool,
    // Startup
    pub startup: Startup,
    pub restore_tabs: bool,
    /// Widths of the Date modified, Type and Size columns in Details view.
    pub columns: [f32; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: Settings::VERSION,
            theme: ThemeChoice::System,
            density: Density::Compact,
            show_hidden: false,
            show_protected: false,
            hide_extensions: false,
            color_compressed: true,
            folder_tips: true,
            checkboxes: false,
            drive_letter_first: false,
            full_path_title: false,
            folders_first: true,
            natural_sort: true,
            remember_views: true,
            default_view: ViewMode::Details,
            date_style: DateStyle::Absolute,
            size_units: SizeUnits::Windows,
            details_pane: false,
            click: ClickMode::Double,
            open_folders: OpenFolders::SameTab,
            confirm_delete: false,
            use_recycle_bin: true,
            frequent_folders: true,
            windows_search: true,
            startup: Startup::Home,
            restore_tabs: true,
            columns: DEFAULT_COLUMNS,
        }
    }
}

pub const DEFAULT_COLUMNS: [f32; 3] = [160.0, 130.0, 90.0];

impl Settings {
    pub const VERSION: u32 = 1;

    /// Loads `settings.json`; before it exists, carries over the preference older versions kept
    /// in the session.
    pub fn load(session: &Session) -> Self {
        match Session::read_config(FILE).and_then(|s| serde_json::from_str::<Settings>(&s).ok()) {
            Some(s) => s.sanitized(),
            None => Self {
                show_hidden: session.show_hidden,
                ..Self::default()
            },
        }
    }

    fn sanitized(mut self) -> Self {
        for (w, d) in self.columns.iter_mut().zip(DEFAULT_COLUMNS) {
            if !w.is_finite() || !(40.0..=800.0).contains(w) {
                *w = d;
            }
        }
        self
    }

    pub fn to_json(&self) -> String {
        let mut s = self.clone();
        s.version = Self::VERSION;
        serde_json::to_string_pretty(&s).unwrap_or_default()
    }

    pub fn save_json(json: &str) -> std::io::Result<()> {
        Session::write_config(FILE, json)
    }
}

/// View settings remembered for one folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderView {
    pub sort: SortSpec,
    #[serde(default)]
    pub group: GroupBy,
    #[serde(default)]
    pub view: ViewMode,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_defaults_and_migration() {
        let s = Settings {
            theme: ThemeChoice::Dark,
            columns: [9000.0, 10.0, 120.0],
            ..Settings::default()
        };
        let back: Settings = serde_json::from_str(&s.to_json()).unwrap();
        assert_eq!(back.theme, ThemeChoice::Dark);
        assert_eq!(back.sanitized().columns, [160.0, 130.0, 120.0]);
        // Missing fields take defaults; unknown fields are ignored.
        let old: Settings = serde_json::from_str(r#"{"density":"Comfortable","x":1}"#).unwrap();
        assert_eq!(old.density, Density::Comfortable);
        assert!(old.use_recycle_bin && old.restore_tabs);
    }
}
