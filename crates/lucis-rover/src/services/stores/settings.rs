//! User preferences shown on the Settings page, persisted in `settings.json` next to the session.

use lucis_rover_core::{
    format::{DateStyle, SizeUnits},
    group::GroupBy,
    sort::SortSpec,
};
use serde::{Deserialize, Serialize};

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

/// Color scheme: background, text and default accent colors, each with a light and dark variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Palette {
    #[default]
    Default,
    Midnight,
    Graphite,
    Nord,
    Solarized,
    Mocha,
    Forest,
    HighContrast,
}

impl Palette {
    pub const ALL: [Palette; 8] = [
        Palette::Default,
        Palette::Midnight,
        Palette::Graphite,
        Palette::Nord,
        Palette::Solarized,
        Palette::Mocha,
        Palette::Forest,
        Palette::HighContrast,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Palette::Default => "Default",
            Palette::Midnight => "Midnight",
            Palette::Graphite => "Graphite",
            Palette::Nord => "Nord",
            Palette::Solarized => "Solarized",
            Palette::Mocha => "Mocha",
            Palette::Forest => "Forest",
            Palette::HighContrast => "High contrast",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AccentSource {
    /// The color scheme's own accent.
    #[default]
    Palette,
    /// The Windows accent color (Settings > Personalization > Colors).
    Windows,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FolderTint {
    #[default]
    Classic,
    Accent,
    Neutral,
}

/// Windows 11 material behind the window frame (tab bar and sidebar).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Backdrop {
    #[default]
    None,
    Mica,
    MicaAlt,
    Acrylic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RendererChoice {
    #[default]
    Automatic,
    OpenGl,
    DirectX12,
}

/// Liquid Glass: floating translucent panels over a gradient wallpaper. `Off` is the classic
/// flat layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GlassLevel {
    Off,
    Subtle,
    #[default]
    Balanced,
    Strong,
    /// The glass sliders were adjusted by hand.
    Custom,
}

impl GlassLevel {
    /// Slider values a preset sets: (transparency, frost, rim, shadow) in percent.
    pub fn preset(self) -> Option<[u8; 4]> {
        match self {
            GlassLevel::Subtle => Some([30, 60, 30, 30]),
            GlassLevel::Balanced => Some([55, 40, 55, 45]),
            GlassLevel::Strong => Some([80, 20, 80, 60]),
            GlassLevel::Off | GlassLevel::Custom => None,
        }
    }
}

/// The gradient painted behind the glass panels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Wallpaper {
    #[default]
    Aurora,
    Ocean,
    Sunset,
    Graphite,
    /// Near black (dark theme) or near white: no colored glow, like iOS dark mode.
    Plain,
}

impl Wallpaper {
    pub const ALL: [Wallpaper; 5] = [
        Wallpaper::Plain,
        Wallpaper::Aurora,
        Wallpaper::Ocean,
        Wallpaper::Sunset,
        Wallpaper::Graphite,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Wallpaper::Aurora => "Aurora",
            Wallpaper::Ocean => "Ocean",
            Wallpaper::Sunset => "Sunset",
            Wallpaper::Graphite => "Graphite",
            Wallpaper::Plain => "Plain (true dark)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UiFont {
    #[default]
    SegoeUi,
    SegoeUiVariable,
    Bahnschrift,
    Calibri,
    Arial,
    Verdana,
    Tahoma,
}

impl UiFont {
    pub const ALL: [UiFont; 7] = [
        UiFont::SegoeUi,
        UiFont::SegoeUiVariable,
        UiFont::Bahnschrift,
        UiFont::Calibri,
        UiFont::Arial,
        UiFont::Verdana,
        UiFont::Tahoma,
    ];

    pub fn label(self) -> &'static str {
        match self {
            UiFont::SegoeUi => "Segoe UI",
            UiFont::SegoeUiVariable => "Segoe UI Variable",
            UiFont::Bahnschrift => "Bahnschrift",
            UiFont::Calibri => "Calibri",
            UiFont::Arial => "Arial",
            UiFont::Verdana => "Verdana",
            UiFont::Tahoma => "Tahoma",
        }
    }

    /// Regular and semibold/bold font files in `%WINDIR%\Fonts`.
    pub fn files(self) -> (&'static str, &'static str) {
        match self {
            UiFont::SegoeUi => ("segoeui.ttf", "seguisb.ttf"),
            UiFont::SegoeUiVariable => ("SegUIVar.ttf", "seguisb.ttf"),
            UiFont::Bahnschrift => ("bahnschrift.ttf", "bahnschrift.ttf"),
            UiFont::Calibri => ("calibri.ttf", "calibrib.ttf"),
            UiFont::Arial => ("arial.ttf", "arialbd.ttf"),
            UiFont::Verdana => ("verdana.ttf", "verdanab.ttf"),
            UiFont::Tahoma => ("tahoma.ttf", "tahomabd.ttf"),
        }
    }
}

/// Glyph font for toolbar and sidebar icons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum IconSet {
    /// Segoe MDL2 Assets (Windows 10 style).
    #[default]
    Classic,
    /// Segoe Fluent Icons (Windows 11 style), when installed.
    Fluent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FileIcons {
    /// The icons Windows shows for each file type.
    #[default]
    System,
    /// Uniform built-in folder and file-type badges.
    Simple,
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

/// What opening Lucis Rover again does while a window is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Reopen {
    /// Open the folder as a new tab of the open window.
    NewTab,
    /// Open another window of the same copy, like Explorer.
    #[default]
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
    /// Miller columns: the parent folders side by side, like Finder's column view.
    Columns,
}

impl ViewMode {
    pub const ALL: [ViewMode; 5] = [
        ViewMode::Details,
        ViewMode::SmallIcons,
        ViewMode::MediumIcons,
        ViewMode::LargeIcons,
        ViewMode::Columns,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Details => "Details",
            ViewMode::SmallIcons => "Small icons",
            ViewMode::MediumIcons => "Medium icons",
            ViewMode::LargeIcons => "Large icons",
            ViewMode::Columns => "Columns",
        }
    }
}

/// Where updates come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UpdateSource {
    #[default]
    GitHub,
    /// A manifest URL or a folder (`update_custom`).
    Custom,
}

/// What happens with updates at startup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UpdateCheck {
    /// Check, and say when a new version is available.
    #[default]
    Notify,
    /// Check and install in the background; the new version opens on the next start.
    Auto,
    /// Only when asked in Settings › Updates.
    Manual,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    // Appearance
    pub theme: ThemeChoice,
    pub density: Density,
    pub palette: Palette,
    pub accent: AccentSource,
    /// Custom accent (RGB), used when `accent` is `Custom`.
    pub accent_color: [u8; 3],
    pub folder_tint: FolderTint,
    /// Background opacity in percent (50–100).
    pub opacity: u8,
    /// Glossy sheen on selections, buttons and tabs, in percent (0 = matte).
    pub gloss: u8,
    pub backdrop: Backdrop,
    pub renderer: RendererChoice,
    pub glass: GlassLevel,
    pub wallpaper: Wallpaper,
    /// Liquid Glass material, in percent: how see-through panels are, milky frost, edge
    /// highlight, shadow depth and wallpaper brightness (100 = as designed, 30–150).
    pub glass_transparency: u8,
    pub glass_frost: u8,
    pub glass_rim: u8,
    pub glass_shadow: u8,
    pub wallpaper_brightness: u8,
    /// iOS-style Tinted glass (off = Clear): panels take on `glass_tint`.
    pub glass_tinted: bool,
    pub glass_tint: [u8; 3],
    pub glass_tint_strength: u8,
    /// Corner radius of cards and panels in Liquid Glass (controls use half), 0–16 px.
    pub corner_radius: u8,
    /// Interface zoom in percent (75–175).
    pub ui_scale: u16,
    pub font: UiFont,
    pub icon_set: IconSet,
    pub file_icons: FileIcons,
    // Files and folders
    pub show_hidden: bool,
    pub show_protected: bool,
    pub hide_extensions: bool,
    pub color_compressed: bool,
    pub folder_tips: bool,
    /// Git status badges in folders inside a repository.
    pub git_status: bool,
    /// The terminal panel changes folder along with the active pane.
    pub terminal_follow: bool,
    /// The shell a new terminal opens; `None` is PowerShell 7, else Windows PowerShell.
    pub default_shell: Option<crate::services::terminal::Shell>,
    pub checkboxes: bool,
    pub drive_letter_first: bool,
    pub full_path_title: bool,
    // Sorting and views
    pub folders_first: bool,
    pub natural_sort: bool,
    pub remember_views: bool,
    pub default_view: ViewMode,
    /// Columns visible at once in column view (2–6).
    pub column_count: u8,
    pub date_style: DateStyle,
    pub size_units: SizeUnits,
    pub details_pane: bool,
    // Behavior
    pub click: ClickMode,
    pub open_folders: OpenFolders,
    pub confirm_delete: bool,
    #[serde(alias = "use_recycle_bin")]
    pub show_recycle_bin_controls: bool,
    pub confirm_permanent_delete: bool,
    pub warn_long_paths: bool,
    /// Undo history limits: operations kept, saved size in MB, and age in days (0 = forever).
    pub history_entries: u16,
    pub history_mb: u8,
    pub history_days: u16,
    /// Log detail and how many months monthly log archives are kept.
    pub log_level: lucis_rover_services::logging::Level,
    pub log_archive_months: u8,
    pub frequent_folders: bool,
    /// Sidebar sections.
    pub side_bookmarks: bool,
    pub side_quick: bool,
    pub side_recent: bool,
    pub side_tags: bool,
    /// Sidebar CLOUD section.
    pub side_cloud: bool,
    /// Allow new cloud connections and automatic startup connections.
    pub cloud_enabled: bool,
    /// Cloud drives keep running after the app closes and are taken back at the next launch.
    pub cloud_keep_connected: bool,
    pub side_workspaces: bool,
    pub side_linux: bool,
    /// The sidebar is collapsed to a rail of icons.
    pub sidebar_collapsed: bool,
    pub windows_search: bool,
    /// Keep an instant name index of all fixed drives (Everything-style search).
    pub index_enabled: bool,
    /// Build the first index from the NTFS file table via the elevated helper (UAC prompt).
    pub index_admin: bool,
    /// Index the text inside documents for `content:` searches.
    pub content_index: bool,
    /// Folders the content index skips: bare names anywhere, or paths (`?:` = any drive).
    pub content_exclude: Vec<String>,
    /// Ask a running Everything for results first (its official IPC).
    pub everything_ipc: bool,
    /// Most results a search-box search shows; 0 means no limit.
    pub box_search_limit: usize,
    /// Most results Search in files finds; 0 means no limit.
    pub files_search_limit: usize,
    /// Search in files shows its results in a new tab (reused while it shows them).
    pub files_search_new_tab: bool,
    // Plugins
    /// Ids of plugins the user turned on; new plugins start off.
    pub plugins_enabled: Vec<String>,
    /// Plugin columns hidden from Details view (`plugin.column`).
    pub plugin_columns_hidden: Vec<String>,
    // Startup
    pub startup: Startup,
    pub restore_tabs: bool,
    pub reopen: Reopen,
    // Updates
    pub update_source: UpdateSource,
    /// GitHub repository (`owner/name`); empty = the one the build was made for.
    pub update_repo: String,
    /// Manifest URL or folder, used when `update_source` is `Custom`.
    pub update_custom: String,
    pub update_check: UpdateCheck,
    /// Previous versions kept for rolling back (1–10).
    pub keep_versions: u8,
    /// Widths of the Date modified, Type and Size columns in Details view.
    pub columns: [f32; 3],
    /// Details-view columns after Name, in order, with widths; `None` is the original three
    /// (Date modified, Type, Size) sized by `columns`.
    pub detail_columns: Option<Vec<ColumnWidth>>,
    /// Quick Look table layouts of recently previewed CSV/TSV files, newest first.
    #[serde(with = "lucis_rover_core::path_serde::pairs")]
    pub table_layouts: Vec<(std::path::PathBuf, TableLayout)>,
    /// Whether we've already pointed out that Windows' long-path switch is off.
    pub long_paths_offered: bool,
    /// Algorithms ticked in the Checksums window, by name ("SHA-256", "BLAKE3", …).
    pub checksum_algos: Vec<String>,
    /// Work out folder sizes for the Size column (local drives).
    pub folder_sizes: bool,
    /// Disk usage shows a sunburst instead of a treemap.
    pub disk_usage_sunburst: bool,
    /// What the sunburst's colours show.
    pub disk_usage_color: crate::diskusage_ui::ColorBy,
    /// Last format and level picked in the Compress dialog.
    pub pack_format: crate::zipjob::PackFormat,
    pub pack_level: crate::zipjob::PackLevel,
    /// Format / partition buttons in the Storage window.
    pub disk_management: bool,
    /// Shortcut changes by command name (`Refresh`), e.g. `["Ctrl+R"]`; empty = no shortcut.
    /// Commands not listed keep their defaults.
    pub shortcuts: std::collections::BTreeMap<String, Vec<String>>,
}

impl Settings {
    pub fn log_config(&self) -> lucis_rover_services::logging::Config {
        lucis_rover_services::logging::Config {
            level: self.log_level,
            archive_months: u32::from(self.log_archive_months.clamp(1, 120)),
            ..Default::default()
        }
    }

    pub fn history_limits(&self) -> lucis_rover_ops::journal::Limits {
        lucis_rover_ops::journal::Limits {
            entries: usize::from(self.history_entries.clamp(10, 1000)),
            bytes: usize::from(self.history_mb.clamp(1, 48)) * 1024 * 1024,
            max_age: (self.history_days > 0).then(|| u64::from(self.history_days) * 24 * 60 * 60),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: Settings::VERSION,
            theme: ThemeChoice::System,
            density: Density::Compact,
            palette: Palette::Default,
            accent: AccentSource::Palette,
            accent_color: [0x3b, 0x82, 0xf6],
            folder_tint: FolderTint::Classic,
            opacity: 100,
            gloss: 60,
            backdrop: Backdrop::None,
            renderer: RendererChoice::Automatic,
            glass: GlassLevel::Balanced,
            wallpaper: Wallpaper::Aurora,
            glass_transparency: 55,
            glass_frost: 40,
            glass_rim: 55,
            glass_shadow: 45,
            wallpaper_brightness: 100,
            glass_tinted: false,
            glass_tint: [0x3b, 0x82, 0xf6],
            glass_tint_strength: 35,
            corner_radius: 8,
            ui_scale: 100,
            font: UiFont::SegoeUi,
            icon_set: IconSet::Classic,
            file_icons: FileIcons::System,
            show_hidden: false,
            show_protected: false,
            hide_extensions: false,
            color_compressed: true,
            folder_tips: true,
            git_status: true,
            terminal_follow: true,
            default_shell: None,
            checkboxes: false,
            drive_letter_first: false,
            full_path_title: false,
            folders_first: true,
            natural_sort: true,
            remember_views: true,
            default_view: ViewMode::Details,
            column_count: 3,
            date_style: DateStyle::Absolute,
            size_units: SizeUnits::Windows,
            details_pane: false,
            click: ClickMode::Double,
            open_folders: OpenFolders::SameTab,
            confirm_delete: false,
            show_recycle_bin_controls: true,
            confirm_permanent_delete: true,
            warn_long_paths: true,
            history_entries: 200,
            history_mb: 32,
            history_days: 30,
            log_level: lucis_rover_services::logging::Level::Information,
            log_archive_months: 12,
            frequent_folders: true,
            side_bookmarks: true,
            side_quick: true,
            side_recent: true,
            side_tags: true,
            side_cloud: true,
            cloud_enabled: true,
            cloud_keep_connected: true,
            side_workspaces: true,
            side_linux: true,
            sidebar_collapsed: false,
            windows_search: true,
            index_enabled: true,
            content_index: true,
            content_exclude: crate::content_svc::DEFAULT_EXCLUDES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            everything_ipc: true,
            box_search_limit: 20_000,
            files_search_limit: 1_000,
            files_search_new_tab: false,
            plugins_enabled: Vec::new(),
            plugin_columns_hidden: Vec::new(),
            index_admin: false,
            startup: Startup::Home,
            restore_tabs: true,
            reopen: Reopen::NewWindow,
            update_source: UpdateSource::GitHub,
            update_repo: String::new(),
            update_custom: String::new(),
            update_check: UpdateCheck::Notify,
            keep_versions: 3,
            columns: DEFAULT_COLUMNS,
            detail_columns: None,
            table_layouts: Vec::new(),
            long_paths_offered: false,
            checksum_algos: vec!["SHA-256".to_owned()],
            folder_sizes: true,
            disk_usage_sunburst: false,
            disk_usage_color: Default::default(),
            pack_format: Default::default(),
            pack_level: Default::default(),
            disk_management: false,
            shortcuts: Default::default(),
        }
    }
}

pub const DEFAULT_COLUMNS: [f32; 3] = [160.0, 130.0, 90.0];

/// A Details-view column after Name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DetailColumn {
    Modified,
    Type,
    Size,
    Created,
    Accessed,
    Attributes,
    Extension,
    Owner,
    Dimensions,
    Length,
    /// The containing folder; shown in search results only.
    Folder,
}

impl DetailColumn {
    pub const ALL: [DetailColumn; 11] = [
        DetailColumn::Modified,
        DetailColumn::Type,
        DetailColumn::Size,
        DetailColumn::Created,
        DetailColumn::Accessed,
        DetailColumn::Attributes,
        DetailColumn::Extension,
        DetailColumn::Owner,
        DetailColumn::Dimensions,
        DetailColumn::Length,
        DetailColumn::Folder,
    ];

    pub fn label(self) -> &'static str {
        match self {
            DetailColumn::Modified => "Date modified",
            DetailColumn::Type => "Type",
            DetailColumn::Size => "Size",
            DetailColumn::Created => "Date created",
            DetailColumn::Accessed => "Date accessed",
            DetailColumn::Attributes => "Attributes",
            DetailColumn::Extension => "Extension",
            DetailColumn::Owner => "Owner",
            DetailColumn::Dimensions => "Dimensions",
            DetailColumn::Length => "Length",
            DetailColumn::Folder => "Folder",
        }
    }

    pub fn default_width(self) -> f32 {
        match self {
            DetailColumn::Modified | DetailColumn::Created | DetailColumn::Accessed => 160.0,
            DetailColumn::Type | DetailColumn::Owner => 130.0,
            DetailColumn::Folder => 200.0,
            DetailColumn::Dimensions => 110.0,
            DetailColumn::Size
            | DetailColumn::Attributes
            | DetailColumn::Extension
            | DetailColumn::Length => 90.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ColumnWidth {
    pub column: DetailColumn,
    pub width: f32,
}

impl Settings {
    /// The Details columns after Name, in order.
    pub fn details_columns(&self) -> Vec<ColumnWidth> {
        self.detail_columns.clone().unwrap_or_else(|| {
            [
                DetailColumn::Modified,
                DetailColumn::Type,
                DetailColumn::Size,
            ]
            .into_iter()
            .zip(self.columns)
            .map(|(column, width)| ColumnWidth { column, width })
            .collect()
        })
    }
}

/// Remembered Quick Look table layouts.
pub const TABLE_LAYOUTS: usize = 30;

/// How a CSV/TSV file is shown in Quick Look: column widths and whether row 1 names the columns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TableLayout {
    pub header: bool,
    pub widths: Vec<f32>,
}

impl Default for TableLayout {
    fn default() -> Self {
        Self {
            header: true,
            widths: Vec::new(),
        }
    }
}

impl Settings {
    pub const VERSION: u32 = 1;

    pub(crate) fn normalized(mut self) -> Result<Self, String> {
        super::config::check_version(self.version, Self::VERSION)?;
        self.version = Self::VERSION;
        Ok(self.sanitized())
    }

    fn sanitized(mut self) -> Self {
        for (w, d) in self.columns.iter_mut().zip(DEFAULT_COLUMNS) {
            if !w.is_finite() || !(40.0..=800.0).contains(w) {
                *w = d;
            }
        }
        if let Some(columns) = &mut self.detail_columns {
            let mut seen = Vec::new();
            columns.retain(|c| {
                let new = !seen.contains(&c.column);
                seen.push(c.column);
                new
            });
            for c in columns.iter_mut() {
                if !c.width.is_finite() || !(40.0..=800.0).contains(&c.width) {
                    c.width = c.column.default_width();
                }
            }
        }
        self.table_layouts.truncate(TABLE_LAYOUTS);
        for (_, layout) in &mut self.table_layouts {
            layout.widths.truncate(4096);
            for w in &mut layout.widths {
                if !w.is_finite() {
                    *w = 120.0;
                }
                *w = w.clamp(30.0, 1200.0);
            }
        }
        self.opacity = self.opacity.clamp(50, 100);
        self.gloss = self.gloss.min(100);
        self.ui_scale = self.ui_scale.clamp(75, 175);
        self.column_count = self.column_count.clamp(2, 6);
        for v in [
            &mut self.glass_transparency,
            &mut self.glass_frost,
            &mut self.glass_rim,
            &mut self.glass_shadow,
            &mut self.glass_tint_strength,
        ] {
            *v = (*v).min(100);
        }
        self.wallpaper_brightness = self.wallpaper_brightness.clamp(30, 150);
        self.corner_radius = self.corner_radius.min(16);
        self.keep_versions = self.keep_versions.clamp(1, 10);
        self
    }

    #[cfg(test)]
    pub fn to_json(&self) -> std::io::Result<String> {
        let mut s = self.clone();
        s.version = Self::VERSION;
        serde_json::to_string_pretty(&s).map_err(std::io::Error::other)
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
        let back: Settings = serde_json::from_str(&s.to_json().unwrap()).unwrap();
        assert_eq!(back.theme, ThemeChoice::Dark);
        assert_eq!(back.sanitized().columns, [160.0, 130.0, 120.0]);
        // Missing fields take defaults; unknown fields are ignored.
        let old: Settings = serde_json::from_str(r#"{"density":"Comfortable","x":1}"#).unwrap();
        assert_eq!(old.density, Density::Comfortable);
        assert!(old.show_recycle_bin_controls && old.restore_tabs);
        assert!(old.confirm_permanent_delete && old.warn_long_paths);
        assert!(old.cloud_enabled);
        assert_eq!(old.renderer, RendererChoice::Automatic);
        assert_eq!(old.reopen, Reopen::NewWindow);

        let legacy_delete: Settings = serde_json::from_str(r#"{"use_recycle_bin":false}"#).unwrap();
        assert!(!legacy_delete.show_recycle_bin_controls);
        assert!(legacy_delete.confirm_permanent_delete);
        let encoded: serde_json::Value =
            serde_json::from_str(&legacy_delete.to_json().unwrap()).unwrap();
        assert!(encoded.get("show_recycle_bin_controls").is_some());
        assert!(encoded.get("use_recycle_bin").is_none());

        let legacy_hidden_cloud: Settings =
            serde_json::from_str(r#"{"side_cloud":false}"#).unwrap();
        assert!(!legacy_hidden_cloud.side_cloud);
        assert!(legacy_hidden_cloud.cloud_enabled);
    }

    #[test]
    fn cloud_enablement_survives_settings_round_trip() {
        let settings = Settings {
            cloud_enabled: false,
            ..Settings::default()
        };
        let decoded: Settings = serde_json::from_str(&settings.to_json().unwrap()).unwrap();
        assert!(!decoded.cloud_enabled);
    }
}
